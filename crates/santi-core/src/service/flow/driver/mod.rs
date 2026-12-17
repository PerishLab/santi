mod assemble;
mod intake;
use futures_util::StreamExt;
use santi_provider::{Call, Event, Streaming, Trace};

use super::super::{Service, address::Address, text::delta, timing, timing::named};
use super::failure::{Failure, Metadata, Operation, Persistence, Stage};
use crate::service::interrupt::Control;
use crate::{thinking, turn};

mod conduct;
mod finish;
mod invoke;
mod maintenance;
mod round;
mod run;

struct Output {
    report: thinking::Round,
    calls: Vec<Call>,
    completed: Option<String>,
    active: Option<String>,
    prose: String,
}

struct Driver<'a, 'turn> {
    service: &'a Service,
    address: Address<&'a str>,
    number: usize,
    family: &'a str,
    model: &'a str,
    prose: &'a mut String,
    timing: &'a mut timing::Turn<'turn>,
    calls: Vec<Call>,
    completed: Option<String>,
    active: Option<String>,
    span: Option<thinking::Span>,
    sketch: Option<thinking::Span>,
    summary: String,
    speech: String,
    seen: bool,
    ledger: round::Ledger,
}

impl Driver<'_, '_> {
    fn activity(&self, phase: turn::activity::Phase, call: Option<String>) {
        self.service.activity.update(
            self.address.strand,
            turn::activity::Current {
                turn: self.address.turn.to_string(),
                round: self.number,
                phase,
                call,
            },
        );
    }

    async fn consume(
        mut self,
        mut stream: Streaming,
        control: &Control,
    ) -> Result<Output, Failure> {
        loop {
            let event = tokio::select! {
                cause = control.wait() => return Err(Failure::stopped(cause, self.prose)),
                event = stream.next() => event,
            };
            let Some(event) = event else {
                self.filed().await?;
                break;
            };
            let Some(event) = self.received(event).await? else {
                continue;
            };
            self.recorded(&event);
            if self.handled(event).await? {
                break;
            }
        }
        Ok(Output {
            report: self.ledger.round,
            calls: self.calls,
            completed: self.completed,
            active: self.active,
            prose: self.speech,
        })
    }

    async fn received(&mut self, event: Result<Event, String>) -> Result<Option<Event>, Failure> {
        match event {
            Ok(Event::Traced(Trace::Received(receipt))) => {
                self.ledger.received(receipt);
                self.progressed(self.active.clone()).await?;
                Ok(None)
            }
            Ok(Event::Traced(Trace::Reported(report))) => {
                self.ledger.reported(report);
                Ok(None)
            }
            Ok(Event::Traced(trace)) => {
                self.timing.traced(self.number, trace);
                Ok(None)
            }
            Ok(event) => Ok(Some(event)),
            Err(error) => {
                self.timing.failed(self.number, "sse_event", &error);
                self.filed().await?;
                let result =
                    self.service
                        .abandon(self.address.strand, &mut self.span, error.clone());
                let result = result.await;
                self.runtime(Operation::Persistence(Persistence::Thinking), result)?;
                Err(self.faulted(error, Stage::Stream))
            }
        }
    }

    fn recorded(&mut self, event: &Event) {
        if !self.seen {
            self.seen = true;
            self.timing.first(self.number, named(event));
        }
    }

    async fn handled(&mut self, event: Event) -> Result<bool, Failure> {
        match event {
            Event::Traced(_) => Ok(false),
            Event::Started { response } | Event::Working { response } => {
                self.progressed(response).await
            }
            Event::Retained(state) => {
                self.ledger.retained(state);
                Ok(false)
            }
            Event::Thinking(delta) => {
                self.activity(turn::activity::Phase::Responding, None);
                self.summary.push_str(&delta);
                self.sketched().await?;
                Ok(false)
            }
            Event::Thought(summary) => {
                self.activity(turn::activity::Phase::Responding, None);
                self.summary = summary;
                self.sketched().await?;
                Ok(false)
            }
            Event::Text(delta) => {
                self.ledger.spoke(&delta);
                self.delta(delta).await?;
                Ok(false)
            }
            Event::Called(call) => {
                self.called(call).await?;
                Ok(false)
            }
            Event::Completed { response } => self.complete(response).await,
            Event::Failed(error) => Err(self.failed(error).await),
        }
    }

