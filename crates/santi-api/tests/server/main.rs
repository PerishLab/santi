use std::sync::Arc;

use async_trait::async_trait;
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use futures_util::stream;
use santi_api::{Problem, Resolution, effect, send, settle};
use santi_core::service::{self, Service};
use santi_core::{Ruled, budget, drive, effect, engine, message};
use santi_estate::{Arrival, Begin, Call, Effect, Opening, Strand};
use santi_provider::{Cap, Event, Metadata, Provider, Request, Streaming};

struct Budgeted;

struct Driver;

#[async_trait]
impl Provider for Budgeted {
    fn metadata(&self) -> Metadata {
        Metadata {
            provider: Arc::from("budgeted-provider"),
            model: "budgeted-model".to_string(),
            budget: Some(Cap {
                bytes: 1,
                maintenance: 2,
                source: "test".to_string(),
            }),
        }
    }

    async fn stream(&self, _: Request) -> Result<Streaming, String> {
        Ok(Box::pin(stream::iter(vec![Ok(Event::Completed {
            response: None,
        })])))
    }
}

#[async_trait]
impl Provider for Driver {
    fn metadata(&self) -> Metadata {
        Metadata {
            provider: Arc::from("driver-provider"),
            model: "driver-model".to_string(),
            budget: None,
        }
    }

    async fn stream(&self, _: Request) -> Result<Streaming, String> {
        Ok(Box::pin(stream::iter(vec![Ok(Event::Completed {
            response: None,
        })])))
    }
}

mod openapi {
    #[test]
    fn usage() {
        let document = santi_api::openapi().expect("export openapi");
        let root: serde_json::Value = serde_json::from_str(&document).expect("openapi json");
        let usage = &root["components"]["schemas"]["thinking.Usage"];
        let properties = &usage["properties"];
        assert!(properties["cache_write"].is_object(), "{usage}");
        assert_eq!(properties["cache_write"], properties["cached"]);
        assert!(properties.get("written").is_none());
        assert!(
            !usage["required"]
                .as_array()
                .is_some_and(|fields| fields.iter().any(|field| field == "cache_write"))
        );
    }

