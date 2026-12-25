use super::{environment::ProjectSet, install, runtime::Runtime};
use anyhow::{Context, Result};
use bridge::{Bridge, Scope};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

mod bridge;

pub(super) fn check(runtime: &Runtime, directory: &Path, jobs: Option<u32>) -> Result<()> {
    let projects = ProjectSet::read(directory)?;
    let lock = projects
        .state(&runtime.version, None)
        .and_then(|state| state.require_current())
        .and_then(|project| project.validate(&runtime.version, &runtime.stdlibs))
        .context("precompile requires a current Manifest, run `rgv sync` first")?;

    let mut required = BTreeSet::new();
    let (id, deps) = projects.precompile_roots(directory);
    let mut pending: Vec<_> = deps.values().copied().chain(id).collect();
    while let Some(id) = pending.pop() {
        if let Some(package) = lock.packages.get(&id)
            && required.insert(id)
        {
            pending.extend(package.deps.values().copied());
        }
    }
    let offline = super::enabled("JULIA_PKG_OFFLINE");
    let (depots, roots) = install::verify_installed(runtime, directory, &lock, &required, offline)?;
    Bridge {
        runtime,
        jobs,
        offline,
    }
    .check(&Scope {
        project: directory,
        manifest: &lock.manifest,
        depots: &depots,
        roots: &roots,
        targets: &BTreeMap::new(),
    })
}
