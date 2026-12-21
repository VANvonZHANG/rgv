use super::{Release, Runtime};
use crate::resolver::cache_root;
use crate::resolver::environment::locked::{self, LockedProject};
use anyhow::{Context, Result, ensure};
use flate2::read::MultiGzDecoder;
use rattler_digest::{HashingWriter, Sha256, Sha256Hash, parse_digest_from_hex};
use reqwest::{Client, Url};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use serde::Deserialize;
use std::fs::{self, File};
use std::io::{self, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[cfg(test)]
mod tests;

const INDEX: &str = "https://julialang-s3.julialang.org/bin/versions.json";
const TARGET: &str = "x86_64-linux-gnu";

struct Archive {
    version: Release,
    url: Url,
    sha256: Sha256Hash,
    size: u64,
}

pub(crate) fn install_julia(
    project: &Path,
    version: Option<&str>,
    cache: Option<PathBuf>,
) -> Result<PathBuf> {
    let (release, lock) = match version {
        Some(raw) => (Release::parse_exact(raw)?, None),
        None => {
            let (release, lock) = locked::read_for_install(project)?;
            (release, Some(lock))
        }
    };
    let version = release.to_string();
    let cache = cache
        .or_else(cache_root)
        .context("cannot locate the cache, pass --cache-dir")?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let client = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(600))
        .build()?;
    let index = runtime
        .block_on(async {
            client
                .get(INDEX)
                .send()
                .await?
                .error_for_status()?
                .bytes()
                .await
        })
        .with_context(|| format!("fetch official Julia release metadata for {version}"))?;
    let archive = Archive::select(&index, release)
        .with_context(|| format!("select official Julia {version} for {TARGET}"))?;
    let parent = cache.join("julia-v1").join(&version).join(TARGET);
    fs::create_dir_all(&parent)?;
    let parent = parent.canonicalize()?;
    let digest: String = archive
        .sha256
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let dest = parent.join(&digest);
    if let Some(_guard) = claim_download(&dest)? {
        let stage = tempfile::tempdir_in(&parent)?;
        eprintln!("Downloading Julia {version} for {TARGET}...");
        let file = runtime
            .block_on(archive.download(&client, stage.path()))
            .context("download official Julia archive")?;
        archive.publish(file, stage.path(), &dest, lock)?;
    } else {
        archive
            .verify(&dest, lock)
            .with_context(|| format!("reuse Julia at {}", dest.display()))?;
    }
    eprintln!("Julia {version} for {TARGET}, SHA-256 {digest}");
    Ok(dest.join("bin/julia"))
}

fn claim_download(dest: &Path) -> Result<Option<File>> {
    let missing = || match dest.symlink_metadata() {
        Ok(_) => Ok(false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e),
    };
    if !missing()? {
        return Ok(None);
    }
    let guard = crate::resolver::install::lock_destination(dest)
        .with_context(|| format!("lock Julia installation at {}", dest.display()))?;
    Ok(missing()?.then_some(guard))
}

impl Archive {
    fn select(index: &[u8], version: Release) -> Result<Self> {
        #[derive(Deserialize)]
        struct Metadata {
            stable: bool,
            files: Vec<Entry>,
        }
        #[derive(Deserialize)]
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
        Ok(Self {
            version,
            url,
            sha256,
            size: file.size,
        })
    }

    async fn download(&self, client: &Client, stage: &Path) -> Result<HashingWriter<File, Sha256>> {
        let mut response = client
            .get(self.url.clone())
            .send()
            .await?
            .error_for_status()?;
        let mut file = HashingWriter::new(tempfile::tempfile_in(stage)?);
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
        Ok(file)
    }

    fn publish(
        &self,
        download: HashingWriter<File, Sha256>,
        stage: &Path,
        dest: &Path,
        lock: Option<LockedProject>,
    ) -> Result<()> {
        let (mut file, hash) = download.finalize();
        ensure!(hash == self.sha256, "archive SHA-256 mismatch");
        file.rewind()?;
        let mut gzip = MultiGzDecoder::new(file);
        tar::Archive::new(&mut gzip).unpack(stage)?;
        io::copy(&mut gzip, &mut io::sink())?;
        let root = stage.join(format!("julia-{}", self.version));
        self.verify(&root, lock)?;
        renameat_with(CWD, &root, CWD, dest, RenameFlags::NOREPLACE)
            .with_context(|| format!("publish Julia at {}", dest.display()))?;
        Ok(())
    }

    fn verify(&self, root: &Path, lock: Option<LockedProject>) -> Result<()> {
        let binary = root.join("bin/julia");
        ensure!(
            binary.canonicalize().context("locate bin/julia")? == binary,
            "unexpected Julia executable path"
        );
        let runtime = Runtime::from_binary(binary, None)?;
        ensure!(
            runtime.version == self.version,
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
            self.version,
            root.join("bin").display(),
            toml.directory.display()
        );
        ensure!(
            output.stdout == expected.as_bytes(),
            "expected Julia {} for {TARGET} with bundled TOML at {}, got {}",
            self.version,
            root.display(),
            String::from_utf8_lossy(&output.stdout).trim()
        );
        if let Some(lock) = lock {
            lock.validate(&runtime.version, &runtime.stdlibs)?;
        }
        Ok(())
    }
}
