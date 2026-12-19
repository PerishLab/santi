use super::*;
use santi_estate::{Call, Reply, Strand, Turn};
use santi_model::turn;

mod segments;

const AT: &str = "2026-12-18T10:00:00Z";
const LATER: &str = "2026-12-18T10:00:01Z";
const STRAND: &str = "strand_batch";

async fn open(temp: &tempfile::TempDir) -> Result<Store, String> {
    let store = Store::bootstrap(
        temp.path().join("history.sqlite"),
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    )
    .await?;
    store.seed("soul_batch", AT).await?;
    store
        .weave(Strand {
            tag: STRAND,
            soul: "soul_batch",
            label: None,
            parent: None,
            fork: None,
            inference: None,
            created: AT,
        })
        .await?;
    Ok(store)
}

async fn start(store: &Store, turn: &str, from: i64) -> Result<(), String> {
    store
        .start(Turn {
            tag: turn,
            strand: STRAND,
            trigger: turn::Trigger::System,
            from,
            created: AT,
        })
        .await?;
    Ok(())
}

async fn call(store: &Store, turn: &str, index: usize) -> Result<(), String> {
    store
        .calling(Call {
            tag: &format!("call_{index}"),
            turn,
            tool: "shell",
            arguments: &json!({"index":index}),
            created: AT,
        })
        .await?;
    Ok(())
}

async fn reply(store: &Store, index: usize) -> Result<(), String> {
    store
        .replying(Reply {
            tag: &format!("reply_{index}"),
            call: &format!("call_{index}"),
            output: (index != 5).then_some(&json!(index)),
            error: (index == 5).then_some("synthetic failure"),
            created: LATER,
        })
        .await?;
    Ok(())
}

fn fields(item: &Item) -> (&str, &str, &str) {
    match item {
        Item::Call { call, name, raw } => (call, name, raw),
        Item::Output { call, output } => (call, "", output),
        _ => panic!("unexpected item"),
    }
}

#[tokio::test]
async fn threshold() -> Result<(), String> {
    let temp = tempfile::tempdir().unwrap();
    let store = open(&temp).await?;
    start(&store, "turn_first", 0).await?;
    for index in 0..5 {
        call(&store, "turn_first", index).await?;
        reply(&store, index).await?;
    }
    let short = history(&store, STRAND).await?;
    assert_eq!(
        (short.projection.path, short.projection.pairs),
        ("short", 5)
    );
    store.complete("turn_first", 10, LATER).await?;
    start(&store, "turn_second", 10).await?;
    call(&store, "turn_second", 5).await?;
    reply(&store, 5).await?;
    let full = history(&store, STRAND).await?;
    assert_eq!((full.projection.path, full.projection.pairs), ("batch", 6));
    assert!(
        short
            .input
            .iter()
            .map(fields)
            .eq(full.input[..10].iter().map(fields))
    );
    let Item::Output { call: wire, output } = &full.input[11] else {
        panic!("missing failure")
    };
    assert_eq!(wire, "call_5");
    let failed: serde_json::Value = serde_json::from_str(output).unwrap();
    assert_eq!(failed["error"], "synthetic failure");
    assert_eq!(failed["timing"]["call_to_result_ms"], 1000);

    call(&store, "turn_second", 6).await?;
    let pending = history(&store, STRAND).await?;
    assert_eq!(
        (pending.projection.path, pending.projection.pairs),
        ("incomplete", 6)
    );
    assert!(
        full.input
            .iter()
            .map(fields)
            .eq(pending.input[..12].iter().map(fields))
    );
    assert_eq!(pending.input.len(), 13);
    reply(&store, 6).await?;
    let mut entries = store.entries(STRAND).await?;
    entries.swap(0, 1);
    let mut projection = Projection::default();
    assert!(
        batch::select(&store, &entries, &mut projection)
            .await
            .is_empty()
    );
    assert_eq!(projection.path, "fallback");
    entries.swap(0, 1);
    entries[3].target = "result_missing".into();
    assert!(
        batch::select(&store, &entries, &mut projection)
            .await
            .is_empty()
    );
    assert_eq!(projection.path, "fallback");
    Ok(())
}

#[tokio::test]
async fn chunks() -> Result<(), String> {
    let temp = tempfile::tempdir().unwrap();
    let store = open(&temp).await?;
    start(&store, "turn_many", 0).await?;
    for index in 0..129 {
        call(&store, "turn_many", index).await?;
    }
    for index in (0..129).rev() {
        reply(&store, index).await?;
    }
    let full = history(&store, STRAND).await?;
    assert_eq!(full.projection.path, "batch");
    assert_eq!((full.projection.pairs, full.projection.chunks), (129, 2));
    assert_eq!(full.input.len(), 258);
    for index in 0..129 {
        let id = format!("call_{index}");
        assert!(matches!(&full.input[index], Item::Call { call, .. } if call == &id));
        assert!(matches!(&full.input[257-index], Item::Output { call, .. } if call == &id));
    }
    let entries = store.entries(STRAND).await?;
    let mut projection = Projection::default();
    let items = batch::select(&store, &entries[1..257], &mut projection).await;
    assert_eq!((projection.pairs, projection.chunks), (128, 1));
    assert!(
        items
            .iter()
            .flatten()
            .map(fields)
            .eq(full.input[1..257].iter().map(fields))
    );
    Ok(())
}
