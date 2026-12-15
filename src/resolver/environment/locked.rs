use super::{
    Builtin, Entries, Links, ManifestEntry, ProjectFile, Release, manifest_file, read_project,
    read_toml, validate_entries,
};
use compat::VersionSpec;
use gix_hash::ObjectId;
use serde::Deserialize;
use sha1::{Digest, Sha1};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use uuid::Uuid;

mod compat;
mod workspace;
use workspace::{Projects, Requirements};
#[cfg(test)]
mod tests;

#[derive(Debug)]
pub(crate) struct LockedEnvironment {
    pub manifest: PathBuf,
    pub packages: BTreeMap<Uuid, LockedPackage>,
}

impl LockedEnvironment {
    pub(crate) fn build_order(&self, scripts: &BTreeSet<Uuid>) -> io::Result<Vec<Uuid>> {
        let mut pending = BTreeMap::new();
        for &id in scripts {
            let mut required = BTreeSet::new();
            let mut seen = BTreeSet::new();
            let mut stack: Vec<_> = self.packages[&id].deps.values().copied().collect();
            while let Some(dep) = stack.pop() {
                if scripts.contains(&dep) {
                    required.insert(dep);
                } else if seen.insert(dep) {
                    stack.extend(self.packages[&dep].deps.values().copied());
                }
            }
            pending.insert(id, required);
        }
        let mut order = Vec::with_capacity(scripts.len());
        while let Some((&id, _)) = pending.iter().find(|(_, deps)| deps.is_empty()) {
            order.push(id);
            pending.remove(&id);
            for deps in pending.values_mut() {
                deps.remove(&id);
            }
        }
        if let Some((&id, _)) = pending.first_key_value() {
            return Err(io::Error::other(format!(
                "dependency cycle blocks build of {} ({id})",
                self.packages[&id].name
            )));
        }
        Ok(order)
    }
}

#[derive(Debug)]
pub(crate) struct LockedPackage {
    pub name: String,
    pub source: Source,
    pub deps: BTreeMap<String, Uuid>,
}

#[derive(Debug)]
pub(crate) enum Source {
    Stdlib,
    Local {
        root: PathBuf,
    },
    Tree {
        version: Release,
        tree: ObjectId,
        origin: Origin,
    },
}

#[derive(Debug)]
pub(crate) enum Origin {
    Registered,
    Git(GitSource),
}

#[derive(Debug)]
pub(crate) struct GitSource {
    pub repository: String,
    pub subdir: Option<String>,
}

fn repository(raw: &str, manifest_dir: &Path) -> io::Result<String> {
    let invalid = || io::Error::other("expected a local Git path or a public HTTPS repo-url");
    if raw.trim().is_empty() || raw.chars().any(char::is_control) {
        return Err(invalid());
    }
    let path = if raw
        .split_once(':')
        .is_some_and(|(prefix, _)| !prefix.contains('/'))
    {
        let url = reqwest::Url::parse(raw).map_err(|_| invalid())?;
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid());
        }
        match url.scheme() {
            "https" if raw.starts_with("https://") && url.host().is_some() => return Ok(url.into()),
            "file" if raw.starts_with("file://") => url.to_file_path().map_err(|_| invalid())?,
            _ => return Err(invalid()),
        }
    } else {
        manifest_dir.join(raw)
    };
    path.into_os_string().into_string().map_err(|_| invalid())
}

#[derive(Deserialize)]
struct Manifest {
    manifest_format: String,
    julia_version: String,
    project_hash: String,
    #[serde(default)]
    deps: Entries,
}

pub(crate) struct LockedProject {
    pub(crate) manifest: PathBuf,
    requirements: Requirements,
    lock: Manifest,
}

pub(crate) fn read(dir: &Path) -> io::Result<LockedProject> {
    let series = Release::parse("1.12")?;
    let dir = super::workspace_root(dir)?;
    let projects = workspace::collect(dir)?;
    let project = &projects[dir];
    let requirements = Requirements::from_projects(&projects)?;
    let manifest = manifest_file(dir, &series, project.manifest.as_deref()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "{}: missing Manifest-v1.12.toml or Manifest.toml",
                dir.display()
            ),
        )
    })?;
    let lock: Manifest = read_toml(&manifest)?;
    let inputs = LockedProject {
        manifest,
        requirements,
        lock,
    };
    inputs
        .check(&series, &projects, project)
        .map_err(|e| io::Error::other(format!("{}: {e}", inputs.manifest.display())))?;
    Ok(inputs)
}

