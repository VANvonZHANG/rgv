use super::{
    Builtin, Entries, Links, ManifestEntry, ProjectFile, RegistryRefs, Release,
    manifest_destination, project_metadata, read_toml, validate_entries,
};
use compat::VersionSpec;
pub(in crate::resolver) use compat::narrow_compat;
use gix_hash::ObjectId;
use serde::Deserialize;
use sha1::{Digest, Sha1};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use uuid::Uuid;

mod compat;
mod refresh;
pub(in crate::resolver) use refresh::current_manifest;
pub(super) mod workspace;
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

impl LockedPackage {
    pub(in crate::resolver) fn check_git(
        &self,
        uuid: Uuid,
        version: &Release,
        root: &Path,
    ) -> io::Result<()> {
        let project = project_metadata(root)?;
        if project.name.as_ref() != Some(&self.name)
            || project.uuid != Some(uuid)
            || Release::parse(project.version.as_deref().unwrap_or("0.0.0"))? != *version
            || project.deps != self.deps
        {
            return Err(io::Error::other(format!(
                "{} ({uuid}): locked identity, version or dependencies differ from the Git tree",
                self.name
            )));
        }
        Ok(())
    }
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

pub(super) fn repository(raw: &str, manifest_dir: &Path) -> io::Result<String> {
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
struct RegistryEntry {
    uuid: Uuid,
    #[serde(rename = "url")]
    _url: Option<String>,
}

#[derive(Deserialize)]
struct Manifest {
    manifest_format: String,
    julia_version: String,
    project_hash: String,
    #[serde(default)]
    registries: BTreeMap<String, RegistryEntry>,
    #[serde(default)]
    deps: Entries,
}

pub(crate) struct LockedProject {
    pub(crate) manifest: PathBuf,
    requirements: Requirements,
    lock: Manifest,
}

pub(crate) fn read(dir: &Path) -> io::Result<LockedProject> {
    read_for(dir, &Release::parse("1.12")?)
}

pub(in crate::resolver) fn check_julia(dir: &Path, version: &Release) -> io::Result<()> {
    let projects = workspace::collect(super::workspace_root(dir)?)?;
    check_compat(&projects, version, "--julia")
}

fn check_compat(projects: &Projects, version: &Release, selector: &str) -> io::Result<()> {
    for (member, project) in projects {
        if let Some(raw) = project.compat.get("julia") {
            let spec = VersionSpec::parse(raw).map_err(|e| {
                io::Error::other(format!("{}: [compat] julia: {e}", member.display()))
            })?;
            spec.check("Julia", version).map_err(|e| {
                io::Error::other(format!(
                    "{}: {e}. Select a compatible version with {selector}",
                    member.display()
                ))
            })?;
        }
    }
    Ok(())
}

pub(in crate::resolver) struct JuliaTarget {
    pub version: Release,
    pub lock: Option<LockedProject>,
}

fn workspace_pin(projects: &Projects) -> io::Result<Option<Release>> {
    let mut pin = None;
    for (member, project) in projects {
        if let Some(value) = project.rgv.get("julia") {
            let raw = value.as_str().ok_or_else(|| {
                io::Error::other(format!(
                    "{}: [rgv] julia must be an exact release string, got {value}",
                    member.display()
                ))
            })?;
            let version = Release::parse_exact(raw)
                .map_err(|e| io::Error::other(format!("{}: [rgv] julia: {e}", member.display())))?;
            if let Some(prior) = pin
                && prior != version
            {
                return Err(io::Error::other(format!(
                    "{}: conflicting workspace Julia pins {prior} and {version}",
                    member.display()
                )));
            }
            pin = Some(version);
        }
    }
    Ok(pin)
}

pub(in crate::resolver) fn pinned_julia(
    dir: &Path,
    check_lock: bool,
) -> io::Result<Option<JuliaTarget>> {
    let root = super::workspace_root(dir)?;
    let projects = workspace::collect(root)?;
    let Some(version) = workspace_pin(&projects)? else {
        return Ok(None);
    };
    pinned_target(root, &projects, version, check_lock).map(Some)
}

fn pinned_target(
    root: &Path,
    projects: &Projects,
    version: Release,
    check_lock: bool,
) -> io::Result<JuliaTarget> {
    check_compat(projects, &version, "[rgv] julia")?;
    let explicit = projects[root].manifest.as_deref();
    let path = manifest_destination(root, &version, explicit);
    let lock = if (!check_lock || explicit.is_none()) && !path.try_exists()? {
        None
    } else {
        let selected = manifest_release(&path)?;
        if selected != version {
            return Err(io::Error::other(format!(
                "{}: julia_version {selected} conflicts with pinned Julia {version}",
                path.display()
            )));
        }
        check_lock
            .then(|| checked_lock(root, projects, path, &version))
            .transpose()?
    };
    Ok(JuliaTarget { version, lock })
}

pub(in crate::resolver) fn read_for_install(dir: &Path) -> io::Result<JuliaTarget> {
    target_for(dir, true)
}

pub(in crate::resolver) fn target_for(dir: &Path, check_lock: bool) -> io::Result<JuliaTarget> {
    let hint = |e: io::Error| {
        io::Error::other(format!(
            "{e}. Specify a release with rgv julia install VERSION"
        ))
    };
    let dir = dir.canonicalize().map_err(hint)?;
    let root = super::workspace_root(&dir)?;
    let projects = workspace::collect(root).map_err(hint)?;
    if let Some(version) = workspace_pin(&projects)? {
        return pinned_target(root, &projects, version, check_lock);
    }
    let (path, version) =
        install_manifest(root, projects[root].manifest.as_deref()).map_err(hint)?;
    check_compat(&projects, &version, "rgv julia install VERSION")?;
    let lock = check_lock
        .then(|| checked_lock(root, &projects, path, &version))
        .transpose()?;
    Ok(JuliaTarget { version, lock })
}

fn checked_lock(
    root: &Path,
    projects: &Projects,
    path: PathBuf,
    version: &Release,
) -> io::Result<LockedProject> {
    let lock: Manifest = read_toml(&path)?;
    if lock.julia_version != version.to_string() {
        return Err(io::Error::other("Manifest changed during Julia selection"));
    }
    LockedProject {
        manifest: path,
        requirements: Requirements::from_projects(projects)?,
        lock,
    }
    .classify(version, projects, &projects[root])?
    .require_current()
}

fn manifest_release(path: &Path) -> io::Result<Release> {
    #[derive(Deserialize)]
    struct Header {
        julia_version: String,
    }
    let header: Header = read_toml(path)?;
    Release::parse_exact(&header.julia_version)
        .map_err(|e| io::Error::other(format!("{}: julia_version: {e}", path.display())))
}

fn install_manifest(root: &Path, explicit: Option<&Path>) -> io::Result<(PathBuf, Release)> {
    if let Some(explicit) = explicit {
        let path = root.join(explicit);
        let version = manifest_release(&path)?;
        return Ok((path, version));
    }
    let mut selected = None;
    if let Some(path) = super::ordinary_manifest(root, true) {
        let version = manifest_release(&path)?;
        if manifest_destination(root, &version, None) == path {
            selected = Some((path, version));
        }
    }
    for entry in std::fs::read_dir(root)? {
        let path = entry?.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(series) = name
            .strip_prefix("Julia")
            .unwrap_or(name)
            .strip_prefix("Manifest-v")
            .and_then(|s| s.strip_suffix(".toml"))
            .and_then(|s| Release::parse(s).ok())
        else {
            continue;
        };
        let [major, minor, _] = series.core;
        if super::versioned_manifest(root, major, minor).as_ref() != Some(&path) {
            continue;
        }
        let version = manifest_release(&path)?;
        if manifest_destination(root, &version, None) != path {
            return Err(io::Error::other(format!(
                "{} does not match julia_version {version}",
                path.display()
            )));
        }
        if let Some((_, prior)) = selected {
            return Err(io::Error::other(format!(
                "ambiguous Julia releases {prior} and {version}"
            )));
        }
        selected = Some((path, version));
    }
    selected.ok_or_else(|| io::Error::other(format!("missing Manifest in {}", root.display())))
}

pub(in crate::resolver) enum RestoreState {
    Current(LockedProject),
    Missing(PathBuf),
    Stale(LockedProject, String),
}

impl RestoreState {
    pub(in crate::resolver) fn require_current(self) -> io::Result<LockedProject> {
        match self {
            Self::Current(project) => Ok(project),
            Self::Stale(project, reason) => Err(io::Error::other(format!(
                "{}: stale {reason}",
                project.manifest.display()
            ))),
            Self::Missing(path) => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("missing Manifest at {}", path.display()),
            )),
        }
    }
}

