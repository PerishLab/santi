use super::{Bounds, Capture, Outcome, Prepared, bound, captured};
use crate::service::interrupt::Control;
use std::{io, process::ExitStatus, time::Duration};
use tokio::{process::Child, task::JoinHandle};

type Reader = JoinHandle<Result<bound::Pipe, String>>;

#[cfg(windows)]
use super::windows;

struct Process {
    #[cfg(windows)]
    tree: windows::Tree,
    child: Child,
    #[cfg(unix)]
    group: Option<u32>,
    stdout: Reader,
    stderr: Reader,
}

#[derive(Default)]
struct Pending {
    status: Option<io::Result<ExitStatus>>,
    stdout: Option<Result<bound::Pipe, String>>,
    stderr: Option<Result<bound::Pipe, String>>,
}

struct Collected {
    status: ExitStatus,
    stdout: bound::Pipe,
    stderr: bound::Pipe,
}

enum End {
    Complete,
    Expired,
    Stopped(crate::turn::Cause),
}

pub(in crate::service::tools) async fn ran(
    prepared: Prepared,
    bounds: Bounds,
    control: &Control,
) -> Outcome {
    #[cfg(windows)]
    if let Some(cause) = control.cause() {
        return stopped(cause);
    }
    let Prepared { command, cwd } = prepared;
    let mut process = match Process::spawn(command, bounds.bytes).await {
        Ok(process) => process,
        Err(error) => return error,
    };
    let (end, pending) = process.wait(bounds.timeout, control).await;
    #[cfg(windows)]
    let end = control.cause().map_or(end, End::Stopped);
    let parts = match process.collect(pending, &end).await {
        Ok(parts) => parts,
        Err(error) => return error,
    };
    if let End::Stopped(cause) = end {
        return stopped(cause);
    }
    #[cfg(windows)]
    if matches!(end, End::Expired)
        && let Some(cause) = control.cause()
    {
        return stopped(cause);
    }
    let seconds = bounds.timeout.as_secs_f64();
    let output = captured(Capture {
        status: parts.status,
        stdout: parts.stdout,
        stderr: parts.stderr,
        cwd,
        bounds,
    });
    match (end, output) {
        (End::Expired, Outcome::Captured(mut output)) => {
            output["timed_out"] = true.into();
            output["timeout_seconds"] = seconds.into();
            Outcome::Expired(output)
        }
        (_, output) => output,
    }
}

fn unknown(error: String) -> Outcome {
    #[cfg(windows)]
    let error = format!("{error}; partial external effects remain possible");
    Outcome::Unknown(error)
}

fn stopped(cause: crate::turn::Cause) -> Outcome {
    Outcome::Stopped(format!(
        "shell process tree interrupted by {}",
        cause.encode()
    ))
}

impl Process {
    async fn spawn(command: std::process::Command, bytes: Option<usize>) -> Result<Self, Outcome> {
        let mut command = tokio::process::Command::from(command);
        command.kill_on_drop(true);
        #[cfg(windows)]
        let tree = windows::Tree::prepare(&mut command)
            .map_err(|error| Outcome::Failed(format!("failed to prepare shell job: {error}")))?;
        let mut child = command
            .spawn()
            .map_err(|error| Outcome::Failed(format!("failed to spawn shell process: {error}")))?;
        let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
            #[cfg(windows)]
            return Err(windows::cleanup(&mut child, io::Error::other("missing shell pipe")).await);
            #[cfg(not(windows))]
            let _ = child.start_kill();
            #[cfg(not(windows))]
            return Err(Outcome::Unknown(
                "shell was spawned but stdout or stderr pipe was unavailable".into(),
            ));
        };
        #[cfg(windows)]
        if let Err(error) = tree.launch(&child) {
            return Err(windows::cleanup(&mut child, error).await);
        }
        Ok(Self {
            #[cfg(windows)]
            tree,
            #[cfg(unix)]
            group: child.id(),
            child,
            stdout: tokio::spawn(bound::piped(stdout, bytes)),
            stderr: tokio::spawn(bound::piped(stderr, bytes)),
        })
    }

    async fn wait(&mut self, timeout: Duration, control: &Control) -> (End, Pending) {
        let mut pending = Pending::default();
        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);
        let end = loop {
            if pending.status.is_some() && pending.stdout.is_some() && pending.stderr.is_some() {
                break End::Complete;
            }
            tokio::select! {
                status = self.child.wait(), if pending.status.is_none() => pending.status = Some(status),
                stdout = &mut self.stdout, if pending.stdout.is_none() => pending.stdout = Some(joined(stdout, "stdout")),
                stderr = &mut self.stderr, if pending.stderr.is_none() => pending.stderr = Some(joined(stderr, "stderr")),
                cause = control.wait() => break End::Stopped(cause),
                _ = &mut deadline => break End::Expired,
            }
        };
        (end, pending)
    }

    async fn collect(&mut self, mut pending: Pending, end: &End) -> Result<Collected, Outcome> {
        let interrupted = !matches!(end, End::Complete);
        if interrupted && let Err(error) = self.kill() {
            self.stdout.abort();
            self.stderr.abort();
            return Err(unknown(format!(
                "shell deadline/stop could not reclaim its process group: {error}"
            )));
        }
        let finish = async {
            let parts = pending.finish(self).await?;
            #[cfg(windows)]
            self.tree.settle(interrupted).await?;
            Ok(parts)
        };
        match tokio::time::timeout(Duration::from_secs(1), finish).await {
            Ok(result) => result.map_err(unknown),
            Err(_) => {
                self.stdout.abort();
                self.stderr.abort();
                #[cfg(windows)]
                return Err(unknown(
                    "shell job, status or output pipes did not settle after interruption".into(),
                ));
                #[cfg(not(windows))]
                Err(Outcome::Unknown("shell process was interrupted but its status or output pipes did not close; partial external effects remain possible".into()))
            }
        }
    }

    fn kill(&mut self) -> io::Result<()> {
        #[cfg(unix)]
        if let Some(group) = self.group {
            let result = unsafe { libc::kill(-(group as i32), libc::SIGKILL) };
            if result != 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ESRCH) {
                    return Err(error);
                }
            }
        }
        #[cfg(windows)]
        self.tree.terminate()?;
        #[cfg(not(any(unix, windows)))]
        self.child.start_kill()?;
        Ok(())
    }
}

