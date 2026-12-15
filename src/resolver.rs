use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::env;
use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use pubgrub::{
    DefaultStringReporter, Dependencies, DependencyProvider, PackageResolutionStatistics,
    PubGrubError, Ranges, Reporter,
};

#[cfg(test)]
mod comparison;
mod compat;
mod environment;
mod fetch;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
))]
pub(crate) mod install;
#[cfg(all(
    test,
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
))]
mod manifest;
mod provision;
mod registry;
#[cfg(test)]
mod resolvo;
mod runtime;
#[cfg(test)]
mod tests;
mod versions;
pub use provision::provision;
use registry::{Registry, RegistrySource};

#[derive(clap::Args)]
pub struct Options {
    /// Preview adding a registered package, optionally with NAME@COMPAT.
    #[arg(long, conflicts_with = "update")]
    add: Option<String>,

    /// Prefer a newer version of this existing direct dependency.
    #[arg(long)]
    update: Option<String>,

    /// Read this local registry directory, descriptor or archive.
    #[arg(long, conflicts_with = "github_general")]
    registry: Option<PathBuf>,

    /// Read General metadata on demand from this full GitHub commit SHA.
    #[arg(long, value_parser = registry::github_revision)]
    github_general: Option<String>,

    /// Use local metadata and source caches only.
    #[arg(long)]
    offline: bool,

    /// Bypass the persistent registry cache.
    #[arg(long)]
    no_registry_cache: bool,

    /// Download the selected package source trees to the Julia depot.
    #[arg(long)]
    fetch: bool,

    /// Emit stage timings and metadata traffic as a JSON line on stderr.
    #[arg(long)]
    profile: bool,
}

#[derive(Default, serde::Serialize)]
struct Profile {
    runtime_ms: f64,
    registry_ms: f64,
    project_ms: f64,
    metadata_ms: f64,
    search_ms: f64,
    output_ms: f64,
    fetch_ms: f64,
    registry_storage: &'static str,
    registry_preparation: registry::RegistryPreparation,
    metadata_requests: u64,
    metadata_response_bytes: u64,
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

struct MetadataTimer<'a> {
    start: Instant,
    total: &'a Cell<Duration>,
}

impl Drop for MetadataTimer<'_> {
    fn drop(&mut self) {
        self.total.set(self.total.get() + self.start.elapsed());
    }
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

// PubGrub works on the sorted release ordinals of the selected Julia registry.
// Ordinal zero permits a package to remain absent when only weak edges require it.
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
}

