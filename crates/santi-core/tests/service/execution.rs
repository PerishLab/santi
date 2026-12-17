use super::support::*;
use santi_core::service::{self, Service};
use santi_core::{budget, message, strand};
use santi_provider::Call;
use serde_json::json;

#[path = "../execution/authority.rs"]
mod authority;
#[path = "../execution/feedback.rs"]
mod feedback;
#[path = "../execution/secrets.rs"]
mod secrets;

#[path = "../execution/provider.rs"]
mod provider;
use provider::Budgeted;

#[path = "../execution/refusal.rs"]
mod refusal;

#[path = "../execution/handoff.rs"]
mod handoff;

#[path = "../execution/pause/rounds.rs"]
mod rounds;

#[path = "../execution/bounded.rs"]
mod bounded;

#[tokio::test]
async fn bounds() {
    let temp = tempfile::tempdir().expect("temp dir");
    bootstrap(&temp).await;
    let provider = Arc::new(Budgeted {
        rounds: 1,
        ..Default::default()
    });
    let service = Service::open(
        crate::SCENARIO,
        service::Config {
            database: temp.path().join("santi.sqlite").display().to_string(),
            runtime: temp.path().join("runtime").display().to_string(),
            execution: temp.path().join("execution").display().to_string(),
            bind: Some("127.0.0.1:0".to_string()),
            constitution: None,
            environment: Default::default(),
        },
        provider.clone(),
    )
    .await
    .expect("open service")
    .bounded(budget::Execution {
        handoff: false,
        timeout: 60,
        profile: "test".to_string(),
        rounds: 3,
        calls: 4,
        output: 1000,
        shell: 16,
        lines: 256,
        after: None,
        command: None,
        cwd: None,
    })
    .expect("bound service");
    let strand = service.weave().await.expect("create strand").strand;
    let posted = service
        .send(
            &strand.id,
            strand::Post {
                content: vec![message::Part::Text {
                    text: "capture output".to_string(),
                }],
            },
        )
        .await
        .expect("send strand");
    let runtime = Probe::new(&service)
        .completed(&strand.id, &accepted(&service, &posted).await.id)
        .await;
    assert_eq!(runtime.results.len(), 1);
    let output = runtime.results[0].output.as_ref().expect("tool output");
    let stdout = output["stdout"].as_str().unwrap();
    assert_eq!(output["output_truncated"], true);
    assert_eq!(output["output_limit_bytes"], 16);
    assert!(stdout.starts_with("[… 92 bytes, 0 lines omitted; full output: strand://outputs/"));
    assert!(stdout.ends_with(&format!("…]\n{}", "x".repeat(8))));
    let snapshot = service
        .audit(&strand.id)
        .await
        .expect("read budget")
        .expect("budget snapshot");
    assert_eq!(snapshot.execution.unwrap().profile, "test");
    assert_eq!(snapshot.usage.unwrap().output, stdout.len());
    assert_eq!(provider.requests.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn normalizes() {
    let temp = tempfile::tempdir().expect("temp dir");
    bootstrap(&temp).await;
    let allotment = 32;
    #[cfg(not(windows))]
    let command = r"printf '\377\377\377\377'; printf '\376\376\376\376' >&2";
    #[cfg(windows)]
    let command = "[Console]::OpenStandardOutput().Write([byte[]](255,255,255,255),0,4); [Console]::OpenStandardError().Write([byte[]](254,254,254,254),0,4)";
    let provider = Arc::new(Budgeted {
        rounds: 1,
        command: Some(command.to_string()),
        ..Default::default()
    });
    let service = Service::open(
        crate::SCENARIO,
        service::Config {
            database: temp.path().join("santi.sqlite").display().to_string(),
            runtime: temp.path().join("runtime").display().to_string(),
            execution: temp.path().join("execution").display().to_string(),
            bind: Some("127.0.0.1:0".to_string()),
            constitution: None,
            environment: Default::default(),
        },
        provider.clone(),
    )
    .await
    .expect("open service")
    .bounded(budget::Execution {
        handoff: false,
        timeout: 60,
        profile: "test".to_string(),
        rounds: 3,
        calls: 4,
        output: 100,
        shell: allotment,
        lines: 256,
        after: None,
        command: None,
        cwd: None,
    })
    .expect("bound service");
    let strand = service.weave().await.expect("create strand").strand;
    let posted = service
        .send(
            &strand.id,
            strand::Post {
                content: vec![message::Part::Text {
                    text: "capture invalid output".to_string(),
                }],
            },
        )
        .await
        .expect("send strand");
    let runtime = Probe::new(&service)
        .completed(&strand.id, &accepted(&service, &posted).await.id)
        .await;
    assert_eq!(runtime.results.len(), 1);
    let output = runtime.results[0].output.as_ref().expect("tool output");
    let stdout = output["stdout"].as_str().expect("stdout string");
    let stderr = output["stderr"].as_str().expect("stderr string");
    let captured = stdout.len() + stderr.len();
    assert!(captured <= allotment);
    assert!(stdout.contains('\u{fffd}') && stderr.contains('\u{fffd}'));
    assert_eq!(output["output_truncated"], false);
    assert_eq!(output["output_limit_bytes"], allotment);
    let snapshot = service
        .audit(&strand.id)
        .await
        .expect("read budget")
        .expect("budget snapshot");
    let usage = snapshot.usage.expect("budget usage");
    assert_eq!(usage.output, captured);
    assert!(usage.output <= allotment);
    assert_eq!(provider.requests.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn rounds() {
    let temp = tempfile::tempdir().expect("temp dir");
    bootstrap(&temp).await;
    let provider = Arc::new(Budgeted {
        rounds: usize::MAX,
        command: Some("echo round".into()),
        ..Default::default()
    });
    let service = Service::open(
        crate::SCENARIO,
        service::Config {
            database: temp.path().join("santi.sqlite").display().to_string(),
            runtime: temp.path().join("runtime").display().to_string(),
            execution: temp.path().join("execution").display().to_string(),
            bind: Some("127.0.0.1:0".to_string()),
            constitution: None,
            environment: Default::default(),
        },
        provider.clone(),
    )
    .await
    .expect("open service")
    .bounded(budget::Execution {
        handoff: false,
        timeout: 60,
        profile: "test".to_string(),
        rounds: 2,
        calls: 4,
        output: 100,
        shell: 20,
        lines: 256,
        after: None,
        command: None,
        cwd: None,
    })
    .expect("bound service");
    let strand = service.weave().await.expect("create strand").strand;
    let posted = service
        .send(
            &strand.id,
            strand::Post {
                content: vec![message::Part::Text {
                    text: "keep calling".to_string(),
                }],
            },
        )
        .await
        .expect("send strand");
    let runtime = Probe::new(&service)
        .failed(&strand.id, &accepted(&service, &posted).await.id)
        .await;
    assert_eq!(runtime.results.len(), 2);
    assert!(runtime.results[1].error.is_some());
    let incident = runtime
        .errors
        .iter()
        .find(|incident| incident.code == "runtime.execution_budget.exceeded")
        .expect("execution incident");
    assert_eq!(incident.latest.context["reason"], "provider_rounds");
    assert_eq!(provider.requests.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn stateless() {
    let temp = tempfile::tempdir().expect("temp dir");
    bootstrap(&temp).await;
    let thought = "weighing which command to run";
    let provider = Arc::new(Budgeted {
        rounds: 1,
        command: Some("true".to_string()),
        thought: Some(thought.to_string()),
        ..Default::default()
    });
    let service = Service::open(
        crate::SCENARIO,
        service::Config {
            database: temp.path().join("santi.sqlite").display().to_string(),
            runtime: temp.path().join("runtime").display().to_string(),
            execution: temp.path().join("execution").display().to_string(),
            bind: Some("127.0.0.1:0".to_string()),
            constitution: None,
            environment: Default::default(),
        },
        provider.clone(),
    )
    .await
    .expect("open service");
    let strand = service.weave().await.expect("create strand").strand;
    let posted = service
        .send(
            &strand.id,
            strand::Post {
                content: vec![message::Part::Text {
                    text: "run something".to_string(),
                }],
            },
        )
        .await
        .expect("send strand");
    let runtime = Probe::new(&service)
        .completed(&strand.id, &accepted(&service, &posted).await.id)
        .await;
    assert_eq!(runtime.results.len(), 1);
    assert!(
        runtime
            .thinking
            .iter()
            .any(|span| span.summary.as_deref() == Some(thought))
    );
    let requests = provider.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(!format!("{:?}", requests[1].input).contains(thought));
}

#[path = "../execution/memory.rs"]
mod memory;
