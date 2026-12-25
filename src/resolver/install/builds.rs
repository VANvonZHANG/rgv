use super::{Installation, LockedEnvironment, Source, slug, verify};
use crate::resolver::{environment, runtime::Runtime};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::OsStr,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};
use uuid::Uuid;

mod reuse;
use reuse::{Receipt, fingerprint};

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

pub(in crate::resolver) fn activate(
    command: &mut Command,
    project: &Path,
    runtime: &Runtime,
) -> Result<()> {
    let Some(depot) = runtime.depots.first() else {
        return Ok(());
    };
    if !depot.join("rgv/builds").is_dir() {
        return Ok(());
    }
    let Ok(locked) = environment::locked::read_for(project, &runtime.version) else {
        return Ok(());
    };
    let directory = build_directory(depot, &locked.manifest)?;
    if let Some(private) = current_depot(&directory)? {
        ensure!(
            private.is_dir(),
            "missing build directory, repeat the locked restore"
        );
        let paths = std::iter::once(&private).chain(&runtime.depots);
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

fn scripts(installed: &Installation) -> Result<BTreeSet<Uuid>> {
    let mut scripts = BTreeSet::new();
    for (&uuid, root) in &installed.roots {
        if root.join("deps/build.jl").try_exists()? {
            scripts.insert(uuid);
        }
    }
    Ok(scripts)
}

pub(super) fn validate(
    runtime: &Runtime,
    lock: &LockedEnvironment,
    installed: &mut Installation,
    offline: bool,
) -> Result<Vec<PathBuf>> {
    let mut depots = runtime.depots.clone();
    let scripts = scripts(installed)?;
    if scripts.is_empty() {
        return Ok(depots);
    }
    let names = scripts
        .iter()
        .map(|uuid| lock.packages[uuid].name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let check = || -> Result<Option<PathBuf>> {
        let depot = depots.first().context("missing Julia depot")?;
        let dir = build_directory(depot, &lock.manifest)?;
        let receipt: Receipt = serde_json::from_slice(
            &fs::read(dir.join("complete")).context("missing build record")?,
        )?;
        let private = if scripts
            .iter()
            .any(|id| matches!(lock.packages[id].source, Source::Tree { .. }))
        {
            current_depot(&dir)?
        } else {
            None
        };
        let selected = fingerprint(runtime, lock, installed, private.as_deref(), offline)?;
        for (uuid, digest) in selected.packages {
            ensure!(
                receipt.packages.get(&uuid) == Some(&digest),
                "stale build record for {}",
                lock.packages[&uuid].name
            );
        }
        Ok(private)
    };
    if let Some(private) = check().with_context(|| {
        format!(
            "cannot verify trusted build for {names}. Run rgv sync --locked --allow-build-scripts"
        )
    })? {
        for id in scripts {
            let package = &lock.packages[&id];
            if let Source::Tree { tree, .. } = package.source {
                installed.roots.insert(
                    id,
                    private
                        .join("packages")
                        .join(&package.name)
                        .join(slug(id, tree)),
                );
            }
        }
        depots.insert(0, private);
    }
    Ok(depots)
}

pub(in crate::resolver) fn run(
    runtime: &Runtime,
    lock: &LockedEnvironment,
    installed: &Installation,
    offline: bool,
) -> Result<()> {
    let roots = &installed.roots;
    let scripts = scripts(installed)?;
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
            && serde_json::from_slice::<Receipt>(&fs::read(&receipt)?)
                .ok()
                .as_ref()
                == Some(&key)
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
    let key = fingerprint(runtime, lock, installed, private.as_deref(), offline)
        .context("cannot verify build outputs")?;
    let ready = tempfile::NamedTempFile::new_in(&dir)?;
    serde_json::to_writer(&ready, &key)?;
    ready.persist(receipt)?;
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
