use super::{Openai, Request};
use santi_model::inference::Route;
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Clone)]
pub struct Cache(Sha256);

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cache")
    }
}

impl Default for Cache {
    fn default() -> Self {
        let mut hash = Sha256::new();
        hash.update(b"santi/responses/prompt-cache/v1\0");
        hash.update(Uuid::new_v4().as_bytes());
        hash.update(Uuid::new_v4().as_bytes());
        Self(hash)
    }
}

impl Openai {
    pub fn cached(mut self, cache: &Cache, route: &Route) -> Self {
        let mut hash = cache.0.clone();
        hash.update(route.provider.id.to_be_bytes());
        hash.update(route.access.id.to_be_bytes());
        for field in [
            &route.provider.name,
            &route.access.name,
            &route.custody,
            &self.config.model,
        ] {
            hash.update((field.len() as u64).to_be_bytes());
            hash.update(field.as_bytes());
        }
        self.cache = Some(Cache(hash));
        self
    }

    pub(super) fn key(&self, request: &Request) -> Option<String> {
        let mut hash = self.cache.as_ref()?.0.clone();
        let strand = request.strand.as_deref()?;
        if request.model != self.config.model || strand.trim().is_empty() {
            return None;
        }
        hash.update((strand.len() as u64).to_be_bytes());
        hash.update(strand.as_bytes());
        Some(hex::encode(&hash.finalize()[..16]))
    }
}
