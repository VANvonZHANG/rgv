use super::super::{
    tree::{local_build_id, tree_id},
    trust::Fingerprint,
};
use super::{Installation, LockedEnvironment, Source, slug};
use crate::resolver::runtime::Runtime;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};
use uuid::Uuid;

#[derive(Serialize, Deserialize, PartialEq)]
pub(super) struct Receipt {
    pub(super) offline: bool,
    pub(super) packages: BTreeMap<Uuid, String>,
}

pub(super) fn fingerprint(
    runtime: &Runtime,
    lock: &LockedEnvironment,
    installed: &Installation,
    private: Option<&Path>,
    offline: bool,
) -> Result<Receipt> {
    let mut common = Fingerprint::new(
        &runtime.depots,
        &runtime.version.to_string(),
        &runtime.platform_tags()?,
    )?;
    common.add(runtime.binary.as_os_str().as_encoded_bytes());
    common.project(lock.manifest.parent().unwrap())?;
    let mut packages = BTreeMap::new();
    for (&uuid, root) in &installed.roots {
        let mut hash = common.clone();
        hash.add(uuid.as_bytes());
        for (_, name, tree) in installed
            .artifacts
            .iter()
            .filter(|(owner, ..)| *owner == uuid)
        {
            hash.add(name.as_bytes());
            hash.add(tree.as_bytes());
        }
        let script = root.join("deps/build.jl");
        let builds = script.try_exists()?;
        if builds {
            hash.script(&script, offline)?;
        }
        let package = &lock.packages[&uuid];
        match &package.source {
            Source::Local { .. } if builds => {
                hash.project(root)?;
                hash.add(local_build_id(root, &runtime.depots)?.as_bytes());
            }
            Source::Local { .. } => {
                hash.project(root)?;
                hash.files(root, &["Artifacts.toml", "JuliaArtifacts.toml"])?;
                for name in ["deps", "src", ".pkg", "ext"] {
                    let path = root.join(name);
                    if path.try_exists()? {
                        hash.add(name.as_bytes());
                        hash.add(tree_id(root, &path)?.as_bytes());
                    }
                }
            }
            Source::Tree { tree, .. } if builds => {
                let path = private
                    .context("missing private build depot")?
                    .join("packages")
                    .join(&package.name)
                    .join(slug(uuid, *tree));
                ensure!(
                    path.symlink_metadata()?.is_dir(),
                    "missing built package {}",
                    package.name
                );
                hash.add(tree_id(&path, &path)?.as_bytes());
            }
            _ => {}
        }
        packages.insert(uuid, hash.finish());
    }
    Ok(Receipt { offline, packages })
}
