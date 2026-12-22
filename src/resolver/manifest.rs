use super::environment::{self, Triggers, locked};
use super::registry::Registry;
use super::versions::Release;
use super::{LockIntent, LockKind, SolveGraph, SolveTask, Source};
use anyhow::{Context, Result, ensure};
use publish::Inputs;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use uuid::Uuid;

mod edit;
pub(super) use edit::edit;
mod publish;
mod render;
#[cfg(test)]
mod tests;

struct Candidate {
    inputs: Inputs,
    lock: locked::LockedEnvironment,
    bytes: Vec<u8>,
    changes: Vec<u8>,
}

#[derive(Deserialize)]
struct PackageProject {
    name: String,
    uuid: Uuid,
    version: Option<String>,
    path: Option<String>,
    #[serde(flatten)]
    metadata: Metadata,
}

#[derive(Default, Deserialize)]
struct Metadata {
    #[serde(skip)]
    pinned: bool,
    entryfile: Option<String>,
    #[serde(default)]
    weakdeps: BTreeMap<String, Uuid>,
    #[serde(default)]
    extensions: BTreeMap<String, Triggers>,
}

impl Metadata {
    fn validate(&self, package: &super::SelectedPackage, registry: &Registry) -> Result<()> {
        let name = &package.name;
        let weak = &package.dependencies.weak;
        let ids: BTreeSet<_> = self.weakdeps.values().map(Uuid::to_string).collect();
        ensure!(
            self.weakdeps.len() == weak.len() && ids.iter().eq(weak.iter()),
            "{name}: weak dependency UUIDs differ between the source and the resolved graph"
        );
        for (dep, id) in &self.weakdeps {
            if let Some(expected) = registry.package_name(&id.to_string()) {
                ensure!(
                    dep == expected,
                    "{name}: weak dependency {dep} ({id}) is named {expected} in the registry"
                );
            }
        }
        environment::validate_extensions(name, &self.extensions, |dep| {
            self.weakdeps.contains_key(dep)
                || package
                    .dependencies
                    .required
                    .iter()
                    .any(|id| registry.package_name(id) == Some(dep))
        })?;
        Ok(())
    }
}

fn package_metadata(
    graph: &SolveGraph,
    registry: &Registry,
    mut source: impl FnMut(Uuid, &str) -> Result<PathBuf>,
) -> Result<BTreeMap<String, Metadata>> {
    let mut entries = BTreeMap::new();
    for (id, package) in &graph.packages {
        let uuid = Uuid::parse_str(id)?;
        let name = &package.name;
        let root = match &package.source {
            Source::Registered { tree } => {
                source(uuid, tree).with_context(|| format!("verify {name} ({uuid}, {tree})"))?
            }
            Source::Path { root, .. } | Source::Git { root, .. } => root.clone(),
            Source::Stdlib => registry.builtins()[id].directory.clone(),
        };
        let path = environment::project_file(&root)
            .with_context(|| format!("missing project metadata for {name} ({uuid})"))?;
        let mut project: PackageProject = environment::read_toml(&path)?;
        ensure!(
            project.uuid == uuid && project.name == *name,
            "source identity mismatch for {name} ({uuid})"
        );
        if let Some(version) = &project.version {
            ensure!(
                Release::parse(version)? == Release::parse(&package.version)?,
                "source version mismatch for {name} ({uuid})"
            );
        } else {
            ensure!(
                matches!(package.source, Source::Stdlib)
                    || matches!(package.source, Source::Path { .. } | Source::Git { .. })
                        && package.version == "0.0.0",
                "missing source version for {name}"
            );
        }
        project.metadata.validate(package, registry)?;
        project.metadata.entryfile = project.path.or(project.metadata.entryfile);
        entries.insert(id.clone(), project.metadata);
    }
    Ok(entries)
}

pub(super) fn write(
    dir: &Path,
    version: &Release,
    open_registry: impl FnOnce() -> Result<Registry>,
    intent: LockIntent<'_>,
    source: impl FnMut(Uuid, &str) -> Result<PathBuf>,
    checkpoint: impl Fn(&str) -> Result<()>,
) -> Result<()> {
    use std::io::{self, Write};
    if let Some(candidate) = generate(dir, version, open_registry, intent, source)? {
        candidate.publish(dir, version, checkpoint)?;
        io::stdout().lock().write_all(&candidate.changes)?;
    } else {
        match intent {
            LockIntent::Refresh => println!("Manifest is current"),
            LockIntent::Upgrade(name) => println!("{name} is already up to date"),
            LockIntent::UpgradeAll => println!("All packages are already up to date"),
        }
    }
    Ok(())
}

