#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]

use std::fs;
use std::path::Path;
use std::process::Command;

fn rgv(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rgv"));
    cmd.current_dir(root)
        .env_clear()
        .env("HOME", root)
        .env("PATH", "")
        .env("RGV_CACHE_DIR", root.join("cache"));
    cmd
}

#[test]
fn rejects_inexact_releases_and_conflicting_runtime_selections() {
    let root = tempfile::tempdir().unwrap();
    let reject = |cmd: &mut Command, version: &str, expected: &str| {
        cmd.env("HTTPS_PROXY", "http://127.0.0.1:1");
        let result = cmd.args(["julia", "install", version]).output().unwrap();
        let error = String::from_utf8_lossy(&result.stderr).to_lowercase();
        assert!(!result.status.success(), "{cmd:?}");
        assert!(result.stdout.is_empty());
        assert!(error.contains(expected), "{cmd:?}: {error}");
        assert!(!root.path().join("cache").exists());
    };
    for version in ["1.12", "1.12.7+0", "1.12.7-rc1"] {
        reject(&mut rgv(root.path()), version, "exact stable version");
    }
    reject(&mut rgv(root.path()), "latest", "invalid julia version");
    for flag in ["--julia", "--channel", "--depot", "--reuse-depot"] {
        reject(rgv(root.path()).args([flag, "other"]), "1.12.7", flag);
    }
    reject(
        rgv(root.path()).env("PIXI_ENVIRONMENT_NAME", "other"),
        "1.12.7",
        "pixi",
    );
}

#[test]
#[ignore = "downloads official Julia 1.12.7 on Linux x86-64 with glibc"]
fn installs_official_julia_and_runs_a_script() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let cache = root.join("runtime cache");
    let install = rgv(&root)
        .args(["julia", "install", "1.12.7", "--cache-dir"])
        .arg(&cache)
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&install.stderr);
    assert!(install.status.success(), "{report}");
    for expected in [
        "1.12.7",
        "x86_64-linux-gnu",
        "SHA-256",
        "4e7e9e776634d24835250de67cde39b0d4af15bc432eb20697e6be6c28ea69e8",
    ] {
        assert!(report.contains(expected), "{report}");
    }
    let stdout = String::from_utf8(install.stdout).unwrap();
    let julia = Path::new(stdout.strip_suffix('\n').unwrap());
    assert!(julia.is_absolute() && julia.is_file(), "{stdout}");
    assert!(julia.canonicalize().unwrap().starts_with(&cache));

    fs::write(root.join("Project.toml"), "").unwrap();
    fs::write(
        root.join("check.jl"),
        "using Dates\nprint(VERSION, ' ', realpath(Sys.BINDIR), ' ', dayofyear(Date(2024, 3, 1)))",
    )
    .unwrap();
    let run = rgv(&root)
        .arg("--julia")
        .arg(julia)
        .args(["run", "check.jl"])
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8(run.stdout).unwrap(),
        format!("1.12.7 {} 61", julia.parent().unwrap().display())
    );
}
