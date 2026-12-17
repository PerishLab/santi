use super::super::layers::{Selection, declare};
use super::super::{material, *};
use super::world::*;
use santi_core::{environ::Scope, receipt::State, turn::Status};

async fn fixture() -> Fixture {
    let f = open(Ending::Tools).await;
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
    f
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

#[tokio::test]
async fn pressure() {
    let f = fixture().await;
    send(&f.service, &f.strand, "start").await;
    entered(&f.rounds, 0).await;
    f.rounds.capacity.store(90_000, Ordering::SeqCst);
    f.rounds.release[0].notify_one();
    entered(&f.rounds, 1).await;
    assert!(f.rounds.requests.lock().unwrap()[1].2.input.iter().any(|item| matches!(item, Item::Message {content,..} if content.contains("kind: context_maintenance"))));
    f.rounds.release[1].notify_one();
    until(&f.service, &f.store, &f.strand, Status::Failed).await;
    assert_eq!(f.rounds.requests.lock().unwrap().len(), 2);
    assert_eq!(f.store.turns(&f.strand).await.unwrap().len(), 1);
    assert!(f.store.inboxes(&f.strand).await.unwrap().is_empty());
}

#[tokio::test]
async fn pending() {
    let f = fixture().await;
    send(&f.service, &f.strand, "start").await;
    entered(&f.rounds, 0).await;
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
