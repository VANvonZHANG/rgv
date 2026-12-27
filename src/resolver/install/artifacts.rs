use crate::resolver::versions::Release;
use anyhow::{Context, Result, ensure};
use gix_hash::ObjectId;
use rattler_digest::{Sha256, Sha256Hash, parse_digest_from_hex};
use reqwest::Url;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use toml::{Table, Value};

type Tags = BTreeMap<String, String>;
type Selector<'a> = dyn Fn(&Path) -> Result<Table> + 'a;

#[derive(Clone, Copy)]
pub(crate) struct Target<'a> {
    pub(crate) arch: &'a str,
    pub(crate) os: &'a str,
    pub(crate) libc: &'a str,
    pub(crate) julia_version: &'a str,
    pub(crate) tags: &'a dyn Fn() -> Result<&'a Tags>,
    pub(crate) allow_build_scripts: bool,
    pub(crate) selector: Option<(&'a Path, &'a Selector<'a>)>,
}

#[derive(Debug)]
pub(in crate::resolver) struct Artifact {
    pub(in crate::resolver) name: String,
    pub(in crate::resolver) tree: ObjectId,
    pub(super) lazy: bool,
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

impl Variant {
    fn matches(&self, target: Target<'_>) -> bool {
        let arch = self.arch.to_ascii_lowercase();
        let arch = match arch.as_str() {
            "amd64" => "x86_64",
            "arm64" => "aarch64",
            other => other,
        };
        let default = if target.os == "linux" { "glibc" } else { "" };
        arch == target.arch
            && self.os.eq_ignore_ascii_case(target.os)
            && self
                .libc
                .as_deref()
                .unwrap_or(default)
                .eq_ignore_ascii_case(target.libc)
    }

