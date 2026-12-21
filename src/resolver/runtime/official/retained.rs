use super::{Archive, Release, TARGET, missing};
use anyhow::{Context, Result, ensure};
use rattler_digest::{HashingReader, Sha256};
use reqwest::Client;
use rustix::fs::{CWD, Mode, OFlags, RenameFlags, renameat_with};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

pub(super) fn directory(cache: &Path, version: &Release) -> PathBuf {
    cache
        .join("julia-archives-v1")
        .join(version.to_string())
        .join(TARGET)
}

fn regular_file(path: &Path) -> Result<File> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = File::from(
        rustix::fs::open(path, flags, Mode::empty())
            .with_context(|| format!("open {}", path.display()))?,
    );
    ensure!(
        file.metadata()?.is_file(),
        "expected a regular file at {}",
        path.display()
    );
    Ok(file)
}

pub(super) fn open(dir: &Path, version: &Release) -> Result<(Archive, File)> {
    ensure!(
        dir.canonicalize()? == dir,
        "unexpected retained archive path"
    );
    let mut metadata = Vec::new();
    regular_file(&dir.join("metadata.json"))?.read_to_end(&mut metadata)?;
    let archive =
        Archive::select(&metadata, version.clone()).context("invalid retained release metadata")?;
    ensure!(
        dir.ends_with(archive.digest()),
        "retained archive SHA-256 does not match its directory"
    );

    let file = regular_file(&dir.join("archive.tar.gz"))?;
    ensure!(
        file.metadata()?.len() == archive.size,
        "retained archive size mismatch"
    );
    let mut reader = HashingReader::<_, Sha256>::new(file);
    io::copy(&mut reader, &mut io::sink())?;
    let file = archive.verified_file(reader.finalize())?;
    Ok((archive, file))
}

impl Archive {
    pub(super) async fn retain(&self, client: &Client, dir: &Path) -> Result<File> {
        if !missing(dir)? {
            let (archive, file) = open(dir, &self.version)?;
            ensure!(
                archive.size == self.size,
                "retained archive size disagrees with the official index"
            );
            return Ok(file);
        }

        let parent = dir.parent().context("missing archive directory")?;
        for ancestor in parent.ancestors() {
            if !missing(ancestor)? {
                ensure!(
                    ancestor.canonicalize()? == ancestor,
                    "unexpected archive directory at {}",
                    ancestor.display()
                );
                break;
            }
        }
        fs::create_dir_all(parent)?;
        let stage = tempfile::tempdir_in(parent)?;
        let file = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(stage.path().join("archive.tar.gz"))?;
        let file = self.download(client, file).await?;
        fs::write(stage.path().join("metadata.json"), &self.metadata)?;
        renameat_with(CWD, stage.path(), CWD, dir, RenameFlags::NOREPLACE)?;
        Ok(file)
    }
}
