use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use clap::{Args, CommandFactory, FromArgMatches, Parser, Subcommand};
use resolver::LockIntent;

mod resolver;

#[derive(Parser)]
#[command(version, about = "Prepare and run Julia project environments")]
struct Cli {
    /// Directory containing Project.toml or JuliaProject.toml.
    #[arg(long, global = true, default_value = ".")]
    project: PathBuf,

    /// Julia executable or Juliaup launcher. Outside Pixi, the default follows the project pin, then PATH, then a cached release matching the Manifest.
    #[arg(long, global = true)]
    julia: Option<OsString>,

    /// Installed Juliaup channel, for example 1.13.2 or lts. Requires a Juliaup launcher.
    #[arg(long, global = true)]
    channel: Option<String>,

    /// First writable depot. Defaults to the Julia process's usual depot configuration.
    #[arg(long, global = true)]
    depot: Option<PathBuf>,

    #[command(flatten)]
    shared: SharedDepots,

    #[command(subcommand)]
    action: Action,
}

#[derive(Args)]
struct SharedDepots {
    /// Read this trusted depot after --depot. Requires --depot and can be repeated.
    #[arg(long)]
    reuse_depot: Vec<PathBuf>,
}

#[derive(Args)]
struct Warm {
    /// Precompile after a successful install.
    #[arg(long)]
    precompile: bool,

    /// Maximum number of Julia precompile workers.
    #[arg(long, requires = "precompile", value_parser = clap::value_parser!(u32).range(1..))]
    jobs: Option<u32>,
}

#[derive(Args)]
struct Restore {
    #[command(flatten)]
    warm: Warm,

    /// Precompile the root and every declared workspace member.
    #[arg(long, requires = "precompile")]
    workspace: bool,

    /// Require a current Manifest. Never solve or write a lock.
    #[arg(long)]
    locked: bool,

    #[command(flatten)]
    options: resolver::Options,

    /// Allow trusted packages to run Julia Artifact selectors. Requires --locked.
    #[arg(long, requires = "locked")]
    allow_artifact_hooks: bool,

    /// Run trusted Julia package build scripts. Requires --locked.
    #[arg(long, requires = "locked")]
    allow_build_scripts: bool,

    /// Reuse a verified Pixi Artifact for this project. Requires --locked.
    #[arg(long, requires = "locked", value_name = "ARTIFACT")]
    reuse: Vec<String>,

    /// Include a lazy Artifact. Requires --locked and can be repeated.
    #[arg(long, requires = "locked", value_name = "PACKAGE:NAME")]
    prefetch_artifact: Vec<ArtifactRequest>,
}

#[derive(Clone)]
struct ArtifactRequest {
    package: String,
    name: String,
}

