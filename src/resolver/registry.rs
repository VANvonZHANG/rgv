use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

mod cache;
mod github;
#[cfg(all(
    test,
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
))]
pub(super) mod snapshot;

pub(super) use github::revision as github_revision;

use super::versions::{Interval, Release};
use super::{Edge, Links, Package, PackageVersions, Requirements, SelectedPackage, Source};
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
#[derive(Deserialize)]
struct Descriptor {
    uuid: String,
    path: PathBuf,
}

enum Files {
    Directory(PathBuf),
    Archive(HashMap<PathBuf, Vec<u8>>),
    Cached(cache::Snapshot),
    Github(Box<github::Github>),
}

#[derive(Default, serde::Serialize)]
pub(super) struct RegistryPreparation {
    fingerprint_ms: f64,
    archive_unpack_ms: f64,
    index_ms: f64,
    cache_open_ms: f64,
    cache_write_ms: f64,
}

impl Files {
    fn open(
        path: &Path,
        cache_root: Option<&Path>,
        timing: &mut RegistryPreparation,
    ) -> io::Result<(Self, Index)> {
        if path.is_dir() {
            let files = Self::Directory(path.into());
            let start = Instant::now();
            let index = files.read_index()?;
            timing.index_ms = super::ms(start.elapsed());
            return Ok((files, index));
        }
        let archive = if path.extension().is_some_and(|e| e == "toml") {
            let desc: Descriptor = parse(&fs::read(path)?, path)?;
            path.with_file_name(relative(&desc.path)?)
        } else {
            path.into()
        };
        let mut archive = File::open(archive)?;
        let start = Instant::now();
        let cached = cache_root
            .map(|dir| -> io::Result<_> {
                let hash = cache::fingerprint(&mut archive)?;
                let path = dir
                    .join("registry-snapshot-v1")
                    .join(format!("{hash}.sqlite3"));
                Ok((hash, path))
            })
            .transpose()?;
        timing.fingerprint_ms = super::ms(start.elapsed());
        if let Some((_, path)) = &cached {
            let start = Instant::now();
            let db = cache::Snapshot::open(path);
            timing.cache_open_ms = super::ms(start.elapsed());
            if let Ok((db, index)) = db {
                return Ok((Self::Cached(db), index));
            }
        }

        let start = Instant::now();
        let files = Self::Archive(Self::unpack(&archive)?);
        timing.archive_unpack_ms = super::ms(start.elapsed());
        let start = Instant::now();
        let index = files.read_index()?;
        timing.index_ms = super::ms(start.elapsed());
        if let (Self::Archive(entries), Some((hash, path))) = (&files, cached) {
            archive.rewind()?;
            let start = Instant::now();
            let after = cache::fingerprint(&mut archive)?;
            timing.fingerprint_ms += super::ms(start.elapsed());
            if after != hash {
                return Err(io::Error::other(
                    "registry archive changed while reading it",
                ));
            }
            let start = Instant::now();
            if let Err(error) = cache::publish(&path, entries, &index) {
                eprintln!("rgv: registry cache {}: {error}", path.display());
            }
            timing.cache_write_ms = super::ms(start.elapsed());
        }
        Ok((files, index))
    }

