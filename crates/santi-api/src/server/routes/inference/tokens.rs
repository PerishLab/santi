#[path = "../../../../tests/support/cold.rs"]
mod cold;

use super::*;
use axum::{Router, routing::post};
use santi_core::{
    budget::{Execution, Mode, Window},
    message, strand,
    stream::{Payload, Snapshot},
    turn::{Beat, Status},
};
use serde_json::{Value, json};
use std::{sync::Mutex, time::Duration};

#[derive(Clone, Copy)]
enum Script {
    Tools(usize),
    Meter { input: usize, growth: usize },
    Cold,
    Split,
}

impl Script {
    fn arguments(self, step: usize) -> Value {
        match self {
            Script::Split if step == 0 => {
                json!({"summary":"earlier","first":"msg_seed_0","last":"msg_seed_0"})
            }
            Script::Tools(_) => {
                json!({"summary":"Both commands finished. Continue without repeating them."})
            }
            _ => json!({"summary":"Keep working on the pending input."}),
        }
    }
}

fn reply(step: usize, bytes: usize, compact: bool, script: Script) -> String {
    let reply = match script {
        Script::Tools(size) => size,
        _ => 0,
    };
    let compact = compact && (reply == 0 || step != 2);
    let mut frames =
        vec![json!({"type":"response.created","response":{"id":format!("response_{step}")}})];
    let input = match script {
        Script::Meter { input, .. } if step == 0 => input,
        Script::Meter { .. } if step == 1 => 198_396,
        _ => bytes / 3,
    };
    if (matches!(script, Script::Tools(_)) && step < 2) || compact {
        let command = if cfg!(windows) {
            "Write-Output ('0' * 5999 + '1')"
        } else {
            "printf '%06000d' 1"
        };
        let (name, args) = if compact {
            ("compact", script.arguments(step))
        } else {
            ("shell", json!({"command":command}))
        };
        frames.push(json!({"type":"response.output_item.done","item":{
            "type":"function_call","call_id":format!("call_{step}"),"name":name,"arguments":args.to_string()
        }}));
    } else {
        frames.push(json!({"type":"response.output_text.delta","delta":"x".repeat(reply.max(1))}));
    }
    let usage = json!({"input_tokens":input,"input_tokens_details":{"cached_tokens":1000}});
    frames.push(json!({"type":"response.completed","response":{
        "id":format!("response_{step}"),"usage":usage
    }}));
    frames
        .into_iter()
        .map(|frame| format!("data: {frame}\n\n"))
        .collect()
}

