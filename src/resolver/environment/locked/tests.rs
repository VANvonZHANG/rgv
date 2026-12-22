use super::*;
use std::fs;

const PROJECT: &str = include_str!("../../../../zstd-smoke/Project.toml");
const MANIFEST: &str = include_str!("../../../../zstd-smoke/Manifest.toml");
const VERSIONED: &str = "Manifest-v1.12.toml";
const PLAIN: &str = "Manifest.toml";

fn stdlibs() -> HashMap<String, Builtin> {
    [
        ("Artifacts", "56f22d72-fd6d-98f1-02f0-08ddc0907c33"),
        ("Dates", "ade2ca70-3891-5945-98fb-dc099432e06a"),
        ("Libdl", "8f399da3-3557-5675-b5ff-fb832c97cbdb"),
        ("Printf", "de0858da-6303-5e67-8744-51eddeeeb8d7"),
        ("TOML", "fa267f1f-6049-4f14-aa54-33bafae1ed76"),
        ("Unicode", "4ec0a83e-493e-50e2-b9ac-8f72acf5a8f5"),
    ]
    .into_iter()
    .map(|(name, id)| {
        let version = if name == "TOML" { "1.0.3" } else { "1.11.0" };
        (
            id.into(),
            Builtin {
                name: name.into(),
                version: version.into(),
                directory: PathBuf::new(),
            },
        )
    })
    .collect()
}

fn run(project: &str, manifests: &[(&str, &str)]) -> io::Result<LockedEnvironment> {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let inputs = [("Project.toml", project)]
        .into_iter()
        .chain(manifests.iter().copied());
    for (name, content) in inputs.clone() {
        fs::write(dir.join(name), content).unwrap();
    }
    let result =
        read(dir).and_then(|project| project.validate(&Release::parse("1.12.7")?, &stdlibs()));
    assert_eq!(fs::read_dir(dir).unwrap().count(), manifests.len() + 1);
    for (name, content) in inputs {
        assert_eq!(
            fs::read(dir.join(name)).unwrap(),
            content.as_bytes(),
            "{name}"
        );
    }
    result
}

fn check(project: &str, manifest: &str) -> io::Result<LockedEnvironment> {
    run(project, &[(PLAIN, manifest)])
}

#[test]
fn recovers_registered_trees_and_bundled_stdlibs() {
    let lock = check(PROJECT, MANIFEST).unwrap();
    assert_eq!(lock.packages.len(), 9);
    for (id, builtin) in stdlibs() {
        let package = &lock.packages[&Uuid::parse_str(&id).unwrap()];
        assert_eq!(package.name, builtin.name);
        assert!(matches!(package.source, Source::Stdlib));
    }
    for (name, id, release, hash) in [
        (
            "Zstd_jll",
            "3161d3a3-bdf6-5164-811a-617609db77b4",
            "1.5.7+1",
            "446b23e73536f84e8037f5dce465e92275f6a308",
        ),
        (
            "JLLWrappers",
            "692b3bcd-3c85-4b1f-b108-f13ce0eb3210",
            "1.8.0",
            "7204148362dafe5fe6a273f855b8ccbe4df8173e",
        ),
        (
            "Preferences",
            "21216c6a-2e73-6563-6e65-726566657250",
            "1.6.1",
            "aef1987d90dcc2e2cbd919ad10b2d25bcce4f418",
        ),
    ] {
        let package = &lock.packages[&Uuid::parse_str(id).unwrap()];
        let Source::Tree {
            version,
            tree,
            origin: Origin::Registered,
        } = &package.source
        else {
            panic!("{name} should require a download")
        };
        assert_eq!(package.name, name);
        assert_eq!(version.to_string(), release);
        assert_eq!(tree.to_string(), hash);
    }
}

