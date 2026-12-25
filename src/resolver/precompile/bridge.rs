use crate::resolver::{environment, runtime::Runtime};
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use uuid::Uuid;

pub(in crate::resolver) struct Bridge<'a> {
    pub runtime: &'a Runtime,
    pub jobs: Option<u32>,
    pub offline: bool,
}

pub(super) struct Scope<'a> {
    pub project: &'a Path,
    pub manifest: &'a Path,
    pub depots: &'a [PathBuf],
    pub roots: &'a BTreeMap<Uuid, PathBuf>,
    pub targets: &'a BTreeMap<Uuid, String>,
}

impl Bridge<'_> {
    pub(in crate::resolver) fn probe(&self, project: &Path) -> Result<()> {
        self.confirm(self.command(project, &self.runtime.depots)?.arg("probe"))
    }

    pub(super) fn check(&self, scope: &Scope<'_>) -> Result<()> {
        self.confirm(self.scoped(scope)?.arg("check"))
    }

    pub(super) fn run(&self, scope: &Scope<'_>) -> Result<ExitStatus> {
        self.launch(self.scoped(scope)?.arg("run"))
    }

    fn command(&self, project: &Path, depots: &[PathBuf]) -> Result<Command> {
        let mut project_arg = OsString::from("--project=");
        project_arg.push(project);
        let project = environment::project_file(project).context("missing Julia project")?;
        let depots = env::join_paths(depots)?;
        let mut command = Command::new(&self.runtime.binary);
        command
            .arg("--startup-file=no")
            .arg(project_arg)
            .env("JULIA_LOAD_PATH", env::join_paths(["@", "@stdlib"])?)
            .env("JULIA_DEPOT_PATH", &depots)
            .args(["-e", include_str!("../precompile.jl"), "--"])
            .arg(self.runtime.version.to_string())
            .arg(project)
            .arg(depots);
        if self.offline {
            command.env("JULIA_PKG_OFFLINE", "true");
        }
        if let Some(jobs) = self.jobs {
            command.env("JULIA_NUM_PRECOMPILE_TASKS", jobs.to_string());
        }
        Ok(command)
    }

    fn scoped(&self, scope: &Scope<'_>) -> Result<Command> {
        let mut command = self.command(scope.project, scope.depots)?;
        command
            .arg(scope.manifest)
            .arg(scope.roots.len().to_string());
        for (uuid, root) in scope.roots {
            command.arg(uuid.to_string()).arg(root);
        }
        for (uuid, name) in scope.targets {
            command.arg(uuid.to_string()).arg(name);
        }
        Ok(command)
    }

    fn confirm(&self, command: &mut Command) -> Result<()> {
        let status = self.launch(command)?;
        if !status.success() {
            return Err(anyhow::Error::msg(status).context("Julia precompile check failed"));
        }
        Ok(())
    }

    fn launch(&self, command: &mut Command) -> Result<ExitStatus> {
        let output = command
            .stderr(Stdio::inherit())
            .output()
            .with_context(|| format!("launch {}", self.runtime.binary.display()))?;
        let stdout = if output.status.success() {
            output.stdout.strip_suffix(b"rgv-precompile-complete\n").with_context(|| format!(
                "Julia {} did not confirm precompile support. Select Julia 1.12.x or 1.13.x with --julia",
                self.runtime.version
            ))?
        } else {
            &output.stdout
        };
        io::stdout().write_all(stdout)?;
        Ok(output.status)
    }
}
