use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
))]
pub(super) mod snapshot;

use super::versions::{Interval, Release};
use super::{Edge, Links, Package, Requirements, SelectedPackage, Source};
use serde::{Deserialize, de::DeserializeOwned};

const GENERAL: &str = "23338594-aafe-5451-b93e-139f81909106";
pub(super) const JULIA: &str = "1222c4b2-2114-5bfd-aeef-88e4692bbb3e";

fn invalid_data(path: &Path, error: impl std::fmt::Display) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{}: {error}", path.display()),
    )
}

fn parse<T: DeserializeOwned>(data: &[u8], path: &Path) -> io::Result<T> {
    toml::from_slice(data).map_err(|error| invalid_data(path, error))
}

fn relative(path: &Path) -> io::Result<&Path> {
    if path
        .components()
        .all(|p| matches!(p, Component::CurDir | Component::Normal(_)))
    {
        Ok(path)
    } else {
        Err(io::Error::other(format!(
            "expected relative registry path: {}",
            path.display()
        )))
    }
}

#[derive(Deserialize)]
struct Entry {
    name: String,
    path: PathBuf,
}
#[derive(Deserialize)]
struct Index {
    name: String,
    uuid: String,
    packages: BTreeMap<String, Entry>,
}
struct Files(PathBuf);

impl Files {
    fn read_index(&self) -> io::Result<Index> {
        let mut index: Index = self.read(Path::new("Registry.toml"))?;
        index.uuid = uuid::Uuid::parse_str(&index.uuid)
            .map_err(|error| invalid_data(&self.0.join("Registry.toml"), error))?
            .to_string();
        index.packages = index
            .packages
            .into_iter()
            .map(|(id, entry)| (id.to_ascii_lowercase(), entry))
            .collect();
        Ok(index)
    }

    fn check_package(&self, id: &str, entry: &Entry) -> io::Result<()> {
        #[derive(Deserialize)]
        struct Header {
            name: String,
            uuid: uuid::Uuid,
        }

        let package: Header = self.read(&entry.path.join("Package.toml"))?;
        if package.name != entry.name || package.uuid.to_string() != id {
            return Err(io::Error::other(format!(
                "package identity mismatch for {} ({id}) at {}",
                entry.name,
                entry.path.display()
            )));
        }
        Ok(())
    }

    fn read<T: DeserializeOwned>(&self, path: &Path) -> io::Result<T> {
        let file = self.0.join(relative(path)?);
        let bytes = fs::read(&file)
            .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", file.display())))?;
        parse(&bytes, &file)
    }
}

#[derive(Clone, Deserialize)]
pub(super) struct Builtin {
    pub(super) name: String,
    pub(super) version: String,
    pub(super) directory: PathBuf,
}

#[derive(Clone, Deserialize)]
pub(super) struct Requirement {
    pub uuid: String,
    pub spec: Vec<String>,
    pub optional: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Specs {
    One(String),
    Many(Vec<String>),
}
impl Specs {
    fn list(&self) -> Vec<String> {
        match self {
            Self::One(s) => vec![s.clone()],
            Self::Many(v) => v.clone(),
        }
    }
}

type Blocks<T> = Vec<(Interval, BTreeMap<String, T>)>;
fn blocks<T: DeserializeOwned>(files: &Files, path: &Path) -> io::Result<Blocks<T>> {
    let data: BTreeMap<String, BTreeMap<String, T>> = match files.read(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        result => result?,
    };
    data.into_iter()
        .map(|(key, values)| {
            Ok((
                Interval::parse(&key).map_err(|error| invalid_data(path, error))?,
                values,
            ))
        })
        .collect()
}

struct Rules {
    deps: Blocks<String>,
    weak: Blocks<String>,
    compat: Blocks<Specs>,
    weak_compat: Blocks<Specs>,
    names: HashMap<String, String>,
}
impl Rules {
    fn read(files: &Files, dir: &Path) -> io::Result<Self> {
        let deps: Blocks<String> = blocks(files, &dir.join("Deps.toml"))?;
        let weak: Blocks<String> = blocks(files, &dir.join("WeakDeps.toml"))?;
        let mut names: HashMap<_, _> = deps
            .iter()
            .chain(&weak)
            .flat_map(|(_, entries)| {
                entries
                    .iter()
                    .map(|(k, v)| (k.clone(), v.to_ascii_lowercase()))
            })
            .collect();
        names.insert("julia".into(), JULIA.into());
        Ok(Self {
            deps,
            weak,
            names,
            compat: blocks(files, &dir.join("Compat.toml"))?,
            weak_compat: blocks(files, &dir.join("WeakCompat.toml"))?,
        })
    }