#[test]
fn selects_the_matching_manifest_and_never_falls_back_on_error() {
    let lock = run(PROJECT, &[(PLAIN, "bad = ["), (VERSIONED, MANIFEST)]).unwrap();
    assert!(lock.manifest.ends_with(VERSIONED));
    let lock = run(
        PROJECT,
        &[(PLAIN, MANIFEST), ("Manifest-v1.13.toml", "bad = [")],
    )
    .unwrap();
    assert!(lock.manifest.ends_with(PLAIN));
    let err = run(PROJECT, &[(PLAIN, MANIFEST), (VERSIONED, "bad = [")]).unwrap_err();
    assert!(err.to_string().contains(VERSIONED));
    let err = run(PROJECT, &[]).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
    assert!(err.to_string().contains(PLAIN));
}

#[test]
fn matches_pkg_freshness_on_fixture_edits() {
    check(&format!("{PROJECT}\n# keep this lock\n"), MANIFEST).unwrap();
    check(
        &format!("{PROJECT}\n[compat]\njulia = \"1.12\"\n"),
        MANIFEST,
    )
    .unwrap();
    for project in [
        PROJECT.replace("Libdl =", "# Libdl ="),
        format!("{PROJECT}\n[compat]\nZstd_jll = \"1.5\"\n"),
        format!("{PROJECT}\n[weakdeps]\nDates = \"ade2ca70-3891-5945-98fb-dc099432e06a\"\n"),
    ] {
        let error = check(&project, MANIFEST).unwrap_err().to_string();
        assert!(error.contains(PLAIN) && error.contains("stale"), "{error}");
    }
}

#[test]
fn rejects_external_sources_and_missing_workspace_members() {
    for (extra, detail) in [
        (
            r#"[sources]
Zstd_jll = { path = "../local" }"#,
            "[sources]",
        ),
        (
            r#"[workspace]
projects = ["child"]"#,
            "child",
        ),
    ] {
        let err = check(&format!("{PROJECT}\n{extra}"), MANIFEST).unwrap_err();
        assert!(err.to_string().contains(detail), "{err}");
    }
}

#[test]
fn checks_workspace_sources_and_the_locked_parent_path() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let child = root.join("test");
    fs::create_dir(&child).unwrap();
    let uuid = "4e79f4d0-96c0-4bde-82f3-84268f4b9369";
    let package = format!(
        r#"name = "ClimateCore"
uuid = "{uuid}"
version = "0.1.0"
[workspace]
projects = ["test"]
"#
    );
    let test = format!(
        r#"[deps]
ClimateCore = "{uuid}"
[sources]
ClimateCore = {{path = ".."}}
"#
    );
    let lock = format!(
        r#"julia_version = "1.12.7"
manifest_format = "2.0"
project_hash = "0d201fc4fb757df498367492ec7a686f2fe73353"

[[deps.ClimateCore]]
path = "."
uuid = "{uuid}"
version = "0.1.0"
"#
    );
    fs::write(root.join("Project.toml"), &package).unwrap();
    fs::write(child.join("Project.toml"), &test).unwrap();
    fs::write(root.join(PLAIN), &lock).unwrap();
    read(root)
        .unwrap()
        .validate(&Release::parse("1.12.7").unwrap(), &stdlibs())
        .unwrap();

    fs::write(child.join("Project.toml"), test.replace("..", ".")).unwrap();
    assert!(read(root).err().unwrap().to_string().contains("[sources]"));
    fs::write(child.join("Project.toml"), test).unwrap();
    fs::write(
        root.join(PLAIN),
        lock.replace(r#"path = ".""#, r#"path = "test""#),
    )
    .unwrap();
    assert!(
        read(root)
            .err()
            .unwrap()
            .to_string()
            .contains("workspace package ClimateCore")
    );
}

#[test]
fn rejects_package_names_that_could_change_the_install_path() {
    for name in ["", ".", "..", "../outside", "/absolute", "a/b", r"a\b"] {
        let manifest = MANIFEST.replace("[[deps.Zstd_jll]]", &format!("[[deps.'{name}']]"));
        let err = check(PROJECT, &manifest).unwrap_err();
        assert!(err.to_string().contains("invalid package name"), "{err}");
    }
}