pub(crate) fn read_for(dir: &Path, version: &Release) -> io::Result<LockedProject> {
    read_state(dir, version, None)?.require_current()
}

#[cfg(test)]
pub(in crate::resolver) fn hash_for(dir: &Path, version: &Release) -> io::Result<String> {
    super::ProjectSet::read(dir)?.hash(version)
}

impl super::ProjectSet<'_> {
    pub(in crate::resolver) fn hash(&self, version: &Release) -> io::Result<String> {
        let dir = self.root;
        let projects = &self.projects;
        project_hash(
            &projects[dir],
            &Requirements::from_projects(projects)?,
            version,
            manifest_destination(dir, version, projects[dir].manifest.as_deref())
                .parent()
                .unwrap(),
        )
    }
}

#[cfg(test)]
pub(in crate::resolver) fn validate_bytes(
    dir: &Path,
    version: &Release,
    stdlibs: &HashMap<String, Builtin>,
    bytes: &[u8],
) -> io::Result<LockedEnvironment> {
    read_state(dir, version, Some(bytes))?
        .require_current()?
        .validate(version, stdlibs)
}

pub(in crate::resolver) fn read_state(
    dir: &Path,
    version: &Release,
    candidate: Option<&[u8]>,
) -> io::Result<RestoreState> {
    super::ProjectSet::read(dir)?.state(version, candidate)
}

