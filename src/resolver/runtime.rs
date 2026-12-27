use super::environment::{project_file, read_toml, workspace_root};
use super::registry::Builtin;
use super::versions::Release;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use uuid::Uuid;

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod official;
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub(crate) use official::install_julia;

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
pub(crate) fn install_julia(
    _: &Path,
    _: Option<&str>,
    _: Option<PathBuf>,
    _: crate::InstallMode,
) -> anyhow::Result<PathBuf> {
    anyhow::bail!("official Julia installation requires Linux x86-64 with glibc")
}

fn executable(command: &Path) -> io::Result<PathBuf> {
    if command.is_absolute() || command.components().count() > 1 {
        return command.canonicalize().map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "cannot locate Julia executable {} ({error}). Pass --julia /path/to/bin/julia",
                    command.display()
                ),
            )
        });
    }
    on_path(command)
        .ok_or_else(|| {
            io::Error::other(format!(
                "cannot locate Julia executable {} on PATH. Pass --julia /path/to/bin/julia",
                command.display()
            ))
        })?
        .canonicalize()
}

fn on_path(command: &Path) -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    for dir in env::split_paths(&path) {
        let candidate = dir.join(command);
        if candidate.is_file() {
            return Some(candidate);
        }
        #[cfg(windows)]
        if candidate.with_extension("exe").is_file() {
            return Some(candidate.with_extension("exe"));
        }
    }
    None
}

