use super::*;
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = budget::Mode)]
pub enum Mode {
    Observe,
    Enforce,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = budget::Window)]
pub struct Window {
    pub provider: String,
    pub access: String,
    pub model: String,
    pub mode: Mode,
    pub capacity: u64,
    pub output: u64,
    pub safety: u64,
    pub remind: u64,
    pub prepare: u64,
    pub maintain: u64,
}

impl Window {
    pub fn ceiling(&self) -> u64 {
        self.capacity
            .saturating_sub(self.output)
            .saturating_sub(self.safety)
    }

    pub fn validate(windows: &BTreeMap<String, Self>) -> Result<(), String> {
        let mut seen = HashSet::new();
        for (name, w) in windows {
            let error = |reason: &str| format!("windows.{name}: {reason}");
            if [name, &w.provider, &w.access, &w.model]
                .iter()
                .any(|s| s.trim().is_empty() || s.trim() != s.as_str())
            {
                return Err(error(
                    "expected a name, provider, access and exact wire model",
                ));
            }
            if !seen.insert((&w.provider, &w.access, &w.model)) {
                return Err(error("duplicate provider, access and model"));
            }
            if w.output == 0 || w.safety == 0 || w.ceiling() == 0 {
                return Err(error(
                    "capacity must exceed output plus safety, both positive",
                ));
            }
            if !(0 < w.remind && w.remind < w.prepare && w.prepare < w.maintain) {
                return Err(error("expected 0 < remind < prepare < maintain"));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[schema(as = budget::Stage)]
pub enum Stage {
    Continue,
    Remind,
    Prepare,
    Maintain,
    Refuse,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[schema(as = budget::Tokens, description = "Ordinary tools with pending input. Estimated full input includes cache reads once. Stage is advisory in observe mode. Archive is a default candidate subject to revalidation at compact time.")]
pub struct Tokens {
    pub source: String,
    pub window: Window,
    pub ceiling: u64,
    pub estimate: u64,
    pub bytes: u64,
    pub basis: String,
    pub previous: Option<u64>,
    pub delta: Option<u64>,
    pub stage: Stage,
    pub archive: Option<crate::compact::Range>,
}

impl Tokens {
    pub fn pressed(&self) -> bool {
        self.window.mode == Mode::Enforce && matches!(self.stage, Stage::Maintain | Stage::Refuse)
    }
}