    fn refs(value: &serde_json::Value, root: &serde_json::Value) {
        if let Some(reference) = value.get("$ref").and_then(|reference| reference.as_str()) {
            let pointer = reference.strip_prefix('#').expect("local ref");
            assert!(root.pointer(pointer).is_some(), "dangling ref {reference}");
        }
        match value {
            serde_json::Value::Object(fields) => {
                for field in fields.values() {
                    refs(field, root);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    refs(item, root);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn lists() {
        let document = santi_api::openapi().expect("export openapi");
        assert!(document.contains("/api/v1/errors/{scope_kind}/{scope_id}"));
        assert!(document.contains("/api/v1/errors/events"));
        assert!(document.contains("/api/v1/strands/{strand}/drive"));
        assert!(document.contains("/api/v1/souls/{soul}/inference"));
        assert!(document.contains("/api/v1/strands/{strand}/inference"));
        assert!(document.contains("inference.Reading"));
        assert!(document.contains("inference.Declaration"));
        assert!(document.contains("inference.Source"));
        assert!(document.contains("/api/v1/souls/{soul}/active-turns"));
        assert!(document.contains("/api/v1/receipts/{inbox}"));
        assert!(document.contains("/api/v1/effects/{effect}"));
        assert!(document.contains("/api/v1/effects/{effect}/resolve"));
        assert!(document.contains("/api/v1/effects/{effect}/trace"));
        assert!(document.contains("/api/v1/jobs/{job}/logs"));
        assert!(document.contains("/api/v1/query"));
        assert!(document.contains("job.Query"));
        assert!(document.contains("job.QueryRequest"));
        let root: serde_json::Value = serde_json::from_str(&document).expect("openapi json");
        let query = root
            .pointer("/paths/~1api~1v1~1query/post/responses/200/content/application~1json/schema")
            .expect("query 200 schema");
        assert!(query.get("$ref").is_some(), "{query}");
        refs(&root, &root);
        assert!(document.contains("job.Accepted"));
        assert!(document.contains("trace.Record"));
        assert!(document.contains("ingest.Receipt"));
        assert!(document.contains("/api/v1/turn-events/stream"));
        assert!(
            serde_json::from_str::<serde_json::Value>(&document).expect("openapi json")["paths"]
                ["/api/v1/turns/{turn}"]["get"]
                .is_object(),
            "exact turn read not registered"
        );
        assert!(document.contains("/api/v1/turns/{turn}/stop"));
        assert!(document.contains("turn.Stop"));
        assert!(document.contains("active.Projection"));
        assert!(document.contains("event.Batch"));
        assert!(document.contains("request"));
        assert!(document.contains("downstream_bearer"));
        assert!(!document.contains("credential_env"));
    }
}

mod effects {
    use super::*;

    #[tokio::test]
    async fn roundtrip() {
        let temp = tempfile::tempdir().expect("temp dir");
        let database = temp.path().join("santi.sqlite");
        let store = support::bootstrap(&database).await;
        store
            .seed(santi_core::GENESIS, &santi_core::now())
            .await
            .expect("seed");
        let strand = store
            .weave(Strand {
                tag: "ss_effect",
                soul: santi_core::GENESIS,
                label: None,
                parent: None,
                fork: None,
                inference: None,
                created: &santi_core::now(),
            })
            .await
            .expect("create strand");
        let inbox = "inbox_effect";
        store
            .accept(
                Arrival {
                    tag: inbox,
                    strand: &strand.id,
                    kind: message::Kind::Text,
                    content: &message::Content::text("run effect"),
                    source: None,
                    created: &santi_core::now(),
                },
                500,
            )
            .await
            .expect("enqueue");
        let Opening::Started(started) = store
            .drain(Begin {
                turn: "turn_effect",
                strand: &strand.id,
                trigger: santi_core::turn::Trigger::Send,
                actor: santi_core::SYSTEM,
                created: &santi_core::now(),
            })
            .await
            .expect("start turn")
        else {
            panic!("turn did not start");
        };
        let (_, effect) = store
            .invoke(
                Call {
                    tag: "call_api_effect",
                    turn: &started.turn.id,
                    tool: "shell",
                    arguments: &serde_json::json!({"command": "printf api"}),
                    created: &santi_core::now(),
                },
                Some(Effect {
                    tag: "effect_api",
                    turn: &started.turn.id,
                    call: Some("call_api_effect"),
                    kind: "shell",
                    metadata: None,
                    created: &santi_core::now(),
                }),
            )
            .await
            .expect("append effect");
        let effect = effect.expect("effect").id;
        store
            .dispatching(&effect, &santi_core::now())
            .await
            .expect("open dispatch window");
        drop(store);

        let service = Service::open(
            "fixture/model/execution",
            service::Config {
                database: database.display().to_string(),
                runtime: temp.path().join("runtime").display().to_string(),
                execution: temp.path().join("execution").display().to_string(),
                bind: Some("127.0.0.1:0".to_string()),
                constitution: None,
                environment: Default::default(),
            },
            Arc::new(Driver),
        )
        .await
        .expect("restart service");

        let queried = santi_api::effect(State(service.clone()), Path(effect.clone())).await;
        let Json(queried) = match queried {
            Ok(queried) => queried,
            Err(error) => panic!(
                "effect query failed with {}: {}",
                error.code(),
                error.message()
            ),
        };
        assert_eq!(queried.effect.state, effect::State::Unknown);
        assert_eq!(queried.receipts, vec![inbox.to_string()]);

        let error = settle(
            State(service.clone()),
            Path(effect.clone()),
            Json(Resolution {
                outcome: effect::Outcome::Applied,
                evidence: "   ".to_string(),
            }),
        )
        .await
        .expect_err("blank evidence must be rejected");
        assert_eq!(error.status(), StatusCode::BAD_REQUEST);

        let resolved = settle(
            State(service),
            Path(effect),
            Json(Resolution {
                outcome: effect::Outcome::Applied,
                evidence: "operator found the target marker".to_string(),
            }),
        )
        .await;
        let Json(resolved) = match resolved {
            Ok(resolved) => resolved,
            Err(error) => panic!(
                "effect resolution failed with {}: {}",
                error.code(),
                error.message()
            ),
        };
        assert_eq!(
            resolved.effect.state,
            effect::State::Settled(effect::Outcome::Applied)
        );
    }
}

mod alarms;
mod environment;
mod jobs;
mod recovery;
mod store;
mod support;

mod retire;

mod history;

fn status(message: &str) -> StatusCode {
    Problem::service(message.to_string()).status()
}
