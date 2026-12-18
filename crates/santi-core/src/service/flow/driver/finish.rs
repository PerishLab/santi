use crate::service::Service;
use crate::service::flow::failure::{Failure, Operation, Persistence};
use crate::{ingest::Source, message, stream};

pub(super) struct Pause {
    pub(super) content: message::Content,
    pub(super) source: Source,
}

pub(super) struct Finish {
    pub(super) last: Option<message::Placed>,
    pub(super) response: Option<String>,
    pub(super) settled: bool,
    pub(super) pause: Option<Pause>,
}

impl Finish {
    pub(super) fn paused(turn: &str, maintainer: &str, last: Option<message::Placed>) -> Self {
        let content = message::Content::text(format!(
            "<system_message>\nkind: soul_memory_pause\nturn: {turn}\nmaintenance_strand: {maintainer}\nstate: This turn paused because shared memory exceeds its allowance. Recorded history and tool results remain available.\n</system_message>"
        ));
        Self {
            last,
            response: None,
            settled: false,
            pause: Some(Pause {
                content,
                source: Source::new("soul_memory_pause").reference(turn),
            }),
        }
    }
}

impl Service {
    pub(super) async fn handoff(
        &self,
        strand: &str,
        turn: &str,
        rounds: usize,
        count: u64,
    ) -> Result<Pause, Failure> {
        let runtime = |error| Failure::runtime(Operation::Assembly, error, "");
        if count >= 3 {
            let fault = self.stalled(strand, turn, count).await.map_err(runtime)?;
            return Err(Failure::execution(fault, ""));
        }
        let source = Source::new(crate::budget::HANDOFF)
            .metadata(serde_json::json!({"handoffs": count + 1, "provider_rounds": rounds}));
        let content = message::Content::text(format!(
            "<system_message>\nkind: execution_pause\nturn: {turn}\nreason: provider_rounds\nprovider_rounds: {rounds}\nstrategy: handoff\ncompacted: false\nstate: Continue from the recorded history and tool results. No compact was performed. Do not repeat completed actions.\n</system_message>"
        ));
        Ok(Pause { content, source })
    }

    pub(super) async fn land(&self, strand: &str, turn: &str, finish: Finish) {
        let Finish {
            last,
            response,
            settled: _,
            pause,
        } = finish;
        if let Some(message) = last.as_ref() {
            self.publish(
                strand,
                stream::Payload::Message(crate::message::Beat::Completed {
                    turn: turn.to_string(),
                    message: message.clone(),
                }),
            );
        }
        let provider = match self.recovery(turn).await {
            Ok(provider) => provider,
            Err(error) => {
                self.bury(
                    strand,
                    turn,
                    Failure::runtime(Operation::Persistence(Persistence::Completion), error, ""),
                )
                .await;
                return;
            }
        };
        let metadata = provider.metadata();
        let draft = santi_estate::Finish {
            turn,
            reply: last.as_ref().map(|message| message.message.id.as_str()),
            provider: &metadata.provider,
            model: &metadata.model,
            response: response.as_deref(),
            occurred: &crate::now(),
        };
        let completed = if let Some(Pause { content, source }) = pause.as_ref() {
            self.store
                .handoff(
                    draft,
                    santi_estate::Arrival {
                        tag: &crate::tag("inbox"),
                        strand,
                        kind: message::Kind::System,
                        content,
                        source: Some(source),
                        created: &crate::now(),
                    },
                )
                .await
        } else {
            self.store.finish(draft).await
        };
        match completed {
            Ok(completion) => {
                self.dispatched().await;
                let turned = completion.event;
                let (label, text) = match turned {
                    Some(event) => (Some(event.label), Some(event.text)),
                    None => (None, None),
                };
                self.publish(
                    strand,
                    stream::Payload::Turn(crate::turn::Beat::Completed {
                        turn: turn.to_string(),
                        label,
                        text,
                    }),
                );
            }
            Err(error) => match self.store.stop(turn).await {
                Ok(Some(stop)) if stop.cause.is_some() => {
                    self.bury(strand, turn, Failure::stopped(stop.cause.unwrap(), ""))
                        .await
                }
                Ok(_) | Err(_) => {
                    self.bury(
                        strand,
                        turn,
                        Failure::runtime(
                            Operation::Persistence(Persistence::Completion),
                            error,
                            "",
                        ),
                    )
                    .await
                }
            },
        }
    }
}
