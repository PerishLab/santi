use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use radicula_config::Cascade;
use santi_api::config::{Layout, Profile, env, home};
use santi_api::runtime::{self, Runtime};
use santi_core::soul;

mod execution;
mod memory;
pub mod origin;
mod webhook;
pub use execution::Execution;
pub use memory::Memory;
pub use webhook::Webhooks;

#[derive(Debug, Cascade)]
#[cascade(section)]
pub struct Listen {
    pub host: String,
    pub port: u16,
    pub prefix: String,
}

impl Default for Listen {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_string(),
            port: 43307,
            prefix: String::new(),
        }
    }
}

impl Listen {
    pub fn address(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

#[derive(Debug, Default, Cascade)]
#[cascade(strict)]
pub struct Config {
    pub scenario: Option<String>,
    #[cascade(name = "reasoning_effort")]
    pub effort: Option<String>,
    #[cascade(section)]
    pub listen: Listen,
    #[cascade(section)]
    pub server: Server,
    #[cascade(section)]
    pub jobs: Jobs,
    #[cascade(section)]
    pub paths: Paths,
    #[cascade(section)]
    pub webhooks: Webhooks,
    #[cascade(section)]
    pub capability: Capability,
    #[cascade(section)]
    pub execution: Execution,
    #[cascade(section)]
    pub memory: Memory,
    pub materials: santi_core::material::Sources,
    pub environment: BTreeMap<String, String>,
    pub caches: BTreeMap<String, santi_api::provider::Cache>,
    pub windows: BTreeMap<String, santi_core::budget::Window>,
    pub custody: BTreeMap<String, Profile>,
    pub souls: BTreeMap<String, soul::Identity>,
}

#[derive(Debug, Cascade)]
#[cascade(section)]
pub struct Jobs {
    #[cascade(name = "acknowledged_retention_seconds")]
    pub retention: u64,
}

impl Default for Jobs {
    fn default() -> Self {
        Self {
            retention: santi_api::RETENTION,
        }
    }
}

impl Jobs {
    pub fn retention(&self) -> Result<Duration, String> {
        if self.retention == 0 {
            return Err("acknowledged job retention must be greater than zero".to_string());
        }
        Ok(Duration::from_secs(self.retention))
    }
}

#[derive(Debug, Cascade)]
#[cascade(section)]
pub struct Server {
    pub operator: Option<PathBuf>,
    pub grace: u64,
}

impl Default for Server {
    fn default() -> Self {
        Server {
            grace: 30,
            operator: None,
        }
    }
}

#[derive(Debug, Default, Cascade)]
#[cascade(section)]
pub struct Paths {
    pub database: Option<PathBuf>,
    pub runtime: Option<PathBuf>,
    pub execution: Option<PathBuf>,
    pub charter: Option<PathBuf>,
}

#[derive(Cascade)]
#[cascade(section)]
pub struct Capability {
    pub issuer: String,
    pub audience: String,
    #[cascade(name = "key_id")]
    pub kid: String,
    #[cascade(name = "private_key")]
    pub private: String,
    #[cascade(name = "ttl_seconds")]
    pub ttl: u64,
}

impl Default for Capability {
    fn default() -> Self {
        Self {
            issuer: String::new(),
            audience: String::new(),
            kid: String::new(),
            private: String::new(),
            ttl: 120,
        }
    }
}

impl std::fmt::Debug for Capability {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Capability")
            .field("issuer", &self.issuer)
            .field("audience", &self.audience)
            .field("key_id", &self.kid)
            .field("private_key", &"[redacted]")
            .field("ttl_seconds", &self.ttl)
            .finish()
    }
}

impl Capability {
    fn issuer(&self) -> Result<Option<santi_core::capability::Issuer>, String> {
        let configured = [
            self.issuer.as_str(),
            self.audience.as_str(),
            self.kid.as_str(),
            self.private.as_str(),
        ]
        .iter()
        .any(|value| !value.trim().is_empty());
        if !configured {
            return Ok(None);
        }
        santi_core::capability::Issuer::new(
            &self.issuer,
            &self.audience,
            santi_core::capability::Key {
                id: &self.kid,
                private: &self.private,
            },
            self.ttl,
        )
        .map(Some)
    }
}

pub fn path(over: Option<&str>) -> PathBuf {
    over.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| env("SANTI_CONFIG").map(PathBuf::from))
        .unwrap_or_else(|| home().join("santi.toml"))
}

pub fn origin(over: Option<&str>) -> Result<origin::Origin, String> {
    origin::Origin::new(
        path(over),
        over.is_some_and(|path| !path.trim().is_empty()),
        env("SANTI_CONFIG").is_some(),
    )
}

pub fn boot(config: Option<&str>, over: ConfigPartial) -> Result<(), String> {
    for key in ["SANTI_PROVIDER", "SANTI_MODEL", "SANTI_PROVIDERS"] {
        if env(key).is_some() {
            return Err(format!(
                "{key} is retired; set SANTI_SCENARIO for the service selection"
            ));
        }
    }
    let file = path(config);
    let file = file.is_file().then_some(file.as_path());
    let mut held = resolved(file, over).map_err(|error| error.to_string())?;
    let caches = santi_api::provider::Caches::new(std::mem::take(&mut held.caches))?;
    runtime::configured(runtime(held)?, caches);
    Ok(())
}

fn resolved(
    file: Option<&std::path::Path>,
    over: ConfigPartial,
) -> Result<Config, radicula_config::Error> {
    Config::layered(file, "SANTI", &plumb::config::value, over)
}

fn runtime(held: Config) -> Result<Runtime, String> {
    let home = home();
    let inference = santi_core::inference::Declaration {
        scenario: held.scenario,
        effort: held.effort,
    };
    inference.validate()?;
    santi_core::budget::Window::validate(&held.windows)?;
    Ok(Runtime {
        operator: held.server.operator,
        bind: held.listen.address(),
        port: held.listen.port,
        inference,
        custody: held.custody,
        windows: held.windows,
        environment: held.environment,
        paths: Layout {
            database: held
                .paths
                .database
                .unwrap_or_else(|| home.join("runtime").join("db")),
            runtime: held.paths.runtime.unwrap_or_else(|| home.join("runtime")),
            execution: held
                .paths
                .execution
                .unwrap_or_else(|| home.join("execution")),
        },
        grace: Duration::from_secs(held.server.grace),
        retention: held.jobs.retention()?,
        github: runtime::Github {
            login: held.webhooks.github.login,
            allow: held.webhooks.github.allow,
        },
        feishu: runtime::Feishu {
            acknowledge: held.webhooks.feishu.acknowledge,
            feedback: match (
                held.webhooks.feishu.feedback,
                held.webhooks.feishu.application,
            ) {
                (None, None) => None,
                (Some(profile), Some(app)) => Some(runtime::Feedback::new(profile, app)?),
                _ => {
                    return Err(
                        "Feishu feedback requires both feedback profile and application".into(),
                    );
                }
            },
            secret: held.webhooks.feishu.secret,
            allow: held.webhooks.feishu.allow,
        },
        capability: held.capability.issuer()?,
        execution: held.execution.budget()?,
        memory: held.memory.capacity()?,
        materials: held.materials,
        constitution: held.paths.charter,
        souls: held.souls,
    })
}