fn is_launcher(binary: &Path) -> bool {
    binary.file_stem() == Some(OsStr::new("julialauncher"))
        || (binary
            .with_file_name(format!("juliaup{}", env::consts::EXE_SUFFIX))
            .is_file()
            && !binary
                .parent()
                .and_then(Path::parent)
                .is_some_and(|p| p.join("include/julia/julia_version.h").is_file()))
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Installation {
    path: PathBuf,
    binary_path: Option<PathBuf>,
}
impl Installation {
    fn binary(&self, root: &Path) -> PathBuf {
        if let Some(p) = &self.binary_path {
            return root.join(p);
        }
        let path = root.join(&self.path);
        let bundle = path.join("Contents/Resources/julia/bin/julia");
        if bundle.is_file() {
            return bundle;
        }
        path.join("bin")
            .join(format!("julia{}", env::consts::EXE_SUFFIX))
    }
}
#[derive(Deserialize)]
#[serde(untagged, rename_all_fields = "PascalCase")]
enum Channel {
    Linked {
        command: PathBuf,
        #[serde(default)]
        args: Vec<String>,
    },
    Alias {
        target: String,
        #[serde(default)]
        args: Vec<String>,
    },
    Direct(Installation),
    System {
        version: String,
    },
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Override {
    path: PathBuf,
    channel: String,
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct Settings {
    manifest_version_detect: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Config {
    default: Option<String>,
    installed_versions: HashMap<String, Installation>,
    installed_channels: HashMap<String, Channel>,
    #[serde(default)]
    overrides: Vec<Override>,
    #[serde(default)]
    settings: Settings,
}

// Juliaup's opt-in manifest detection consults the explicit manifest first,
// then the highest versioned manifest, then the ordinary manifest.
fn manifest_runtime(project: &Path) -> io::Result<Option<String>> {
    #[derive(Deserialize)]
    struct ProjectHint {
        manifest: Option<PathBuf>,
    }
    #[derive(Deserialize)]
    struct ManifestHint {
        julia_version: Option<String>,
    }
    let Some(file) = project_file(project) else {
        return Ok(None);
    };
    let hint: ProjectHint = read_toml(&file)?;
    let mut manifest = hint
        .manifest
        .map(|p| project.join(p))
        .filter(|p| p.is_file());
    if manifest.is_none() {
        let mut choices = Vec::new();
        for entry in fs::read_dir(project)? {
            let path = entry?.path();
            let Some(name) = path
                .file_name()
                .and_then(OsStr::to_str)
                .and_then(|n| n.strip_suffix(".toml"))
            else {
                continue;
            };
            for prefix in ["Manifest-v", "JuliaManifest-v"] {
                if let Some(v) = name.strip_prefix(prefix)
                    && let Ok(version) = Release::parse(v)
                    && path.is_file()
                {
                    choices.push((version, prefix == "JuliaManifest-v", path.clone()));
                }
            }
        }
        manifest = choices.into_iter().max().map(|(_, _, path)| path);
    }
    let path = manifest.or_else(|| {
        ["JuliaManifest.toml", "Manifest.toml"]
            .into_iter()
            .map(|n| project.join(n))
            .find(|p| p.is_file())
    });
    path.map(|p| read_toml::<ManifestHint>(&p))
        .transpose()
        .map(|v| v.and_then(|m| m.julia_version))
}

fn juliaup_binary(
    requested: Option<&str>,
    project: &Path,
    pin: Option<&Release>,
) -> io::Result<PathBuf> {
    let depot = match env::var("JULIAUP_DEPOT_PATH") {
        Ok(s) if !s.trim().is_empty() => {
            let p = PathBuf::from(s.trim());
            if !p.is_absolute() {
                return Err(io::Error::other("JULIAUP_DEPOT_PATH must be absolute"));
            }
            p
        }
        _ => home()?.join(".julia"),
    };
    let root = depot.join("juliaup");
    let config_path = root.join("juliaup.json");
    let data = fs::read(&config_path)
        .map_err(|e| io::Error::other(format!("{}: {e}", config_path.display())))?;
    let config: Config = serde_json::from_slice(&data).map_err(io::Error::other)?;
    let cwd = env::current_dir()?.canonicalize()?;
    let env_channel = env::var("JULIAUP_CHANNEL").ok();
    let channel = requested.or(env_channel.as_deref()).or_else(|| {
        config
            .overrides
            .iter()
            .filter(|r| cwd.starts_with(&r.path))
            .max_by_key(|r| r.path.components().count())
            .map(|r| r.channel.as_str())
    });
    let auto = if let Some(pin) = pin {
        Some(pin.to_string()).filter(|key| config.installed_channels.contains_key(key))
    } else if channel.is_none() && config.settings.manifest_version_detect {
        manifest_runtime(workspace_root(project)?)?
    } else {
        None
    };
    if let Some(version) = &auto
        && !config.installed_channels.contains_key(version)
    {
        return Err(io::Error::other(format!(
            "manifest requests Julia {version}; select an installed channel with --channel or a distribution with --julia"
        )));
    }
    let mut name = channel
        .or(auto.as_deref())
        .or(config.default.as_deref())
        .ok_or_else(|| io::Error::other("no default Juliaup channel"))?;
    let mut seen = HashSet::new();
    let path = loop {
        if !seen.insert(name) {
            return Err(io::Error::other("cycle in Juliaup channel aliases"));
        }
        match config.installed_channels.get(name) {
            Some(Channel::System { version }) => {
                break config
                    .installed_versions
                    .get(version)
                    .map(|v| v.binary(&root))
                    .ok_or_else(|| {
                        io::Error::other(format!(
                            "Juliaup channel {name} refers to missing installation {version}"
                        ))
                    })?;
            }
            Some(Channel::Direct(install)) => break install.binary(&root),
            Some(Channel::Linked { command, args }) if args.is_empty() => break command.clone(),
            Some(Channel::Alias { target, args }) if args.is_empty() => name = target,
            Some(_) => {
                return Err(io::Error::other(
                    "Juliaup channel supplies extra launch arguments; specify its runtime with --julia /path/to/bin/julia",
                ));
            }
            None => {
                return Err(io::Error::other(format!(
                    "Juliaup channel {name} is not installed"
                )));
            }
        }
    };
    let binary = executable(&path)
        .map_err(|e| io::Error::new(e.kind(), format!("Juliaup channel {name}: {e}")))?;
    if is_launcher(&binary) {
        return Err(io::Error::other(format!(
            "Juliaup channel {name} points to a launcher at {}. Select an installed Julia",
            binary.display()
        )));
    }
    Ok(binary)
}

fn requested_binary(
    project: &Path,
    command: &OsStr,
    channel: Option<&str>,
    pin: Option<&Release>,
) -> io::Result<PathBuf> {
    let binary = executable(Path::new(command))?;
    if is_launcher(&binary) {
        return juliaup_binary(channel, project, pin);
    }
    if let Some(channel) = channel {
        return Err(io::Error::other(format!(
            "--channel {channel} requires a Juliaup launcher"
        )));
    }
    Ok(binary)
}

fn home() -> io::Result<PathBuf> {
    env::home_dir().ok_or_else(|| io::Error::other("cannot locate home directory"))
}

pub(super) struct Runtime {
    pub binary: PathBuf,
    pub version: Release,
    pub stdlibs: HashMap<String, Builtin>,
    pub depots: Vec<PathBuf>,
}

pub(crate) fn julia_command(
    cli: &crate::Cli,
    project: &Path,
    depot_path: Option<&OsStr>,
    reuse: &[String],
) -> anyhow::Result<Command> {
    use anyhow::Context;

    anyhow::ensure!(
        reuse.is_empty() || env::var_os("PIXI_ENVIRONMENT_NAME").is_some_and(|v| !v.is_empty()),
        "run --reuse inside an active Pixi environment"
    );
    let runtime = Runtime::for_cli(cli, project, depot_path)?;
    runtime.check_project(cli, project)?;
    let mut command = Command::new(&runtime.binary);
    let mut project_arg = OsString::from("--project=");
    project_arg.push(project);
    command
        .arg(project_arg)
        .arg("--startup-file=no")
        .env("JULIA_LOAD_PATH", env::join_paths(["@", "@stdlib"])?);
    if let Some(path) = depot_path {
        command.env("JULIA_DEPOT_PATH", path);
    }

    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64"),
        target_env = "gnu"
    ))]
    if reuse.is_empty() {
        super::install::builds::activate(&mut command, project, &runtime)
            .context("load Julia builds")?;
    } else {
        let mut runtime = runtime;
        super::reuse::plan::revalidate(cli, project, &mut runtime, reuse)?;
        command.env("JULIA_DEPOT_PATH", env::join_paths(&runtime.depots)?);
    }
    #[cfg(not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64"),
        target_env = "gnu"
    )))]
    anyhow::ensure!(
        reuse.is_empty(),
        "Pixi reuse requires x86-64 Linux with glibc"
    );
    Ok(command)
}

