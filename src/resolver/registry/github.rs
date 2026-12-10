use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tempfile::NamedTempFile;
use ureq::Agent;

const GENERAL: &str = "https://raw.githubusercontent.com/JuliaRegistries/General";

pub(in crate::resolver) fn revision(input: &str) -> Result<String, String> {
    if input.len() != 40 || !input.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("expected a full 40-character General Git commit SHA".into());
    }
    Ok(input.to_ascii_lowercase())
}

pub(super) struct Github {
    agent: Agent,
    base: String,
    cache: Option<PathBuf>,
    offline: bool,
    requests: AtomicU64,
    bytes: AtomicU64,
}

impl Github {
    pub(super) fn new(commit: &str, cache: Option<&Path>, offline: bool) -> Self {
        let agent = Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .into();
        Self {
            agent,
            base: format!("{GENERAL}/{commit}"),
            cache: cache.map(|dir| dir.join("github-general-v1").join(commit)),
            offline,
            requests: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
        }
    }

    pub(super) fn traffic(&self) -> (u64, u64) {
        (
            self.requests.load(Ordering::Relaxed),
            self.bytes.load(Ordering::Relaxed),
        )
    }

    pub(super) fn read_many<const N: usize>(
        &self,
        paths: &[PathBuf; N],
    ) -> [io::Result<Vec<u8>>; N] {
        let all_cached = self.cache.as_ref().is_some_and(|dir| {
            paths.iter().all(|path| {
                let file = dir.join(path);
                file.is_file() || file.with_extension("missing").is_file()
            })
        });
        if all_cached || self.offline {
            return std::array::from_fn(|i| self.read(&paths[i]));
        }
        std::thread::scope(|scope| {
            let requests: [_; N] =
                std::array::from_fn(|i| scope.spawn(move || self.read(&paths[i])));
            requests.map(|handle| handle.join().expect("metadata reader panicked"))
        })
    }

    pub(super) fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        let mut url = self.base.clone();
        let mut cache = self.cache.clone();
        for component in path.components() {
            let Component::Normal(component) = component else {
                return Err(io::Error::other("invalid GitHub registry path"));
            };
            let name = component
                .to_str()
                .ok_or_else(|| io::Error::other("non-UTF-8 GitHub registry path"))?;
            url.push('/');
            for byte in name.bytes() {
                if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                    url.push(char::from(byte));
                } else {
                    use std::fmt::Write;
                    write!(url, "%{byte:02X}").unwrap();
                }
            }
            if let Some(cache) = &mut cache {
                cache.push(component);
            }
        }
        let missing = cache.as_ref().map(|file| file.with_extension("missing"));
        if let Some(file) = &cache {
            match fs::read(file) {
                Ok(bytes) => return Ok(bytes),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        if missing.as_ref().is_some_and(|path| path.is_file()) {
            return Err(io::Error::new(io::ErrorKind::NotFound, url));
        }
        if self.offline {
            return Err(io::Error::other(format!(
                "offline: no cached metadata for {url}"
            )));
        }

        self.requests.fetch_add(1, Ordering::Relaxed);
        let mut response = self
            .agent
            .get(&url)
            .call()
            .map_err(|error| io::Error::other(format!("{url}: {error}")))?;
        match response.status().as_u16() {
            200 => {
                let bytes = response
                    .body_mut()
                    .read_to_vec()
                    .map_err(|error| io::Error::other(format!("{url}: {error}")))?;
                self.bytes.fetch_add(bytes.len() as u64, Ordering::Relaxed);
                if let Some(file) = cache {
                    store(&file, &bytes)?;
                }
                Ok(bytes)
            }
            404 => {
                if let Some(file) = missing {
                    store(&file, b"")?;
                }
                Err(io::Error::new(io::ErrorKind::NotFound, url))
            }
            status => Err(io::Error::other(format!("{url}: HTTP {status}"))),
        }
    }
}

fn store(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().expect("remote cache has a parent directory");
    fs::create_dir_all(parent)?;
    let mut temp = NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}
