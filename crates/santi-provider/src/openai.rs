use async_trait::async_trait;
use futures_core::Stream;
use reqwest::Client;
use serde::Deserialize;
use std::sync::Arc;

use crate::{Metadata, Provider, Request, Streaming};

#[derive(Debug, Clone)]
pub struct Config {
    pub outgoing: crate::Headers,
    pub key: String,
    pub model: String,
    pub url: String,
    pub effort: Option<String>,
    pub summary: Option<String>,
    pub ceiling: Option<u32>,
    pub bytes: Option<usize>,
    pub maintenance: Option<usize>,
    pub attempts: Option<u32>,
    pub headers: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Openai {
    config: Config,
    client: Client,
    cache: Option<Cache>,
}

impl Openai {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            client: Client::new(),
            cache: None,
        }
    }
}

#[async_trait]
impl Provider for Openai {
    fn projection(&self, request: &Request) -> Option<serde_json::Value> {
        Some(body(self, request.clone()))
    }
    fn estimate(&self, request: &Request) -> Option<santi_model::budget::Estimate> {
        self.cache.as_ref()?;
        let body = body(self, request.clone());
        body.get("prompt_cache_key")?;
        Some(santi_model::budget::Estimate {
            estimator: "openai_responses_json_bytes_v1".into(),
            items: body["input"].as_array()?.len() as i64,
            input: serde_json::to_vec(&body["input"]).ok()?.len() as i64,
            instructions: request.instructions.as_ref().map_or(0, |s| s.len() as i64),
            tools: body
                .get("tools")
                .map(serde_json::to_vec)
                .transpose()
                .ok()?
                .map_or(0, |v| v.len() as i64),
            total: serde_json::to_vec(&body).ok()?.len() as i64,
        })
    }
    fn output(&self) -> Option<u32> {
        self.config.ceiling
    }
    fn metadata(&self) -> Metadata {
        Metadata {
            provider: Arc::from("openai"),
            model: self.config.model.clone(),
            budget: self.config.bytes.map(|bytes| crate::Cap {
                bytes,
                maintenance: self
                    .config
                    .maintenance
                    .unwrap_or(bytes.saturating_add(bytes / 2)),
                source: "provider_config".to_string(),
            }),
        }
    }

    async fn stream(&self, request: Request) -> Result<Streaming, String> {
        let url = format!("{}/responses", self.config.url.trim_end_matches('/'));
        let headers = self.config.outgoing.render(request.strand.as_deref())?;
        let body = body(self, request);
        let sent = std::time::Instant::now();
        let response = self
            .client
            .post(&url)
            .bearer_auth(&self.config.key)
            .headers(headers.clone())
            .json(&body)
            .send()
            .await
            .map_err(|error| error.to_string())?;
        if !response.status().is_success() {
            let status = response.status();
            let detail = response.text().await.unwrap_or_default();
            return Err(format!(
                "openai responses request failed: {status} {detail}"
            ));
        }
        let receipt = crate::receipt::received(&response, &self.config.headers, sent);
        Ok(Box::pin(retried(
            Attempt {
                outgoing: headers,
                client: self.client.clone(),
                url,
                key: self.config.key.clone(),
                body,
                rounds: self.config.attempts.unwrap_or(2).max(1),
                headers: self.config.headers.clone(),
            },
            (response, receipt),
        )))
    }
}

mod body;
mod cache;
pub use cache::Cache;
mod retry;
mod stream;
use body::*;
use retry::*;
