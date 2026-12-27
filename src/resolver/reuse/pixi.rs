use super::{Record, component, prefix, records};
use anyhow::{Context, Result, ensure};
use rattler_conda_types::{GenericVirtualPackage, PackageRecord};
use rattler_lock::{FileFormatVersion, LockFile, LockedPackage};
use serde::{
    Deserialize,
    de::value::{Error, StrDeserializer},
};
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::{env, fs};
use xxhash_rust::xxh3::Xxh3;

#[derive(Deserialize)]
struct Marker {
    manifest_path: PathBuf,
    environment_name: String,
    pixi_version: String,
    environment_lock_file_hash: String,
    resolved_platform: Platform,
}

#[derive(Deserialize)]
struct Platform {
    name: String,
    subdir: String,
    virtual_packages: Vec<String>,
}

pub(crate) fn verify(cli: &crate::Cli, artifact: &str) -> Result<PathBuf> {
    let mut matches = records()?
        .into_iter()
        .filter(|r| r.artifact.name == artifact);
    let record = matches
        .next()
        .with_context(|| format!("no reviewed build for {artifact}"))?;
    ensure!(matches.next().is_none(), "ambiguous Artifact {artifact}");
    let active = Active::read(cli)?;
    active.verify(&record)?;
    Ok(active.prefix)
}

pub(super) struct Active {
    pub prefix: PathBuf,
    pub name: String,
    packages: BTreeMap<String, (PackageRecord, String)>,
}

impl Active {
    pub(super) fn read(cli: &crate::Cli) -> Result<Self> {
        ensure!(
            cfg!(all(
                target_os = "linux",
                target_arch = "x86_64",
                target_env = "gnu"
            )),
            "requires x86-64 Linux with glibc"
        );
        let name =
            env::var("PIXI_ENVIRONMENT_NAME").context("run inside an active Pixi environment")?;
        ensure!(component(&name), "invalid Pixi environment name");
        let root = env::var_os("PIXI_PROJECT_ROOT")
            .map(PathBuf::from)
            .context("missing PIXI_PROJECT_ROOT")?;
        let manifest = root.join("pixi.toml");
        let prefix = root.join(".pixi/envs").join(&name);
        ensure!(
            root.is_absolute()
                && env::var_os("CONDA_PREFIX").as_deref() == Some(prefix.as_os_str())
                && prefix.canonicalize()? == prefix,
            "expected attached Pixi prefix at {}",
            prefix.display()
        );
        for (var, path) in [
            ("PIXI_WORKSPACE_ROOT", &root),
            ("PIXI_WORKSPACE_MANIFEST", &manifest),
            ("PIXI_PROJECT_MANIFEST", &manifest),
        ] {
            ensure!(
                env::var_os(var).is_none_or(|value| value == path.as_os_str()),
                "conflicting {var}"
            );
        }
        ensure!(
            cli.channel.is_none()
                && cli
                    .julia
                    .as_deref()
                    .is_none_or(|path| path == prefix.join("bin/julia").as_os_str()),
            "expected Julia at {}/bin/julia",
            prefix.display()
        );
        let meta = prefix.join("conda-meta");
        ensure!(
            meta.canonicalize()? == meta
                && Path::new(&fs::read_to_string(meta.join("pixi_env_prefix"))?) == meta,
            "moved Pixi environment"
        );
        let info: Marker = serde_json::from_slice(&fs::read(meta.join("pixi"))?)?;
        ensure!(
            info.pixi_version == "0.86.0"
                && info.environment_name == name
                && info.manifest_path == manifest
                && info.resolved_platform.name == "linux-64"
                && info.resolved_platform.subdir == "linux-64",
            "wrong Pixi environment, workspace, version or platform"
        );
        let workspace: toml::Table = toml::from_str(&fs::read_to_string(&manifest)?)?;
        ensure!(
            name == "default"
                || workspace
                    .get("environments")
                    .and_then(|v| v.get(&name))
                    .is_some(),
            "Pixi workspace does not declare environment {name}"
        );
        let lock = LockFile::from_path(&root.join("pixi.lock")).context("read pixi.lock")?;
        Self::from_lock(prefix, &lock, &info).context("verify pixi.lock")
    }
    fn from_lock(prefix: PathBuf, lock: &LockFile, info: &Marker) -> Result<Self> {
        let subdir = &info.resolved_platform.subdir;
        ensure!(
            lock.version() == FileFormatVersion::V7,
            "expected pixi.lock version 7"
        );
        let env = lock
            .environment(&info.environment_name)
            .context("missing active environment")?;
        ensure!(
            env.channels()
                .iter()
                .any(|c| c.url.trim_end_matches('/') == "https://conda.anaconda.org/conda-forge"),
            "missing conda-forge channel"
        );
        let platform = lock.platform(subdir).context("missing linux-64 platform")?;
        ensure!(
            platform.subdir().to_string() == *subdir,
            "wrong platform subdir"
        );
        let mut counts = BTreeMap::new();
        for package in lock.packages() {
            *counts.entry(package.location().to_string()).or_insert(0) += 1;
        }
        let mut selected = BTreeMap::new();
        // Pixi 0.86.0 LockedEnvironmentHash hashes locations in lock order, then sorted virtual packages.
        let mut hash = Xxh3::new();
        for package in env
            .packages(platform)
            .context("environment has no linux-64 packages")?
        {
            let url = package.location().to_string();
            ensure!(counts[&url] == 1, "ambiguous package {url}");
            url.hash(&mut hash);
            if let LockedPackage::Conda(conda) = package {
                let pkg = conda.record().context("unresolved Conda package")?;
                let name = pkg.name.as_normalized();
                ensure!(
                    selected
                        .insert(name.to_owned(), (pkg.clone(), url))
                        .is_none(),
                    "ambiguous locked {name}"
                );
                if let Some(sha) = pkg.sha256 {
                    sha.hash(&mut hash);
                } else if let Some(md5) = pkg.md5 {
                    md5.hash(&mut hash);
                }
            }
        }
        platform.name().hash(&mut hash);
        subdir.hash(&mut hash);
        let mut virtuals = platform
            .virtual_packages()
            .iter()
            .map(|v| {
                GenericVirtualPackage::deserialize(StrDeserializer::<Error>::new(v))
                    .map(|p| p.to_string())
            })
            .collect::<Result<Vec<_>, _>>()?;
        virtuals.sort_unstable();
        ensure!(
            virtuals.iter().collect::<BTreeSet<_>>()
                == info.resolved_platform.virtual_packages.iter().collect(),
            "stale Pixi virtual packages"
        );
        for package in virtuals {
            package.hash(&mut hash);
        }
        ensure!(
            format!("{:x}", hash.finish()) == info.environment_lock_file_hash,
            "stale Pixi environment lock hash (package URL or SHA-256 changed)"
        );
        Ok(Self {
            prefix,
            name: info.environment_name.clone(),
            packages: selected,
        })
    }

