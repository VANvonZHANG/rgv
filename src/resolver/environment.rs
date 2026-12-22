use super::compat::project_ranges;
use super::registry::{Builtin, JULIA, Registry, Requirement};
use super::versions::Release;
use super::{LockKind, LockedVersion, NamedUpgrade, Package, SolveTask};
use serde::{Deserialize, de::DeserializeOwned};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::{env, fs, io};
use uuid::Uuid;

pub(super) mod locked;
mod sources;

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
    deps: BTreeMap<String, Uuid>,
    weakdeps: BTreeMap<String, Uuid>,
    extras: BTreeMap<String, Uuid>,
    compat: BTreeMap<String, String>,
    targets: BTreeMap<String, Vec<String>>,
    sources: BTreeMap<String, sources::Declaration>,
    workspace: Workspace,
    rgv: toml::Table,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Workspace {
    projects: Vec<PathBuf>,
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

#[derive(Deserialize)]
#[serde(untagged)]
enum Links {
    Names(Vec<String>),
    Ids(BTreeMap<String, Uuid>),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RegistryRefs {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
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

#[derive(Deserialize)]
struct ManifestEntry {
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
                if !seen.insert(name) || !entries.get(name).is_some_and(|v| v.len() == 1) {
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

fn manifest(
    path: &Path,
    builtins: &HashMap<String, Builtin>,
    packages: &mut sources::Packages,
) -> io::Result<Vec<LockedVersion>> {
    let mut raw: toml::Table = match read_toml(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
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
    let mut locked = Vec::new();
    for (name, group) in entries {
        for e in group {
            if let Some(local) = &e.path {
                if e.tree.is_some() || local.is_empty() || Path::new(local).is_absolute() {
                    return Err(io::Error::other(format!(
                        "{name}: invalid local path in Manifest"
                    )));
                }
                let base = path.parent().unwrap();
                if !packages.fixed.contains_key(&e.uuid.to_string()) {
                    let root = base.join(local).canonicalize().map_err(|err| {
                        io::Error::other(format!("{name}: missing path {local}: {err}"))
                    })?;
                    packages.add(&name, e.uuid, root, base)?;
                }
            }
            if e.url.is_some() {
                return Err(io::Error::other(format!(
                    "{name} ({}) uses an unsupported Git source for dependency previews",
                    e.uuid
                )));
            }
            let uuid = e.uuid.to_string();
            if let Some(v) = &e.version {
                let version = Release::parse(v)?.to_string();
                if !builtins.contains_key(&uuid) {
                    locked.push(LockedVersion {
                        kind: if e.pinned {
                            LockKind::Pinned { tree: e.tree }
                        } else {
                            LockKind::Ordinary
                        },
                        package: Package {
                            uuid,
                            name: name.clone(),
                        },
                        version,
                    });
                }
            }
        }
    }
    Ok(locked)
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
                && (e.url.is_none()
                    || dir.chars().any(char::is_control)
                    || dir.contains('\\')
                    || dir.split('/').any(|c| matches!(c, "" | "." | "..")))
            {
                return Err(io::Error::other(format!(
                    "invalid repo-subdir {dir:?} for {name}: expected a relative directory and repo-url"
                )));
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
    let project = read_project(dir, version)?;
    Ok(manifest_destination(
        dir,
        version,
        project.manifest.as_deref(),
    ))
}

fn read_project(dir: &Path, version: &Release) -> io::Result<ProjectFile> {
    let p = project_metadata(dir)?;
    if !p.workspace.projects.is_empty()
        || (version.core >= [1, 12, 0] && workspace_root(dir)? != dir)
    {
        return Err(io::Error::other(
            "workspace projects are outside this resolver's supported inputs",
        ));
    }
    Ok(p)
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
    mut registry: Registry,
    update: Option<NamedUpgrade>,
) -> io::Result<SolveTask> {
    let p = read_project(dir, version)?;
    let destination = manifest_destination(dir, version, p.manifest.as_deref());
    let base = destination.parent().unwrap();
    let mut reqs = p.requirements()?;
    let mut packages = sources::Packages::default();
    if let (Some(name), Some(id)) = (&p.name, p.uuid) {
        packages.add(name, id, dir.canonicalize()?, base)?;
        reqs.push(Requirement {
            uuid: id.to_string(),
            optional: false,
            spec: vec!["*".into()],
        });
    }
    for (name, id, path) in p.paths(dir)? {
        packages.add(name, id, path, base)?;
    }
    let locked = manifest(&destination, registry.builtins(), &mut packages)?;
    registry.set_fixed(packages.fixed)?;
    Ok(SolveTask {
        project: p.name.unwrap_or_else(|| "project".into()),
        julia: version.to_string(),
        locked,
        update,
        dependencies: registry.encode(reqs)?,
        registry: registry.into(),
    })
}
