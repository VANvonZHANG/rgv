use super::{Release, Runtime};
use crate::resolver::cache_root;
use crate::resolver::environment::locked::{self, LockedProject};
use anyhow::{Context, Result, ensure};
use flate2::read::MultiGzDecoder;
use rattler_digest::{HashingWriter, Sha256, Sha256Hash, parse_digest_from_hex};
use reqwest::{Client, Url};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

mod retained;
#[cfg(test)]
mod tests;

const INDEX: &str = "https://julialang-s3.julialang.org/bin/versions.json";
const TARGET: &str = "x86_64-linux-gnu";

struct Archive {
    version: Release,
    url: Url,
    sha256: Sha256Hash,
    size: u64,
    metadata: Vec<u8>,
}

fn cached_digest(parent: &Path, version: &Release, kind: &str) -> Result<Option<String>> {
    let entries = match fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("read {}", parent.display())),
    };
    let mut selected = None;
    for entry in entries {
        let Ok(digest) = entry?.file_name().into_string() else {
            continue;
        };
        if digest.len() != 64
            || !digest
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            continue;
        }
        ensure!(
            selected.is_none(),
            "ambiguous Julia {version} {kind} in {}. Select a cache with a single match",
            parent.display()
        );
        selected = Some(digest);
    }
    Ok(selected)
}

fn release_dir(cache: &Path, version: &Release) -> PathBuf {
    cache
        .join("julia-v1")
        .join(version.to_string())
        .join(TARGET)
}

pub(super) fn installed(version: Release, depot_path: Option<&OsStr>) -> Result<Runtime> {
    let cache = cache_root().context("cannot locate the cache, set RGV_CACHE_DIR")?;
    let missing = || {
        format!(
            "Julia {version} is not installed for {TARGET}. Run rgv julia install {version} or pass --julia"
        )
    };
    let parent = release_dir(&cache.canonicalize().with_context(missing)?, &version);
    let root =
        parent.join(cached_digest(&parent, &version, "installations")?.with_context(missing)?);
    let binary = root.join("bin/julia");
    ensure!(
        binary.is_file() && binary.canonicalize()? == binary,
        "invalid Julia executable at {}. Pass --julia to select another installation",
        binary.display()
    );
    rustix::fs::access(&binary, rustix::fs::Access::EXEC_OK)
        .with_context(|| format!("cannot execute Julia at {}", binary.display()))?;
    let runtime = Runtime::from_binary(binary, depot_path)?;
    check_metadata(&runtime, &version)
        .with_context(|| format!("check installed Julia {version} at {}", root.display()))?;
    Ok(runtime)
}

fn check_metadata<'a>(runtime: &'a Runtime, version: &Release) -> Result<&'a Path> {
    ensure!(
        &runtime.version == version,
        "unexpected Julia header version {}",
        runtime.version
    );
    let toml = runtime
        .stdlibs
        .get("fa267f1f-6049-4f14-aa54-33bafae1ed76")
        .filter(|lib| lib.name == "TOML")
        .context("missing bundled TOML standard library")?;
    ensure!(
        toml.directory.canonicalize()? == toml.directory,
        "unexpected TOML standard library path"
    );
    Ok(&toml.directory)
}