impl super::ProjectSet<'_> {
    pub(in crate::resolver) fn state(
        &self,
        version: &Release,
        candidate: Option<&[u8]>,
    ) -> io::Result<RestoreState> {
        let dir = self.root;
        let projects = &self.projects;
        let project = &projects[dir];
        let requirements = Requirements::from_projects(projects)?;
        let manifest = manifest_destination(dir, version, project.manifest.as_deref());
        let lock = match candidate {
            Some(bytes) => toml::from_slice(bytes).map_err(io::Error::other)?,
            None => match read_toml(&manifest) {
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    return Ok(RestoreState::Missing(manifest));
                }
                result => result?,
            },
        };
        LockedProject {
            manifest,
            requirements,
            lock,
        }
        .classify(version, projects, project)
    }
}

pub(in crate::resolver) fn snapshot(
    dir: &Path,
    version: &Release,
) -> io::Result<Option<LockedProject>> {
    Ok(match read_state(dir, version, None)? {
        RestoreState::Current(p) | RestoreState::Stale(p, _) => Some(p),
        RestoreState::Missing(_) => None,
    })
}

impl LockedProject {
    pub(in crate::resolver) fn changed(&self, before: Option<&Self>) -> BTreeSet<Uuid> {
        self.lock
            .deps
            .iter()
            .flat_map(|(name, group)| {
                let old = before.and_then(|p| p.lock.deps.get(name));
                group
                    .iter()
                    .filter(move |e| !old.is_some_and(|v| v.contains(e)))
                    .map(|e| e.uuid)
            })
            .collect()
    }

    pub(in crate::resolver) fn extensions(&self) -> BTreeMap<Uuid, Vec<Vec<Uuid>>> {
        use super::Triggers;
        let mut groups = BTreeMap::new();
        for entry in self
            .lock
            .deps
            .values()
            .flatten()
            .filter(|e| !e.extensions.is_empty())
        {
            let mut dependencies = self.lock.dependencies(entry.deps.as_ref());
            dependencies.extend(self.lock.dependencies(entry.weakdeps.as_ref()));
            for triggers in entry.extensions.values() {
                let names = match triggers {
                    Triggers::One(name) => std::slice::from_ref(name),
                    Triggers::Many(names) => names,
                };
                let ids = names.iter().map(|name| dependencies[name]).collect();
                groups.entry(entry.uuid).or_insert_with(Vec::new).push(ids);
            }
        }
        groups
    }

