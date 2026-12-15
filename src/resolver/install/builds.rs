use super::{Installation, LockedEnvironment, Source, slug, verify};
use crate::resolver::{environment, runtime::Runtime};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env,
    ffi::OsStr,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};
use uuid::Uuid;

mod reuse;
use reuse::fingerprint;

fn make_writable(directory: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            make_writable(&entry.path())?;
        } else if kind.is_file() {
            let mut permissions = entry.metadata()?.permissions();
            if permissions.mode() & 0o200 == 0 {
                permissions.set_mode(permissions.mode() | 0o200);
                fs::set_permissions(entry.path(), permissions)?;
            }
        }
    }
    Ok(())
}

fn build_directory(depot: &Path, manifest: &Path) -> Result<PathBuf> {
    let mut key = Sha256::new();
    key.update(manifest.as_os_str().as_encoded_bytes());
    key.update([0]);
    key.update(fs::read(manifest)?);
    Ok(depot
        .join("rgv/builds")
        .join(format!("{:x}", key.finalize())))
}

pub(crate) fn activate(
    command: &mut Command,
    project: &Path,
    depots: Option<&OsStr>,
    channel: Option<&str>,
) -> Result<()> {
    let inherited = env::var_os("JULIA_DEPOT_PATH");
    let configured = depots.or(inherited.as_deref());
    let mut paths = configured
        .map(|p| env::split_paths(p).collect::<Vec<_>>())
        .unwrap_or_else(|| vec![PathBuf::new()]);
    if configured.is_some_and(OsStr::is_empty) {
        return Ok(());
    }
    if paths[0].as_os_str().is_empty() {
        paths.insert(
            0,
            env::home_dir()
                .context("missing home directory")?
                .join(".julia"),
        );
    }
    if let Ok(suffix) = paths[0].strip_prefix("~") {
        paths[0] = env::home_dir()
            .context("missing home directory")?
            .join(suffix);
    }
    if !paths[0].join("rgv/builds").is_dir() {
        return Ok(());
    }
    let Ok(runtime) = Runtime::read(project, command.get_program(), channel, depots) else {
        return Ok(());
    };
    let Ok(locked) = environment::locked::read_for(project, &runtime.version) else {
        return Ok(());
    };
    let directory = build_directory(&paths[0], &locked.manifest)?;
    if let Some(private) = current_depot(&directory)? {
        ensure!(
            private.is_dir(),
            "missing build directory, repeat the locked restore"
        );
        paths.insert(0, private);
        command.env("JULIA_DEPOT_PATH", env::join_paths(paths)?);
    }
    Ok(())
}

fn current_depot(directory: &Path) -> Result<Option<PathBuf>> {
    let current = directory.join("current");
    if !current.try_exists()? {
        return Ok(None);
    }
    let name = fs::read_to_string(current)?;
    ensure!(
        Path::new(&name).file_name() == Some(OsStr::new(&name)),
        "invalid build directory"
    );
    Ok(Some(directory.join(name)))
}

pub(in crate::resolver) fn run(
    runtime: &Runtime,
    lock: &LockedEnvironment,
    installed: &Installation,
    offline: bool,
) -> Result<()> {
    let roots = &installed.roots;
    let mut scripts = std::collections::BTreeSet::new();
    for (&uuid, root) in roots {
        if root.join("deps/build.jl").try_exists()? {
            scripts.insert(uuid);
        }
    }
    let order = lock.build_order(&scripts)?;
    if order.is_empty() {
        return Ok(());
    }
    let depot = runtime.depots.first().context("missing writable depot")?;
    let dir = build_directory(depot, &lock.manifest)?;
    let receipt = dir.join("complete");
    let _writer = super::lock_destination(&receipt)?;
    if receipt.try_exists()? {
        let previous = current_depot(&dir)?;
        if let Ok(key) = fingerprint(runtime, lock, installed, previous.as_deref(), offline)
            && fs::read_to_string(&receipt)? == key
        {
            return Ok(());
        }
        fs::remove_file(&receipt)?;
    }
    let mut depots = runtime.depots.clone();
    let mut packages = roots.clone();
    let mut generation = None;
    for &uuid in &order {
        let package = &lock.packages[&uuid];
        if let Source::Tree { tree, .. } = package.source {
            if generation.is_none() {
                let private = tempfile::tempdir_in(&dir)?;
                depots.insert(0, private.path().to_owned());
                generation = Some(private);
            }
            let parent = depots[0].join("packages").join(&package.name);
            fs::create_dir_all(&parent)?;
            let path = parent.join(slug(uuid, tree));
            verify(&roots[&uuid], tree)?.publish(&path)?;
            make_writable(&path)?;
            packages.insert(uuid, path);
        }
    }
    for uuid in order {
        let root = &packages[&uuid];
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
        build(
            runtime,
            uuid,
            &depots,
            project.path(),
            root,
            &script,
            offline,
        )
        .with_context(|| format!("build {name} ({uuid}) at {}", script.display()))?;
    }
    let private = generation.map(tempfile::TempDir::keep);
    if let Some(path) = &private {
        let mut pointer = tempfile::NamedTempFile::new_in(&dir)?;
        pointer.write_all(path.file_name().unwrap().as_encoded_bytes())?;
        pointer.persist(dir.join("current"))?;
    }
    if let Ok(key) = fingerprint(runtime, lock, installed, private.as_deref(), offline) {
        let mut ready = tempfile::NamedTempFile::new_in(&dir)?;
        ready.write_all(key.as_bytes())?;
        ready.persist(receipt)?;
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
    uuid: Uuid,
    depots: &[PathBuf],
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
    let mut command = Command::new(&runtime.binary);
    command
        .arg(arg)
        .env("JULIA_DEPOT_PATH", env::join_paths(depots)?)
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
        .arg(script);
    run_logged(
        &mut command,
        runtime.depots.first().context("missing writable depot")?,
        uuid,
    )
}

fn run_logged(command: &mut std::process::Command, depot: &Path, uuid: Uuid) -> anyhow::Result<()> {
    use std::io::{Read, Seek, SeekFrom};

    let directory = depot.join("logs/rgv/builds").join(uuid.to_string());
    std::fs::create_dir_all(&directory)?;
    let (mut log, path) = tempfile::Builder::new()
        .prefix("build-")
        .suffix(".log")
        .tempfile_in(directory)?
        .keep()?;
    let status = command
        .stdout(log.try_clone()?)
        .stderr(log.try_clone()?)
        .status()?;
    if !status.success() {
        const LIMIT: u64 = 8192;
        let start = log.metadata()?.len().saturating_sub(LIMIT);
        log.seek(SeekFrom::Start(start))?;
        let mut tail = Vec::new();
        log.take(LIMIT).read_to_end(&mut tail)?;
        return Err(anyhow::anyhow!(
            "Julia build failed, log at {}\n{}",
            path.display(),
            String::from_utf8_lossy(&tail).trim()
        ))
        .context(status);
    }
    Ok(())
}
