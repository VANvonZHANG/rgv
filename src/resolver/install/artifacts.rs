use anyhow::{Context, Result, ensure};
use gix_hash::ObjectId;
use rattler_digest::{Sha256, Sha256Hash, parse_digest_from_hex};
use reqwest::Url;
use serde::Deserialize;
use std::{fs, path::Path};
use toml::{Table, Value};

#[derive(Clone, Copy)]
pub(crate) struct Target<'a> {
    pub(crate) arch: &'a str,
    pub(crate) os: &'a str,
    pub(crate) libc: &'a str,
}

#[derive(Debug)]
pub(super) struct Artifact {
    pub(super) name: String,
    pub(super) tree: ObjectId,
    pub(super) downloads: Vec<Download>,
}

#[derive(Debug)]
pub(super) struct Download {
    pub(super) url: Url,
    pub(super) sha256: Sha256Hash,
}

#[derive(Deserialize)]
struct Variant {
    arch: String,
    os: String,
    libc: Option<String>,
    #[serde(flatten)]
    binding: Table,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    #[serde(rename = "git-tree-sha1")]
    tree: String,
    #[serde(default)]
    lazy: bool,
    #[serde(default)]
    download: Vec<Archive>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Archive {
    url: String,
    sha256: String,
}

pub(super) fn read(root: &Path, target: Target<'_>) -> Result<Vec<Artifact>> {
    for hook in [
        ".pkg/select_artifacts.jl",
        ".pkg/platform_augmentation.jl",
        "deps/build.jl",
    ] {
        ensure!(!root.join(hook).try_exists()?, "unsupported hook {hook}");
    }
    for file in ["JuliaArtifacts.toml", "Artifacts.toml"] {
        let path = root.join(file);
        if path.try_exists()? {
            let declarations: Table = toml::from_str(&fs::read_to_string(&path)?)
                .with_context(|| format!("parse {}", path.display()))?;
            let mut artifacts = Vec::new();
            for (name, value) in declarations {
                let artifact = select(&name, value, target).with_context(|| {
                    format!(
                        "Artifact {name} for {}-{}-{}",
                        target.arch, target.os, target.libc
                    )
                })?;
                artifacts.push(artifact);
            }
            return Ok(artifacts);
        }
    }
    Ok(Vec::new())
}

fn select(name: &str, value: Value, target: Target<'_>) -> Result<Artifact> {
    let binding: Binding = match value {
        Value::Array(rows) => {
            let mut selected = None;
            for row in rows {
                let variant: Variant = row.try_into()?;
                if variant.arch != target.arch || variant.os != target.os {
                    continue;
                }
                let default = if variant.os == "linux" { "glibc" } else { "" };
                if variant.libc.as_deref().unwrap_or(default) != target.libc {
                    continue;
                }
                ensure!(selected.is_none(), "ambiguous platform match");
                selected = Some(variant.binding);
            }
            selected.context("no matching platform")?.try_into()?
        }
        table => table.try_into()?,
    };
    ensure!(!binding.lazy, "lazy Artifacts are unsupported");
    let tree = binding.tree.parse().context("invalid git-tree-sha1")?;
    ensure!(
        !binding.download.is_empty(),
        "unsupported local Artifact without downloads"
    );
    let mut downloads = Vec::new();
    for archive in binding.download {
        let url = Url::parse(&archive.url).context("invalid download URL")?;
        ensure!(
            matches!(url.scheme(), "http" | "https"),
            "unsupported download URL scheme"
        );
        let sha256 =
            parse_digest_from_hex::<Sha256>(&archive.sha256).context("invalid archive SHA-256")?;
        downloads.push(Download { url, sha256 });
    }
    Ok(Artifact {
        name: name.into(),
        tree,
        downloads,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARGET: Target<'_> = Target {
        arch: "x86_64",
        os: "linux",
        libc: "glibc",
    };

    #[test]
    fn prefers_julia_artifacts_and_defaults_linux_to_glibc() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::write(root.path().join("Artifacts.toml"), "invalid")?;
        fs::write(
            root.path().join("JuliaArtifacts.toml"),
            r#"
            [[Tool]]
            arch = "armv7l"
            os = "linux"
            call_abi = "eabihf"
            git-tree-sha1 = "1111111111111111111111111111111111111111"
            [[Tool]]
            arch = "x86_64"
            os = "linux"
            git-tree-sha1 = "2222222222222222222222222222222222222222"
            [[Tool.download]]
            url = "https://example.org/tool.tar.gz"
            sha256 = "abababababababababababababababababababababababababababababababab"
        "#,
        )?;
        let artifacts = read(root.path(), TARGET)?;
        assert_eq!(artifacts.len(), 1);
        assert_eq!(artifacts[0].name, "Tool");
        assert_eq!(artifacts[0].tree.to_string(), "2".repeat(40));
        let download = &artifacts[0].downloads[0];
        assert_eq!(download.url.as_str(), "https://example.org/tool.tar.gz");
        assert_eq!(download.sha256[..], [0xab; 32]);
        Ok(())
    }

    #[test]
    fn rejects_unsupported_bindings() -> Result<()> {
        let root = tempfile::tempdir()?;
        let row = "[[Tool]]\narch='x86_64'\nos='linux'\ngit-tree-sha1='1111111111111111111111111111111111111111'\n";
        for (extra, reason) in [
            ("", "without downloads"),
            (row, "ambiguous"),
            ("cxxstring_abi='cxx11'", "cxxstring_abi"),
        ] {
            fs::write(root.path().join("Artifacts.toml"), format!("{row}{extra}"))?;
            let error = read(root.path(), TARGET).unwrap_err();
            let message = format!("{error:#}");
            assert!(
                message.contains("Tool") && message.contains(reason),
                "{message}"
            );
        }
        Ok(())
    }
}
