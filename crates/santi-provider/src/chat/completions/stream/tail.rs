use std::time::Duration;

use bytes::Bytes;
use futures_core::Stream;
use futures_util::StreamExt;
use tokio::time::{Instant, timeout_at};

use super::{Chunk, Event, Report, Trace, kind, reported};

#[derive(Default)]
pub(super) struct Tail {
    deadline: Option<Instant>,
    remaining: Option<usize>,
    closed: bool,
}

impl Tail {
    pub(super) fn pending(&self) -> bool {
        self.remaining.is_some()
    }

    pub(super) fn start(&mut self, report: Option<&Report>) {
        self.remaining = Some(64 * 1024);
        self.closed = report.is_some_and(|report| report.usage.is_some());
    }

    pub(super) fn close(&mut self) {
        self.closed = true;
    }

    pub(super) fn failed(&mut self, error: String) -> Result<(), String> {
        if !self.pending() {
            return Err(error);
        }
        self.close();
        Ok(())
    }

    pub(super) fn accept(&mut self, size: usize) -> bool {
        if let Some(remaining) = &mut self.remaining {
            if size > *remaining {
                self.close();
                return false;
            }
            *remaining -= size;
        }
        !self.closed
    }

    pub(super) async fn next(
        &mut self,
        bytes: &mut (impl Stream<Item = Result<Bytes, reqwest::Error>> + Unpin),
    ) -> Option<Result<Bytes, reqwest::Error>> {
        if self.closed {
            return None;
        }
        if !self.pending() {
            return bytes.next().await;
        }
        let deadline = *self
            .deadline
            .get_or_insert_with(|| Instant::now() + Duration::from_secs(1));
        if Instant::now() >= deadline {
            return None;
        }
        match timeout_at(deadline, bytes.next()).await {
            Ok(Some(Ok(chunk))) => Some(Ok(chunk)),
            _ => None,
        }
    }

    pub(super) fn finish(
        &mut self,
        payload: &str,
        response: Option<&str>,
        mapped: &mut Vec<Event>,
    ) {
        self.close();
        let Ok(frame) = serde_json::from_str::<Chunk>(payload) else {
            return;
        };
        if Some(frame.id.as_str()) == response
            && frame.choices.is_empty()
            && let Some(report) = reported(payload)
        {
            mapped.push(Event::Traced(Trace::Raw {
                kind: kind(payload),
                mapped: Vec::new(),
            }));
            mapped.push(Event::Traced(Trace::Reported(report)));
        }
    }
}
