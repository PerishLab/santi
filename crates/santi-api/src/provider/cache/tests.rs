use super::*;
use axum::{Router, routing::post};
use futures_util::StreamExt;
use santi_core::sources::{Definition, Protocol};
use santi_provider::{Item, Request};

fn profiles(protocol: Protocol, endpoint: &str) -> BTreeMap<String, Profile> {
    toml::from_str(&format!(
        "[operator]\nkind='{}'\napi_key='fixture-secret'\nbase_url='{endpoint}'\nbytes=100000",
        protocol.label()
    ))
    .unwrap()
}

fn rules(provider: &str, access: &str, model: &str) -> Caches {
    let rule = Cache {
        provider: provider.into(),
        access: access.into(),
        model: model.into(),
    };
    Caches::new([("trial".into(), rule)].into()).unwrap()
}

fn selected(resolver: &dyn Resolver, protocol: Protocol, url: &str, id: i64) -> Effective {
    let mut rows = estate::tests::graph();
    rows[3].id = id;
    rows[3].definition = Definition::Access {
        name: "direct".into(),
        provider: 1,
        protocol,
        endpoint: url.into(),
        credential: "custody://operator".into(),
    };
    let Definition::Offering { access, .. } = &mut rows[4].definition else {
        unreachable!()
    };
    *access = id;
    let declaration = Declaration {
        scenario: Some("gateway/family/review".into()),
        ..Default::default()
    };
    resolver
        .selecting(&[(&declaration, Origin::Service)], &rows)
        .unwrap()
}

fn request() -> Request {
    Request {
        strand: Some("ss_private".into()),
        model: "offered".into(),
        instructions: Some("private prompt".into()),
        input: vec![Item::Message {
            role: "user".into(),
            content: "hello".into(),
        }],
        tools: None,
        previous: None,
    }
}

#[test]
fn omitted() {
    let url = "https://fixture.invalid/v1";
    for protocol in [Protocol::Responses, Protocol::Chat, Protocol::Gemini] {
        let custody = profiles(protocol, url);
        let catalog = Catalog { custody: &custody };
        let effective = selected(&catalog, protocol, url, 4);
        let plain = catalog.build(&effective).unwrap();
        let request = request();
        let body = plain.projection(&request).unwrap();
        assert!(body.get("prompt_cache_key").is_none());
        let mut policies = vec![
            Caches::default(),
            rules("other", "direct", "offered"),
            rules("gateway", "other", "offered"),
            rules("gateway", "direct", "Offered"),
        ];
        let exact = rules("gateway", "direct", "offered");
        if protocol == Protocol::Responses {
            let resolver = Catalog { custody: &custody }.cached(exact);
            let provider = resolver.build(&effective).unwrap();
            for strand in [None, Some("".into()), Some("  ".into())] {
                let missing = Request {
                    strand,
                    ..request.clone()
                };
                assert_eq!(provider.projection(&missing).unwrap(), body);
                assert_eq!(provider.estimate(&missing), None);
            }
        } else {
            policies.push(exact);
        }
        for policy in policies {
            let resolver = Catalog { custody: &custody }.cached(policy);
            let provider = resolver.build(&effective).unwrap();
            assert_eq!(provider.projection(&request).unwrap(), body);
            assert_eq!(provider.estimate(&request), plain.estimate(&request));
        }
    }
}

#[test]
fn isolation() {
    let url = "https://fixture.invalid/v1";
    let custody = profiles(Protocol::Responses, url);
    let instance = || Catalog { custody: &custody }.cached(rules("gateway", "direct", "offered"));
    let resolver = instance();
    let key = |resolver: &dyn Resolver, id, request: &Request| {
        let effective = selected(resolver, Protocol::Responses, url, id);
        let provider = resolver.build(&effective).unwrap();
        provider.projection(request).unwrap()["prompt_cache_key"].clone()
    };
    let mut request = request();
    let first = key(&resolver, 4, &request);
    let text = first.as_str().unwrap();
    assert_eq!(text.len(), 32);
    assert!(text.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_ne!(first, key(&instance(), 4, &request));
    assert_ne!(first, key(&resolver, 14, &request));
    request.instructions = None;
    request.input.push(Item::Output {
        call: "tool".into(),
        output: "changed".into(),
    });
    assert_eq!(first, key(&resolver, 4, &request));
    request.strand = Some("ss_second".into());
    assert_ne!(first, key(&resolver, 4, &request));
    request.model = "different".into();
    assert!(key(&resolver, 4, &request).is_null());
}

#[tokio::test]
async fn retry() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let custody = profiles(Protocol::Responses, &url);
    let resolver = Catalog { custody: &custody }.cached(rules("gateway", "direct", "offered"));
    let effective = selected(&resolver, Protocol::Responses, &url, 4);
    let provider = resolver.build(&effective).unwrap();
    let request = request();
    let body = provider.projection(&request).unwrap();
    assert!(body["prompt_cache_key"].is_string());
    let bytes = serde_json::to_vec(&body).unwrap();
    assert_eq!(
        provider.estimate(&request).unwrap().total,
        bytes.len() as i64
    );
    let (tx, mut rx) = tokio::sync::mpsc::channel(2);
    let app = Router::new().route(
        "/v1/responses",
        post(move |wire: String| async move {
            let frame = if tx.capacity() == 2 {
                r#"{"type":"error","error":{"message":"stream_read_error"}}"#
            } else {
                r#"{"type":"response.completed","response":{"id":"done"}}"#
            };
            tx.send(wire).await.unwrap();
            (
                [("content-type", "text/event-stream")],
                format!("data: {frame}\n\n"),
            )
        }),
    );
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let mut events = provider.stream(request).await.unwrap();
        while let Some(event) = events.next().await {
            event.unwrap();
        }
        for _ in 0..2 {
            assert_eq!(rx.recv().await.unwrap().as_bytes(), bytes);
        }
    })
    .await
    .unwrap();
    task.abort();
}
