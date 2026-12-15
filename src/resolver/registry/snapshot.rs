use super::{Builtin, Files, Index, Registry, Release, relative};
use crate::resolver::install;
use anyhow::{Context, Result, ensure};
use gix_hash::ObjectId;
use reqwest::Url;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use uuid::Uuid;

mod tests;

#[derive(Clone, Copy)]
pub(in crate::resolver) struct Snapshot {
    pub uuid: Uuid,
    pub tree: ObjectId,
}

pub(in crate::resolver) enum Source<'a> {
    Local(&'a Path),
    Server(&'a Url),
    Offline,
}

impl Snapshot {
    pub(in crate::resolver) fn open(
        self,
        cache: &Path,
        source: Source<'_>,
        builtins: HashMap<String, Builtin>,
        runtime: &Release,
    ) -> Result<Registry> {
        let path = cache
            .join("registries-v1")
            .join(self.uuid.to_string())
            .join(self.tree.to_string());
        let index = match source {
            Source::Offline => self
                .cached(&path)
                .context("registry snapshot unavailable offline"),
            Source::Local(dir) => self.prepare(&path, |_, staged| {
                install::verify(dir, self.tree)?.publish(staged)
            }),
            Source::Server(server) => self.prepare(&path, |scratch, staged| {
                fs::create_dir(staged)?;
                install::download_registry(server, self.uuid, self.tree, scratch, staged)
            }),
        }
        .with_context(|| format!("registry snapshot {} ({})", self.uuid, self.tree))?;
        Ok(Registry::new(
            Files::Directory(path),
            index,
            false,
            builtins,
            runtime.to_string(),
        ))
    }

    fn cached(self, path: &Path) -> Result<Index> {
        install::verify(path, self.tree)?;
        self.index(path)
    }

    fn prepare(self, path: &Path, stage: impl FnOnce(&Path, &Path) -> Result<()>) -> Result<Index> {
        if let Ok(index) = self.cached(path) {
            return Ok(index);
        }
        let _writer = install::lock_destination(path)?;
        if let Ok(index) = self.cached(path) {
            return Ok(index);
        }

        let parent = path.parent().context("missing registry directory")?;
        let scratch = tempfile::tempdir_in(parent)?;
        let staged = scratch.path().join("registry");
        stage(scratch.path(), &staged)?;
        let index = self.index(&staged)?;
        if path.symlink_metadata().is_ok() {
            fs::rename(path, scratch.path().join("corrupt"))?;
        }
        fs::rename(staged, path)?;
        Ok(index)
    }

    fn index(self, dir: &Path) -> Result<Index> {
        #[derive(Deserialize)]
        struct Package {
            name: String,
            uuid: Uuid,
        }

        let files = Files::Directory(dir.to_owned());
        let mut index = files.read_index()?;
        ensure!(
            Uuid::parse_str(&index.uuid)? == self.uuid,
            "registry UUID mismatch in Registry.toml, got {}",
            index.uuid
        );
        index.uuid = self.uuid.to_string();
        for (id, entry) in &index.packages {
            let path = relative(&entry.path)?;
            let package: Package = files.read(&path.join("Package.toml"))?;
            ensure!(
                package.uuid.to_string() == *id && package.name == entry.name,
                "package identity mismatch for {} ({id}) at {}",
                entry.name,
                path.display()
            );
            ensure!(
                dir.join(path).join("Versions.toml").is_file(),
                "missing Versions.toml for {} ({id})",
                entry.name
            );
        }
        Ok(index)
    }
}