#[test]
fn restores_registered_pins_with_their_build_and_tree() -> io::Result<()> {
    let pinned = MANIFEST.replace("[[deps.Zstd_jll]]", "[[deps.Zstd_jll]]\npinned = true");
    let lock = check(PROJECT, &pinned)?;
    let id = Uuid::parse_str("3161d3a3-bdf6-5164-811a-617609db77b4").unwrap();
    let Source::Tree {
        version,
        tree,
        origin: Origin::Registered,
    } = &lock.packages[&id].source
    else {
        panic!("expected a registered pin");
    };
    assert_eq!(version.to_string(), "1.5.7+1");
    assert_eq!(tree.to_string(), "446b23e73536f84e8037f5dce465e92275f6a308");
    Ok(())
}

#[test]
fn rejects_bad_entries_before_installation() {
    let tree = "git-tree-sha1 = \"446b23e73536f84e8037f5dce465e92275f6a308\"";
    for (from, to, detail) in [
        (
            "3161d3a3-bdf6-5164-811a-617609db77b4",
            "692b3bcd-3c85-4b1f-b108-f13ce0eb3210",
            "duplicate UUID",
        ),
        ("[[deps.Zstd_jll]]", "[[deps.Other]]", "Zstd_jll"),
        ("[[deps.Preferences]]", "[[deps.Other]]", "Preferences"),
        ("version = \"1.5.7+1\"", "", "version"),
        (tree, "", "git-tree-sha1"),
        (tree, "git-tree-sha1 = \"bad\"", "git-tree-sha1"),
        (tree, "path = \"../local\"", "Zstd_jll"),
        (tree, "path = \"/absolute\"", "relative path"),
        (tree, "path = \"\"", "relative path"),
        (tree, &format!("{tree}\npath = \"../local\""), "conflicts"),
        (tree, "repo-url = \"https://example.invalid\"", "Zstd_jll"),
        (tree, "repo-subdir = \"src\"", "repo-subdir"),
        ("project_hash =", "# project_hash =", "project_hash"),
        ("1.12.7", "1.13.0", "julia_version"),
        (
            "manifest_format = \"2.0\"",
            "manifest_format = \"1.0\"",
            "manifest_format",
        ),
        ("[[deps.Dates]]", "[[deps.NotDates]]", "Dates"),
        ("[[deps.Libdl]]", "[[deps.Libdl]]\npinned = true", "Libdl"),
    ] {
        let error = check(PROJECT, &MANIFEST.replace(from, to))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(PLAIN) && error.contains(detail),
            "{from}: {error}"
        );
    }
}

#[test]
fn checks_versions_even_when_the_project_hash_matches() {
    let project = format!("{PROJECT}\n[compat]\nZstd_jll = \"1.5\"\n");
    let lock = MANIFEST
        .replace(
            "d57cf672796e44e4713e262068ced4d0bc48b5b4",
            "1bc0688aadf134b1d3777baf836ddb038cf46c8e",
        )
        .replace("1.5.7+1", "2.0.0");
    let error = check(&project, &lock).unwrap_err().to_string();
    assert!(
        error.contains("Zstd_jll") && error.contains("[compat]"),
        "{error}"
    );

    let project = format!("{PROJECT}\n[compat]\njulia = \"1.13\"\n");
    let error = check(&project, MANIFEST).unwrap_err().to_string();
    assert!(
        error.contains("julia") && error.contains("[compat]"),
        "{error}"
    );
}

#[test]
fn accepts_pkg_1_12_7_project_hashes() {
    // Julia 1.12.7 Pkg.Types.workspace_resolve_hash includes the normalized VersionSpec.
    for (compat, hash) in [
        ("1.5", "1bc0688aadf134b1d3777baf836ddb038cf46c8e"),
        ("1.5.0", "1bc0688aadf134b1d3777baf836ddb038cf46c8e"),
        ("~1.5", "c6069c2c2331e150fba7a03749eed8b5b1ad0386"),
        ("=1.5.7", "d837b7212bc3fb08766ebde64d9849c89469b81d"),
        ("<2", "cef7baa3e983c4a9fd8f0c1772a7b361360624e2"),
        ("2, 1", "7cddc3c6ed33069931b8015b3fb131c905dd3c7f"),
        ("1, 3", "3a17b1daba3d71e065791f029b55d0675e9ac63f"),
        ("1, >=1", "526d512a15f6676bae0108575d710fd42b58b164"),
    ] {
        let project = format!("{PROJECT}\n[compat]\nZstd_jll = \"{compat}\"\n");
        let manifest = MANIFEST.replace("d57cf672796e44e4713e262068ced4d0bc48b5b4", hash);
        check(&project, &manifest).unwrap();
    }
}