pub(crate) fn install_julia(
    project: &Path,
    version: Option<&str>,
    cache: Option<PathBuf>,
    mode: crate::InstallMode,
) -> Result<PathBuf> {
    let (release, lock) = match version {
        Some(raw) => (Release::parse_exact(raw)?, None),
        None => {
            let target = locked::read_for_install(project)?;
            (target.version, target.lock)
        }
    };
    let version = release.to_string();
    let cache = cache
        .or_else(cache_root)
        .context("cannot locate the cache, pass --cache-dir")?;
    if mode == crate::InstallMode::Offline {
        return install_offline(&cache, &release, lock);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(600))
        .build()?;
    let index = runtime
        .block_on(async {
            let mut revalidate = false;
            loop {
                let mut request = client.get(INDEX);
                if revalidate {
                    request = request.header(reqwest::header::CACHE_CONTROL, "no-cache");
                }
                let response = request.send().await?.error_for_status()?;
                let status = response.status();
                let body = response.bytes().await?;
                if body.is_empty() {
                    ensure!(
                        !revalidate,
                        "empty response from {INDEX} after retry (HTTP {status})"
                    );
                    revalidate = true;
                    continue;
                }
                ensure!(
                    status == reqwest::StatusCode::OK,
                    "unexpected HTTP {status} from {INDEX}"
                );
                break Ok(body);
            }
        })
        .with_context(|| format!("fetch official Julia release metadata for {version}"))?;
    let archive = Archive::select(&index, release)
        .with_context(|| format!("select official Julia {version} for {TARGET}"))?;
    let parent = release_dir(&cache, &archive.version);
    fs::create_dir_all(&parent)?;
    let parent = parent.canonicalize()?;
    let digest = archive.digest();
    let dest = parent.join(&digest);
    let keep_archive = mode == crate::InstallMode::KeepArchive;
    let saved = retained::directory(&cache.canonicalize()?, &archive.version).join(&digest);
    let guard = if missing(&dest)? || (keep_archive && missing(&saved)?) {
        Some(
            crate::resolver::install::lock_destination(&dest)
                .with_context(|| format!("lock Julia installation at {}", dest.display()))?,
        )
    } else {
        None
    };
    let retain = || {
        runtime
            .block_on(archive.retain(&client, &saved))
            .with_context(|| format!("retain Julia archive at {}", saved.display()))
    };
    if guard.is_some() && missing(&dest)? {
        let stage = tempfile::tempdir_in(&parent)?;
        let file = if keep_archive {
            retain()?
        } else {
            runtime
                .block_on(archive.download(&client, tempfile::tempfile_in(stage.path())?))
                .context("download official Julia archive")?
        };
        archive.publish(file, stage.path(), &dest, lock)?;
    } else {
        verify(&dest, &archive.version, lock)
            .with_context(|| format!("reuse Julia at {}", dest.display()))?;
        if keep_archive {
            retain()?;
        }
    }
    eprintln!("Julia {version} for {TARGET}, SHA-256 {digest}");
    Ok(dest.join("bin/julia"))
}

fn create_cache_dir(parent: &Path, kind: &str) -> Result<()> {
    for ancestor in parent.ancestors() {
        if !missing(ancestor)? {
            ensure!(
                ancestor.canonicalize()? == ancestor,
                "unexpected {kind} directory at {}",
                ancestor.display()
            );
            break;
        }
    }
    fs::create_dir_all(parent)?;
    Ok(())
}

fn install_offline(
    cache: &Path,
    version: &Release,
    lock: Option<LockedProject>,
) -> Result<PathBuf> {
    let unavailable = || {
        format!(
            "no installation or prepared archive for Julia {version} on {TARGET} in {}. Run rgv julia install {version} --keep-archive online with the same cache",
            cache.display()
        )
    };
    let cache = cache.canonicalize().with_context(unavailable)?;
    let parent = release_dir(&cache, version);
    let archives = retained::directory(&cache, version);
    let mut guard = None;
    let digest = match cached_digest(&parent, version, "installations")? {
        Some(digest) => digest,
        None => {
            let digest =
                cached_digest(&archives, version, "archives")?.with_context(unavailable)?;
            create_cache_dir(&parent, "installation")?;
            guard = Some(crate::resolver::install::lock_destination(
                &parent.join(&digest),
            )?);
            digest
        }
    };
    let dest = parent.join(&digest);
    if guard.is_some() && missing(&dest)? {
        let saved = archives.join(&digest);
        let (archive, file) = retained::open(&saved, version)
            .with_context(|| format!("verify Julia {version} archive at {}", saved.display()))?;
        let stage = tempfile::tempdir_in(&parent)?;
        archive
            .publish(file, stage.path(), &dest, lock)
            .with_context(|| format!("rebuild Julia {version} at {}", dest.display()))?;
    } else {
        verify(&dest, version, lock)
            .with_context(|| format!("reuse Julia {version} offline at {}", dest.display()))?;
    }
    eprintln!("Julia {version} for {TARGET}, SHA-256 {digest}");
    Ok(dest.join("bin/julia"))
}

fn missing(path: &Path) -> io::Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e),
    }
}

