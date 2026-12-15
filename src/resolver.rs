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

mod compat;
mod environment;
mod fetch;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
))]
pub(crate) mod install;
mod provision;
mod registry;
mod runtime;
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

struct LockedVersion {
    package: Package,
    version: String,
}

struct Project {
    project: String,
    julia: String,
    registry: String,
    update: String,
    locked: Vec<LockedVersion>,
    dependencies: Vec<Edge>,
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

struct Resolver {
    registry: RefCell<Registry>,
    domains: RefCell<HashMap<String, Domain>>,
    project: Project,
    preserve_manifest: Cell<bool>,
    metadata_time: Option<Cell<Duration>>,
}

impl Resolver {
    fn preferred_version(&self, package: &Package) -> Option<&str> {
        if package.uuid == self.project.update {
            return None;
        }
        self.project
            .locked
            .iter()
            .find(|entry| entry.package.uuid == package.uuid)
            .map(|entry| entry.version.as_str())
    }

    fn dependencies(&self, edges: &[Edge]) -> io::Result<PackageDependencies> {
        let mut domains = self.domains.borrow_mut();
        let mut dependencies = Vec::with_capacity(edges.len());
        for edge in edges {
            let uuid = &edge.package.uuid;
            if !domains.contains_key(uuid) {
                let release = self.registry.borrow_mut().versions(uuid)?;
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
                && let Some(current) = self.preferred_version(&edge.package)
            {
                let preserve: Restrictions = domain
                    .versions
                    .iter()
                    .filter(|v| v.ordinal == 0 || v.label == current)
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

    fn registered(domains: &HashMap<String, Domain>, package: &Package, version: &Version) -> bool {
        !package.uuid.is_empty() && version.ordinal != 0 && !domains[&package.uuid].builtin
    }

    fn selected_sources<'a>(
        &self,
        selected: impl IntoIterator<Item = (&'a Package, &'a Version)>,
    ) -> io::Result<Vec<(String, String, String)>> {
        let registry = self.registry.borrow();
        let domains = self.domains.borrow();
        let mut rows = selected
            .into_iter()
            .filter(|(package, version)| Self::registered(&domains, package, version))
            .map(|(package, version)| {
                let tree = registry.tree(&package.uuid, version.ordinal)?;
                Ok((
                    package.name.clone(),
                    package.uuid.clone(),
                    tree.to_ascii_lowercase(),
                ))
            })
            .collect::<io::Result<Vec<_>>>()?;
        rows.sort();
        Ok(rows)
    }

    fn print_changes(&self, selected: impl IntoIterator<Item = (Package, Version)>) {
        let domains = self.domains.borrow();
        let mut previous: HashMap<_, _> = self
            .project
            .locked
            .iter()
            .map(|entry| (entry.package.uuid.as_str(), entry))
            .collect();
        let mut changes = BTreeMap::new();
        for (package, version) in selected {
            if !Self::registered(&domains, &package, &version) {
                continue;
            }
            let before = previous
                .remove(package.uuid.as_str())
                .map(|old| old.version.as_str());
            changes.insert((package.name, package.uuid), (before, Some(version.label)));
        }
        for old in previous.into_values() {
            changes.insert(
                (old.package.name.clone(), old.package.uuid.clone()),
                (Some(old.version.as_str()), None),
            );
        }

        println!(
            "Preview for {} with Julia {} and registry {}",
            self.project.project, self.project.julia, self.project.registry
        );
        let mut changed = 0;
        let mut unchanged = 0;
        for ((name, uuid), (before, after)) in changes {
            match (before, after.as_deref()) {
                (Some(old), Some(new)) if old == new => {
                    unchanged += 1;
                    continue;
                }
                (Some(old), Some(new)) => println!("~ {name} [{uuid}] {old} -> {new}"),
                (None, Some(new)) => println!("+ {name} [{uuid}] {new}"),
                (Some(old), None) => println!("- {name} [{uuid}] {old}"),
                (None, None) => unreachable!("change has neither an old nor a new version"),
            }
            changed += 1;
        }
        println!("{changed} package changes; {unchanged} kept at their Manifest versions");
    }
}

impl DependencyProvider for Resolver {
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
        (package.uuid == self.project.update, Reverse(compatible))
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
            .preferred_version(package)
            .and_then(|version| allowed.clone().find(|v| v.label == version));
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
            return self.dependencies(&self.project.dependencies);
        }
        if version.ordinal == 0 {
            return Ok(Dependencies::Available(Default::default()));
        }
        let edges = self
            .registry
            .borrow_mut()
            .dependencies(&package.uuid, version.ordinal)?;
        self.dependencies(&edges)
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
    let lock =
        environment::locked::read(directory)?.validate(&runtime.version, &runtime.stdlibs)?;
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
    let mut registry = Registry::open(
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
    let project = environment::load(
        directory,
        &runtime.version,
        &mut registry,
        options.add.as_deref(),
        options.update.as_deref(),
    )
    .map_err(|error| error.to_string())?;
    profile.project_ms = ms(start.elapsed());
    let root = Package {
        uuid: String::new(),
        name: project.project.clone(),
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
        registry: RefCell::new(registry),
        domains: RefCell::new(HashMap::from([(root.uuid.clone(), root_domain)])),
        preserve_manifest: Cell::new(!project.locked.is_empty()),
        project,
        metadata_time: options.profile.then(Cell::default),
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
        resolver.registry.borrow().traffic();

    let start = Instant::now();
    let result = match solution {
        Ok(solution) => {
            let sources = if options.fetch {
                resolver
                    .selected_sources(solution.iter())
                    .map_err(|error| error.to_string())
            } else {
                Ok(Vec::new())
            };
            resolver.print_changes(solution);
            profile.output_ms = ms(start.elapsed());
            sources.and_then(|sources| {
                let start = Instant::now();
                let result = fetch::sources(&runtime.binary, depot_path, offline, &sources);
                profile.fetch_ms = ms(start.elapsed());
                result.map_err(|error| error.to_string())
            })
        }
        Err(PubGrubError::NoSolution(tree)) => {
            let explanation = DefaultStringReporter::report(&tree);
            profile.output_ms = ms(start.elapsed());
            Err(format!(
                "no compatible dependency resolution\n{explanation}"
            ))
        }
        Err(error) => Err(format!("dependency resolution stopped: {error}")),
    };
    if options.profile {
        eprintln!(
            "rgv-profile {}",
            serde_json::to_string(&profile).expect("serializable profile")
        );
    }
    result
}
