use crate::gauge::gauged;
use crate::service::flow::failure::{Admission, Failure, Metadata, Operation, Persistence, Stage};
use crate::service::{Service, address::Address, interrupt::Control, notice::Observation, timing};

use super::*;
use super::{finish::Finish, invoke::Invocation};
use crate::{message, turn};

impl Service {
    pub(super) async fn run(
        &self,
        strand: &str,
        turn: &str,
        control: &Control,
        handoffs: u64,
    ) -> Result<Finish, Failure> {
        let mut prose = String::new();
        let mut last: Option<message::Placed> = None;
        let mut timing = timing::Turn::new(turn);
        let mut round = 0;
        let mut previous = None;
        macro_rules! attempt {
            ($operation:expr, $expr:expr) => {
                match $expr {
                    Ok(value) => value,
                    Err(error) => {
                        return Err(Failure::runtime($operation, error, &prose));
                    }
                }
            };
        }

        let provider = attempt!(Operation::Assembly, self.recovery(turn).await);
        let actor = match attempt!(
            Operation::Persistence(Persistence::Assistant),
            self.store.strand(strand).await
        ) {
            Some(strand) => strand.soul,
            None => {
                return Err(Failure::runtime(
                    Operation::Persistence(Persistence::Assistant),
                    "strand not found".to_string(),
                    &prose,
                ));
            }
        };
        let address = Address { strand, turn };
        let announce = |round, phase| {
            self.activity.update(
                strand,
                turn::activity::Current {
                    turn: turn.to_string(),
                    round,
                    phase,
                    call: None,
                },
            );
        };
        let response = loop {
            let next = round + 1;
            announce(next, turn::activity::Phase::Preparing);
            let mut stages = timing::Preparation::default();
            let mut lap = timing::clock();
            if let Some(error) = attempt!(
                Operation::Admission(Admission::Execution),
                self.readmit(strand, turn, next, &mut stages.admission)
                    .await
            ) {
                return Err(Failure::execution(error, &prose));
            }
            stages.admitted = lap();
            round = next;
            if let Some(cause) = self.halted(control) {
                return Err(Failure::stopped(cause, &prose));
            }
            self.noticed(turn).await;
            stages.noticed = lap();
            let handoff = attempt!(
                Operation::Assembly,
                self.boundary(
                    address.clone(),
                    round,
                    provider.as_ref(),
                    &mut stages.pressure
                )
                .await
            );
            stages.checked = lap();
            if self.settlement(turn).is_none() {
                let brain = attempt!(Operation::Assembly, self.store.strand(strand).await)
                    .ok_or_else(|| {
                        Failure::runtime(Operation::Assembly, "strand not found".into(), &prose)
                    })?;
                if let crate::service::flow::memory::Gate::Pause { maintainer } = attempt!(
                    Operation::Admission(Admission::Context),
                    self.gate(&brain, provider.as_ref()).await
                ) {
                    return Ok(Finish::paused(turn, &maintainer, last));
                }
                if handoff {
                    return Ok(Finish {
                        last,
                        response: previous,
                        settled: false,
                        pause: Some(self.handoff(strand, turn, round - 1, handoffs).await?),
                    });
                }
            }
            stages.gated = lap();
            let absorbed = if self.eligible(strand, turn, round) {
                attempt!(
                    Operation::Assembly,
                    self.absorb(
                        address.clone(),
                        provider.as_ref(),
                        control,
                        &mut stages.intake
                    )
                    .await
                )
            } else {
                Vec::new()
            };
            stages.absorbed = lap();
            let composition = attempt!(Operation::Prompt, self.composition(strand).await);
            let assembly = attempt!(
                Operation::Assembly,
                self.assembly(strand, turn, &[], &composition.text).await
            );
            let family = provider.metadata().provider.to_string();
            let mut request = attempt!(
                Operation::Assembly,
                self.projected(
                    (provider.as_ref(), strand),
                    assembly.input,
                    composition.text.clone(),
                    assembly.tools
                )
            );
            let reading = self.calibrated(
                provider.as_ref(),
                strand,
                &request,
                assembly.settlement.as_deref().map(|detail| (turn, detail)),
            );
            if let Some(r) = &reading {
                self.advise(turn, &mut request, &r.tokens);
                timing.tokens(round, &r.tokens);
            }
            attempt!(Operation::History, provider.validate(&request));
            let estimate = gauged(&request, provider.as_ref());
            if let Some(error) = attempt!(
                Operation::Admission(Admission::Context),
                self.overdrawn(
                    provider.as_ref(),
                    strand,
                    turn,
                    (&request, &estimate, reading.as_ref().map(|r| &r.tokens))
                )
                .await
            ) {
                timing.failed(round, "context_budget", &error.to_string());
                return Err(Failure::context(error));
            }
            timing.prepared(round, stages, assembly.projection, lap());
            timing.built(
                round,
                request.input.len(),
                request.instructions.as_ref().map_or(0, |text| text.len()),
            );
            self.observed(Observation {
                address: address.clone(),
                round,
                provider: &family,
                model: &request.model,
            });
            if let Some(cause) = self.halted(control) {
                return Err(Failure::stopped(cause, &prose));
            }
            attempt!(
                Operation::Assembly,
                composition.capture(&self.store, turn, round).await
            );
            attempt!(
                Operation::Assembly,
                self.witnessed(turn, round, absorbed, &request.input).await
            );
            announce(round, turn::activity::Phase::Requesting);
            self.stirred(strand, turn, turn::Motion::Requesting, None);
            let model = request.model.clone();
            self.samples.lock().unwrap().remove(strand);
            let reached = tokio::select! {
                cause = control.wait() => return Err(Failure::stopped(cause, &prose)),
                reached = provider.stream(request) => reached,
            };
            let stream = match reached {
                Ok(stream) => {
                    timing.reached(round);
                    stream
                }
                Err(error) => {
                    timing.failed(round, "http_response", &error);
                    return Err(Failure::provider(
                        error,
                        &prose,
                        Metadata {
                            provider: family.clone(),
                            model: model.clone(),
                            stage: Stage::Request,
                            round,
                        },
                    ));
                }
            };
            let Output {
                report,
                calls,
                completed,
                active,
                prose: speech,
            } = Driver {
                service: self,
                address: address.clone(),
                number: round,
                family: &family,
                model: &model,
                prose: &mut prose,
                timing: &mut timing,
                calls: Vec::new(),
                completed: None,
                active: None,
                span: None,
                sketch: None,
                summary: String::new(),
                speech: String::new(),
                seen: false,
                ledger: Default::default(),
            }
            .consume(stream, control)
            .await?;

            self.learn(strand, reading, &report);
            if !speech.is_empty() {
                last = Some(attempt!(
                    Operation::Persistence(Persistence::Assistant),
                    self.store
                        .place(santi_estate::Message {
                            tag: &crate::tag("msg"),
                            strand,
                            actor: crate::message::Role::Soul,
                            sender: &actor,
                            kind: crate::message::Kind::Text,
                            content: &crate::message::Content::text(&speech),
                            state: crate::message::State::Fixed,
                            request: false,
                            created: &crate::now(),
                        })
                        .await
                ));
                prose.clear();
            }

            if calls.is_empty() {
                if self.settlement(turn).is_none() {
                    break completed;
                }
                if self.replied(turn) {
                    continue;
                }
                let error = attempt!(
                    Operation::Admission(Admission::Execution),
                    self.incomplete(strand, turn, round).await
                );
                return Err(Failure::execution(error, &prose));
            }

            if self
                .invoke(
                    Invocation {
                        address: address.clone(),
                        round,
                        calls,
                        reply: last.as_ref(),
                        response: completed.as_deref(),
                        active,
                        prose: &prose,
                        timing: &timing,
                    },
                    control,
                )
                .await?
            {
                return Ok(Finish {
                    last,
                    response: completed,
                    settled: true,
                    pause: None,
                });
            }
            previous = completed;
        };

        Ok(Finish {
            last,
            response,
            settled: false,
            pause: None,
        })
    }
}
