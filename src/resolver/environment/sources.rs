use super::{Entries, ManifestEntry, ProjectFile, locked, project_metadata};
use crate::resolver::{Source, registry::FixedPackage, versions::Release};
use serde::Deserialize;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(in crate::resolver) struct Repo {
    pub url: String,
    pub rev: Option<String>,
    pub subdir: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum Declaration {
    Path { path: PathBuf },
    Git(Repo),
}

impl Declaration {
    pub fn hash_record(&self, base: &Path) -> io::Result<String> {
        match self {
            Self::Path { path } => Ok(format!("path={}", relative(path, base)?)),
            Self::Git(repo) => {
                let mut record = format!("url={}", repo.url);
                if let Some(rev) = &repo.rev {
                    record.push_str(&format!(",rev={rev}"));
                }
                if let Some(dir) = &repo.subdir {
                    record.push_str(&format!(",subdir={dir}"));
                }
                Ok(record)
            }
        }
    }

    pub fn matches(&self, entry: &ManifestEntry, base: &Path) -> bool {
        match self {
            Self::Path { path } => {
                entry
                    .path
                    .as_ref()
                    .and_then(|p| base.join(p).canonicalize().ok())
                    .as_ref()
                    == Some(path)
            }
            Self::Git(repo) => {
                entry.url.as_ref() == Some(&repo.url)
                    && entry.rev == repo.rev
                    && entry.subdir == repo.subdir
            }
        }
    }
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
    pub(super) fn declarations(&self, dir: &Path) -> io::Result<Vec<(&str, Uuid, Declaration)>> {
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
                let source = match source {
                    Declaration::Path { path } => {
                        if path.as_os_str().is_empty() {
                            return Err(error("empty package path"));
                        }
                        let path = dir.join(path);
                        Declaration::Path {
                            path: path
                                .canonicalize()
                                .map_err(|e| error(&format!("{}: {e}", path.display())))?,
                        }
                    }
                    Declaration::Git(repo) => {
                        repo.source(dir).map_err(|e| error(&e.to_string()))?;
                        source.clone()
                    }
                };
                Ok((name.as_str(), *id, source))
            })
            .collect()
    }
}

impl Repo {
    fn source(&self, base: &Path) -> io::Result<locked::GitSource> {
        if self
            .rev
            .as_ref()
            .is_some_and(|rev| rev.trim().is_empty() || rev.chars().any(char::is_control))
        {
            return Err(io::Error::other("invalid Git revision"));
        }
        if self.subdir.as_deref().is_some_and(super::invalid_subdir) {
            return Err(io::Error::other("invalid repo-subdir"));
        }
        Ok(locked::GitSource {
            repository: locked::repository(&self.url, base)?,
            subdir: self.subdir.clone(),
        })
    }
}

pub(super) struct Packages<'a> {
    pub fixed: HashMap<String, FixedPackage>,
    base: &'a Path,
    entries: &'a Entries,
    git: Option<&'a (PathBuf, bool)>,
}

impl<'a> Packages<'a> {
    pub fn new(base: &'a Path, entries: &'a Entries, git: Option<&'a (PathBuf, bool)>) -> Self {
        Self {
            fixed: HashMap::new(),
            base,
            entries,
            git,
        }
    }

    pub fn include_locked(&mut self) -> io::Result<()> {
        for (name, group) in self.entries {
            for e in group {
                if self.fixed.contains_key(&e.uuid.to_string()) {
                    continue;
                }
                let source = if let Some(local) = &e.path {
                    if e.tree.is_some() || local.is_empty() || Path::new(local).is_absolute() {
                        return Err(io::Error::other(format!(
                            "{name}: invalid local path in Manifest"
                        )));
                    }
                    let path = self.base.join(local).canonicalize().map_err(|err| {
                        io::Error::other(format!("{name}: missing path {local}: {err}"))
                    })?;
                    Declaration::Path { path }
                } else if let Some(url) = &e.url {
                    Declaration::Git(Repo {
                        url: url.clone(),
                        rev: e.rev.clone(),
                        subdir: e.subdir.clone(),
                    })
                } else {
                    continue;
                };
                self.add(name, e.uuid, source)?;
            }
        }
        Ok(())
    }

    pub fn add(&mut self, name: &str, uuid: Uuid, decl: Declaration) -> io::Result<()> {
        let id = uuid.to_string();
        let (root, source) = match decl {
            Declaration::Path { path: root } => {
                let path = relative(&root, self.base)?;
                let source = Source::Path {
                    root: root.clone(),
                    path,
                };
                (root, source)
            }
            Declaration::Git(ref repo) => {
                let prior = self
                    .entries
                    .get(name)
                    .into_iter()
                    .flatten()
                    .find(|e| e.uuid == uuid && decl.matches(e, self.base));
                let locked = prior
                    .map(|e| {
                        e.tree.as_deref().ok_or_else(|| {
                            io::Error::other(format!("{name}: missing git-tree-sha1"))
                        })
                    })
                    .transpose()?;
                let (cache, offline) = self.git.ok_or_else(|| {
                    io::Error::other("Git sources require native restore support")
                })?;
                let (tree, root) = git_package(cache, *offline, repo, self.base, locked)
                    .map_err(|e| io::Error::other(format!("{name} ({uuid}): {e:#}")))?;
                let source = Source::Git {
                    root: root.clone(),
                    tree,
                    repo: repo.clone(),
                };
                (root, source)
            }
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
        if matches!(source, Source::Git { .. }) && !p.sources.is_empty() {
            return Err(io::Error::other(format!(
                "{name}: nested [sources] in Git packages are unsupported"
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
        for (dep, uuid, source) in p.declarations(&root)? {
            self.add(dep, uuid, source)?;
        }
        Ok(())
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
))]
fn git_package(
    cache: &Path,
    offline: bool,
    repo: &Repo,
    base: &Path,
    locked: Option<&str>,
) -> anyhow::Result<(String, PathBuf)> {
    let (tree, root) = crate::resolver::install::git_package(
        cache,
        offline,
        &repo.source(base)?,
        repo.rev.as_deref(),
        locked.map(str::parse).transpose()?,
    )?;
    Ok((tree.to_string(), root))
}

#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
)))]
fn git_package(
    _: &Path,
    _: bool,
    _: &Repo,
    _: &Path,
    _: Option<&str>,
) -> anyhow::Result<(String, PathBuf)> {
    anyhow::bail!("Git sources require native restore support")
}