impl LockedProject {
    fn check(&self, series: &Release, projects: &Projects, root: &ProjectFile) -> io::Result<()> {
        if self.lock.manifest_format != "2.0" {
            return Err(io::Error::other(
                "locked installs require manifest_format 2.0",
            ));
        }
        for name in self.lock.deps.keys() {
            if matches!(name.as_str(), "" | "." | "..") || name.contains(['/', '\\', '\0']) {
                return Err(io::Error::other(format!("invalid package name {name:?}")));
            }
        }
        validate_entries(&self.lock.deps, |_| false)?;
        if self.lock.project_hash != project_hash(root, &self.requirements) {
            return Err(io::Error::other(
                "stale project_hash, check the project's dependencies and [compat]",
            ));
        }
        workspace::check_members(projects, &self.lock, self.manifest.parent().unwrap())?;
        for (name, group) in &self.lock.deps {
            for entry in group {
                if let Some(path) = &entry.path {
                    self.check_local(name, entry, path, series, projects)
                        .map_err(|e| {
                            io::Error::other(format!(
                                "{name} ({}) at path {path:?}: {e}",
                                entry.uuid
                            ))
                        })?;
                }
            }
        }
        Ok(())
    }

    fn check_local(
        &self,
        name: &str,
        entry: &ManifestEntry,
        path: &str,
        series: &Release,
        projects: &Projects,
    ) -> io::Result<()> {
        if path.is_empty() || Path::new(path).is_absolute() {
            return Err(io::Error::other("expected a nonempty relative path"));
        }
        if entry.tree.is_some() {
            return Err(io::Error::other("path conflicts with git-tree-sha1"));
        }
        let root = self.manifest.parent().unwrap().join(path);
        if !root.is_dir() {
            return Err(io::Error::other("missing local package directory"));
        }
        let root = root.canonicalize()?;
        let external;
        let local = match projects.get(&root) {
            Some(member) => member,
            None => {
                external = read_project(&root, series)?;
                &external
            }
        };
        if local.name.as_deref() != Some(name) {
            return Err(io::Error::other(format!(
                "package name mismatch: found {}",
                local.name.as_deref().unwrap_or("<missing>")
            )));
        }
        if local.uuid != Some(entry.uuid) {
            return Err(io::Error::other(format!(
                "package UUID mismatch: found {}",
                local
                    .uuid
                    .map_or_else(|| "<missing>".into(), |id| id.to_string())
            )));
        }
        self.check_local_deps("deps", local.deps.clone(), entry.deps.as_ref())?;
        self.check_local_deps("weakdeps", local.weakdeps.clone(), entry.weakdeps.as_ref())
    }

    fn check_local_deps(
        &self,
        table: &str,
        mut declared: BTreeMap<String, Uuid>,
        links: Option<&Links>,
    ) -> io::Result<()> {
        let mut check = |name: &str, locked: Uuid| match declared.remove(name) {
            Some(id) if id == locked => Ok(()),
            Some(id) => Err(io::Error::other(format!(
                "[{table}] {name} UUID mismatch: project has {id}, Manifest has {locked}"
            ))),
            None => Err(io::Error::other(format!(
                "locked dependency {name} is missing from the local project's [{table}]"
            ))),
        };
        for (name, id) in self.lock.dependencies(links) {
            check(&name, id)?;
        }
        if let Some((name, id)) = declared.first_key_value() {
            return Err(io::Error::other(format!(
                "[{table}] {name}={id} is missing from the locked dependencies"
            )));
        }
        Ok(())
    }

    pub(crate) fn runtime_version(&self) -> io::Result<Release> {
        let raw = &self.lock.julia_version;
        let version = Release::parse(raw)?;
        if *raw != format!("1.12.{}", version.core[2]) {
            return Err(io::Error::other(format!(
                "{}: expected a stable Julia 1.12.x release, got {raw}",
                self.manifest.display()
            )));
        }
        if let Some(spec) = self.requirements.specs.get("julia") {
            spec.check("julia", &version)?;
        }
        Ok(version)
    }

    pub(crate) fn validate(
        self,
        version: &Release,
        stdlibs: &HashMap<String, Builtin>,
    ) -> io::Result<LockedEnvironment> {
        let packages = self
            .lock
            .validate(
                &self.requirements,
                version,
                stdlibs,
                self.manifest.parent().unwrap(),
            )
            .map_err(|e| io::Error::other(format!("{}: {e}", self.manifest.display())))?;
        Ok(LockedEnvironment {
            manifest: self.manifest,
            packages,
        })
    }
}

impl Manifest {
    fn dependencies(&self, links: Option<&Links>) -> BTreeMap<String, Uuid> {
        match links {
            Some(Links::Ids(ids)) => ids.clone(),
            // validate_entries has already checked that each name resolves uniquely.
            Some(Links::Names(names)) => names
                .iter()
                .map(|name| (name.clone(), self.deps[name][0].uuid))
                .collect(),
            None => BTreeMap::new(),
        }
    }

