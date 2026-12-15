use super::*;
use std::fs;

pub(super) const CORE: &str = "00000000-0000-0000-0000-000000000001";
const READER: &str = "00000000-0000-0000-0000-000000000002";
const WRITER: &str = "00000000-0000-0000-0000-000000000003";
const ADAPTER: &str = "00000000-0000-0000-0000-000000000005";
const STDLIB: &str = "00000000-0000-0000-0000-000000000077";
const REGISTRY: &str = "00000000-0000-0000-0000-000000000010";

pub(super) fn fixture(root: &Path) -> io::Result<Registry> {
    let mut index = format!("name = 'ResolverFixture'\nuuid = '{REGISTRY}'\n[packages]\n");
    for (name, uuid) in [
        ("CoreLib", CORE),
        ("Reader", READER),
        ("Writer", WRITER),
        ("Adapter", ADAPTER),
    ] {
        index.push_str(&format!(
            "{uuid} = {{ name = '{name}', path = '{name}' }}\n"
        ));
        let dir = root.join(name);
        fs::create_dir(&dir)?;
        fs::write(
            dir.join("Package.toml"),
            format!("name = '{name}'\nuuid = '{uuid}'\n"),
        )?;
        let mut versions = format!("['1.0.0']\ngit-tree-sha1 = '{}'\n", "a".repeat(40));
        if name == "CoreLib" {
            versions.push_str(&format!(
                "['1.1.0']\ngit-tree-sha1 = '{}'\n['2.0.0']\ngit-tree-sha1 = '{}'\n",
                "B".repeat(40),
                "c".repeat(40)
            ));
        }
        fs::write(dir.join("Versions.toml"), versions)?;
    }
    fs::write(root.join("Registry.toml"), index)?;
    fs::write(
        root.join("Reader/Deps.toml"),
        format!("['1']\nCoreLib = '{CORE}'\nExampleStdlib = '{STDLIB}'\n"),
    )?;
    fs::write(root.join("Reader/Compat.toml"), "['1']\nCoreLib = '1'\n")?;
    fs::write(
        root.join("Adapter/Deps.toml"),
        format!("['1']\nCoreLib = '{CORE}'\n"),
    )?;
    fs::write(
        root.join("Adapter/WeakDeps.toml"),
        format!("['1']\nWriter = '{WRITER}'\n"),
    )?;
    let directory = root.join("ExampleStdlib");
    fs::create_dir(&directory)?;
    fs::write(directory.join("Project.toml"), "[deps]\n")?;
    let builtin = registry::Builtin {
        name: "ExampleStdlib".into(),
        version: "2.3.0".into(),
        directory,
    };
    Registry::open(
        RegistrySource::Snapshot(root),
        false,
        false,
        HashMap::from([(STDLIB.into(), builtin)]),
        "1.13.2".into(),
        &mut Default::default(),
    )
}

#[test]
fn preview_returns_shared_dependencies_and_renders_manifest_changes() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let registry = fixture(root)?;
    let project = format!(
        "[deps]\nReader = '{READER}'\nAdapter = '{ADAPTER}'\n[weakdeps]\nWriter = '{WRITER}'\n"
    );
    let manifest = format!(
        "[[CoreLib]]\nuuid = '{CORE}'\nversion = '2.0.0'\n[[Writer]]\nuuid = '{WRITER}'\nversion = '1.0.0'\n[[Reader]]\nuuid = '{READER}'\nversion = '1.0.0'\n"
    );
    fs::write(root.join("Project.toml"), &project)?;
    fs::write(root.join("Manifest.toml"), &manifest)?;
    let task = environment::load(
        root,
        &versions::Release::parse("1.13.2")?,
        registry,
        None,
        None,
    )?;
    let graph = task.solve_pubgrub(false, &mut Profile::default()).unwrap();
    assert_eq!(graph.registry_uuid, REGISTRY);
    assert_eq!(graph.roots.required, [READER, ADAPTER]);
    assert_eq!(graph.roots.weak, [WRITER]);
    assert_eq!(graph.packages.len(), 4);
    assert_eq!(graph.packages[READER].dependencies.required, [CORE, STDLIB]);
    assert_eq!(graph.packages[ADAPTER].dependencies.required, [CORE]);
    assert_eq!(graph.packages[ADAPTER].dependencies.weak, [WRITER]);
    assert_eq!(graph.packages[STDLIB].source, Source::Stdlib);
    assert_eq!(graph.packages[STDLIB].version, "2.3.0");
    assert_eq!(
        graph.packages[CORE],
        SelectedPackage {
            name: "CoreLib".into(),
            version: "1.1.0".into(),
            source: Source::Registered {
                tree: "b".repeat(40)
            },
            dependencies: Links::default(),
        }
    );
    assert_eq!(
        graph.selected_sources(),
        [
            ("Adapter".into(), ADAPTER.into(), "a".repeat(40)),
            ("CoreLib".into(), CORE.into(), "b".repeat(40)),
            ("Reader".into(), READER.into(), "a".repeat(40)),
        ]
    );
    let mut output = Vec::new();
    task.write_changes(&graph, &mut output, false)?;
    assert_eq!(
        String::from_utf8(output).unwrap(),
        format!(
            "Preview for project with Julia 1.13.2 and registry ResolverFixture\n\
         + Adapter [{ADAPTER}] 1.0.0\n\
         ~ CoreLib [{CORE}] 2.0.0 -> 1.1.0\n\
         - Writer [{WRITER}] 1.0.0\n\
         3 package changes; 1 kept at their Manifest versions\n"
        )
    );
    assert_eq!(fs::read_to_string(root.join("Project.toml"))?, project);
    assert_eq!(fs::read_to_string(root.join("Manifest.toml"))?, manifest);
    Ok(())
}