struct SolveTask {
    project: String,
    julia: String,
    registry: RefCell<Registry>,
    update: Option<String>,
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

#[derive(Debug, PartialEq, Eq)]
enum Source {
    Registered { tree: String },
    Stdlib,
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

#[cfg(test)]
struct Preview {
    graph: SolveGraph,
    report: Vec<u8>,
}

struct PackageVersions {
    versions: Vec<String>,
    builtin: bool,
}

struct Domain {
    versions: Vec<Version>,
    builtin: bool,
}

type Restrictions = Ranges<Version>;
type PackageDependencies = Dependencies<Package, Restrictions, String>;

struct Resolver<'a> {
    task: &'a SolveTask,
    domains: RefCell<HashMap<String, Domain>>,
    preserve_manifest: Cell<bool>,
    metadata_time: Option<Cell<Duration>>,
}

impl SolveTask {
    fn preferred_lock(&self, package: &Package) -> Option<&LockedVersion> {
        self.locked.iter().find(|entry| {
            entry.package.uuid == package.uuid
                && (entry.kind != LockKind::Ordinary || self.update.as_ref() != Some(&package.uuid))
        })
    }
}

impl Resolver<'_> {
    fn dependencies(&self, edges: &[Edge]) -> io::Result<PackageDependencies> {
        let mut domains = self.domains.borrow_mut();
        let mut dependencies = Vec::with_capacity(edges.len());
        for edge in edges {
            let uuid = &edge.package.uuid;
            if !domains.contains_key(uuid) {
                let release = self.task.registry.borrow_mut().versions(uuid)?;
                let versions = std::iter::once("absent".into())
                    .chain(release.versions)
                    .enumerate()
                    .map(|(ordinal, label)| Version { ordinal, label })
                    .collect();
                domains.insert(
                    uuid.clone(),
                    Domain {
                        versions,
                        builtin: release.builtin,
                    },
                );
            }

            let domain = &domains[uuid];
            if edge.ranges.is_empty() && !edge.optional {
                let reason = if domain.builtin {
                    format!(
                        "because it requires {} {}, but {} is available",
                        edge.package, edge.compat, domain.versions[1]
                    )
                } else {
                    format!(
                        "because it requires {} {}, which has no matching release in the registry",
                        edge.package, edge.compat
                    )
                };
                return Ok(Dependencies::Unavailable(reason));
            }
            let mut allowed = if edge.optional {
                Ranges::singleton(domain.versions[0].clone())
            } else {
                Ranges::empty()
            };
            for &[first, last] in &edge.ranges {
                let span = Ranges::from_range_bounds(
                    domain.versions[first].clone()..=domain.versions[last].clone(),
                );
                allowed = allowed.union(&span);
            }
            if self.preserve_manifest.get()
                && let Some(lock) = self.task.preferred_lock(&edge.package)
            {
                let current = &lock.version;
                let preserve: Restrictions = domain
                    .versions
                    .iter()
                    .filter(|v| v.ordinal == 0 || &v.label == current)
                    .fold(Ranges::empty(), |range, v| {
                        range.union(&Ranges::singleton(v.clone()))
                    });
                allowed = allowed.intersection(&preserve);
                if allowed.is_empty() {
                    return Ok(Dependencies::Unavailable(format!(
                        "because {} cannot stay at Manifest version {current}",
                        edge.package
                    )));
                }
            }
            dependencies.push((edge.package.clone(), allowed));
        }
        Ok(Dependencies::Available(dependencies.into_iter().collect()))
    }
}

impl SolveGraph {
    fn selected_sources(&self) -> Vec<(String, String, String)> {
        let mut rows = self
            .packages
            .iter()
            .filter_map(|(uuid, package)| match &package.source {
                Source::Registered { tree, .. } => {
                    Some((package.name.clone(), uuid.clone(), tree.clone()))
                }
                Source::Stdlib => None,
            })
            .collect::<Vec<_>>();
        rows.sort();
        rows
    }
}

impl SolveTask {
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

    fn solve_pubgrub(
        &self,
        profile_enabled: bool,
        profile: &mut Profile,
    ) -> Result<SolveGraph, String> {
        if let Some(lock) = self
            .locked
            .iter()
            .find(|lock| lock.kind != LockKind::Ordinary)
        {
            return Err(format!(
                "{} ({}) uses an unsupported pin",
                lock.package, lock.package.uuid
            ));
        }
        let root = Package {
            uuid: String::new(),
            name: self.project.clone(),
        };
        let version = Version {
            ordinal: 1,
            label: "0.0.0".into(),
        };
        let root_domain = Domain {
            versions: vec![version.clone()],
            builtin: true,
        };
        let resolver = Resolver {
            task: self,
            domains: RefCell::new(HashMap::from([(root.uuid.clone(), root_domain)])),
            preserve_manifest: Cell::new(!self.locked.is_empty()),
            metadata_time: profile_enabled.then(Cell::default),
        };
        let start = Instant::now();
        let first = pubgrub::resolve(&resolver, root.clone(), version.clone());
        let solution = match first {
            Err(PubGrubError::NoSolution(_)) if resolver.preserve_manifest.replace(false) => {
                pubgrub::resolve(&resolver, root, version)
            }
            result => result,
        };
        let metadata = resolver
            .metadata_time
            .as_ref()
            .map_or(Duration::ZERO, Cell::get);
        profile.search_ms = ms(start.elapsed().saturating_sub(metadata));
        profile.metadata_ms = ms(metadata);
        (profile.metadata_requests, profile.metadata_response_bytes) =
            self.registry.borrow().traffic();

        let start = Instant::now();
        let result = match solution {
            Ok(solution) => {
                let selected = solution
                    .into_iter()
                    .filter(|(package, version)| !package.uuid.is_empty() && version.ordinal != 0)
                    .map(|(package, version)| (package.uuid, version.ordinal))
                    .collect();
                self.graph(selected).map_err(|error| error.to_string())
            }
            Err(PubGrubError::NoSolution(tree)) => {
                let explanation = DefaultStringReporter::report(&tree);
                Err(format!(
                    "no compatible dependency resolution\n{explanation}"
                ))
            }
            Err(error) => Err(format!("dependency resolution stopped: {error}")),
        };
        profile.output_ms = ms(start.elapsed());
        result
    }

