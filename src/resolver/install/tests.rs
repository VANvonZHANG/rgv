use super::{Target, restore};
use crate::resolver::environment::locked::{LockedEnvironment, LockedPackage, Origin, Source};
use crate::resolver::versions::Release;
use flate2::{Compression, write::GzEncoder};
use reqwest::Url;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;
use uuid::Uuid;

pub(in crate::resolver) struct Server {
    pub(in crate::resolver) url: Url,
    requests: Arc<Mutex<Vec<String>>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Server {
    pub(in crate::resolver) fn new(
        reply: impl FnMut(&str) -> Option<Vec<u8>> + Send + 'static,
    ) -> Self {
        Self::with_failure(
            reply,
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )
    }

    fn with_failure(
        mut reply: impl FnMut(&str) -> Option<Vec<u8>> + Send + 'static,
        failure: &'static [u8],
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        let worker = thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(&stream).lines();
                let Some(first) = lines.next() else { break };
                let first = first.unwrap();
                let path = first.split_whitespace().nth(1).unwrap();
                log.lock().unwrap().push(path.to_owned());
                for line in lines {
                    if line.unwrap().is_empty() {
                        break;
                    }
                }
                let Some(bytes) = reply(path) else {
                    stream.write_all(failure).unwrap();
                    continue;
                };
                let size = bytes.len();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
                stream.write_all(&bytes).unwrap();
            }
        });
        Self {
            url,
            requests,
            worker: Some(worker),
        }
    }

    pub(in crate::resolver) fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = TcpStream::connect(("127.0.0.1", self.url.port().unwrap()));
        let result = self.worker.take().unwrap().join();
        if !thread::panicking() {
            result.unwrap();
        }
    }
}

const TARGET: Target<'_> = Target {
    arch: "x86_64",
    os: "linux",
    libc: "glibc",
    julia_version: "1.12.7",
    tags: &|| panic!("basic platform matching must not query Julia"),
    allow_build_scripts: false,
    selector: None,
};
const ID: Uuid = uuid::uuid!("3f36b762-50ae-4175-9f9e-fc269e62a396");
const TREE: &str = "c71753f567daeb6570192ab50a7f74e18a68f14b";
const INSTALLED: &str = "depot/packages/Demo/Y20PU";

fn archive(bytes: &[u8], mode: u32, target: &str) -> Vec<u8> {
    let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    let mut file = tar::Header::new_gnu();
    file.set_size(bytes.len() as u64);
    file.set_mode(mode);
    tar.append_data(&mut file, "bin/tool", bytes).unwrap();
    let mut link = tar::Header::new_gnu();
    link.set_entry_type(tar::EntryType::Symlink);
    link.set_mode(0o777);
    link.set_size(0);
    tar.append_link(&mut link, "bin/demo", target).unwrap();
    tar.into_inner().unwrap().finish().unwrap()
}

fn package() -> Vec<u8> {
    archive(b"julia\n", 0o755, "tool")
}

fn demo_lock() -> LockedEnvironment {
    lock_for_tree(TREE.parse().unwrap())
}

fn lock_for_tree(tree: gix_hash::ObjectId) -> LockedEnvironment {
    let demo = LockedPackage {
        deps: Default::default(),
        name: "Demo".into(),
        source: Source::Tree {
            origin: Origin::Registered,
            version: Release::parse("1.0.0").unwrap(),
            tree,
        },
    };
    LockedEnvironment {
        manifest: "Manifest.toml".into(),
        packages: [(ID, demo)].into(),
    }
}

fn install(root: &Path, server: &Server, offline: bool) -> anyhow::Result<PathBuf> {
    let paths = restore(
        &demo_lock(),
        &[root.join("depot")],
        &root.join("cache"),
        &server.url,
        offline,
        TARGET,
        Default::default(),
    )?;
    Ok(paths.roots[&ID].clone())
}

#[test]
fn concurrent_installs_fetch_once_and_preserve_the_only_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let server = Server::new(|_| Some(package()));
    let start = Barrier::new(3);
    let install_into = |depot: &str| {
        start.wait();
        let paths = restore(
            &demo_lock(),
            &[root.join(depot)],
            &root.join("cache"),
            &server.url,
            false,
            TARGET,
            Default::default(),
        )
        .unwrap();
        let path = &paths.roots[&ID];
        assert_eq!(*path, root.join(depot).join("packages/Demo/Y20PU"));
        assert_eq!(
            fs::read_link(path.join("bin/demo")).unwrap(),
            Path::new("tool")
        );
        assert_eq!(fs::read(path.join("bin/demo")).unwrap(), b"julia\n");
        let mode = fs::metadata(path.join("bin/tool"))
            .unwrap()
            .permissions()
            .mode();
        assert_ne!(mode & 0o100, 0);
    };
    thread::scope(|scope| {
        for depot in ["depot", "depot", "another"] {
            scope.spawn(move || install_into(depot));
        }
    });
    assert_eq!(server.requests(), [format!("/package/{ID}/{TREE}")]);
}

#[test]
fn searches_all_current_slugs_before_reusing_a_legacy_slug() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let server = Server::new(|_| Some(package()));
    let current = install(root, &server, false)?;
    let first = root.join("first");
    let legacy = first.join("packages/Demo/Y20P");
    fs::create_dir_all(legacy.parent().unwrap())?;
    fs::rename(&current, &legacy)?;
    let depots = [first, root.join("depot")];
    let lookup = || {
        restore(
            &demo_lock(),
            &depots,
            &root.join("empty"),
            &server.url,
            true,
            TARGET,
            Default::default(),
        )
    };
    assert_eq!(lookup()?.roots[&ID], legacy);
    install(root, &server, true)?;
    assert_eq!(lookup()?.roots[&ID], current);
    assert_eq!(server.requests().len(), 1);
    Ok(())
}