    fn for_version(&self, version: &Release, legacy_compat: bool) -> io::Result<Vec<Requirement>> {
        let mut selected = BTreeMap::from([(JULIA.to_string(), (false, vec!["*".into()]))]);
        for (table, weak) in [(&self.deps, false), (&self.weak, true)] {
            for (_, entries) in table.iter().filter(|(range, _)| range.contains(version)) {
                for uuid in entries.values() {
                    selected.insert(uuid.to_ascii_lowercase(), (weak, vec!["*".into()]));
                }
            }
        }
        for (table, weak) in [(&self.compat, false), (&self.weak_compat, true)] {
            for (_, entries) in table.iter().filter(|(range, _)| range.contains(version)) {
                for (name, spec) in entries {
                    if legacy_compat {
                        // Older Pkg joins each compat table only to active dependencies of the same kind.
                        let active = self.names.get(name).and_then(|uuid| selected.get_mut(uuid));
                        if let Some((optional, target)) = active
                            && *optional == weak
                        {
                            *target = spec.list();
                        }
                        continue;
                    }
                    let uuid = self.names.get(name).ok_or_else(|| {
                        io::Error::other(format!("unknown dependency {name} in registry compat"))
                    })?;
                    selected.entry(uuid.clone()).or_default().1 = spec.list();
                }
            }
        }
        Ok(selected
            .into_iter()
            .map(|(uuid, (optional, spec))| Requirement {
                uuid,
                optional,
                spec,
            })
            .collect())
    }
}

struct RegisteredRelease {
    version: Release,
    tree: Option<String>,
}

pub(super) struct FixedPackage {
    pub name: String,
    pub version: Release,
    pub source: Source,
    pub deps: BTreeMap<String, uuid::Uuid>,
    pub requirements: Vec<Requirement>,
}

pub(super) struct Registry {
    files: Files,
    index: Index,
    builtins: HashMap<String, Builtin>,
    fixed: HashMap<String, FixedPackage>,
    pub(super) git: Option<(PathBuf, bool)>,
    runtime: String,
    legacy_compat: bool,
    releases: HashMap<String, Vec<RegisteredRelease>>,
    rules: HashMap<String, Rules>,
    dependencies: HashMap<(String, usize), Rc<Requirements>>,
}

impl Registry {
    pub fn local(
        dir: &Path,
        builtins: HashMap<String, Builtin>,
        runtime: &Release,
    ) -> io::Result<Self> {
        if !dir.is_dir() {
            return Err(io::Error::other(format!(
                "--registry expects an unpacked registry directory, got {}",
                dir.display()
            )));
        }
        let files = Files(dir.to_owned());
        let index = files.read_index()?;
        Ok(Self::new(files, index, builtins, runtime))
    }

    fn new(
        files: Files,
        index: Index,
        builtins: HashMap<String, Builtin>,
        runtime: &Release,
    ) -> Self {
        Self {
            files,
            index,
            builtins,
            fixed: HashMap::new(),
            git: None,
            runtime: runtime.to_string(),
            legacy_compat: runtime.core < [1, 13, 0],
            releases: HashMap::new(),
            rules: HashMap::new(),
            dependencies: HashMap::new(),
        }
    }

