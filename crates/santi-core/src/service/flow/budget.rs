use crate::Ruled;
use serde_json::json;

use crate::Fault;

use super::super::Service;
use crate::budget;

mod execution;
mod maintenance;
mod measure;
mod observation;
#[cfg(test)]
mod ownership;
mod window;
pub(super) use execution::Verdict;

const PROVIDER: &str = "provider_request_exceeds_budget";

struct Pressure<'a> {
    strand: &'a str,
    code: &'a str,
    text: &'a str,
    operation: &'a str,
    provider: Option<&'a str>,
    model: Option<&'a str>,
    source: Option<&'a str>,
    bytes: Option<i64>,
    estimate: &'a budget::Estimate,
    observed: Option<&'a str>,
    metadata: serde_json::Value,
}

impl Service {
    pub(in crate::service) fn budget(
        &self,
        provider: &dyn santi_provider::Provider,
    ) -> Option<budget::Cap> {
        provider.metadata().budget.map(|budget| budget::Cap {
            bytes: budget.bytes as i64,
            maintenance: Some(
                (budget
                    .maintenance
                    .min(budget.bytes.saturating_add(budget.bytes / 2))) as i64,
            ),
            source: budget.source,
        })
    }

    pub(in crate::service) async fn admit(
        &self,
        strand: &crate::strand::Strand,
        provider: &dyn santi_provider::Provider,
        operation: &str,
        maintenance: bool,
    ) -> Result<Option<Fault>, String> {
        let Some(budget) = self.budget(provider) else {
            return Ok(None);
        };
        let key = crate::budget::Error::Context
            .descriptor()
            .key("strand", &strand.id);
        let active = self.store.incident(&key).await?;
        let mut observed = None;
        if let Some(incident) = active.as_ref() {
            if incident.latest.context["details"]["maintenance_pause"] == true
                && operation != "operator_redrive"
            {
                return Ok(Some(crate::engine().fault(incident)));
            }
            let current = observation::observe(self, strand, &budget, provider).await?;
            if operation == "cold_start_resume" && current.matches(incident) {
                return Ok(Some(crate::engine().fault(incident)));
            }
            observed = Some(current);
        }
        let estimate = if maintenance {
            self.weight(provider, &strand.id, false).await?
        } else {
            self.estimate(provider, &strand.id).await?
        };
        if estimate.total <= budget.ceiling() {
            if active.is_some() {
                resolve(self, &key, "driver_remeasurement", &estimate).await?;
            }
            return Ok(None);
        }
        let observed = match observed {
            Some(observed) => observed,
            None => observation::observe(self, strand, &budget, provider).await?,
        };
        let metadata = provider.metadata();
        let reason = reason(estimate.total, budget.ceiling());
        self.pressure(Pressure {
            strand: &strand.id,
            code: "pending_drain_would_exceed_budget",
            text: &reason,
            operation: "pending_drain_admission",
            provider: Some(metadata.provider.as_ref()),
            model: Some(&metadata.model),
            source: Some(&budget.source),
            bytes: Some(budget.ceiling()),
            estimate: &estimate,
            observed: None,
            metadata: serde_json::json!({
                "estimator": estimate.estimator,
                "observation": observed,
                "maintenance_pause": maintenance,
            }),
        })
        .await
        .map(Some)
    }