#[test]
fn checks_transitive_local_paths_against_the_same_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let app = dir.join("App");
    let package = dir.join("LocalPkg");
    let child = dir.join("Child");
    for root in [&app, &package, &child] {
        fs::create_dir(root).unwrap();
    }
    let parent_id = "4e79f4d0-96c0-4bde-82f3-84268f4b9369";
    let child_id = "3161d3a3-bdf6-5164-811a-617609db77b4";
    fs::write(
        app.join("Project.toml"),
        format!("[deps]\nLocalPkg = \"{parent_id}\""),
    )
    .unwrap();
    fs::write(
        package.join("Project.toml"),
        format!("name = \"LocalPkg\"\nuuid = \"{parent_id}\"\n[deps]\nChild = \"{child_id}\""),
    )
    .unwrap();
    fs::write(
        child.join("Project.toml"),
        format!("name = \"Child\"\nuuid = \"{child_id}\""),
    )
    .unwrap();
    let lock = format!(
        r#"
julia_version = "1.12.7"
manifest_format = "2.0"
project_hash = "a96cf8ced79dcb011487dcbc99e8d4d9bc5bdd37"

[[deps.LocalPkg]]
uuid = "{parent_id}"
path = "../LocalPkg"
deps = ["Child"]

[[deps.Child]]
uuid = "{child_id}"
path = "../Child"
"#
    );
    let manifest = app.join(PLAIN);
    fs::write(&manifest, &lock).unwrap();
    let environment = read(&app)
        .unwrap()
        .validate(&Release::parse("1.12.7").unwrap(), &stdlibs())
        .unwrap();
    let Source::Local { root } = &environment.packages[&Uuid::parse_str(child_id).unwrap()].source
    else {
        panic!("expected a local child package");
    };
    assert_eq!(root.canonicalize().unwrap(), child.canonicalize().unwrap());

    fs::write(&manifest, lock.replace("[[deps.Child]]", "[[deps.Other]]")).unwrap();
    let message = read(&app).err().unwrap().to_string();
    for detail in ["LocalPkg", "../LocalPkg", "Child"] {
        assert!(message.contains(detail), "{message}");
    }
}

#[test]
fn accepts_only_supported_git_sources_and_keeps_the_locked_tree() {
    let header = "[[deps.Zstd_jll]]";
    for url in [
        "https://example.org/pkg.git",
        "/tmp/pkg.git",
        "/tmp/team:repo",
        "../team:repo",
        "file:///tmp/pkg.git",
        "../pkg.git",
    ] {
        let manifest = MANIFEST.replace(header, &format!("{header}\nrepo-url = \"{url}\""));
        let lock = check(PROJECT, &manifest).unwrap();
        let package =
            &lock.packages[&Uuid::parse_str("3161d3a3-bdf6-5164-811a-617609db77b4").unwrap()];
        let Source::Tree {
            origin: Origin::Git(GitSource { repository, .. }),
            tree,
            ..
        } = &package.source
        else {
            panic!("expected a Git tree")
        };
        assert_eq!(tree.to_string(), "446b23e73536f84e8037f5dce465e92275f6a308");
        if url.starts_with("https:") {
            assert_eq!(repository, url);
        } else {
            assert!(Path::new(repository).is_absolute());
        }
    }
    for invalid in [
        r#"repo-url = """#,
        r#"repo-url = "ssh://git@example.org/repo.git""#,
        r#"repo-url = "git@example.org:repo.git""#,
        r#"repo-url = "https://user:secret@example.org/repo""#,
        r#"repo-url = "http://example.org/repo""#,
        r#"repo-rev = "main""#,
        "repo-url = \"../repo\"\npath = \"../local\"",
        "repo-url = \"../repo\"\npinned = true",
    ] {
        let manifest = MANIFEST.replace(header, &format!("{header}\n{invalid}"));
        let error = check(PROJECT, &manifest).unwrap_err().to_string();
        assert!(
            error.contains("Zstd_jll") && !error.contains("secret"),
            "{error}"
        );
    }
}

