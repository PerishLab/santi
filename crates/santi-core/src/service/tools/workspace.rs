#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::{path::PathBuf, process::Stdio};

use super::{Origin, Service, shell};
use crate::{parsed, workspace};

impl Service {
    pub(super) async fn prepared(
        &self,
        origin: Origin<&str>,
        args: shell::Script,
    ) -> Result<shell::Prepared, String> {
        std::fs::create_dir_all(self.placed(workspace::Root::Soul, origin.soul))
            .map_err(|error| error.to_string())?;
        std::fs::create_dir_all(self.placed(workspace::Root::Strand, origin.strand))
            .map_err(|error| error.to_string())?;
        let cwd = self.situated(origin.strand, origin.soul, args.cwd.as_deref())?;
        std::fs::create_dir_all(&cwd).map_err(|error| error.to_string())?;
        let permit = self
            .permit(origin.strand, origin.turn, origin.call, origin.effect)
            .await?;
        let capability = self
            .capability
            .as_ref()
            .map(|issuer| issuer.issue(origin))
            .transpose()?;
        let environment = self.environment(&origin).await?;
        let mut command = shell::shell(&args.command);
        #[cfg(unix)]
        command.process_group(0);
        command.current_dir(&cwd).env_clear();
        crate::environment::allow(&mut command);
        if let Some(bind) = self.config.bind.as_ref() {
            command.env("SANTI_BASE_URL", format!("http://{bind}"));
        }
        command
            .envs(environment)
            .env(
                "SANTI_SOUL_MEMORY_DIR",
                self.placed(workspace::Root::Soul, origin.soul),
            )
            .env(
                "SANTI_STRAND_MEMORY_DIR",
                self.placed(workspace::Root::Strand, origin.strand),
            )
            .env("SANTI_SOUL_ID", origin.soul)
            .env("SANTI_STRAND_ID", origin.strand)
            .env("SANTI_TURN_ID", origin.turn)
            .env("SANTI_TOOL_CALL_ID", origin.call)
            .env("SANTI_EFFECT_ID", origin.effect)
            .env("SANTI_JOB_CREATE_CAPABILITY", permit);
        if let Some(capability) = capability {
            command.env("SANTI_RUNTIME_CAPABILITY", capability);
        }
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        Ok(shell::Prepared { command, cwd })
    }

    pub(in crate::service) fn situated(
        &self,
        strand: &str,
        soul: &str,
        cwd: Option<&str>,
    ) -> Result<PathBuf, String> {
        let Some(cwd) = cwd.filter(|value| !value.trim().is_empty()) else {
            return Ok(self.execution());
        };
        let uri = parsed(cwd)?;
        let root = match uri.root {
            workspace::Root::Soul => self.placed(workspace::Root::Soul, soul),
            workspace::Root::Strand => self.placed(workspace::Root::Strand, strand),
        };
        let path = root.join(uri.path);
        self.retained(strand, soul, &path)?;
        Ok(path)
    }

    fn retained(&self, strand: &str, soul: &str, cwd: &std::path::Path) -> Result<(), String> {
        if cwd == self.journal(strand) || cwd == self.memoir(soul) {
            return Err(format!(
                "cwd {} is the reserved memory file, not a directory",
                cwd.display()
            ));
        }
        if cwd.exists() && !cwd.is_dir() {
            return Err(format!(
                "cwd {} exists and is not a directory",
                cwd.display()
            ));
        }
        Ok(())
    }

    pub(in crate::service) fn runtime(&self) -> PathBuf {
        PathBuf::from(&self.config.runtime)
    }

    pub(in crate::service) fn execution(&self) -> PathBuf {
        PathBuf::from(&self.config.execution)
    }

    pub(in crate::service) fn memoir(&self, soul: &str) -> PathBuf {
        self.runtime()
            .join("souls")
            .join(soul)
            .join("memory")
            .join(crate::workspace::MEMORY)
    }

    pub(in crate::service) fn placed(&self, root: workspace::Root, id: &str) -> PathBuf {
        match root {
            workspace::Root::Soul => self.runtime().join("souls").join(id).join("memory"),
            workspace::Root::Strand => self.runtime().join("strands").join(id).join("memory"),
        }
    }

    pub(in crate::service) fn journal(&self, strand: &str) -> PathBuf {
        self.placed(workspace::Root::Strand, strand)
            .join("MEMORY.md")
    }

    pub(in crate::service) fn charter(&self) -> PathBuf {
        self.config
            .constitution
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(|| self.runtime().join("constitution.md"))
    }
}
