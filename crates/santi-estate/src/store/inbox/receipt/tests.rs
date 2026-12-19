use super::{Reader, read};
use crate::{Arrival, Begin, Call, Effect, Opening, Store, Strand};
use santi_model::{message, receipt::State, turn};
use serde_json::to_value;
use sqlx::{Connection, Executor, SqliteConnection, sqlite::SqliteConnectOptions};

const SUDO: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const FIRST: &str = "2026-07-28T00:00:00.000Z";
const LATER: &str = "2026-07-28T00:01:00.000Z";

fn begin(turn: &'static str, created: &'static str) -> Begin<'static> {
    Begin {
        turn,
        strand: "strand",
        trigger: turn::Trigger::Send,
        actor: "santi",
        created,
    }
}

async fn driving(path: &std::path::Path) -> Store {
    let store = Store::bootstrap(path, SUDO).await.unwrap();
    store.seed("soul", FIRST).await.unwrap();
    store
        .weave(Strand {
            tag: "strand",
            soul: "soul",
            label: None,
            parent: None,
            fork: None,
            inference: None,
            created: FIRST,
        })
        .await
        .unwrap();
    store
        .accept(
            Arrival {
                tag: "inbox",
                strand: "strand",
                kind: message::Kind::Text,
                content: &message::Content::text("test"),
                source: None,
                created: FIRST,
            },
            10,
        )
        .await
        .unwrap();
    assert!(matches!(
        store.drain(begin("original", FIRST)).await.unwrap(),
        Opening::Started(_)
    ));
    store
}

async fn header(store: &Store) -> keel::Row {
    read::one(&store.core, "InboxReceipt", "tag", "inbox")
        .await
        .unwrap()
        .unwrap()
}

async fn invoke(store: &Store, width: usize) {
    for index in (0..width).rev() {
        let call = format!("call_{index}");
        store
            .invoke(
                Call {
                    tag: &call,
                    turn: "original",
                    tool: "shell",
                    arguments: &serde_json::json!({"command": "true"}),
                    created: FIRST,
                },
                Some(Effect {
                    tag: &format!("effect_{index}"),
                    turn: "original",
                    call: Some(&call),
                    kind: "shell",
                    metadata: None,
                    created: FIRST,
                }),
            )
            .await
            .unwrap();
    }
}

async fn interleave(width: usize, state: State, at: &'static str) {
    let home = tempfile::tempdir().unwrap();
    let store = driving(&home.path().join("estate.sqlite")).await;
    invoke(&store, width).await;
    if state == State::Completed {
        store.reconcile("original", FIRST).await.unwrap();
    }
    let before = store.receipt("inbox").await.unwrap().unwrap();
    assert_eq!(before.state, State::Driving);
    assert_eq!(before.updated, FIRST);
    assert_eq!(before.transitions.len(), 2);
    assert_eq!(before.effects.len(), width);
    let row = header(&store).await;
    let reader = Reader(&store.core);
    let mut old = reader.resolve(&row).await.unwrap();
    old.effects = store.receipted("inbox").await.unwrap();
    assert_eq!(to_value(old).unwrap(), to_value(&before).unwrap());

    if state == State::Completed {
        store.complete("original", 1, at).await.unwrap();
    } else {
        store.fail("original", "interrupted", at).await.unwrap();
        if state == State::Driving {
            assert!(matches!(
                store.retry(begin("second", at)).await.unwrap(),
                Opening::Started(_)
            ));
        }
    }
    let after = store.receipt("inbox").await.unwrap().unwrap();
    assert_eq!(after.state, state);
    assert_eq!(after.updated, at);
    assert_eq!(after.transitions.last().unwrap().state, state);
    assert_eq!(after.transitions.last().unwrap().occurred, at);
    let mut turns = vec!["original", "original"];
    if state == State::Driving {
        turns.push("second");
    }
    assert_eq!(
        after
            .transitions
            .iter()
            .filter_map(|step| step.turn.as_deref())
            .collect::<Vec<_>>(),
        turns
    );
    assert_eq!(
        to_value(&after.effects).unwrap(),
        to_value(store.effects("strand").await.unwrap()).unwrap()
    );
    let mut mixed = reader.project(&row).await.unwrap();
    mixed.effects = store.receipted("inbox").await.unwrap();
    let mut expected = after.clone();
    expected.state = before.state.clone();
    expected.updated.clone_from(&before.updated);
    let mixed = to_value(mixed).unwrap();
    assert_eq!(mixed, to_value(expected).unwrap());
    assert_ne!(mixed, to_value(before).unwrap());
    assert_ne!(mixed, to_value(&after).unwrap());

    let mut resolved = reader.resolve(&row).await.unwrap();
    resolved.effects = store.receipted("inbox").await.unwrap();
    assert_eq!(to_value(resolved).unwrap(), to_value(after).unwrap());
}

#[tokio::test]
async fn commits() {
    for width in [0, 6] {
        interleave(width, State::Completed, FIRST).await;
        interleave(width, State::Completed, LATER).await;
        interleave(width, State::Failed, LATER).await;
        interleave(width, State::Driving, LATER).await;
    }
}

#[tokio::test]
async fn damage() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("estate.sqlite");
    let store = driving(&path).await;
    assert!(store.receipt("missing").await.unwrap().is_none());
    let mut connection = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .foreign_keys(false),
    )
    .await
    .unwrap();
    for change in [
        "UPDATE strand_inboxreceipt SET state = 'completed'",
        "UPDATE strand_inboxreceipt SET state = 'driving', updated = '2026-07-28T00:01:00.000Z'",
    ] {
        connection.execute(change).await.unwrap();
        assert_eq!(
            store.receipt("inbox").await.unwrap_err(),
            "receipt disagrees with latest transition"
        );
    }
    let row = header(&store).await;
    connection
        .execute("UPDATE strand_inboxreceipt SET tag = 'other'")
        .await
        .unwrap();
    assert_eq!(
        Reader(&store.core).resolve(&row).await.unwrap_err(),
        "receipt disappeared during read"
    );
    connection
        .execute(sqlx::raw_sql(
            "PRAGMA ignore_check_constraints = ON;
             UPDATE strand_inboxreceipt SET state = 'opaque';
             UPDATE inboxreceipt_receipttransition SET turn_id = 900000 WHERE sequence = 2;",
        ))
        .await
        .unwrap();
    assert_eq!(
        store.receipt("other").await.unwrap_err(),
        "Turn 900000 missing"
    );
    connection
        .execute("DELETE FROM inboxreceipt_receipttransition")
        .await
        .unwrap();
    assert_eq!(
        store.receipt("other").await.unwrap_err(),
        "unknown receipt state opaque"
    );
    connection
        .execute("UPDATE strand_inboxreceipt SET state = 'driving'")
        .await
        .unwrap();
    assert_eq!(
        store.receipt("other").await.unwrap_err(),
        "receipt transition missing"
    );
}