#[test]
fn only_cycles_between_builds_block_the_order() {
    let cycle = MANIFEST.replace(r#"["Unicode"]"#, r#"["Dates", "Unicode"]"#);
    let wrapper = uuid::uuid!("3161d3a3-bdf6-5164-811a-617609db77b4");
    let unicode = uuid::uuid!("4ec0a83e-493e-50e2-b9ac-8f72acf5a8f5");
    let scripts = BTreeSet::from([wrapper, unicode]);
    let lock = check(PROJECT, &cycle).unwrap();
    assert_eq!(lock.build_order(&scripts).unwrap(), [unicode, wrapper]);

    let blocked = cycle.replace(
        "[[deps.Unicode]]",
        "[[deps.Unicode]]\ndeps = [\"Zstd_jll\"]",
    );
    let lock = check(PROJECT, &blocked).unwrap();
    let err = lock.build_order(&scripts).unwrap_err();
    assert!(err.to_string().contains("cycle"));
}

const EXAMPLE: &str = r#"[deps]
Example = "7876af07-990d-54b4-ab0e-23690620f79a"
"#;

const EXAMPLE_LOCK: &str = r#"julia_version = "1.13.5"
manifest_format = "2.1"
project_hash = "2ba095eea143434854ea510082d0697aa2bcd3f3"

[[deps.Example]]
git-tree-sha1 = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
registries = "General"
uuid = "7876af07-990d-54b4-ab0e-23690620f79a"
version = "0.5.5"

[registries.General]
url = "https://github.com/JuliaRegistries/General.git"
uuid = "23338594-aafe-5451-b93e-139f81909106"
"#;

#[test]
fn infers_the_exact_release_from_the_applicable_manifest() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().canonicalize()?;
    fs::write(dir.join("JuliaProject.toml"), EXAMPLE)?;
    let plain = dir.join("AppManifest.toml");
    fs::write(&plain, EXAMPLE_LOCK)?;
    let target = read_for_install(&dir)?;
    assert_eq!(target.version.to_string(), "1.13.5");
    assert_eq!(target.lock.unwrap().manifest, plain);

    let versioned = dir.join("JuliaManifest-v1.13.toml");
    fs::write(&versioned, EXAMPLE_LOCK.replace("1.13.5", "1.13.2"))?;
    fs::write(dir.join("Manifest-v1.13.toml"), "bad = [")?;
    let target = read_for_install(&dir)?;
    assert_eq!(target.version.to_string(), "1.13.2");
    assert_eq!(target.lock.unwrap().manifest, versioned);

    fs::write(plain, MANIFEST)?;
    let err = read_for_install(&dir).err().unwrap();
    assert!(err.to_string().contains("ambiguous"), "{err}");
    Ok(())
}

#[test]
fn pins_one_release_across_the_workspace_before_installation() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let member = root.join("app");
    fs::create_dir(&member)?;
    let config = root.join("Project.toml");
    let pin = "[workspace]\nprojects = ['app']\n[rgv]\njulia = '1.12.7'\n";
    fs::write(&config, pin)?;
    let app = member.join("Project.toml");
    fs::write(&app, "")?;
    let target = read_for_install(&member)?;
    assert_eq!(target.version.to_string(), "1.12.7");
    assert!(target.lock.is_none());

    fs::write(&app, "[rgv]\njulia = '1.12.6'")?;
    let err = read_for_install(&root).err().unwrap();
    assert!(err.to_string().contains("conflicting workspace Julia pins"));
    fs::write(&app, "[compat]\njulia = '~1.13'")?;
    let err = read_for_install(&member).err().unwrap();
    assert!(err.to_string().contains("[compat]"));
    fs::write(&app, "")?;
    fs::write(&config, format!("manifest = 'chosen.toml'\n{pin}"))?;
    fs::write(root.join("Manifest-v1.12.toml"), "julia_version = '1.12.7'")?;
    let err = read_for_install(&member).err().unwrap();
    assert!(err.to_string().contains("chosen.toml"));
    Ok(())
}

