use anyhow::{Context, Result, ensure};
use gix_hash::{Kind::Sha1, ObjectId};
use gix_object::{
    Kind, Tree, WriteTo,
    tree::{Entry, EntryKind},
};
use rattler::install::{AppleCodeSignBehavior, ExternalSymlinkPolicy, link_file};
use rattler_conda_types::{
    Subdir,
    package::{PathType, PathsEntry},
    prefix::Prefix,
};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::{fs, io};

#[derive(Debug)]
pub(in crate::resolver) struct VerifiedTree {
    path: PathBuf,
    id: ObjectId,
}

pub(in crate::resolver) fn verify(path: &Path, expected: ObjectId) -> Result<VerifiedTree> {
    ensure!(
        path.symlink_metadata()?.is_dir(),
        "expected a directory at {}",
        path.display()
    );
    let path = path.canonicalize()?;
    let id = tree_id(&path, &path)?;
    ensure!(
        id == expected,
        "tree mismatch at {}: expected {expected}, got {id}",
        path.display()
    );
    Ok(VerifiedTree { path, id })
}

pub(in crate::resolver) fn tree_id(root: &Path, directory: &Path) -> Result<ObjectId> {
    snapshot(root, directory, None)
}

pub(super) fn local_build_id(root: &Path, depots: &[PathBuf]) -> Result<ObjectId> {
    snapshot(root, root, Some(depots))
}

fn snapshot(root: &Path, directory: &Path, local_depots: Option<&[PathBuf]>) -> Result<ObjectId> {
    let mut entries = Vec::new();
    for child in fs::read_dir(directory)? {
        let child = child?;
        let name = child.file_name();
        let path = child.path();
        if let Some(depots) = local_depots
            && (name == ".git" || depots.contains(&path))
        {
            continue;
        }
        ensure!(
            name != ".git",
            "unexpected Git metadata at {}",
            path.display()
        );
        let meta = child.metadata()?;
        let (mode, oid) = if meta.is_dir() {
            let id = snapshot(root, &path, local_depots)?;
            if id.is_empty_tree() {
                continue;
            }
            (EntryKind::Tree, id)
        } else if meta.is_symlink() {
            let target = path.read_link()?;
            ensure!(
                target.is_relative(),
                "absolute symlink at {}",
                path.display()
            );
            // A preceding symlink can change which directory ".." reaches.
            let mut resolved = directory.to_owned();
            for part in target.components() {
                resolved.push(part);
                if part == Component::ParentDir {
                    ensure!(
                        resolved.canonicalize()?.starts_with(root),
                        "symlink escapes tree at {}",
                        path.display()
                    );
                }
            }
            let id =
                gix_object::compute_hash(Sha1, Kind::Blob, target.as_os_str().as_encoded_bytes())?;
            (EntryKind::Link, id)
        } else {
            ensure!(
                meta.is_file(),
                "unsupported file type at {}",
                path.display()
            );
            let mode = if meta.permissions().mode() & 0o100 != 0 {
                EntryKind::BlobExecutable
            } else {
                EntryKind::Blob
            };
            let mut blob = gix_hash::io::Write::new(io::sink(), Sha1);
            blob.hash
                .update(&gix_object::encode::loose_header(Kind::Blob, meta.len()));
            io::copy(&mut fs::File::open(path)?, &mut blob)?;
            (mode, blob.hash.try_finalize()?)
        };
        entries.push(Entry {
            filename: name.as_encoded_bytes().into(),
            mode: mode.into(),
            oid,
        });
    }
    entries.sort();
    let mut bytes = Vec::new();
    Tree { entries }.write_to(&mut bytes)?;
    Ok(gix_object::compute_hash(Sha1, Kind::Tree, &bytes)?)
}

impl VerifiedTree {
    pub(super) fn into_path(self) -> PathBuf {
        self.path
    }

    pub(super) fn rename(mut self, destination: &Path) -> Result<Self> {
        fs::rename(&self.path, destination)?;
        self.path = destination.to_owned();
        Ok(self)
    }

    pub(in crate::resolver) fn publish(&self, destination: &Path) -> Result<()> {
        let parent = destination.parent().context("missing tree parent")?;
        let temp = tempfile::tempdir_in(parent)?;
        let stage = Prefix::create(temp.path())?;
        self.link_into(&stage, Path::new(""))?;
        let payload = stage.join("payload");
        verify(&payload, self.id)?.rename(destination)?;
        Ok(())
    }

    fn link_into(&self, stage: &Prefix, relative: &Path) -> Result<()> {
        fs::create_dir(stage.join("payload").join(relative))?;
        for child in fs::read_dir(self.path.join(relative))? {
            let child = child?;
            let path = relative.join(child.file_name());
            let kind = child.file_type()?;
            if kind.is_dir() {
                self.link_into(stage, &path)?;
                continue;
            }
            ensure!(
                kind.is_file() || kind.is_symlink(),
                "unsupported file type at {}",
                path.display()
            );
            let entry = PathsEntry {
                relative_path: path.clone(),
                path_type: if kind.is_symlink() {
                    PathType::SoftLink
                } else {
                    PathType::HardLink
                },
                no_link: false,
                prefix_placeholder: None,
                sha256: None,
                size_in_bytes: None,
            };
            link_file(
                &entry,
                Path::new("payload").join(&path),
                &self.path,
                stage,
                stage.path().to_str().context("non-UTF-8 install prefix")?,
                true,
                false, // A hard link would let depot edits change the verified cache.
                true,
                Subdir::Linux64,
                AppleCodeSignBehavior::DoNothing,
                filetime::FileTime::now(),
                ExternalSymlinkPolicy::Deny,
            )?
            .with_context(|| format!("Rattler skipped {}", path.display()))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn rechecks_staged_content_before_rename() -> Result<()> {
        let source = tempfile::tempdir()?;
        let depot = tempfile::tempdir()?;
        let file = source.path().join("demo");
        let installed = depot.path().join("installed");
        fs::write(&file, "hello")?;
        let id = "ddccd70281ecf5670bd25fab7ea0f2d790832f42".parse()?;
        let tree = verify(source.path(), id)?;

        fs::write(&file, "changed")?;
        assert!(tree.publish(&installed).is_err());
        assert!(!installed.try_exists()?);
        fs::write(&file, "hello")?;
        tree.publish(&installed)?;
        fs::write(&file, "changed again")?;
        assert_eq!(fs::read(installed.join("demo"))?, b"hello");
        Ok(())
    }

    #[test]
    fn rejects_indirect_symlink_escape() -> Result<()> {
        let tree = tempfile::tempdir()?;
        symlink(".", tree.path().join("here"))?;
        symlink("here/../outside", tree.path().join("escape"))?;
        let err = verify(tree.path(), Sha1.empty_tree()).unwrap_err();
        assert!(err.to_string().contains("escapes tree"), "{err}");
        Ok(())
    }

    #[test]
    fn rejects_symlink_roots_and_untracked_git_metadata() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("tree");
        let alias = dir.path().join("alias");
        fs::create_dir(&root)?;
        symlink(&root, &alias)?;
        verify(&root, Sha1.empty_tree())?;
        assert!(verify(&alias, Sha1.empty_tree()).is_err());
        fs::create_dir(root.join(".git"))?;
        assert!(verify(&root, Sha1.empty_tree()).is_err());
        Ok(())
    }
}
