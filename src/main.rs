use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Instant;

use clap::{Parser, Subcommand};

mod resolver;

const LOCKED_INSTANTIATE: &str = r#"
using Pkg
project = dirname(Base.active_project())
current = if applicable(Pkg.is_manifest_current, project)
    Pkg.is_manifest_current(project)
else
    Pkg.is_manifest_current()
end
current === true || error("Missing or stale Manifest. Run Pkg.resolve() with the intended Julia version, then retry.")
Pkg.instantiate(; manifest=true)
"#;

#[derive(Parser)]
#[command(version, about = "Prepare and run Julia project environments")]
struct Cli {
    /// Directory containing Project.toml or JuliaProject.toml.
    #[arg(long, global = true, default_value = ".")]
    project: PathBuf,

    /// Julia executable or Juliaup launcher.
    #[arg(long, global = true, default_value = "julia")]
    julia: OsString,

    /// Juliaup channel, for example 1.13.2 or lts.
    #[arg(long, global = true)]
    channel: Option<String>,

    /// First writable depot. Defaults to the Julia process's usual depot configuration.
    #[arg(long, global = true)]
    depot: Option<PathBuf>,

    /// Existing trusted depot to read after the writable depot. Repeat for additional depots.
    #[arg(long, global = true, requires = "depot")]
    reuse_depot: Vec<PathBuf>,

    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Instantiate the project with automatic Pkg precompilation disabled.
    Sync {
        /// Require a Manifest matching the current project before instantiation.
        #[arg(long)]
        locked: bool,
    },

    /// Preview a dependency solution and conflicts without changing the project.
    Resolve {
        /// Preview adding a registered package, optionally with NAME@COMPAT.
        #[arg(long, conflicts_with = "update")]
        add: Option<String>,

        /// Prefer a newer version of this existing direct dependency.
        #[arg(long)]
        update: Option<String>,

        /// Read this local registry snapshot instead of the installed General registry.
        #[arg(long)]
        registry: Option<PathBuf>,
    },

    /// Warm Julia's package caches and print per-package compilation timings.
    Precompile {
        /// Maximum number of Julia precompile workers.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        jobs: Option<u32>,
    },

    /// Run a Julia script in the project environment.
    Run {
        script: PathBuf,

        /// Script arguments, including arguments beginning with a hyphen.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.execute() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("jv: {error}");
            ExitCode::FAILURE
        }
    }
}

impl Cli {
    fn execute(&self) -> Result<ExitCode, String> {
        let project = self
            .project
            .canonicalize()
            .map_err(|error| format!("open project {}: {error}", self.project.display()))?;
        if !project.join("Project.toml").is_file() && !project.join("JuliaProject.toml").is_file() {
            return Err(format!("no Julia project file in {}", project.display()));
        }

        let depots = self
            .depot
            .as_deref()
            .map(|writable| depot_path(writable, &self.reuse_depot))
            .transpose()?;
        if let Action::Resolve {
            add,
            update,
            registry,
        } = &self.action
        {
            resolver::run(
                self,
                &project,
                depots.as_deref(),
                add.as_deref(),
                update.as_deref(),
                registry.as_deref(),
            )?;
            return Ok(ExitCode::SUCCESS);
        }
        let mut julia = Command::new(&self.julia);
        if let Some(channel) = &self.channel {
            julia.arg(format!("+{channel}"));
        }
        let mut project_arg = OsString::from("--project=");
        project_arg.push(&project);
        julia.arg(project_arg).arg("--startup-file=no").env(
            "JULIA_LOAD_PATH",
            env::join_paths(["@", "@stdlib"]).unwrap(),
        );

        if let Some(path) = depots {
            julia.env("JULIA_DEPOT_PATH", path);
        }

        let phase = match &self.action {
            Action::Resolve { .. } => unreachable!(),
            Action::Sync { locked } => {
                let script = if *locked {
                    LOCKED_INSTANTIATE
                } else {
                    "using Pkg; Pkg.instantiate()"
                };
                julia
                    .env("JULIA_PKG_PRECOMPILE_AUTO", "0")
                    .args(["-e", script]);
                "instantiate"
            }
            Action::Precompile { jobs } => {
                if let Some(jobs) = jobs {
                    julia.env("JULIA_NUM_PRECOMPILE_TASKS", jobs.to_string());
                }
                julia.args([
                    "-e",
                    "using Pkg; Pkg.precompile(; timing=true, strict=true)",
                ]);
                "precompile"
            }
            Action::Run { script, args } => {
                julia.arg("--").arg(script).args(args);
                "run"
            }
        };

        let start = Instant::now();
        let status = julia
            .status()
            .map_err(|error| format!("launch {:?}: {error}", self.julia))?;
        eprintln!(
            "jv: {phase} {:.3} s ({status})",
            start.elapsed().as_secs_f64()
        );
        let code = status.code().and_then(|code| u8::try_from(code).ok());
        Ok(ExitCode::from(code.unwrap_or(1)))
    }
}

fn depot_path(writable: &Path, shared: &[PathBuf]) -> Result<OsString, String> {
    let mut shared = shared
        .iter()
        .map(|path| {
            path.canonicalize()
                .and_then(|resolved| {
                    fs::read_dir(&resolved)?;
                    Ok(resolved)
                })
                .map_err(|error| format!("open reuse depot {}: {error}", path.display()))
        })
        .collect::<Result<Vec<_>, _>>()?;

    fs::create_dir_all(writable)
        .map_err(|error| format!("create writable depot {}: {error}", writable.display()))?;
    let writable = writable
        .canonicalize()
        .map_err(|error| format!("open writable depot {}: {error}", writable.display()))?;
    if shared.contains(&writable) {
        return Err(format!(
            "writable depot also listed for reuse: {}",
            writable.display()
        ));
    }

    shared.insert(0, writable);
    // An empty final entry expands to Julia's bundled depots without the user's global depot.
    env::join_paths(
        shared
            .iter()
            .map(|path| path.as_os_str())
            .chain([OsStr::new("")]),
    )
    .map_err(|error| format!("assemble JULIA_DEPOT_PATH: {error}"))
}
