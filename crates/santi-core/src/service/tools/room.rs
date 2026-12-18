mod apply;
mod definition;
mod escalate;
mod maintenance;
pub(super) mod material;
pub(super) mod query;

use apply::asked;
pub(super) use definition::definition;
pub(super) use escalate::exhausted;

use crate::assembly::timeline::Projection;
use crate::service::Service;

impl Service {
    pub(in crate::service) async fn crowded(&self, strand: &str) -> Result<Option<String>, String> {
        let provider = self.current(strand).await?;
        let (gauge, _, _) = self.metered(strand, true, provider.as_ref()).await?;
        Ok(Self::room(gauge))
    }

    pub(in crate::service) async fn pressured(
        &self,
        strand: &str,
        provider: &dyn santi_provider::Provider,
    ) -> Result<bool, String> {
        self.probe(strand, provider, &mut Projection::default())
            .await
    }

    pub(in crate::service) async fn probe(
        &self,
        strand: &str,
        provider: &dyn santi_provider::Provider,
        projection: &mut Projection,
    ) -> Result<bool, String> {
        let (gauge, request, history) = self.metered(strand, false, provider).await?;
        *projection = history;
        if Self::room(gauge).is_some() {
            return Ok(true);
        }
        if provider
            .window()
            .is_none_or(|(_, w, _)| w.mode == crate::budget::Mode::Observe)
        {
            return Ok(false);
        }
        Ok(self
            .calibrate(provider, strand, &request)
            .is_some_and(|r| r.tokens.pressed()))
    }

    pub(in crate::service) fn room(gauge: Gauge) -> Option<String> {
        let ceiling = gauge.ceiling?;
        if gauge.settled > gauge.allowance {
            return Some(overfull(gauge.settled, gauge.allowance, gauge.held));
        }
        if gauge.held > gauge.slots {
            return Some(crowded(gauge.held, gauge.slots, gauge.settled));
        }
        if gauge.active <= ceiling {
            return None;
        }
        Some(pressed(gauge.active, ceiling, gauge.settled, gauge.held))
    }

    pub(in crate::service) async fn gauge(
        &self,
        strand: &str,
        pending: bool,
    ) -> Result<Gauge, String> {
        let provider = self.current(strand).await?;
        Ok(self.metered(strand, pending, provider.as_ref()).await?.0)
    }

    pub(in crate::service) async fn metered(
        &self,
        strand: &str,
        pending: bool,
        provider: &dyn santi_provider::Provider,
    ) -> Result<(Gauge, santi_provider::Request, Projection), String> {
        let spans = self.spans(strand).await?;
        let (request, projection) = self.baseline(provider, strand, pending).await?;
        Ok((
            self.measured(provider, &spans, &request),
            request,
            projection,
        ))
    }

    pub(in crate::service) fn measured(
        &self,
        provider: &dyn santi_provider::Provider,
        spans: &[crate::budget::Slot],
        request: &santi_provider::Request,
    ) -> Gauge {
        let policy = self.regimen(provider);
        let live = spans
            .iter()
            .filter(|span| !crate::service::face::compact::slots::covered(span, spans))
            .collect::<Vec<_>>();
        let settled = live.iter().map(|span| span.bytes).sum::<i64>();
        let estimate = crate::gauge::gauged(request, provider);
        Gauge {
            estimator: estimate.estimator,
            active: estimate.total.saturating_sub(settled),
            ceiling: self
                .budget(provider)
                .map(|budget| budget.bytes.saturating_sub(policy.settled as i64)),
            settled,
            allowance: policy.settled as i64,
            held: live.len(),
            slots: policy.slots,
        }
    }
}

pub(in crate::service) struct Gauge {
    pub(in crate::service) estimator: String,
    pub(in crate::service) active: i64,
    pub(in crate::service) ceiling: Option<i64>,
    pub(in crate::service) settled: i64,
    pub(in crate::service) allowance: i64,
    pub(in crate::service) held: usize,
    pub(in crate::service) slots: usize,
}

fn pressed(active: i64, ceiling: i64, settled: i64, held: usize) -> String {
    format!(
        "context refused: the live part of this strand is {active} bytes against a ceiling of {ceiling}, with {held} slots holding {settled} bytes already. Query slots shows current occupied slots and default boundaries. Use the compact tool with summary alone to collapse settled history since the last slot, keeping the most recent message live. When all slots are occupied, supply absorb with two or more contiguous Compact IDs from query slots to merge them. Ordinary tools return when the context fits."
    )
}

fn crowded(held: usize, ceiling: usize, settled: i64) -> String {
    format!(
        "context refused: {held} slots hold the compacted timeline against a ceiling of {ceiling}, carrying {settled} bytes. Use the compact tool with summary and absorb containing two or more contiguous Compact IDs from query slots to merge slots. A precise range uses first and last Message IDs. Ordinary tools return when the context fits."
    )
}

fn overfull(settled: i64, ceiling: i64, held: usize) -> String {
    format!(
        "context refused: the compacted timeline carries {settled} bytes across {held} slots against a ceiling of {ceiling}. Use the compact tool with a shorter summary and absorb containing occupied Compact IDs from query slots. One ID rewrites a slot; two or more contiguous IDs merge slots. Ordinary tools return when the context fits."
    )
}

pub(in crate::service) fn maintenance() -> Vec<santi_provider::Tool> {
    vec![definition(), query::definition(), material::definition()]
}
