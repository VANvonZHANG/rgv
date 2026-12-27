use super::environment::locked::{GitSource, LockedEnvironment, Origin, Source};
use super::reuse::plan::Mapping;
use super::runtime::Runtime;
use anyhow::{Context, Result, ensure};
use artifacts::Download;
pub(super) use artifacts::Target;
use flate2::read::MultiGzDecoder;
use gix_hash::ObjectId;
use overrides::{Destination, Overrides};
use rattler_build_source_cache::{
    BaseClient, CacheError, SourceCache, SourceCacheBuilder, UrlSource,
};
use rattler_digest::{Sha256, Sha256Hash, compute_file_digest};
use rattler_networking::{OfflineError, OfflineMiddleware};
use reqwest::{StatusCode, Url};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
#[cfg(test)]
pub(super) use tests::Server;
use tree::VerifiedTree;
#[cfg(test)]
pub(super) use tree::tree_id;
pub(super) use tree::verify;
use trust::ScriptEnv;
use uuid::Uuid;

pub(super) mod artifacts;
pub(crate) mod builds;
mod git;
pub(super) use git::git_package;
pub(super) mod overrides;
#[cfg(test)]
mod tests;
mod tree;
mod trust;

#[derive(Debug, Default, PartialEq)]
pub(super) struct Installation {
    roots: BTreeMap<Uuid, PathBuf>,
    artifacts: Vec<(Uuid, String, ObjectId)>,
}

#[derive(Default)]
pub(super) struct ArtifactOptions<'a> {
    pub prefetch: &'a [crate::ArtifactRequest],
    pub mapping: Option<&'a Mapping>,
}

pub(super) fn restore(
    lock: &LockedEnvironment,
    depots: &[PathBuf],
    cache: &Path,
    server: &Url,
    offline: bool,
    target: Target<'_>,
    options: ArtifactOptions<'_>,
) -> Result<Installation> {
    let mut store = TreeStore {
        cache,
        offline,
        downloads: None,
    };
    prepare(
        lock,
        depots,
        target,
        options.prefetch,
        Access::Restore {
            mapping: options.mapping,
            store: &mut store,
            server,
        },
    )
}

type PackageRoots = BTreeMap<Uuid, PathBuf>;

pub(super) fn verify_installed(
    runtime: &Runtime,
    project: &Path,
    lock: &LockedEnvironment,
    required: &BTreeSet<Uuid>,
    offline: bool,
) -> Result<(Vec<PathBuf>, PackageRoots)> {
    let tags = std::cell::LazyCell::new(|| runtime.platform_tags());
    let target = Target {
        arch: std::env::consts::ARCH,
        os: std::env::consts::OS,
        libc: "glibc",
        julia_version: &runtime.version.to_string(),
        tags: &|| tags.as_ref().map_err(|error| anyhow::anyhow!("{error:#}")),
        allow_build_scripts: false,
        selector: None,
    };
    let mut installed = prepare(
        lock,
        &runtime.depots,
        target,
        &[],
        Access::Verify {
            required,
            env: ScriptEnv { project, offline },
        },
    )?;
    let depots = builds::validate(runtime, lock, &mut installed, offline)?;
    Ok((depots, installed.roots))
}

enum Access<'a> {
    Restore {
        store: &'a mut TreeStore<'a>,
        server: &'a Url,
        mapping: Option<&'a Mapping>,
    },
    Verify {
        required: &'a BTreeSet<Uuid>,
        env: ScriptEnv<'a>,
    },
}