    pub(super) fn uuid_for_name(
        &self,
        name: &str,
        members: impl Iterator<Item = uuid::Uuid>,
    ) -> anyhow::Result<uuid::Uuid> {
        let ids = self
            .index
            .packages
            .iter()
            .filter(|(_, p)| p.name == name)
            .map(|(id, _)| id)
            .chain(
                self.builtins
                    .iter()
                    .filter(|(_, p)| p.name == name)
                    .map(|(id, _)| id),
            )
            .map(|id| uuid::Uuid::parse_str(id))
            .chain(members.map(Ok))
            .collect::<Result<std::collections::BTreeSet<_>, _>>()?;
        match ids.len() {
            0 => anyhow::bail!(
                "no package named {name} in the workspace, {} or the selected Julia standard libraries",
                self.name()
            ),
            1 => Ok(*ids.first().unwrap()),
            _ => anyhow::bail!("ambiguous package name {name}: {ids:?}"),
        }
    }

    pub fn builtins(&self) -> &HashMap<String, Builtin> {
        &self.builtins
    }

    pub fn name(&self) -> &str {
        &self.index.name
    }

    pub(super) fn with_git(mut self, cache: &Path, offline: bool) -> Self {
        self.git = Some((cache.to_owned(), offline));
        self
    }

    pub(super) fn set_fixed(&mut self, fixed: HashMap<String, FixedPackage>) -> io::Result<()> {
        for (id, package) in &fixed {
            if id == JULIA || self.builtins.contains_key(id) {
                return Err(io::Error::other(format!(
                    "{} ({id}) cannot override Julia or a standard library",
                    package.name
                )));
            }
        }
        if !fixed.is_empty() || !self.fixed.is_empty() {
            for id in self.fixed.keys().chain(fixed.keys()) {
                self.releases.remove(id);
            }
            self.dependencies.clear();
        }
        self.fixed = fixed;
        for package in self.fixed.values() {
            for (name, id) in &package.deps {
                if let Some(actual) = self.package_name(&id.to_string())
                    && actual != name
                {
                    return Err(io::Error::other(format!(
                        "{}: dependency {name} ({id}) is named {actual}",
                        package.name
                    )));
                }
            }
        }
        Ok(())
    }

    pub(super) fn package_name(&self, uuid: &str) -> Option<&str> {
        if uuid == JULIA {
            Some("Julia")
        } else if let Some(b) = self.builtins.get(uuid) {
            Some(&b.name)
        } else if let Some(package) = self.fixed.get(uuid) {
            Some(&package.name)
        } else {
            self.index.packages.get(uuid).map(|e| e.name.as_str())
        }
    }

    fn releases(&mut self, id: &str, optional: bool) -> io::Result<&[RegisteredRelease]> {
        if !self.releases.contains_key(id) {
            let mut versions = if id == JULIA {
                vec![RegisteredRelease {
                    version: Release::parse(&self.runtime)?,
                    tree: None,
                }]
            } else if let Some(b) = self.builtins.get(id) {
                vec![RegisteredRelease {
                    version: Release::parse(&b.version)?,
                    tree: None,
                }]
            } else if let Some(package) = self.fixed.get(id) {
                vec![RegisteredRelease {
                    version: package.version.clone(),
                    tree: None,
                }]
            } else {
                #[derive(Deserialize)]
                struct Info {
                    #[serde(default)]
                    yanked: bool,
                    #[serde(rename = "git-tree-sha1")]
                    tree: String,
                }
                let entry = self
                    .index
                    .packages
                    .get(id)
                    .ok_or_else(|| io::Error::other(format!("unknown registry UUID {id}")))?;
                self.files.check_package(id, entry)?;
                let versions = entry.path.join("Versions.toml");
                let data: BTreeMap<String, Info> = match self.files.read(&versions) {
                    Err(error) if optional && error.kind() == io::ErrorKind::NotFound => {
                        return Ok(&[]);
                    }
                    result => result?,
                };
                let mut releases = Vec::with_capacity(data.len());
                for (s, info) in data {
                    if info.tree.len() != 40 || !info.tree.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err(io::Error::other(format!(
                            "invalid git-tree-sha1 for {} {s}",
                            entry.name
                        )));
                    }
                    let release =
                        Release::parse(&s).map_err(|error| invalid_data(&versions, error))?;
                    if !info.yanked {
                        releases.push(RegisteredRelease {
                            version: release,
                            tree: Some(info.tree),
                        });
                    }
                }
                releases
            };
            versions.sort_by(|a, b| a.version.cmp(&b.version));
            versions.dedup_by(|a, b| a.version == b.version);
            self.releases.insert(id.into(), versions);
        }
        Ok(&self.releases[id])
    }

