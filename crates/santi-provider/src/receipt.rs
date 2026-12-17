use std::time::Instant;

use reqwest::Response;
use serde_json::Value;

use crate::{Receipt, Usage};

pub const RECEIPT: &[&str] = &["x-request-id"];

pub const DENIED: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
];

pub(crate) fn received(response: &Response, allowed: &[String], sent: Instant) -> Receipt {
    let headers = allowed
        .iter()
        .map(|name| name.to_ascii_lowercase())
        .filter(|name| !DENIED.contains(&name.as_str()))
        .filter_map(|name| {
            let value = response.headers().get(name.as_str())?.to_str().ok()?;
            Some((name, value.to_string()))
        })
        .collect();
    Receipt {
        status: response.status().as_u16(),
        elapsed: u64::try_from(sent.elapsed().as_millis()).unwrap_or(u64::MAX),
        headers,
    }
}

pub(crate) fn counted(usage: &Value, input: &str, output: &str) -> Usage {
    let details = &usage[format!("{input}_details")];
    Usage {
        input: usage[input].as_u64(),
        cached: details["cached_tokens"].as_u64(),
        written: written(usage, details),
        output: usage[output].as_u64(),
        reasoning: usage[format!("{output}_details")]["reasoning_tokens"].as_u64(),
    }
}

fn written(usage: &Value, details: &Value) -> Option<u64> {
    let mut counts = [
        usage.get("cache_creation_input_tokens"),
        usage.get("cache_write_tokens"),
        details.get("cache_write_tokens"),
    ]
    .into_iter()
    .flatten();
    let first = counts.next()?.as_u64()?;
    counts
        .all(|value| value.as_u64() == Some(first))
        .then_some(first)
}
