use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use crate::config::{Layout, Profile};
use crate::provider::Caches;
use santi_core::inference::Declaration;
use santi_core::soul;

#[derive(Debug)]
pub struct Runtime {
    pub operator: Option<PathBuf>,
    pub bind: String,
    pub port: u16,
    pub inference: Declaration,
    pub windows: BTreeMap<String, santi_core::budget::Window>,
    pub custody: BTreeMap<String, Profile>,
    pub environment: BTreeMap<String, String>,
    pub paths: Layout,
    pub grace: Duration,
    pub retention: Duration,
    pub github: Github,
    pub feishu: Feishu,
    pub capability: Option<santi_core::capability::Issuer>,
    pub execution: santi_core::budget::Execution,
    pub constitution: Option<PathBuf>,
    pub memory: usize,
    pub materials: santi_core::material::Sources,
    pub souls: BTreeMap<String, soul::Identity>,
}

#[derive(Debug, Default)]
pub struct Github {
    pub login: Option<String>,
    pub allow: Option<String>,
}

#[derive(Debug, Default)]
pub struct Feishu {
    pub acknowledge: Option<String>,
    pub feedback: Option<Feedback>,
    pub secret: Option<String>,
    pub allow: Option<String>,
}

static HELD: OnceLock<(Runtime, Caches)> = OnceLock::new();

pub fn hold(runtime: Runtime) {
    configured(runtime, Caches::default());
}

pub fn configured(runtime: Runtime, caches: Caches) {
    let _ = HELD.set((runtime, caches));
}

pub fn operator() -> Option<&'static std::path::Path> {
    HELD.get()?.0.operator.as_deref()
}

pub fn held() -> &'static Runtime {
    &boot().0
}

pub(crate) fn caches() -> &'static Caches {
    &boot().1
}

fn boot() -> &'static (Runtime, Caches) {
    HELD.get()
        .expect("the runtime is resolved once at boot, before any use")
}

#[derive(Debug)]
pub struct Feedback {
    pub profile: String,
    pub app: String,
}

impl Feedback {
    pub fn new(profile: String, app: String) -> Result<Self, String> {
        if profile.is_empty()
            || profile.len() > 64
            || !profile
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err("invalid Feishu feedback profile".into());
        }
        if !app.starts_with("cli_")
            || app.len() > 128
            || !app.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err("invalid Feishu feedback App ID".into());
        }
        Ok(Self { profile, app })
    }
}
