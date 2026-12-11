use super::{Call, Reply, Store};
use crate::{Strand, Turn};
use keel::adapt::db::Sqlite;
use keel::atom::Kind as Atom;
use keel::bond::Kind as Bond;
use keel::spec::Spec;
use santi_model::turn;
use serde_json::json;

const NOW: &str = "2026-12-11T00:00:00Z";
const CALL: &str = "functions.shell:0";

fn prior() -> keel::Graph {
    let mut graph = keel::Graph::new();
    for spec in crate::graph().nodes().values() {
        if spec.name() != "ToolCall" {
            graph.add(spec.clone());
        }
    }
    graph.add(
        Spec::build("ToolCall")
            .sole("tag", Atom::Text)
            .field("tool", Atom::Text)
            .field("arguments", Atom::Text)
            .field("created", Atom::Text)
            .root("turn", Bond::Many2one, "Turn")
            .freeze()
            .seal(),
    );
    graph
}

async fn seed(store: &Store) {
    store.seed("soul_test", NOW).await.unwrap();
    store
        .weave(Strand {
            tag: "strand_test",
            soul: "soul_test",
            label: None,
            parent: None,
            fork: None,
            inference: None,
            created: NOW,
        })
        .await
        .unwrap();
    store
        .start(Turn {
            tag: "turn_test",
            strand: "strand_test",
            trigger: turn::Trigger::Send,
            from: 0,
            created: NOW,
        })
        .await
        .unwrap();
    store
        .calling(Call {
            tag: CALL,
            turn: "turn_test",
            tool: "shell",
            arguments: &json!({"command": "echo legacy"}),
            created: NOW,
        })
        .await
        .unwrap();
    store
        .replying(Reply {
            tag: "result_test",
            call: CALL,
            output: Some(&json!({"stdout": "legacy"})),
            error: None,
            created: NOW,
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn reopens() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("estate.sqlite");
    let wire = Sqlite::file(&path).await.unwrap();
    let core = keel::bootstrap(prior(), wire)
        .unwrap()
        .seal("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        .await
        .unwrap()
        .share();
    let store = Store { core };
    seed(&store).await;
    drop(store);

    let store = Store::open(&path).await.unwrap();
    let call = store.call(CALL).await.unwrap().unwrap();
    assert_eq!(call.id, CALL);
    assert!(call.call.is_none());
    let history = store.calls("strand_test").await.unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, CALL);
    assert!(history[0].call.is_none());
    let results = store.replied("turn_test").await.unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].call, CALL);
    assert_eq!(results[0].output, Some(json!({"stdout": "legacy"})));
}
