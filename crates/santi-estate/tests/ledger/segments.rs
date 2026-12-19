use super::{NOW, SUDO};
use santi_estate::{Store, Strand, Thinking, Turn};
use santi_model::{thinking, turn};
use serde_json::json;
use sqlx::{
    Connection, Executor,
    sqlite::{SqliteConnectOptions, SqliteConnection},
};

async fn seed(store: &Store) -> Result<(), String> {
    store.seed("soul", NOW).await?;
    store
        .weave(Strand {
            tag: "strand",
            soul: "soul",
            label: None,
            parent: None,
            fork: None,
            inference: None,
            created: NOW,
        })
        .await?;
    for (from, turn, tag) in [
        (0, "first", "completed"),
        (1, "second", "failed"),
        (2, "third", "running"),
    ] {
        store
            .start(Turn {
                tag: turn,
                strand: "strand",
                trigger: turn::Trigger::System,
                from,
                created: NOW,
            })
            .await?;
        store
            .ponder(Thinking {
                tag,
                turn,
                response: Some(tag),
                created: NOW,
            })
            .await?;
        store.refine(tag, None, Some(turn), NOW).await?;
        match from {
            0 => {
                store
                    .chronicle(
                        tag,
                        &thinking::Round {
                            calls: vec!["shell".into(), "read".into()],
                            code: Some(200),
                            ..Default::default()
                        },
                    )
                    .await?;
                store.conclude(tag, thinking::Reason::Called, NOW).await?;
            }
            1 => {
                store.falter(tag, "provider failure", NOW).await?;
            }
            _ => break,
        }
        store.complete(turn, from + 1, NOW).await?;
    }
    Ok(())
}

#[tokio::test]
async fn ordered() -> Result<(), String> {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("estate.sqlite");
    let store = Store::bootstrap(&path, SUDO).await?;
    seed(&store).await?;
    assert!(store.segments(&[]).await?.is_empty());
    assert!(store.segments(&["running"; 129]).await.is_err());
    let tags = ["running", "failed", "completed", "failed"];
    let spans = store.segments(&tags).await?;
    assert_eq!(spans.len(), tags.len());
    for (tag, span) in tags.into_iter().zip(spans) {
        assert_eq!(json!(span), json!(store.thinking(tag).await?.unwrap()));
    }
    assert_eq!(
        store.segments(&["completed", "gone"]).await.unwrap_err(),
        "thinking gone missing"
    );

    let mut connection = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .foreign_keys(false),
    )
    .await
    .unwrap();
    connection
        .execute("UPDATE turn_thinkingspan SET turn_id = 900000 WHERE tag = 'failed'")
        .await
        .unwrap();
    let error = store.thinking("failed").await.unwrap_err();
    assert_eq!(error, "Turn 900000 missing");
    assert_eq!(store.segments(&tags).await.unwrap_err(), error);
    assert_eq!(store.segments(&["running", "completed"]).await?.len(), 2);
    Ok(())
}
