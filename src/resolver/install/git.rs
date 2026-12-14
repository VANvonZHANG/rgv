use anyhow::{Context, Result, ensure};
use gix_hash::ObjectId;
use std::{fs, path::Path, process::Command};

pub(super) fn materialize(repository: &str, tree: ObjectId, dest: &Path) -> Result<()> {
    let scratch = tempfile::tempdir().context("create temporary Git workspace")?;
    let protocol = if Path::new(repository).is_absolute() {
        "file"
    } else {
        "https"
    };
    let git = |args: &[&str]| -> Result<Vec<u8>> {
        let output = Command::new("git")
            .current_dir(scratch.path())
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .envs(std::env::vars_os().filter(|(name, _)| {
                matches!(
                    name.to_str(),
                    Some(
                        "HTTPS_PROXY"
                            | "https_proxy"
                            | "NO_PROXY"
                            | "no_proxy"
                            | "GIT_SSL_CAINFO"
                            | "SSL_CERT_FILE"
                    )
                )
            }))
            .env("HOME", scratch.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ALLOW_PROTOCOL", protocol)
            .args([
                "--no-replace-objects",
                "-c",
                "http.followRedirects=false",
                "-c",
                "fetch.fsckObjects=true",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()
            .context("run Git to restore package")?;
        ensure!(
            output.status.success(),
            "git {} failed for locked tree {tree} ({})",
            args[0],
            output.status
        );
        Ok(output.stdout)
    };
    git(&[
        "clone",
        "--template=",
        "--no-checkout",
        "--no-local",
        "--",
        repository,
        ".",
    ])?;

    let id = tree.to_string();
    let roots = git(&["log", "--all", "--format=%T"])?;
    ensure!(
        roots
            .split(|&b| b == b'\n')
            .any(|root| root == id.as_bytes()),
        "locked Git tree {id} is absent from repository history"
    );
    ensure!(
        git(&["cat-file", "-t", &id])? == b"tree\n",
        "expected Git tree {id}"
    );
    git(&["read-tree", &id])?;
    let entries = git(&["ls-files", "--stage", "-z"])?;
    ensure!(
        !entries
            .split(|&b| b == 0)
            .any(|entry| entry.starts_with(b"160000 ")),
        "Git submodules in tree {id} are unsupported"
    );

    fs::create_dir_all(scratch.path().join(".git/info"))?;
    // info/attributes takes precedence over every tracked .gitattributes file.
    fs::write(
        scratch.path().join(".git/info/attributes"),
        "* -text -crlf -ident !filter !eol !working-tree-encoding\n",
    )?;
    let mut prefix = dest.canonicalize()?.into_os_string();
    prefix.push("/");
    git(&[
        "checkout-index",
        "--all",
        "--prefix",
        prefix.to_str().context("non-UTF-8 destination")?,
    ])?;
    Ok(())
}