    pub(in crate::service) async fn overdrawn(
        &self,
        provider: &dyn santi_provider::Provider,
        strand: &str,
        turn: &str,
        (request, estimate, tokens): (
            &santi_provider::Request,
            &budget::Estimate,
            Option<&budget::Tokens>,
        ),
    ) -> Result<Option<Fault>, String> {
        let cap = self.budget(provider);
        let Some(budget) = cap.as_ref().filter(|c| estimate.total > c.ceiling()) else {
            let Some(t) = tokens else {
                return Ok(None);
            };
            let (code, text) = if t.pressed()
                && (self.settlement(turn).is_none() || t.stage == budget::Stage::Refuse)
            {
                (
                    "input_token_limit",
                    "context paused at input token preflight",
                )
            } else if self.restricted(turn) {
                let policy = self.regimen(provider);
                let limits = santi_estate::Limits {
                    slots: policy.slots,
                    settled: policy.settled,
                };
                if let Some(end) = self
                    .store
                    .recoverable(strand, self.through(turn), limits)
                    .await?
                {
                    self.freeze(turn, end);
                    return Ok(None);
                }
                (
                    "compact_unavailable",
                    "context maintenance paused: no unarchived settled history or excess slot usage",
                )
            } else {
                return Ok(None);
            };
            let error = self
                .pressure(Pressure {
                    strand,
                    code,
                    text,
                    operation: "provider_preflight",
                    provider: Some(&t.window.provider),
                    model: Some(&request.model),
                    source: Some(&t.source),
                    bytes: cap.as_ref().map(budget::Cap::ceiling),
                    estimate,
                    observed: Some(turn),
                    metadata: json!({"tokens":t,"maintenance_pause":true}),
                })
                .await?;
            self.dispatched().await;
            return Ok(Some(error));
        };
        let metadata = provider.metadata();
        let strand = self
            .store
            .strand(strand)
            .await?
            .ok_or_else(|| "strand not found".to_string())?;
        let reason = reason(estimate.total, budget.ceiling());
        let error = self
            .pressure(Pressure {
                strand: &strand.id,
                code: PROVIDER,
                text: &reason,
                operation: "provider_preflight",
                provider: Some(metadata.provider.as_ref()),
                model: Some(&request.model),
                source: Some(&budget.source),
                bytes: Some(budget.ceiling()),
                estimate,
                observed: Some(turn),
                metadata: json!({
                    "phase": "provider_preflight",
                    "estimator": estimate.estimator,
                    "observed_at_seq": strand.next - 1,
                    "maintenance_pause": self.settlement(turn).is_some(),
                }),
            })
            .await?;
        self.dispatched().await;
        Ok(Some(error))
    }

    async fn pressure(&self, pressure: Pressure<'_>) -> Result<Fault, String> {
        self.store
            .raise(
                santi_error::Draft {
                    key: crate::budget::Error::Context
                        .descriptor()
                        .key("strand", pressure.strand),
                    descriptor: crate::budget::Error::Context.descriptor(),
                    scope: santi_error::Scope::new("strand", pressure.strand),
                    source: santi_error::Source::new("santi-core", pressure.operation),
                    message: pressure.text.to_string(),
                    context: json!({
                        "schema": "santi.error.context_budget.v1",
                        "reason": pressure.code,
                        "provider": pressure.provider,
                        "model": pressure.model,
                        "budget": {"source": pressure.source, "input": pressure.bytes},
                        "estimate": pressure.estimate,
                        "observed_turn_id": pressure.observed,
                        "details": pressure.metadata,
                    }),
                },
                &crate::now(),
            )
            .await
    }

    pub(in crate::service) async fn absolve(
        &self,
        provider: &dyn santi_provider::Provider,
        strand: &str,
        cleared_by: &str,
    ) -> Result<bool, String> {
        let key = crate::budget::Error::Context
            .descriptor()
            .key("strand", strand);
        let Some(incident) = self.store.incident(&key).await? else {
            return Ok(false);
        };
        if incident.latest.context["details"]["maintenance_pause"] == true
            && cleared_by != "compact_exec"
        {
            return Ok(false);
        }
        let Some(budget) = self.budget(provider) else {
            return Ok(false);
        };
        let estimate = self.estimate(provider, strand).await?;
        if estimate.total > budget.bytes {
            return Ok(false);
        }
        resolve(self, &key, cleared_by, &estimate).await
    }
}

async fn resolve(
    service: &Service,
    key: &str,
    cleared_by: &str,
    estimate: &budget::Estimate,
) -> Result<bool, String> {
    let resolved = service
        .store
        .resolve(
            key,
            cleared_by,
            json!({
                "schema": "santi.error.context_budget.resolution.v1",
                "resolved_by": cleared_by,
                "estimate": estimate,
            }),
            &crate::now(),
        )
        .await?;
    service.dispatched().await;
    Ok(resolved)
}

fn reason(total: i64, bytes: i64) -> String {
    format!("strand context is over budget ({total} estimated bytes, budget {bytes})")
}
