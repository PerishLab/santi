use super::*;

async fn trial(
    mode: Mode,
    handoff: bool,
    repeats: usize,
    history: &[usize],
) -> (Snapshot, Vec<Value>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let script = if history.len() > 1 {
        Script::Split
    } else {
        Script::Cold
    };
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
    let mut events = service.listen().await;
    let text = format!(
        "Archive part 0:  {} End",
        "361870\t\t\t\t\t\t".repeat(repeats)
    );
    service
        .send(
            &strand,
            strand::Post {
                content: vec![message::Part::Text { text: text.clone() }],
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
    task.abort();
    let snapshot = service.snapshot(&strand).await.unwrap().unwrap();
    assert!(snapshot.messages.iter().any(|m| m.text == text));
    let sent = std::mem::take(&mut *requests.lock().unwrap());
    (snapshot, sent)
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
