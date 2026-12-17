use async_trait::async_trait;
use futures_core::Stream;
use reqwest::Client;
use std::sync::Arc;

use crate::{Metadata, Provider, Request, Streaming};

#[derive(Debug, Clone)]
pub struct Config {
    pub outgoing: crate::Headers,
    pub provider: String,
    pub key: String,
    pub model: String,
    pub url: String,
    pub thinking: Option<String>,
    pub replay: Replay,
    pub effort: Option<String>,
    pub ceiling: Option<u32>,
    pub bytes: Option<usize>,
    pub maintenance: Option<usize>,
    pub headers: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Replay {
    #[default]
    Stateless,
    History,
}

#[derive(Debug, Clone)]
pub struct Chat {
    config: Config,
    client: Client,
}

impl Chat {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            client: Client::new(),
        }
    }
}

#[async_trait]
impl Provider for Chat {
    fn projection(&self, request: &Request) -> Option<serde_json::Value> {
        Some(body(&self.config, request.clone()))
    }
    fn output(&self) -> Option<u32> {
        self.config.ceiling
    }
    fn metadata(&self) -> Metadata {
        Metadata {
            provider: Arc::from(self.config.provider.clone()),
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

    fn prepare(&self, request: Request) -> Result<Request, String> {
        replay::prepare(&self.config, request)
    }

    fn validate(&self, request: &Request) -> Result<(), String> {
        replay::validate(&self.config, request, false)
    }

    fn estimate(&self, request: &Request) -> Option<santi_model::budget::Estimate> {
        let prompt = prompt(request);
        let body = body(&self.config, request.clone());
        let messages = body["messages"].as_array()?;
        let history = match prompt {
            Some(_) => &messages[1..],
            None => messages.as_slice(),
        };
        let input = serde_json::to_vec(history).ok()?.len() as i64;
        let tools = body
            .get("tools")
            .map(serde_json::to_vec)
            .transpose()
            .ok()?
            .map_or(0, |bytes| bytes.len()) as i64;
        Some(santi_model::budget::Estimate {
            estimator: "chat_completions_json_bytes_v1".into(),
            items: messages.len() as i64,
            input,
            instructions: prompt.map_or(0, |text| text.len() as i64),
            tools,
            total: serde_json::to_vec(&body).ok()?.len() as i64,
        })
    }

    async fn stream(&self, request: Request) -> Result<Streaming, String> {
        let request = self.prepare(request)?;
        replay::validate(&self.config, &request, true)?;
        let headers = self.config.outgoing.render(request.strand.as_deref())?;
        let continuation = santi_model::thinking::Continuation {
            calls: 0,
            provider: self.config.provider.clone(),
            model: request.model.clone(),
            endpoint: self.config.url.clone(),
            parts: None,
            content: None,
        };
        let sent = std::time::Instant::now();
        let response = self
            .client
            .post(format!(
                "{}/chat/completions",
                self.config.url.trim_end_matches('/')
            ))
            .bearer_auth(&self.config.key)
            .headers(headers)
            .json(&body(&self.config, request))
            .send()
            .await
            .map_err(|error| error.to_string())?;
        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!(
                "{} chat completions request failed: {status} {body}",
                self.config.provider
            ));
        }
        let receipt = crate::receipt::received(&response, &self.config.headers, sent);
        Ok(Box::pin(frames(
            receipt,
            response.bytes_stream(),
            continuation,
        )))
    }
}

fn prompt(request: &Request) -> Option<&str> {
    request
        .instructions
        .as_deref()
        .filter(|text| !text.trim().is_empty())
}

mod body;
mod message;
mod replay;
mod stream;
use body::*;
use stream::*;

#[cfg(test)]
mod tests;
