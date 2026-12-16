use super::*;
use crate::resolver::{SolveTask, environment, install::Server, resolvo::SolveError};
use flate2::{Compression, write::GzEncoder};
use std::path::PathBuf;
use std::sync::Barrier;
use std::thread;

const UUID: Uuid = uuid::uuid!("0418fd2b-016c-4321-bdad-d6fef4aa909b");
const READER: &str = "00000000-0000-0000-0000-000000000001";
const CORE: &str = "00000000-0000-0000-0000-000000000002";
const MANIFEST: &str = "manifest_format = '2.1'\n";

struct Fixture {
    _root: tempfile::TempDir,
    registry: PathBuf,
    cache: PathBuf,
    project: PathBuf,
}

impl Fixture {
    fn new() -> Result<Self> {
        let root = tempfile::tempdir()?;
        let registry = root.path().join("private");
        let project = root.path().join("project");
        let cache = root.path().join("cache");
        fs::create_dir(&project)?;
        fs::create_dir(&registry)?;
        let mut index = format!("name = 'Private'\nuuid = '{UUID}'\n[packages]\n");
        for (name, uuid) in [("Reader", READER), ("CoreLib", CORE)] {
            index.push_str(&format!("{uuid} = {{name = '{name}', path = '{name}'}}\n"));
            let dir = registry.join(name);
            fs::create_dir(&dir)?;
            fs::write(
                dir.join("Package.toml"),
                format!("name = '{name}'\nuuid = '{uuid}'\n"),
            )?;
            let mut versions = format!("['1.0.0']\ngit-tree-sha1 = '{}'\n", "a".repeat(40));
            if uuid == CORE {
                versions.push_str(&format!(
                    "['2.0.0']\ngit-tree-sha1 = '{}'\n",
                    "b".repeat(40)
                ));
            }
            fs::write(dir.join("Versions.toml"), versions)?;
        }
        fs::write(registry.join("Registry.toml"), index)?;
        fs::write(
            registry.join("Reader/Deps.toml"),
            format!("['1']\nCoreLib = '{CORE}'\n"),
        )?;
        fs::write(
            registry.join("Reader/Compat.toml"),
            "['1']\nCoreLib = '1'\n",
        )?;
        fs::write(
            project.join("Project.toml"),
            format!("[deps]\nReader = '{READER}'\n"),
        )?;
        fs::write(project.join("Manifest.toml"), MANIFEST)?;
        Ok(Self {
            _root: root,
            registry,
            cache,
            project,
        })
    }

    fn snapshot(&self) -> Result<Snapshot> {
        Ok(Snapshot {
            uuid: UUID,
            tree: install::tree_id(&self.registry, &self.registry)?,
        })
    }

    fn archive(&self) -> Result<Vec<u8>> {
        let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        tar.append_dir_all(".", &self.registry)?;
        Ok(tar.into_inner()?.finish()?)
    }

    fn server(&self) -> Result<Server> {
        let archive = self.archive()?;
        Ok(Server::new(move |_| Some(archive.clone())))
    }

    fn task(&self, snapshot: Snapshot, source: Source<'_>) -> Result<SolveTask> {
        let version = Release::parse("1.13.5")?;
        let registry = snapshot.open(&self.cache, source, HashMap::new(), &version)?;
        Ok(environment::load(&self.project, &version, registry, None)?)
    }

    fn failure(&self, snapshot: Snapshot, source: Source<'_>) -> String {
        let error = self
            .task(snapshot, source)
            .err()
            .expect("invalid snapshot accepted");
        let message = format!("{error:#}");
        assert!(message.contains(&snapshot.uuid.to_string()), "{message}");
        assert!(message.contains(&snapshot.tree.to_string()), "{message}");
        message
    }

    fn cached(&self, snapshot: Snapshot) -> PathBuf {
        self.cache
            .join("registries-v1")
            .join(snapshot.uuid.to_string())
            .join(snapshot.tree.to_string())
    }

    fn unchanged(&self) -> Result<()> {
        assert_eq!(
            fs::read_to_string(self.project.join("Project.toml"))?,
            format!("[deps]\nReader = '{READER}'\n")
        );
        assert_eq!(
            fs::read_to_string(self.project.join("Manifest.toml"))?,
            MANIFEST
        );
        assert_eq!(fs::read_dir(&self.project)?.count(), 2);
        Ok(())
    }
}