    fn classify(
        self,
        version: &Release,
        projects: &Projects,
        root: &ProjectFile,
    ) -> io::Result<RestoreState> {
        let context = |e| io::Error::other(format!("{}: {e}", self.manifest.display()));
        self.lock.check_structure(version).map_err(context)?;
        if self.lock.project_hash
            != project_hash(
                root,
                &self.requirements,
                version,
                self.manifest.parent().unwrap(),
            )?
        {
            return Ok(RestoreState::Stale(
                self,
                "project_hash, check the project's dependencies and [compat]".into(),
            ));
        }
        if let Err(reason) =
            workspace::check_members(projects, &self.lock, self.manifest.parent().unwrap())
        {
            return Ok(RestoreState::Stale(self, reason.to_string()));
        }
        if let Some(reason) = self.source_drift(projects, version).map_err(context)? {
            return Ok(RestoreState::Stale(self, reason));
        }
        Ok(RestoreState::Current(self))
    }

    fn source_drift(&self, projects: &Projects, version: &Release) -> io::Result<Option<String>> {
        for (name, (id, source)) in &self.requirements.sources {
            let entry = self
                .lock
                .deps
                .get(name)
                .into_iter()
                .flatten()
                .find(|e| e.uuid == *id);
            if entry.is_none() && !self.requirements.deps.contains_key(name) {
                continue;
            }
            if !entry.is_some_and(|e| source.matches(e, self.manifest.parent().unwrap())) {
                return Ok(Some(format!(
                    "[sources] {name} ({id}) does not match the locked source"
                )));
            }
        }
        let mut invalid = None;
        for (name, group) in &self.lock.deps {
            for entry in group {
                if let Some(path) = &entry.path {
                    let context = |reason: &str| {
                        format!("{name} ({}) at path {path:?}: {reason}", entry.uuid)
                    };
                    match self.check_local(name, entry, path, projects, version) {
                        Ok(Some(reason)) => return Ok(Some(context(&reason))),
                        Ok(None) => {}
                        Err(err) => {
                            // A later declaration may replace this path in the new graph.
                            invalid
                                .get_or_insert_with(|| io::Error::other(context(&err.to_string())));
                        }
                    }
                }
            }
        }
        invalid.map_or(Ok(None), Err)
    }

    fn check_local(
        &self,
        name: &str,
        entry: &ManifestEntry,
        path: &str,
        projects: &Projects,
        julia: &Release,
    ) -> io::Result<Option<String>> {
        let root = self.manifest.parent().unwrap().join(path);
        if !root.is_dir() {
            return Err(io::Error::other("missing local package directory"));
        }
        let root = root.canonicalize()?;
        let external;
        let local = match projects.get(&root) {
            Some(member) => member,
            None => {
                external = project_metadata(&root)?;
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
        for (table, declared, links) in [
            ("deps", &local.deps, &entry.deps),
            ("weakdeps", &local.weakdeps, &entry.weakdeps),
        ] {
            if let Err(reason) = self.check_local_deps(table, declared.clone(), links.as_ref()) {
                return Ok(Some(reason.to_string()));
            }
        }
        let current = Release::parse(local.version.as_deref().unwrap_or("0.0.0"))?;
        let locked = Release::parse(entry.version.as_deref().unwrap_or("0.0.0"))?;
        if current != locked {
            return Ok(Some(format!(
                "local version {current} differs from {locked}"
            )));
        }
        if local.path.as_ref().or(local.entryfile.as_ref()) != entry.entryfile.as_ref() {
            return Ok(Some("local entryfile changed".into()));
        }
        if local.extensions != entry.extensions {
            return Ok(Some("local [extensions] changed".into()));
        }
        for (dep, raw) in &local.compat {
            let spec = VersionSpec::parse(raw)?;
            let selected = if dep == "julia" {
                julia.clone()
            } else {
                let Some(id) = local.deps.get(dep).or_else(|| local.weakdeps.get(dep)) else {
                    continue;
                };
                let Some(target) = self
                    .lock
                    .deps
                    .get(dep)
                    .into_iter()
                    .flatten()
                    .find(|e| e.uuid == *id)
                else {
                    continue;
                };
                let Some(version) = target.version.as_deref() else {
                    continue;
                };
                Release::parse(version)?
            };
            if let Err(reason) = spec.check(dep, &selected) {
                return Ok(Some(reason.to_string()));
            }
        }
        for (dep, id, source) in local.declarations(&root)? {
            if let Some(target) = self
                .lock
                .deps
                .get(dep)
                .into_iter()
                .flatten()
                .find(|e| e.uuid == id)
                && !source.matches(target, self.manifest.parent().unwrap())
            {
                return Ok(Some(format!("[sources] {dep} changed")));
            }
        }
        Ok(None)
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
        &self,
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
            manifest: self.manifest.clone(),
            packages,
        })
    }
}

