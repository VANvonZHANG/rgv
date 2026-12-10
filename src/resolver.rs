use std::cell::{Cell, RefCell};
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::path::Path;

use pubgrub::{
    DefaultStringReporter, Dependencies, DependencyProvider, PackageResolutionStatistics,
    PubGrubError, Ranges, Reporter,
};

mod compat;
mod environment;
mod registry;
mod runtime;
mod versions;
use registry::Registry;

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
            if package.uuid.is_empty() || version.ordinal == 0 || domains[&package.uuid].builtin {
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

pub fn run(
    cli: &crate::Cli,
    directory: &Path,
    depot_path: Option<&OsStr>,
    add: Option<&str>,
    update: Option<&str>,
    snapshot: Option<&Path>,
) -> Result<(), String> {
    let runtime = runtime::Runtime::read(directory, &cli.julia, cli.channel.as_deref(), depot_path)
        .map_err(|e| e.to_string())?;
    let unpack = std::env::var("JULIA_PKG_UNPACK_REGISTRY").unwrap_or_default();
    let packed = std::env::var_os("JULIA_PKG_SERVER").is_none_or(|s| !s.is_empty())
        && !matches!(
            unpack.as_str(),
            "t" | "T" | "true" | "True" | "TRUE" | "y" | "Y" | "yes" | "Yes" | "YES" | "1"
        );
    let mut registry = Registry::open(
        snapshot,
        &runtime.depots,
        packed,
        runtime.version.core < [1, 13, 0],
        runtime.stdlibs,
        runtime.version.to_string(),
    )
    .map_err(|e| e.to_string())?;
    let project = environment::load(directory, &runtime.version, &mut registry, add, update)
        .map_err(|e| e.to_string())?;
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
    };
    let first = pubgrub::resolve(&resolver, root.clone(), version.clone());
    let solution = match first {
        Err(PubGrubError::NoSolution(_)) if resolver.preserve_manifest.replace(false) => {
            pubgrub::resolve(&resolver, root, version)
        }
        result => result,
    };
    match solution {
        Ok(solution) => {
            resolver.print_changes(solution);
            Ok(())
        }
        Err(PubGrubError::NoSolution(tree)) => Err(format!(
            "no compatible dependency resolution\n{}",
            DefaultStringReporter::report(&tree)
        )),
        Err(error) => Err(format!("dependency resolution stopped: {error}")),
    }
}
