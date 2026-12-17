use super::{chat, response, served, traced};
use santi_provider::{Provider, gemini};
use serde_json::{Value, json};

async fn check(provider: &dyn Provider, expected: Option<u64>, raw: &Value) {
    let (_, reports) = traced(provider).await;
    let [report] = reports.as_slice() else {
        panic!("expected one report for {raw}: {reports:?}");
    };
    let usage = report.usage.as_ref().expect("usage");
    assert_eq!(usage.input, Some(50));
    assert_eq!(usage.cached, Some(40));
    assert_eq!(usage.written, expected, "{raw}");
    let mut wire = json!({"input":50,"cached":40,"output":null,"reasoning":null});
    if let Some(count) = expected {
        wire["cache_write"] = json!(count);
    }
    assert_eq!(json!(usage), wire);
}

fn usage(mut fields: Value, input: &str, mut details: Value) -> Value {
    details["cached_tokens"] = json!(40);
    fields["extra"] = json!("private");
    fields[input] = json!(50);
    fields[format!("{input}_details")] = details;
    fields
}

#[tokio::test]
async fn writes() {
    for (fields, details, expected) in [
        (json!({"cache_creation_input_tokens":7}), json!({}), Some(7)),
        (json!({"cache_write_tokens":0}), json!({}), Some(0)),
        (json!({}), json!({"cache_write_tokens":3}), Some(3)),
        (
            json!({"cache_write_tokens":u64::MAX}),
            json!({}),
            Some(u64::MAX),
        ),
        (
            json!({"cache_creation_input_tokens":2,"cache_write_tokens":2}),
            json!({"cache_write_tokens":2}),
            Some(2),
        ),
        (
            json!({"prompt_cache_miss_tokens":10,"total_tokens":58}),
            json!({}),
            None,
        ),
        (json!({"cache_creation_input_tokens":-1}), json!({}), None),
        (json!({"cache_write_tokens":1.5}), json!({}), None),
        (json!({}), json!({"cache_write_tokens":"4"}), None),
        (
            json!({"cache_creation_input_tokens":null,"cache_write_tokens":3}),
            json!({}),
            None,
        ),
        (
            json!({"cache_write_tokens":3}),
            json!({"cache_write_tokens":false}),
            None,
        ),
        (
            json!({"cache_creation_input_tokens":1,"cache_write_tokens":0}),
            json!({}),
            None,
        ),
        (
            json!({"cache_write_tokens":3}),
            json!({"cache_write_tokens":4}),
            None,
        ),
    ] {
        let prompt = usage(fields.clone(), "prompt_tokens", details.clone());
        let frame = json!({"id":"chat","choices":[],"usage":prompt});
        check(&chat(served(&[&frame.to_string()])), expected, &prompt).await;

        let input = usage(fields, "input_tokens", details);
        let frame = json!({"type":"response.completed","response":{"id":"resp","usage":input}});
        check(
            &response(served(&[&frame.to_string()]), Vec::new()),
            expected,
            &input,
        )
        .await;
    }
}

#[tokio::test]
async fn metadata() {
    let frame = json!({
        "candidates":[{"finishReason":"STOP"}],
        "usageMetadata":{"promptTokenCount":50,"cachedContentTokenCount":40,"totalTokenCount":58}
    });
    let provider = gemini::Gemini::new(gemini::Config {
        provider: "test".into(),
        model: "test".into(),
        key: "test".into(),
        url: served(&[&frame.to_string()]),
        effort: None,
        ceiling: None,
        bytes: 10000,
        maintenance: 1000,
        headers: Vec::new(),
        outgoing: Default::default(),
    })
    .expect("Gemini config");
    check(&provider, None, &frame).await;
}
