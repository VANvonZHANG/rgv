use super::*;
use crate::resolver::{RegistrySource, runtime::Runtime, tests::fixture};
use std::io::Write;
use std::{env, fs, io};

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
    let upgrade = env::var("RGV_TEST_UPGRADE").ok();
    let intent = match (upgrade.as_deref(), env::var_os("RGV_TEST_UPGRADE_ALL")) {
        (None, None) => LockIntent::Refresh,
        (Some(name), None) => LockIntent::Upgrade(name),
        (None, Some(_)) => LockIntent::UpgradeAll,
        (Some(_), Some(_)) => anyhow::bail!("choose either a named or a full upgrade"),
    };
    if let Some(candidate) = super::generate(&dir, &runtime.version, registry, intent, sources)? {
        let changes = candidate.publish(&dir, &runtime.version, checkpoint)?;
        io::stdout().write_all(&changes)?;
    } else {
        match intent {
            LockIntent::Refresh => {}
            LockIntent::Upgrade(name) => println!("{name} is already up to date"),
            LockIntent::UpgradeAll => println!("All packages are already up to date"),
        }
    }
    Ok(())
}

fn checkpoint(point: &str) -> Result<()> {
    if env::var("RGV_TEST_PAUSE").as_deref() == Ok(point) {
        println!("paused {point}");
        io::stdout().flush()?;
        ensure!(
            io::stdin().read_line(&mut String::new())? > 0,
            "test pipe closed"
        );
    }
    if env::var("RGV_TEST_FAIL").as_deref() == Ok(point) {
        anyhow::bail!("injected {point} failure");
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
        let candidate = super::generate(dir, &version, registry, LockIntent::Refresh, |_, _| {
            Ok(source.clone())
        })?
        .context("expected new lock")?;
        assert_eq!(candidate.inputs.destination, dir.join(target));
        assert_eq!(candidate.inputs.original_bytes(), None);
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
            assert_eq!(selected.original_bytes(), Some(candidate.bytes.as_slice()));
        } else {
            assert_eq!(selected.destination, dir.join(target));
            assert_eq!(selected.original_bytes(), Some(b"other".as_slice()));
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
                LockIntent::Refresh,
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
        let result = super::generate(dir, &version, registry, LockIntent::Refresh, |_, _| {
            Ok(source.clone())
        });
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
        let result = super::generate(dir, &version, registry, LockIntent::Refresh, |_, _| {
            Ok(source.clone())
        });
        let err = result
            .err()
            .context("accepted inconsistent optional metadata")?;
        assert!(err.to_string().contains(message), "{err:#}");
        assert!(!dir.join("Manifest.toml").exists());
    }
    Ok(())
}

#[test]
fn rejects_aliases_before_publication() -> Result<()> {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let version = Release::parse("1.13.5")?;
    let project = dir.join("Project.toml");
    let target = dir.join("Manifest.toml");
    fs::write(&project, "[deps]\n")?;
    for link in [&project, &dir.join("missing")] {
        symlink(link, &target)?;
        assert!(Inputs::read(dir, &version).is_err());
        assert_eq!(fs::read_link(&target)?, *link);
        fs::remove_file(&target)?;
    }
    fs::hard_link(&project, &target)?;
    assert!(Inputs::read(dir, &version).is_err());
    assert_eq!(fs::read_to_string(&project)?, "[deps]\n");
    fs::remove_file(&target)?;
    fs::write(&project, "manifest = 'JuliaProject.toml'\n")?;
    assert!(Inputs::read(dir, &version).is_err());
    assert!(!dir.join("JuliaProject.toml").exists());
    Ok(())
}

#[test]
fn detects_replacement_of_a_custom_manifest_directory() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let version = Release::parse("1.13.5")?;
    fs::write(dir.join("Project.toml"), "manifest = 'locks/custom.toml'\n")?;
    let locks = dir.join("locks");
    fs::create_dir(&locks)?;
    let inputs = Inputs::read(dir, &version)?;
    fs::rename(&locks, dir.join("moved"))?;
    fs::create_dir(&locks)?;
    assert!(inputs.recheck(dir, &version).is_err());
    Ok(())
}
