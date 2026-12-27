use anyhow::{Context, ensure};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::env;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(test)]
mod comparison;
mod compat;
mod environment;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
))]
mod install;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
))]
mod manifest;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
))]
mod precompile;
mod provision;
mod registry;
mod resolvo;
pub(crate) mod reuse;
mod runtime;
#[cfg(test)]
mod tests;
mod versions;
pub use provision::provision;
use registry::Registry;
pub(crate) use runtime::{install_julia, julia_command};

#[derive(clap::Args)]
pub struct Options {
    /// Read an unpacked local registry instead of General from JULIA_PKG_SERVER.
    #[arg(long, value_name = "DIR", conflicts_with_all = ["registry_uuid", "registry_tree"])]
    registry: Option<PathBuf>,

    /// Pin a server snapshot by registry UUID and --registry-tree.
    #[arg(long, value_name = "UUID", requires = "registry_tree")]
    registry_uuid: Option<uuid::Uuid>,

    /// Verify this Git tree hash for --registry-uuid.
    #[arg(long, value_name = "SHA1", requires = "registry_uuid")]
    registry_tree: Option<gix_hash::ObjectId>,

    /// Disable downloads. Resolution needs a local registry or a pinned cached snapshot.
    #[arg(long)]
    offline: bool,

    /// Override RGV_CACHE_DIR for registry snapshots, package sources and Artifacts.
    #[arg(long, value_name = "DIR")]
    cache_dir: Option<PathBuf>,
}

pub fn retired_flags(command: clap::Command) -> clap::Command {
    let guidance = [
        (
            "add",
            "Use `rgv add NAME` to edit Project.toml and install, or edit a copy and run `rgv resolve` to preview.",
        ),
        (
            "update",
            "Use `rgv update NAME` to update one direct dependency and write the Manifest.",
        ),
        (
            "fetch",
            "Run `rgv lock`, then `rgv sync --locked` to install packages.",
        ),
        (
            "github-general",
            "Use --registry DIR or pin a Julia package server snapshot with --registry-uuid UUID --registry-tree SHA1.",
        ),
        (
            "no-registry-cache",
            "Use --registry DIR to read an unpacked local registry directly.",
        ),
        ("profile", "Use tests/benchmark.py for solver measurements."),
    ];
    command.args(guidance.map(|(name, tip)| {
        clap::Arg::new(name)
            .long(name)
            .hide(true)
            .num_args(0..=1)
            .default_missing_value("")
            .value_parser(clap::builder::UnknownArgumentValueParser::suggest(tip))
    }))
}

#[derive(Clone, Copy)]
pub enum LockIntent<'a> {
    Refresh,
    Upgrade(&'a str),
    UpgradeAll,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Package {
    uuid: String,
    name: String,
}

impl fmt::Display for Package {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str(&self.name)
    }
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Version {
    ordinal: usize,
    label: String,
}

impl fmt::Display for Version {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str(&self.label)
    }
}

struct Edge {
    package: Package,
    ranges: Vec<[usize; 2]>,
    compat: String,
    optional: bool,
}

#[derive(PartialEq)]
enum LockKind {
    Ordinary,
    Pinned { tree: Option<String> },
}

struct LockedVersion {
    kind: LockKind,
    package: Package,
    version: String,
    git_tree: Option<String>,
}

impl LockedVersion {
    fn matches(&self, selected: &SelectedPackage) -> bool {
        self.version == selected.version && self.git_tree.as_deref() == selected.source.git_tree()
    }
}

enum Upgrade {
    Named(NamedUpgrade),
    All,
}

impl Upgrade {
    fn includes(&self, uuid: &str) -> bool {
        match self {
            Self::Named(scope) => scope.target == uuid || scope.indirect.contains(uuid),
            Self::All => true,
        }
    }
}

struct NamedUpgrade {
    target: String,
    indirect: BTreeSet<String>,
}

#[derive(Clone)]
struct GitPackage {
    tree: String,
    root: PathBuf,
    reference: Option<PathBuf>,
}