fn prepare(
    lock: &LockedEnvironment,
    depots: &[PathBuf],
    target: Target<'_>,
    prefetch: &[crate::ArtifactRequest],
    mut access: Access<'_>,
) -> Result<Installation> {
    let mut requests: BTreeMap<Uuid, BTreeSet<&str>> = BTreeMap::new();
    for crate::ArtifactRequest { package, name } in prefetch {
        let mut matches = lock.packages.iter().filter(|(_, pkg)| pkg.name == *package);
        let (uuid, pkg) = matches
            .next()
            .with_context(|| format!("unknown package {package} for Artifact {name}"))?;
        ensure!(
            matches.next().is_none(),
            "ambiguous package {package} for Artifact {name}"
        );
        ensure!(
            !matches!(pkg.source, Source::Stdlib),
            "cannot prefetch stdlib {package} Artifact {name}"
        );
        requests.entry(*uuid).or_default().insert(name);
    }
    let mut selections = Vec::new();
    let mut installed = Installation::default();
    let mut bindings = Vec::new();
    for (&uuid, package) in &lock.packages {
        if let Access::Verify { required, .. } = &access
            && !required.contains(&uuid)
        {
            continue;
        }
        let root = match &package.source {
            Source::Stdlib => continue,
            Source::Local { root } => root.clone(),
            Source::Tree {
                version,
                tree,
                origin,
            } => {
                let id = *tree;
                let parent = Path::new("packages").join(&package.name);
                let slug = slug(uuid, id);
                // Julia searches every depot for the current slug before trying the legacy four-character form.
                let paths = [parent.join(&slug), parent.join(&slug[..4])];
                let fetch = |server: &Url| -> Result<Fetch<'_>> {
                    Ok(match origin {
                        Origin::Registered => Fetch::Archive(
                            server_url(server, &["package", &uuid.to_string(), &id.to_string()])?,
                            &[],
                        ),
                        Origin::Git(source) => Fetch::Git(source),
                    })
                };
                let root = access.tree(depots, &paths, id, fetch).with_context(|| {
                    let mut message = format!(
                        "{} {} {version} ({uuid}, {id})",
                        access.action(),
                        package.name
                    );
                    if matches!(access, Access::Verify { .. })
                        && paths.iter().any(|path| {
                            depots
                                .iter()
                                .any(|d| d.join(path).join("deps/build.jl").is_file())
                        })
                    {
                        message.push_str(
                            ". Restore a clean copy with rgv sync --locked --allow-build-scripts",
                        );
                    }
                    message
                })?;
                if matches!(origin, Origin::Git(_)) {
                    package.check_git(uuid, version, &root)?;
                }
                root
            }
        };
        if matches!(access, Access::Restore { .. }) && root.join("deps/build.jl").try_exists()? {
            ensure!(
                target.allow_build_scripts,
                "{} ({uuid}) requires --allow-build-scripts for deps/build.jl",
                package.name
            );
        }
        let requested = requests.remove(&uuid).unwrap_or_default();
        let dynamic = root.join(".pkg/select_artifacts.jl").try_exists()?;
        if matches!(
            access,
            Access::Restore {
                mapping: Some(_),
                ..
            }
        ) {
            ensure!(
                !dynamic && !root.join("deps/build.jl").try_exists()?,
                "{} requires a selector or build script. Use native restore without --reuse",
                package.name
            );
        }
        let selected = if let Access::Verify { env, .. } = &access
            && dynamic
        {
            trust::Selection::read(lock, depots, target, *env, uuid, &root)
                .with_context(|| format!(
                    "cannot verify Artifact selector for {} ({uuid}). Run rgv sync --locked --allow-artifact-hooks",
                    package.name
                ))?
        } else {
            let selected = artifacts::read(&root, target, requested).with_context(|| {
                format!(
                    "read Artifacts for {} ({uuid}) at {}",
                    package.name,
                    root.display()
                )
            })?;
            if dynamic
                && let Some((project, _)) = target.selector
                && let Access::Restore { store, .. } = &access
            {
                let env = ScriptEnv {
                    project,
                    offline: store.offline,
                };
                selections.push(
                    trust::Selection::new(lock, depots, target, env, uuid, &root, &selected)
                        .with_context(|| {
                            format!("record Artifact selection for {} ({uuid})", package.name)
                        })?,
                );
            }
            selected
        };
        for artifact in selected {
            if !artifact.lazy {
                installed
                    .artifacts
                    .push((uuid, artifact.name.clone(), artifact.tree));
            }
            bindings.push((package.name.as_str(), uuid, artifact, dynamic));
        }
        installed.roots.insert(uuid, root);
    }

    if let Access::Restore {
        mapping: Some(mapping),
        ..
    } = &access
    {
        mapping.publish(lock, depots, &installed.roots)?;
    }
    if !bindings.is_empty() {
        resolve_artifacts(depots, &mut access, bindings)?;
    }
    for selection in selections {
        selection.publish()?;
    }
    Ok(installed)
}