pub(in crate::resolver) fn manifest_format(version: &Release) -> io::Result<&'static str> {
    match version.core {
        [1, 12, _] => Ok("2.0"),
        [1, 13, _] => Ok("2.1"),
        _ => Err(io::Error::other(format!(
            "native Manifests require Julia 1.12 or 1.13, got {version}"
        ))),
    }
}

impl Manifest {
    fn check_structure(&self, series: &Release) -> io::Result<()> {
        self.check_format(series)?;
        if self.project_hash.len() != 40
            || !self.project_hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(io::Error::other("invalid project_hash"));
        }
        if Release::parse(&self.julia_version)?.core[..2] != series.core[..2] {
            return Err(io::Error::other(format!(
                "julia_version {} does not match Julia {series}",
                self.julia_version
            )));
        }
        for name in self.deps.keys() {
            if matches!(name.as_str(), "" | "." | "..") || name.contains(['/', '\\', '\0']) {
                return Err(io::Error::other(format!("invalid package name {name:?}")));
            }
        }
        validate_entries(&self.deps, |entry| {
            entry.version.is_some()
                && entry.tree.is_some()
                && entry.path.is_none()
                && entry.url.is_none()
        })
    }

    fn check_format(&self, version: &Release) -> io::Result<()> {
        let format = manifest_format(version)?;
        if self.manifest_format != format {
            return Err(io::Error::other(format!(
                "Julia {version} locked installs require manifest_format {format}, got {}",
                self.manifest_format
            )));
        }
        let mut ids = BTreeSet::new();
        for (name, registry) in &self.registries {
            if format != "2.1" || name.trim().is_empty() || !ids.insert(registry.uuid) {
                return Err(io::Error::other(format!(
                    "invalid registry {name:?} ({})",
                    registry.uuid
                )));
            }
        }
        for (name, group) in &self.deps {
            for entry in group {
                let refs = match &entry.registries {
                    None => continue,
                    Some(RegistryRefs::One(id)) => std::slice::from_ref(id),
                    Some(RegistryRefs::Many(ids)) => ids.as_slice(),
                };
                if refs.is_empty()
                    || entry.tree.is_none()
                    || entry.url.is_some()
                    || entry.path.is_some()
                {
                    return Err(io::Error::other(format!(
                        "{name}: invalid registries field"
                    )));
                }
                for id in refs {
                    if !self.registries.contains_key(id) {
                        return Err(io::Error::other(format!("{name}: unknown registry {id:?}")));
                    }
                }
            }
        }
        Ok(())
    }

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
            if packages.get(uuid).is_none_or(|p| p.name != *name) {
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
fn project_hash(
    root: &ProjectFile,
    project: &Requirements,
    version: &Release,
    base: &Path,
) -> io::Result<String> {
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
    if version.core >= [1, 13, 0] && !project.sources.is_empty() {
        hash.update(b"\n");
        for (name, (_, source)) in &project.sources {
            hash.update(format!("{name}={}\n", source.hash_record(base)?));
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}
