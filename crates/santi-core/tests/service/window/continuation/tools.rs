use super::*;

#[tokio::test]
async fn active() {
    let temp = tempfile::tempdir().unwrap();
    bootstrap(&temp).await;
    let mut events = tools();
    events.retain(|event| !matches!(event, Event::Text(_)));
    let provider = Arc::new(Script::new(vec![
        events,
        finish("answer"),
        finish("resumed"),
    ]));
    let service = Service::open(crate::SCENARIO, config(&temp), provider.clone())
        .await
        .unwrap();
    let strand = service.weave().await.unwrap().strand;
    send(&service, &strand.id).await;
    let store = santi_core::Store::open(config(&temp).database)
        .await
        .unwrap();
    let entries = store.entries(&strand.id).await.unwrap();
    let first = entries
        .iter()
        .find(|entry| entry.kind == strand::Target::Thinking)
        .unwrap()
        .target
        .clone();
    let last = entries
        .iter()
        .rfind(|entry| entry.kind == strand::Target::Result)
        .unwrap()
        .target
        .clone();
    super::preview::opened(&store, &strand.id).await;
    let request = compact::Exec {
        head: Some(first.clone()),
        last: Some(last.clone()),
        from: None,
        to: None,
        summary: "the earlier tools completed".into(),
        absorb: Vec::new(),
        capsule: None,
        dry: true,
    };
    let preview = service.exec(&strand.id, request.clone()).await.unwrap();
    assert!(preview.dry && store.compacts(&strand.id).await.unwrap().is_empty());
    let report = service
        .exec(
            &strand.id,
            compact::Exec {
                dry: false,
                ..request
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (report.head.as_str(), report.last.as_str()),
        (first.as_str(), last.as_str())
    );
    assert!(report.after.is_some());
    let input = santi_core::assemble(&store, &strand.id).await.unwrap();
    assert!(!originals(&input).contains(&"original 工具🙂".into()));
    assert!(originals(&input).contains(&"active reasoning".into()));
    assert!(
        input
            .iter()
            .any(|item| matches!(item, Item::Call {call,..} if call == "call_active"))
    );
    let audit = service.audit(&strand.id).await.unwrap().unwrap();
    assert!(audit.request.estimate.total > 0);
    let slots = audit.slots.expect("entry-bound compacts occupy slots");
    assert_eq!(slots.held.len(), 1);
    assert_eq!(
        (slots.held[0].from, slots.held[0].to),
        (report.from, report.to)
    );
    let page = service
        .page(&report.compact, None, 0, 100)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(page.entries.first().unwrap().target, first);
    assert_eq!(page.entries.last().unwrap().target, last);
    assert!(
        page.entries
            .iter()
            .all(|entry| entry.kind != strand::Target::Message)
    );

    super::preview::closed(&store, &strand.id).await;
    send(&service, &strand.id).await;
    {
        let requests = provider.requests.lock().unwrap();
        let resumed = requests.last().unwrap();
        provider
            .validate(resumed)
            .expect("continuation still matches the live calls and results");
        assert!(originals(&resumed.input).contains(&"active reasoning".into()));
        for name in ["call_active", "call_second"] {
            assert!(
                resumed
                    .input
                    .iter()
                    .any(|item| matches!(item, Item::Output {call,..} if call == name))
            );
        }
    }
    let child = service.fork(&strand.id).await.unwrap().strand;
    let inherited = santi_core::assemble(&store, &child.id).await.unwrap();
    assert!(!originals(&inherited).contains(&"original 工具🙂".into()));
    assert!(inherited.iter().any(|item| matches!(item, Item::Message {content,..} if content.contains("the earlier tools completed"))));
}

const CALL: &str = "functions.shell:0";

async fn opened(temp: &tempfile::TempDir, labels: &[&str]) -> (Service, Arc<Script>) {
    bootstrap(temp).await;
    let scripts = labels
        .iter()
        .flat_map(|label| {
            let arguments = json!({"command": format!("echo {label}")});
            let tool = Call {
                response: (*label).into(),
                mark: None,
                item: json!({"type": "function_call"}),
                call: CALL.into(),
                name: "shell".into(),
                raw: arguments.to_string(),
                arguments,
            };
            [
                vec![
                    Event::Started {
                        response: Some((*label).into()),
                    },
                    Event::Retained(state(label, 1)),
                    Event::Called(tool),
                    Event::Completed {
                        response: Some((*label).into()),
                    },
                ],
                finish(&format!("done_{label}")),
            ]
        })
        .collect();
    let provider = Arc::new(Script::new(scripts));
    let service = Service::open(crate::SCENARIO, config(temp), provider.clone())
        .await
        .unwrap();
    (service, provider)
}

fn paired(input: &[Item], labels: &[&str]) {
    let mut tools = input
        .iter()
        .filter(|item| matches!(item, Item::Call { .. } | Item::Output { .. }));
    for label in labels {
        let Some(Item::Call { call, name, raw }) = tools.next() else {
            panic!("expected shell call for {label}");
        };
        assert_eq!(call, CALL);
        assert_eq!(name, "shell");
        let args: serde_json::Value = serde_json::from_str(raw).unwrap();
        assert_eq!(args["command"], format!("echo {label}"));

        let Some(Item::Output { call, output }) = tools.next() else {
            panic!("expected shell result for {label}");
        };
        assert_eq!(call, CALL);
        let reply: serde_json::Value = serde_json::from_str(output).unwrap();
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["output"]["stdout"].as_str().unwrap().trim(), *label);
        assert!(reply["timing"]["called_at"].is_string());
    }
    assert!(tools.next().is_none());
}

