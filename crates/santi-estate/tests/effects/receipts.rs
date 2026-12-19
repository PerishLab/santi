use super::*;
use santi_estate::{Begin, Opening};
use serde_json::to_value;
use sqlx::{Connection, Executor, SqliteConnection, sqlite::SqliteConnectOptions};

fn draft(turn: &str) -> Begin<'_> {
    Begin {
        turn,
        strand: "strand_test",
        trigger: turn::Trigger::Send,
        actor: "santi",
        created: FIRST,
    }
}

async fn driving(path: &std::path::Path) -> Store {
    let (store, inbox) = accepted(path).await;
    assert!(store.receipt("missing").await.unwrap().is_none());
    let queued = store.receipt(&inbox.id).await.unwrap().unwrap();
    assert_eq!(queued.state, receipt::State::Accepted);
    assert!(queued.effects.is_empty());
    assert!(matches!(
        store.drain(draft("original")).await.unwrap(),
        Opening::Started(_)
    ));
    store
}

async fn status(store: &Store) -> receipt::Status {
    store.receipt("inbox_test").await.unwrap().unwrap()
}

async fn invoke(store: &Store, turn: &str, tag: &str) -> effect::Effect {
    let call = format!("call_{tag}");
    store
        .invoke(
            Call {
                tag: &call,
                turn,
                tool: "shell",
                arguments: &serde_json::json!({"command": "true"}),
                created: FIRST,
            },
            Some(Effect {
                tag,
                turn,
                call: Some(&call),
                kind: "shell",
                metadata: None,
                created: FIRST,
            }),
        )
        .await
        .unwrap()
        .1
        .unwrap()
}

fn plain<'a>(turn: &'a str, tag: &'a str) -> Effect<'a> {
    Effect {
        tag,
        turn,
        call: None,
        kind: "test",
        metadata: None,
        created: LATER,
    }
}

#[tokio::test]
async fn boundaries() {
    let home = tempfile::tempdir().unwrap();
    let store = driving(&home.path().join("estate.sqlite")).await;
    let mut expected = Vec::new();
    for width in [0, 1, 24, 127, 128, 129, 130] {
        while expected.len() < width {
            let tag = format!("effect_{:03}", 130 - expected.len());
            expected.push(invoke(&store, "original", &tag).await);
        }
        let current = status(&store).await;
        assert_eq!(current.state, receipt::State::Driving);
        let ordered = expected.iter().rev().collect::<Vec<_>>();
        assert_eq!(
            to_value(current.effects).unwrap(),
            to_value(ordered).unwrap()
        );
    }
}

#[tokio::test]
async fn retries() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("estate.sqlite");
    let store = driving(&path).await;
    store.stage(plain("original", "a")).await.unwrap();
    store.stage(plain("original", "b")).await.unwrap();
    let before = status(&store).await;
    assert_eq!(before.effects.len(), 2);
    assert!(before.effects.iter().all(|item| item.call.is_none()));
    store.fail("original", "interrupted", LATER).await.unwrap();
    assert_eq!(status(&store).await.state, receipt::State::Failed);
    assert!(matches!(
        store.retry(draft("second")).await.unwrap(),
        Opening::Started(_)
    ));
    invoke(&store, "second", "z").await;
    drop(store);
    let store = Store::open(&path).await.unwrap();
    assert_eq!(store.recover("santi", LATER).await.unwrap(), 1);
    let failed = status(&store).await;
    assert_eq!(failed.state, receipt::State::Failed);
    assert!(failed.transitions.last().unwrap().incident.is_some());
    assert!(matches!(
        store.retry(draft("third")).await.unwrap(),
        Opening::Started(_)
    ));
    invoke(&store, "third", "y").await;
    store.reconcile("third", LATER).await.unwrap();
    store.complete("third", 1, LATER).await.unwrap();
    let done = status(&store).await;
    assert_eq!(done.state, receipt::State::Completed);
    assert_eq!(
        done.transitions
            .iter()
            .filter_map(|step| step.turn.as_deref())
            .collect::<Vec<_>>(),
        ["original", "original", "second", "second", "third", "third"]
    );
    let expected = store.effects("strand_test").await.unwrap();
    assert_eq!(
        to_value(&done.effects).unwrap(),
        to_value(expected).unwrap()
    );
    assert_eq!(
        done.effects
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        ["y", "z", "a", "b"]
    );
    store
        .start(Turn {
            tag: "unrelated",
            strand: "strand_test",
            trigger: turn::Trigger::System,
            from: 1,
            created: LATER,
        })
        .await
        .unwrap();
    store.stage(plain("unrelated", "excluded")).await.unwrap();
    assert_eq!(
        to_value(status(&store).await).unwrap(),
        to_value(done).unwrap()
    );
}

#[tokio::test]
async fn append() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("estate.sqlite");
    let store = driving(&path).await;
    let reader = Store::open(&path).await.unwrap();
    invoke(&store, "original", "first").await;
    invoke(&store, "original", "last").await;
    let before = status(&reader).await;
    let (read, _) = tokio::join!(
        reader.receipt("inbox_test"),
        invoke(&store, "original", "between")
    );
    let after = status(&reader).await;
    assert_eq!(after.effects.len(), 3);
    let expected = store.effects("strand_test").await.unwrap();
    assert_eq!(
        to_value(&after.effects).unwrap(),
        to_value(expected).unwrap()
    );
    match read {
        Ok(Some(value)) => {
            let seen = to_value(value).unwrap();
            assert!(seen == to_value(before).unwrap() || seen == to_value(after).unwrap());
        }
        Err(error) => assert_eq!(error, "store unavailable"),
        Ok(None) => panic!("receipt disappeared"),
    }
}

async fn fault(store: &Store, tag: &str, expected: &str) {
    let error = store.effect(tag).await.unwrap_err();
    assert_eq!(error, expected);
    assert_eq!(store.receipt("inbox_test").await.unwrap_err(), error);
}

#[tokio::test]
async fn damage() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("estate.sqlite");
    let store = driving(&path).await;
    invoke(&store, "original", "last").await;
    invoke(&store, "original", "first").await;
    let mut connection = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .foreign_keys(false),
    )
    .await
    .unwrap();
    connection
        .execute(sqlx::raw_sql(
            "PRAGMA ignore_check_constraints = ON;
        UPDATE turn_strandeffect SET call_id = 900000 WHERE tag = 'last';
        UPDATE turn_strandeffect SET state = 'opaque' WHERE tag = 'first';",
        ))
        .await
        .unwrap();
    fault(&store, "first", "unknown effect state opaque").await;
    connection
        .execute(sqlx::query(
            "UPDATE turn_strandeffect SET state = 'prepared' WHERE tag = 'first'",
        ))
        .await
        .unwrap();
    fault(&store, "last", "ToolCall 900000 missing").await;
    connection
        .execute(sqlx::query(
            "UPDATE strand_turn SET strand_id = 900001 WHERE tag = 'original'",
        ))
        .await
        .unwrap();
    fault(&store, "first", "Strand 900001 missing").await;
    connection
        .execute(sqlx::query(
            "UPDATE turn_strandeffect SET call_id = 900002 WHERE tag = 'first'",
        ))
        .await
        .unwrap();
    fault(&store, "first", "ToolCall 900002 missing").await;
}