#[test]
fn discovers_general_by_uuid_under_the_configured_server_path() -> Result<()> {
    let tree = "bb9b0b8800af554b5120a967a38e0f1afe32f7ca";
    let general = super::super::GENERAL;
    let server = Server::new(move |_| {
        Some(
            format!(
                "/registry/{UUID}/{}\n/registry/{general}/{tree}\n",
                "a".repeat(40)
            )
            .into_bytes(),
        )
    });
    let snapshot = Snapshot::general(&server.url.join("mirror/")?)?;
    assert_eq!(snapshot.uuid.to_string(), general);
    assert_eq!(snapshot.tree.to_string(), tree);
    assert_eq!(server.requests(), ["/mirror/registries"]);
    Ok(())
}

#[test]
fn simultaneous_cold_solves_share_one_download_and_reopen_offline() -> Result<()> {
    let f = Fixture::new()?;
    let snapshot = f.snapshot()?;
    let server = f.server()?;
    let start = Barrier::new(3);
    let solve = || {
        start.wait();
        f.task(snapshot, Source::Server(&server.url))
            .unwrap()
            .solve_resolvo()
            .unwrap()
    };
    let online = thread::scope(|scope| {
        let a = scope.spawn(solve);
        let b = scope.spawn(solve);
        let graph = solve();
        assert_eq!(a.join().unwrap(), graph);
        assert_eq!(b.join().unwrap(), graph);
        graph
    });
    assert_eq!(online.registry_uuid, UUID.to_string());
    assert_eq!(online.packages[READER].dependencies.required, [CORE]);
    assert_eq!(online.packages[CORE].version, "1.0.0");
    assert_eq!(online.packages.len(), 2);
    assert_eq!(
        server.requests(),
        [format!("/registry/{UUID}/{}", snapshot.tree)]
    );
    fs::remove_dir_all(&f.registry)?;
    assert_eq!(fs::read_dir(&f.cache)?.count(), 1);
    assert!(f.cached(snapshot).join("Registry.toml").is_file());
    assert_eq!(
        f.task(snapshot, Source::Offline)?.solve_resolvo().unwrap(),
        online
    );
    f.unchanged()?;

    let conflict =
        format!("[deps]\nReader = '{READER}'\nCoreLib = '{CORE}'\n[compat]\nCoreLib = '2'\n");
    fs::write(f.project.join("Project.toml"), &conflict)?;
    let Err(SolveError::Conflict(message)) = f.task(snapshot, Source::Offline)?.solve_resolvo()
    else {
        panic!("expected a dependency conflict");
    };
    assert!(
        message.contains("Reader") && message.contains("CoreLib"),
        "{message}"
    );
    assert_eq!(server.requests().len(), 1);
    assert_eq!(
        fs::read_to_string(f.project.join("Project.toml"))?,
        conflict
    );
    assert_eq!(
        fs::read_to_string(f.project.join("Manifest.toml"))?,
        MANIFEST
    );
    Ok(())
}

#[test]
fn cached_snapshots_are_independent_of_source_edits_and_each_other() -> Result<()> {
    let f = Fixture::new()?;
    let original = f.snapshot()?;
    let first = f.task(original, Source::Server(&f.server()?.url))?;
    fs::write(
        f.registry.join("Reader/Compat.toml"),
        "['1']\nCoreLib = '2'\n",
    )?;
    let changed = f.snapshot()?;
    assert_ne!(original.tree, changed.tree);
    f.failure(changed, Source::Offline);
    let second = f.task(changed, Source::Server(&f.server()?.url))?;
    fs::remove_dir_all(&f.registry)?;
    for (snapshot, task, expected) in [(original, first, "1.0.0"), (changed, second, "2.0.0")] {
        let graph = task.solve_resolvo().unwrap();
        assert_eq!(graph.packages[CORE].version, expected);
        assert_eq!(
            f.task(snapshot, Source::Offline)?.solve_resolvo().unwrap(),
            graph
        );
    }
    f.unchanged()
}

