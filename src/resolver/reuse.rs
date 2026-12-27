mod pixi;
mod prefix;
pub(crate) use pixi::verify;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

const APPROVED: &[(&str, &str)] = &[
    (
        include_str!("reuse/zstd.json"),
        "59d07bc336cf57be59aae062471371e12dec68ecff201dc2f4543cdb9c48ccf2",
    ),
    (
        include_str!("reuse/libiconv.json"),
        "2f2043529d54d2db97de83f231e6b7347df750919267e57b9c907c07a2cead23",
    ),
];

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Record {
    #[serde(skip)]
    approval: String,
    schema: u32,
    pixi: String,
    target: Target,
    artifact: Artifact,
    wrapper: JuliaPackage,
    support: Vec<JuliaPackage>,
    consumers: Vec<JuliaPackage>,
    channel: String,
    subdir: String,
    packages: Vec<CondaPackage>,
    files: Vec<File>,
    products: Vec<Product>,
    evidence: Evidence,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Target {
    os: String,
    arch: String,
    libc: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Artifact {
    name: String,
    tree: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct JuliaPackage {
    name: String,
    uuid: Uuid,
    version: String,
    tree: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct CondaPackage {
    name: String,
    version: String,
    build: String,
    sha256: String,
    depends: Vec<String>,
}

#[derive(Deserialize, Serialize, PartialEq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Executable,
    Library,
    Link,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct File {
    path: String,
    owner: String,
    kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<String>,
    sha256: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Product {
    name: String,
    path: String,
    kind: Kind,
}

#[derive(Deserialize, Serialize)]
struct Evidence {
    source: String,
    #[serde(flatten)]
    comparison: Comparison,
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum Comparison {
    Zstd(ZstdEvidence),
    Libiconv(IconvEvidence),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct IconvEvidence {
    libraries: Vec<Library>,
    needed: Vec<String>,
    rpath: String,
    linker_boundaries: Vec<String>,
    encodings: Vec<String>,
    rejected: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Library {
    soname: String,
    exports: Vec<String>,
    glibc: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ZstdEvidence {
    symbols: usize,
    exports_sha256: String,
    soname: String,
    needed: Vec<String>,
    command_needed: Vec<String>,
    roundtrip_bytes: usize,
    rejected: Rejection,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Rejection {
    version: String,
    build: String,
    sha256: String,
    missing: Vec<String>,
}

pub(crate) fn records() -> Result<Vec<Record>> {
    load(APPROVED)
}

fn load(entries: &[(&str, &str)]) -> Result<Vec<Record>> {
    let mut records = Vec::new();
    let mut keys = BTreeSet::new();
    for &(input, digest) in entries {
        ensure!(
            format!("{:x}", Sha256::digest(input)) == digest,
            "unreviewed reuse record"
        );
        let mut record: Record = serde_json::from_str(input)?;
        record.approval = digest.to_owned();
        record.check()?;
        ensure!(
            keys.insert((
                record.wrapper.uuid,
                record.wrapper.tree.clone(),
                record.artifact.name.clone(),
                record.artifact.tree.clone()
            )),
            "ambiguous qualification for {}",
            record.wrapper.name
        );
        records.push(record);
    }
    Ok(records)
}

fn component(s: &str) -> bool {
    !matches!(s, "" | "." | "..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

fn hash(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl Record {
    fn check(&self) -> Result<()> {
        ensure!(
            self.schema == 1
                && self.pixi == "0.86.0"
                && self.target.os == "linux"
                && self.target.arch == "x86_64"
                && self.target.libc == "glibc"
                && self.channel == "https://conda.anaconda.org/conda-forge"
                && self.subdir == "linux-64",
            "unsupported qualification schema or target"
        );
        ensure!(
            component(&self.artifact.name) && hash(&self.artifact.tree, 40),
            "invalid Artifact"
        );
        let mut ids = BTreeSet::new();
        for pkg in std::iter::once(&self.wrapper)
            .chain(&self.support)
            .chain(&self.consumers)
        {
            ensure!(
                ids.insert(pkg.uuid) && component(&pkg.name) && hash(&pkg.tree, 40),
                "invalid Julia identity for {}",
                pkg.name
            );
            super::versions::Release::parse(&pkg.version)?;
        }
        ensure!(
            !self.consumers.is_empty() && self.support.iter().any(|p| p.name == "JLLWrappers"),
            "missing consumer or JLLWrappers"
        );
        let mut owners = BTreeSet::new();
        for pkg in &self.packages {
            ensure!(
                owners.insert(pkg.name.as_str())
                    && component(&pkg.name)
                    && component(&pkg.version)
                    && component(&pkg.build)
                    && hash(&pkg.sha256, 64),
                "invalid Conda identity for {}",
                pkg.name
            );
        }
        let mut files = BTreeMap::new();
        for file in &self.files {
            ensure!(
                file.path.split('/').all(component)
                    && files.insert(file.path.as_str(), file).is_none()
                    && owners.contains(file.owner.as_str())
                    && hash(&file.sha256, 64)
                    && (file.kind == Kind::Link) == file.target.is_some(),
                "invalid file record {}",
                file.path
            );
        }
        let mut kinds = BTreeMap::new();
        for file in &self.files {
            let mut current = file;
            let mut seen = BTreeSet::new();
            while let Some(target) = &current.target {
                ensure!(
                    component(target) && seen.insert(&current.path),
                    "invalid link {}",
                    current.path
                );
                let (dir, _) = current
                    .path
                    .rsplit_once('/')
                    .context("missing link directory")?;
                current = files
                    .get(format!("{dir}/{target}").as_str())
                    .context("dangling link")?;
                ensure!(
                    current.owner == file.owner && current.sha256 == file.sha256,
                    "inconsistent link {}",
                    file.path
                );
            }
            kinds.insert(&file.path, current.kind);
        }
        let mut names = BTreeSet::new();
        ensure!(
            !self.products.is_empty()
                && files
                    .get("bin/julia")
                    .is_some_and(|f| f.owner == "julia" && f.kind == Kind::Executable),
            "missing products or Julia"
        );
        for product in &self.products {
            ensure!(
                component(&product.name)
                    && names.insert(&product.name)
                    && kinds.get(&product.path) == Some(&product.kind),
                "invalid product {}",
                product.name
            );
        }
        match &self.evidence.comparison {
            Comparison::Zstd(evidence) => ensure!(
                self.artifact.name == "Zstd"
                    && evidence.symbols == 189
                    && hash(&evidence.exports_sha256, 64)
                    && evidence.roundtrip_bytes == 256
                    && evidence.rejected.missing == ["ZSTD_copyCCtx", "ZSTD_copyDCtx"]
                    && hash(&evidence.rejected.sha256, 64),
                "incomplete Zstd evidence"
            ),
            Comparison::Libiconv(evidence) => ensure!(
                self.artifact.name == "Libiconv"
                    && evidence.libraries.len() == 2
                    && evidence
                        .libraries
                        .iter()
                        .any(|lib| lib.soname == "libiconv.so.2"
                            && lib.exports.iter().any(|name| name == "_libiconv_version"))
                    && evidence
                        .libraries
                        .iter()
                        .any(|lib| lib.soname == "libcharset.so.1"
                            && lib.exports.iter().any(|name| name == "locale_charset"))
                    && evidence.linker_boundaries == ["__bss_start", "_edata", "_end"]
                    && evidence.encodings.len() == 5,
                "incomplete Libiconv evidence"
            ),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn changed_inputs_lose_approval() {
        let baseline: Value = serde_json::from_str(APPROVED[0].0).unwrap();
        let data = baseline.to_string();
        let approval = format!("{:x}", Sha256::digest(&data));
        load(&[(&data, &approval)]).unwrap();
        for (pointer, value) in [
            ("/wrapper/tree", json!("1".repeat(40))),
            ("/target/arch", json!("aarch64")),
            ("/packages/2/sha256", json!("2".repeat(64))),
            ("/products", json!([])),
        ] {
            let mut record = baseline.clone();
            *record.pointer_mut(pointer).unwrap() = value;
            let data = record.to_string();
            assert!(load(&[(&data, &approval)]).is_err(), "{pointer}");
        }
    }

    #[test]
    fn reject_invalid_and_ambiguous_records_even_with_updated_digests() {
        let (input, _) = APPROVED[0];
        assert!(load(&[APPROVED[0]; 2]).is_err());
        for (pointer, value) in [
            ("/schema", json!(2)),
            ("/files/0/path", json!("/bin/julia")),
            ("/files/1/owner", json!("unknown")),
            ("/files/2/target", json!("zstdmt")),
            ("/products/0/path", json!("../lib/libzstd.so")),
            ("/products", json!([])),
            ("/evidence/symbols", json!(0)),
            (
                "/target",
                json!({"os":"linux","arch":"x86_64","libc":"musl"}),
            ),
        ] {
            let mut record: Value = serde_json::from_str(input).unwrap();
            *record.pointer_mut(pointer).unwrap() = value;
            let data = record.to_string();
            let digest = format!("{:x}", Sha256::digest(&data));
            assert!(load(&[(&data, &digest)]).is_err(), "{pointer}");
        }
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
))]
mod inspect;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
))]
pub(crate) use inspect::inspect;
#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
)))]
pub(crate) fn inspect(
    _: &crate::Cli,
    _: &std::path::Path,
    _: Option<&std::path::Path>,
) -> Result<()> {
    anyhow::bail!("reuse inspection requires Linux x86-64 glibc")
}
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
))]
pub(super) mod plan;
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
))]
pub(crate) use plan::plan;
#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64"),
    target_env = "gnu"
)))]
pub(crate) fn plan(_: &crate::Cli, _: &std::path::Path, _: &[String]) -> Result<String> {
    anyhow::bail!("reuse planning requires Linux x86-64 glibc")
}
