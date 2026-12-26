use super::compat::project_ranges;
use super::registry::{Builtin, JULIA, Registry, Requirement};
use super::versions::Release;
use super::{LockKind, LockedVersion, Package, SolveTask, Upgrade};
use serde::{Deserialize, de::DeserializeOwned};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::{env, fs, io};
use uuid::Uuid;

mod inputs;
pub(super) mod locked;
mod sources;
pub(super) use inputs::{SourceChange, project_dirs};
pub(crate) use sources::Repo;
pub(super) use sources::{Declaration, relative};

pub(super) fn project_file(dir: &Path) -> Option<PathBuf> {
    ["JuliaProject.toml", "Project.toml"]
        .iter()
        .map(|f| dir.join(f))
        .find(|p| p.is_file())
}
pub(super) fn read_toml<T: DeserializeOwned>(file: &Path) -> io::Result<T> {
    let bytes =
        fs::read(file).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", file.display())))?;
    toml::from_slice(&bytes).map_err(|e| io::Error::other(format!("{}: {e}", file.display())))
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ProjectFile {
    name: Option<String>,
    uuid: Option<Uuid>,
    version: Option<String>,
    manifest: Option<PathBuf>,
    path: Option<String>,
    entryfile: Option<String>,
    deps: BTreeMap<String, Uuid>,
    weakdeps: BTreeMap<String, Uuid>,
    extras: BTreeMap<String, Uuid>,
    compat: BTreeMap<String, String>,
    targets: BTreeMap<String, Vec<String>>,
    sources: BTreeMap<String, sources::Declaration>,
    extensions: BTreeMap<String, Triggers>,
    workspace: Workspace,
    rgv: toml::Table,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Workspace {
    projects: Vec<PathBuf>,
}

pub(super) fn workspace_dirs(dir: &Path) -> io::Result<Vec<PathBuf>> {
    Ok(locked::workspace::collect(workspace_root(dir)?)?
        .into_keys()
        .collect())
}

pub(super) fn workspace_root(dir: &Path) -> io::Result<&Path> {
    #[derive(Default, Deserialize)]
    struct Membership {
        #[serde(default)]
        projects: Vec<PathBuf>,
    }
    #[derive(Deserialize)]
    struct Parent {
        #[serde(default)]
        workspace: Membership,
    }
    let home = env::home_dir().filter(|h| dir.starts_with(h));
    let mut root = dir;
    for parent in dir.ancestors().skip(1) {
        if home.as_ref().is_some_and(|h| !parent.starts_with(h)) {
            break;
        }
        if let Some(file) = project_file(parent) {
            let p: Parent = read_toml(&file)?;
            if p.workspace
                .projects
                .iter()
                .any(|member| parent.join(member).canonicalize().is_ok_and(|p| p == root))
            {
                root = parent;
            }
        }
    }
    Ok(root)
}

fn manifest_destination(dir: &Path, version: &Release, explicit: Option<&Path>) -> PathBuf {
    if let Some(file) = explicit {
        return dir.join(file);
    }
    let [major, minor, _] = version.core;
    if version.core >= [1, 10, 8]
        && let Some(file) = versioned_manifest(dir, major, minor)
    {
        return file;
    }
    ordinary_manifest(dir, version.core >= [1, 12, 0]).unwrap_or_else(|| {
        if dir.join("JuliaProject.toml").is_file() {
            dir.join("JuliaManifest.toml")
        } else {
            dir.join("Manifest.toml")
        }
    })
}

fn versioned_manifest(dir: &Path, major: u32, minor: u32) -> Option<PathBuf> {
    [
        format!("JuliaManifest-v{major}.{minor}.toml"),
        format!("Manifest-v{major}.{minor}.toml"),
    ]
    .into_iter()
    .map(|name| dir.join(name))
    .find(|p| p.is_file())
}

fn ordinary_manifest(dir: &Path, allow_app: bool) -> Option<PathBuf> {
    ["JuliaManifest.toml", "Manifest.toml"]
        .into_iter()
        .chain(allow_app.then_some("AppManifest.toml"))
        .map(|name| dir.join(name))
        .find(|p| p.is_file())
}

#[derive(Deserialize, PartialEq)]
#[serde(untagged)]
enum Links {
    Names(Vec<String>),
    Ids(BTreeMap<String, Uuid>),
}

#[derive(Deserialize, PartialEq)]
#[serde(untagged)]
enum RegistryRefs {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub(super) enum Triggers {
    One(String),
    Many(Vec<String>),
}

pub(super) fn validate_extensions(
    name: &str,
    extensions: &BTreeMap<String, Triggers>,
    declared: impl Fn(&str) -> bool,
) -> io::Result<()> {
    for (ext, triggers) in extensions {
        let names = match triggers {
            Triggers::One(dep) => std::slice::from_ref(dep),
            Triggers::Many(deps) => deps.as_slice(),
        };
        if names.is_empty() {
            return Err(io::Error::other(format!(
                "{name}: extension {ext} has no triggers"
            )));
        }
        for dep in names {
            if !declared(dep) {
                return Err(io::Error::other(format!(
                    "{name}: extension {ext} requires undeclared dependency {dep}"
                )));
            }
        }
    }
    Ok(())
}

#[derive(Deserialize, PartialEq)]
struct ManifestEntry {
    entryfile: Option<String>,
    uuid: Uuid,
    version: Option<String>,
    path: Option<String>,
    #[serde(rename = "repo-url")]
    url: Option<String>,
    #[serde(rename = "repo-rev")]
    rev: Option<String>,
    #[serde(rename = "repo-subdir")]
    subdir: Option<String>,
    #[serde(default)]
    pinned: bool,
    #[serde(rename = "git-tree-sha1")]
    tree: Option<String>,
    registries: Option<RegistryRefs>,
    deps: Option<Links>,
    weakdeps: Option<Links>,
    #[serde(default)]
    extensions: BTreeMap<String, Triggers>,
}
type Entries = BTreeMap<String, Vec<ManifestEntry>>;

fn check_links(links: &Links, weak: bool, entries: &Entries) -> io::Result<()> {
    match links {
        Links::Names(names) => {
            let mut seen = HashSet::new();
            for name in names {
                if !seen.insert(name) || entries.get(name).is_none_or(|v| v.len() != 1) {
                    return Err(io::Error::other(format!(
                        "missing, duplicated or ambiguous dependency {name} in manifest"
                    )));
                }
            }
        }
        Links::Ids(ids) if !weak => {
            for (name, id) in ids {
                if !entries
                    .get(name)
                    .is_some_and(|v| v.iter().any(|e| e.uuid == *id))
                {
                    return Err(io::Error::other(format!(
                        "missing dependency {name}={id} in manifest"
                    )));
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn manifest(path: &Path, builtins: &HashMap<String, Builtin>) -> io::Result<Entries> {
    let mut raw: toml::Table = match read_toml(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Entries::new()),
        other => other?,
    };
    let data = if raw.get("manifest_format").is_some_and(toml::Value::is_str) {
        if let Some(v) = raw.get("julia_version") {
            Release::parse(
                v.as_str()
                    .ok_or_else(|| io::Error::other("invalid julia_version in manifest"))?,
            )?;
        }
        let fmt = Release::parse(raw["manifest_format"].as_str().unwrap())?;
        if !matches!(fmt.core[0], 1 | 2) {
            return Err(io::Error::other("unknown Julia manifest format"));
        }
        raw.remove("deps")
            .unwrap_or_else(|| toml::Value::Table(toml::Table::new()))
    } else {
        toml::Value::Table(raw)
    };
    let entries: Entries = data.try_into().map_err(io::Error::other)?;
    validate_entries(&entries, |entry| {
        entry.version.is_some() && !builtins.contains_key(&entry.uuid.to_string())
    })?;
    Ok(entries)
}

fn locked_versions(
    entries: &Entries,
    builtins: &HashMap<String, Builtin>,
) -> io::Result<Vec<LockedVersion>> {
    let mut locked = Vec::new();
    for (name, group) in entries {
        for e in group {
            let uuid = e.uuid.to_string();
            if let Some(v) = e.version.as_deref().or(e.path.as_ref().map(|_| "0.0.0")) {
                let version = Release::parse(v)?.to_string();
                if !builtins.contains_key(&uuid) {
                    locked.push(LockedVersion {
                        kind: if e.pinned {
                            LockKind::Pinned {
                                tree: e.tree.clone(),
                            }
                        } else {
                            LockKind::Ordinary
                        },
                        package: Package {
                            uuid,
                            name: name.clone(),
                        },
                        git_tree: e
                            .url
                            .as_ref()
                            .and(e.tree.as_deref())
                            .map(str::to_ascii_lowercase),
                        version,
                    });
                }
            }
        }
    }
    Ok(locked)
}

fn invalid_subdir(dir: &str) -> bool {
    dir.chars().any(char::is_control)
        || dir.contains('\\')
        || dir.split('/').any(|c| matches!(c, "" | "." | ".."))
}

fn validate_entries(
    entries: &Entries,
    accepts_pin: impl Fn(&ManifestEntry) -> bool,
) -> io::Result<()> {
    let mut seen = HashSet::new();
    for (name, group) in entries {
        for e in group {
            if e.pinned && !accepts_pin(e) {
                return Err(io::Error::other(format!(
                    "{name} ({}) uses an unsupported pin",
                    e.uuid
                )));
            }
            if e.rev.is_some() && e.url.is_none() {
                return Err(io::Error::other(format!(
                    "repo-rev without repo-url for {name}"
                )));
            }
            if let Some(dir) = &e.subdir
                && (e.url.is_none() || invalid_subdir(dir))
            {
                return Err(io::Error::other(format!(
                    "invalid repo-subdir {dir:?} for {name}: expected a relative directory and repo-url"
                )));
            }
            if let Some(path) = &e.path {
                if path.is_empty() || Path::new(path).is_absolute() {
                    return Err(io::Error::other(format!(
                        "{name} ({}): expected a nonempty relative path, got {path:?}",
                        e.uuid
                    )));
                }
                if e.tree.is_some() {
                    return Err(io::Error::other(format!(
                        "{name} ({}): path {path:?} conflicts with git-tree-sha1",
                        e.uuid
                    )));
                }
            }
            if e.url.is_some() && e.path.is_some() {
                return Err(io::Error::other(format!(
                    "path conflicts with repo-url for {name}"
                )));
            }
            if !seen.insert(e.uuid) {
                return Err(io::Error::other(format!(
                    "duplicate UUID {} in manifest",
                    e.uuid
                )));
            }
            if e.tree
                .as_ref()
                .is_some_and(|s| s.len() != 40 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return Err(io::Error::other(format!(
                    "invalid git-tree-sha1 for {name} in manifest"
                )));
            }
            validate_extensions(name, &e.extensions, |dep| {
                e.deps.iter().chain(&e.weakdeps).any(|links| match links {
                    Links::Names(names) => names.iter().any(|name| name == dep),
                    Links::Ids(ids) => ids.contains_key(dep),
                })
            })?;
            for (links, weak) in [(&e.deps, false), (&e.weakdeps, true)] {
                if let Some(links) = links {
                    check_links(links, weak, entries).map_err(|err| match &e.path {
                        Some(path) => {
                            io::Error::other(format!("{name} ({}) at path {path:?}: {err}", e.uuid))
                        }
                        None => err,
                    })?;
                }
            }
        }
    }
    Ok(())
}

fn project_metadata(dir: &Path) -> io::Result<ProjectFile> {
    let path = project_file(dir).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("{}: no Julia project file", dir.display()),
        )
    })?;
    let mut p: ProjectFile = read_toml(&path)?;
    validate_project(&mut p)
        .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
    Ok(p)
}

pub(super) fn write_destination(dir: &Path, version: &Release) -> io::Result<PathBuf> {
    let dir = workspace_root(dir)?;
    let project = project_metadata(dir)?;
    Ok(manifest_destination(
        dir,
        version,
        project.manifest.as_deref(),
    ))
}

fn validate_project(p: &mut ProjectFile) -> io::Result<()> {
    if let Some(v) = &p.version {
        Release::parse(v)?;
    }
    p.deps.retain(|name, id| p.weakdeps.get(name) != Some(id));
    for table in [&p.deps, &p.weakdeps, &p.extras] {
        if table.values().collect::<HashSet<_>>().len() != table.len() {
            return Err(io::Error::other(
                "two dependencies in the same project table share a UUID",
            ));
        }
    }
    let listed = |name: &str| {
        p.deps.contains_key(name) || p.weakdeps.contains_key(name) || p.extras.contains_key(name)
    };
    for names in p.targets.values() {
        if names.iter().collect::<HashSet<_>>().len() != names.len()
            || names.iter().any(|n| !listed(n))
        {
            return Err(io::Error::other(
                "duplicate or undeclared dependency in project targets",
            ));
        }
    }
    for name in p.compat.keys() {
        if name != "julia" && !listed(name) {
            return Err(io::Error::other(format!(
                "compat for undeclared dependency {name}"
            )));
        }
    }
    Ok(())
}

impl ProjectFile {
    fn requirements(&self) -> io::Result<Vec<Requirement>> {
        let mut specs = HashMap::new();
        for (name, raw) in &self.compat {
            specs.insert(name.as_str(), project_ranges(raw)?);
        }
        let ranges = |name: &str| specs.get(name).cloned().unwrap_or_else(|| vec!["*".into()]);
        let mut reqs = vec![Requirement {
            uuid: JULIA.into(),
            optional: false,
            spec: ranges("julia"),
        }];
        for (table, optional) in [(&self.deps, false), (&self.weakdeps, true)] {
            for (name, id) in table {
                reqs.push(Requirement {
                    uuid: id.to_string(),
                    optional,
                    spec: ranges(name),
                });
            }
        }
        Ok(reqs)
    }
}

pub(super) fn load(
    dir: &Path,
    version: &Release,
    registry: Registry,
    update: Option<Upgrade>,
) -> io::Result<SolveTask> {
    ProjectSet::read(dir)?.load(version, registry, update)
}

pub(super) struct ProjectSet<'a> {
    root: &'a Path,
    projects: locked::workspace::Projects,
    git: Option<(Repo, super::GitPackage)>,
}

impl<'a> ProjectSet<'a> {
    pub(super) fn read(dir: &'a Path) -> io::Result<Self> {
        let root = workspace_root(dir)?;
        Ok(Self {
            root,
            projects: locked::workspace::collect(root)?,
            git: None,
        })
    }

    pub(super) fn directories(&self) -> impl Iterator<Item = &Path> {
        self.projects.keys().map(PathBuf::as_path)
    }

    pub(super) fn precompile_roots(&self, dir: &Path) -> (Option<Uuid>, &BTreeMap<String, Uuid>) {
        let project = &self.projects[dir];
        (
            project.uuid.filter(|_| project.name.is_some()),
            &project.deps,
        )
    }

    pub(super) fn member_ids(&self, name: &str) -> impl Iterator<Item = Uuid> {
        self.projects
            .values()
            .filter(move |p| p.name.as_deref() == Some(name))
            .filter_map(|p| p.uuid)
    }

    pub(super) fn replace(&mut self, dir: &Path, bytes: &[u8]) -> io::Result<()> {
        let mut project: ProjectFile = toml::from_slice(bytes).map_err(io::Error::other)?;
        validate_project(&mut project)?;
        *self
            .projects
            .get_mut(dir)
            .ok_or_else(|| io::Error::other("project left workspace"))? = project;
        Ok(())
    }

    pub(super) fn load(
        &self,
        version: &Release,
        mut registry: Registry,
        update: Option<Upgrade>,
    ) -> io::Result<SolveTask> {
        let root = self.root;
        let projects = &self.projects;
        let p = &projects[root];
        let destination = manifest_destination(root, version, p.manifest.as_deref());
        let base = destination.parent().unwrap();
        let mut reqs = Vec::new();
        let entries = manifest(&destination, registry.builtins())?;
        let mut packages =
            sources::Packages::new(base, &entries, registry.git.as_ref(), update.as_ref(), self);
        for (dir, project) in projects {
            reqs.extend(project.requirements()?);
            if let (Some(name), Some(id)) = (&project.name, project.uuid) {
                packages.add(
                    name,
                    id,
                    sources::Declaration::Path {
                        path: dir.canonicalize()?,
                    },
                )?;
                reqs.push(Requirement {
                    uuid: id.to_string(),
                    optional: false,
                    spec: vec!["*".into()],
                });
            } else {
                for (name, id, source) in project.declarations(dir)? {
                    if project.deps.contains_key(name) {
                        packages.add(name, id, source)?;
                    }
                }
            }
        }
        packages.include_locked(&reqs)?;
        let locked = locked_versions(&entries, registry.builtins())?;
        let git_refs = packages.git_refs;
        registry.set_fixed(packages.fixed)?;
        let mut dependencies = registry.encode(reqs)?;
        if projects.len() > 1 {
            for edge in &mut dependencies.edges {
                let name = if edge.package.uuid == JULIA {
                    "julia"
                } else {
                    &edge.package.name
                };
                let constraints = projects
                    .iter()
                    .filter_map(|(dir, p)| {
                        p.compat
                            .get(name)
                            .map(|range| format!("{} requires {name} {range}", dir.display()))
                    })
                    .collect::<Vec<_>>();
                if !constraints.is_empty() {
                    edge.compat = constraints.join(", ");
                }
            }
        }
        Ok(SolveTask {
            git_refs,
            project: p.name.clone().unwrap_or_else(|| "project".into()),
            julia: version.to_string(),
            locked,
            update,
            dependencies,
            registry: registry.into(),
        })
    }
}