#[test]
fn missing_corrupt_and_interrupted_snapshots_require_a_verified_refill() -> Result<()> {
    let f = Fixture::new()?;
    let snapshot = f.snapshot()?;
    let archive = f.archive()?;
    let mut responses = [
        archive[..archive.len() - 6].to_vec(),
        archive.clone(),
        archive,
    ]
    .into_iter();
    let server = Server::new(move |_| responses.next());
    let online = || Source::Server(&server.url);
    assert!(f.failure(snapshot, Source::Offline).contains("offline"));
    assert!(server.requests().is_empty());
    f.failure(snapshot, online());
    assert!(!f.cached(snapshot).exists());
    f.failure(snapshot, Source::Offline);
    f.unchanged()?;
    let graph = f.task(snapshot, online())?.solve_resolvo().unwrap();
    fs::remove_file(f.cached(snapshot).join("Reader/Compat.toml"))?;
    assert!(
        f.failure(snapshot, Source::Offline)
            .contains("tree mismatch")
    );
    assert_eq!(server.requests().len(), 2);
    f.unchanged()?;
    assert_eq!(f.task(snapshot, online())?.solve_resolvo().unwrap(), graph);
    assert_eq!(
        f.task(snapshot, Source::Offline)?.solve_resolvo().unwrap(),
        graph
    );
    assert_eq!(server.requests().len(), 3);
    f.unchanged()
}

#[test]
fn invalid_identity_or_incomplete_input_is_never_published() -> Result<()> {
    let f = Fixture::new()?;
    let snapshot = f.snapshot()?;
    let other = Snapshot {
        uuid: Uuid::nil(),
        ..snapshot
    };
    let server = f.server()?;
    assert!(
        f.failure(other, Source::Server(&server.url))
            .contains("registry UUID mismatch")
    );
    assert!(!f.cached(other).exists());
    fs::write(
        f.registry.join("Reader/Package.toml"),
        format!("name = 'Reader'\nuuid = '{CORE}'\n"),
    )?;
    let wrong = f.snapshot()?;
    assert!(
        f.failure(wrong, Source::Server(&server.url))
            .contains("tree mismatch")
    );
    assert!(
        f.failure(wrong, Source::Server(&f.server()?.url))
            .contains("package identity mismatch")
    );
    assert!(!f.cached(wrong).exists());
    fs::write(
        f.registry.join("Reader/Package.toml"),
        format!("name = 'Reader'\nuuid = '{READER}'\n"),
    )?;
    fs::remove_file(f.registry.join("CoreLib/Versions.toml"))?;
    let incomplete = f.snapshot()?;
    assert!(
        f.failure(incomplete, Source::Server(&f.server()?.url))
            .contains("missing Versions.toml")
    );
    assert!(!f.cached(incomplete).exists());
    f.unchanged()
}

#[test]
#[ignore = "requires Julia and RGV_ZSTD_MIRROR prepared by zstd-smoke/prepare.sh"]
fn solve_from_pinned_general() -> Result<()> {
    use crate::resolver::{Source as PackageSource, runtime::Runtime};
    use std::env;

    let mirror = PathBuf::from(env::var("RGV_ZSTD_MIRROR")?);
    let julia = env::var_os("RGV_JULIA").unwrap_or_else(|| "julia".into());
    let server = Server::new(move |path| fs::read(mirror.join(path.strip_prefix('/')?)).ok());
    let snapshot = Snapshot {
        uuid: super::super::GENERAL.parse()?,
        tree: "bb9b0b8800af554b5120a967a38e0f1afe32f7ca".parse()?,
    };
    let tmp = tempfile::tempdir()?;
    let project = tmp.path();
    let wrappers = "692b3bcd-3c85-4b1f-b108-f13ce0eb3210";
    fs::write(
        project.join("Project.toml"),
        format!("[deps]\nJLLWrappers = '{wrappers}'\n"),
    )?;
    let solve = |source| -> Result<_> {
        let runtime = Runtime::read(project, &julia, None, None)?;
        let registry = snapshot.open(
            &project.join("cache"),
            source,
            runtime.stdlibs,
            &runtime.version,
        )?;
        let task = environment::load(project, &runtime.version, registry, None)?;
        Ok(task.solve_resolvo().unwrap())
    };
    let graph = solve(Source::Server(&server.url))?;
    assert_eq!(graph.packages[wrappers].version, "1.8.0");
    assert_eq!(
        graph.packages[wrappers].source,
        PackageSource::Registered {
            tree: "7204148362dafe5fe6a273f855b8ccbe4df8173e".into(),
        }
    );
    assert_eq!(solve(Source::Offline)?, graph);
    assert_eq!(server.requests().len(), 1);
    Ok(())
}