#[test]
fn resolvo_enforces_weak_compat_only_when_another_package_requires_core() -> io::Result<()> {
    const MISSING: &str = "00000000-0000-0000-0000-000000000099";
    let weak = format!("CoreLib = '{CORE}'\nMissing = '{MISSING}'\n");
    for project_weak in [true, false] {
        for (add, compat) in [
            (None, "3.0.0"),
            (Some("Reader"), "1.0.0"),
            (Some("Reader"), "2.0.0"),
        ] {
            let dir = tempfile::tempdir()?;
            let root = dir.path();
            let registry = fixture(root)?;
            let project = if project_weak {
                format!(
                    "[deps]\nCoreLib = '{CORE}'\n[weakdeps]\n{weak}[compat]\nCoreLib = '={compat}'\n"
                )
            } else {
                fs::write(root.join("Adapter/WeakDeps.toml"), format!("['1']\n{weak}"))?;
                fs::write(
                    root.join("Adapter/WeakCompat.toml"),
                    format!("['1']\nCoreLib = '{compat}'\n"),
                )?;
                format!("[deps]\nAdapter = '{ADAPTER}'\n")
            };
            fs::write(root.join("Project.toml"), project)?;
            let task = environment::load(
                root,
                &versions::Release::parse("1.13.2")?,
                registry,
                add,
                None,
            )?;
            let result = task.solve_resolvo();
            assert!(!root.join("packages").exists());
            if compat == "2.0.0" {
                assert!(matches!(result, Err(resolvo::SolveError::Conflict(_))));
                continue;
            }
            let graph = result.unwrap();
            let links = if project_weak {
                &graph.roots
            } else {
                &graph.packages[ADAPTER].dependencies
            };
            assert_eq!(links.weak, [CORE, MISSING]);
            assert!(!links.required.iter().any(|id| id == CORE));
            assert!(!graph.packages.contains_key(MISSING));
            if add.is_some() {
                assert_eq!(graph.packages[READER].dependencies.required, [CORE, STDLIB]);
                assert_eq!(graph.packages[CORE].version, "1.0.0");
            } else {
                assert!(!graph.packages.contains_key(CORE));
            }
        }
    }
    Ok(())
}

#[test]
fn resolvo_previews_a_registered_release_without_writes() -> io::Result<()> {
    for (compat, expected) in [
        ("1", Some(("1.1.0", "b"))),
        ("=1.0.0", Some(("1.0.0", "a"))),
        ("3", None),
    ] {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let registry = fixture(root)?;
        let project = format!("[deps]\nCoreLib = '{CORE}'\n[compat]\nCoreLib = '{compat}'\n");
        let manifest = "manifest_format = '2.0'\n";
        fs::write(root.join("Project.toml"), &project)?;
        fs::write(root.join("Manifest.toml"), manifest)?;
        let task = environment::load(
            root,
            &versions::Release::parse("1.13.2")?,
            registry,
            None,
            None,
        )?;
        let result = task.solve_resolvo();
        if let Some((version, tree)) = expected {
            let graph = result.unwrap();
            assert_eq!(graph.registry_uuid, REGISTRY);
            assert_eq!(graph.roots.required, [CORE]);
            assert_eq!(graph.packages.len(), 1);
            assert_eq!(graph.packages[CORE].version, version);
            assert_eq!(
                graph.packages[CORE].source,
                Source::Registered {
                    tree: tree.repeat(40)
                }
            );
        } else {
            assert!(matches!(result, Err(resolvo::SolveError::Conflict(_))));
        }
        assert_eq!(fs::read_to_string(root.join("Project.toml"))?, project);
        assert_eq!(fs::read_to_string(root.join("Manifest.toml"))?, manifest);
        assert!(!root.join("packages").exists());
    }
    Ok(())
}