    #[cfg(test)]
    fn preview_resolvo(&self) -> Result<Preview, resolvo::SolveError> {
        let graph = self.solve_resolvo()?;
        let mut report = Vec::new();
        self.write_report(&graph, &mut report, true)
            .expect("writing to a Vec cannot fail");
        Ok(Preview { graph, report })
    }

    fn write_changes(&self, graph: &SolveGraph, out: impl io::Write) -> io::Result<()> {
        self.write_report(graph, out, false)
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
        for (uuid, package) in &graph.packages {
            if package.source == Source::Stdlib {
                continue;
            }
            let before = previous
                .remove(uuid.as_str())
                .map(|old| old.version.as_str());
            changes.insert((&package.name, uuid), (before, Some(&package.version)));
        }
        for old in previous.into_values() {
            changes.insert(
                (&old.package.name, &old.package.uuid),
                (Some(old.version.as_str()), None),
            );
        }

        writeln!(
            out,
            "Preview for {} with Julia {} and registry {}",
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

impl DependencyProvider for Resolver<'_> {
    type P = Package;
    type V = Version;
    type VS = Restrictions;
    type Priority = (bool, Reverse<usize>);
    type M = String;
    type Err = io::Error;

    fn prioritize(
        &self,
        package: &Package,
        range: &Restrictions,
        _: &PackageResolutionStatistics,
    ) -> Self::Priority {
        let domains = self.domains.borrow();
        let compatible = domains[&package.uuid]
            .versions
            .iter()
            .filter(|v| range.contains(v))
            .count();
        (
            self.task.update.as_ref() == Some(&package.uuid),
            Reverse(compatible),
        )
    }

    fn choose_version(
        &self,
        package: &Package,
        range: &Restrictions,
    ) -> io::Result<Option<Version>> {
        let domains = self.domains.borrow();
        let candidates = &domains[&package.uuid].versions;
        if range.contains(&candidates[0]) {
            return Ok(Some(candidates[0].clone()));
        }
        let allowed = candidates[1..].iter().rev().filter(|v| range.contains(v));
        let preferred = self
            .task
            .preferred_lock(package)
            .and_then(|lock| allowed.clone().find(|v| v.label == lock.version));
        Ok(preferred.or_else(|| allowed.into_iter().next()).cloned())
    }

    fn get_dependencies(
        &self,
        package: &Package,
        version: &Version,
    ) -> io::Result<PackageDependencies> {
        let _timer = self.metadata_time.as_ref().map(|total| MetadataTimer {
            start: Instant::now(),
            total,
        });
        if package.uuid.is_empty() {
            return self.dependencies(&self.task.dependencies.edges);
        }
        if version.ordinal == 0 {
            return Ok(Dependencies::Available(Default::default()));
        }
        let requirements = self
            .task
            .registry
            .borrow_mut()
            .dependencies(&package.uuid, version.ordinal)?;
        self.dependencies(&requirements.edges)
    }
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
pub fn restore(
    cli: &crate::Cli,
    directory: &Path,
    depot_path: Option<&OsStr>,
    options: &crate::Restore,
) -> anyhow::Result<()> {
    use anyhow::{Context, ensure};

    let runtime =
        runtime::Runtime::read(directory, &cli.julia, cli.channel.as_deref(), depot_path)?;
    let lock = environment::locked::read_for(directory, &runtime.version)?
        .validate(&runtime.version, &runtime.stdlibs)?;
    let cache = options
        .cache_dir
        .clone()
        .or_else(cache_root)
        .context("cannot locate the cache, pass --cache-dir")?;
    let server = match env::var("JULIA_PKG_SERVER") {
        Ok(value) => Some(value),
        Err(env::VarError::NotPresent) => None,
        Err(error) => return Err(error).context("read JULIA_PKG_SERVER"),
    };
    let offline = options.offline || enabled("JULIA_PKG_OFFLINE") || server.as_deref() == Some("");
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
    let tags = std::cell::LazyCell::new(|| runtime.platform_tags());
    let select = |script: &Path| runtime.select_artifacts(script, directory, offline);
    let target = install::Target {
        arch: env::consts::ARCH,
        os: env::consts::OS,
        libc: "glibc",
        tags: &|| tags.as_ref().map_err(|error| anyhow::anyhow!("{error:#}")),
        allow_build_scripts: options.allow_build_scripts,
        selector: if options.allow_artifact_hooks {
            Some(&select)
        } else {
            None
        },
    };
    let installed = install::restore(
        &lock,
        &runtime.depots,
        &cache,
        &server,
        offline,
        target,
        &options.prefetch_artifact,
    )?;
    if options.allow_build_scripts {
        install::builds::run(&runtime, &lock, &installed, offline)?;
    }
    Ok(())
}

#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
)))]
pub fn restore(
    _: &crate::Cli,
    _: &Path,
    _: Option<&OsStr>,
    _: &crate::Restore,
) -> anyhow::Result<()> {
    anyhow::bail!("native restore requires Linux x86-64 or ARM64 with glibc")
}

