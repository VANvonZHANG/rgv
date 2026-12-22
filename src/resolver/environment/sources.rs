use super::{ProjectFile, project_metadata};
use crate::resolver::{Source, registry::FixedPackage, versions::Release};
use serde::Deserialize;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Declaration {
    path: PathBuf,
}

pub(super) fn relative(root: &Path, base: &Path) -> io::Result<String> {
    let base = base.canonicalize()?;
    let common = root
        .components()
        .zip(base.components())
        .take_while(|(a, b)| a == b)
        .count();
    let mut path = PathBuf::new();
    for _ in base.components().skip(common) {
        path.push("..");
    }
    path.extend(root.components().skip(common));
    if path.as_os_str().is_empty() {
        path.push(".");
    }
    path.into_os_string()
        .into_string()
        .map_err(|_| io::Error::other("non-UTF-8 package path"))
}

impl ProjectFile {
    pub(super) fn paths(&self, dir: &Path) -> io::Result<Vec<(&str, Uuid, PathBuf)>> {
        self.sources
            .iter()
            .map(|(name, source)| {
                let error = |why: &str| {
                    io::Error::other(format!("{}: [sources] {name}: {why}", dir.display()))
                };
                let id = self
                    .deps
                    .get(name)
                    .or_else(|| self.weakdeps.get(name))
                    .ok_or_else(|| error("undeclared dependency"))?;
                if source.path.as_os_str().is_empty() {
                    return Err(error("empty package path"));
                }
                let path = dir.join(&source.path);
                let root = path
                    .canonicalize()
                    .map_err(|e| error(&format!("{}: {e}", path.display())))?;
                Ok((name.as_str(), *id, root))
            })
            .collect()
    }
}

#[derive(Default)]
pub(super) struct Packages {
    pub fixed: HashMap<String, FixedPackage>,
}

impl Packages {
    pub fn add(&mut self, name: &str, uuid: Uuid, root: PathBuf, base: &Path) -> io::Result<()> {
        let id = uuid.to_string();
        let path = relative(&root, base)?;
        let source = Source::Path {
            root: root.clone(),
            path,
        };
        if let Some(existing) = self.fixed.get(&id) {
            if existing.source != source || existing.name != name {
                return Err(io::Error::other(format!(
                    "conflicting [sources] for {name} ({id}) at {}",
                    root.display()
                )));
            }
            return Ok(());
        }
        let p = project_metadata(&root)?;
        if p.name.as_deref() != Some(name) || p.uuid != Some(uuid) {
            return Err(io::Error::other(format!(
                "{}: package name or UUID mismatch, expected {name} ({id})",
                root.display()
            )));
        }
        let version = Release::parse(p.version.as_deref().unwrap_or("0.0.0"))?;
        self.fixed.insert(
            id,
            FixedPackage {
                name: name.to_owned(),
                version,
                source,
                requirements: p.requirements()?,
            },
        );
        for (dep, uuid, path) in p.paths(&root)? {
            self.add(dep, uuid, path, base)?;
        }
        Ok(())
    }
}
