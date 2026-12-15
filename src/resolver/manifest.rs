use super::environment::{self, locked};
use super::registry::Registry;
use super::versions::Release;
use super::{SolveGraph, Source};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::collections::BTreeMap;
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
    entryfile: Option<String>,
    #[serde(default)]
    weakdeps: BTreeMap<String, Uuid>,
    #[serde(default)]
    extensions: BTreeMap<String, toml::Value>,
}

fn entryfiles(
    graph: &SolveGraph,
    registry: &Registry,
    mut source: impl FnMut(Uuid, &str) -> Result<PathBuf>,
) -> Result<BTreeMap<String, String>> {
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
        let project: PackageProject = environment::read_toml(&path)?;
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
        ensure!(
            project.weakdeps.is_empty()
                && project.extensions.is_empty()
                && package.dependencies.weak.is_empty(),
            "{name} needs weak dependency metadata"
        );
        if let Some(entry) = project.path.or(project.entryfile) {
            entries.insert(id.clone(), entry);
        }
    }
    Ok(entries)
}

fn generate(
    dir: &Path,
    version: &Release,
    registry: Registry,
    source: impl FnMut(Uuid, &str) -> Result<PathBuf>,
) -> Result<Candidate> {
    ensure!(
        matches!(version.core, [1, 13, _]),
        "Manifest 2.1 generation requires Julia 1.13"
    );
    let inputs = Inputs::read(dir, version)?;
    ensure!(inputs.original.is_none(), "expected an unlocked project");
    let task = environment::load(dir, version, registry, None, None)?;
    let graph = task.solve_resolvo().map_err(anyhow::Error::msg)?;
    let registry = task.registry.borrow();
    let hash = locked::hash_for(dir)?;
    let entries = entryfiles(&graph, &registry, source)?;
    let bytes = render::render(&graph, &task.julia, &hash, &registry.header()?, &entries)?;
    locked::validate_bytes(dir, version, registry.builtins(), &bytes)?;
    ensure!(
        Inputs::read(dir, version)? == inputs,
        "project or Manifest changed during resolution"
    );
    Ok(Candidate { inputs, bytes })
}
