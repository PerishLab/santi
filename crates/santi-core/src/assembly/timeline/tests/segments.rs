use super::*;
use keel::adapt::db::Sqlite;
use santi_estate::Thinking;

const TURN: &str = "turn_segments";

async fn ponder(store: &Store, tag: &str) -> Result<(), String> {
    store
        .ponder(Thinking {
            tag,
            turn: TURN,
            response: Some("response"),
            created: AT,
        })
        .await?;
    Ok(())
}

fn record(width: usize, index: usize) -> thinking::Round {
    thinking::Round {
        continuation: index.is_multiple_of(2).then(|| {
            Box::new(thinking::Continuation {
                calls: width,
                provider: "synthetic".into(),
                model: "fixed".into(),
                endpoint: "http://provider.invalid".into(),
                parts: Some(vec![json!({"index":index})]),
                content: None,
            })
        }),
        calls: vec!["shell".into(); width],
        ..Default::default()
    }
}

async fn exchanges(store: &Store, pairs: usize, groups: usize) -> Result<(), String> {
    let width = pairs / groups;
    for index in 0..groups {
        let tag = format!("span_{index}");
        ponder(store, &tag).await?;
        store.chronicle(&tag, &record(width, index)).await?;
        store
            .conclude(&tag, thinking::Reason::Called, LATER)
            .await?;
        let range = index * width..(index + 1) * width;
        for i in range.clone() {
            call(store, TURN, i).await?;
        }
        for i in range.rev() {
            reply(store, i).await?;
        }
    }
    Ok(())
}

async fn compare(store: &Store, path: &str) -> Result<Vec<Item>, String> {
    let result = history(store, STRAND).await?;
    assert_eq!(result.projection.path, path);
    let timeline = Timeline {
        store,
        strand: STRAND,
    };
    let mut calls = BTreeMap::new();
    let receipts = store.receptions(STRAND).await?;
    let mut actual = result.input.iter();
    for entry in store.entries(STRAND).await? {
        let Some(expected) = timeline.project(&entry, &mut calls, &receipts).await? else {
            continue;
        };
        match (&expected, actual.next().expect("missing item")) {
            (Item::Continuation(a), Item::Continuation(b)) => assert_eq!(a, b),
            (Item::Boundary, Item::Boundary) => {}
            (a, b) => assert_eq!(fields(a), fields(b)),
        }
    }
    assert!(actual.next().is_none());
    Ok(result.input)
}

#[tokio::test]
async fn groups() -> Result<(), String> {
    for (pairs, groups) in [(5, 1), (6, 1), (6, 2), (6, 3), (6, 6)] {
        let temp = tempfile::tempdir().unwrap();
        let store = open(&temp).await?;
        start(&store, TURN, 0).await?;
        ponder(&store, "late").await?;
        exchanges(&store, pairs, groups).await?;
        ponder(&store, "failed").await?;
        store.falter("failed", "interrupted", LATER).await?;
        let path = if pairs == 5 { "short" } else { "batch" };
        let before = compare(&store, path).await?;
        assert_eq!(before.len(), 2 * pairs + groups);
        assert!(matches!(before[0], Item::Continuation(_)));
        store.chronicle("late", &thinking::Round::default()).await?;
        let after = compare(&store, path).await?;
        assert_eq!(after.len(), before.len() + 1);
        assert!(matches!(after[0], Item::Boundary));
    }
    Ok(())
}

#[tokio::test]
async fn faults() -> Result<(), String> {
    let temp = tempfile::tempdir().unwrap();
    let store = open(&temp).await?;
    start(&store, TURN, 0).await?;
    ponder(&store, "damaged").await?;
    exchanges(&store, 6, 2).await?;
    let db = Sqlite::file(temp.path().join("history.sqlite"))
        .await
        .unwrap();
    let core = keel::bind(santi_estate::graph(), db).await.unwrap().share();
    let key = async |tag: &str| {
        core.one(&keel::form("ThinkingSpan").when("tag", keel::Op::Eq, tag))
            .await
            .unwrap()
            .unwrap()
            .key()
            .to_string()
    };
    core.put(
        "ThinkingFailure",
        &[
            ("thinking", &key("span_1").await),
            ("error", "failed"),
            ("finished", LATER),
        ],
    )
    .await
    .unwrap();
    let conflict = store.thinking("span_1").await.unwrap_err();
    assert_eq!(conflict, "thinking span has conflicting outcomes");
    assert_eq!(assemble(&store, STRAND).await.unwrap_err(), conflict);
    core.put(
        "Round",
        &[("thinking", &key("damaged").await), ("record", "{")],
    )
    .await
    .unwrap();
    let error = store.thinking("damaged").await.unwrap_err();
    assert!(error.starts_with("thinking round record unreadable"));
    assert_eq!(
        store.segments(&["span_1", "damaged"]).await.unwrap_err(),
        conflict
    );
    assert_eq!(
        store.segments(&["damaged", "span_1"]).await.unwrap_err(),
        error
    );
    assert_eq!(assemble(&store, STRAND).await.unwrap_err(), error);
    Ok(())
}