async fn checked(store: &santi_core::Store, strand: &str, labels: &[&str]) -> Vec<String> {
    let calls = store.calls(strand).await.unwrap();
    let effects = store.effects(strand).await.unwrap();
    assert_eq!(calls.len(), labels.len());
    assert_eq!(effects.len(), labels.len());
    for call in &calls {
        assert_eq!(call.call.as_deref(), Some(CALL));
        assert_ne!(call.id, CALL);
        let replies = store.replied(&call.turn).await.unwrap();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].call, call.id);
        let effect = effects
            .iter()
            .find(|effect| effect.turn == call.turn)
            .unwrap();
        assert_eq!(effect.call.as_deref(), Some(call.id.as_str()));
    }
    paired(&santi_core::assemble(store, strand).await.unwrap(), labels);
    calls.into_iter().map(|call| call.id).collect()
}

#[tokio::test]
async fn strands() {
    let temp = tempfile::tempdir().unwrap();
    let (service, _) = opened(&temp, &["first", "second"]).await;
    let first = service.weave().await.unwrap().strand;
    let second = service.weave().await.unwrap().strand;
    send(&service, &first.id).await;
    send(&service, &second.id).await;

    let store = santi_core::Store::open(config(&temp).database)
        .await
        .unwrap();
    let first = checked(&store, &first.id, &["first"]).await;
    let second = checked(&store, &second.id, &["second"]).await;
    assert_ne!(first, second);
}

#[tokio::test]
async fn turns() {
    let temp = tempfile::tempdir().unwrap();
    let (service, provider) = opened(&temp, &["first", "second"]).await;
    let strand = service.weave().await.unwrap().strand;
    send(&service, &strand.id).await;
    send(&service, &strand.id).await;

    let store = santi_core::Store::open(config(&temp).database)
        .await
        .unwrap();
    let calls = checked(&store, &strand.id, &["first", "second"]).await;
    assert_ne!(calls[0], calls[1]);
    let requests = provider.requests.lock().unwrap();
    paired(&requests[2].input, &["first"]);
    paired(&requests[3].input, &["first", "second"]);
}
