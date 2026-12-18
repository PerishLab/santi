use super::*;

#[tokio::test]
async fn restart() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("estate.sqlite");
    let store = bootstrap(&path).await;
    let first = opened(&store).await;
    let strand = "strand_research";
    let limits = Limits {
        slots: 5,
        settled: 90000,
    };
    let end = store
        .recoverable(strand, None, limits)
        .await
        .unwrap()
        .unwrap();
    let source = santi_model::ingest::Source::new("execution_pause")
        .reference("turn_research")
        .metadata(serde_json::json!({"through":end}));
    let content = message::Content::text("more work");
    store
        .accept(
            Arrival {
                tag: "inbox_next",
                strand,
                kind: message::Kind::Text,
                content: &content,
                source: None,
                created: LATER,
            },
            500,
        )
        .await
        .unwrap();
    store
        .place(Message {
            tag: "message_feedback",
            strand,
            actor: message::Role::Soul,
            sender: "soul_test",
            kind: message::Kind::Text,
            content: &message::Content::text("maintenance reply"),
            state: message::State::Fixed,
            request: false,
            created: LATER,
        })
        .await
        .unwrap();
    let range = store.archive(strand, Some(end)).await.unwrap().unwrap();
    assert_eq!(range.last, first);
    let calls = [
        invocation(0, request(Some("message_live"))),
        invocation(1, request(Some("message_feedback"))),
        invocation(2, request(None)),
        invocation(3, request(Some(&first))),
    ];
    let result = commit(&store, &calls, "inbox_pause", Some(&source))
        .await
        .unwrap();
    assert!(result.completed);
    assert!(
        result.replies[0]
            .error
            .as_ref()
            .unwrap()
            .contains("compact.live")
    );
    assert!(result.replies[1].error.is_some());
    assert!(result.replies[2].error.is_none());
    assert!(
        result.replies[3]
            .error
            .as_ref()
            .unwrap()
            .contains("compact.progress")
    );
    drop(store);
    let store = Store::open(&path).await.unwrap();
    assert_eq!(store.recover("test.restart", LATER).await.unwrap(), 0);
    assert_eq!(store.compacts(strand).await.unwrap()[0].last, first);
    assert_eq!(store.inboxes(strand).await.unwrap().len(), 2);
    assert_eq!(store.recoverable(strand, None, limits).await.unwrap(), None);
    let opening = store
        .drain(santi_estate::Begin {
            turn: "turn_next",
            strand,
            trigger: turn::Trigger::System,
            actor: "santi",
            created: LATER,
        })
        .await
        .unwrap();
    let santi_estate::Opening::Started(next) = opening else {
        panic!("missing continuation")
    };
    assert_eq!(next.drained.len(), 2);
    assert!(next.drained.iter().any(|item| item.text == "more work"));
    assert_eq!(store.recoverable(strand, None, limits).await.unwrap(), None);
    assert_eq!(store.calls(strand).await.unwrap().len(), 4);
}