pub fn run(
    cli: &crate::Cli,
    directory: &Path,
    depot_path: Option<&OsStr>,
    options: &Options,
) -> Result<(), String> {
    let mut profile = Profile::default();
    let start = Instant::now();
    let runtime = runtime::Runtime::read(directory, &cli.julia, cli.channel.as_deref(), depot_path)
        .map_err(|error| error.to_string())?;
    profile.runtime_ms = ms(start.elapsed());

    let offline = options.offline || enabled("JULIA_PKG_OFFLINE");
    let source = if let Some(commit) = options.github_general.as_deref() {
        RegistrySource::Github { commit, offline }
    } else if let Some(path) = options.registry.as_deref() {
        RegistrySource::Snapshot(path)
    } else {
        let packed = std::env::var_os("JULIA_PKG_SERVER").is_none_or(|value| !value.is_empty())
            && !enabled("JULIA_PKG_UNPACK_REGISTRY");
        RegistrySource::Installed {
            depots: &runtime.depots,
            packed,
        }
    };
    let start = Instant::now();
    let registry = Registry::open(
        source,
        !options.no_registry_cache,
        runtime.version.core < [1, 13, 0],
        runtime.stdlibs,
        runtime.version.to_string(),
        &mut profile.registry_preparation,
    )
    .map_err(|error| error.to_string())?;
    profile.registry_ms = ms(start.elapsed());
    profile.registry_storage = registry.storage();

    let start = Instant::now();
    let task = environment::load(
        directory,
        &runtime.version,
        registry,
        options.add.as_deref(),
        options.update.as_deref(),
    )
    .map_err(|error| error.to_string())?;
    profile.project_ms = ms(start.elapsed());
    let result = task
        .solve_pubgrub(options.profile, &mut profile)
        .and_then(|graph| {
            let start = Instant::now();
            let sources = options.fetch.then(|| graph.selected_sources());
            task.write_changes(&graph, io::stdout().lock())
                .map_err(|error| error.to_string())?;
            profile.output_ms += ms(start.elapsed());
            if let Some(sources) = sources {
                let start = Instant::now();
                let result = fetch::sources(&runtime.binary, depot_path, offline, &sources);
                profile.fetch_ms = ms(start.elapsed());
                result.map_err(|error| error.to_string())?;
            }
            Ok(())
        });
    if options.profile {
        eprintln!(
            "rgv-profile {}",
            serde_json::to_string(&profile).expect("serializable profile")
        );
    }
    result
}
