use super::*;
use crate::inference::Effective;
use std::{collections::BTreeMap, sync::Arc};

struct Selected {
    provider: Arc<dyn Provider>,
    name: String,
    window: budget::Window,
    key: Vec<u8>,
}

impl Service {
    pub fn windows(mut self, windows: BTreeMap<String, budget::Window>) -> Result<Self, String> {
        budget::Window::validate(&windows)?;
        self.windows = Arc::new(windows);
        Ok(self)
    }

    pub(in crate::service) fn routed(
        &self,
        effective: &Effective,
    ) -> Result<Arc<dyn Provider>, String> {
        let provider = self.providers.build(effective)?;
        let Some(route) = &effective.source.route else {
            return Ok(provider);
        };
        let Some((name, window)) = self.windows.iter().find(|(_, w)| {
            w.model == effective.model
                && w.provider == route.provider.name
                && w.access == route.access.name
        }) else {
            return Ok(provider);
        };
        if provider.metadata().model != window.model {
            return Err(format!(
                "windows.{name}: wire model differs from admitted model"
            ));
        }
        if provider
            .output()
            .is_some_and(|n| u64::from(n) > window.output)
        {
            return Err(format!(
                "windows.{name}: output reserve is below transport tokens"
            ));
        }
        Ok(Arc::new(Selected {
            provider,
            name: format!("windows.{name}"),
            window: window.clone(),
            key: Sha256::digest(
                serde_json::to_vec(&(route, &effective.model, &effective.effort))
                    .map_err(|e| e.to_string())?,
            )
            .to_vec(),
        }))
    }
}

#[async_trait::async_trait]
impl Provider for Selected {
    fn metadata(&self) -> santi_provider::Metadata {
        self.provider.metadata()
    }
    fn window(&self) -> Option<(&str, &budget::Window, &[u8])> {
        Some((&self.name, &self.window, &self.key))
    }
    fn output(&self) -> Option<u32> {
        self.provider.output()
    }
    fn projection(&self, request: &Request) -> Option<serde_json::Value> {
        self.provider.projection(request)
    }
    fn prepare(&self, request: Request) -> Result<Request, String> {
        self.provider.prepare(request)
    }
    fn validate(&self, request: &Request) -> Result<(), String> {
        self.provider.validate(request)
    }
    fn estimate(&self, request: &Request) -> Option<budget::Estimate> {
        self.provider.estimate(request)
    }
    async fn stream(&self, request: Request) -> Result<santi_provider::Streaming, String> {
        self.provider.stream(request).await
    }
}
