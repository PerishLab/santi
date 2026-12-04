use super::*;
use santi_core::message;
use santi_estate::{Arrival, Capability, Job, Prepared, Transition};

async fn terminal(
    store: &santi_core::Store,
    strand: &santi_core::strand::Strand,
    suffix: &str,
    state: job::State,
) -> String {
    let capability = format!("capability_{suffix}");
    store
        .grant(Capability {
            digest: &capability,
            expires: 10_000,
            soul: &strand.soul,
            strand: &strand.id,
            turn: "turn_http",
            call: "call_http",
            effect: "effect_http",
            created: "2026-07-28T00:00:00.000Z",
        })
        .await
        .expect("capability");
    let tag = format!("job_{suffix}");
    let request = format!("request_{suffix}");
    let stamp = format!("stamp_{suffix}");
    let supervisor = format!("santi-{suffix}.service");
    let Prepared::New(record) = store
        .submit(
            &capability,
            Job {
                environment: None,
                tag: &tag,
                description: "terminal notification probe",
                command: "true",
                cwd: None,
                timeout: 30,
                limit: 1024,
                remind: None,
                notify: true,
                digest: &request,
                generation: &stamp,
                supervisor: &supervisor,
                created: "2026-07-28T00:00:00.000Z",
            },
            0,
        )
        .await
        .expect("prepare")
    else {
        panic!("new job");
    };
    store
        .claim(&record.job.id, "2026-07-28T00:00:00.000Z")
        .await
        .expect("accept");
    store
        .transit(
            &tag,
            Transition {
                reason: Some("observed terminal"),
                exit: Some(1),
                ..Transition::new(state, "2026-07-28T00:01:00.000Z")
            },
        )
        .await
        .expect("terminal");
    tag
}

#[tokio::test]
async fn notification() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (service, strand, store) = fixture::prepare(
        &temp,
        Arc::new(Fake {
            launches: Mutex::new(0),
        }),
    )
    .await;
    let states = [
        job::State::Succeeded,
        job::State::Failed,
        job::State::Timeout,
        job::State::Cancelled,
        job::State::Unknown,
    ];
    for (index, state) in states.iter().enumerate() {
        let tag = terminal(&store, &strand, &format!("terminal_{index}"), state.clone()).await;
        service
            .ack(&strand.soul, &tag)
            .await
            .expect("ack after delivery");
        let record = store.tracked(&tag).await.expect("record").expect("job");
        assert_eq!(&record.job.state, state);
        assert!(record.notified.is_some());
        assert!(record.job.acknowledged.is_some());
        assert!(
            store
                .unnotified(10)
                .await
                .expect("unnotified")
                .iter()
                .all(|held| held.job.id != tag)
        );
    }
    assert_eq!(
        store.inboxes(&strand.id).await.expect("inbox").len(),
        states.len()
    );
}

#[tokio::test]
async fn notify() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (service, strand, store) = fixture::prepare(
        &temp,
        Arc::new(Fake {
            launches: Mutex::new(0),
        }),
    )
    .await;
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-santi-job-capability",
        fixture::CAPABILITY.parse().expect("capability header"),
    );
    let (_, Json(created)) = Jobs(service)
        .create(
            headers,
            Creation {
                description: "notify flag".to_string(),
                command: "true".to_string(),
                cwd: None,
                timeout: Some(30),
                limit: Some(1024),
                remind: None,
                notify: Some(true),
            },
        )
        .await
        .unwrap_or_else(|error| panic!("create failed: {}", error.message()));
    assert!(
        store
            .tracked(&created.job.id)
            .await
            .expect("record")
            .expect("job")
            .notify
    );
    assert_eq!(created.job.origin.strand, strand.id);
}

#[tokio::test]
async fn refuses() {
    let temp = tempfile::tempdir().expect("temp dir");
    let (service, strand, store) = fixture::prepare(
        &temp,
        Arc::new(Fake {
            launches: Mutex::new(0),
        }),
    )
    .await;
    let tag = terminal(&store, &strand, "capacity", job::State::Succeeded).await;
    for index in 0..500 {
        let inbox = format!("inbox_{index}");
        let content = message::Content::text("pending input");
        store
            .accept(
                Arrival {
                    tag: &inbox,
                    strand: &strand.id,
                    kind: message::Kind::Text,
                    content: &content,
                    source: None,
                    created: "2026-07-28T00:00:00.000Z",
                },
                1000,
            )
            .await
            .expect("inbox");
    }
    let error = service
        .ack(&strand.soul, &tag)
        .await
        .expect_err("ack must refuse while notice cannot be queued");
    assert!(error.contains("not yet durably recorded"));
    let record = store.tracked(&tag).await.expect("record").expect("job");
    assert_eq!(record.job.state, job::State::Succeeded);
    assert!(record.notified.is_none());
    assert!(record.job.acknowledged.is_none());
    assert_eq!(store.inboxes(&strand.id).await.expect("inbox").len(), 500);
}