#[test]
fn resolvo_backtracks_to_share_one_core_release() -> io::Result<()> {
    const MISSING: &str = "00000000-0000-0000-0000-000000000099";
    enum Case {
        Backtrack,
        Conflict,
        ReadError,
        MissingUuid,
        MissingVersions,
    }
    for case in [
        Case::Backtrack,
        Case::Conflict,
        Case::ReadError,
        Case::MissingUuid,
        Case::MissingVersions,
    ] {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let registry = fixture(root)?;
        fs::write(
            root.join("Writer/Versions.toml"),
            format!(
                "['1.0.0']\ngit-tree-sha1 = '{}'\n['2.0.0']\ngit-tree-sha1 = '{}'\n",
                "a".repeat(40),
                "d".repeat(40)
            ),
        )?;
        fs::write(
            root.join("Writer/Deps.toml"),
            format!("['1-2']\nCoreLib = '{CORE}'\n"),
        )?;
        fs::write(
            root.join("Writer/Compat.toml"),
            "['1']\nCoreLib = '1.1'\n['2']\nCoreLib = '2'\n",
        )?;
        let mut project = format!("[deps]\nReader = '{READER}'\nWriter = '{WRITER}'\n");
        let expected = match case {
            Case::ReadError => {
                fs::create_dir(root.join("CoreLib/Compat.toml"))?;
                Some((
                    io::ErrorKind::IsADirectory,
                    "CoreLib/Compat.toml",
                    "CoreLib 1.1.0",
                ))
            }
            Case::MissingUuid => {
                fs::write(
                    root.join("Reader/Deps.toml"),
                    format!("['1']\nCoreLib = '{MISSING}'\n"),
                )?;
                Some((io::ErrorKind::NotFound, "Registry.toml", MISSING))
            }
            Case::MissingVersions => {
                fs::remove_file(root.join("CoreLib/Versions.toml"))?;
                Some((
                    io::ErrorKind::NotFound,
                    "CoreLib/Versions.toml",
                    "Reader 1.0.0",
                ))
            }
            Case::Conflict => {
                project.push_str("[compat]\nWriter = '2'\n");
                None
            }
            Case::Backtrack => None,
        };
        let manifest = "manifest_format = '2.0'\n";
        fs::write(root.join("Project.toml"), &project)?;
        fs::write(root.join("Manifest.toml"), manifest)?;
        let task = environment::load(
            root,
            &versions::Release::parse("1.13.2")?,
            registry,
            None,
            None,
        )?;
        let result = task.solve_resolvo();
        if let Err(error) = &result {
            assert_eq!(
                task.solve_resolvo().unwrap_err().to_string(),
                error.to_string()
            );
        }
        assert_eq!(fs::read(root.join("Project.toml"))?, project.as_bytes());
        assert_eq!(fs::read(root.join("Manifest.toml"))?, manifest.as_bytes());
        assert!(!root.join("packages").exists());
        match case {
            Case::Conflict => {
                let resolvo::SolveError::Conflict(message) = result.unwrap_err() else {
                    panic!("expected a dependency conflict");
                };
                for (parent, range) in [
                    ("Reader 1.0.0", "CoreLib 1,"),
                    ("Writer 2.0.0", "CoreLib 2,"),
                ] {
                    assert!(
                        message
                            .lines()
                            .zip(message.lines().skip(1))
                            .any(|(package, dep)| package.contains(parent) && dep.contains(range)),
                        "{message}"
                    );
                }
                for id in ["NameId", "SolvableId", "VersionSetId"] {
                    assert!(!message.contains(id), "{message}");
                }
            }
            Case::MissingUuid | Case::MissingVersions | Case::ReadError => {
                let resolvo::SolveError::Metadata(error) = result.unwrap_err() else {
                    panic!("expected a metadata error");
                };
                let (kind, file, detail) = expected.unwrap();
                assert_eq!(error.kind(), kind, "{error}");
                for part in [file, detail] {
                    assert!(error.to_string().contains(part), "{error}");
                }
            }
            Case::Backtrack => {
                let graph = result.unwrap();
                assert_eq!(graph.roots.required, [READER, WRITER]);
                assert_eq!(graph.packages.len(), 4);
                assert_eq!(graph.packages[READER].dependencies.required, [CORE, STDLIB]);
                assert_eq!(graph.packages[WRITER].dependencies.required, [CORE]);
                assert_eq!(graph.packages[STDLIB].source, Source::Stdlib);
                assert_eq!(graph.packages[STDLIB].version, "2.3.0");
                for (uuid, version, tree) in [
                    (READER, "1.0.0", "a"),
                    (WRITER, "1.0.0", "a"),
                    (CORE, "1.1.0", "b"),
                ] {
                    assert_eq!(graph.packages[uuid].version, version);
                    assert_eq!(
                        graph.packages[uuid].source,
                        Source::Registered {
                            tree: tree.repeat(40)
                        }
                    );
                }
            }
        }
    }
    Ok(())
}

