use super::{ID, Server, TARGET, TREE, archive, lock_for_tree, package};
use crate::resolver::environment::locked::LockedEnvironment;
use crate::resolver::install::{restore, slug, tree};
use anyhow::Result;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

fn wrapper(root: &Path, file: &str, contents: &str) -> Result<LockedEnvironment> {
    let temp = tempfile::tempdir_in(root)?;
    let path = temp.path().join(file);
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(path, contents)?;
    let id = tree::tree_id(temp.path(), temp.path())?;
    let parent = root.join("shared/packages/Demo");
    fs::create_dir_all(&parent)?;
    fs::rename(temp.path(), parent.join(slug(ID, id)))?;
    Ok(lock_for_tree(id))
}

#[test]
fn rejects_unsupported_inputs_before_artifact_requests() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let server = Server::new(|_| Some(package()));
    let depots = [root.join("private"), root.join("shared")];
    let check = |lock: &LockedEnvironment, reason: &str| {
        let err = restore(
            lock,
            &depots,
            &root.join("cache"),
            &server.url,
            false,
            TARGET,
            Default::default(),
        )
        .unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("Demo") && msg.contains(&ID.to_string()) && msg.contains(reason),
            "{msg}"
        );
        msg
    };
    for hook in [
        ".pkg/select_artifacts.jl",
        ".pkg/platform_augmentation.jl",
        "deps/build.jl",
    ] {
        check(&wrapper(root, hook, "error()")?, hook);
    }
    for (declaration, reason) in [
        (
            "[[Tool]]\narch='x86_64'\nos='linux'\nlibc='musl'",
            "x86_64-linux-glibc",
        ),
        ("[Tool]", "without downloads"),
    ] {
        let lock = wrapper(
            root,
            "Artifacts.toml",
            &format!("{declaration}\ngit-tree-sha1='{TREE}'"),
        )?;
        let message = check(&lock, reason);
        assert!(message.contains("Tool"), "{message}");
    }

    fs::create_dir(root.join("shared/artifacts"))?;
    fs::write(
        root.join("shared/artifacts/Overrides.toml"),
        format!("{TREE} = 'relative/path'"),
    )?;
    let lock = wrapper(
        root,
        "Artifacts.toml",
        &format!(
            "[Tool]\ngit-tree-sha1='{TREE}'\n[[Tool.download]]\nurl='{}tool'\nsha256='{}'",
            server.url,
            "0".repeat(64)
        ),
    )?;
    assert!(check(&lock, "Overrides.toml").contains("Tool"));
    assert!(server.requests().is_empty());
    assert!(!depots[0].exists());
    Ok(())
}

#[test]
fn missing_replacement_never_falls_back_to_the_original_download() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let shared = root.join("shared");
    let server = Server::new(|_| None);
    let replacement = "1".repeat(40);
    fs::create_dir_all(shared.join("artifacts"))?;
    fs::write(
        shared.join("artifacts/Overrides.toml"),
        format!("[{ID}]\nTool = '{replacement}'"),
    )?;
    let lock = wrapper(
        root,
        "Artifacts.toml",
        &format!(
            "[Tool]\ngit-tree-sha1='{TREE}'\n[[Tool.download]]\nurl='{}original'\nsha256='{}'",
            server.url,
            "0".repeat(64)
        ),
    )?;
    let result = restore(
        &lock,
        &[root.join("private"), shared],
        &root.join("cache"),
        &server.url,
        false,
        TARGET,
        Default::default(),
    );
    assert!(result.is_err());
    assert_eq!(server.requests(), [format!("/artifact/{replacement}")]);
    Ok(())
}

#[test]
fn rejects_corrupt_artifacts_and_retries_without_partial_trees() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let depots = [root.join("depot"), root.join("shared")];
    let cache = root.join("cache");
    let damaged = archive(b"changed", 0o755, "tool");
    let mut initial = Some(damaged.clone());
    let server = Server::new(move |_| initial.take());
    let mut downloads = [damaged.clone(), damaged.clone(), package()].into_iter();
    let direct = Server::new(move |_| downloads.next());
    let declaration = |bytes: &[u8]| {
        format!(
            "[Tool]\ngit-tree-sha1='{TREE}'\n[[Tool.download]]\nurl='{}tool.tar.gz'\nsha256='{:x}'",
            direct.url,
            Sha256::digest(bytes)
        )
    };
    let lock = wrapper(root, "Artifacts.toml", &declaration(&package()))?;
    let wrong_tree = wrapper(root, "Artifacts.toml", &declaration(&damaged))?;
    let installed = depots[0].join("artifacts").join(TREE);
    let offline = restore(
        &lock,
        &depots,
        &cache,
        &server.url,
        true,
        TARGET,
        Default::default(),
    )
    .unwrap_err();
    let message = format!("{offline:#}");
    assert!(
        message.contains("Tool") && message.contains(TREE),
        "{message}"
    );
    assert!(server.requests().is_empty() && direct.requests().is_empty());
    assert!(!installed.exists());

    let run = |input| {
        restore(
            input,
            &depots,
            &cache,
            &server.url,
            false,
            TARGET,
            Default::default(),
        )
    };
    for (input, reason) in [
        (&lock, "tree mismatch"),
        (&lock, "SHA-256 mismatch"),
        (&wrong_tree, "tree mismatch"),
    ] {
        let error = format!("{:#}", run(input).unwrap_err());
        for expected in ["Demo", &ID.to_string(), "Tool", TREE, reason] {
            assert!(error.contains(expected), "{error}");
        }
        assert!(!installed.exists());
        assert!(!cache.join("trees").join(TREE).exists());
    }
    run(&lock)?;
    assert_eq!(fs::read(installed.join("bin/tool"))?, b"julia\n");
    assert_eq!(server.requests(), vec![format!("/artifact/{TREE}"); 4]);
    assert_eq!(direct.requests(), ["/tool.tar.gz"; 3]);
    Ok(())
}