    async fn progressed(&mut self, response: Option<String>) -> Result<bool, Failure> {
        self.active = response.clone();
        self.activity(turn::activity::Phase::Responding, None);
        let result = self.service.tend(crate::service::thinking::Progress {
            strand: self.address.strand,
            turn: self.address.turn,
            current: &mut self.span,
            summary: &mut self.sketch,
            response: response.clone(),
        });
        let result = result.await;
        self.runtime(Operation::Persistence(Persistence::Thinking), result)?;
        self.ledger.anchored(self.span.as_ref());
        self.service.stirred(
            self.address.strand,
            self.address.turn,
            turn::Motion::Thinking,
            response,
        );
        Ok(false)
    }

    async fn sketched(&mut self) -> Result<(), Failure> {
        let result =
            self.service
                .summarize(self.address.strand, &mut self.sketch, self.summary.clone());
        let result = result.await;
        self.runtime(Operation::Persistence(Persistence::Thinking), result)
    }

    async fn delta(&mut self, delta: String) -> Result<(), Failure> {
        if !delta.is_empty() {
            self.activity(turn::activity::Phase::Generating, None);
        }
        let update = delta::Update {
            address: self.address.clone(),
            prose: self.prose,
            speech: &mut self.speech,
            timing: self.timing,
            round: self.number,
            span: &mut self.span,
            active: &self.active,
        };
        let result = self.service.spoken(delta, update);
        let result = result.await;
        self.runtime(Operation::Persistence(Persistence::Text), result)
    }

    async fn called(&mut self, call: Call) -> Result<(), Failure> {
        self.activity(turn::activity::Phase::Calling, Some(call.call.clone()));
        self.timing.called(self.number, &call.name);
        self.ledger.called(&call.name);
        let result = self.service.conclude(
            self.address.strand,
            &mut self.span,
            thinking::Reason::Called,
        );
        let result = result.await;
        self.runtime(Operation::Persistence(Persistence::Thinking), result)?;
        self.service.stirred(
            self.address.strand,
            self.address.turn,
            turn::Motion::Calling,
            self.active.clone(),
        );
        self.calls.push(call);
        Ok(())
    }

    async fn complete(&mut self, response: Option<String>) -> Result<bool, Failure> {
        self.timing.completed(self.number);
        self.active = response.clone();
        self.filed().await?;
        let result = self.service.conclude(
            self.address.strand,
            &mut self.span,
            thinking::Reason::Finished,
        );
        let result = result.await;
        self.runtime(Operation::Persistence(Persistence::Thinking), result)?;
        self.completed = response;
        Ok(true)
    }

    async fn failed(&mut self, error: String) -> Failure {
        self.timing.failed(self.number, "provider_response", &error);
        if let Err(failure) = self.filed().await {
            return failure;
        }
        let result = self
            .service
            .abandon(self.address.strand, &mut self.span, error.clone());
        let result = result.await;
        match self.runtime(Operation::Persistence(Persistence::Thinking), result) {
            Ok(()) => self.faulted(error, Stage::Response),
            Err(failure) => failure,
        }
    }

    async fn filed(&mut self) -> Result<(), Failure> {
        let Some((anchor, round)) = self.ledger.due() else {
            return Ok(());
        };
        let result = self.service.file(self.address.strand, &anchor, round);
        let result = result.await;
        self.runtime(Operation::Persistence(Persistence::Thinking), result)
    }

    fn runtime<T>(&self, operation: Operation, result: Result<T, String>) -> Result<T, Failure> {
        result.map_err(|error| Failure::runtime(operation, error, self.prose.as_str()))
    }

    fn faulted(&self, error: String, stage: Stage) -> Failure {
        Failure::provider(
            error,
            self.prose,
            Metadata {
                provider: self.family.to_string(),
                model: self.model.to_string(),
                stage,
                round: self.number,
            },
        )
    }
}
