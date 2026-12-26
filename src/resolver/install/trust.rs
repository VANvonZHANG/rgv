use super::{LockedEnvironment, Target, artifacts::Artifact, tree::tree_id};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Clone, Default)]
pub(super) struct Fingerprint(Sha256);

impl Fingerprint {
    pub(super) fn new(
        depots: &[PathBuf],
        julia: &str,
        platform: &BTreeMap<String, String>,
    ) -> Result<Self> {
        let mut hash = Self::default();
        hash.add(julia.as_bytes());
        hash.add(&serde_json::to_vec(platform)?);
        for depot in depots {
            hash.add(depot.as_os_str().as_encoded_bytes());
            hash.files(depot, &["artifacts/Overrides.toml"])?;
        }
        for (key, value) in env::vars_os().collect::<BTreeMap<_, _>>() {
            if matches!(
                key.to_str(),
                Some(
                    "JULIA_DEPOT_PATH"
                        | "JULIA_LOAD_PATH"
                        | "JULIA_PKG_OFFLINE"
                        | "JULIA_NUM_PRECOMPILE_TASKS"
                        | "JULIA_PKG_SERVER"
                        | "PWD"
                        | "OLDPWD"
                        | "SHLVL"
                        | "_"
                )
            ) {
                continue;
            }
            hash.add(key.as_encoded_bytes());
            hash.add(value.as_encoded_bytes());
        }
        Ok(hash)
    }

    pub(super) fn add(&mut self, bytes: &[u8]) {
        self.0.update(bytes.len().to_le_bytes());
        self.0.update(bytes);
    }

    pub(super) fn script(&mut self, path: &Path, offline: bool) -> Result<()> {
        let source = fs::read_to_string(path)?;
        self.add(source.as_bytes());
        for key in [
            "JULIA_PKG_SERVER",
            "JULIA_NUM_PRECOMPILE_TASKS",
            "PWD",
            "OLDPWD",
            "SHLVL",
            "_",
        ] {
            if source.contains(&format!("\"{key}\""))
                && let Some(value) = env::var_os(key)
            {
                self.add(key.as_bytes());
                self.add(value.as_encoded_bytes());
            }
        }
        if source.contains("JULIA_PKG_OFFLINE") {
            self.add(&[offline as u8]);
        }
        Ok(())
    }

    pub(super) fn project(&mut self, root: &Path) -> Result<()> {
        self.add(root.as_os_str().as_encoded_bytes());
        self.files(
            root,
            &[
                "Project.toml",
                "JuliaProject.toml",
                "LocalPreferences.toml",
                "JuliaLocalPreferences.toml",
            ],
        )
    }

    pub(super) fn files(&mut self, root: &Path, names: &[&str]) -> Result<()> {
        for name in names {
            let path = root.join(name);
            if path.try_exists()? {
                self.add(name.as_bytes());
                self.add(&fs::read(path)?);
            }
        }
        Ok(())
    }

    pub(super) fn finish(self) -> String {
        format!("{:x}", self.0.finalize())
    }
}

#[derive(Serialize, Deserialize)]
struct Record {
    uuid: Uuid,
    platform: String,
    trees: BTreeMap<String, String>,
    fingerprint: String,
}

#[derive(Clone, Copy)]
pub(super) struct ScriptEnv<'a> {
    pub(super) project: &'a Path,
    pub(super) offline: bool,
}

pub(super) struct Selection {
    path: PathBuf,
    record: Record,
}

impl Selection {
    fn inputs(
        lock: &LockedEnvironment,
        depots: &[PathBuf],
        target: Target<'_>,
        env: ScriptEnv<'_>,
        uuid: Uuid,
        root: &Path,
    ) -> Result<(PathBuf, Fingerprint)> {
        let depot = depots.first().context("missing Julia depot")?;
        let mut key = Fingerprint::default();
        key.add(lock.manifest.as_os_str().as_encoded_bytes());
        key.add(env.project.as_os_str().as_encoded_bytes());
        let path = depot
            .join("rgv/selections")
            .join(key.finish())
            .join(format!("{uuid}.json"));
        let mut inputs = Fingerprint::new(depots, target.julia_version, (target.tags)()?)?;
        inputs.add(uuid.as_bytes());
        inputs.add(&fs::read(&lock.manifest)?);
        inputs.project(env.project)?;
        inputs.project(root)?;
        inputs.files(root, &["JuliaArtifacts.toml", "Artifacts.toml"])?;
        inputs.script(&root.join(".pkg/select_artifacts.jl"), env.offline)?;
        inputs.add(tree_id(root, &root.join(".pkg"))?.as_bytes());
        Ok((path, inputs))
    }

    pub(super) fn new(
        lock: &LockedEnvironment,
        depots: &[PathBuf],
        target: Target<'_>,
        env: ScriptEnv<'_>,
        uuid: Uuid,
        root: &Path,
        selected: &[Artifact],
    ) -> Result<Self> {
        let (path, mut inputs) = Self::inputs(lock, depots, target, env, uuid, root)?;
        let trees = selected
            .iter()
            .filter(|a| !a.lazy)
            .map(|a| (a.name.clone(), a.tree.to_string()))
            .collect();
        inputs.add(&serde_json::to_vec(&trees)?);
        let record = Record {
            uuid,
            platform: format!("{}-{}-{}", target.arch, target.os, target.libc),
            trees,
            fingerprint: inputs.finish(),
        };
        Ok(Self { path, record })
    }

    pub(super) fn publish(self) -> Result<()> {
        let directory = self.path.parent().unwrap();
        fs::create_dir_all(directory)?;
        let temp = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(&temp, &self.record)?;
        temp.persist(self.path)?;
        Ok(())
    }

    pub(super) fn read(
        lock: &LockedEnvironment,
        depots: &[PathBuf],
        target: Target<'_>,
        env: ScriptEnv<'_>,
        uuid: Uuid,
        root: &Path,
    ) -> Result<Vec<Artifact>> {
        let (path, mut inputs) = Self::inputs(lock, depots, target, env, uuid, root)?;
        let record: Record =
            serde_json::from_slice(&fs::read(path).context("missing selector record")?)?;
        inputs.add(&serde_json::to_vec(&record.trees)?);
        ensure!(
            record.uuid == uuid
                && record.platform == format!("{}-{}-{}", target.arch, target.os, target.libc)
                && inputs.finish() == record.fingerprint,
            "stale selector record"
        );
        record
            .trees
            .into_iter()
            .map(|(name, tree)| {
                Ok(Artifact {
                    name,
                    tree: tree.parse()?,
                    lazy: false,
                    downloads: Vec::new(),
                })
            })
            .collect()
    }
}
