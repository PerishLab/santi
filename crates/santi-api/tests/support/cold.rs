use super::*;

async fn trial(
    mode: Mode,
    handoff: bool,
    repeats: usize,
    history: &[usize],
) -> (Snapshot, Vec<Value>) {
    let script = if history.len() > 1 {
        Script::Split
    } else {
        Script::Cold
    };
    replay((mode, handoff), repeats, history, script).await
}

async fn replay(
    (mode, handoff): (Mode, bool),
    repeats: usize,
    history: &[usize],
    script: Script,
) -> (Snapshot, Vec<Value>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let router = provider(requests.clone(), script);
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let (root, service) = isolated(
        Declaration {
            scenario: Some("gateway/family/routine".into()),
            ..Default::default()
        },
        &endpoint,
        (1_200_000, 1_500_000),
        Default::default(),
    )
    .await;
    let window = Window {
        provider: "gateway".into(),
        access: "operator".into(),
        model: "service-model".into(),
        mode,
        capacity: 206000,
        output: 12000,
        safety: 4000,
        remind: 150000,
        prepare: 170000,
        maintain: 180000,
    };
    let service = service
        .windows([("trial".into(), window)].into())
        .unwrap()
        .bounded(Execution {
            timeout: 60,
            profile: "trial".into(),
            rounds: 18,
            handoff,
            calls: 256,
            output: 4 * 1024 * 1024,
            shell: 8192,
            lines: 256,
            after: None,
            command: None,
            cwd: None,
        })
        .unwrap();
    let strand = service.weave().await.unwrap().strand.id;
    let store = santi_core::Store::open(root.path().join("db"))
        .await
        .unwrap();
    for (index, &bytes) in history.iter().enumerate() {
        store
            .place(santi_estate::Message {
                tag: &format!("msg_seed_{index}"),
                strand: &strand,
                actor: message::Role::System,
                sender: santi_core::SYSTEM,
                kind: message::Kind::Text,
                content: &message::Content::text("z".repeat(bytes)),
                state: message::State::Fixed,
                request: false,
                created: &santi_core::now(),
            })
            .await
            .unwrap();
    }
    let text = format!(
        "Archive part 0:  {} End",
        "361870\t\t\t\t\t\t".repeat(repeats)
    );
    send(&service, &strand, text.clone()).await;
    if let Script::Meter { growth, .. } = script {
        send(&service, &strand, "6".repeat(growth)).await;
    }
    task.abort();
    let snapshot = service.snapshot(&strand).await.unwrap().unwrap();
    assert!(snapshot.messages.iter().any(|m| m.text == text));
    let sent = std::mem::take(&mut *requests.lock().unwrap());
    (snapshot, sent)
}