#[test]
fn name_only_add_rejects_two_registered_core_libs() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::write(
        root.join("Registry.toml"),
        format!(
            "name = 'TwinFixture'\nuuid = '{REGISTRY}'\n[packages]\n\
             {CORE} = {{ name = 'CoreLib', path = 'First' }}\n\
             {WRITER} = {{ name = 'CoreLib', path = 'Second' }}\n"
        ),
    )?;
    let registry = Registry::open(
        RegistrySource::Snapshot(root),
        false,
        false,
        HashMap::new(),
        "1.13.2".into(),
        &mut Default::default(),
    )?;
    fs::write(root.join("Project.toml"), "[deps]\n")?;
    let error = environment::load(
        root,
        &versions::Release::parse("1.13.2")?,
        registry,
        Some("CoreLib"),
        None,
    )
    .err()
    .expect("name-only add chose a UUID")
    .to_string();
    for part in ["CoreLib", "ambiguous", CORE, WRITER] {
        assert!(error.contains(part), "{error}");
    }
    Ok(())
}

#[test]
fn no_candidate_when_releases_are_yanked_or_incompatible_with_the_runtime() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let registry = fixture(root)?;
    let versions = root.join("CoreLib/Versions.toml");
    let mut entries = fs::read_to_string(&versions)?;
    entries.push_str("yanked = true\n");
    fs::write(versions, entries)?;
    fs::write(
        root.join("CoreLib/Deps.toml"),
        format!("['1.0']\nExampleStdlib = '{STDLIB}'\n"),
    )?;
    fs::write(
        root.join("CoreLib/Compat.toml"),
        "['1.0']\nExampleStdlib = '3'\n['1.1']\njulia = '2'\n",
    )?;
    let project = format!("[deps]\nCoreLib = '{CORE}'\n");
    fs::write(root.join("Project.toml"), &project)?;
    let task = environment::load(
        root,
        &versions::Release::parse("1.13.2")?,
        registry,
        None,
        None,
    )?;
    let error = task
        .solve_pubgrub(false, &mut Profile::default())
        .unwrap_err();
    assert!(
        error.contains("no compatible dependency resolution") && error.contains("CoreLib"),
        "{error}"
    );
    let error = task.solve_resolvo().unwrap_err();
    assert!(matches!(error, resolvo::SolveError::Conflict(_)));
    for part in ["CoreLib", "Julia 2", "Julia 1.13.2"] {
        assert!(error.to_string().contains(part), "{error}");
    }
    assert_eq!(fs::read_to_string(root.join("Project.toml"))?, project);
    assert!(!root.join("Manifest.toml").exists());
    Ok(())
}

fn adapter_fixture(root: &Path) -> io::Result<Registry> {
    let registry = fixture(root)?;
    for name in ["Adapter", "Writer"] {
        fs::write(
            root.join(name).join("Versions.toml"),
            format!(
                "['1.0.0']\ngit-tree-sha1 = '{}'\n['2.0.0']\ngit-tree-sha1 = '{}'\n",
                "a".repeat(40),
                "d".repeat(40)
            ),
        )?;
    }
    fs::write(
        root.join("Adapter/Deps.toml"),
        format!("['1-2']\nCoreLib = '{CORE}'\n"),
    )?;
    fs::write(
        root.join("Adapter/Compat.toml"),
        "['1']\nCoreLib = '1'\n['2']\nCoreLib = '2'\n",
    )?;
    Ok(registry)
}

