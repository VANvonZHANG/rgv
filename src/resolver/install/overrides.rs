use super::artifacts::Artifact;
use anyhow::{Context, Result, ensure};
use gix_hash::ObjectId;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use toml::{Table, Value};
use uuid::Uuid;

#[derive(Default)]
pub(in crate::resolver) struct Overrides {
    hashes: BTreeMap<ObjectId, Destination>,
    packages: BTreeMap<Uuid, BTreeMap<String, Destination>>,
}

#[derive(Clone)]
pub(super) enum Destination {
    Directory(PathBuf),
    Tree(ObjectId),
}

impl Overrides {
    pub(in crate::resolver) fn load(depots: &[PathBuf]) -> Result<Self> {
        let mut overrides = Self::default();
        for depot in depots.iter().rev() {
            let path = depot.join("artifacts/Overrides.toml");
            if path.try_exists()? {
                overrides
                    .read(&path)
                    .with_context(|| format!("read {}", path.display()))?;
            }
        }
        Ok(overrides)
    }

    pub(in crate::resolver) fn check_reuse(
        &self,
        uuid: Uuid,
        name: &str,
        tree: ObjectId,
    ) -> Result<()> {
        ensure!(
            !self
                .packages
                .get(&uuid)
                .is_some_and(|bindings| bindings.contains_key(name)),
            "conflicting package override for {uuid} {name}"
        );
        for source in self.hashes.keys() {
            let mut current = *source;
            let mut seen = BTreeSet::new();
            while let Some(Destination::Tree(next)) = self.hashes.get(&current) {
                ensure!(seen.insert(current), "Artifact override cycle at {current}");
                current = *next;
            }
        }
        ensure!(
            !self.hashes.contains_key(&tree)
                && !self
                    .hashes
                    .values()
                    .chain(self.packages.values().flat_map(|p| p.values()))
                    .any(|dest| matches!(dest,Destination::Tree(t) if *t==tree)),
            "conflicting override for {name} tree {tree}"
        );
        Ok(())
    }

    fn read(&mut self, path: &Path) -> Result<()> {
        let entries: Table = toml::from_str(&fs::read_to_string(path)?)?;
        for (key, value) in entries {
            if let Value::Table(bindings) = value {
                let uuid = key
                    .parse()
                    .with_context(|| format!("invalid package UUID {key}"))?;
                let names = self.packages.entry(uuid).or_default();
                for (name, value) in bindings {
                    apply(names, name.clone(), value)
                        .with_context(|| format!("package {uuid} Artifact {name}"))?;
                }
            } else {
                let tree = key
                    .parse()
                    .with_context(|| format!("invalid Artifact hash {key}"))?;
                apply(&mut self.hashes, tree, value).with_context(|| format!("Artifact {tree}"))?;
            }
        }
        Ok(())
    }

    pub(super) fn bind(&mut self, uuid: Uuid, artifact: &Artifact) {
        if let Some(target) = self
            .packages
            .get(&uuid)
            .and_then(|names| names.get(&artifact.name))
        {
            self.hashes.insert(artifact.tree, target.clone());
        }
    }

    pub(super) fn resolve(&self, original: ObjectId) -> Result<Option<&Destination>> {
        let mut target = self.hashes.get(&original);
        let mut seen = BTreeSet::new();
        while let Some(Destination::Tree(tree)) = target {
            ensure!(
                *tree != original && seen.insert(*tree),
                "Artifact override cycle at {tree}"
            );
            let Some(next) = self.hashes.get(tree) else {
                break;
            };
            target = Some(next);
        }
        if let Some(Destination::Directory(path)) = target {
            ensure!(
                path.is_dir(),
                "override is not a directory: {}",
                path.display()
            );
        }
        Ok(target)
    }
}

fn apply<K: Ord>(entries: &mut BTreeMap<K, Destination>, key: K, value: Value) -> Result<()> {
    let target = value.as_str().context("expected a string override")?;
    if target.is_empty() {
        entries.remove(&key);
    } else if Path::new(target).is_absolute() {
        entries.insert(key, Destination::Directory(target.into()));
    } else {
        let tree = target
            .parse()
            .with_context(|| format!("expected an absolute path or SHA-1, got {target:?}"))?;
        entries.insert(key, Destination::Tree(tree));
    }
    Ok(())
}