impl Runtime {
    pub(super) fn check_project(&self, cli: &crate::Cli, project: &Path) -> anyhow::Result<()> {
        use anyhow::Context;
        super::environment::locked::check_julia(project, &self.version).with_context(|| {
            let path = self.binary.display();
            match &cli.channel {
                Some(name) => format!("Juliaup channel {name} ({path})"),
                None => format!("check Julia compatibility for {path}"),
            }
        })
    }

    pub(super) fn select_artifacts(
        &self,
        script: &Path,
        project: &Path,
        offline: bool,
    ) -> anyhow::Result<toml::Table> {
        use anyhow::{Context, ensure};

        let mut project_arg = std::ffi::OsString::from("--project=");
        project_arg.push(project);
        let output = std::process::Command::new(&self.binary)
            .arg(project_arg)
            .env("JULIA_DEPOT_PATH", env::join_paths(&self.depots)?)
            .env("JULIA_LOAD_PATH", "@:@stdlib")
            .env("JULIA_PKG_OFFLINE", offline.to_string())
            .args([
                "--startup-file=no",
                "--history-file=no",
                "--compiled-modules=existing",
                "--compile=min",
                "-O0",
                "-t1",
                "-e",
                r#"let script = abspath(only(ARGS))
                    ARGS[1] = Base.BinaryPlatforms.triplet(Base.BinaryPlatforms.HostPlatform())
                    cd(dirname(script))
                    include(script)
                end"#,
            ])
            .arg(script)
            .output()
            .with_context(|| format!("run {}", self.binary.display()))?;
        ensure!(
            output.status.success(),
            "Julia selector failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
        toml::from_str(std::str::from_utf8(&output.stdout)?).context("parse selector TOML")
    }

    pub(super) fn platform_tags(
        &self,
    ) -> anyhow::Result<std::collections::BTreeMap<String, String>> {
        use anyhow::{Context, ensure};

        let output = std::process::Command::new(&self.binary)
            .env("JULIA_LOAD_PATH", "@stdlib")
            .args([
                "--startup-file=no",
                "--history-file=no",
                "--compiled-modules=existing",
                "-e",
                "using TOML, Base.BinaryPlatforms; TOML.print(tags(HostPlatform()))",
            ])
            .output()
            .with_context(|| format!("query platform tags from {}", self.binary.display()))?;
        ensure!(
            output.status.success(),
            "Julia platform query failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
        let tags: std::collections::BTreeMap<String, String> =
            toml::from_str(std::str::from_utf8(&output.stdout)?)
                .context("parse Julia platform tags")?;
        for (key, expected) in [
            ("arch", env::consts::ARCH),
            ("os", env::consts::OS),
            ("libc", "glibc"),
        ] {
            ensure!(
                tags.get(key).is_some_and(|value| value == expected),
                "expected {key}={expected} in Julia platform tags {tags:?}"
            );
        }
        Ok(tags)
    }

    fn standalone(
        cli: &crate::Cli,
        project: &Path,
        depot_path: Option<&OsStr>,
    ) -> anyhow::Result<Self> {
        use super::environment::locked;

        let check_lock = matches!(
            cli.action,
            crate::Action::Run { .. } | crate::Action::Precompile { .. }
        );
        let pin = locked::pinned_julia(project, check_lock)?;
        let local = on_path(Path::new("julia"))
            .map(|path| {
                let version = pin.as_ref().map(|target| &target.version);
                let binary = requested_binary(project, path.as_os_str(), None, version)?;
                Self::from_binary(binary, depot_path)
            })
            .transpose()?;
        let target = match pin {
            Some(target) => target,
            None => {
                if let Some(runtime) = local {
                    return Ok(runtime);
                }
                use anyhow::Context;
                let refresh = match &cli.action {
                    crate::Action::Sync(args) | crate::Action::Instantiate(args) => !args.locked,
                    crate::Action::Add { .. } | crate::Action::Remove { .. } => true,
                    _ => false,
                };
                locked::target_for(project, !refresh).context(
                    "no Julia on PATH, select an executable with --julia or supply a locked project",
                )?
            }
        };
        let runtime = match local {
            Some(runtime) if runtime.version == target.version => runtime,
            #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
            _ => official::installed(target.version, depot_path)?,
            #[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
            _ => anyhow::bail!("Julia {} is unavailable on PATH", target.version),
        };
        if let Some(lock) = target.lock {
            lock.validate(&runtime.version, &runtime.stdlibs)?;
        }
        Ok(runtime)
    }

    pub(super) fn for_cli(
        cli: &crate::Cli,
        project: &Path,
        depot_path: Option<&OsStr>,
    ) -> anyhow::Result<Self> {
        use anyhow::{Context, ensure};

        let command = cli.julia.as_deref().unwrap_or(OsStr::new("julia"));
        let channel = cli.channel.as_deref();
        let Some(name) = env::var_os("PIXI_ENVIRONMENT_NAME").filter(|s| !s.is_empty()) else {
            if cli.julia.is_none() && channel.is_none() {
                return Self::standalone(cli, project, depot_path);
            }
            return Ok(Self::read(project, command, channel, depot_path)?);
        };
        let environment = format!("Pixi environment {}", name.to_string_lossy());
        let prefix = env::var_os("CONDA_PREFIX")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .with_context(|| format!("{environment} requires an absolute CONDA_PREFIX"))?;
        let prefix = prefix
            .canonicalize()
            .with_context(|| format!("locate {environment} at {}", prefix.display()))?;
        let binary = if cli.julia.is_none() && channel.is_none() {
            let path = prefix
                .join("bin")
                .join(format!("julia{}", env::consts::EXE_SUFFIX));
            path.canonicalize()
                .with_context(|| format!("missing Julia in {environment} at {}", path.display()))?
        } else {
            requested_binary(project, command, channel, None)
                .with_context(|| format!("select Julia for {environment}"))?
        };
        ensure!(
            binary.starts_with(&prefix),
            "{} at {} is outside {environment} at {}",
            channel.map_or_else(|| "Julia".to_owned(), |c| format!("Juliaup channel {c}")),
            binary.display(),
            prefix.display()
        );
        ensure!(
            binary.is_file() && !is_launcher(&binary),
            "expected an installed Julia in {environment} at {}",
            binary.display()
        );
        #[cfg(unix)]
        rustix::fs::access(&binary, rustix::fs::Access::EXEC_OK).with_context(|| {
            format!(
                "cannot execute Julia in {environment} at {}",
                binary.display()
            )
        })?;
        Self::from_binary(binary, depot_path)
            .with_context(|| format!("read Julia in {environment}"))
    }

    pub fn read(
        project: &Path,
        command: &OsStr,
        channel: Option<&str>,
        depot_path: Option<&OsStr>,
    ) -> io::Result<Self> {
        Self::from_binary(
            requested_binary(project, command, channel, None)?,
            depot_path,
        )
    }

    pub(super) fn depots_for(&self, path: &OsStr) -> io::Result<Vec<PathBuf>> {
        depots(
            installation_root(&self.binary)?,
            Some(path),
            self.version.core,
        )
    }

    fn from_binary(binary: PathBuf, depot_path: Option<&OsStr>) -> io::Result<Self> {
        let root = installation_root(&binary)?;
        let header = root.join("include/julia/julia_version.h");
        let contents = fs::read_to_string(&header).map_err(|e| {
            io::Error::other(format!(
                "read {}: {e}; pass --julia pointing to a Julia installation's bin/julia",
                header.display()
            ))
        })?;
        let version = contents
            .lines()
            .find_map(|l| l.strip_prefix("#define JULIA_VERSION_STRING "))
            .ok_or_else(|| io::Error::other("missing JULIA_VERSION_STRING"))?;
        let version = Release::parse(version.trim().trim_matches('"'))?;
        let [major, minor, _] = version.core;
        let stdlib_dir = root.join(format!("share/julia/stdlib/v{major}.{minor}"));
        let mut stdlibs = HashMap::new();
        for entry in fs::read_dir(&stdlib_dir)? {
            let directory = entry?.path();
            let Some(file) = project_file(&directory) else {
                continue;
            };
            let name = directory
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            if name == "DelimitedFiles" || (name == "Statistics" && version.core >= [1, 11, 0]) {
                continue;
            }
            #[derive(Deserialize)]
            struct Header {
                uuid: Option<Uuid>,
                version: Option<String>,
            }
            let h: Header = read_toml(&file)?;
            if let Some(id) = h.uuid {
                let v = h
                    .version
                    .map(|s| Release::parse(&s))
                    .transpose()?
                    .unwrap_or_else(|| version.clone());
                stdlibs.insert(
                    id.to_string(),
                    Builtin {
                        name,
                        version: v.to_string(),
                        directory,
                    },
                );
            }
        }
        let depots = depots(root, depot_path, version.core)?;
        Ok(Self {
            binary,
            version,
            stdlibs,
            depots,
        })
    }
}

fn installation_root(binary: &Path) -> io::Result<&Path> {
    binary
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| io::Error::other("invalid Julia binary path"))
}

fn depots(root: &Path, path: Option<&OsStr>, version: [u32; 3]) -> io::Result<Vec<PathBuf>> {
    let home = home()?;
    let user = home.join(".julia");
    let bundled = [root.join("local/share/julia"), root.join("share/julia")];
    let configured = env::var_os("JULIA_DEPOT_PATH");
    let Some(path) = path.or(configured.as_deref()) else {
        return Ok(std::iter::once(user).chain(bundled).collect());
    };
    if path.is_empty() {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    for (index, p) in env::split_paths(path).enumerate() {
        if p.as_os_str().is_empty() {
            if index == 0 || version < [1, 11, 0] {
                entries.push(user.clone());
            }
            entries.extend(bundled.iter().cloned());
        } else if let Ok(suffix) = p.strip_prefix("~") {
            entries.push(home.join(suffix));
        } else {
            entries.push(p);
        }
    }
    let mut seen = HashSet::new();
    entries.retain(|p| seen.insert(p.clone()));
    Ok(entries)
}
