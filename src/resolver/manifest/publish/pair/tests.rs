use super::*;
use crate::resolver::environment::locked::LockedEnvironment;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

const BEFORE: &[u8] = b"[deps]\n";
const AFTER: &[u8] = b"[deps]\nCSV = '336ed68f-0bac-5ca0-87d4-7b16caf5d00b'\n";

fn publish(dir: &Path, checkpoint: impl Fn(&str) -> Result<()>) -> Result<()> {
    let version = Release::parse("1.13.2")?;
    let inputs = Inputs::read(dir, &version)?;
    let candidate = Candidate {
        lock: LockedEnvironment {
            manifest: inputs.destination.clone(),
            packages: BTreeMap::new(),
        },
        inputs,
        bytes: b"new".to_vec(),
        changes: Vec::new(),
    };
    candidate.publish_pair(
        dir,
        &version,
        &dir.join("JuliaProject.toml"),
        BEFORE,
        AFTER,
        checkpoint,
    )
}

#[test]
fn interrupted_edit() -> Result<()> {
    if let Ok(pause) = std::env::var("RGV_TEST_EDIT_PAUSE") {
        return publish(&std::env::current_dir()?, |point| {
            if point == pause {
                println!("paused {point}");
                std::io::stdout().flush()?;
                std::io::stdin().read_line(&mut String::new())?;
            }
            Ok(())
        });
    }
    for path in [None, Some("Manifest-v1.13.toml"), Some("locks/custom.toml")] {
        for point in ["staged", "manifest", "committed", "prepared"] {
            let tmp = tempfile::tempdir()?;
            let root = tmp.path();
            let member = root.join("app");
            fs::create_dir(&member)?;
            fs::create_dir(root.join("locks"))?;
            let project = member.join("JuliaProject.toml");
            let lock = root.join(path.unwrap_or("Manifest.toml"));
            let setting = if path == Some("locks/custom.toml") {
                "manifest = 'locks/custom.toml'\n"
            } else {
                ""
            };
            fs::write(
                root.join("Project.toml"),
                format!("{setting}[workspace]\nprojects = ['app']\n"),
            )?;
            fs::write(&project, BEFORE)?;
            fs::set_permissions(&project, fs::Permissions::from_mode(0o600))?;
            if path.is_some() {
                fs::write(&lock, "old")?;
            }
            let mut child = Command::new(std::env::current_exe()?)
                .arg("--exact")
                .arg(
                    concat!(module_path!(), "::interrupted_edit")
                        .split_once("::")
                        .unwrap()
                        .1,
                )
                .arg("--nocapture")
                .env("RGV_TEST_EDIT_PAUSE", point)
                .current_dir(&member)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            let output = BufReader::new(child.stdout.take().unwrap());
            let mut lines = output.lines();
            while !lines
                .next()
                .context("child exited before checkpoint")??
                .contains("paused")
            {}
            if point == "prepared" {
                publish(&member, |_| Ok(()))?;
                child.stdin.take().unwrap().write_all(b"continue\n")?;
                let loser = child.wait_with_output()?;
                assert!(!loser.status.success());
                assert!(String::from_utf8(loser.stderr)?.contains("changed"));
            } else {
                child.kill()?;
                child.wait()?;
            }
            let version = Release::parse("1.12.7")?;
            for _ in 0..2 {
                super::super::recover_pair(root, &version)?;
            }
            if matches!(point, "committed" | "prepared") {
                assert_eq!(fs::read(&project)?, AFTER);
                assert_eq!(fs::read(&lock)?, b"new");
            } else {
                assert_eq!(fs::read(&project)?, BEFORE);
                assert_eq!(fs::read(&lock).ok(), path.map(|_| b"old".to_vec()));
                publish(&member, |_| Ok(()))?;
            }
            assert_eq!(project.metadata()?.mode() & 0o777, 0o600);
            for dir in [root, &member, &root.join("locks")] {
                for entry in fs::read_dir(dir)? {
                    assert!(!entry?.file_name().as_encoded_bytes().starts_with(b".rgv"));
                }
            }
        }
    }
    Ok(())
}

#[test]
fn failures_and_concurrent_project_changes_keep_the_prior_lock() -> Result<()> {
    for previous in [false, true] {
        for phase in ["write", "staged", "manifest", "user"] {
            let tmp = tempfile::tempdir()?;
            let dir = tmp.path();
            let project = dir.join("JuliaProject.toml");
            let lock = dir.join("JuliaManifest.toml");
            fs::write(&project, BEFORE)?;
            if previous {
                fs::write(&lock, "old")?;
            }
            let result = publish(dir, |point| {
                ensure!(point != phase, "injected failure");
                if point == "manifest" && phase == "user" {
                    fs::write(&project, "# external edit\n")?;
                }
                Ok(())
            });
            assert!(result.is_err());
            let expected: &[u8] = if phase == "user" {
                b"# external edit\n"
            } else {
                BEFORE
            };
            assert_eq!(fs::read(&project)?, expected);
            assert_eq!(fs::read(&lock).ok(), previous.then(|| b"old".to_vec()));
            assert_eq!(fs::read_dir(dir)?.count(), 1 + usize::from(previous));
        }
    }
    Ok(())
}

#[test]
fn keeps_external_writes_between_the_last_check_and_each_exchange() -> Result<()> {
    for phase in ["swap_manifest", "swap_project"] {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let project = dir.join("JuliaProject.toml");
        let lock = dir.join("JuliaManifest.toml");
        fs::write(&project, BEFORE)?;
        fs::write(&lock, "old")?;
        let result = publish(dir, |point| {
            if point == phase {
                let file = if phase == "swap_manifest" {
                    &lock
                } else {
                    &project
                };
                fs::write(file, "external")?;
            }
            Ok(())
        });
        assert!(result.is_err());
        if phase == "swap_manifest" {
            assert_eq!(fs::read(&lock)?, b"external");
            assert_eq!(fs::read(&project)?, BEFORE);
        } else {
            assert_eq!(fs::read(&lock)?, b"old");
            assert_eq!(fs::read(&project)?, b"external");
        }
        assert_eq!(fs::read_dir(dir)?.count(), 2);
    }
    Ok(())
}

#[test]
fn refuses_linked_projects_and_does_not_follow_a_forged_journal() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let original = dir.join("original");
    let project = dir.join("JuliaProject.toml");
    let lock = dir.join("JuliaManifest.toml");
    fs::write(&original, BEFORE)?;
    std::os::unix::fs::symlink(&original, &project)?;
    assert!(publish(dir, |_| Ok(())).is_err());
    assert_eq!(fs::read_link(&project)?, original);
    fs::remove_file(&project)?;
    fs::hard_link(&original, &project)?;
    assert!(publish(dir, |_| Ok(())).is_err());
    fs::remove_file(&project)?;
    fs::write(&project, BEFORE)?;
    let parent = File::open(dir)?;
    let record = journal(dir, &parent)?;
    std::os::unix::fs::symlink(&original, &record)?;
    assert!(recover_pair(dir, &Release::parse("1.13.2")?).is_err());
    assert_eq!(fs::read_link(&record)?, original);
    assert_eq!(fs::read(original)?, BEFORE);
    assert_eq!(fs::read(project)?, BEFORE);
    assert!(!lock.exists());
    Ok(())
}