fn resolve_artifacts(
    depots: &[PathBuf],
    access: &mut Access<'_>,
    bindings: Vec<(&str, Uuid, artifacts::Artifact, bool)>,
) -> Result<()> {
    let (package, uuid, artifact, _) = &bindings[0];
    let mut overrides = Overrides::load(depots).with_context(|| {
        format!(
            "read overrides for {package} ({uuid}) Artifact {}",
            artifact.name
        )
    })?;
    // Julia applies a package override to the hash, including aliases that precede it.
    for (_, uuid, artifact, _) in &bindings {
        overrides.bind(*uuid, artifact);
    }
    for (package, uuid, artifact, dynamic) in bindings {
        let destination = overrides.resolve(artifact.tree).with_context(|| {
            format!(
                "resolve {package} ({uuid}) Artifact {} ({})",
                artifact.name, artifact.tree
            )
        })?;
        if let Access::Restore {
            mapping: Some(mapping),
            ..
        } = &access
            && let Some(prefix) = mapping.provider(artifact.tree)
        {
            ensure!(
                matches!(destination, Some(Destination::Directory(path)) if path==prefix),
                "missing or conflicting private mapping for {}",
                artifact.name
            );
        }
        let (tree, mirrors) = match destination {
            None => (artifact.tree, artifact.downloads.as_slice()),
            Some(Destination::Directory(_)) => continue,
            Some(Destination::Tree(tree)) => (*tree, &[][..]),
        };
        let hash = tree.to_string();
        let path = Path::new("artifacts").join(&hash);
        access
            .tree(depots, &[path], tree, |server| {
                Ok(Fetch::Archive(
                    server_url(server, &["artifact", &hash])?,
                    mirrors,
                ))
            })
            .with_context(|| {
                let mut message = format!(
                    "{} {package} ({uuid}) Artifact {} ({hash})",
                    access.action(),
                    artifact.name
                );
                if dynamic && matches!(access, Access::Verify { .. }) {
                    message.push_str(". Run rgv sync --locked --allow-artifact-hooks");
                }
                if matches!(access, Access::Restore {store, ..} if store.offline) && artifact.lazy {
                    message.push_str(&format!(
                        " offline. Retry online with --prefetch-artifact {package}:{}",
                        artifact.name
                    ));
                }
                message
            })?;
    }
    Ok(())
}

pub(super) fn server_url(server: &Url, segments: &[&str]) -> Result<Url> {
    let mut url = server.clone();
    url.path_segments_mut()
        .map_err(|_| anyhow::anyhow!("invalid package server URL"))?
        .pop_if_empty()
        .extend(segments);
    Ok(url)
}

pub(super) fn slug(uuid: Uuid, tree: ObjectId) -> String {
    // Julia 1.12 hashes the native UInt128 bytes, then emits the low base-62 digit first.
    let crc = crc32c::crc32c(&uuid.as_u128().to_le_bytes());
    let mut crc = crc32c::crc32c_append(crc, tree.as_bytes());
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    (0..5)
        .map(|_| {
            let digit = alphabet[(crc % 62) as usize];
            crc /= 62;
            char::from(digit)
        })
        .collect()
}

enum Fetch<'a> {
    Archive(Url, &'a [Download]),
    Git(&'a GitSource),
}

struct TreeStore<'a> {
    cache: &'a Path,
    offline: bool,
    downloads: Option<(tokio::runtime::Runtime, SourceCache)>,
}

pub(super) fn package_sources(
    cache: &Path,
    server: &Url,
    offline: bool,
) -> impl FnMut(Uuid, &str) -> Result<PathBuf> {
    let mut store = TreeStore {
        cache,
        offline,
        downloads: None,
    };
    move |uuid, tree| {
        let id = tree.parse()?;
        if offline {
            let path = cache.join("trees").join(tree);
            return Ok(verify(&path, id)
                .context("package source unavailable offline")?
                .into_path());
        }
        let url = server_url(server, &["package", &uuid.to_string(), tree])?;
        Ok(store.cached_tree(id, Fetch::Archive(url, &[]))?.into_path())
    }
}

pub(super) fn download_registry(
    server: &Url,
    uuid: Uuid,
    tree: ObjectId,
    scratch: &Path,
    destination: &Path,
) -> Result<()> {
    let url = server_url(server, &["registry", &uuid.to_string(), &tree.to_string()])?;
    TreeStore {
        cache: scratch,
        offline: false,
        downloads: None,
    }
    .download(tree, url, &[], destination)?;
    Ok(())
}

impl Access<'_> {
    fn action(&self) -> &'static str {
        match self {
            Self::Restore { .. } => "install",
            Self::Verify { .. } => "verify",
        }
    }

    fn tree<'a>(
        &mut self,
        depots: &[PathBuf],
        paths: &[PathBuf],
        id: ObjectId,
        source: impl FnOnce(&Url) -> Result<Fetch<'a>>,
    ) -> Result<PathBuf> {
        for relative in paths {
            for depot in depots {
                let path = depot.join(relative);
                if existing(&path, id)?.is_some() {
                    return Ok(path);
                }
            }
        }
        let Self::Restore { store, server, .. } = self else {
            anyhow::bail!("missing tree {id} in Julia depots. Run rgv sync");
        };
        let target = depots
            .first()
            .context("no Julia depot configured")?
            .join(paths.first().context("no installation path")?);
        let _writer = lock_destination(&target)?;
        if existing(&target, id)?.is_none() {
            store.cached_tree(id, source(server)?)?.publish(&target)?;
        }
        Ok(target)
    }
}

