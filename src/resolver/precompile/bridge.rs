use crate::resolver::{environment, runtime::Runtime};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use uuid::Uuid;

pub(super) struct Bridge<'a> {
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
    pub(super) fn check(&self, scope: &Scope<'_>) -> Result<()> {
        let mut project_arg = OsString::from("--project=");
        project_arg.push(scope.project);
        let project = environment::project_file(scope.project).context("missing Julia project")?;
        let depots = env::join_paths(scope.depots)?;
        let mut command = Command::new(&self.runtime.binary);
        command
            .arg("--startup-file=no")
            .arg(project_arg)
            .env("JULIA_LOAD_PATH", env::join_paths(["@", "@stdlib"])?)
            .env("JULIA_DEPOT_PATH", &depots)
            .args(["-e", include_str!("../precompile.jl"), "--"])
            .arg(self.runtime.version.to_string())
            .arg(project)
            .arg(depots)
            .arg(scope.manifest)
            .arg(scope.roots.len().to_string());
        if self.offline {
            command.env("JULIA_PKG_OFFLINE", "true");
        }
        if let Some(jobs) = self.jobs {
            command.env("JULIA_NUM_PRECOMPILE_TASKS", jobs.to_string());
        }
        for (uuid, root) in scope.roots {
            command.arg(uuid.to_string()).arg(root);
        }
        for (uuid, name) in scope.targets {
            command.arg(uuid.to_string()).arg(name);
        }

        let output = command
            .stderr(Stdio::inherit())
            .output()
            .with_context(|| format!("launch {}", self.runtime.binary.display()))?;
        if !output.status.success() {
            return Err(anyhow::Error::msg(output.status).context("Julia precompile check failed"));
        }
        ensure!(
            output.stdout == b"ready\n",
            "Julia {} did not confirm precompile support. Select Julia 1.12.x or 1.13.x with --julia",
            self.runtime.version
        );
        Ok(())
    }
}