struct SolveTask {
    git_refs: BTreeMap<PathBuf, String>,
    project: String,
    julia: String,
    registry: RefCell<Registry>,
    update: Option<Upgrade>,
    locked: Vec<LockedVersion>,
    dependencies: Requirements,
}

struct Requirements {
    edges: Vec<Edge>,
    links: Links,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Links {
    required: Vec<String>,
    weak: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    Registered {
        tree: String,
    },
    Path {
        root: PathBuf,
        path: String,
    },
    Git {
        root: PathBuf,
        tree: String,
        repo: environment::Repo,
    },
    Stdlib,
}

impl Source {
    fn git_tree(&self) -> Option<&str> {
        match self {
            Self::Git { tree, .. } => Some(tree),
            _ => None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct SelectedPackage {
    name: String,
    version: String,
    source: Source,
    dependencies: Links,
}

#[derive(Debug, PartialEq, Eq)]
struct SolveGraph {
    registry_uuid: String,
    roots: Links,
    packages: BTreeMap<String, SelectedPackage>,
}

impl SolveTask {
    fn publish_refs(&self) -> io::Result<()> {
        use io::Write;
        for (path, id) in &self.git_refs {
            let dir = path.parent().unwrap();
            std::fs::create_dir_all(dir)?;
            let mut pointer = tempfile::NamedTempFile::new_in(dir)?;
            write!(pointer, "{id}")?;
            pointer.persist(path)?;
        }
        Ok(())
    }

    fn locked_version(&self, uuid: &str) -> Option<&LockedVersion> {
        self.locked.iter().find(|lock| lock.package.uuid == uuid)
    }

    fn graph(&self, selected: BTreeMap<String, usize>) -> io::Result<SolveGraph> {
        let mut registry = self.registry.borrow_mut();
        let mut packages = BTreeMap::new();
        for (uuid, ordinal) in selected {
            if uuid != registry::JULIA {
                let package = registry.selected(&uuid, ordinal)?;
                packages.insert(uuid, package);
            }
        }
        Ok(SolveGraph {
            registry_uuid: registry.uuid().to_ascii_lowercase(),
            roots: self.dependencies.links.clone(),
            packages,
        })
    }

    fn write_report(
        &self,
        graph: &SolveGraph,
        mut out: impl io::Write,
        show_kept: bool,
    ) -> io::Result<()> {
        let mut previous: HashMap<_, _> = self
            .locked
            .iter()
            .map(|entry| (entry.package.uuid.as_str(), entry))
            .collect();
        let mut changes = BTreeMap::new();
        let label = |version: &str, tree: Option<&str>| match tree {
            Some(tree) => format!("{version} ({tree})"),
            None => version.to_owned(),
        };
        for (uuid, package) in &graph.packages {
            if package.source == Source::Stdlib {
                continue;
            }
            let before = previous
                .remove(uuid.as_str())
                .map(|old| label(&old.version, old.git_tree.as_deref()));
            let after = label(&package.version, package.source.git_tree());
            changes.insert((&package.name, uuid), (before, Some(after)));
        }
        for old in previous.into_values() {
            changes.insert(
                (&old.package.name, &old.package.uuid),
                (Some(label(&old.version, old.git_tree.as_deref())), None),
            );
        }

        writeln!(
            out,
            "{} for {} with Julia {} and registry {}",
            if show_kept { "Preview" } else { "Changes" },
            self.project,
            self.julia,
            self.registry.borrow().name()
        )?;
        let mut changed = 0;
        let mut unchanged = 0;
        for ((name, uuid), (before, after)) in changes {
            match (before, after) {
                (Some(old), Some(new)) if old == new => {
                    if show_kept {
                        writeln!(out, "= {name} [{uuid}] {new}")?;
                    }
                    unchanged += 1;
                    continue;
                }
                (Some(old), Some(new)) => writeln!(out, "~ {name} [{uuid}] {old} -> {new}")?,
                (None, Some(new)) => writeln!(out, "+ {name} [{uuid}] {new}")?,
                (Some(old), None) => writeln!(out, "- {name} [{uuid}] {old}")?,
                (None, None) => unreachable!("change has neither an old nor a new version"),
            }
            changed += 1;
        }
        writeln!(
            out,
            "{changed} package changes; {unchanged} kept at their Manifest versions"
        )
    }
}

pub(crate) use environment::Repo;

pub enum Edit<'a> {
    Path(PathBuf),
    Git(Repo),
    Add(&'a [String]),
    Remove(&'a str),
}

pub enum Request<'a> {
    Restore(&'a crate::Restore),
    Edit(&'a Options, Edit<'a>, Option<&'a crate::Warm>),
    Precompile {
        reuse: &'a [String],
        jobs: Option<u32>,
        offline: bool,
        packages: &'a [String],
        workspace: bool,
    },
}

fn cache_root() -> Option<PathBuf> {
    ["RGV_CACHE_DIR", "JV_CACHE_DIR"]
        .into_iter()
        .filter_map(env::var_os)
        .find(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("XDG_CACHE_HOME")
                .filter(|path| !path.is_empty())
                .map(PathBuf::from)
                .or_else(|| env::home_dir().map(|home| home.join(".cache")))
                .map(|dir| {
                    let current = dir.join("rgv");
                    let legacy = dir.join("jv");
                    if !current.exists() && legacy.is_dir() {
                        legacy
                    } else {
                        current
                    }
                })
        })
}

fn enabled(variable: &str) -> bool {
    env::var(variable).is_ok_and(|value| {
        matches!(
            value.to_ascii_lowercase().as_str(),
            "t" | "true" | "y" | "yes" | "1"
        )
    })
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
))]
pub fn execute(cli: &crate::Cli, directory: &Path, request: Request<'_>) -> anyhow::Result<()> {
    use precompile::{Bridge, Selection};
    let reuse = match &request {
        Request::Restore(r) => r.reuse.as_slice(),
        Request::Precompile { reuse, .. } => *reuse,
        Request::Edit(..) => &[],
    };
    if !reuse.is_empty() {
        ensure!(
            env::var_os("PIXI_ENVIRONMENT_NAME").is_some_and(|v| !v.is_empty()),
            "run --reuse inside an active Pixi environment"
        );
    }
    let mut runtime = runtime::Runtime::for_cli(cli, directory, None)?;
    if !matches!(&request, Request::Restore(r) if r.locked) {
        runtime.check_project(cli, directory)?;
    }
    let (options, restore, edit, warm, workspace) = match request {
        Request::Precompile {
            reuse,
            jobs,
            offline,
            packages,
            workspace,
        } => {
            if let Some(path) = cli.depot_path().map_err(anyhow::Error::msg)? {
                runtime.depots = runtime.depots_for(&path)?;
            }
            let offline = offline
                || enabled("JULIA_PKG_OFFLINE")
                || env::var_os("JULIA_PKG_SERVER").is_some_and(|s| s.is_empty());
            if !reuse.is_empty() {
                reuse::plan::revalidate(cli, directory, &mut runtime, reuse)?;
            }
            let bridge = Bridge {
                runtime: &runtime,
                jobs,
                offline,
            };
            return bridge.precompile(
                directory,
                if workspace {
                    Selection::Workspace
                } else {
                    Selection::Packages(packages)
                },
            );
        }
        Request::Restore(r) => (&r.options, Some(r), None, Some(&r.warm), r.workspace),
        Request::Edit(options, edit, warm) => (options, None, Some(edit), warm, false),
    };
    let locked = restore.is_some_and(|r| r.locked);
    let warm = warm.filter(|w| w.precompile);
    let current = if restore.is_some() {
        let state = environment::locked::read_state(directory, &runtime.version, None)?;
        if locked || matches!(state, environment::locked::RestoreState::Current(_)) {
            Some(
                state
                    .require_current()?
                    .validate(&runtime.version, &runtime.stdlibs)?,
            )
        } else {
            None
        }
    } else {
        None
    };
    if let Some(path) = cli.depot_path().map_err(anyhow::Error::msg)? {
        runtime.depots = runtime.depots_for(&path)?;
    }
    let cache = options
        .cache_dir
        .clone()
        .or_else(cache_root)
        .context("cannot locate the cache, pass --cache-dir")?;
    let (server, offline) = package_server(options.offline)?;
    let mapping = if !reuse.is_empty() {
        let lock = current
            .as_ref()
            .context("reuse requires a current locked Manifest")?;
        Some(reuse::plan::Mapping::attach(
            cli,
            directory,
            lock,
            &mut runtime,
            reuse,
            reuse::plan::Use::Restore,
        )?)
    } else {
        None
    };
    if let Some(flags) = warm.filter(|_| mapping.is_none()) {
        Bridge {
            runtime: &runtime,
            jobs: flags.jobs,
            offline,
        }
        .probe(directory)?;
    }
    if mapping.is_none() {
        cli.create_depot().map_err(anyhow::Error::msg)?;
    }
    let tags = std::cell::LazyCell::new(|| runtime.platform_tags());
    let select = |script: &Path| runtime.select_artifacts(script, directory, offline);
    let allow_build_scripts = restore.is_some_and(|r| r.allow_build_scripts);
    let target = install::Target {
        arch: env::consts::ARCH,
        os: env::consts::OS,
        libc: "glibc",
        julia_version: &runtime.version.to_string(),
        tags: &|| tags.as_ref().map_err(|error| anyhow::anyhow!("{error:#}")),
        allow_build_scripts,
        selector: if restore.is_some_and(|r| r.allow_artifact_hooks) {
            Some((directory, &select))
        } else {
            None
        },
    };
    let install = |lock: &environment::locked::LockedEnvironment| {
        let installed = install::restore(
            lock,
            &runtime.depots,
            &cache,
            &server,
            offline,
            target,
            install::ArtifactOptions {
                prefetch: restore.map_or(&[], |r| r.prefetch_artifact.as_slice()),
                mapping: mapping.as_ref(),
            },
        )?;
        if allow_build_scripts {
            install::builds::run(&runtime, lock, &installed, offline)?;
        }
        Ok(())
    };
    let registry = || options.open_registry(&runtime, &cache, &server, offline);
    let source = install::package_sources(&cache, &server, offline);
    let version = &runtime.version;
    let selection = if let Some(edit) = edit {
        let before = if warm.is_some() {
            environment::locked::snapshot(directory, version)?.map(Box::new)
        } else {
            None
        };
        let requested = manifest::edit(directory, version, registry, edit, source, install)?;
        Selection::Added { requested, before }
    } else {
        if let Some(lock) = current {
            install(&lock)?;
        } else {
            manifest::restore(directory, version, registry, source, install)?;
        }
        if workspace {
            Selection::Workspace
        } else {
            Selection::Packages(&[])
        }
    };
    if let Some(flags) = warm {
        if mapping.is_some() {
            runtime.depots.remove(0);
            reuse::plan::revalidate(cli, directory, &mut runtime, reuse)?;
        }
        let bridge = Bridge {
            runtime: &runtime,
            jobs: flags.jobs,
            offline,
        };
        if mapping.is_some() {
            bridge.probe(directory)?;
        }
        bridge.precompile(directory, selection).with_context(|| {
            let retry = if workspace {
                "rgv precompile --workspace"
            } else {
                "rgv precompile"
            };
            let flags = reuse
                .iter()
                .map(|name| format!(" --reuse {name}"))
                .collect::<String>();
            format!("installation completed. Precompilation failed. Retry with `{retry}{flags}`")
        })?;
    }
    Ok(())
}

#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
)))]
pub fn execute(_: &crate::Cli, _: &Path, _: Request<'_>) -> anyhow::Result<()> {
    anyhow::bail!("native restore requires Linux x86-64 or ARM64 with glibc")
}

