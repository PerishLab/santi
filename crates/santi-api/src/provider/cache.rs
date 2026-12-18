use super::*;
use santi_core::{
    inference,
    provider::Resolver,
    sources::{Record, validate},
};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cache {
    pub provider: String,
    pub access: String,
    pub model: String,
}

#[derive(Clone, Default)]
pub struct Caches(BTreeSet<Cache>);

impl Caches {
    pub fn new(entries: BTreeMap<String, Cache>) -> Result<Self, String> {
        let mut routes = BTreeSet::new();
        for (name, route) in entries {
            let error = |reason: &str| format!("caches.{name}: {reason}");
            if !validate::name(&name) {
                return Err(error("invalid policy name"));
            }
            if !inference::word(&route.provider) {
                return Err(error("invalid provider name"));
            }
            if !validate::name(&route.access) {
                return Err(error("invalid access name"));
            }
            if !validate::wire(&route.model) {
                return Err(error("invalid wire model"));
            }
            if !routes.insert(route) {
                return Err(error("duplicate provider, access and model"));
            }
        }
        Ok(Self(routes))
    }
}

struct Cached<'a> {
    catalog: Catalog<'a>,
    caches: Caches,
    scope: Option<openai::Cache>,
}

impl<'a> Catalog<'a> {
    pub fn cached(self, caches: Caches) -> impl Resolver + 'a {
        Cached {
            catalog: self,
            scope: (!caches.0.is_empty()).then(openai::Cache::default),
            caches,
        }
    }
}

impl Resolver for Cached<'_> {
    fn resolve(&self, layers: &[(&Declaration, Origin)]) -> Result<Effective, String> {
        self.catalog.resolve(layers)
    }

    fn selecting(
        &self,
        layers: &[(&Declaration, Origin)],
        rows: &[Record],
    ) -> Result<Effective, String> {
        self.catalog.selecting(layers, rows)
    }

    fn build(&self, effective: &Effective) -> Result<Arc<dyn Provider>, String> {
        let profile = self.catalog.configured(effective)?;
        if let (Some(scope), Resolved::Responses(config), Some(route)) =
            (&self.scope, &profile, effective.source.route.as_deref())
            && self.caches.0.iter().any(|rule| {
                rule.provider == route.provider.name
                    && rule.access == route.access.name
                    && rule.model == config.model
            })
        {
            return Ok(Arc::new(responses(config.clone())?.cached(scope, route)));
        }
        build(profile)
    }
}

#[cfg(test)]
mod tests;
