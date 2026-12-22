use super::{Entries, ManifestEntry, ProjectFile, locked, project_metadata};
use crate::resolver::{GitPackage, Source, Upgrade, registry::FixedPackage, versions::Release};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Repo {
    pub url: String,
    pub rev: Option<String>,
    pub subdir: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(untagged, deny_unknown_fields)]
pub(in crate::resolver) enum Declaration {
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

    pub(super) fn matches(&self, entry: &ManifestEntry, base: &Path) -> bool {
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

pub(in crate::resolver) fn relative(root: &Path, base: &Path) -> io::Result<String> {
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
    if path.as_os_str().is_empty() || path.is_absolute() {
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
                    .or_else(|| self.extras.get(name))
                    .ok_or_else(|| error("dependency must appear in [deps] or [extras]"))?;
                let source = match source {
                    Declaration::Path { path } => {
                        if path.as_os_str().is_empty() || path.is_absolute() {
                            return Err(error("expected a nonempty relative package path"));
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

impl super::ProjectSet<'_> {
    pub(in crate::resolver) fn prepare_git(
        &mut self,
        mut repo: Repo,
        manifest: &Path,
        registry: &super::Registry,
    ) -> anyhow::Result<(PathBuf, Declaration)> {
        use anyhow::Context;
        let base = manifest.parent().context("missing Manifest parent")?;
        if !repo.url.trim().is_empty() && !repo.url.contains(':') {
            let local = Path::new(&repo.url);
            let path = local
                .canonicalize()
                .or_else(|_| std::path::absolute(local))?;
            repo.url = relative(&path, base)?;
        }
        let source = repo.source(base)?;
        let declaration = Declaration::Git(repo.clone());
        let entries = super::manifest(manifest, registry.builtins())?;
        let prior = entries
            .values()
            .flatten()
            .find(|entry| declaration.matches(entry, base));
        let locked = prior
            .and_then(|entry| entry.tree.as_deref())
            .map(str::parse)
            .transpose()?;
        let (cache, offline) = registry.git.as_ref().context("missing Git cache")?;
        let package = git_package(cache, *offline, &source, repo.rev.as_deref(), locked)?;
        let root = package.root.clone();
        self.git = Some((repo, package));
        Ok((root, declaration))
    }

    pub(in crate::resolver) fn source_identity(
        &self,
        dir: &Path,
        root: &Path,
        source: &Declaration,
    ) -> anyhow::Result<(String, Uuid, bool)> {
        use anyhow::{Context, ensure};
        let metadata = project_metadata(root)?;
        let name = metadata
            .name
            .context("source project has no package name")?;
        let uuid = metadata
            .uuid
            .context("source project has no package UUID")?;
        ensure!(
            name.chars()
                .next()
                .is_some_and(|c| c == '_' || c.is_alphabetic() || !c.is_ascii())
                && name.chars().all(|c| !c.is_whitespace()
                    && !c.is_control()
                    && (!c.is_ascii() || c.is_ascii_alphanumeric() || matches!(c, '_' | '!'))),
            "invalid source package name"
        );
        let entry = metadata
            .path
            .or(metadata.entryfile)
            .unwrap_or_else(|| format!("src/{name}.jl"));
        let file = root.join(&entry);
        ensure!(file.is_file(), "{name}: missing package entry file {entry}");
        if matches!(source, Declaration::Git(_)) {
            ensure!(
                file.canonicalize()?.starts_with(root.canonicalize()?)
                    && !Path::new(&entry).is_absolute(),
                "{name}: entry file outside the verified Git tree"
            );
        }
        let project = self.projects.get(dir).context("project left workspace")?;
        let old = project.sources.get(&name);
        ensure!(
            old.is_none_or(|old| old == source),
            "{name} already has a different [sources] entry"
        );
        Ok((name, uuid, old.is_none()))
    }
}

pub(super) struct Packages<'a> {
    pub git_refs: BTreeMap<PathBuf, String>,
    pub fixed: HashMap<String, FixedPackage>,
    base: &'a Path,
    projects: &'a super::ProjectSet<'a>,
    entries: &'a Entries,
    git: Option<&'a (PathBuf, bool)>,
    update: Option<&'a Upgrade>,
}

impl<'a> Packages<'a> {
    pub fn new(
        base: &'a Path,
        entries: &'a Entries,
        git: Option<&'a (PathBuf, bool)>,
        update: Option<&'a Upgrade>,
        projects: &'a super::ProjectSet<'a>,
    ) -> Self {
        Self {
            projects,
            git_refs: BTreeMap::new(),
            fixed: HashMap::new(),
            base,
            entries,
            git,
            update,
        }
    }

    pub fn include_locked(&mut self, roots: &[super::Requirement]) -> io::Result<()> {
        use super::Links;
        use std::collections::HashSet;
        let entries: HashMap<_, _> = self
            .entries
            .iter()
            .flat_map(|(name, group)| group.iter().map(move |e| (e.uuid.to_string(), (name, e))))
            .collect();
        let mut seen = HashSet::new();
        let mut pending: Vec<_> = roots
            .iter()
            .filter(|r| !r.optional)
            .map(|r| r.uuid.clone())
            .collect();
        while let Some(id) = pending.pop() {
            if !seen.insert(id.clone()) {
                continue;
            }
            let prior = entries.get(&id).copied();
            if !self.fixed.contains_key(&id)
                && let Some((name, e)) = prior
            {
                if let Some(local) = &e.path {
                    let path = self.base.join(local).canonicalize().map_err(|err| {
                        io::Error::other(format!("{name}: missing path {local}: {err}"))
                    })?;
                    self.add(name, e.uuid, Declaration::Path { path })?;
                } else if let Some(url) = &e.url {
                    self.add(
                        name,
                        e.uuid,
                        Declaration::Git(Repo {
                            url: url.clone(),
                            rev: e.rev.clone(),
                            subdir: e.subdir.clone(),
                        }),
                    )?;
                }
            }
            if let Some(package) = self.fixed.get(&id) {
                pending.extend(
                    package
                        .requirements
                        .iter()
                        .filter(|r| !r.optional)
                        .map(|r| r.uuid.clone()),
                );
            } else if let Some((_, entry)) = prior {
                match &entry.deps {
                    Some(Links::Names(names)) => pending.extend(
                        names
                            .iter()
                            .map(|name| self.entries[name][0].uuid.to_string()),
                    ),
                    Some(Links::Ids(ids)) => pending.extend(ids.values().map(Uuid::to_string)),
                    None => {}
                }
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
                let commit = repo.rev.as_deref().is_some_and(|rev| {
                    rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit())
                });
                let refresh = !offline && !commit && self.update.is_some_and(|u| u.includes(&id));
                let locked = if refresh { None } else { locked };
                let GitPackage {
                    tree,
                    root,
                    reference,
                } = if let Some((prepared, package)) = &self.projects.git
                    && prepared == repo
                {
                    package.clone()
                } else {
                    git_package(
                        cache,
                        *offline,
                        &repo.source(self.base)?,
                        repo.rev.as_deref(),
                        locked
                            .map(str::parse)
                            .transpose()
                            .map_err(io::Error::other)?,
                    )
                    .map_err(|e| io::Error::other(format!("{name} ({uuid}): {e:#}")))?
                };
                if let Some(path) = reference {
                    self.git_refs.insert(path, tree.clone());
                }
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
        let external;
        let projects = &self.projects.projects;
        let p = match projects.get(&root) {
            Some(project) => project,
            None => {
                external = project_metadata(&root)?;
                &external
            }
        };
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
                deps: p.deps.clone(),
            },
        );
        for (dep, uuid, source) in p.declarations(&root)? {
            if p.deps.contains_key(dep) {
                self.add(dep, uuid, source)?;
            }
        }
        Ok(())
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
))]
pub(super) use crate::resolver::install::git_package;

#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
)))]
pub(super) fn git_package(
    _: &Path,
    _: bool,
    _: &locked::GitSource,
    _: Option<&str>,
    _: Option<gix_hash::ObjectId>,
) -> anyhow::Result<GitPackage> {
    anyhow::bail!("Git sources require native restore support")
}
