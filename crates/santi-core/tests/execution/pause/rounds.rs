use super::*;
use santi_core::{
    stream::Payload,
    turn::{Beat, Status},
};

fn budget(rounds: usize) -> budget::Execution {
    budget::Execution {
        handoff: true,
        timeout: 60,
        profile: "isolated".into(),
        rounds,
        calls: 256,
        output: 4 * 1024 * 1024,
        shell: 8192,
        lines: 256,
        after: None,
        command: None,
        cwd: None,
    }
}

async fn run(
    limit: budget::Execution,
    provider: &Budgeted,
    turns: usize,
) -> santi_core::stream::Snapshot {
    let temp = tempfile::tempdir().unwrap();
    bootstrap(&temp).await;
    let config = service::Config {
        database: temp.path().join("santi.sqlite").display().to_string(),
        runtime: temp.path().join("runtime").display().to_string(),
        execution: temp.path().join("execution").display().to_string(),
        bind: None,
        constitution: None,
        environment: Default::default(),
    };
    let service = Service::open(crate::SCENARIO, config.clone(), Arc::new(provider.clone()))
        .await
        .unwrap()
        .bounded(limit)
        .unwrap();
    let strand = service.weave().await.unwrap().strand.id;
    let mut events = service.listen().await;
    service
        .send(
            &strand,
            strand::Post {
                content: vec![message::Part::Text {
                    text: "preserve unfinished task".into(),
                }],
            },
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(300), async {
        let mut ended = 0;
        loop {
            match events.recv().await.unwrap().payload {
                Payload::Turn(Beat::Completed { .. }) => ended += 1,
                Payload::Turn(Beat::Failed { .. }) => break,
                _ => continue,
            }
            if ended == turns {
                break;
            }
        }
    })
    .await
    .unwrap();
    let runtime = service.snapshot(&strand).await.unwrap().unwrap();
    assert_eq!(runtime.turns.len(), turns, "{:?}", runtime.errors);
    let store = santi_core::Store::open(&config.database).await.unwrap();
    assert!(store.inboxes(&strand).await.unwrap().is_empty());
    runtime
}

#[tokio::test]
async fn control() {
    for rounds in [18, 64] {
        let boundary = rounds - rounds / 8;
        for handoff in [true, false] {
            let provider = Budgeted {
                rounds: boundary + 1,
                window: Some(500_000),
                maintenance: true,
                ..Default::default()
            };
            let runtime = run(
                budget::Execution {
                    handoff,
                    ..budget(rounds)
                },
                &provider,
                2,
            )
            .await;
            assert!(
                runtime
                    .turns
                    .iter()
                    .all(|turn| turn.status == Status::Completed)
            );
            assert_eq!(runtime.compacts.len(), usize::from(!handoff));
            let requests = provider.requests.lock().unwrap();
            assert_eq!(requests.len(), boundary + 2);
            if !handoff {
                assert_eq!(runtime.calls[boundary].tool, "compact");
                continue;
            }
            assert!(runtime.calls.iter().all(|call| call.tool == "shell"));
            assert_eq!(runtime.results.len(), boundary + 1);
            let first = &runtime.turns[0];
            assert_eq!(
                runtime
                    .calls
                    .iter()
                    .filter(|call| call.turn == first.id)
                    .count(),
                boundary
            );
            let next = &requests[boundary].input;
            assert_eq!(
                next.iter()
                    .filter(|item| matches!(item, Item::Output { .. }))
                    .count(),
                boundary
            );
            assert!(next.iter().any(|item| matches!(item, Item::Message { content, .. } if content.contains("preserve unfinished task"))));
            let pause = runtime
                .messages
                .iter()
                .find(|message| {
                    message
                        .text
                        .lines()
                        .any(|line| line == "kind: execution_pause")
                })
                .unwrap();
            assert_eq!(pause.message.role, message::Role::System);
            assert_eq!(pause.message.kind, message::Kind::System);
            assert_eq!(pause.relation.seq, runtime.turns[1].from);
            assert!(pause.relation.seq > first.to.unwrap());
            for expected in [
                format!("turn: {}", first.id),
                "reason: provider_rounds".into(),
                "compacted: false".into(),
                format!("provider_rounds: {boundary}"),
            ] {
                assert!(pause.text.lines().any(|line| line == expected));
            }
        }
    }
}

#[tokio::test]
async fn finite() {
    for rounds in [0, 3, 4] {
        let provider = Budgeted {
            rounds,
            maintenance: true,
            ..Default::default()
        };
        let runtime = run(budget(2), &provider, (rounds + 1).min(4)).await;
        assert!(runtime.compacts.is_empty());
        assert_eq!(runtime.calls.len(), rounds);
        assert_eq!(runtime.results.len(), rounds);
        assert_eq!(provider.requests.lock().unwrap().len(), (rounds + 1).min(4));
        let last = runtime.turns.last().unwrap();
        if rounds == 4 {
            assert_eq!(last.status, Status::Failed);
            assert!(
                runtime
                    .errors
                    .iter()
                    .any(|incident| incident.latest.context["reason"] == "consecutive_handoffs")
            );
        } else {
            assert_eq!(last.status, Status::Completed);
        }
    }
}

#[tokio::test]
async fn mixed() {
    for (calls, output, reason) in [(2, 10000, "calls"), (64, 114, "output")] {
        let provider = Budgeted {
            rounds: 2,
            maintenance: true,
            ..Default::default()
        };
        let runtime = run(
            budget::Execution {
                calls,
                output,
                shell: 100,
                ..budget(2)
            },
            &provider,
            2,
        )
        .await;
        assert_eq!(runtime.compacts.len(), 1);
        assert!(
            runtime
                .messages
                .iter()
                .any(|message| message.text.contains(&format!("reason: {reason}")))
        );
    }
}

#[tokio::test]
async fn uncertain() {
    let provider = Budgeted {
        rounds: 1,
        command: Some(
            if cfg!(windows) {
                "Start-Sleep -Seconds 30"
            } else {
                "sleep 30"
            }
            .into(),
        ),
        ..Default::default()
    };
    let runtime = run(
        budget::Execution {
            timeout: 1,
            ..budget(2)
        },
        &provider,
        1,
    )
    .await;
    assert_eq!(runtime.turns[0].status, Status::Failed);
    assert_eq!(runtime.effects.len(), 1);
    assert_eq!(runtime.effects[0].state, santi_core::effect::State::Unknown);
    assert_eq!(runtime.results.len(), 1);
    assert_eq!(provider.requests.lock().unwrap().len(), 1);
}

#[path = "tokens.rs"]
mod tokens;
