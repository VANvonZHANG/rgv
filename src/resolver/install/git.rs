use super::{Fetch, GitSource, TreeStore, existing, lock_destination, verify};
use crate::resolver::GitPackage;
use anyhow::{Context, Result, ensure};
use gix_hash::ObjectId;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Seek, Write},
    path::Path,
    process::{Command, Stdio},
};

pub(in crate::resolver) fn git_package(
    cache: &Path,
    offline: bool,
    source: &GitSource,
    rev: Option<&str>,
    locked: Option<ObjectId>,
) -> Result<GitPackage> {
    if let Some(id) = locked {
        let mut store = TreeStore {
            cache,
            offline,
            downloads: None,
        };
        return Ok(GitPackage {
            tree: id.to_string(),
            root: store.cached_tree(id, Fetch::Git(source))?.into_path(),
            reference: None,
        });
    }

    let revision = rev.unwrap_or("HEAD");
    let key = serde_json::to_vec(&(&source.repository, revision, &source.subdir))?;
    let refs = cache.join("git-refs-v1");
    let reference = refs.join(format!("{:x}", Sha256::digest(key)));
    let trees = cache.join("trees");
    if offline {
        let value = fs::read_to_string(reference)
            .with_context(|| format!("Git revision {revision:?} unavailable offline"))?;
        let id: ObjectId = value.parse().context("invalid cached Git tree ID")?;
        return Ok(GitPackage {
            tree: id.to_string(),
            root: verify(&trees.join(id.to_string()), id)?.into_path(),
            reference: None,
        });
    }

    fs::create_dir_all(&trees)?;
    let stage = tempfile::tempdir_in(&trees)?;
    let id = materialize(source, Selection::Revision(revision), stage.path())?;
    let tree = verify(stage.path(), id)?;
    let path = trees.join(id.to_string());
    let _writer = lock_destination(&path)?;
    if existing(&path, id)?.is_none() {
        tree.rename(&path)?;
    }
    Ok(GitPackage {
        tree: id.to_string(),
        root: path,
        reference: Some(reference),
    })
}

#[derive(Clone, Copy)]
pub(super) enum Selection<'a> {
    Locked(ObjectId),
    Revision(&'a str),
}

pub(super) fn materialize(
    source: &GitSource,
    selection: Selection<'_>,
    dest: &Path,
) -> Result<ObjectId> {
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
            "git {} failed for package source ({})",
            args[0],
            output.status
        );
        Ok(output.stdout)
    };
    let git = |args: &[&str]| run(args, Stdio::null());
    if let Selection::Revision(rev) = selection {
        ensure!(!rev.starts_with('-'), "invalid Git revision {rev:?}");
        git(&["check-ref-format", &format!("refs/heads/{rev}")])
            .with_context(|| format!("invalid Git revision {rev:?}"))?;
    }
    git(&[
        "clone",
        "--template=",
        "--no-checkout",
        "--no-local",
        "--",
        repository,
        ".",
    ])?;

    let tree = match selection {
        Selection::Locked(tree) => {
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
            tree
        }
        Selection::Revision(rev) => {
            let branch = format!("refs/remotes/origin/{rev}");
            let tag = format!("refs/tags/{rev}");
            let refs = git(&["for-each-ref", "--format=%(refname)", &branch, &tag])?;
            let has = |name: &str| refs.split(|&b| b == b'\n').any(|r| r == name.as_bytes());
            let hash = (4..=40).contains(&rev.len()) && rev.bytes().all(|b| b.is_ascii_hexdigit());
            let selected = if rev == "HEAD" || (hash && rev.len() == 40) {
                rev
            } else if has(&branch) {
                &branch
            } else if has(&tag) {
                &tag
            } else {
                ensure!(hash, "unknown Git revision {rev:?}");
                rev
            };
            let query = match &source.subdir {
                Some(dir) => format!("{selected}^{{commit}}:{dir}"),
                None => format!("{selected}^{{commit}}^{{tree}}"),
            };
            let value =
                git(&["rev-parse", "--verify", "--end-of-options", &query]).with_context(|| {
                    format!(
                        "cannot resolve Git revision {rev:?} at {}",
                        source.subdir.as_deref().unwrap_or("the repository root")
                    )
                })?;
            std::str::from_utf8(&value)?.trim().parse()?
        }
    };
    let id = tree.to_string();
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
    Ok(tree)
}