impl Archive {
    fn digest(&self) -> String {
        self.sha256
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn select(index: &[u8], version: Release) -> Result<Self> {
        #[derive(Deserialize)]
        struct Metadata {
            stable: bool,
            files: Vec<Entry>,
        }
        #[derive(Deserialize, Serialize)]
        struct Entry {
            version: String,
            kind: String,
            extension: String,
            arch: String,
            os: String,
            triplet: String,
            url: String,
            sha256: String,
            size: u64,
        }

        let key = version.to_string();
        let index: serde_json::Value = serde_json::from_slice(index)?;
        let record = index
            .get(&key)
            .context("release not in the official Julia index")?;
        let metadata = Metadata::deserialize(record).context("invalid release metadata")?;
        ensure!(metadata.stable, "expected a stable release");
        let mut matches = metadata.files.into_iter().filter(|entry| {
            entry.version == key
                && entry.kind == "archive"
                && entry.extension == "tar.gz"
                && entry.arch == "x86_64"
                && entry.os == "linux"
                && entry.triplet == TARGET
        });
        let file = matches
            .next()
            .with_context(|| format!("no official archive for {TARGET}"))?;
        ensure!(matches.next().is_none(), "ambiguous archives for {TARGET}");
        let url = Url::parse(&file.url)?;
        ensure!(
            url.scheme() == "https"
                && url.origin() == Url::parse(INDEX)?.origin()
                && url.username().is_empty()
                && url.password().is_none(),
            "expected an official Julia HTTPS archive URL"
        );
        let sha256 =
            parse_digest_from_hex::<Sha256>(&file.sha256).context("invalid archive SHA-256")?;
        ensure!(file.size > 0, "missing archive size");
        let metadata = serde_json::json!({key: {"stable": true, "files": [file]}});
        Ok(Self {
            version,
            url,
            sha256,
            size: file.size,
            metadata: serde_json::to_vec(&metadata)?,
        })
    }

    async fn download(&self, client: &Client, file: File) -> Result<File> {
        eprintln!("Downloading Julia {} for {TARGET}...", self.version);
        let mut response = client
            .get(self.url.clone())
            .send()
            .await?
            .error_for_status()?;
        let mut file = HashingWriter::<_, Sha256>::new(file);
        let mut size = 0;
        while let Some(chunk) = response.chunk().await? {
            size += chunk.len() as u64;
            ensure!(
                size <= self.size,
                "archive exceeds expected size {}",
                self.size
            );
            file.write_all(&chunk)?;
        }
        ensure!(
            size == self.size,
            "expected {} bytes, downloaded {size}",
            self.size
        );
        self.verified_file(file.finalize())
    }

    fn verified_file(&self, (mut file, hash): (File, Sha256Hash)) -> Result<File> {
        ensure!(hash == self.sha256, "archive SHA-256 mismatch");
        file.rewind()?;
        Ok(file)
    }

    fn publish(
        &self,
        file: File,
        stage: &Path,
        dest: &Path,
        lock: Option<LockedProject>,
    ) -> Result<()> {
        let mut gzip = MultiGzDecoder::new(file);
        tar::Archive::new(&mut gzip).unpack(stage)?;
        io::copy(&mut gzip, &mut io::sink())?;
        let root = stage.join(format!("julia-{}", self.version));
        verify(&root, &self.version, lock)?;
        renameat_with(CWD, &root, CWD, dest, RenameFlags::NOREPLACE)
            .with_context(|| format!("publish Julia at {}", dest.display()))?;
        Ok(())
    }
}

fn verify(root: &Path, version: &Release, lock: Option<LockedProject>) -> Result<()> {
    let binary = root.join("bin/julia");
    ensure!(
        binary.canonicalize().context("locate bin/julia")? == binary,
        "unexpected Julia executable path"
    );
    let runtime = Runtime::from_binary(binary, None)?;
    let toml = check_metadata(&runtime, version)?;
    let output = Command::new(&runtime.binary)
        .current_dir(root)
        .env_clear()
        .env("JULIA_DEPOT_PATH", "")
        .env("JULIA_LOAD_PATH", "@stdlib")
        .args([
            "--startup-file=no",
            "--history-file=no",
            "--compiled-modules=existing",
            "-e",
            "using TOML
             println(VERSION)
             println(Sys.MACHINE)
             println(realpath(Sys.BINDIR))
             println(realpath(pkgdir(TOML)))",
        ])
        .output()
        .context("launch Julia probe")?;
    ensure!(
        output.status.success(),
        "Julia probe failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let expected = format!(
        "{}\n{TARGET}\n{}\n{}\n",
        version,
        root.join("bin").display(),
        toml.display()
    );
    ensure!(
        output.stdout == expected.as_bytes(),
        "expected Julia {} for {TARGET} with bundled TOML at {}, got {}",
        version,
        root.display(),
        String::from_utf8_lossy(&output.stdout).trim()
    );
    if let Some(lock) = lock {
        lock.validate(&runtime.version, &runtime.stdlibs)?;
    }
    Ok(())
}