    pub(super) fn tree(&self, id: &str, ordinal: usize) -> Option<&str> {
        self.releases[id][ordinal - 1].tree.as_deref()
    }

    #[cfg(test)]
    pub(super) fn loaded_packages(&self) -> usize {
        self.releases
            .keys()
            .filter(|id| id.as_str() != JULIA && !self.builtins.contains_key(*id))
            .count()
    }

    pub fn versions(&mut self, id: &str) -> io::Result<Vec<String>> {
        Ok(self
            .releases(id, false)?
            .iter()
            .map(|r| r.version.to_string())
            .collect())
    }

    pub fn uuid(&self) -> &str {
        &self.index.uuid
    }

    pub fn selected(&mut self, id: &str, ordinal: usize) -> io::Result<SelectedPackage> {
        let release = ordinal
            .checked_sub(1)
            .and_then(|i| self.releases.get(id)?.get(i))
            .ok_or_else(|| io::Error::other(format!("missing selected release for {id}")))?;
        let version = release.version.to_string();
        let source = match &release.tree {
            Some(tree) => Source::Registered {
                tree: tree.to_ascii_lowercase(),
            },
            None => self
                .fixed
                .get(id)
                .map_or(Source::Stdlib, |p| p.source.clone()),
        };
        Ok(SelectedPackage {
            name: self.package_name(id).expect("known release").to_owned(),
            version,
            source,
            dependencies: self.dependencies(id, ordinal)?.links.clone(),
        })
    }

    pub fn dependencies(&mut self, id: &str, ordinal: usize) -> io::Result<Rc<Requirements>> {
        let key = (id.to_owned(), ordinal);
        if let Some(cached) = self.dependencies.get(&key) {
            return Ok(Rc::clone(cached));
        }
        let reqs = if id == JULIA {
            vec![]
        } else if let Some(package) = self.fixed.get(id) {
            package.requirements.clone()
        } else if let Some(b) = self.builtins.get(id) {
            #[derive(Deserialize)]
            struct ProjectDeps {
                #[serde(default)]
                deps: BTreeMap<String, String>,
                #[serde(default)]
                weakdeps: BTreeMap<String, String>,
            }
            let path = ["JuliaProject.toml", "Project.toml"]
                .map(|p| b.directory.join(p))
                .into_iter()
                .find(|p| p.is_file())
                .ok_or_else(|| {
                    io::Error::other(format!("missing stdlib project for {}", b.name))
                })?;
            let p: ProjectDeps = parse(&fs::read(&path)?, &path)?;
            p.deps
                .iter()
                .filter(|(name, id)| p.weakdeps.get(*name) != Some(*id))
                .map(|(_, v)| (v, false))
                .chain(p.weakdeps.values().map(|v| (v, true)))
                .map(|(uuid, optional)| Requirement {
                    uuid: uuid.to_ascii_lowercase(),
                    optional,
                    spec: vec!["*".into()],
                })
                .collect()
        } else {
            let version = self.releases(id, false)?[ordinal - 1].version.clone();
            if !self.rules.contains_key(id) {
                let rules = Rules::read(&self.files, &self.index.packages[id].path)?;
                self.rules.insert(id.into(), rules);
            }
            self.rules[id].for_version(&version, self.legacy_compat)?
        };
        let requirements = Rc::new(self.encode(reqs)?);
        self.dependencies.insert(key, Rc::clone(&requirements));
        Ok(requirements)
    }

