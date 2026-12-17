use super::*;

fn tokens(mode: budget::Mode, capacity: u64) -> Budgeted {
    Budgeted {
        window: Some(500_000),
        rounds: 3,
        maintenance: true,
        tokens: Some(budget::Window {
            provider: "output-provider".into(),
            access: "isolated".into(),
            model: "output-model".into(),
            mode,
            capacity,
            output: 2000,
            safety: 1000,
            remind: 5000,
            prepare: 9000,
            maintain: 18000,
        }),
        ..Default::default()
    }
}

#[tokio::test]
async fn calibrated() {
    for mode in [budget::Mode::Observe, budget::Mode::Enforce] {
        let provider = tokens(mode, 50000);
        let runtime = run(budget(3), &provider, 2).await;
        assert_eq!(
            runtime.compacts.len(),
            usize::from(mode == budget::Mode::Enforce)
        );
        assert_eq!(
            runtime.calls[2].tool,
            if mode == budget::Mode::Enforce {
                "compact"
            } else {
                "shell"
            }
        );
        assert!(
            runtime
                .turns
                .iter()
                .all(|turn| turn.status == Status::Completed)
        );
        let requests = provider.requests.lock().unwrap();
        assert_eq!(requests.len(), 4);
        assert_eq!(
            requests[1].input.iter().any(
                |i| matches!(i,Item::Message{content,..} if content.contains("Prepare to compact"))
            ),
            mode == budget::Mode::Enforce
        );
        assert!(
            !runtime
                .messages
                .iter()
                .any(|m| m.text.contains("Prepare to compact"))
        );
        assert!(
            requests[1]
                .input
                .iter()
                .any(|i| matches!(i, Item::Output { .. }))
        );
        assert_eq!(
            requests[2].input.iter().any(
                |i| matches!(i,Item::Message{content,..} if content.contains("context_maintenance"))
            ),
            mode == budget::Mode::Enforce
        );
    }
}

#[tokio::test]
async fn refusal() {
    let provider = tokens(budget::Mode::Enforce, 20000);
    let runtime = run(budget(3), &provider, 1).await;
    assert_eq!(runtime.turns[0].status, Status::Failed);
    assert_eq!(provider.requests.lock().unwrap().len(), 2);
    assert!(
        runtime
            .errors
            .iter()
            .any(|e| e.code == "context.budget.exceeded")
    );
}