async fn send(service: &Service, strand: &str, text: String) {
    let mut events = service.listen().await;
    service
        .send(
            strand,
            strand::Post {
                content: vec![message::Part::Text { text }],
            },
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            match events.recv().await.unwrap().payload {
                Payload::Turn(Beat::Completed {
                    text: Some(detail), ..
                }) if detail.contains("execution_pause") => continue,
                Payload::Turn(Beat::Completed { .. } | Beat::Failed { .. }) => break,
                _ => {}
            }
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn empty() {
    for handoff in [true, false] {
        let (runtime, sent) = trial(Mode::Enforce, handoff, 9600, &[]).await;
        assert_eq!(
            (sent.len(), runtime.turns.len(), runtime.compacts.len()),
            (0, 1, 0)
        );
        assert_eq!(runtime.turns[0].status, Status::Failed);
        let incident = runtime
            .errors
            .iter()
            .find(|e| e.code == "context.budget.exceeded")
            .unwrap();
        assert_eq!(incident.latest.context["reason"], "compact_unavailable");
        assert_eq!(
            incident.latest.context["details"]["tokens"]["basis"],
            "cold"
        );
    }
}

#[tokio::test]
async fn controls() {
    for (mode, repeats) in [(Mode::Observe, 9600), (Mode::Enforce, 9000)] {
        let (runtime, sent) = trial(mode, true, repeats, &[]).await;
        assert_eq!(sent.len(), 1);
        assert_eq!(runtime.turns[0].status, Status::Completed);
        assert!(runtime.compacts.is_empty());
        assert!(
            sent[0]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == "shell")
        );
    }
}

#[tokio::test]
async fn exhausted() {
    for history in [&[500][..], &[500, 500]] {
        let (runtime, sent) = trial(Mode::Enforce, true, 9600, history).await;
        assert_eq!(sent.len(), history.len());
        assert_eq!(runtime.compacts.len(), history.len());
        assert_eq!(runtime.turns.len(), history.len() + 1);
        assert_eq!(runtime.turns.last().unwrap().status, Status::Failed);
        assert!(
            runtime
                .errors
                .iter()
                .any(|e| e.latest.context["reason"] == "compact_unavailable")
        );
        for wire in &sent {
            assert!(wire["input"].to_string().contains("Archive part 0:"));
        }
    }
}

#[tokio::test]
async fn segments() {
    let (runtime, sent) = trial(Mode::Enforce, false, 9000, &[2000, 12000]).await;
    assert_eq!(sent.len(), 3);
    assert_eq!(runtime.compacts.len(), 2);
    assert!(
        runtime
            .turns
            .iter()
            .all(|turn| turn.status == Status::Completed)
    );
    assert!(runtime.calls.iter().all(|call| call.tool == "compact"));
    for wire in &sent {
        assert!(wire["input"].to_string().contains("Archive part 0:"));
    }
    assert!(
        sent[2]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "shell")
    );
}

#[tokio::test]
async fn excess() {
    for (repeats, input, growth) in [(5000, 134_392, 98_000), (6200, 141_015, 65_000)] {
        let script = Script::Meter { input, growth };
        let (runtime, sent) = replay((Mode::Enforce, true), repeats, &[], script).await;
        assert_eq!(sent.len(), 1, "{:?}", runtime.errors);
        assert_eq!(runtime.turns[1].status, Status::Failed);
        let bytes = serde_json::to_vec(&sent[0]).unwrap().len();
        assert!(bytes < input);
        let tokens = &runtime
            .errors
            .iter()
            .find(|e| e.code == "context.budget.exceeded")
            .unwrap()
            .latest
            .context["details"]["tokens"];
        assert_eq!(tokens["basis"], "reported_input_exceeds_bytes");
        assert_eq!(tokens["previous"], input);
        assert_eq!(tokens["stage"], "refuse");
        assert_eq!(
            tokens["estimate"],
            input as u64 + tokens["delta"].as_u64().unwrap()
        );
        assert!(tokens["estimate"].as_u64().unwrap() > 190_000);
        assert_eq!(
            tokens["bytes"].as_u64().unwrap() > 190_000,
            input == 134_392,
            "{tokens}"
        );
        let (runtime, sent) = replay((Mode::Observe, true), repeats, &[], script).await;
        assert_eq!(sent.len(), 2);
        assert_eq!(runtime.turns[1].status, Status::Completed);
        assert!(runtime.compacts.is_empty());
    }
}

#[tokio::test]
async fn recovery() {
    let script = Script::Meter {
        input: 173_000,
        growth: 9_000,
    };
    let (runtime, sent) = replay((Mode::Enforce, true), 6200, &[], script).await;
    assert_eq!(sent.len(), 3, "{:?}", runtime.errors);
    assert_eq!(runtime.compacts.len(), 1);
    assert_eq!(runtime.turns.len(), 3);
    assert!(runtime.turns.iter().all(|t| t.status == Status::Completed));
    assert!(
        sent[2]["input"]
            .to_string()
            .contains("Keep working on the pending input.")
    );
}
