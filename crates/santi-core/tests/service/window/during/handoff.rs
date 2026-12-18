use super::super::layers::{Selection, declare};
use super::super::{material, *};
use super::world::*;
use santi_core::{environ::Scope, receipt::State, turn::Status};
use tokio::sync::broadcast::error::RecvError;

async fn fixture() -> Fixture {
    let f = open(Ending::Tools).await;
    ration(&f).await;
    f
}

async fn ration(f: &Fixture) {
    f.service
        .ration(
            &f.strand,
            santi_core::budget::Execution {
                handoff: true,
                timeout: 60,
                profile: "handoff".into(),
                rounds: 2,
                calls: 10,
                output: 100_000,
                shell: 1000,
                lines: 256,
                after: None,
                command: None,
                cwd: None,
            },
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn batch() {
    let mut f = fixture().await;
    material::source(&f.temp, "bound-marker");
    f.service = f.service.catalogued(material::sources(&f.temp)).unwrap();
    let Fixture {
        service,
        rounds,
        store,
        strand,
        ..
    } = &f;
    service
        .load(Scope::Strand, strand, material::command("load"))
        .await
        .unwrap();
    let first = send(service, strand, "first").await;
    entered(rounds, 0).await;
    let extra = send(service, strand, "unique_inbox_marker_369").await;
    declare(
        store,
        strand,
        Selection {
            scenario: "gateway/family/beta",
            effort: "high",
        },
    )
    .await;
    rounds.release[0].notify_one();
    entered(rounds, 1).await;
    assert_eq!(
        store
            .receipt(&first.receipt.inbox)
            .await
            .unwrap()
            .unwrap()
            .state,
        State::Completed
    );
    let receipt = store.receipt(&extra.receipt.inbox).await.unwrap().unwrap();
    assert_eq!(receipt.state, State::Driving);
    let turns = store.turns(strand).await.unwrap();
    assert_eq!(turns.len(), 2);
    assert_eq!(
        receipt.transitions.last().unwrap().turn.as_ref(),
        Some(&turns[1].id)
    );
    {
        let requests = rounds.requests.lock().unwrap();
        assert_eq!(requests[1].0, "gateway/family/beta");
        assert_eq!(requests[1].1.as_deref(), Some("high"));
        assert!(
            requests.iter().all(|(_, _, r)| r
                .instructions
                .as_ref()
                .unwrap()
                .contains("bound-marker"))
        );
        let next = &requests[1].2;
        assert_eq!(markers(next), 1);
        assert_eq!(
            next.input
                .iter()
                .filter(|item| matches!(item, Item::Output { .. }))
                .count(),
            2
        );
    }
    rounds.release[1].notify_one();
    until(service, store, strand, Status::Completed).await;
    assert_eq!(store.called(&turns[0].id).await.unwrap().len(), 2);
    assert!(store.called(&turns[1].id).await.unwrap().is_empty());
    assert!(store.inboxes(strand).await.unwrap().is_empty());
    assert_eq!(rounds.requests.lock().unwrap().len(), 2);
}

async fn start() -> Fixture {
    let f = fixture().await;
    send(&f.service, &f.strand, "start").await;
    entered(&f.rounds, 0).await;
    f
}

async fn pause(f: &Fixture) -> String {
    f.rounds.capacity.store(90_000, Ordering::SeqCst);
    f.rounds.release[0].notify_one();
    entered(&f.rounds, 1).await;
    {
        let requests = f.rounds.requests.lock().unwrap();
        let maintenance = &requests[1].2;
        assert!(maintenance.input.iter().any(|item| matches!(
            item, Item::Message { content, .. } if content.contains("kind: context_maintenance")
        )));
        assert_eq!(markers(maintenance), 0);
    }
    f.rounds.release[1].notify_one();
    until(&f.service, &f.store, &f.strand, Status::Failed).await;
    let incident = f
        .service
        .stranded(&f.strand, 10)
        .await
        .unwrap()
        .unwrap()
        .into_iter()
        .find(|incident| incident.code == "context.budget.exceeded")
        .expect("missing context maintenance pause at the round limit");
    let context = &incident.latest.context;
    assert_eq!(incident.status, santi_core::Status::Active);
    assert_eq!(context["reason"], "compact_required");
    assert_eq!(context["details"]["maintenance_pause"], true);
    assert_eq!(context["details"]["provider_round"], 2);
    let turns = f.store.turns(&f.strand).await.unwrap();
    assert_eq!(turns[0].status, Status::Failed);
    assert_eq!(turns[0].trigger, santi_core::turn::Trigger::Send);
    assert_eq!(context["observed_turn_id"], turns[0].id);
    incident.key
}

async fn settle(service: Service) {
    let mut events = service.listen().await;
    drop(service);
    tokio::time::timeout(WAIT, async {
        while !matches!(events.recv().await, Err(RecvError::Closed)) {}
    })
    .await
    .expect("turn completion poke did not settle");
}

#[tokio::test]
async fn pressure() {
    let f = start().await;
    pause(&f).await;
    settle(f.service).await;
    assert_eq!(f.rounds.requests.lock().unwrap().len(), 2);
    assert_eq!(f.store.turns(&f.strand).await.unwrap().len(), 1);
    assert!(f.store.inboxes(&f.strand).await.unwrap().is_empty());
}

#[tokio::test]
async fn resume() {
    let mut f = start().await;
    let inbox = send(&f.service, &f.strand, "unique_inbox_marker_369")
        .await
        .receipt
        .inbox;
    let key = pause(&f).await;
    f.service.resume().await.unwrap();
    settle(f.service).await;
    f.service = provide(&f.config, &f.rounds).await;
    ration(&f).await;
    f.service.resume().await.unwrap();
    f.rounds.capacity.store(200_000, Ordering::SeqCst);
    f.service.resume().await.unwrap();
    assert_eq!(f.store.turns(&f.strand).await.unwrap().len(), 1);
    assert_eq!(f.rounds.requests.lock().unwrap().len(), 2);
    assert_eq!(
        f.store.incident(&key).await.unwrap().unwrap().occurrences,
        1
    );
    let pending = f.store.inboxes(&f.strand).await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, inbox);
    let receipt = f.store.receipt(&inbox).await.unwrap().unwrap();
    assert_eq!(receipt.state, State::Accepted);
    assert!(receipt.transitions.iter().all(|t| t.turn.is_none()));

    let turn = f.service.drive(&f.strand).await.unwrap().turn.unwrap();
    until(&f.service, &f.store, &f.strand, Status::Completed).await;
    settle(f.service).await;
    assert!(f.store.incident(&key).await.unwrap().is_none());
    assert!(f.store.inboxes(&f.strand).await.unwrap().is_empty());
    let receipt = f.store.receipt(&inbox).await.unwrap().unwrap();
    assert_eq!(receipt.state, State::Completed);
    assert_eq!(
        receipt.transitions.last().unwrap().turn.as_ref(),
        Some(&turn.id)
    );
    let requests = f.rounds.requests.lock().unwrap();
    assert_eq!(requests.len(), 3);
    assert_eq!(markers(&requests[2].2), 1);
}

#[tokio::test]
async fn pending() {
    let f = start().await;
    let extra = send(&f.service, &f.strand, &"x".repeat(400_000)).await;
    f.rounds.release[0].notify_one();
    until(&f.service, &f.store, &f.strand, Status::Completed).await;
    f.service.resume().await.unwrap();
    let pending = f.store.inboxes(&f.strand).await.unwrap();
    assert_eq!(pending.len(), 2);
    assert_eq!(
        f.store
            .receipt(&extra.receipt.inbox)
            .await
            .unwrap()
            .unwrap()
            .state,
        State::Accepted
    );
    assert_eq!(f.rounds.requests.lock().unwrap().len(), 1);
    f.rounds.capacity.store(800_000, Ordering::SeqCst);
    f.service.resume().await.unwrap();
    entered(&f.rounds, 1).await;
    f.rounds.release[1].notify_one();
    until(&f.service, &f.store, &f.strand, Status::Completed).await;
    assert_eq!(f.store.turns(&f.strand).await.unwrap().len(), 2);
    assert!(f.store.inboxes(&f.strand).await.unwrap().is_empty());
}
