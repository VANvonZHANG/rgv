use super::{File, Kind, Record};
use anyhow::{Context, Result, ensure};
use rattler_conda_types::PrefixRecord;
use rattler_conda_types::prefix_record::{PathType, PathsEntry};
use rattler_digest::{Sha256, compute_file_digest, parse_digest_from_hex};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path};

pub(super) fn verify(prefix: &Path, record: &Record) -> Result<()> {
    let meta = prefix.join("conda-meta");
    ensure!(
        meta.symlink_metadata()?.is_dir(),
        "expected a real conda-meta directory"
    );
    let files: BTreeMap<_, _> = record
        .files
        .iter()
        .map(|file| (Path::new(&file.path), file))
        .collect();
    let mut packages = BTreeSet::new();
    let mut listed = BTreeSet::new();
    let mut checked = BTreeSet::new();
    for item in fs::read_dir(meta)? {
        let item = item?;
        let path = item.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        ensure!(
            item.file_type()?.is_file(),
            "expected regular file {}",
            path.display()
        );
        let installed: PrefixRecord = serde_json::from_slice(&fs::read(&path)?)
            .with_context(|| format!("read {}", path.display()))?;
        let repo = &installed.repodata_record;
        let package = &repo.package_record;
        let name = package.name.as_normalized();
        if record.packages.iter().any(|p| p.name == name) {
            ensure!(
                packages.insert(name.to_owned()),
                "duplicate installed {name} build"
            );
            record
                .check_package(package, repo.url.as_str())
                .with_context(|| format!("installed {name}"))?;
            ensure!(
                item.file_name().to_str() == Some(&installed.file_name())
                    && repo.identifier.to_string()
                        == format!("{name}-{}-{}.conda", package.version, package.build)
                    && repo.channel.as_deref() == Some(&format!("{}/", record.channel))
                    && package.arch.as_ref() == Some(&record.target.arch)
                    && package.platform.as_ref() == Some(&record.target.os)
                    && package
                        .build
                        .as_str()
                        .ends_with(&format!("_{}", package.build_number)),
                "unexpected filename, channel, target or build number in {}",
                path.display()
            );
        }
        ensure!(
            installed.paths_data.paths_version == 1,
            "unsupported paths_data for {name}"
        );
        for relative in &installed.files {
            check_relative(relative)?;
            if let Some(file) = files.get(relative.as_path()) {
                ensure!(
                    file.owner == name && listed.insert(&file.path),
                    "duplicate or unexpected owner {name} for {} in files",
                    file.path
                );
            }
        }
        for entry in &installed.paths_data.paths {
            check_relative(&entry.relative_path)?;
            if let Some(original) = &entry.original_path {
                check_relative(original)?;
                ensure!(
                    !files.contains_key(original.as_path()),
                    "clobbered {} in {name}",
                    original.display()
                );
            }
            if let Some(file) = files.get(entry.relative_path.as_path()) {
                ensure!(
                    file.owner == name && checked.insert(&file.path),
                    "duplicate or unexpected owner {name} for {} in paths_data",
                    file.path
                );
                verify_file(prefix, file, entry)
                    .with_context(|| format!("verify {name} {}", file.path))?;
            }
        }
    }
    for package in &record.packages {
        ensure!(
            packages.contains(&package.name),
            "missing installed {} build",
            package.name
        );
    }
    for file in &record.files {
        ensure!(
            listed.contains(&file.path) && checked.contains(&file.path),
            "incomplete ownership of {} by {}",
            file.path,
            file.owner
        );
    }
    Ok(())
}

fn check_relative(path: &Path) -> Result<()> {
    ensure!(
        path.components()
            .all(|part| matches!(part, Component::Normal(_))),
        "invalid installed path {}",
        path.display()
    );
    Ok(())
}

fn verify_file(prefix: &Path, file: &File, entry: &PathsEntry) -> Result<()> {
    ensure!(
        entry.original_path.is_none()
            && entry.file_mode.is_none()
            && entry.prefix_placeholder.is_none()
            && entry.sha256_in_prefix.is_none(),
        "unsupported prefix rewriting or clobbered path"
    );
    let digest = parse_digest_from_hex::<Sha256>(&file.sha256).context("invalid file digest")?;
    ensure!(
        entry.sha256 == Some(digest),
        "installed metadata SHA-256 mismatch"
    );
    let path = prefix.join(&file.path);
    let parent = path.parent().context("missing parent directory")?;
    ensure!(parent.canonicalize()? == parent, "linked parent directory");
    let metadata = path.symlink_metadata()?;
    if let Some(target) = &file.target {
        ensure!(
            entry.path_type == PathType::SoftLink
                && metadata.is_symlink()
                && path.read_link()?.as_os_str() == target.as_str(),
            "expected symbolic link to {target}"
        );
        return Ok(());
    }
    ensure!(
        entry.path_type == PathType::HardLink && metadata.is_file(),
        "expected regular file"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            metadata.permissions().mode() & 0o6002 == 0,
            "unsafe file permissions"
        );
        if file.kind == Kind::Executable {
            rustix::fs::access(&path, rustix::fs::Access::EXEC_OK)
                .context("cannot execute file")?;
        }
    }
    ensure!(
        compute_file_digest::<Sha256>(&path)? == digest,
        "installed file SHA-256 mismatch"
    );
    ensure!(
        entry.size_in_bytes == Some(metadata.len()),
        "installed file size mismatch"
    );
    Ok(())
}
