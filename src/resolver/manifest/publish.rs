use super::{Candidate, Release, environment};
use anyhow::{Context, Result, ensure};
use rustix::fs::{AtFlags, CWD, Mode, OFlags, linkat, open, openat};
use rustix::io::Errno;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, File, Metadata};
use std::io::{Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

mod pair;
pub(super) use pair::recover_pair;

#[derive(Debug, PartialEq)]
struct Snapshot {
    identity: (u64, u64),
    changed: (i64, i64),
    mode: u32,
    bytes: Vec<u8>,
}

impl Snapshot {
    fn read(mut file: File) -> Result<Self> {
        let meta = file.metadata()?;
        ensure!(meta.is_file(), "expected a regular file");
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(Self {
            identity: (meta.dev(), meta.ino()),
            changed: (meta.ctime(), meta.ctime_nsec()),
            mode: meta.mode() & 0o777,
            bytes,
        })
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Inputs {
    projects: BTreeMap<PathBuf, Snapshot>,
    pub(super) destination: PathBuf,
    parent: (u64, u64),
    original: Option<Snapshot>,
    change: Option<environment::SourceChange>,
}

impl Inputs {
    pub(super) fn read(dir: &Path, version: &Release) -> Result<Self> {
        Self::with_change(dir, version, None)
    }

    pub(super) fn with_change(
        dir: &Path,
        version: &Release,
        change: Option<&environment::SourceChange>,
    ) -> Result<Self> {
        let destination = environment::write_destination(dir, version)?;
        let parent = fs::metadata(destination.parent().context("no Manifest parent")?)?;
        let mut projects = BTreeMap::new();
        for dir in environment::project_dirs(dir, change)? {
            if matches!(
                destination.file_name().and_then(OsStr::to_str),
                Some("Project.toml" | "JuliaProject.toml")
            ) {
                let project_dir = fs::metadata(&dir)?;
                ensure!(
                    parent.dev() != project_dir.dev() || parent.ino() != project_dir.ino(),
                    "Manifest would overwrite or shadow the project at {}",
                    dir.display()
                );
            }
            let project = environment::project_file(&dir).context("missing Julia project")?;
            let snapshot = Snapshot::read(File::open(&project)?)?;
            projects.insert(project, snapshot);
        }
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let original = match open(&destination, flags, Mode::empty()) {
            Ok(fd) => {
                let file = File::from(fd);
                ensure!(file.metadata()?.nlink() == 1, "refusing linked Manifest");
                let old = Snapshot::read(file)?;
                ensure!(
                    projects.values().all(|p| p.identity != old.identity),
                    "Manifest would overwrite the project"
                );
                Some(old)
            }
            Err(Errno::NOENT) => None,
            Err(err) => return Err(err).with_context(|| destination.display().to_string()),
        };
        Ok(Self {
            projects,
            destination,
            parent: (parent.dev(), parent.ino()),
            original,
            change: change.cloned(),
        })
    }

    pub(super) fn project_bytes(&self, path: &Path) -> Result<&[u8]> {
        Ok(&self
            .projects
            .get(path)
            .context("project changed before edit")?
            .bytes)
    }

    pub(super) fn original_bytes(&self) -> Option<&[u8]> {
        self.original.as_ref().map(|file| file.bytes.as_slice())
    }

    pub(super) fn recheck(&self, dir: &Path, version: &Release) -> Result<()> {
        let now = Self::with_change(dir, version, self.change.as_ref())
            .context("project or Manifest changed")?;
        ensure!(
            *self == now,
            "project or Manifest changed before publication"
        );
        Ok(())
    }
}

fn descriptor(file: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

// A killed writer can leave a link between linkat and rename. Bind it to both
// the destination and its own inode so recovery leaves unrelated files alone.
fn stage_name(target: &OsStr, meta: &Metadata) -> String {
    let mut hash = Sha256::new();
    hash.update(meta.dev().to_le_bytes());
    hash.update(meta.ino().to_le_bytes());
    hash.update(target.as_encoded_bytes());
    format!(".rgv-manifest-{:x}.tmp", hash.finalize())
}

fn owned_stage(path: &Path, target: &OsStr) -> Result<bool> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    Ok(meta.is_file()
        && meta.nlink() == 1
        && path.file_name() == Some(OsStr::new(&stage_name(target, &meta))))
}

fn recover(parent: &Path, target: &OsStr) -> Result<()> {
    for item in fs::read_dir(parent)? {
        let item = item?;
        let name = item.file_name();
        if name == target || !name.as_encoded_bytes().starts_with(b".rgv-manifest-") {
            continue;
        }
        if owned_stage(&item.path(), target)? {
            fs::remove_file(item.path())?;
        }
    }
    Ok(())
}

impl Candidate {
    pub(super) fn publish(
        &self,
        dir: &Path,
        version: &Release,
        checkpoint: impl Fn(&str) -> Result<()>,
    ) -> Result<()> {
        let target = &self.inputs.destination;
        let name = target.file_name().context("missing Manifest name")?;
        checkpoint("prepared")?;
        // The directory lock survives replacement of the Manifest inode.
        let directory = File::open(target.parent().context("missing Manifest parent")?)?;
        directory.lock()?;
        let meta = directory.metadata()?;
        ensure!(
            (meta.dev(), meta.ino()) == self.inputs.parent,
            "Manifest directory changed"
        );
        pair::check_pending(dir, &directory)?;
        self.inputs.recheck(dir, version)?;
        let parent = descriptor(&directory);
        recover(&parent, name)?;

        let mut file = self.stage(&directory, &checkpoint)?;
        let stage = if self.inputs.original.is_some() {
            let stage = stage_name(name, &file.metadata()?);
            link_file(&file, &directory, OsStr::new(&stage))?;
            Some(parent.join(stage))
        } else {
            None
        };
        let mut commit = || -> Result<()> {
            checkpoint("staged")?;
            file.sync_all()?;
            checkpoint("replace")?;
            self.inputs.recheck(dir, version)?;
            environment::locked::read_state(dir, version, Some(&self.bytes))?.require_current()?;
            file.rewind()?;
            let mut stored = Vec::new();
            file.read_to_end(&mut stored)?;
            ensure!(stored == self.bytes, "staged Manifest changed");
            if let Some(path) = &stage {
                ensure!(owned_stage(path, name)?, "staged Manifest changed identity");
                fs::rename(path, parent.join(name))?;
            } else {
                link_file(&file, &directory, name)?;
            }
            Ok(())
        };
        if let Err(error) = commit() {
            if let Some(path) = &stage
                && owned_stage(path, name)?
            {
                fs::remove_file(path)?;
            }
            return Err(error);
        }
        directory
            .sync_all()
            .context("Manifest published but directory sync failed")?;
        Ok(())
    }

    fn stage(&self, directory: &File, checkpoint: impl Fn(&str) -> Result<()>) -> Result<File> {
        let flags = OFlags::TMPFILE | OFlags::RDWR | OFlags::CLOEXEC;
        let mut file = File::from(
            openat(directory, ".", flags, Mode::from_raw_mode(0o644))
                .context("stage Manifest on destination filesystem with O_TMPFILE")?,
        );
        if let Some(old) = &self.inputs.original {
            file.set_permissions(fs::Permissions::from_mode(old.mode))?;
        }
        let (first, rest) = self.bytes.split_at(self.bytes.len() / 2);
        file.write_all(first)?;
        checkpoint("write")?;
        file.write_all(rest)?;
        Ok(file)
    }
}

fn link_file(file: &File, directory: &File, name: &OsStr) -> Result<()> {
    linkat(
        CWD,
        descriptor(file),
        directory,
        name,
        AtFlags::SYMLINK_FOLLOW,
    )?;
    Ok(())
}
