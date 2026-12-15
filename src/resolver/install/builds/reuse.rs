use super::super::tree::tree_id;
use super::{Installation, LockedEnvironment, Source};
use crate::resolver::runtime::Runtime;
use anyhow::Result;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, env, fs, path::Path};

pub(super) fn fingerprint(
    runtime: &Runtime,
    lock: &LockedEnvironment,
    installed: &Installation,
    private: Option<&Path>,
    offline: bool,
) -> Result<String> {
    let mut hash = Sha256::new();
    let mut add = |bytes: &[u8]| {
        hash.update(bytes.len().to_le_bytes());
        hash.update(bytes);
    };
    add(runtime.binary.as_os_str().as_encoded_bytes());
    add(runtime.version.to_string().as_bytes());
    add(&[offline as u8]);
    for (uuid, name, tree) in &installed.artifacts {
        add(uuid.as_bytes());
        add(name.as_bytes());
        add(tree.as_bytes());
    }
    for (key, value) in env::vars_os().collect::<BTreeMap<_, _>>() {
        add(key.as_encoded_bytes());
        add(value.as_encoded_bytes());
    }
    for name in [
        "Project.toml",
        "JuliaProject.toml",
        "LocalPreferences.toml",
        "JuliaLocalPreferences.toml",
    ] {
        let path = lock.manifest.parent().unwrap().join(name);
        if path.try_exists()? {
            add(name.as_bytes());
            add(&fs::read(path)?);
        }
    }
    for depot in &runtime.depots {
        add(depot.as_os_str().as_encoded_bytes());
        let overrides = depot.join("artifacts/Overrides.toml");
        if overrides.try_exists()? {
            add(&fs::read(overrides)?);
        }
    }
    for (uuid, package) in &lock.packages {
        if let Source::Local { root } = &package.source {
            add(uuid.as_bytes());
            for name in [
                "Project.toml",
                "JuliaProject.toml",
                "Artifacts.toml",
                "JuliaArtifacts.toml",
                "LocalPreferences.toml",
                "JuliaLocalPreferences.toml",
            ] {
                let path = root.join(name);
                if path.try_exists()? {
                    add(name.as_bytes());
                    add(&fs::read(path)?);
                }
            }
            for name in ["deps", "src", ".pkg"] {
                let path = root.join(name);
                if path.try_exists()? {
                    add(name.as_bytes());
                    add(tree_id(root, &path)?.as_bytes());
                }
            }
        }
    }
    if let Some(private) = private {
        let packages = private.join("packages");
        add(tree_id(&packages, &packages)?.as_bytes());
    }
    Ok(format!("{:x}", hash.finalize()))
}
