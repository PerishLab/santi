use super::{Drive, Service, drive::Outcome, failure::Cause};
use crate::{message, service::Config};
use santi_provider::{Metadata, Provider, Request, Streaming};
use std::sync::Arc;

const POKE: Drive<'static> = Drive {
    trigger: "strand_send",
    inbox: None,
    operation: "turn_completion_poke",
};

struct Stub;

#[async_trait::async_trait]
impl Provider for Stub {
    fn metadata(&self) -> Metadata {
        Metadata {
            provider: Arc::from("fixture"),
            model: "fixture".into(),
            budget: None,
        }
    }

    async fn stream(&self, _: Request) -> Result<Streaming, String> {
        Err("fixture has no provider execution".into())
    }
}

struct Fixture {
    service: Service,
    temp: tempfile::TempDir,
}

impl Fixture {
    async fn open() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let database = temp.path().join("santi.sqlite");
        crate::Store::bootstrap(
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
            Arc::new(Stub),
        )
        .await
        .unwrap();
        Self { service, temp }
    }

    async fn strand(&self) -> String {
        self.service.weave().await.unwrap().strand.id
    }

    async fn poke(&self, id: &str) -> Outcome {
        self.service
            .poke(id, POKE.trigger, POKE.inbox, POKE.operation)
            .await
    }

    async fn core(&self) -> keel::Core<keel::adapt::db::Sqlite> {
        let path = self.temp.path().join("santi.sqlite");
        keel::bind(
            santi_estate::graph(),
            keel::adapt::db::Sqlite::file(path).await.unwrap(),
        )
        .await
        .unwrap()
    }

    async fn corrupt(&self, unit: &str, tag: &str, field: &str) {
        let core = self.core().await;
        let row = core
            .one(&keel::form(unit).when("tag", keel::Op::Eq, tag))
            .await
            .unwrap()
            .unwrap();
        core.set(unit, row.key(), &[(field, "{")]).await.unwrap();
    }
}

fn unsaved(outcome: Outcome) {
    let Outcome::Failed(error) = outcome else {
        panic!("expected persistence failure")
    };
    assert_eq!(error.code, crate::catalog::UNSAVED.code);
    assert!(error.incident.is_none());
}

#[tokio::test]
async fn retirement() {
    let fixture = Fixture::open().await;
    let service = &fixture.service;
    let id = fixture.strand().await;
    assert!(matches!(fixture.poke(&id).await, Outcome::Idle));
    let observed = service.store.strand(&id).await.unwrap().unwrap();
    service.retire(&id).await.unwrap();
    assert_eq!(service.retirement(&id).await.unwrap().unwrap().id, id);
    assert!(matches!(fixture.poke(&id).await, Outcome::Idle));
    assert!(matches!(
        service.proceed(observed.clone(), POKE).await,
        Outcome::Idle
    ));
    assert_eq!(service.strained().await, 0);
    assert!(!service.degraded());

    unsaved(fixture.poke("unrelated").await);
    assert!(service.degraded());
    assert!(matches!(fixture.poke(&id).await, Outcome::Idle));
    assert!(matches!(
        service.proceed(observed, POKE).await,
        Outcome::Idle
    ));
    assert_eq!(service.strained().await, 0);
    assert!(service.degraded());
}

#[tokio::test]
async fn exclusions() {
    let fixture = Fixture::open().await;
    let service = &fixture.service;
    let id = fixture.strand().await;
    service.retire(&id).await.unwrap();
    for (operation, inbox) in [
        ("cold_start_resume", None),
        ("operator_redrive", None),
        ("ingest_poke", Some("accepted")),
        (POKE.operation, Some("accepted")),
    ] {
        unsaved(service.poke(&id, POKE.trigger, inbox, operation).await);
    }
    unsaved(service.poke(&id, "system", None, POKE.operation).await);
    unsaved(
        service
            .stumbled(&id, POKE, Cause::Other("read failed".into()))
            .await,
    );
    let refusal = santi_estate::Refusal {
        inbox: "accepted".into(),
        effect: "unsettled".into(),
        state: "unknown".into(),
    };
    let error = service.declined(&id, POKE, refusal).await;
    assert_eq!(error.code, crate::catalog::UNSAVED.code);
    assert!(service.degraded());
}

#[tokio::test]
async fn damaged() {
    let fixture = Fixture::open().await;
    let id = crate::tag("strand");
    let strand = fixture.service.weave().await.unwrap().strand;
    let core = fixture.core().await;
    let soul = core
        .one(&keel::form("Soul").when("tag", keel::Op::Eq, &strand.soul))
        .await
        .unwrap()
        .unwrap();
    core.put(
        "Retirement",
        &[
            ("tag", &id),
            ("soul", &soul.key().to_string()),
            ("ended", &crate::now()),
            ("jobs", "{"),
            ("messages", "0"),
            ("turns", "0"),
        ],
    )
    .await
    .unwrap();
    assert!(fixture.service.retirement(&id).await.is_err());
    unsaved(fixture.poke(&id).await);
    assert!(fixture.service.degraded());
}

#[tokio::test]
async fn unreadable() {
    let fixture = Fixture::open().await;
    let id = fixture.strand().await;
    fixture.corrupt("Strand", &id, "state").await;
    assert!(fixture.service.store.strand(&id).await.is_err());
    let Outcome::Failed(error) = fixture.poke(&id).await else {
        panic!("read failure must be reported")
    };
    assert!(error.incident.is_some());
    assert_eq!(fixture.service.strained().await, 1);
    assert!(fixture.service.degraded());
}

#[tokio::test]
async fn persistence() {
    let fixture = Fixture::open().await;
    let service = &fixture.service;
    let id = fixture.strand().await;
    let stale = fixture.strand().await;
    service.retire(&stale).await.unwrap();
    let cause = || Cause::Strand("strand not found".into());
    let Outcome::Failed(fault) = service.stumbled(&id, POKE, cause()).await else {
        panic!("live owner must keep its incident")
    };
    let incident = fault.incident.unwrap();
    assert!(matches!(fixture.poke(&id).await, Outcome::Held(_)));
    assert!(matches!(fixture.poke(&stale).await, Outcome::Idle));
    assert_eq!(service.strained().await, 1);
    assert!(service.degraded());
    fixture
        .corrupt("StrandIncident", &incident, "context")
        .await;
    unsaved(service.stumbled(&id, POKE, cause()).await);
}

#[tokio::test]
async fn continuation() {
    let fixture = Fixture::open().await;
    let service = &fixture.service;
    let id = fixture.strand().await;
    let draft = santi_estate::Arrival {
        strand: &id,
        tag: "pending",
        kind: message::Kind::Text,
        content: &message::Content::text("continue"),
        source: None,
        created: &crate::now(),
    };
    service.store.accept(draft, 500).await.unwrap();
    assert!(service.retire(&id).await.is_err());
    let Outcome::Started(turn) = fixture.poke(&id).await else {
        panic!("pending input must start a turn")
    };
    let status = service.receipt("pending").await.unwrap().unwrap();
    assert_eq!(status.transitions[1].turn.as_ref(), Some(&turn.id));
    assert!(service.store.inboxes(&id).await.unwrap().is_empty());
    assert!(!service.degraded());
}
