use super::*;
use rustix::fs::{RenameFlags, renameat_with};
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

type Identity = (u64, u64);

fn identity(meta: &Metadata) -> Identity {
    (meta.dev(), meta.ino())
}

#[derive(Serialize, Deserialize, PartialEq)]
struct Image {
    inode: Identity,
    digest: [u8; 32],
    mode: u32,
}

impl Image {
    fn from_snapshot(snapshot: &Snapshot) -> Self {
        Self {
            inode: snapshot.identity,
            digest: Sha256::digest(&snapshot.bytes).into(),
            mode: snapshot.mode,
        }
    }

    fn stage(&self, dir: &File) -> PathBuf {
        let (dev, ino) = self.inode;
        descriptor(dir).join(format!(".rgv-edit-{dev}-{ino}.tmp"))
    }

    fn staged(file: &File, bytes: &[u8]) -> Result<Self> {
        let meta = file.metadata()?;
        Ok(Self {
            inode: identity(&meta),
            digest: Sha256::digest(bytes).into(),
            mode: meta.mode() & 0o777,
        })
    }

    fn at(path: &Path) -> Result<Option<Self>> {
        Ok(read(path)?.as_ref().map(Self::from_snapshot))
    }

    fn replace(&self, stage: &Path, dest: &Path, prior: Option<&Image>) -> Result<()> {
        ensure!(
            Self::at(stage)?.as_ref() == Some(self),
            "staged file changed"
        );
        if let Some(old) = prior {
            let swap = || renameat_with(CWD, stage, CWD, dest, RenameFlags::EXCHANGE);
            swap()?;
            // A writer outside RGV can replace the target after our last check.
            if !matches!(Self::at(stage), Ok(Some(image)) if image == *old) {
                ensure!(
                    Self::at(dest)?.as_ref() == Some(self),
                    "both files changed during exchange"
                );
                swap()?;
                anyhow::bail!("{} changed during exchange", dest.display());
            }
        } else {
            renameat_with(CWD, stage, CWD, dest, RenameFlags::NOREPLACE)?;
        }
        Ok(())
    }
}

fn read(path: &Path) -> Result<Option<Snapshot>> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = match open(path, flags, Mode::empty()) {
        Ok(fd) => File::from(fd),
        Err(Errno::NOENT) => return Ok(None),
        Err(error) => return Err(error).with_context(|| path.display().to_string()),
    };
    ensure!(
        file.metadata()?.nlink() == 1,
        "refusing linked file {}",
        path.display()
    );
    Snapshot::read(file).map(Some)
}

fn temporary(dir: &File, mode: u32, bytes: &[u8]) -> Result<File> {
    let flags = OFlags::TMPFILE | OFlags::RDWR | OFlags::CLOEXEC;
    let mut file = File::from(openat(dir, ".", flags, Mode::from_raw_mode(0o600))?);
    file.set_permissions(fs::Permissions::from_mode(mode))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(file)
}

fn journal(dir: &Path, parent: &File) -> Result<PathBuf> {
    let root = environment::workspace_root(dir)?;
    let (dev, ino) = identity(&root.metadata()?);
    Ok(descriptor(parent).join(format!(".rgv-edit-{dev}-{ino}.json")))
}

pub(super) fn check_pending(dir: &Path, parent: &File) -> Result<()> {
    ensure!(
        read(&journal(dir, parent)?)?.is_none(),
        "interrupted dependency edit, retry add or remove first"
    );
    Ok(())
}

// The journal holds no paths. Recovery resolves both targets from the current
// workspace and the original Julia version before touching either file.
#[derive(Serialize, Deserialize)]
struct Journal {
    version: String,
    member: Identity,
    target: [u8; 32],
    project: Image,
    old_project: Image,
    manifest: Image,
    old_manifest: Option<Image>,
}

impl Journal {
    fn finish(
        &self,
        project: &Path,
        manifest: &Path,
        member: &File,
        parent: &File,
        record: &Path,
        marker: &Image,
    ) -> Result<()> {
        let candidate = self.project.stage(member);
        let backup = self.manifest.stage(parent);
        let installed = Image::at(manifest)?;
        let staged = Image::at(&candidate)?;
        if installed.as_ref() == Some(&self.manifest) {
            if staged.as_ref() == Some(&self.project)
                || Image::at(project)?.as_ref() == Some(&self.old_project)
            {
                if let Some(old) = &self.old_manifest {
                    old.replace(&backup, manifest, Some(&self.manifest))?;
                } else {
                    fs::remove_file(manifest)?;
                }
                parent.sync_all()?;
            } else {
                ensure!(
                    Image::at(project)?.as_ref() == Some(&self.project),
                    "project changed during recovery"
                );
            }
        } else {
            ensure!(
                installed == self.old_manifest
                    || Image::at(&backup)?.as_ref() == Some(&self.manifest),
                "Manifest changed during recovery"
            );
        }
        if staged.as_ref() == Some(&self.project) || staged.as_ref() == Some(&self.old_project) {
            fs::remove_file(candidate)?;
            member.sync_all()?;
        }
        if let Some(image) = Image::at(&backup)?
            && (image == self.manifest || Some(&image) == self.old_manifest.as_ref())
        {
            fs::remove_file(backup)?;
        }
        parent.sync_all()?;
        ensure!(
            Image::at(record)?.as_ref() == Some(marker),
            "edit journal changed"
        );
        fs::remove_file(record)?;
        parent.sync_all()?;
        Ok(())
    }
}

