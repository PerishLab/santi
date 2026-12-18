use santi_provider::openai::Config;
use santi_provider::{Event, Trace};

#[tokio::test]
async fn sent() {
    let body = posted(Config {
        outgoing: Default::default(),
        key: "test-key".to_string(),
        model: "gpt-5.5".to_string(),
        url: String::new(),
        effort: Some("medium".to_string()),
        summary: Some("auto".to_string()),
        ceiling: Some(4096),
        bytes: None,
        maintenance: None,
        headers: Vec::new(),
        attempts: None,
    })
    .await;

    assert_eq!(body["reasoning"]["effort"], "medium");
    assert_eq!(body["reasoning"]["summary"], "auto");
    assert_eq!(body["max_output_tokens"], 4096);
    assert_eq!(body["stream"], true);
    assert_eq!(body["store"], false);
    assert_eq!(body["stream_options"]["include_obfuscation"], false);
    assert_eq!(body["instructions"], "system guidance");
    assert_eq!(body["input"][0]["content"][0]["type"], "input_text");
    assert_eq!(body["tools"][0]["name"], "compact");
    assert_eq!(body["tools"][0]["strict"], false);
    let absorb = serde_json::json!({
        "type": "array",
        "items": { "type": "string" }
    });
    let parameters = serde_json::json!({
        "type": "object",
        "properties": {
            "summary": { "type": "string" },
            "first": { "type": "string" },
            "last": { "type": "string" },
            "absorb": absorb
        },
        "required": ["summary"],
        "additionalProperties": false
    });
    assert_eq!(body["tools"][0]["parameters"], parameters);
}

#[tokio::test]
async fn omitted() {
    let body = posted(Config {
        outgoing: Default::default(),
        key: "test-key".to_string(),
        model: "gpt-4.1".to_string(),
        url: String::new(),
        effort: None,
        summary: None,
        ceiling: None,
        bytes: None,
        maintenance: None,
        headers: Vec::new(),
        attempts: None,
    })
    .await;

    assert!(body.get("prompt_cache_key").is_none());
    assert!(body.get("reasoning").is_none());
    assert!(body.get("max_output_tokens").is_none());
    assert_eq!(body["store"], false);
}

#[tokio::test]
async fn unstored() {
    let body = bare(Config {
        outgoing: Default::default(),
        key: "test-key".to_string(),
        model: "gpt-4.1".to_string(),
        url: String::new(),
        effort: None,
        summary: None,
        ceiling: None,
        bytes: None,
        maintenance: None,
        headers: Vec::new(),
        attempts: None,
    })
    .await;

    assert_eq!(body["store"], false);
}

#[tokio::test]
async fn identified() {
    let events = events(vec![
        r#"data: {"type":"response.created","response":{"id":"resp_tool"}}"#,
        r#"data: {"type":"response.output_item.done","item":{"type":"function_call","id":"item_shell","call_id":"call_shell","name":"shell","arguments":"{\"cmd\":\"pwd\"}"}}"#,
    ])
    .await;

    let [
        Event::Started {
            response: Some(response),
        },
        Event::Called(call),
    ] = events.as_slice()
    else {
        panic!("unexpected identified event sequence");
    };
    assert_eq!(response, "resp_tool");
    assert_eq!(call.response, "resp_tool");
    assert_eq!(call.call, "call_shell");
    assert_eq!(call.name, "shell");
}

#[tokio::test]
async fn summaries() {
    let events = events(vec![
        r#"data: {"type":"response.created","response":{"id":"resp_reasoning"}}"#,
        r#"data: {"type":"response.reasoning_summary_text.delta","delta":"looking "}"#,
        r#"data: {"type":"response.reasoning_summary_text.delta","delta":"closely"}"#,
        r#"data: {"type":"response.reasoning_summary_text.done","text":"looking closely"}"#,
    ])
    .await;

    assert!(matches!(
        events.as_slice(),
        [
            Event::Started { .. },
            Event::Thinking(first),
            Event::Thinking(second),
            Event::Thought(done),
        ] if first == "looking " && second == "closely" && done == "looking closely"
    ));
}

#[tokio::test]
async fn summarized() {
    let events = events(vec![
        r#"data: {"type":"response.output_item.done","item":{"type":"reasoning","id":"rs_1","summary":[{"type":"summary_text","text":"First. "},{"type":"summary_text","text":"Second."}]}}"#,
    ])
    .await;

    assert!(matches!(
        events.as_slice(),
        [Event::Thought(summary)] if summary == "First. Second."
    ));
}

#[tokio::test]
async fn traced() {
    let events = captured(vec![
        r#"data: {"type":"response.created","response":{"id":"resp_trace"}}"#,
        r#"data: {"type":"response.output_text.delta","delta":"ok"}"#,
    ])
    .await;

    assert!(
        events
            .iter()
            .any(|event| { matches!(event, Event::Traced(Trace::Chunk { .. })) })
    );
    assert!(events.iter().any(|event| {
        matches!(
            event,
            Event::Traced(Trace::Raw {
                kind,
                mapped,
            }) if kind == "response.created"
                && mapped == &vec!["response_started".to_string()]
        )
    }));
}

#[tokio::test]
async fn replays() {
    assert_eq!(
        replayed().await,
        serde_json::json!({
            "type": "function_call",
            "call_id": "call_1",
            "name": "shell",
            "arguments": "{}",
        })
    );
}

#[path = "openai/relay.rs"]
mod relay;
#[path = "openai/support.rs"]
mod support;
use relay::*;
use support::*;

#[tokio::test]
async fn absorbed() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind test server");
    let url = format!("http://{}", listener.local_addr().expect("local address"));
    let server = std::thread::spawn(move || {
        answered(
            &listener,
            r#"{"type":"error","error":{"message":"stream_read_error"}}"#,
        );
        answered(
            &listener,
            r#"{"type":"response.output_text.delta","delta":"recovered"}"#,
        );
    });
    let events = collected(url, Some(2)).await;
    let retried = events
        .iter()
        .position(|event| matches!(event, Event::Traced(Trace::Retried { attempt: 1, .. })))
        .unwrap_or_else(|| panic!("retry is traced: {events:?}"));
    let spoken = events
        .iter()
        .position(|event| matches!(event, Event::Text(text) if text == "recovered"))
        .unwrap_or_else(|| panic!("recovered text arrives: {events:?}"));
    assert!(retried < spoken);
    assert!(!events.iter().any(|event| matches!(event, Event::Failed(_))));
    server.join().expect("server thread");
}

#[tokio::test]
async fn propagated() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind test server");
    let url = format!("http://{}", listener.local_addr().expect("local address"));
    let server = std::thread::spawn(move || {
        answered(
            &listener,
            concat!(
                r#"{"type":"response.output_text.delta","delta":"spoken"}"#,
                "\n\n",
                r#"data: {"type":"error","error":{"message":"stream_read_error"}}"#
            ),
        );
    });
    let events = collected(url, Some(2)).await;
    server.join().expect("server thread");
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::Text(text) if text == "spoken"))
    );
    assert!(events.iter().any(|event| matches!(event, Event::Failed(_))));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::Traced(Trace::Retried { .. })))
    );
}
