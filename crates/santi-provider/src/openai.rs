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
}

impl Openai {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            client: Client::new(),
        }
    }
}

#[async_trait]
impl Provider for Openai {
    fn projection(&self, request: &Request) -> Option<serde_json::Value> {
        Some(body(&self.config, request.clone()))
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
        let body = body(&self.config, request);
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
mod retry;
mod stream;
use body::*;
use retry::*;
