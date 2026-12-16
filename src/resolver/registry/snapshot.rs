use super::{Builtin, Files, Index, Registry, Release};
use crate::resolver::install;
use anyhow::{Context, Result, ensure};
use gix_hash::ObjectId;
use reqwest::Url;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use uuid::Uuid;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
pub(in crate::resolver) struct Snapshot {
    pub uuid: Uuid,
    pub tree: ObjectId,
}

pub(in crate::resolver) enum Source<'a> {
    Server(&'a Url),
    Offline,
}

impl Snapshot {
    pub(in crate::resolver) fn general(server: &Url) -> Result<Self> {
        let url = install::server_url(server, &["registries"])?;
        let listing = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(30))
                    .build()?
                    .get(url)
                    .send()
                    .await?
                    .error_for_status()?
                    .text()
                    .await
            })
            .context("read /registries from the Julia package server")?;
        let prefix = format!("/registry/{}/", super::GENERAL);
        let tree = listing.lines()
            .find_map(|line| line.trim().strip_prefix(&prefix))
            .context("General missing from /registries, pass --registry DIR or --registry-uuid UUID --registry-tree SHA1")?
            .parse()
            .context("invalid General tree in /registries")?;
        Ok(Self {
            uuid: super::GENERAL.parse()?,
            tree,
        })
    }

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
            Source::Server(server) => self.prepare(&path, server),
        }
        .with_context(|| format!("registry snapshot {} ({})", self.uuid, self.tree))?;
        Ok(Registry::new(Files(path), index, builtins, runtime))
    }

    fn cached(self, path: &Path) -> Result<Index> {
        install::verify(path, self.tree)?;
        self.index(path)
    }

    fn prepare(self, path: &Path, server: &Url) -> Result<Index> {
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
        fs::create_dir(&staged)?;
        install::download_registry(server, self.uuid, self.tree, scratch.path(), &staged)?;
        let index = self.index(&staged)?;
        if path.symlink_metadata().is_ok() {
            fs::rename(path, scratch.path().join("corrupt"))?;
        }
        fs::rename(staged, path)?;
        Ok(index)
    }

    fn index(self, dir: &Path) -> Result<Index> {
        let files = Files(dir.to_owned());
        let index = files.read_index()?;
        ensure!(
            index.uuid == self.uuid.to_string(),
            "registry UUID mismatch in Registry.toml, got {}",
            index.uuid
        );
        for (id, entry) in &index.packages {
            files.check_package(id, entry)?;
            ensure!(
                dir.join(&entry.path).join("Versions.toml").is_file(),
                "missing Versions.toml for {} ({id})",
                entry.name
            );
        }
        Ok(index)
    }
}