impl std::str::FromStr for ArtifactRequest {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (package, name) = value
            .split_once(':')
            .filter(|(package, name)| {
                !package.trim().is_empty() && !name.trim().is_empty() && !name.contains(':')
            })
            .ok_or("expected PACKAGE:NAME")?;
        Ok(Self {
            package: package.into(),
            name: name.into(),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InstallMode {
    Online,
    KeepArchive,
    Offline,
}

#[derive(Subcommand)]
enum Julia {
    /// Install an official Julia release on Linux x86-64 with glibc and print its executable path.
    Install {
        /// Exact stable release, for example 1.12.7. Defaults to the project pin or Manifest.
        version: Option<String>,

        /// Override RGV_CACHE_DIR for the installation.
        #[arg(long)]
        cache_dir: Option<PathBuf>,

        /// Reuse a local Julia or rebuild it from a verified archive without network access.
        #[arg(long)]
        offline: bool,

        /// Keep the verified Julia archive and release metadata in the cache.
        #[arg(long, conflicts_with = "offline")]
        keep_archive: bool,
    },
}

#[derive(Subcommand)]
enum Reuse {
    /// Print the bundled qualification records as JSON without inspecting a project.
    Records,
    /// Validate the complete requested set against locally available package sources.
    Plan {
        #[arg(required = true)]
        artifacts: Vec<String>,
    },
    /// Report possible reuse in the active Pixi environment without installing.
    Inspect {
        /// Look for verified objects in this cache.
        #[arg(long)]
        cache_dir: Option<PathBuf>,
    },
    /// Check the active Pixi prefix against an Artifact record without launching Julia.
    Verify { artifact: String },
}

#[derive(Subcommand)]
enum Action {
    /// Inspect reviewed Pixi builds for Julia Artifacts.
    #[command(subcommand)]
    Reuse(Reuse),

    /// Create a Julia project in a new or empty directory without launching Julia.
    Init {
        /// Project directory. Defaults to --project or the current directory.
        dir: Option<PathBuf>,
    },

    /// Add packages by name, local path or Git repository and install them.
    #[command(group(clap::ArgGroup::new("source").required(true).args(["packages", "path", "git"])))]
    Add {
        #[command(flatten)]
        warm: Warm,

        /// Package names with optional Julia compatibility bounds, for example CSV@0.10.
        #[arg(value_name = "NAME[@COMPAT]")]
        packages: Vec<String>,
        /// Develop a local package in place. Relative paths start at the current directory.
        #[arg(long, value_name = "DIR")]
        path: Option<PathBuf>,
        /// Use a local Git repository, file URL or public HTTPS URL.
        #[arg(long, value_name = "URL")]
        git: Option<String>,
        /// Git branch or commit. Defaults to HEAD.
        #[arg(long, requires = "git")]
        rev: Option<String>,
        /// Julia package directory within the repository.
        #[arg(long, requires = "git", value_name = "DIR")]
        subdir: Option<String>,
        #[command(flatten)]
        options: resolver::Options,
    },

    /// Remove a direct dependency and refresh the Manifest without deleting cached packages.
    Remove {
        /// Name of a direct dependency of the selected project.
        name: String,
        #[command(flatten)]
        options: resolver::Options,
    },

    /// Manage official Julia releases.
    #[command(subcommand)]
    Julia(Julia),

    /// Install the Manifest's Julia 1.12 release in .rgv/env with Rattler.
    Provision,

    /// Restore Julia packages in Rust.
    Sync(Restore),

    /// Restore the project in Rust, equivalent to sync.
    Instantiate(Restore),

    /// Preview a dependency solution and conflicts without changing the project.
    Resolve(resolver::Options),

    /// Create or conservatively refresh a Julia 1.12 or 1.13 Manifest without installing.
    Lock(resolver::Options),

    /// Upgrade all unpinned packages or one direct dependency in a current Julia 1.12 or 1.13 Manifest without installing.
    Update {
        /// Direct dependency to upgrade, preserving unrelated versions.
        name: Option<String>,

        #[command(flatten)]
        options: resolver::Options,
    },

    /// Warm Julia's package caches and print per-package compilation timings.
    Precompile {
        /// Revalidate the Pixi mapping selected during locked restore.
        #[arg(long, value_name = "ARTIFACT")]
        reuse: Vec<String>,

        /// Limit precompilation to these direct dependencies.
        #[arg(value_name = "PACKAGE", conflicts_with = "workspace")]
        packages: Vec<String>,

        /// Precompile the root and every declared workspace member.
        #[arg(long)]
        workspace: bool,

        /// Set Julia's package manager to offline mode.
        #[arg(long)]
        offline: bool,

        /// Maximum number of Julia precompile workers.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        jobs: Option<u32>,
    },

    /// Run a Julia script in the project environment.
    Run {
        /// Revalidate the Pixi mapping selected during locked restore.
        #[arg(long, value_name = "ARTIFACT")]
        reuse: Vec<String>,

        script: PathBuf,

        /// Script arguments, including arguments beginning with a hyphen.
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
}

fn main() -> ExitCode {
    // Clap replaces repeated global values before a subcommand with those after it.
    let matches = Cli::command()
        .mut_subcommands(SharedDepots::augment_args)
        .mut_subcommand("resolve", resolver::retired_flags)
        .mut_subcommand("lock", resolver::retired_flags)
        .mut_subcommand("update", resolver::retired_flags)
        .get_matches();
    let mut cli = Cli::from_arg_matches(&matches).unwrap_or_else(|error| error.exit());
    if matches!(cli.action, Action::Init { dir: Some(_) })
        && matches.value_source("project") == Some(clap::parser::ValueSource::CommandLine)
    {
        Cli::command()
            .error(
                clap::error::ErrorKind::ArgumentConflict,
                "choose either --project or the directory after init",
            )
            .exit();
    }
    if let Some((_, args)) = matches.subcommand() {
        let shared = SharedDepots::from_arg_matches(args).unwrap_or_else(|error| error.exit());
        cli.shared.reuse_depot.extend(shared.reuse_depot);
    }
    if !cli.shared.reuse_depot.is_empty() && cli.depot.is_none() {
        Cli::command()
            .error(
                clap::error::ErrorKind::MissingRequiredArgument,
                "--reuse-depot requires --depot",
            )
            .exit();
    }
    match cli.execute() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("rgv: {error}");
            ExitCode::FAILURE
        }
    }
}

impl Cli {
    fn depot_path(&self) -> Result<Option<OsString>, String> {
        self.depot
            .as_deref()
            .map(|writable| depot_path(writable, &self.shared.reuse_depot))
            .transpose()
    }

    fn create_depot(&self) -> Result<(), String> {
        if let Some(writable) = &self.depot {
            fs::create_dir_all(writable).map_err(|error| {
                format!("create writable depot {}: {error}", writable.display())
            })?;
        }
        Ok(())
    }

    fn execute(&mut self) -> Result<ExitCode, String> {
        if let Action::Reuse(Reuse::Verify { artifact }) = &self.action {
            let prefix = resolver::reuse::verify(self, artifact).map_err(|e| format!("{e:#}"))?;
            println!("Verified {artifact} in {}", prefix.display());
            return Ok(ExitCode::SUCCESS);
        }
        if let Action::Reuse(Reuse::Records) = &self.action {
            let records = resolver::reuse::records().map_err(|e| format!("{e:#}"))?;
            println!(
                "{}",
                serde_json::to_string_pretty(&records).map_err(|e| e.to_string())?
            );
            return Ok(ExitCode::SUCCESS);
        }
        if let Action::Init { dir } = &self.action {
            let dir = dir.as_deref().unwrap_or(&self.project);
            init(dir).map_err(|e| format!("initialize {}: {e}", dir.display()))?;
            println!("Created {}", dir.join("Project.toml").display());
            return Ok(ExitCode::SUCCESS);
        }

        if let Action::Julia(Julia::Install {
            version,
            cache_dir,
            offline,
            keep_archive,
        }) = &self.action
        {
            if self.julia.is_some() || self.channel.is_some() || self.depot.is_some() {
                return Err(
                    "julia install does not accept --julia, --channel, --depot or --reuse-depot"
                        .into(),
                );
            }
            if env::var_os("PIXI_ENVIRONMENT_NAME").is_some_and(|s| !s.is_empty()) {
                return Err("run julia install outside the active Pixi environment".into());
            }
            let mode = if *offline {
                InstallMode::Offline
            } else if *keep_archive {
                InstallMode::KeepArchive
            } else {
                InstallMode::Online
            };
            let binary =
                resolver::install_julia(&self.project, version.as_deref(), cache_dir.clone(), mode)
                    .map_err(|e| format!("install Julia: {e:#}"))?;
            println!("{}", binary.display());
            return Ok(ExitCode::SUCCESS);
        }

        let project = self
            .project
            .canonicalize()
            .map_err(|error| format!("open project {}: {error}", self.project.display()))?;
        if !project.join("Project.toml").is_file() && !project.join("JuliaProject.toml").is_file() {
            return Err(format!("no Julia project file in {}", project.display()));
        }

        if let Action::Reuse(Reuse::Plan { artifacts }) = &self.action {
            let plan =
                resolver::reuse::plan(self, &project, artifacts).map_err(|e| format!("{e:#}"))?;
            print!("{plan}");
            return Ok(ExitCode::SUCCESS);
        }
        if let Action::Reuse(Reuse::Inspect { cache_dir }) = &self.action {
            resolver::reuse::inspect(self, &project, cache_dir.as_deref())
                .map_err(|e| format!("{e:#}"))?;
            return Ok(ExitCode::SUCCESS);
        }
        if let Action::Provision = self.action {
            if self.julia.is_some() || self.channel.is_some() || self.depot.is_some() {
                return Err(
                    "provision does not accept a Julia executable, channel or depot".into(),
                );
            }
            resolver::provision(&project).map_err(|e| e.to_string())?;
            return Ok(ExitCode::SUCCESS);
        }
        let solve = |options, intent| {
            resolver::run(self, &project, options, intent)
                .map(|()| ExitCode::SUCCESS)
                .map_err(|error| format!("{error:#}"))
        };
        match &self.action {
            Action::Resolve(options) => return solve(options, None),
            Action::Lock(options) => return solve(options, Some(LockIntent::Refresh)),
            Action::Update { name, options } => {
                let intent = name
                    .as_deref()
                    .map_or(LockIntent::UpgradeAll, LockIntent::Upgrade);
                return solve(options, Some(intent));
            }
            _ => {}
        }

        if let Some(path) = &mut self.depot {
            *path = writable_depot(path)
                .map_err(|error| format!("open writable depot {}: {error}", path.display()))?;
        }
        let request = match &self.action {
            Action::Sync(restore) | Action::Instantiate(restore) => {
                Some(resolver::Request::Restore(restore))
            }
            Action::Remove { name, options } => Some(resolver::Request::Edit(
                options,
                resolver::Edit::Remove(name),
                None,
            )),
            Action::Add {
                packages,
                path,
                git,
                rev,
                subdir,
                options,
                warm,
            } => {
                let edit = if let Some(path) = path {
                    resolver::Edit::Path(
                        path.canonicalize()
                            .map_err(|e| format!("{}: {e}", path.display()))?,
                    )
                } else if let Some(url) = git {
                    resolver::Edit::Git(resolver::Repo {
                        url: url.clone(),
                        rev: rev.clone(),
                        subdir: subdir.clone(),
                    })
                } else {
                    resolver::Edit::Add(packages)
                };
                Some(resolver::Request::Edit(options, edit, Some(warm)))
            }
            Action::Precompile {
                reuse,
                jobs,
                offline,
                packages,
                workspace,
            } => Some(resolver::Request::Precompile {
                reuse,
                jobs: *jobs,
                offline: *offline,
                packages,
                workspace: *workspace,
            }),
            _ => None,
        };
        if let Some(request) = request {
            let operation = match request {
                resolver::Request::Precompile { .. } => "precompile",
                resolver::Request::Restore(_) => "native restore",
                resolver::Request::Edit(..) => "project edit",
            };
            let start = Instant::now();
            if let Err(error) = resolver::execute(self, &project, request) {
                eprintln!("rgv: {operation}: {error:#}");
                let code = error
                    .downcast_ref::<std::process::ExitStatus>()
                    .and_then(|status| status.code())
                    .and_then(|code| u8::try_from(code).ok());
                return Ok(ExitCode::from(code.unwrap_or(1)));
            }
            eprintln!("rgv: {operation} {:.3} s", start.elapsed().as_secs_f64());
            return Ok(ExitCode::SUCCESS);
        }
        let depots = self.depot_path()?;
        let Action::Run {
            script,
            args,
            reuse,
        } = &self.action
        else {
            unreachable!()
        };
        if reuse.is_empty() {
            self.create_depot()?;
        }
        let mut julia = resolver::julia_command(self, &project, depots.as_deref(), reuse)
            .map_err(|error| format!("{error:#}"))?;
        julia.arg("--").arg(script).args(args);
        let start = Instant::now();
        let status = julia
            .status()
            .map_err(|error| format!("launch {:?}: {error}", julia.get_program()))?;
        eprintln!("rgv: run {:.3} s ({status})", start.elapsed().as_secs_f64());
        let code = status.code().and_then(|code| u8::try_from(code).ok());
        Ok(ExitCode::from(code.unwrap_or(1)))
    }
}

fn init(dir: &Path) -> anyhow::Result<()> {
    use std::io::Write;

    fs::create_dir_all(dir)?;
    anyhow::ensure!(
        dir.read_dir()?.next().transpose()?.is_none(),
        "directory is not empty"
    );
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(b"[deps]\n")?;
    file.as_file().sync_all()?;
    file.persist_noclobber(dir.join("Project.toml"))?;
    Ok(())
}

fn writable_depot(path: &Path) -> std::io::Result<PathBuf> {
    // A missing directory can be followed by ".." and a link back into a shared depot.
    // Resolve links before applying "..", without creating anything during validation.
    let mut resolved = PathBuf::new();
    for part in std::path::absolute(path)?.components() {
        if part == Component::ParentDir {
            resolved.pop();
            continue;
        }
        resolved.push(part);
        let metadata = match resolved.symlink_metadata() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Ok(meta) if meta.is_symlink() => {
                resolved = resolved.canonicalize()?;
                resolved.metadata()?
            }
            result => result?,
        };
        if !metadata.is_dir() {
            return Err(std::io::ErrorKind::NotADirectory.into());
        }
    }
    Ok(resolved)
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

    if shared.iter().any(|path| path == writable) {
        return Err(format!(
            "writable depot also listed for reuse: {}",
            writable.display()
        ));
    }

    shared.insert(0, writable.to_owned());
    // An empty final entry expands to Julia's bundled depots without the user's global depot.
    env::join_paths(
        shared
            .iter()
            .map(|path| path.as_os_str())
            .chain([OsStr::new("")]),
    )
    .map_err(|error| format!("assemble JULIA_DEPOT_PATH: {error}"))
}