    fn validate(
        &self,
        project: &Requirements,
        version: &Release,
        stdlibs: &HashMap<String, Builtin>,
        manifest_dir: &Path,
    ) -> io::Result<BTreeMap<Uuid, LockedPackage>> {
        if !matches!(version.core, [1, 12, _])
            || Release::parse(&self.julia_version)?.core[..2] != version.core[..2]
        {
            return Err(io::Error::other(format!(
                "julia_version {} does not match Julia {version} or the supported 1.12 series",
                self.julia_version
            )));
        }
        if let Some(spec) = project.specs.get("julia") {
            spec.check("julia", version)?;
        }
        let mut packages = BTreeMap::new();
        for (name, group) in &self.deps {
            for entry in group {
                let uuid = entry.uuid;
                let direct = project.deps.get(name) == Some(&uuid)
                    || project.weakdeps.get(name) == Some(&uuid);
                let spec = if direct {
                    project.specs.get(name.as_str())
                } else {
                    None
                };
                let source =
                    entry.source(name, stdlibs.get(&uuid.to_string()), spec, manifest_dir)?;
                packages.insert(
                    uuid,
                    LockedPackage {
                        name: name.clone(),
                        source,
                        deps: self.dependencies(entry.deps.as_ref()),
                    },
                );
            }
        }
        for (name, uuid) in &project.deps {
            if !packages.get(uuid).is_some_and(|p| p.name == *name) {
                return Err(io::Error::other(format!(
                    "missing direct dependency {name}={uuid}"
                )));
            }
        }
        Ok(packages)
    }
}

impl ManifestEntry {
    fn source(
        &self,
        name: &str,
        builtin: Option<&Builtin>,
        spec: Option<&VersionSpec>,
        manifest_dir: &Path,
    ) -> io::Result<Source> {
        let release = self
            .version
            .as_deref()
            .map(Release::parse)
            .transpose()
            .map_err(|e| io::Error::other(format!("{name}: {e}")))?;
        if let Some(path) = &self.path {
            if builtin.is_some() {
                return Err(io::Error::other(format!(
                    "{name}: path {path:?} conflicts with bundled standard library"
                )));
            }
            if let Some(spec) = spec {
                spec.check(
                    name,
                    release
                        .as_ref()
                        .ok_or_else(|| io::Error::other(format!("missing version for {name}")))?,
                )?;
            }
            return Ok(Source::Local {
                root: manifest_dir.join(path),
            });
        }
        if let Some(stdlib) = builtin {
            if stdlib.name != name
                || self.url.is_some()
                || self.tree.is_some()
                || release
                    .as_ref()
                    .is_some_and(|v| v.to_string() != stdlib.version)
            {
                return Err(io::Error::other(format!(
                    "{name} does not match bundled {} {}",
                    stdlib.name, stdlib.version
                )));
            }
            if let Some(spec) = spec {
                spec.check(name, &Release::parse(&stdlib.version)?)?;
            }
            return Ok(Source::Stdlib);
        }
        let version =
            release.ok_or_else(|| io::Error::other(format!("missing version for {name}")))?;
        if let Some(spec) = spec {
            spec.check(name, &version)?;
        }
        let tree = self
            .tree
            .as_deref()
            .ok_or_else(|| io::Error::other(format!("missing git-tree-sha1 for {name}")))?;
        let origin = match &self.url {
            Some(url) => {
                if self.rev.as_deref().is_some_and(|rev| rev.trim().is_empty()) {
                    return Err(io::Error::other(format!("empty repo-rev for {name}")));
                }
                Origin::Git(GitSource {
                    subdir: self.subdir.clone(),
                    repository: repository(url, manifest_dir)
                        .map_err(|e| io::Error::other(format!("{name}: {e}")))?,
                })
            }
            None => Origin::Registered,
        };
        Ok(Source::Tree {
            origin,
            version,
            tree: tree.parse().map_err(io::Error::other)?,
        })
    }
}

// Julia 1.12 Pkg.Types.workspace_resolve_hash separates the sorted dependency
// and weak dependency lists with blank lines, then prints their VersionSpecs.
fn project_hash(root: &ProjectFile, project: &Requirements) -> String {
    let mut deps = project.deps.clone();
    if let (Some(name), Some(uuid)) = (&root.name, root.uuid) {
        deps.insert(name.clone(), uuid);
    }
    let mut hash = Sha1::new();
    for table in [&deps, &project.weakdeps] {
        for (name, uuid) in table {
            hash.update(format!("{name}={uuid}\n"));
        }
        hash.update(b"\n");
    }
    let names: BTreeSet<_> = deps.keys().chain(project.weakdeps.keys()).collect();
    for name in names {
        let spec = match project.specs.get(name.as_str()) {
            Some(spec) => spec.canonical(),
            None => "*".to_string(),
        };
        hash.update(format!("{name}={spec}\n"));
    }
    format!("{:x}", hash.finalize())
}