#[test]
fn resolvo_preserves_the_manifest_before_relaxing() -> io::Result<()> {
    for (add, core, writer, adapter, selected) in [
        ("Adapter", "1.0.0", "1.0.0", "1.0.0", "1.0.0"),
        ("Adapter@2", "1.0.0", "1.0.0", "2.0.0", "2.0.0"),
        ("Adapter@1", "2.0.0", "1.0.0", "1.0.0", "1.1.0"),
        ("Adapter", "1.0.0", "3.0.0", "2.0.0", "2.0.0"),
    ] {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let registry = adapter_fixture(root)?;
        fs::write(root.join("Reader/Versions.toml"), "invalid")?;
        let project = format!("[deps]\nWriter = '{WRITER}'\n");
        let manifest = format!(
            "[[CoreLib]]\nuuid = '{CORE}'\nversion = '{core}'\n\
             [[Writer]]\nuuid = '{WRITER}'\nversion = '{writer}'\n\
             [[Reader]]\nuuid = '{READER}'\nversion = '1.0.0'\n"
        );
        fs::write(root.join("Project.toml"), &project)?;
        fs::write(root.join("Manifest-v1.13.toml"), &manifest)?;
        let task = environment::load(
            root,
            &versions::Release::parse("1.13.2")?,
            registry,
            Some(add),
            None,
        )?;
        let Preview { graph, report } = task.preview_resolvo().unwrap();
        assert_eq!(
            graph.packages[ADAPTER].version, adapter,
            "{add} {core} {writer}"
        );
        assert_eq!(graph.packages[CORE].version, selected);
        assert!(!graph.packages.contains_key(READER));
        let output = String::from_utf8(report).unwrap();
        assert!(output.contains(&format!("+ Adapter [{ADAPTER}] {adapter}\n")));
        assert!(output.contains(&format!("- Reader [{READER}] 1.0.0\n")));
        if core != selected {
            assert!(output.contains(&format!("~ CoreLib [{CORE}] {core} -> {selected}\n")));
        } else {
            assert!(output.contains(&format!("= CoreLib [{CORE}] {selected}\n")));
        }
        if writer == "1.0.0" {
            assert_eq!(graph.packages[WRITER].version, writer);
            let kept = 1 + usize::from(core == selected);
            assert!(output.ends_with(&format!("{kept} kept at their Manifest versions\n")));
        }
        assert_eq!(fs::read_to_string(root.join("Project.toml"))?, project);
        assert_eq!(
            fs::read_to_string(root.join("Manifest-v1.13.toml"))?,
            manifest
        );
        assert!(!root.join("Manifest.toml").exists());
        assert!(!root.join("packages").exists());
    }
    Ok(())
}

#[test]
fn resolvo_propagates_manifest_attempt_metadata_errors() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let registry = adapter_fixture(root)?;
    fs::write(
        root.join("CoreLib/Deps.toml"),
        format!("['1']\nReader = '{READER}'\n"),
    )?;
    fs::write(root.join("Reader/Compat.toml"), "invalid")?;
    let project = "[deps]\n";
    let manifest = format!("[[CoreLib]]\nuuid = '{CORE}'\nversion = '1.0.0'\n");
    fs::write(root.join("Project.toml"), project)?;
    fs::write(root.join("Manifest.toml"), &manifest)?;
    let task = environment::load(
        root,
        &versions::Release::parse("1.13.2")?,
        registry,
        Some("Adapter"),
        None,
    )?;
    let resolvo::SolveError::Metadata(error) = task.solve_resolvo().unwrap_err() else {
        panic!("expected malformed registry metadata");
    };
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    for part in ["Reader 1.0.0", "Reader/Compat.toml", "TOML parse error"] {
        assert!(error.to_string().contains(part), "{error}");
    }
    assert_eq!(fs::read_to_string(root.join("Project.toml"))?, project);
    assert_eq!(fs::read_to_string(root.join("Manifest.toml"))?, manifest);
    Ok(())
}

