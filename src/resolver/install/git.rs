use super::GitSource;
use anyhow::{Context, Result, ensure};
use gix_hash::ObjectId;
use std::{
    fs,
    io::{Seek, Write},
    path::Path,
    process::{Command, Stdio},
};

pub(super) fn materialize(source: &GitSource, tree: ObjectId, dest: &Path) -> Result<()> {
    let repository = &source.repository;
    let scratch = tempfile::tempdir().context("create temporary Git workspace")?;
    let protocol = if Path::new(repository).is_absolute() {
        "file"
    } else {
        "https"
    };
    let run = |args: &[&str], input: Stdio| -> Result<Vec<u8>> {
        let output = Command::new("git")
            .current_dir(scratch.path())
            .stdin(input)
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
                "--literal-pathspecs",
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
    let git = |args: &[&str]| run(args, Stdio::null());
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
    let trees = if let Some(dir) = &source.subdir {
        let roots = git(&["log", "--all", "--full-history", "--format=%T", "--", dir])?;
        let mut queries = tempfile::tempfile()?;
        for root in std::str::from_utf8(&roots)?.lines() {
            writeln!(queries, "{root}:{dir}")?;
        }
        queries.rewind()?;
        run(&["cat-file", "--batch-check=%(objectname)"], queries.into())?
    } else {
        git(&["log", "--all", "--format=%T"])?
    };
    ensure!(
        trees
            .split(|&b| b == b'\n')
            .any(|entry| entry == id.as_bytes()),
        "locked Git tree {id} is absent from repository history at {}",
        source.subdir.as_deref().unwrap_or("the repository root")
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
