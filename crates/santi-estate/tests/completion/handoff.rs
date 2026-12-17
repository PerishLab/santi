use super::*;
use santi_estate::Arrival;

#[tokio::test]
async fn atomic() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("estate.sqlite");
    let store = bootstrap(&path).await;
    store.seed("soul_test", FIRST).await.unwrap();
    support::strand(&store, "strand_complete", None).await;
    support::turn(&store, "turn_complete", "strand_complete").await;
    let content = message::Content::text("kind: execution_pause\nturn: turn_complete");
    let source = santi_model::ingest::Source::new("execution_pause").reference("turn_complete");
    let draft = || Finish {
        turn: "turn_complete",
        reply: None,
        provider: "test",
        model: "test",
        response: None,
        occurred: LATER,
    };
    let inbox = Arrival {
        tag: "inbox_pause",
        strand: "strand_complete",
        kind: message::Kind::System,
        content: &content,
        source: Some(&source),
        created: LATER,
    };
    let mut wrong = inbox.clone();
    wrong.strand = "missing_strand";
    assert!(store.handoff(draft(), wrong).await.is_err());
    assert_eq!(
        store.turn("turn_complete").await.unwrap().unwrap().status,
        turn::Status::Running
    );
    assert!(store.inboxes("strand_complete").await.unwrap().is_empty());
    support::strand(&store, "strand_other", None).await;
    let mut collision = inbox.clone();
    collision.strand = "strand_other";
    store.accept(collision, 500).await.unwrap();
    assert!(store.handoff(draft(), inbox.clone()).await.is_err());
    assert_eq!(
        store.turn("turn_complete").await.unwrap().unwrap().status,
        turn::Status::Running
    );
    assert!(store.inboxes("strand_complete").await.unwrap().is_empty());
    let mut inbox = inbox;
    inbox.tag = "inbox_resume";
    store.handoff(draft(), inbox.clone()).await.unwrap();
    assert_eq!(
        store.turn("turn_complete").await.unwrap().unwrap().status,
        turn::Status::Completed
    );
    drop(store);
    let store = Store::open(&path).await.unwrap();
    assert!(store.handoff(draft(), inbox).await.is_err());
    assert_eq!(store.inboxes("strand_complete").await.unwrap().len(), 1);
    let pending = store.receipt("inbox_resume").await.unwrap().unwrap();
    assert_eq!(pending.state, receipt::State::Accepted);
}

#[tokio::test]
async fn cancellation() {
    let temp = tempfile::tempdir().unwrap();
    let store = bootstrap(temp.path().join("estate.sqlite")).await;
    store.seed("soul_test", FIRST).await.unwrap();
    support::strand(&store, "strand_complete", None).await;
    support::turn(&store, "turn_complete", "strand_complete").await;
    store
        .halt("turn_complete", turn::Cause::Operator, LATER)
        .await
        .unwrap();
    let content = message::Content::text("paused");
    let result = store
        .handoff(
            Finish {
                turn: "turn_complete",
                reply: None,
                provider: "test",
                model: "test",
                response: None,
                occurred: LATER,
            },
            Arrival {
                tag: "inbox_pause",
                strand: "strand_complete",
                kind: message::Kind::System,
                content: &content,
                source: None,
                created: LATER,
            },
        )
        .await;
    assert!(result.is_err());
    assert!(store.inboxes("strand_complete").await.unwrap().is_empty());
}

fn begin(turn: &str) -> santi_estate::Begin<'_> {
    santi_estate::Begin {
        turn,
        strand: "strand_complete",
        actor: "santi",
        trigger: turn::Trigger::Send,
        created: FIRST,
    }
}

#[tokio::test]
async fn restart() {
    for committed in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("estate.sqlite");
        let store = bootstrap(&path).await;
        store.seed("soul_test", FIRST).await.unwrap();
        support::strand(&store, "strand_complete", None).await;
        let source = santi_model::ingest::Source::new(budget::HANDOFF)
            .metadata(serde_json::json!({"handoffs": 3}));
        let content = message::Content::text("kind: execution_pause\nturn: turn_complete");
        let pause = Arrival {
            tag: "inbox_handoff",
            strand: "strand_complete",
            kind: message::Kind::System,
            content: &content,
            source: Some(&source),
            created: LATER,
        };
        assert!(store.accept(pause.clone(), 500).await.is_err());
        store
            .accept(
                Arrival {
                    tag: "inbox_start",
                    kind: message::Kind::Text,
                    source: None,
                    created: FIRST,
                    ..pause.clone()
                },
                500,
            )
            .await
            .unwrap();
        let santi_estate::Opening::Started(first) =
            store.drain(begin("turn_complete")).await.unwrap()
        else {
            panic!()
        };
        assert_eq!(first.handoffs, 0);
        let finish = || Finish {
            turn: "turn_complete",
            reply: None,
            provider: "test",
            model: "test",
            response: None,
            occurred: LATER,
        };
        store
            .calling(santi_estate::Call {
                tag: "call_test",
                turn: "turn_complete",
                tool: "query",
                arguments: &serde_json::json!({}),
                created: FIRST,
            })
            .await
            .unwrap();
        assert!(store.handoff(finish(), pause.clone()).await.is_err());
        store
            .replying(santi_estate::Reply {
                tag: "result_test",
                call: "call_test",
                output: Some(&serde_json::json!({})),
                error: None,
                created: FIRST,
            })
            .await
            .unwrap();
        if committed {
            store.handoff(finish(), pause.clone()).await.unwrap();
        }
        drop(store);
        let store = Store::open(&path).await.unwrap();
        assert_eq!(
            store.recover("restart", LATER).await.unwrap(),
            usize::from(!committed)
        );
        assert!(store.handoff(finish(), pause).await.is_err());
        let state = store.receipt("inbox_start").await.unwrap().unwrap().state;
        if committed {
            assert_eq!(state, receipt::State::Completed);
            let santi_estate::Opening::Started(next) =
                store.drain(begin("turn_next")).await.unwrap()
            else {
                panic!()
            };
            assert_eq!(next.handoffs, 3);
            assert_eq!(next.drained.len(), 1);
            assert!(matches!(
                store.drain(begin("turn_duplicate")).await.unwrap(),
                santi_estate::Opening::Running(_)
            ));
        } else {
            assert_eq!(state, receipt::State::Failed);
            assert!(matches!(
                store.drain(begin("turn_next")).await.unwrap(),
                santi_estate::Opening::Idle
            ));
        }
        assert!(store.inboxes("strand_complete").await.unwrap().is_empty());
        assert_eq!(store.calls("strand_complete").await.unwrap().len(), 1);
        assert_eq!(store.results("strand_complete").await.unwrap().len(), 1);
    }
}
