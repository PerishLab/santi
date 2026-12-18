use santi_provider::{Item, Tool};

use crate::assembly::timeline;
use crate::service::Service;

pub(super) struct Assembly {
    pub input: Vec<Item>,
    pub projection: timeline::Projection,
    pub tools: Vec<Tool>,
    pub settlement: Option<String>,
}

impl Service {
    pub(super) async fn assembly(
        &self,
        strand: &str,
        turn: &str,
        pending: &[crate::message::Placed],
        instructions: &str,
    ) -> Result<Assembly, String> {
        let history = timeline::history(&self.store, strand).await?;
        let settlement = self.settlement(turn);
        let crowded = self.crowding(strand, &history, instructions).await?;
        let maintaining = settlement.is_some() || crowded.is_some();
        let mut input = history.input;
        input.extend(pending.iter().filter_map(timeline::projected));
        for detail in settlement.iter().chain(&crowded) {
            input.push(Item::Message {
                role: "system".to_string(),
                content: detail.clone(),
            });
        }
        Ok(Assembly {
            input,
            projection: history.projection,
            tools: self.available(strand, maintaining).await?,
            settlement: if crowded.is_some() { None } else { settlement },
        })
    }

    async fn crowding(
        &self,
        strand: &str,
        history: &timeline::History,
        instructions: &str,
    ) -> Result<Option<String>, String> {
        let provider = self.current(strand).await?;
        let mut input = history.input.clone();
        input.extend(self.pending(strand).await?);
        let request = self.ordinary((provider.as_ref(), strand), input, instructions.into())?;
        Ok(Self::room(self.measured(
            provider.as_ref(),
            &history.slots,
            &request,
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Store, message, service::Config, turn};
    use santi_provider::{Metadata, Provider, Request, Streaming};
    use std::sync::Arc;

    struct Meter;

    #[async_trait::async_trait]
    impl Provider for Meter {
        fn metadata(&self) -> Metadata {
            Metadata {
                provider: Arc::from("fixture"),
                model: "fixture".into(),
                budget: Some(santi_provider::Cap {
                    bytes: 200_000,
                    maintenance: 300_000,
                    source: "test".into(),
                }),
            }
        }

        fn prepare(&self, mut request: Request) -> Result<Request, String> {
            request.input.push(Item::Boundary);
            Ok(request)
        }

        async fn stream(&self, _: Request) -> Result<Streaming, String> {
            panic!("assembly does not stream")
        }
    }

    async fn open() -> (tempfile::TempDir, Service, String) {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("santi.sqlite");
        Store::bootstrap(
            &database,
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        )
        .await
        .unwrap();
        let service = Service::open(
            "fixture/model/execution",
            Config {
                database: database.display().to_string(),
                runtime: temp.path().join("runtime").display().to_string(),
                execution: temp.path().join("execution").display().to_string(),
                bind: None,
                constitution: None,
                environment: Default::default(),
            },
            Arc::new(Meter),
        )
        .await
        .unwrap();
        let strand = service.weave().await.unwrap().strand.id;
        (temp, service, strand)
    }

    async fn seed(store: &Store, strand: &str) -> Result<(), String> {
        for tag in ["first", "second", "live"] {
            store
                .place(santi_estate::Message {
                    tag,
                    strand,
                    actor: message::Role::System,
                    sender: "santi",
                    kind: message::Kind::Text,
                    content: &message::Content::text(tag),
                    state: message::State::Fixed,
                    request: true,
                    created: &crate::now(),
                })
                .await?;
        }
        store
            .condense(santi_estate::Compact {
                tag: "compact_test",
                strand,
                head: "first",
                last: "second",
                summary: "摘要",
                metadata: None,
                expected: None,
                created: &crate::now(),
            })
            .await?;
        store
            .start(santi_estate::Turn {
                tag: "turn_test",
                strand,
                trigger: turn::Trigger::System,
                from: 3,
                created: &crate::now(),
            })
            .await?;
        Ok(())
    }

    async fn enqueue(store: &Store, strand: &str, text: &str) -> Result<(), String> {
        store
            .accept(
                crate::Arrival {
                    tag: &crate::tag("inbox"),
                    strand,
                    kind: message::Kind::Text,
                    content: &message::Content::text(text),
                    source: None,
                    created: &crate::now(),
                },
                500,
            )
            .await?;
        Ok(())
    }

    fn content(item: &Item) -> &str {
        let Item::Message { content, .. } = item else {
            panic!("unexpected item")
        };
        content
    }

    #[tokio::test]
    async fn sampling() -> Result<(), String> {
        let (_temp, service, strand) = open().await;
        let store = &service.store;
        let turn = "turn_test";
        seed(store, &strand).await?;
        service.remember(turn, Arc::new(Meter));
        enqueue(store, &strand, "selected").await?;
        let intake = store.intake(&strand, turn, &crate::now()).await?.unwrap();
        let selected = &intake.messages()[0].message.id;
        let wording = service.wording(&strand).await?;
        let first = service
            .assembly(&strand, turn, intake.messages(), &wording)
            .await?;
        assert_eq!(first.tools, crate::service::tools::tools());
        assert_eq!(first.input.len(), 3);
        assert!(content(&first.input[0]).contains("摘要"));
        assert_eq!(content(&first.input[1]), "[message live]\nlive");
        assert_eq!(
            content(&first.input[2]),
            format!("[message {selected}]\nselected")
        );

        enqueue(store, &strand, &"x".repeat(200_000)).await?;
        let (gauge, request, _) = service.metered(&strand, true, &Meter).await?;
        assert_eq!((gauge.held, gauge.settled), (1, 6));
        assert_eq!(content(&request.input[2]), "selected");
        assert_eq!(content(&request.input[3]).len(), 200_000);
        assert!(matches!(request.input[4], Item::Boundary));
        assert!(content(&request.input[5]).contains("kind: context_budget"));
        let crowded = Service::room(gauge).unwrap();
        let trial = service
            .assembly(&strand, turn, intake.messages(), &wording)
            .await?;
        assert_eq!(trial.tools, crate::service::tools::maintenance());
        assert_eq!(trial.input.len(), 4);
        assert_eq!(content(&trial.input[2]), content(&first.input[2]));
        assert_eq!(content(&trial.input[3]), crowded);

        assert!(store.absorb(&intake).await?);
        service.press(turn);
        let next = service.assembly(&strand, turn, &[], &wording).await?;
        assert_eq!(next.input.len(), 5);
        assert_eq!(content(&next.input[2]), content(&first.input[2]));
        assert_eq!(content(&next.input[3]), service.settlement(turn).unwrap());
        assert_eq!(
            content(&next.input[4]),
            service.crowded(&strand).await?.unwrap()
        );
        assert!(next.settlement.is_none());
        assert_eq!(next.tools, service.offers(&strand, Some(turn)).await?);
        Ok(())
    }
}