pub(super) fn restore(
    dir: &Path,
    version: &Release,
    open_registry: impl FnOnce() -> Result<Registry>,
    source: impl FnMut(Uuid, &str) -> Result<PathBuf>,
    install: impl FnOnce(&locked::LockedEnvironment) -> Result<()>,
) -> Result<()> {
    let candidate = generate(dir, version, open_registry, LockIntent::Refresh, source)?
        .context("Manifest changed during restore, retry the command")?;
    if candidate.inputs.original_bytes().is_some() {
        install(&candidate.lock)?;
        candidate.publish(dir, version, |_| Ok(()))
    } else {
        candidate.publish(dir, version, |_| Ok(()))?;
        install(&candidate.lock)
    }
}

fn generate(
    dir: &Path,
    version: &Release,
    open_registry: impl FnOnce() -> Result<Registry>,
    intent: LockIntent<'_>,
    source: impl FnMut(Uuid, &str) -> Result<PathBuf>,
) -> Result<Option<Candidate>> {
    locked::manifest_format(version)?;
    let inputs = Inputs::read(dir, version)?;
    if !matches!(intent, LockIntent::Refresh) {
        ensure!(
            inputs.original_bytes().is_some(),
            "updating requires a current Manifest, run `rgv lock` first"
        );
    }
    let projects = environment::ProjectSet::read(dir)?;
    let mut registry = open_registry()?;
    let current = match inputs.original_bytes() {
        Some(bytes) => locked::current_manifest(&projects, version, &mut registry, bytes)?,
        None => None,
    };
    let update = match intent {
        LockIntent::Refresh if current.is_some() => {
            inputs.recheck(dir, version)?;
            return Ok(None);
        }
        LockIntent::Refresh => None,
        LockIntent::Upgrade(name) => Some(super::Upgrade::Named(
            current
                .with_context(|| format!("upgrading {name} requires a current Manifest"))?
                .upgrade(name)?,
        )),
        LockIntent::UpgradeAll => {
            ensure!(
                current.is_some(),
                "upgrading all packages requires a current Manifest"
            );
            Some(super::Upgrade::All)
        }
    };
    resolve(inputs, dir, version, &projects, registry, update, source)
}

fn resolve(
    inputs: Inputs,
    dir: &Path,
    version: &Release,
    projects: &environment::ProjectSet<'_>,
    registry: Registry,
    update: Option<super::Upgrade>,
    source: impl FnMut(Uuid, &str) -> Result<PathBuf>,
) -> Result<Option<Candidate>> {
    let format = locked::manifest_format(version)?;
    let hash = projects.hash(version)?;
    let task = projects.load(version, registry, update)?;
    let Some(graph) = solve(&task)? else {
        inputs.recheck(dir, version)?;
        return Ok(None);
    };
    let mut changes = Vec::new();
    task.write_report(&graph, &mut changes, false)?;
    let registry = task.registry.borrow();
    let mut entries = package_metadata(&graph, &registry, source)?;
    for prior in &task.locked {
        if matches!(prior.kind, LockKind::Pinned { .. })
            && let Some(entry) = entries.get_mut(&prior.package.uuid)
        {
            entry.pinned = true;
        }
    }
    let bytes = render::render(
        &graph,
        &task.julia,
        format,
        &hash,
        &registry.header()?,
        &entries,
    )?;
    let lock = projects
        .state(version, Some(&bytes))?
        .require_current()?
        .validate(version, registry.builtins())?;
    inputs.recheck(dir, version)?;
    task.publish_refs()?;
    Ok(Some(Candidate {
        inputs,
        lock,
        bytes,
        changes,
    }))
}

fn solve(task: &SolveTask) -> Result<Option<SolveGraph>> {
    if matches!(task.update, Some(super::Upgrade::All)) {
        let graph = task.solve_resolvo().map_err(anyhow::Error::msg)?;
        let packages = graph
            .packages
            .values()
            .filter(|p| p.source != Source::Stdlib);
        let unchanged = packages.count() == task.locked.len()
            && task.locked.iter().all(|prior| {
                graph
                    .packages
                    .get(&prior.package.uuid)
                    .is_some_and(|selected| prior.matches(selected))
            });
        return Ok((!unchanged).then_some(graph));
    }

    let target = if let Some(super::Upgrade::Named(update)) = &task.update {
        let uuid = &update.target;
        let prior = task
            .locked_version(uuid)
            .with_context(|| format!("{uuid} is not a Manifest dependency"))?;
        ensure!(
            prior.kind == LockKind::Ordinary,
            "{} is pinned to {}",
            prior.package,
            prior.version
        );
        Some(prior)
    } else {
        None
    };
    let graph = task.solve_resolvo().map_err(anyhow::Error::msg)?;
    if let Some(prior) = target {
        let selected = graph
            .packages
            .get(&prior.package.uuid)
            .context("missing upgrade target")?;
        if prior.matches(selected) {
            return Ok(None);
        }
    }
    Ok(Some(graph))
}
