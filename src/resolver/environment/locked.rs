use super::{
    Builtin, Entries, ManifestEntry, ProjectFile, Release, manifest_file, read_project, read_toml,
    validate_entries,
};
use compat::VersionSpec;
use serde::Deserialize;
use sha1::{Digest, Sha1};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use uuid::Uuid;

mod compat;
#[cfg(test)]
mod tests;

#[derive(Debug)]
pub(crate) struct LockedEnvironment {
    pub manifest: PathBuf,
    pub packages: BTreeMap<Uuid, LockedPackage>,
}

#[derive(Debug)]
pub(crate) struct LockedPackage {
    pub name: String,
    pub source: Source,
}

#[derive(Debug)]
pub(crate) enum Source {
    Stdlib,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "registered trees are not installed yet")
    )]
    Registered {
        version: Release,
        tree: String,
    },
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
    manifest: PathBuf,
    project: ProjectFile,
    specs: BTreeMap<String, VersionSpec>,
    lock: Manifest,
}

pub(crate) fn read(dir: &Path) -> io::Result<LockedProject> {
    let series = Release::parse("1.12")?;
    let project = read_project(dir, &series)?;
    let mut specs = BTreeMap::new();
    for (name, raw) in &project.compat {
        let spec = VersionSpec::parse(raw)
            .map_err(|e| io::Error::other(format!("{}: [compat] {name}: {e}", dir.display())))?;
        specs.insert(name.clone(), spec);
    }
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
        project,
        specs,
        lock,
    };
    inputs
        .check()
        .map_err(|e| io::Error::other(format!("{}: {e}", inputs.manifest.display())))?;
    Ok(inputs)
}

impl LockedProject {
    fn check(&self) -> io::Result<()> {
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
        validate_entries(&self.lock.deps)?;
        if self.lock.project_hash != project_hash(&self.project, &self.specs) {
            return Err(io::Error::other(
                "stale project_hash, check the project's dependencies and [compat]",
            ));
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
        if let Some(spec) = self.specs.get("julia") {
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
            .validate(&self.project, &self.specs, version, stdlibs)
            .map_err(|e| io::Error::other(format!("{}: {e}", self.manifest.display())))?;
        Ok(LockedEnvironment {
            manifest: self.manifest,
            packages,
        })
    }
}

impl Manifest {
    fn validate(
        self,
        project: &ProjectFile,
        specs: &BTreeMap<String, VersionSpec>,
        version: &Release,
        stdlibs: &HashMap<String, Builtin>,
    ) -> io::Result<BTreeMap<Uuid, LockedPackage>> {
        if !matches!(version.core, [1, 12, _])
            || Release::parse(&self.julia_version)?.core[..2] != version.core[..2]
        {
            return Err(io::Error::other(format!(
                "julia_version {} does not match Julia {version} or the supported 1.12 series",
                self.julia_version
            )));
        }
        if let Some(spec) = specs.get("julia") {
            spec.check("julia", version)?;
        }
        let mut packages = BTreeMap::new();
        for (name, group) in self.deps {
            for entry in group {
                let uuid = entry.uuid;
                let direct = project.deps.get(&name) == Some(&uuid)
                    || project.weakdeps.get(&name) == Some(&uuid);
                let spec = if direct {
                    specs.get(name.as_str())
                } else {
                    None
                };
                let source = entry.into_source(&name, stdlibs.get(&uuid.to_string()), spec)?;
                packages.insert(
                    uuid,
                    LockedPackage {
                        name: name.clone(),
                        source,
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
    fn into_source(
        self,
        name: &str,
        builtin: Option<&Builtin>,
        spec: Option<&VersionSpec>,
    ) -> io::Result<Source> {
        if self.subdir.is_some() {
            return Err(io::Error::other(format!(
                "unsupported repo-subdir for {name}"
            )));
        }
        let release = self
            .version
            .as_deref()
            .map(Release::parse)
            .transpose()
            .map_err(|e| io::Error::other(format!("{name}: {e}")))?;
        if let Some(stdlib) = builtin {
            if stdlib.name != name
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
            .ok_or_else(|| io::Error::other(format!("missing git-tree-sha1 for {name}")))?;
        Ok(Source::Registered {
            version,
            tree: tree.to_ascii_lowercase(),
        })
    }
}

// Julia 1.12 Pkg.Types.workspace_resolve_hash separates the sorted dependency
// and weak dependency lists with blank lines, then prints their VersionSpecs.
fn project_hash(project: &ProjectFile, specs: &BTreeMap<String, VersionSpec>) -> String {
    let mut deps = project.deps.clone();
    if let (Some(name), Some(uuid)) = (&project.name, project.uuid) {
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
        let spec = match specs.get(name.as_str()) {
            Some(spec) => spec.canonical(),
            None => "*".to_string(),
        };
        hash.update(format!("{name}={spec}\n"));
    }
    format!("{:x}", hash.finalize())
}
