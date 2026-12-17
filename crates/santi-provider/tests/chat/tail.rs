use std::{
    io::Write,
    net::{TcpListener, TcpStream},
    time::Duration,
};

use futures_util::{FutureExt, StreamExt};
use santi_provider::Streaming;
use tokio::time::timeout;

use super::*;

const TEXT: &str = r#"data: {"id":"r","choices":[{"delta":{"content":"ok"}}]}"#;
const STOP: &str = r#"data: {"id":"r","choices":[{"delta":{},"finish_reason":"stop"}]}"#;
const LENGTH: &str = r#"data: {"id":"r","choices":[{"delta":{},"finish_reason":"length"}]}"#;
const USAGE: &str =
    r#"data: {"id":"r","choices":[],"usage":{"prompt_tokens":9,"completion_tokens":3}}"#;
const DONE: &str = "data: [DONE]";

#[tokio::test]
async fn ordered() {
    for (finish, status) in [(STOP, "stop"), (LENGTH, "length")] {
        let events = captured(vec![TEXT, finish, USAGE, DONE]).await;
        let measurement = events.iter().position(|event| {
            matches!(event, Event::Traced(Trace::Reported(report)) if report.usage.is_some())
        }).unwrap();
        let completion = events
            .iter()
            .position(|event| matches!(event, Event::Completed { .. }))
            .unwrap();
        assert!(
            measurement < completion,
            "measurement={measurement} completion={completion}"
        );
        assert_eq!(completion + 1, events.len());
        assert!(events.iter().any(|event| {
            matches!(event, Event::Traced(Trace::Reported(report)) if report.status.as_deref() == Some(status))
        }));
    }
}

async fn opened(first: &'static str) -> (Streaming, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        body(&mut socket);
        write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{first}\n").unwrap();
        socket
    });
    let stream = connected(address).await;
    (stream, server.join().unwrap())
}

async fn delivered(stream: &mut Streaming, socket: &mut TcpStream, tail: &str) {
    let mut received = 0;
    write!(socket, "\n{tail}").unwrap();
    while received <= tail.len() {
        match stream.next().await.unwrap().unwrap() {
            Event::Traced(Trace::Chunk { bytes }) => received += bytes,
            Event::Started { .. } | Event::Retained(_) => (),
            event => panic!("unexpected event {event:?}"),
        }
    }
}

async fn finished(first: &'static str) -> (Streaming, TcpStream) {
    let (mut stream, socket) = opened(first).await;
    loop {
        if let Event::Traced(Trace::Reported(report)) = stream.next().await.unwrap().unwrap() {
            assert!(report.status.is_some());
            assert!(report.usage.is_none());
            return (stream, socket);
        }
    }
}

#[tokio::test]
async fn split() {
    for finish in [STOP, LENGTH] {
        let (mut stream, mut socket) = finished(finish).await;
        let (prefix, rest) = USAGE.split_at(30);
        delivered(&mut stream, &mut socket, prefix).await;
        write!(socket, "{rest}\n\n").unwrap();
        let mut measured = None;
        loop {
            match stream.next().await.unwrap().unwrap() {
                Event::Traced(Trace::Reported(report)) => measured = report.usage,
                Event::Traced(_) => (),
                Event::Completed { response } => {
                    assert_eq!(response.as_deref(), Some("r"));
                    break;
                }
                event => panic!("unexpected event {event:?}"),
            }
        }
        let usage = measured.expect("usage before first completion");
        assert_eq!((usage.input, usage.output), (Some(9), Some(3)));
    }
}

#[tokio::test]
async fn sentinel() {
    let (mut stream, mut socket) = finished(STOP).await;
    delivered(&mut stream, &mut socket, "data: [DONE]\r\n").await;
    assert!(matches!(
        stream.next().now_or_never(),
        Some(Some(Ok(Event::Completed { .. })))
    ));
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn stalled() {
    let (mut stream, _socket) = finished(LENGTH).await;
    timeout(Duration::from_secs(5), completed(&mut stream))
        .await
        .unwrap();
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn isolated() {
    let foreign = r#"data: {"id":"other","choices":[],"usage":{"prompt_tokens":50}}"#;
    let calls = r#"data: {"id":"r","choices":[{"delta":{"tool_calls":[{"index":0,"id":"late"}]},"finish_reason":"tool_calls"}]}"#;
    for extra in [
        vec![],
        vec![DONE, USAGE],
        vec![foreign],
        vec![TEXT, calls, LENGTH],
        vec![calls],
        vec!["data: invalid"],
    ] {
        let mut lines = vec![TEXT, STOP];
        lines.extend(extra);
        let captured = captured(lines).await;
        assert!(!captured.iter().any(|event| matches!(event, Event::Traced(Trace::Reported(report)) if report.usage.is_some())));
        let events = captured
            .into_iter()
            .filter(|event| !matches!(event, Event::Traced(_)))
            .collect::<Vec<_>>();
        assert!(
            matches!(events.as_slice(), [Event::Started { .. }, Event::Text(text), Event::Retained(_), Event::Completed { response }] if text == "ok" && response.as_deref() == Some("r"))
        );
    }
}

#[tokio::test]
async fn inline() {
    let finish = r#"data: {"id":"r","choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":12}}"#;
    let events = captured(vec![finish, USAGE, DONE]).await;
    let usage = events
        .iter()
        .filter_map(|event| match event {
            Event::Traced(Trace::Reported(report)) => report.usage.as_ref()?.input,
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(usage, [12]);
    assert!(matches!(events.last(), Some(Event::Completed { .. })));
}

#[tokio::test]
async fn interrupted() {
    let events = events(vec![TEXT]).await;
    assert!(matches!(
        events.as_slice(),
        [Event::Started { .. }, Event::Text(_)]
    ));
    let (mut stream, _socket) = opened("data: invalid").await;
    while let Some(event) = stream.next().await {
        if event.is_err() {
            return;
        }
        assert!(!matches!(event, Ok(Event::Completed { .. })));
    }
    panic!("missing parse error");
}