    fn unpack(archive: &File) -> io::Result<HashMap<PathBuf, Vec<u8>>> {
        let mut input = BufReader::new(archive);
        let header = input.fill_buf()?;
        let reader: Box<dyn Read> = if header.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
            Box::new(zstd::stream::read::Decoder::with_buffer(input)?)
        } else if header.starts_with(&[0x1f, 0x8b]) {
            Box::new(flate2::read::MultiGzDecoder::new(input))
        } else {
            Box::new(input)
        };
        let mut files = HashMap::new();
        for entry in tar::Archive::new(reader).entries()? {
            let mut entry = entry?;
            if !entry.header().entry_type().is_file() {
                continue;
            }
            let path = entry.path()?.into_owned();
            if path.extension().is_some_and(|e| e == "toml") {
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes)?;
                files.insert(
                    relative(&path)?
                        .components()
                        .filter_map(|c| match c {
                            Component::Normal(s) => Some(s),
                            _ => None,
                        })
                        .collect(),
                    bytes,
                );
            }
        }
        Ok(files)
    }

    fn read_index(&self) -> io::Result<Index> {
        let mut index: Index = self.read(Path::new("Registry.toml"))?;
        index.packages = index
            .packages
            .into_iter()
            .map(|(id, entry)| (id.to_ascii_lowercase(), entry))
            .collect();
        Ok(index)
    }

    fn read<T: DeserializeOwned>(&self, path: &Path) -> io::Result<T> {
        table(self.bytes(path), path)
    }

    fn bytes(&self, path: &Path) -> io::Result<Cow<'_, [u8]>> {
        let path = relative(path)?;
        match self {
            Self::Directory(dir) => fs::read(dir.join(path)).map(Cow::Owned),
            Self::Github(github) => github.read(path).map(Cow::Owned),
            Self::Cached(cache) => cache
                .read(
                    &path
                        .components()
                        .filter_map(|c| match c {
                            Component::Normal(part) => Some(part),
                            _ => None,
                        })
                        .collect::<PathBuf>(),
                )
                .map(Cow::Owned),
            Self::Archive(files) => files
                .get(path)
                .map(|bytes| Cow::Borrowed(bytes.as_slice()))
                .ok_or_else(|| io::ErrorKind::NotFound.into()),
        }
    }

    fn tables<const N: usize>(&self, paths: &[PathBuf; N]) -> [io::Result<Cow<'_, [u8]>>; N] {
        if let Self::Github(remote) = self
            && paths.iter().all(|path| relative(path).is_ok())
        {
            return remote.read_many(paths).map(|result| result.map(Cow::Owned));
        }
        std::array::from_fn(|i| self.bytes(&paths[i]))
    }
}

#[derive(Deserialize)]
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
fn table<T: DeserializeOwned>(bytes: io::Result<Cow<'_, [u8]>>, path: &Path) -> io::Result<T> {
    let bytes = bytes.map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
    parse(&bytes, path)
}