    pub(super) fn candidate(&self, name: &str) -> Option<&PackageRecord> {
        self.packages.get(name).map(|(pkg, _)| pkg)
    }

    pub(super) fn verify(&self, record: &Record) -> Result<()> {
        for required in &record.packages {
            let (pkg, url) = self
                .packages
                .get(required.name.as_str())
                .with_context(|| format!("missing locked {}", required.name))?;
            record.check_package(pkg, url)?;
        }
        prefix::verify(&self.prefix, record).context("verify installed Pixi files")
    }
}

impl Record {
    pub(super) fn check_package(&self, pkg: &PackageRecord, url: &str) -> Result<()> {
        let name = pkg.name.as_normalized();
        let expected = self
            .packages
            .iter()
            .find(|p| p.name == name)
            .with_context(|| format!("unexpected owner {name}"))?;
        let archive = format!("{name}-{}-{}.conda", expected.version, expected.build);
        ensure!(
            pkg.version.to_string() == expected.version
                && pkg.build == expected.build
                && pkg
                    .build
                    .as_str()
                    .ends_with(&format!("_{}", pkg.build_number))
                && pkg.noarch.is_none()
                && pkg.subdir == self.subdir
                && url == format!("{}/{}/{archive}", self.channel, self.subdir),
            "unverified {name} {} {}, expected {archive}",
            pkg.version,
            pkg.build
        );
        ensure!(
            pkg.sha256.is_some_and(|sha| Some(sha)
                == rattler_digest::parse_digest_from_hex::<rattler_digest::Sha256>(
                    &expected.sha256
                )),
            "wrong SHA-256 for {archive}"
        );
        ensure!(
            pkg.depends == expected.depends,
            "changed dependencies of {archive}"
        );
        Ok(())
    }
}
