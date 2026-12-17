use super::*;
use crate::service::interrupt::Control;
use std::{
    fs, io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    process::Stdio,
    time::Duration,
};

use windows_sys::Win32::{
    Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
};

fn command(role: &str) -> std::process::Command {
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    let path = module_path!().split_once("::").unwrap().1;
    child.args(["--exact", &format!("{path}::fixture"), "--nocapture"]);
    child.env("SANTI_SHELL_FIXTURE", role);
    child
}

#[test]
fn fixture() {
    let Ok(role) = std::env::var("SANTI_SHELL_FIXTURE") else {
        return;
    };
    match role.as_str() {
        "leaf" => {
            println!("before{}before", "x".repeat(8192));
            eprintln!("error{}error", "y".repeat(8192));
            fs::write("pid", std::process::id().to_string()).unwrap();
            std::thread::sleep(Duration::from_secs(5));
        }
        "wait" | "exit" => {
            let mut leaf = command("leaf").spawn().unwrap();
            if role == "exit" {
                std::process::exit(0);
            }
            leaf.wait().unwrap();
        }
        _ => panic!("unexpected fixture role"),
    }
}

async fn observe(path: &Path) -> OwnedHandle {
    loop {
        if let Ok(text) = fs::read_to_string(path.join("pid"))
            && let Ok(pid) = text.parse()
        {
            let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
            assert!(!handle.is_null(), "{}", io::Error::last_os_error());
            return unsafe { OwnedHandle::from_raw_handle(handle) };
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn bounds(timeout: Duration) -> Bounds {
    Bounds {
        timeout,
        bytes: Some(1024),
        lines: Some(16),
        saved: None,
    }
}

async fn run(role: &str, stop: bool) -> Outcome {
    let home = tempfile::tempdir().unwrap();
    let cwd = home.path().to_owned();
    let mut command = command(role);
    command
        .current_dir(&cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let control = Control::new();
    let timeout = if stop {
        Duration::from_secs(5)
    } else {
        Duration::from_secs(1)
    };
    let witness = async {
        let handle = tokio::time::timeout(Duration::from_secs(4), observe(home.path()))
            .await
            .unwrap();
        assert_eq!(
            unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) },
            WAIT_TIMEOUT
        );
        if stop {
            control.stop(crate::turn::Cause::Operator);
        }
        handle
    };
    let started = std::time::Instant::now();
    let (result, handle) = tokio::join!(
        ran(Prepared { command, cwd }, bounds(timeout), &control),
        witness
    );

    assert_eq!(
        unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) },
        WAIT_OBJECT_0
    );
    assert!(started.elapsed() < Duration::from_secs(5));
    result
}

#[tokio::test]
async fn deadlines() {
    for role in ["exit", "wait"] {
        let result = run(role, false).await;
        let Outcome::Expired(output) = result else {
            panic!("expected bounded timeout for {role}");
        };
        assert_eq!(output["timed_out"], true);
        assert_eq!(output["timeout_seconds"], 1.0);
        assert_eq!(output["output_truncated"], true);
        assert_eq!(output["exit_code"] == 0, role == "exit");
        for (stream, marker) in [("stdout", "before"), ("stderr", "error")] {
            let text = output[stream].as_str().unwrap();
            assert!(
                text.contains(marker) && text.len() < 1024,
                "{stream} {text:?}"
            );
        }
    }
}

#[tokio::test]
async fn operator() {
    let result = run("wait", true).await;
    assert!(matches!(result, Outcome::Stopped(reason) if reason.contains("operator")));
}

#[tokio::test]
async fn uncertain() {
    let mut command = shell("exit 0");
    command.stdout(Stdio::null()).stderr(Stdio::null());
    let prepared = Prepared {
        command,
        cwd: ".".into(),
    };
    let result = ran(prepared, bounds(Duration::from_secs(1)), &Control::new()).await;
    assert!(
        matches!(result, Outcome::Unknown(reason) if reason.contains("partial external effects"))
    );
}

#[tokio::test]
async fn independent() {
    let mut command = tokio::process::Command::new("cmd.exe");
    command
        .args(["/d", "/c", "set /p value= & exit /b 0"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let tree = windows::Tree::prepare(&mut command).unwrap();
    let mut member = command.spawn().unwrap();
    tree.launch(&member).unwrap();
    tree.settle(false).await.unwrap();
    drop(tree);
    assert!(member.wait().await.unwrap().success());
}