fn blocks<T: DeserializeOwned>(
    bytes: io::Result<Cow<'_, [u8]>>,
    path: &Path,
) -> io::Result<Blocks<T>> {
    let data: BTreeMap<String, BTreeMap<String, T>> = match table(bytes, path) {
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
        let paths = [
            "Deps.toml",
            "WeakDeps.toml",
            "Compat.toml",
            "WeakCompat.toml",
        ]
        .map(|name| dir.join(name));
        let [deps, weak, compat, weak_compat] = files.tables(&paths);
        let deps: Blocks<String> = blocks(deps, &paths[0])?;
        let weak: Blocks<String> = blocks(weak, &paths[1])?;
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
            compat: blocks(compat, &paths[2])?,
            weak_compat: blocks(weak_compat, &paths[3])?,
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

pub(super) enum RegistrySource<'a> {
    Installed { depots: &'a [PathBuf], packed: bool },
    Snapshot(&'a Path),
    Github { commit: &'a str, offline: bool },
}

struct RegisteredRelease {
    version: Release,
    tree: Option<String>,
}

pub(super) struct Registry {
    files: Files,
    index: Index,
    builtins: HashMap<String, Builtin>,
    runtime: String,
    legacy_compat: bool,
    releases: HashMap<String, Vec<RegisteredRelease>>,
    rules: HashMap<String, Rules>,
    dependencies: HashMap<(String, usize), Rc<Requirements>>,
}

impl Registry {
    pub fn open(
        source: RegistrySource<'_>,
        use_cache: bool,
        legacy_compat: bool,
        builtins: HashMap<String, Builtin>,
        runtime: String,
        timing: &mut RegistryPreparation,
    ) -> io::Result<Self> {
        let cache = use_cache.then(super::cache_root).flatten();
        let (files, index) = match source {
            RegistrySource::Snapshot(path) => Files::open(path, cache.as_deref(), timing)?,
            RegistrySource::Installed { depots, packed } => {
                Self::general(depots, packed, cache.as_deref(), timing)?
            }
            RegistrySource::Github { commit, offline } => {
                let files = Files::Github(Box::new(github::Github::new(
                    commit,
                    cache.as_deref(),
                    offline,
                )));
                let start = Instant::now();
                let mut index = files.read_index()?;
                timing.index_ms = super::ms(start.elapsed());
                if !index.uuid.eq_ignore_ascii_case(GENERAL) {
                    return Err(io::Error::other("remote registry is not General"));
                }
                index.name = format!("{}@{commit}", index.name);
                (files, index)
            }
        };
        Ok(Self::new(files, index, legacy_compat, builtins, runtime))
    }

    fn new(
        files: Files,
        index: Index,
        legacy_compat: bool,
        builtins: HashMap<String, Builtin>,
        runtime: String,
    ) -> Self {
        Self {
            files,
            index,
            builtins,
            runtime,
            legacy_compat,
            releases: HashMap::new(),
            rules: HashMap::new(),
            dependencies: HashMap::new(),
        }
    }

    fn general(
        depots: &[PathBuf],
        packed: bool,
        cache: Option<&Path>,
        timing: &mut RegistryPreparation,
    ) -> io::Result<(Files, Index)> {
        for depot in depots {
            let directory = depot.join("registries");
            if !directory.is_dir() {
                continue;
            }
            let mut paths = fs::read_dir(directory)?
                .map(|e| e.map(|e| e.path()))
                .collect::<io::Result<Vec<_>>>()?;
            paths.sort();
            for path in paths {
                if path.is_dir() && path.join("Registry.toml").is_file() {
                    if packed && path.with_extension("toml").is_file() {
                        continue;
                    }
                } else if packed && path.extension().is_some_and(|e| e == "toml") {
                    let Ok(desc) = parse::<Descriptor>(&fs::read(&path)?, &path) else {
                        continue;
                    };
                    if !desc.uuid.eq_ignore_ascii_case(GENERAL) {
                        continue;
                    }
                } else {
                    continue;
                }
                let (files, index) = Files::open(&path, cache, timing)?;
                if index.uuid.eq_ignore_ascii_case(GENERAL) {
                    return Ok((files, index));
                }
            }
        }
        Err(io::Error::other(
            "General is unavailable in the selected depots; pass --registry with a local snapshot or --github-general with a commit",
        ))
    }

    pub fn storage(&self) -> &'static str {
        match self.files {
            Files::Directory(_) => "directory",
            Files::Archive(_) => "archive",
            Files::Cached(_) => "snapshot-cache",
            Files::Github(_) => "github",
        }
    }

    pub fn traffic(&self) -> (u64, u64) {
        match &self.files {
            Files::Github(remote) => remote.traffic(),
            _ => (0, 0),
        }
    }

    pub fn builtins(&self) -> &HashMap<String, Builtin> {
        &self.builtins
    }

    pub fn name(&self) -> &str {
        &self.index.name
    }

    pub fn find_name(&self, name: &str) -> io::Result<String> {
        let ids: Vec<_> = self
            .index
            .packages
            .iter()
            .filter(|(_, e)| e.name == name)
            .map(|(id, _)| id.as_str())
            .collect();
        match ids.as_slice() {
            [] => Err(io::Error::other(format!(
                "package {name} is missing from {}",
                self.name()
            ))),
            [id] => Ok((*id).to_owned()),
            _ => Err(io::Error::other(format!(
                "package name {name} is ambiguous in {}: {}",
                self.name(),
                ids.join(", ")
            ))),
        }
    }

    pub(super) fn package_name(&self, uuid: &str) -> Option<&str> {
        if uuid == JULIA {
            Some("Julia")
        } else if let Some(b) = self.builtins.get(uuid) {
            Some(&b.name)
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
                #[derive(Deserialize)]
                struct PackageHeader {
                    name: String,
                }
                let paths = ["Package.toml", "Versions.toml"].map(|name| entry.path.join(name));
                let [header, versions] = self.files.tables(&paths);
                let package: PackageHeader = table(header, &paths[0])?;
                if package.name != entry.name {
                    return Err(io::Error::other(format!(
                        "package name mismatch at {}",
                        entry.path.display()
                    )));
                }
                let data: BTreeMap<String, Info> = match table(versions, &paths[1]) {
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
                        Release::parse(&s).map_err(|error| invalid_data(&paths[1], error))?;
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

    #[cfg(test)]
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

    pub fn versions(&mut self, id: &str) -> io::Result<PackageVersions> {
        Ok(PackageVersions {
            builtin: id == JULIA || self.builtins.contains_key(id),
            versions: self
                .releases(id, false)?
                .iter()
                .map(|release| release.version.to_string())
                .collect(),
        })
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
            None => Source::Stdlib,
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

#[cfg(test)]
#[derive(Deserialize)]
pub(super) struct RegistryHeader {
    pub name: String,
    pub uuid: String,
    pub repo: Option<String>,
}

#[cfg(test)]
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
