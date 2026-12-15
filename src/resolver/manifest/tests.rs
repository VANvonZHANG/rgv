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
    let candidate = super::generate(&dir, &runtime.version, registry)?;
    use std::io::Write;
    fs::File::create_new(candidate.inputs.destination)?.write_all(&candidate.bytes)?;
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
        let candidate = super::generate(dir, &version, registry)?;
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
        "[deps]\nAdapter = '00000000-0000-0000-0000-000000000005'",
    ] {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let registry = fixture(dir)?;
        let file = dir.join("Project.toml");
        fs::write(&file, project)?;
        assert!(
            super::generate(dir, &Release::parse("1.13.5")?, registry).is_err(),
            "{project}"
        );
        assert_eq!(fs::read_to_string(file)?, project);
        assert!(!dir.join("Manifest.toml").exists());
    }
    Ok(())
}
