use std::fs;
use std::path::Path;
use std::process::Command;

const PROJECT: &str = include_str!("../zstd-smoke/Project.toml");
const MANIFEST: &str = include_str!("../zstd-smoke/Manifest.toml");

fn provision(dir: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rgv"));
    cmd.arg("--project").arg(dir).arg("provision");
    cmd
}

#[test]
fn rejects_invalid_inputs_before_installation() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path();
    fs::write(project.join("Project.toml"), PROJECT).unwrap();
    let manifest = project.join("Manifest.toml");
    for (contents, expected) in [
        (None, "missing Manifest"),
        (Some(MANIFEST.replace("1.12.7", "1.13.2")), "1.12"),
        (Some(MANIFEST.replace("1.12.7", "1.12")), "1.12"),
        (Some(MANIFEST.replace("d57cf672", "00000000")), "stale"),
    ] {
        if let Some(contents) = contents {
            fs::write(&manifest, contents).unwrap();
        }
        let result = provision(project).output().unwrap();
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success());
        assert!(error.contains(expected), "{error}");
        assert!(!project.join(".rgv").exists());
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn refuses_a_prefix_outside_the_project() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path();
    fs::write(project.join("Project.toml"), PROJECT).unwrap();
    fs::write(project.join("Manifest.toml"), MANIFEST).unwrap();
    fs::create_dir(project.join(".rgv")).unwrap();
    let other = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(other.path(), project.join(".rgv/env")).unwrap();
    let result = provision(project).output().unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("symlink"));
    assert_eq!(fs::read_dir(other.path()).unwrap().count(), 0);
}

#[test]
#[ignore = "downloads Julia and system libraries from conda-forge on Linux x86-64"]
fn provisions_the_zstd_runtime() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().canonicalize().unwrap();
    fs::write(project.join("Project.toml"), PROJECT).unwrap();
    let prefix = project.join(".rgv/env");
    let julia = prefix.join("bin/julia");
    for name in ["Manifest.toml", "Manifest-v1.12.toml"] {
        fs::write(project.join(name), MANIFEST).unwrap();
        let result = provision(&project).output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let report = String::from_utf8(result.stdout).unwrap();
        assert!(
            report.contains(&format!("Julia 1.12.7 at {}", julia.display())),
            "{report}"
        );
        assert!(
            report.contains(&format!("{name}: 9 packages, 6 standard libraries")),
            "{report}"
        );
        assert_eq!(
            fs::read(project.join("Project.toml")).unwrap(),
            PROJECT.as_bytes()
        );
        assert_eq!(fs::read(project.join(name)).unwrap(), MANIFEST.as_bytes());
    }
    assert_eq!(
        fs::read(project.join("Manifest.toml")).unwrap(),
        MANIFEST.as_bytes()
    );
    let result = Command::new(&julia)
        .args(["--startup-file=no", "-e", "print(VERSION, ' ', 2^10)"])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(result.stdout, b"1.12.7 1024");
    assert!(prefix.join("conda-meta").read_dir().unwrap().count() > 1);
}
