use super::LockedEnvironment;
use crate::resolver::{environment, runtime::Runtime};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    env,
    path::{Path, PathBuf},
    process::Command,
};
use uuid::Uuid;

pub(in crate::resolver) fn run(
    runtime: &Runtime,
    lock: &LockedEnvironment,
    roots: &BTreeMap<Uuid, PathBuf>,
    offline: bool,
) -> Result<()> {
    let mut scripts = std::collections::BTreeSet::new();
    for (&uuid, root) in roots {
        if root.join("deps/build.jl").try_exists()? {
            scripts.insert(uuid);
        }
    }
    for uuid in lock.build_order(&scripts)? {
        let root = &roots[&uuid];
        let script = root.join("deps/build.jl");
        let name = &lock.packages[&uuid].name;
        let project = tempfile::tempdir()?;
        let inputs = BuildProject {
            manifest: &lock.manifest,
            deps: &lock.packages[&uuid].deps,
        };
        std::fs::write(
            project.path().join("Project.toml"),
            toml::to_string(&inputs)?,
        )?;
        build(runtime, project.path(), root, &script, offline)
            .with_context(|| format!("build {name} ({uuid}) at {}", script.display()))?;
    }
    Ok(())
}

#[derive(serde::Serialize)]
struct BuildProject<'a> {
    manifest: &'a Path,
    deps: &'a BTreeMap<String, Uuid>,
}

fn build(
    runtime: &Runtime,
    project: &Path,
    root: &Path,
    script: &Path,
    offline: bool,
) -> Result<()> {
    let metadata = environment::project_file(root).context("missing package project")?;
    let package: toml::Table = environment::read_toml(&metadata)?;
    ensure!(
        environment::project_file(&root.join("deps")).is_none()
            && package
                .get("targets")
                .and_then(|t| t.get("build"))
                .is_none(),
        "separate build projects and build targets require unsupported dependency resolution"
    );
    let mut arg = std::ffi::OsString::from("--project=");
    arg.push(project);
    let status = Command::new(&runtime.binary)
        .arg(arg)
        .env("JULIA_DEPOT_PATH", env::join_paths(&runtime.depots)?)
        .env("JULIA_LOAD_PATH", "@:@stdlib")
        .env("JULIA_PKG_OFFLINE", offline.to_string())
        .args([
            "--startup-file=no",
            "--history-file=no",
            "--compiled-modules=existing",
            "-e",
            "let script = abspath(pop!(ARGS)); cd(dirname(script)); include(script); end",
            "--",
        ])
        .arg(script)
        .status()?;
    ensure!(status.success(), "Julia build failed ({status})");
    Ok(())
}