    fn split(self) -> Result<(Tags, Table)> {
        let mut tags = Tags::new();
        let mut binding = Table::new();
        for (key, value) in self.binding {
            if !binding_field(&key)
                && let Value::String(tag) = value
            {
                ensure!(
                    !key.chars()
                        .chain(tag.chars())
                        .any(|c| r#"+- /<>:"'\|?*"#.contains(c)),
                    "invalid platform tag {key}={tag}"
                );
                tags.insert(key.to_lowercase(), tag.to_lowercase());
            } else {
                binding.insert(key, value);
            }
        }
        Ok((tags, binding))
    }
}

fn binding_field(key: &str) -> bool {
    matches!(key, "git-tree-sha1" | "lazy" | "download")
}

fn compatible(key: &str, required: &str, host: &str) -> Result<bool> {
    Ok(match key {
        "julia_version" => Release::parse(required)?.core[..2] == Release::parse(host)?.core[..2],
        "libstdcxx_version" | "os_version" => Release::parse(required)? <= Release::parse(host)?,
        "libgfortran_version" => Release::parse(required)? == Release::parse(host)?,
        _ => required == host,
    })
}

// Julia appends extra tags in Dict iteration order. Bound the suffix across all orders.
fn triplet_bounds(tags: &Tags) -> Result<(String, String)> {
    let mut suffix = tags.get("call_abi").cloned().unwrap_or_default();
    if let Some(version) = tags.get("libgfortran_version") {
        suffix.push_str(&format!("-libgfortran{}", Release::parse(version)?.core[0]));
    }
    if let Some(abi) = tags.get("cxxstring_abi") {
        suffix.push_str(&format!("-{abi}"));
    }
    if let Some(version) = tags.get("libstdcxx_version") {
        suffix.push_str(&format!("-libstdcxx{}", Release::parse(version)?.core[2]));
    }
    let mut extensions = Vec::new();
    for (key, value) in tags {
        match key.as_str() {
            "call_abi"
            | "libgfortran_version"
            | "cxxstring_abi"
            | "libstdcxx_version"
            | "os_version" => {}
            _ => extensions.push(format!("-{key}+{value}")),
        }
    }
    extensions.sort();
    let lower = suffix.clone() + &extensions.concat();
    extensions.reverse();
    Ok((lower, suffix + &extensions.concat()))
}

fn select_variant(rows: Vec<Value>, target: Target<'_>) -> Result<Binding> {
    let mut candidates = BTreeMap::new();
    let mut host = None;
    'candidate: for row in rows {
        let variant: Variant = row.try_into()?;
        if !variant.matches(target) {
            continue;
        }
        let (tags, binding) = variant.split()?;
        let mut score = 0;
        // Relative to a generic build, each shared tag removes one mismatch.
        for (key, value) in &tags {
            let actual = if key == "julia_version" {
                Some(target.julia_version)
            } else {
                let platform = (target.tags)()?;
                host = Some(platform);
                platform.get(key).map(String::as_str)
            };
            if let Some(actual) = actual {
                if !compatible(key, value, actual).with_context(|| format!("compare {key}"))? {
                    continue 'candidate;
                }
                score += 1;
            } else {
                score -= 1;
            }
        }
        let (lower, upper) = triplet_bounds(&tags)?;
        candidates.insert((score, lower, upper), binding);
    }
    let ((score, lower, _), binding) = candidates.pop_last().with_context(|| match host {
        Some(tags) => format!("no matching platform for target tags {tags:?}"),
        None => format!(
            "no matching platform (julia_version={})",
            target.julia_version
        ),
    })?;
    ensure!(
        !candidates
            .keys()
            .any(|(other, _, upper)| *other == score && *upper >= lower),
        "ambiguous platform match depends on Julia's extension tag order"
    );
    Ok(binding.try_into()?)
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

fn run_selector(hook: &Path, target: Target<'_>) -> Result<Table> {
    let (_, run) = target.selector.context("requires --allow-artifact-hooks")?;
    let mut selected = run(hook)?;
    ensure!(
        !selected.is_empty(),
        "no matching platform for {}-{}-{}",
        target.arch,
        target.os,
        target.libc
    );
    for (name, value) in &mut selected {
        let binding = value
            .as_table_mut()
            .with_context(|| format!("expected one selected table for Artifact {name}"))?;
        binding.retain(|key, value| binding_field(key) || !value.is_str());
    }
    Ok(selected)
}

pub(in crate::resolver) fn read(
    root: &Path,
    target: Target<'_>,
    mut requested: BTreeSet<&str>,
) -> Result<Vec<Artifact>> {
    let hook = root.join(".pkg/select_artifacts.jl");
    let dynamic = hook.try_exists()?;
    ensure!(
        dynamic || !root.join(".pkg/platform_augmentation.jl").try_exists()?,
        "unsupported hook .pkg/platform_augmentation.jl without .pkg/select_artifacts.jl"
    );
    let mut declaration = None;
    for file in ["JuliaArtifacts.toml", "Artifacts.toml"] {
        let path = root.join(file);
        if path.try_exists()? {
            declaration = Some(path);
            break;
        }
    }
    let mut artifacts = Vec::new();
    if let Some(path) = declaration {
        let (source, declarations) = if dynamic {
            ensure!(path.is_file(), "expected a file at {}", path.display());
            let selected = run_selector(&hook, target)
                .with_context(|| format!("Artifact selector {}", hook.display()))?;
            (&hook, selected)
        } else {
            let declarations = toml::from_str(&fs::read_to_string(&path)?)
                .with_context(|| format!("parse {}", path.display()))?;
            (&path, declarations)
        };
        for (name, value) in declarations {
            let prefetch = requested.remove(name.as_str());
            let artifact = select(&name, value, target, prefetch).with_context(|| {
                format!(
                    "Artifact {name} for {}-{}-{} from {}",
                    target.arch,
                    target.os,
                    target.libc,
                    source.display()
                )
            })?;
            artifacts.extend(artifact);
        }
    } else if dynamic {
        anyhow::bail!("{} requires an Artifact declaration", hook.display());
    }
    if let Some(name) = requested.first() {
        anyhow::bail!("unknown Artifact {name}");
    }
    Ok(artifacts)
}

fn select(
    name: &str,
    value: Value,
    target: Target<'_>,
    prefetch: bool,
) -> Result<Option<Artifact>> {
    let binding: Binding = match value {
        Value::Array(rows) => {
            if !prefetch
                && !rows.is_empty()
                && rows
                    .iter()
                    .all(|row| row.get("lazy").and_then(Value::as_bool) == Some(true))
            {
                return Ok(None);
            }
            select_variant(rows, target)?
        }
        table => table.try_into()?,
    };
    if binding.lazy && !prefetch {
        return Ok(None);
    }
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
    Ok(Some(Artifact {
        lazy: binding.lazy,
        name: name.into(),
        tree,
        downloads,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARGET: Target<'_> = Target {
        arch: "x86_64",
        os: "linux",
        libc: "glibc",
        julia_version: "1.12.7",
        tags: &|| unreachable!("a basic match does not require a Julia probe"),
        allow_build_scripts: false,
        selector: None,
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
        let artifacts = read(root.path(), TARGET, BTreeSet::new())?;
        assert_eq!(artifacts.len(), 1);
        assert_eq!(artifacts[0].name, "Tool");
        assert_eq!(artifacts[0].tree.to_string(), "2".repeat(40));
        let download = &artifacts[0].downloads[0];
        assert_eq!(download.url.as_str(), "https://example.org/tool.tar.gz");
        assert_eq!(download.sha256[..], [0xab; 32]);
        Ok(())
    }

    #[test]
    fn selects_compatible_tags_and_breaks_ties_like_julia() -> Result<()> {
        let host = Tags::from([
            ("libstdcxx_version".into(), "3.4.30".into()),
            ("libgfortran_version".into(), "5.0.0".into()),
            ("cxxstring_abi".into(), "cxx11".into()),
            ("flavor".into(), "custom".into()),
        ]);
        let target = Target {
            tags: &|| Ok(&host),
            ..TARGET
        };
        let root = tempfile::tempdir()?;
        for (requirements, expected) in [
            (
                vec!["cxxstring_abi='cxx03'", "cxxstring_abi='cxx11'", ""],
                2,
            ),
            (
                vec!["libgfortran_version='5'", "libgfortran_version='4.0.0'", ""],
                1,
            ),
            (
                vec![
                    "libstdcxx_version='3.4.31'",
                    "libstdcxx_version='3.4.29'",
                    "libstdcxx_version='3.4.26'",
                ],
                2,
            ),
            (
                vec!["julia_version='1.12.0'", "julia_version='1.13.0'", ""],
                1,
            ),
            (vec!["flavor='other'", "", "flavor='CUSTOM'"], 3),
            (vec!["flavor='other'", "", "unknown='x'"], 2),
            (vec!["", ""], 2),
            (vec!["mpi='1'\ncuda='0'", "mpi='0'\ncuda='1'", ""], 3),
            (vec!["mpi='1'\ncuda='0'", "mpi='1'\ncuda='0'"], 2),
        ] {
            let mut declaration = String::new();
            for (index, tags) in requirements.iter().enumerate() {
                declaration.push_str(&format!(
                    "[[Tool]]\narch='x86_64'\nos='linux'\n{tags}\ngit-tree-sha1='{:040x}'\n\
                    [[Tool.download]]\nurl='https://example.org/tool'\nsha256='{:064x}'\n",
                    index + 1,
                    index + 1
                ));
            }
            fs::write(root.path().join("Artifacts.toml"), declaration)?;
            let artifacts = read(root.path(), target, BTreeSet::new())?;
            assert_eq!(
                artifacts[0].tree.to_string(),
                format!("{expected:040x}"),
                "{requirements:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn rejects_ties_that_depend_on_julia_dict_order() -> Result<()> {
        let root = tempfile::tempdir()?;
        let host = Tags::new();
        let target = Target {
            tags: &|| Ok(&host),
            ..TARGET
        };
        let row = "[[Tool]]\narch='x86_64'\nos='linux'\n";
        fs::write(
            root.path().join("Artifacts.toml"),
            format!("{row}mpi='1'\ncuda='0'\n{row}mpi='0'\ncuda='1'"),
        )?;
        let error = read(root.path(), target, BTreeSet::new()).unwrap_err();
        assert!(format!("{error:#}").contains("ambiguous platform match"));
        Ok(())
    }

    #[test]
    fn checks_downloads_only_for_required_variants() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::write(
            root.path().join("Artifacts.toml"),
            r#"
            [[Tool]]
            arch = "aarch64"
            os = "linux"
            git-tree-sha1 = "1111111111111111111111111111111111111111"
            [[Tool]]
            arch = "x86_64"
            os = "linux"
            lazy = true
            git-tree-sha1 = "2222222222222222222222222222222222222222"
        "#,
        )?;
        assert!(read(root.path(), TARGET, BTreeSet::new())?.is_empty());
        let error = read(root.path(), TARGET, BTreeSet::from(["Tool"])).unwrap_err();
        assert!(format!("{error:#}").contains("without downloads"));
        Ok(())
    }

    #[test]
    fn validates_selected_bindings_without_reselecting_variants() -> Result<()> {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join(".pkg"))?;
        fs::write(root.path().join(".pkg/select_artifacts.jl"), "")?;
        fs::write(root.path().join("Artifacts.toml"), "")?;
        for (output, cause) in [
            ("[[Tool]]", "one selected table"),
            (
                "[Tool]\nflavor='custom'\ngit-tree-sha1='bad'",
                "invalid git-tree-sha1",
            ),
            (
                "[Tool]\ngit-tree-sha1='1111111111111111111111111111111111111111'\n\
                 [[Tool.download]]\nurl='https://example.org/tool'\nsha256='bad'",
                "invalid archive SHA-256",
            ),
        ] {
            let run = |_: &Path| Ok(toml::from_str(output)?);
            let target = Target {
                selector: Some((root.path(), &run)),
                tags: &|| unreachable!("the hook already selected the build"),
                ..TARGET
            };
            let error = read(root.path(), target, BTreeSet::new()).unwrap_err();
            let message = format!("{error:#}");
            for detail in [".pkg/select_artifacts.jl", "Tool", cause] {
                assert!(message.contains(detail), "{message}");
            }
        }
        Ok(())
    }

    #[test]
    fn rejects_unsupported_bindings() -> Result<()> {
        let root = tempfile::tempdir()?;
        let row = "[[Tool]]\narch='x86_64'\nos='linux'\ngit-tree-sha1='1111111111111111111111111111111111111111'\n";
        let host = Tags::from([("cxxstring_abi".into(), "cxx11".into())]);
        let target = Target {
            tags: &|| Ok(&host),
            ..TARGET
        };
        for (extra, reason) in [
            ("", "without downloads"),
            ("cxxstring_abi='cxx03'", "cxx11"),
        ] {
            fs::write(root.path().join("Artifacts.toml"), format!("{row}{extra}"))?;
            let error = read(root.path(), target, BTreeSet::new()).unwrap_err();
            let message = format!("{error:#}");
            assert!(
                message.contains("Tool") && message.contains(reason),
                "{message}"
            );
        }
        Ok(())
    }
}