#[test]
fn selects_the_target_runtime_and_explicit_destination() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let julia = Release::parse("1.13.5")?;
    let project = dir.join("JuliaProject.toml");
    assert_eq!(manifest_destination(dir, &julia, None), dir.join(PLAIN));
    fs::write(&project, EXAMPLE)?;
    assert_eq!(
        manifest_destination(dir, &julia, None),
        dir.join("JuliaManifest.toml")
    );
    let unselected = EXAMPLE_LOCK.replace(&"a".repeat(40), &"b".repeat(40));
    fs::write(dir.join(PLAIN), &unselected)?;
    fs::write(dir.join(VERSIONED), "bad = [")?;
    let target = dir.join("Manifest-v1.13.toml");
    fs::write(&target, EXAMPLE_LOCK)?;
    let lock = read_for(dir, &julia)?.validate(&julia, &HashMap::new())?;
    assert_eq!(lock.manifest, target);
    let Source::Tree { tree, .. } = &lock.packages.values().next().unwrap().source else {
        panic!("expected registered source");
    };
    assert_eq!(tree.to_string(), "a".repeat(40));
    fs::write(dir.join("JuliaManifest-v1.13.toml"), "bad = [")?;
    assert!(read_for(dir, &julia).is_err());

    fs::write(&project, format!("manifest = \"custom.toml\"\n{EXAMPLE}"))?;
    let err = read_for(dir, &julia).err().unwrap();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
    assert!(err.to_string().contains("custom.toml"));
    fs::write(dir.join("custom.toml"), EXAMPLE_LOCK)?;
    assert_eq!(read_for(dir, &julia)?.manifest, dir.join("custom.toml"));
    assert_eq!(fs::read_to_string(dir.join(PLAIN))?, unselected);
    assert_eq!(fs::read_to_string(target)?, EXAMPLE_LOCK);
    Ok(())
}

#[test]
fn validates_manifest_2_1_before_writing_or_installing() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    fs::write(dir.join("Project.toml"), EXAMPLE)?;
    assert_eq!(
        hash_for(dir, &Release::parse("1.13.5")?)?,
        "2ba095eea143434854ea510082d0697aa2bcd3f3"
    );
    let julia = Release::parse("1.13.5")?;
    let check = |text: &str| validate_bytes(dir, &julia, &HashMap::new(), text.as_bytes());
    check(EXAMPLE_LOCK)?;
    let multiple = EXAMPLE_LOCK.replace("\"General\"", "[\"General\", \"Other\"]")
        + "\n[registries.Other]\nuuid = \"16ad9094-00aa-472d-a74a-2a8b2994ac0d\"\n";
    check(&multiple)?;
    for (from, to) in [
        ("1.13.5", "1.12.7"),
        ("\"2.1\"", "\"2.0\""),
        ("\"2.1\"", "\"2.2\""),
        ("2ba095ee", "00000000"),
        ("\"General\"", "\"Unknown\""),
        ("\"General\"", "[\"General\", \"Unknown\"]"),
        ("\"General\"", "[]"),
        ("23338594", "invalid"),
        (
            "url = \"https://github.com/JuliaRegistries/General.git\"",
            "url = 1",
        ),
    ] {
        let bad = EXAMPLE_LOCK.replace(from, to);
        assert!(check(&bad).is_err(), "accepted {from} replaced with {to}");
        fs::write(dir.join(PLAIN), bad)?;
        assert!(
            read_for(dir, &julia)
                .and_then(|p| p.validate(&julia, &HashMap::new()))
                .is_err()
        );
    }
    assert!(
        validate_bytes(
            dir,
            &Release::parse("1.12.7")?,
            &HashMap::new(),
            EXAMPLE_LOCK.as_bytes()
        )
        .is_err()
    );
    Ok(())
}