#[test]
fn offline_miss_reports_the_missing_package_without_a_request() {
    let tmp = tempfile::tempdir().unwrap();
    let server = Server::new(|_| Some(package()));
    let error = install(tmp.path(), &server, true).unwrap_err().to_string();
    assert!(
        error.contains(&ID.to_string()) && error.contains(TREE),
        "{error}"
    );
    assert!(server.requests().is_empty());
}

#[test]
fn rejects_changed_contents_executable_bit_and_link_before_publication() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut replies = [
        archive(b"changed\n", 0o755, "tool"),
        archive(b"julia\n", 0o655, "tool"),
        archive(b"julia\n", 0o755, "./tool"),
        package(),
    ]
    .into_iter();
    let server = Server::new(move |_| replies.next());
    for attempts in 1..=3 {
        install(root, &server, false).unwrap_err();
        assert_eq!(server.requests().len(), attempts);
        assert!(!root.join(INSTALLED).exists());
        assert!(!root.join("cache/trees").join(TREE).exists());
    }
    assert_eq!(install(root, &server, false).unwrap(), root.join(INSTALLED));
    assert_eq!(server.requests().len(), 4);
}

#[test]
fn refuses_to_mask_tampering_in_the_first_depot_or_the_verified_cache() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let server = Server::new(|_| Some(package()));
    let first = install(root, &server, false)?;
    let cache = root.join("cache");
    let shared = root.join("shared");
    let lookup = |depots: &[PathBuf]| {
        restore(
            &demo_lock(),
            depots,
            &cache,
            &server.url,
            true,
            TARGET,
            Default::default(),
        )
    };
    let second = lookup(std::slice::from_ref(&shared))?.roots[&ID].clone();
    fs::write(first.join("bin/tool"), "changed")?;
    assert!(lookup(&[root.join("depot"), shared]).is_err());
    assert_eq!(fs::read(second.join("bin/tool"))?, b"julia\n");

    fs::write(cache.join("trees").join(TREE).join("bin/tool"), "changed")?;
    assert!(lookup(&[root.join("empty")]).is_err());
    assert!(!root.join("empty/packages/Demo/Y20PU").exists());
    assert_eq!(server.requests().len(), 1);
    Ok(())
}

#[test]
fn evicts_a_corrupt_raw_cache_entry_for_online_retry() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let server = Server::new(|_| Some(package()));
    let installed = install(root, &server, false).unwrap();
    fs::remove_dir_all(&installed).unwrap();
    fs::remove_dir_all(root.join("cache/trees").join(TREE)).unwrap();
    let expected = package();
    let raw = fs::read_dir(root.join("cache/downloads"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| fs::read(path).is_ok_and(|bytes| bytes == expected))
        .unwrap();
    fs::write(raw, archive(b"changed\n", 0o755, "tool")).unwrap();
    install(root, &server, false).unwrap_err();
    assert!(!installed.exists());
    assert_eq!(server.requests().len(), 1);
    assert_eq!(install(root, &server, false).unwrap(), installed);
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn interrupted_transfer_leaves_no_partial_tree_on_retry() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_owned();
    let mut interrupt = true;
    let server = Server::with_failure(
        move |_| {
            assert!(!root.join(INSTALLED).exists());
            assert!(!root.join("cache/trees").join(TREE).exists());
            if std::mem::take(&mut interrupt) {
                None
            } else {
                Some(package())
            }
        },
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nx",
    );
    let installed = install(tmp.path(), &server, false).unwrap();
    assert_eq!(fs::read(installed.join("bin/tool")).unwrap(), b"julia\n");
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn checks_declared_archive_digest_and_gzip_trailer() -> anyhow::Result<()> {
    use rattler_digest::{Sha256, compute_bytes_digest};
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("archive");
    let mut bytes = package();
    fs::write(&path, &bytes)?;
    let digest = compute_bytes_digest::<Sha256>(&bytes);
    let id = TREE.parse()?;
    let extract = |sha| {
        let dest = tempfile::tempdir()?;
        super::unpack(&path, dest.path(), id, sha).map(|_| ())
    };
    assert!(extract(Some(Default::default())).is_err());
    extract(Some(digest))?;
    bytes.truncate(bytes.len() - 4);
    fs::write(&path, bytes)?;
    assert!(extract(None).is_err());
    Ok(())
}

#[test]
fn tries_declared_mirrors_in_order_only_after_a_missing_object() -> anyhow::Result<()> {
    use super::{Download, Fetch, TreeStore};
    use rattler_digest::{Sha256, compute_bytes_digest};

    let tmp = tempfile::tempdir()?;
    let mut store = TreeStore {
        cache: tmp.path(),
        offline: false,
        downloads: None,
    };
    let server = Server::new(|path| (path == "/second").then(package));
    let mirrors = [
        Download {
            url: server.url.join("first")?,
            sha256: Default::default(),
        },
        Download {
            url: server.url.join("second")?,
            sha256: compute_bytes_digest::<Sha256>(&package()),
        },
    ];
    let unavailable = Server::with_failure(
        |_| None,
        b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    );
    let id = TREE.parse()?;
    let error = store
        .cached_tree(id, Fetch::Archive(unavailable.url.clone(), &mirrors))
        .unwrap_err();
    assert!(format!("{error:#}").contains("503"));
    assert!(server.requests().is_empty());

    store.cached_tree(id, Fetch::Archive(server.url.join("missing")?, &mirrors))?;
    assert_eq!(server.requests(), ["/missing", "/first", "/second"]);
    Ok(())
}

mod artifacts;
mod mirror;
