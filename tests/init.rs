use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

fn rgv(cwd: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rgv"));
    command.current_dir(cwd).env_clear().env("PATH", "");
    command
}

#[test]
fn initializes_new_and_empty_directories_without_julia() {
    let root = tempfile::tempdir().unwrap();
    for (name, args) in [
        ("nested/MyProject", &["init", "nested/MyProject"][..]),
        ("empty", &["init"][..]),
        ("selected", &["--project", "selected", "init"][..]),
    ] {
        let dir = root.path().join(name);
        let cwd = if name == "empty" {
            fs::create_dir(&dir).unwrap();
            &dir
        } else {
            root.path()
        };
        let result = rgv(cwd).args(args).output().unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let file = dir.join("Project.toml");
        let contents = fs::read_to_string(&file).unwrap();
        let project: toml::Table = toml::from_str(&contents).unwrap();
        assert!(project["deps"].as_table().unwrap().is_empty());
        let retry = rgv(cwd).args(args).output().unwrap();
        assert!(!retry.status.success());
        assert_eq!(fs::read_to_string(file).unwrap(), contents);
    }
}

#[test]
fn rejects_conflicting_targets_and_preserves_user_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    for args in [
        ["--project", "A", "init", "B"],
        ["init", "B", "--project", "A"],
    ] {
        assert!(!rgv(root).args(args).output().unwrap().status.success());
    }
    assert_eq!(root.read_dir().unwrap().count(), 0);
    for name in ["Project.toml", "JuliaProject.toml", "main.jl", ".hidden"] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(name);
        fs::write(&file, "keep me").unwrap();
        let result = rgv(dir.path()).arg("init").output().unwrap();
        assert!(!result.status.success());
        assert_eq!(fs::read_to_string(file).unwrap(), "keep me");
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }
}

#[test]
fn concurrent_creators_publish_one_project() {
    let tmp = tempfile::tempdir().unwrap();
    let children: Vec<_> = (0..4)
        .map(|_| {
            rgv(tmp.path())
                .arg("init")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    let successes = children
        .into_iter()
        .map(|mut child| child.wait().unwrap())
        .filter(|result| result.success())
        .count();
    assert_eq!(successes, 1);
    assert_eq!(tmp.path().read_dir().unwrap().count(), 1);
    assert_eq!(
        fs::read_to_string(tmp.path().join("Project.toml")).unwrap(),
        "[deps]\n"
    );
}