impl Pending {
    async fn finish(&mut self, process: &mut Process) -> Result<Collected, String> {
        if self.status.is_none() {
            self.status = Some(process.child.wait().await);
        }
        if self.stdout.is_none() {
            self.stdout = Some(joined((&mut process.stdout).await, "stdout"));
        }
        if self.stderr.is_none() {
            self.stderr = Some(joined((&mut process.stderr).await, "stderr"));
        }
        Ok(Collected {
            status: self
                .status
                .take()
                .expect("collected status")
                .map_err(|error| error.to_string())?,
            stdout: self.stdout.take().expect("collected stdout")?,
            stderr: self.stderr.take().expect("collected stderr")?,
        })
    }
}

fn joined(
    result: Result<Result<bound::Pipe, String>, tokio::task::JoinError>,
    stream: &str,
) -> Result<bound::Pipe, String> {
    result.map_err(|_| format!("{stream} capture task panicked"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;

    async fn invoke(command: &str, timeout: Duration, control: &Control) -> Outcome {
        let temp = tempfile::tempdir().unwrap();
        let mut command = super::super::shell(command);
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        ran(
            Prepared {
                command,
                cwd: temp.path().to_path_buf(),
            },
            Bounds {
                timeout,
                bytes: Some(1024),
                lines: Some(16),
                saved: None,
            },
            control,
        )
        .await
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn foreground() {
        for command in ["sleep 30", "printf before; sleep 30 &"] {
            let started = std::time::Instant::now();
            let result = invoke(command, Duration::from_millis(150), &Control::new()).await;
            let Outcome::Expired(output) = result else {
                panic!("expected a bounded deadline result")
            };
            assert_eq!(output["timed_out"], true);
            assert!(started.elapsed() < Duration::from_secs(3));
            if command.starts_with("printf") {
                assert_eq!(output["stdout"], "before");
                assert_eq!(output["exit_code"], 0);
            }
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn foreground() {
        for (command, stdout) in [
            ("Start-Sleep -Seconds 30", ""),
            (
                "[Console]::Out.Write('before'); [Console]::Out.Flush(); Start-Sleep -Seconds 30",
                "before",
            ),
        ] {
            let started = std::time::Instant::now();
            let result = invoke(command, Duration::from_millis(1500), &Control::new()).await;
            let Outcome::Expired(output) = result else {
                panic!("expected a bounded deadline result")
            };
            assert_eq!(output["timed_out"], true);
            assert_eq!(output["stdout"], stdout);
            assert!(started.elapsed() < Duration::from_secs(10));
        }
    }

    #[tokio::test]
    async fn completed() {
        #[cfg(not(windows))]
        let command = "printf ready";
        #[cfg(windows)]
        let command = "[Console]::Out.Write('ready')";
        let result = invoke(command, Duration::from_secs(5), &Control::new()).await;
        let Outcome::Captured(output) = result else {
            panic!("short command must complete")
        };
        assert_eq!(output["stdout"], "ready");
        assert!(output.get("timed_out").is_none());
    }

    #[tokio::test]
    async fn stopped() {
        let control = Control::new();
        control.stop(crate::turn::Cause::Operator);
        #[cfg(not(windows))]
        let command = "sleep 30";
        #[cfg(windows)]
        let command = "Start-Sleep -Seconds 30";
        let result = invoke(command, Duration::from_secs(5), &control).await;
        assert!(matches!(result, Outcome::Stopped(_)));
    }
}