#[test]
fn resolvo_keeps_pins_when_other_locks_relax() -> io::Result<()> {
    for (pinned, add, version, tree, failure) in [
        (true, "Adapter@1", "1.0.0", "A", None),
        (false, "Adapter@2", "1.0.0", "a", None),
        (true, "Adapter@2", "1.0.0", "a", Some("2.0-2")),
        (true, "Adapter@1", "1.9.0", "a", Some("release unavailable")),
        (true, "Adapter@1", "1.0.0", "e", Some("git-tree-sha1")),
    ] {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let registry = adapter_fixture(root)?;
        fs::write(
            root.join("Adapter/Compat.toml"),
            "['1']\nCoreLib = '1'\n['2']\nCoreLib = '2.0-2'\n",
        )?;
        let project = format!("[deps]\nWriter = '{WRITER}'\n[compat]\nWriter = '2'\n");
        let manifest = format!(
            "manifest_format = '2.0'\n\
             [[deps.CoreLib]]\nuuid = '{CORE}'\nversion = '{version}'\npinned = {pinned}\ngit-tree-sha1 = '{}'\n\
             [[deps.Writer]]\nuuid = '{WRITER}'\nversion = '1.0.0'\n\
             [[deps.Reader]]\nuuid = '{READER}'\nversion = '9.0.0'\npinned = true\n",
            tree.repeat(40)
        );
        fs::write(root.join("Project.toml"), &project)?;
        let path = root.join("Manifest-v1.13.toml");
        fs::write(&path, &manifest)?;
        let task = environment::load(
            root,
            &versions::Release::parse("1.13.2")?,
            registry,
            Some(add),
            None,
        )?;
        let result = task.solve_resolvo();
        if let Some(reason) = failure {
            let error = result.unwrap_err();
            assert!(matches!(error, resolvo::SolveError::Conflict(_)));
            let error = error.to_string();
            for part in ["Adapter", "CoreLib", CORE, "pinned", version, reason] {
                assert!(error.contains(part), "{error}");
            }
        } else {
            let graph = result.unwrap();
            assert_eq!(graph.packages[WRITER].version, "2.0.0");
            assert!(!graph.packages.contains_key(READER));
            let core = &graph.packages[CORE];
            assert_eq!(core.version, if pinned { "1.0.0" } else { "2.0.0" });
            assert_eq!(
                core.source,
                Source::Registered {
                    tree: if pinned { "a" } else { "c" }.repeat(40)
                }
            );
        }
        assert_eq!(fs::read_to_string(root.join("Project.toml"))?, project);
        assert_eq!(fs::read_to_string(path)?, manifest);
        assert!(!root.join("packages").exists());
    }
    Ok(())
}

#[test]
fn a_missing_version_table_only_blocks_required_edges() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let registry = fixture(root)?;
    fs::remove_file(root.join("CoreLib/Versions.toml"))?;
    let project = format!("[weakdeps]\nCoreLib = '{CORE}'\n");
    fs::write(root.join("Project.toml"), &project)?;
    let task = environment::load(
        root,
        &versions::Release::parse("1.13.2")?,
        registry,
        None,
        None,
    )?;
    for graph in [
        task.solve_pubgrub(false, &mut Profile::default()).unwrap(),
        task.solve_resolvo().unwrap(),
    ] {
        assert!(graph.packages.is_empty());
        assert_eq!(graph.roots.weak, [CORE]);
    }
    let error = environment::load(
        root,
        &versions::Release::parse("1.13.2")?,
        task.registry.into_inner(),
        Some("Reader"),
        None,
    )?
    .solve_resolvo()
    .unwrap_err();
    assert!(
        matches!(&error, resolvo::SolveError::Metadata(e) if e.kind() == io::ErrorKind::NotFound)
    );
    assert!(error.to_string().contains("CoreLib/Versions.toml"));
    assert_eq!(fs::read_to_string(root.join("Project.toml"))?, project);
    Ok(())
}

#[test]
fn malformed_release_keys_identify_the_registry_table() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let registry = fixture(root)?;
    fs::write(
        root.join("CoreLib/Versions.toml"),
        format!("['bad']\ngit-tree-sha1 = '{}'\n", "a".repeat(40)),
    )?;
    fs::write(
        root.join("Project.toml"),
        format!("[deps]\nCoreLib = '{CORE}'\n"),
    )?;
    let error = environment::load(
        root,
        &versions::Release::parse("1.13.2")?,
        registry,
        None,
        None,
    )
    .err()
    .expect("malformed release");
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(error.to_string().contains("CoreLib/Versions.toml"));
    assert!(error.to_string().contains("bad"));
    Ok(())
}
