use super::*;
use crate::resolver::{RegistrySource, runtime::Runtime, tests::fixture};
use std::env;

#[test]
#[ignore = "run through tests/manifest.py with a local Julia runtime and registry"]
fn generate() -> Result<()> {
    let dir = env::current_dir()?;
    let runtime = Runtime::read(
        &dir,
        &env::var_os("JULIA").context("missing JULIA")?,
        None,
        None,
    )?;
    let registry = Registry::open(
        RegistrySource::Snapshot(Path::new(&env::var("RGV_TEST_REGISTRY")?)),
        false,
        false,
        runtime.stdlibs,
        runtime.version.to_string(),
        &mut Default::default(),
    )?;
    let cache = crate::resolver::cache_root().context("missing source cache")?;
    let sources =
        crate::resolver::install::package_sources(&cache, env::var("JULIA_PKG_SERVER")?.parse()?);
    if let Some(candidate) = super::generate(&dir, &runtime.version, registry, sources)? {
        use std::io::Write;
        let target = candidate.inputs.destination;
        let mut file = tempfile::NamedTempFile::new_in(target.parent().unwrap())?;
        file.write_all(&candidate.bytes)?;
        file.persist(target)?;
    }
    Ok(())
}

#[test]
fn chooses_the_target_without_changing_other_locks() -> Result<()> {
    let version = Release::parse("1.13.5")?;
    for (project, setting, target) in [
        ("Project.toml", "", "Manifest.toml"),
        ("JuliaProject.toml", "", "JuliaManifest.toml"),
        ("Project.toml", "manifest = 'custom.toml'", "custom.toml"),
    ] {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let registry = fixture(dir)?;
        let input = format!(
            "{setting}\n[deps]\nCoreLib = '{}'\n",
            crate::resolver::tests::CORE
        );
        fs::write(dir.join(project), &input)?;
        fs::write(dir.join("Manifest-v1.12.toml"), "unrelated")?;
        let source = dir.join("CoreLib");
        fs::write(
            source.join("Project.toml"),
            format!(
                "name = 'CoreLib'\nuuid = '{}'\nversion = '2.0.0'\n",
                crate::resolver::tests::CORE
            ),
        )?;
        let candidate = super::generate(dir, &version, registry, |_, _| Ok(source.clone()))?
            .context("expected new lock")?;
        assert_eq!(candidate.inputs.destination, dir.join(target));
        assert_eq!(candidate.inputs.original, None);
        assert!(!dir.join(target).exists());
        assert_eq!(fs::read_to_string(dir.join(project))?, input);
        assert_eq!(
            fs::read_to_string(dir.join("Manifest-v1.12.toml"))?,
            "unrelated"
        );
        let specific = dir.join("Manifest-v1.13.toml");
        fs::write(&specific, &candidate.bytes)?;
        fs::write(dir.join(target), b"other")?;
        let selected = Inputs::read(dir, &version)?;
        if setting.is_empty() {
            assert_eq!(selected.destination, specific);
            assert_eq!(selected.original, Some(candidate.bytes));
        } else {
            assert_eq!(selected.destination, dir.join(target));
            assert_eq!(selected.original.as_deref(), Some(b"other".as_slice()));
        }
    }
    Ok(())
}

#[test]
fn unsupported_inputs_do_not_leave_a_partial_lock() -> Result<()> {
    for project in [
        "name = 'Root'\nuuid = '00000000-0000-0000-0000-000000000099'",
        "[workspace]\nprojects = ['child']",
        "[sources]\nCoreLib = {path = '../CoreLib'}",
        "manifest = 'Project.toml'",
    ] {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let registry = fixture(dir)?;
        let file = dir.join("Project.toml");
        fs::write(&file, project)?;
        assert!(
            super::generate(
                dir,
                &Release::parse("1.13.5")?,
                registry,
                |_, _| unreachable!()
            )
            .is_err(),
            "{project}"
        );
        assert_eq!(fs::read_to_string(file)?, project);
        assert!(!dir.join("Manifest.toml").exists());
    }
    Ok(())
}

#[test]
fn requires_the_selected_package_project_before_writing() -> Result<()> {
    use crate::resolver::tests::CORE;
    let version = Release::parse("1.13.5")?;
    for (metadata, message) in [
        (None, "missing project metadata"),
        (Some(("Other", "2.0.0")), "source identity mismatch"),
        (Some(("CoreLib", "1.0.0")), "source version mismatch"),
    ] {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let registry = fixture(dir)?;
        fs::write(
            dir.join("Project.toml"),
            format!("[deps]\nCoreLib = '{CORE}'\n"),
        )?;
        let source = dir.join("CoreLib");
        if let Some((name, release)) = metadata {
            fs::write(
                source.join("JuliaProject.toml"),
                format!("name = '{name}'\nuuid = '{CORE}'\nversion = '{release}'\n"),
            )?;
        }
        let result = super::generate(dir, &version, registry, |_, _| Ok(source.clone()));
        let err = result.err().context("accepted bad package metadata")?;
        assert!(err.to_string().contains(message), "{err:#}");
        assert!(!dir.join("Manifest.toml").exists());
    }
    Ok(())
}

#[test]
fn rejects_inconsistent_weak_dependencies_and_extensions() -> Result<()> {
    use crate::resolver::tests::CORE;
    let version = Release::parse("1.13.5")?;
    for (declaration, message) in [
        (
            "[weakdeps]\nAbsent = '00000000-0000-0000-0000-000000000088'",
            "weak dependency UUIDs",
        ),
        (
            "[extensions]\nUnknownExt = 'Unknown'",
            "undeclared dependency Unknown",
        ),
        ("[extensions]\nEmptyExt = []", "has no triggers"),
    ] {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let registry = fixture(dir)?;
        fs::write(
            dir.join("Project.toml"),
            format!("[deps]\nCoreLib = '{CORE}'\n"),
        )?;
        let source = dir.join("CoreLib");
        fs::write(
            source.join("Project.toml"),
            format!("name = 'CoreLib'\nuuid = '{CORE}'\nversion = '2.0.0'\n{declaration}\n"),
        )?;
        let result = super::generate(dir, &version, registry, |_, _| Ok(source.clone()));
        let err = result
            .err()
            .context("accepted inconsistent optional metadata")?;
        assert!(err.to_string().contains(message), "{err:#}");
        assert!(!dir.join("Manifest.toml").exists());
    }
    Ok(())
}
