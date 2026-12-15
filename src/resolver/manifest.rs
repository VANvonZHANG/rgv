use super::environment::{self, locked};
use super::registry::Registry;
use super::versions::Release;
use anyhow::{Context, Result, ensure};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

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

fn generate(dir: &Path, version: &Release, registry: Registry) -> Result<Candidate> {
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
    let bytes = render::render(&graph, &task.julia, &hash, &registry.header()?)?;
    locked::validate_bytes(dir, version, registry.builtins(), &bytes)?;
    ensure!(
        Inputs::read(dir, version)? == inputs,
        "project or Manifest changed during resolution"
    );
    Ok(Candidate { inputs, bytes })
}
