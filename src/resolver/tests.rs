use super::*;
use std::fs;

const CORE: &str = "00000000-0000-0000-0000-000000000001";
const READER: &str = "00000000-0000-0000-0000-000000000002";
const WRITER: &str = "00000000-0000-0000-0000-000000000003";
const ADAPTER: &str = "00000000-0000-0000-0000-000000000005";
const STDLIB: &str = "00000000-0000-0000-0000-000000000077";
const REGISTRY: &str = "00000000-0000-0000-0000-000000000010";

fn fixture(root: &Path) -> io::Result<Registry> {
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
    task.write_changes(&graph, &mut output)?;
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
