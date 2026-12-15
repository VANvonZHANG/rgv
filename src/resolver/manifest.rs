use super::environment::{self, locked};
use super::registry::Registry;
use super::versions::Release;
use super::{LockKind, SolveGraph, Source};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use uuid::Uuid;

mod render;
mod tests;

#[derive(Debug, PartialEq)]
struct Inputs {
    project: PathBuf,
    project_bytes: Vec<u8>,
    destination: PathBuf,
    original: Option<Vec<u8>>,
}

impl Inputs {
    fn read(dir: &Path, version: &Release) -> Result<Self> {
        let project = environment::project_file(dir).context("missing Julia project")?;
        let project_bytes = fs::read(&project)?;
        let destination = environment::write_destination(dir, version)?;
        ensure!(
            destination != project,
            "Manifest would overwrite the project"
        );
        let original = match fs::read(&destination) {
            Ok(bytes) => Some(bytes),
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(err).with_context(|| destination.display().to_string()),
        };
        Ok(Self {
            project,
            project_bytes,
            destination,
            original,
        })
    }
}

struct Candidate {
    inputs: Inputs,
    bytes: Vec<u8>,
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

#[derive(Deserialize)]
#[serde(untagged)]
enum Triggers {
    One(String),
    Many(Vec<String>),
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
        for (ext, triggers) in &self.extensions {
            let names = match triggers {
                Triggers::One(dep) => std::slice::from_ref(dep),
                Triggers::Many(deps) => deps.as_slice(),
            };
            ensure!(!names.is_empty(), "{name}: extension {ext} has no triggers");
            for dep in names {
                ensure!(
                    self.weakdeps.contains_key(dep)
                        || package
                            .dependencies
                            .required
                            .iter()
                            .any(|id| registry.package_name(id) == Some(dep.as_str())),
                    "{name}: extension {ext} requires undeclared dependency {dep}"
                );
            }
        }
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
                matches!(package.source, Source::Stdlib),
                "missing source version for {name}"
            );
        }
        project.metadata.validate(package, registry)?;
        project.metadata.entryfile = project.path.or(project.metadata.entryfile);
        entries.insert(id.clone(), project.metadata);
    }
    Ok(entries)
}

fn generate(
    dir: &Path,
    version: &Release,
    mut registry: Registry,
    source: impl FnMut(Uuid, &str) -> Result<PathBuf>,
) -> Result<Option<Candidate>> {
    ensure!(
        matches!(version.core, [1, 13, _]),
        "Manifest 2.1 generation requires Julia 1.13"
    );
    let inputs = Inputs::read(dir, version)?;
    let hash = locked::hash_for(dir)?;
    if let Some(bytes) = &inputs.original
        && locked::is_current(dir, version, &mut registry, bytes, &hash)?
    {
        return Ok(None);
    }
    ensure!(
        std::env::var_os("RGV_TEST_REUSE_ONLY").is_none(),
        "unexpected solve"
    );
    let task = environment::load(dir, version, registry, None, None)?;
    let graph = task.solve_resolvo().map_err(anyhow::Error::msg)?;
    let registry = task.registry.borrow();
    let mut entries = package_metadata(&graph, &registry, source)?;
    for prior in &task.locked {
        if matches!(prior.kind, LockKind::Pinned { .. })
            && let Some(entry) = entries.get_mut(&prior.package.uuid)
        {
            entry.pinned = true;
        }
    }
    let bytes = render::render(&graph, &task.julia, &hash, &registry.header()?, &entries)?;
    locked::validate_bytes(dir, version, registry.builtins(), &bytes)?;
    ensure!(
        Inputs::read(dir, version)? == inputs,
        "project or Manifest changed during resolution"
    );
    Ok(Some(Candidate { inputs, bytes }))
}