fn provider(requests: Arc<Mutex<Vec<Value>>>, script: Script) -> Router {
    Router::new().route(
        "/v1/responses",
        post(move |body: String| async move {
            let wire: Value = serde_json::from_str(&body).unwrap();
            let mut requests = requests.lock().unwrap();
            let compact = wire["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == "compact");
            let frames = reply(requests.len(), body.len(), compact, script);
            requests.push(wire);
            ([("content-type", "text/event-stream")], frames)
        }),
    )
}

async fn run(mode: Mode, capacity: u64, reply: usize) -> (Snapshot, Vec<Value>) {
    exercise(mode, capacity, reply, Default::default()).await
}

async fn exercise(
    mode: Mode,
    capacity: u64,
    reply: usize,
    caches: crate::provider::Caches,
) -> (Snapshot, Vec<Value>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let router = provider(requests.clone(), Script::Tools(reply));
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let (_root, service) = isolated(
        Declaration {
            scenario: Some("gateway/family/routine".into()),
            ..Default::default()
        },
        &endpoint,
        (500000, 750000),
        caches,
    )
    .await;
    let window = Window {
        provider: "gateway".into(),
        access: "operator".into(),
        model: "service-model".into(),
        mode,
        capacity,
        output: 2000,
        safety: 1000,
        remind: 8000,
        prepare: 10000,
        maintain: 11000,
    };
    let service = service
        .windows([("trial".into(), window)].into())
        .unwrap()
        .bounded(Execution {
            timeout: 60,
            profile: "trial".into(),
            rounds: if reply == 0 { 3 } else { 8 },
            handoff: true,
            calls: 256,
            output: 4 * 1024 * 1024,
            shell: 8192,
            lines: 256,
            after: None,
            command: None,
            cwd: None,
        })
        .unwrap();
    let strand = service.weave().await.unwrap().strand.id;
    let audit = service.audit(&strand).await.unwrap().unwrap();
    if audit.request.estimate.estimator == "openai_responses_json_bytes_v1" {
        assert_eq!(
            audit.request.estimate.total as u64,
            audit.tokens.unwrap().bytes
        );
    }
    let mut events = service.listen().await;
    service
        .send(
            &strand,
            strand::Post {
                content: vec![message::Part::Text {
                    text: "continue".into(),
                }],
            },
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(90), async {
        let mut ended = 0;
        while ended < 2 {
            match events.recv().await.unwrap().payload {
                Payload::Turn(Beat::Completed { .. }) => ended += 1,
                Payload::Turn(Beat::Failed { .. }) => break,
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    task.abort();
    let snapshot = service.snapshot(&strand).await.unwrap().unwrap();
    let sent = std::mem::take(&mut *requests.lock().unwrap());
    (snapshot, sent)
}

#[tokio::test]
async fn maintenance() {
    let (runtime, sent) = run(Mode::Enforce, 22000, 0).await;
    assert_eq!(sent.len(), 4, "{:?}", runtime.errors);
    assert!(
        sent.iter()
            .all(|wire| wire.get("prompt_cache_key").is_none())
    );
    assert!(serde_json::to_vec(&sent[2]).unwrap().len() > 19000);
    assert_eq!(runtime.turns.len(), 2);
    assert!(runtime.turns.iter().all(|t| t.status == Status::Completed));
    assert_eq!(runtime.compacts.len(), 1);
    assert_eq!(
        runtime
            .calls
            .iter()
            .map(|c| c.tool.as_str())
            .collect::<Vec<_>>(),
        ["shell", "shell", "compact"]
    );
    assert!(runtime.calls.iter().all(|c| c.turn == runtime.turns[0].id));
    assert!(
        sent[2]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "compact")
    );
    assert!(
        sent[3]["input"]
            .to_string()
            .contains("Both commands finished")
    );
}

#[tokio::test]
async fn ceiling() {
    let (runtime, sent) = run(Mode::Enforce, 16000, 0).await;
    assert_eq!(sent.len(), 2);
    assert_eq!(runtime.turns[0].status, Status::Failed);
    let evidence = &runtime
        .errors
        .iter()
        .find(|e| e.code == "context.budget.exceeded")
        .unwrap()
        .latest
        .context["details"]["tokens"];
    assert_eq!(evidence["ceiling"], 13000);
    assert_eq!(evidence["stage"], "refuse");
    assert_eq!(evidence["basis"], "reported_input_plus_maintenance");
}

#[tokio::test]
async fn observe() {
    let (runtime, sent) = run(Mode::Observe, 16000, 0).await;
    assert_eq!(sent.len(), 3);
    assert_eq!(runtime.turns.len(), 2);
    assert!(runtime.compacts.is_empty());
    assert_eq!(runtime.calls.len(), 2);
    for wire in sent {
        assert!(
            wire["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == "shell")
        );
        assert!(!wire["input"].to_string().contains("Prepare to compact"));
    }
}

#[tokio::test]
async fn retry() {
    let (runtime, sent) = run(Mode::Enforce, 22000, 2).await;
    assert_eq!(sent.len(), 5, "{:?}", runtime.errors);
    assert!(serde_json::to_vec(&sent[3]).unwrap().len() > 19000);
    assert_eq!(sent[2]["tools"], sent[3]["tools"]);
    assert_eq!(runtime.compacts.len(), 1);
    assert!(runtime.turns.iter().all(|t| t.status == Status::Completed));
    assert_eq!(
        runtime
            .calls
            .iter()
            .map(|c| c.tool.as_str())
            .collect::<Vec<_>>(),
        ["shell", "shell", "compact"]
    );
}

#[tokio::test]
async fn overflow() {
    let (runtime, sent) = run(Mode::Enforce, 22000, 14000).await;
    assert_eq!(sent.len(), 3, "{:?}", runtime.errors);
    assert_eq!(runtime.turns[0].status, Status::Failed);
    let evidence = &runtime
        .errors
        .iter()
        .find(|e| e.code == "context.budget.exceeded")
        .unwrap()
        .latest
        .context["details"]["tokens"];
    assert_eq!(evidence["basis"], "reported_input_plus_maintenance");
    assert_eq!(evidence["stage"], "refuse");
}

#[tokio::test]
async fn cached() {
    let rule = crate::provider::Cache {
        provider: "gateway".into(),
        access: "operator".into(),
        model: "service-model".into(),
    };
    let caches = crate::provider::Caches::new([("trial".into(), rule)].into()).unwrap();
    let (runtime, sent) = exercise(Mode::Enforce, 22000, 0, caches.clone()).await;
    assert_eq!(sent.len(), 4, "{:?}", runtime.errors);
    assert_eq!(runtime.turns.len(), 2);
    assert_eq!(runtime.compacts.len(), 1);
    let key = sent[0]["prompt_cache_key"].as_str().unwrap().to_owned();
    for wire in sent {
        assert_eq!(wire["prompt_cache_key"], key);
        let size = serde_json::to_vec(&wire).unwrap().len();
        let text = wire["input"].as_array().unwrap().last().unwrap()["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(text.contains(&format!("used_bytes: {size:020}")));
    }
    let (runtime, sent) = exercise(Mode::Enforce, 16000, 0, caches).await;
    assert_eq!(sent.len(), 2);
    assert_eq!(runtime.turns[0].status, Status::Failed);
    assert!(
        runtime
            .errors
            .iter()
            .any(|e| e.code == "context.budget.exceeded")
    );
}