    pub fn encode(&mut self, reqs: Vec<Requirement>) -> io::Result<Requirements> {
        let mut groups: BTreeMap<String, Vec<Requirement>> = BTreeMap::new();
        for req in reqs {
            groups.entry(req.uuid.clone()).or_default().push(req);
        }
        let mut edges = Vec::new();
        let mut links = Links::default();
        for (uuid, group) in groups {
            let optional = group.iter().all(|r| r.optional);
            if uuid != JULIA {
                if optional {
                    links.weak.push(uuid.clone());
                } else {
                    links.required.push(uuid.clone());
                }
            }
            let Some(name) = self.package_name(&uuid).map(str::to_owned) else {
                if optional {
                    continue;
                }
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!(
                        "dependency {uuid} is missing from Registry.toml in {}",
                        self.name()
                    ),
                ));
            };
            let specs = group
                .iter()
                .map(|r| {
                    r.spec
                        .iter()
                        .map(|s| Interval::parse(s))
                        .collect::<io::Result<Vec<_>>>()
                })
                .collect::<io::Result<Vec<_>>>()?;
            let compat = group
                .iter()
                .map(|r| r.spec.join(", "))
                .collect::<Vec<_>>()
                .join(" & ");
            let mut ranges: Vec<[usize; 2]> = Vec::new();
            let releases = self.releases(&uuid, optional)?;
            if optional && releases.is_empty() {
                continue;
            }
            for (i, v) in releases.iter().enumerate() {
                if specs
                    .iter()
                    .all(|spec| spec.iter().any(|r| r.contains(&v.version)))
                {
                    if let Some(last) = ranges.last_mut()
                        && last[1] == i
                    {
                        last[1] = i + 1;
                    } else {
                        ranges.push([i + 1, i + 1]);
                    }
                }
            }
            edges.push(Edge {
                package: Package { uuid, name },
                optional,
                ranges,
                compat,
            });
        }
        Ok(Requirements { edges, links })
    }
}

#[derive(Deserialize)]
pub(super) struct RegistryHeader {
    pub name: String,
    pub uuid: String,
    pub repo: Option<String>,
}

impl Registry {
    pub(super) fn header(&self) -> io::Result<RegistryHeader> {
        let mut header: RegistryHeader = self.files.read(Path::new("Registry.toml"))?;
        header.uuid = uuid::Uuid::parse_str(&header.uuid)
            .map_err(io::Error::other)?
            .to_string();
        if !header.uuid.eq_ignore_ascii_case(self.uuid()) || header.name != self.name() {
            return Err(io::Error::other(
                "registry identity changed during resolution",
            ));
        }
        Ok(header)
    }
}

#[test]
fn path_override_respects_compat_from_registered_packages() -> io::Result<()> {
    use super::{
        environment,
        resolvo::SolveError,
        tests::{CORE, fixture},
    };
    let reader = "00000000-0000-0000-0000-000000000002";
    let weak = "00000000-0000-0000-0000-000000000099";
    let julia = Release::parse("1.13.2")?;
    for version in ["1.2.0", "2.0.0"] {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let mut registry = fixture(dir)?;
        registry.dependencies(reader, 1)?;
        fs::write(
            dir.join("Project.toml"),
            format!(
                "[deps]\nReader = '{reader}'\nCoreLib = '{CORE}'\n[sources]\nCoreLib = {{ path = 'Local' }}\n"
            ),
        )?;
        fs::create_dir(dir.join("Local"))?;
        fs::write(
            dir.join("Local/Project.toml"),
            format!(
                "name = 'CoreLib'\nuuid = '{CORE}'\nversion = '{version}'\n[weakdeps]\nMissing = '{weak}'\n"
            ),
        )?;
        let task = environment::load(dir, &julia, registry, None)?;
        let result = task.solve_resolvo();
        if version == "2.0.0" {
            assert!(matches!(result, Err(SolveError::Conflict(_))));
        } else {
            let graph = result.unwrap();
            let local = &graph.packages[CORE];
            assert_eq!(local.version, version);
            assert!(matches!(local.source, Source::Path { .. }));
            assert_eq!(local.dependencies.weak, [weak]);
            assert!(!graph.packages.contains_key(weak));
        }
    }
    Ok(())
}