pub(in crate::resolver::manifest) fn recover_pair(dir: &Path, version: &Release) -> Result<()> {
    let target = environment::write_destination(dir, version)?;
    let parent = File::open(target.parent().context("missing Manifest parent")?)?;
    parent.lock()?;
    let record = journal(dir, &parent)?;
    let Some(snapshot) = read(&record)? else {
        return Ok(());
    };
    let edit: Journal = serde_json::from_slice(&snapshot.bytes).context("invalid edit journal")?;
    let path = environment::write_destination(dir, &Release::parse(&edit.version)?)?;
    let name = path.file_name().context("missing Manifest name")?;
    ensure!(
        identity(&path.parent().unwrap().metadata()?) == identity(&parent.metadata()?)
            && edit.target == <[u8; 32]>::from(Sha256::digest(name.as_encoded_bytes())),
        "selected Manifest changed since the interrupted edit"
    );
    for path in environment::workspace_dirs(dir)? {
        let member = File::open(&path)?;
        if identity(&member.metadata()?) == edit.member {
            let project = environment::project_file(&descriptor(&member))
                .context("missing edited project")?;
            return edit.finish(
                &project,
                &descriptor(&parent).join(name),
                &member,
                &parent,
                &record,
                &Image::from_snapshot(&snapshot),
            );
        }
    }
    anyhow::bail!("workspace no longer contains the edited project")
}

impl Candidate {
    pub(in crate::resolver::manifest) fn publish_pair(
        &self,
        dir: &Path,
        version: &Release,
        project: &Path,
        before: &[u8],
        after: &[u8],
        checkpoint: impl Fn(&str) -> Result<()>,
    ) -> Result<()> {
        let old = self
            .inputs
            .projects
            .get(project)
            .context("unknown project")?;
        ensure!(old.bytes == before, "project changed before solve");
        let target = &self.inputs.destination;
        let name = target.file_name().context("missing Manifest name")?;
        let project_name = project.file_name().context("missing project name")?;
        checkpoint("prepared")?;
        let directory = target.parent().context("missing Manifest parent")?;
        let parent = File::open(directory)?;
        parent.lock()?;
        ensure!(
            identity(&parent.metadata()?) == self.inputs.parent,
            "Manifest directory changed"
        );
        check_pending(dir, &parent)?;
        self.inputs.recheck(dir, version)?;
        let member = File::open(project.parent().context("missing project parent")?)?;
        let project = descriptor(&member).join(project_name);
        ensure!(read(&project)?.as_ref() == Some(old), "project changed");
        if before == after && self.inputs.original_bytes() == Some(&self.bytes) {
            return Ok(());
        }

        let manifest = descriptor(&parent).join(name);
        let replacement = temporary(&member, old.mode, after)?;
        let lock = self.stage(&parent, &checkpoint)?;
        lock.sync_all()?;
        let edit = Journal {
            version: version.to_string(),
            member: identity(&member.metadata()?),
            target: Sha256::digest(name.as_encoded_bytes()).into(),
            project: Image::staged(&replacement, after)?,
            old_project: Image::from_snapshot(old),
            manifest: Image::staged(&lock, &self.bytes)?,
            old_manifest: self.inputs.original.as_ref().map(Image::from_snapshot),
        };
        let record = journal(dir, &parent)?;
        let bytes = serde_json::to_vec(&edit)?;
        let marker = temporary(&parent, 0o600, &bytes)?;
        let marker_image = Image::staged(&marker, &bytes)?;
        link_file(&marker, &parent, record.file_name().unwrap())?;
        let candidate = edit.project.stage(&member);
        let backup = edit.manifest.stage(&parent);
        let commit = || -> Result<()> {
            parent.sync_all()?;
            link_file(&replacement, &member, candidate.file_name().unwrap())?;
            link_file(&lock, &parent, backup.file_name().unwrap())?;
            member.sync_all()?;
            parent.sync_all()?;
            checkpoint("staged")?;
            self.inputs.recheck(dir, version)?;
            ensure!(
                Image::at(&record)?.as_ref() == Some(&marker_image),
                "edit journal changed"
            );
            checkpoint("swap_manifest")?;
            edit.manifest
                .replace(&backup, &manifest, edit.old_manifest.as_ref())?;
            parent.sync_all()?;
            checkpoint("manifest")?;
            for (path, snapshot) in &self.inputs.projects {
                let root = path.parent().context("missing project parent")?;
                ensure!(
                    environment::project_file(root).as_ref() == Some(path)
                        && Snapshot::read(File::open(path)?)? == *snapshot,
                    "project changed during publication"
                );
            }
            ensure!(
                identity(&directory.metadata()?) == self.inputs.parent
                    && environment::write_destination(dir, version)? == *target
                    && Image::at(&manifest)?.as_ref() == Some(&edit.manifest)
                    && read(&project)?.as_ref() == Some(old),
                "project or Manifest changed during publication"
            );
            // The project exchange commits the pair. Recovery can distinguish
            // both sides of that operation by the staged project's inode.
            checkpoint("swap_project")?;
            edit.project
                .replace(&candidate, &project, Some(&edit.old_project))?;
            member.sync_all()?;
            checkpoint("committed")
        };
        let result = commit();
        edit.finish(
            &project,
            &manifest,
            &member,
            &parent,
            &record,
            &marker_image,
        )?;
        result
    }
}