impl TreeStore<'_> {
    fn cached_tree(&mut self, id: ObjectId, source: Fetch<'_>) -> Result<VerifiedTree> {
        let trees = self.cache.join("trees");
        let path = trees.join(id.to_string());
        if let Some(tree) = existing(&path, id)? {
            return Ok(tree);
        }
        let _writer = lock_destination(&path)?;
        if let Some(tree) = existing(&path, id)? {
            return Ok(tree);
        }

        let stage = tempfile::tempdir_in(&trees)?;
        let tree = match source {
            Fetch::Git(source) => {
                ensure!(!self.offline, "Git tree {id} is unavailable offline");
                git::materialize(source, git::Selection::Locked(id), stage.path())?;
                verify(stage.path(), id)?
            }
            Fetch::Archive(url, mirrors) => self.download(id, url, mirrors, stage.path())?,
        };
        tree.rename(&path)
    }

    fn download(
        &mut self,
        id: ObjectId,
        url: Url,
        mirrors: &[Download],
        dest: &Path,
    ) -> Result<VerifiedTree> {
        let downloads = self.cache.join("downloads");
        let (runtime, cache) = match &mut self.downloads {
            Some(pair) => pair,
            None => self
                .downloads
                .insert(open_downloads(&downloads, self.offline)?),
        };
        let fetch = |url, sha256| {
            let source = rattler_build_source_cache::Source::Url(UrlSource {
                urls: vec![url],
                checksums: vec![],
                // Rattler otherwise strips a single top-level directory during extraction.
                file_name: Some("raw".into()),
                attestation: None,
            });
            runtime
                .block_on(cache.get_source(&source))
                .map(|source| (source.path, sha256))
        };
        let mut result = fetch(url, None);
        for mirror in mirrors {
            match &result {
                Err(CacheError::Download(e)) if e.status() == Some(StatusCode::NOT_FOUND) => {
                    result = fetch(mirror.url.clone(), Some(mirror.sha256));
                }
                _ => break,
            }
        }
        if let Err(CacheError::DownloadMiddleware(reqwest_middleware::Error::Middleware(err))) =
            &result
            && err.is::<OfflineError>()
        {
            let path = self.cache.join("trees").join(id.to_string());
            anyhow::bail!("offline cache is missing {}", path.display());
        }
        let (archive, sha256) = result?;
        ensure!(
            archive.parent() == Some(downloads.as_path()) && archive.symlink_metadata()?.is_file(),
            "invalid cached archive {}",
            archive.display()
        );
        unpack(&archive, dest, id, sha256).inspect_err(|_| {
            // Without an archive checksum Rattler trusts any existing file at this URL.
            let _ = fs::remove_file(&archive);
        })
    }
}

fn open_downloads(
    downloads: &Path,
    offline: bool,
) -> Result<(tokio::runtime::Runtime, SourceCache)> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()?;
    let mut builder = reqwest_middleware::ClientBuilder::new(client);
    if offline {
        builder = builder.with(OfflineMiddleware);
    }
    let client = builder.build();
    let cache = runtime.block_on(
        SourceCacheBuilder::new()
            .cache_dir(downloads)
            .client(BaseClient::new_from_clients(client.clone(), client, None))
            .build(),
    )?;
    Ok((runtime, cache))
}

pub(super) fn lock_destination(path: &Path) -> Result<File> {
    fs::create_dir_all(path.parent().context("missing installation directory")?)?;
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))?;
    file.lock()?;
    Ok(file)
}

fn existing(path: &Path, expected: ObjectId) -> Result<Option<VerifiedTree>> {
    match path.symlink_metadata() {
        Ok(_) => verify(path, expected).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn unpack(
    archive: &Path,
    dest: &Path,
    expected: ObjectId,
    sha256: Option<Sha256Hash>,
) -> Result<VerifiedTree> {
    if let Some(digest) = sha256 {
        ensure!(
            compute_file_digest::<Sha256>(archive)? == digest,
            "archive SHA-256 mismatch"
        );
    }
    let mut gzip = MultiGzDecoder::new(File::open(archive)?);
    tar::Archive::new(&mut gzip).unpack(dest)?;
    // tar stops at its end marker before gzip has checked the trailer.
    io::copy(&mut gzip, &mut io::sink())?;
    verify(dest, expected)
}