fn package_server(offline: bool) -> anyhow::Result<(reqwest::Url, bool)> {
    let server = match env::var("JULIA_PKG_SERVER") {
        Ok(value) => Some(value),
        Err(env::VarError::NotPresent) => None,
        Err(error) => return Err(error).context("read JULIA_PKG_SERVER"),
    };
    let offline = offline || enabled("JULIA_PKG_OFFLINE") || server.as_deref() == Some("");
    let server = reqwest::Url::parse(
        server
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("https://pkg.julialang.org"),
    )
    .context("invalid JULIA_PKG_SERVER")?;
    ensure!(
        matches!(server.scheme(), "https" | "http"),
        "JULIA_PKG_SERVER must use HTTP or HTTPS"
    );
    Ok((server, offline))
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
))]
pub fn run(
    cli: &crate::Cli,
    directory: &Path,
    options: &Options,
    intent: Option<LockIntent<'_>>,
) -> anyhow::Result<()> {
    let runtime = runtime::Runtime::for_cli(cli, directory, None)?;
    let version = &runtime.version;
    let (server, offline) = package_server(options.offline)?;
    let cache = options
        .cache_dir
        .clone()
        .or_else(cache_root)
        .context("cannot locate the cache, pass --cache-dir")?;
    let open_registry = || options.open_registry(&runtime, &cache, &server, offline);
    if let Some(intent) = intent {
        let sources = install::package_sources(&cache, &server, offline);
        manifest::write(directory, version, open_registry, intent, sources, |_| {
            Ok(())
        })
    } else {
        preview(directory, version, open_registry()?)
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
))]
impl Options {
    fn open_registry(
        &self,
        runtime: &runtime::Runtime,
        cache: &Path,
        server: &reqwest::Url,
        offline: bool,
    ) -> anyhow::Result<Registry> {
        use registry::snapshot::{Snapshot, Source};

        let version = &runtime.version;
        let stdlibs = runtime.stdlibs.clone();
        if let Some(dir) = &self.registry {
            return Ok(Registry::local(dir, stdlibs, version)?.with_git(cache, offline));
        }
        let snapshot = match self.registry_uuid.zip(self.registry_tree) {
            Some((uuid, tree)) => Snapshot { uuid, tree },
            None if offline => anyhow::bail!(
                "offline resolution requires --registry DIR or a cached snapshot pinned with --registry-uuid UUID --registry-tree SHA1"
            ),
            None => Snapshot::general(server)?,
        };
        eprintln!(
            "rgv: registry snapshot --registry-uuid {} --registry-tree {}",
            snapshot.uuid, snapshot.tree
        );
        let source = if offline {
            Source::Offline
        } else {
            Source::Server(server)
        };
        Ok(snapshot
            .open(cache, source, stdlibs, version)?
            .with_git(cache, offline))
    }
}

fn preview(
    directory: &Path,
    version: &versions::Release,
    registry: Registry,
) -> anyhow::Result<()> {
    let task = environment::load(directory, version, registry, None)?;
    let graph = task.solve_resolvo().map_err(anyhow::Error::msg)?;
    task.publish_refs()?;
    task.write_report(&graph, io::stdout().lock(), true)?;
    Ok(())
}

#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
)))]
pub fn run(
    cli: &crate::Cli,
    directory: &Path,
    options: &Options,
    intent: Option<LockIntent<'_>>,
) -> anyhow::Result<()> {
    ensure!(
        intent.is_none(),
        "Manifest generation requires Linux x86-64 or ARM64 with glibc"
    );
    let dir = options
        .registry
        .as_deref()
        .context("pass --registry DIR on this platform")?;
    let runtime = runtime::Runtime::for_cli(cli, directory, None)?;
    let registry = Registry::local(dir, runtime.stdlibs, &runtime.version)?;
    preview(directory, &runtime.version, registry)
}
