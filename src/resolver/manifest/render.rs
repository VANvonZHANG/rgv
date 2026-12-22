use super::super::{SolveGraph, Source, registry::RegistryHeader};
use super::{Metadata, Triggers};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;
use std::io::Write;
use uuid::Uuid;

pub(super) fn render(
    graph: &SolveGraph,
    julia: &str,
    format: &str,
    hash: &str,
    registry: &RegistryHeader,
    entries: &BTreeMap<String, Metadata>,
) -> Result<Vec<u8>> {
    let groups = group_packages(graph)?;
    let mut out = Vec::new();
    writeln!(
        out,
        "# This file is machine-generated - editing it directly is not advised\n"
    )?;
    writeln!(out, "julia_version = {}", quoted(julia))?;
    writeln!(out, "manifest_format = {}", quoted(format))?;
    writeln!(out, "project_hash = {}", quoted(hash))?;
    if groups.is_empty() {
        writeln!(out, "\n[deps]")?;
    }

    let mut registered = false;
    for (name, ids) in &groups {
        let key = toml_key(name);
        writeln!(out)?;
        for &(_, id) in ids {
            let pkg = &graph.packages[id];
            let metadata = entries
                .get(id)
                .with_context(|| format!("missing project for {name}"))?;
            let weak = &metadata.weakdeps;
            let weak_table = weak
                .keys()
                .any(|dep| groups.get(dep.as_str()).is_none_or(|ids| ids.len() != 1));
            let mut deps = BTreeMap::new();
            for target in &pkg.dependencies.required {
                let dep = graph
                    .packages
                    .get(target)
                    .with_context(|| format!("{name} requires missing package {target}"))?;
                ensure!(
                    deps.insert(dep.name.as_str(), target).is_none(),
                    "{name} has ambiguous dependency {}",
                    dep.name
                );
            }
            let ambiguous = deps.keys().any(|name| groups[name].len() > 1);
            writeln!(out, "[[deps.{key}]]")?;
            if !ambiguous && !deps.is_empty() {
                writeln!(out, "deps = {}", string_list(deps.keys().copied()))?;
            }
            if let Some(entry) = &metadata.entryfile {
                writeln!(out, "entryfile = {}", quoted(entry))?;
            }
            match &pkg.source {
                Source::Registered { tree } => {
                    registered = true;
                    writeln!(out, "git-tree-sha1 = {}", quoted(tree))?;
                }
                Source::Git { tree, repo, .. } => {
                    writeln!(out, "git-tree-sha1 = {}", quoted(tree))?;
                    if let Some(rev) = &repo.rev {
                        writeln!(out, "repo-rev = {}", quoted(rev))?;
                    }
                    if let Some(dir) = &repo.subdir {
                        writeln!(out, "repo-subdir = {}", quoted(dir))?;
                    }
                    writeln!(out, "repo-url = {}", quoted(&repo.url))?;
                }
                Source::Path { path, .. } => writeln!(out, "path = {}", quoted(path))?,
                Source::Stdlib => {}
            }
            if metadata.pinned {
                writeln!(out, "pinned = true")?;
            }
            if format == "2.1" && matches!(pkg.source, Source::Registered { .. }) {
                writeln!(out, "registries = {}", quoted(&registry.name))?;
            }
            writeln!(out, "uuid = {}", quoted(id))?;
            writeln!(out, "version = {}", quoted(&pkg.version))?;
            if !weak_table && !weak.is_empty() {
                for (dep, uuid) in weak {
                    ensure!(
                        groups[dep.as_str()][0].1 == uuid.to_string(),
                        "{name}: writing weak dependency {dep} by name would lose UUID {uuid}"
                    );
                }
                writeln!(
                    out,
                    "weakdeps = {}",
                    string_list(weak.keys().map(String::as_str))
                )?;
            }
            if ambiguous {
                writeln!(out, "\n    [deps.{key}.deps]")?;
                for (dep, target) in deps {
                    writeln!(out, "    {} = {}", toml_key(dep), quoted(target))?;
                }
            }
            if !metadata.extensions.is_empty() {
                writeln!(out, "\n    [deps.{key}.extensions]")?;
                for (ext, triggers) in &metadata.extensions {
                    let value = match triggers {
                        Triggers::One(name) => quoted(name),
                        Triggers::Many(names) => string_list(names.iter().map(String::as_str)),
                    };
                    writeln!(out, "    {} = {value}", toml_key(ext))?;
                }
            }
            if weak_table {
                writeln!(out, "\n    [deps.{key}.weakdeps]")?;
                for (dep, uuid) in weak {
                    writeln!(out, "    {} = {}", toml_key(dep), quoted(&uuid.to_string()))?;
                }
            }
        }
    }
    if registered {
        ensure!(
            graph.registry_uuid == registry.uuid,
            "registry UUID changed during resolution"
        );
    }
    if registered && format == "2.1" {
        writeln!(out, "\n[registries.{}]", toml_key(&registry.name))?;
        if let Some(url) = &registry.repo {
            writeln!(out, "url = {}", quoted(url))?;
        }
        writeln!(out, "uuid = {}", quoted(&registry.uuid))?;
    }
    Ok(out)
}

type Groups<'a> = BTreeMap<&'a str, Vec<(usize, &'a str)>>;

// Pkg sorts table names, but entries sharing a name keep Julia's Dict{UUID} slot order.
fn group_packages(graph: &SolveGraph) -> Result<Groups<'_>> {
    let mut capacity = 16usize;
    while graph.packages.len() * 3 > capacity * 2 {
        let count = capacity * 2 / 3 + 1;
        capacity = (count * if count > 64_000 { 2 } else { 4 }).next_power_of_two();
    }
    let mut groups = BTreeMap::new();
    let mut slots = vec![0usize; capacity];
    for (id, pkg) in &graph.packages {
        let slot = uuid_hash(Uuid::parse_str(id)?) as usize & (capacity - 1);
        slots[slot] += 1;
        groups
            .entry(pkg.name.as_str())
            .or_insert_with(Vec::new)
            .push((slot, id.as_str()));
    }

    if graph.packages.len() == groups.len() {
        return Ok(groups);
    }

    // Linear probing carries excess keys to the next slot, wrapping to zero.
    let mut carry = 0;
    for count in &slots {
        carry = (carry + count).saturating_sub(1);
    }
    for count in &mut slots {
        *count += carry;
        carry = count.saturating_sub(1);
    }
    for (name, ids) in &mut groups {
        if ids.len() == 1 {
            continue;
        }
        ids.sort_unstable();
        let mut next = capacity;
        for &(home, _) in ids.iter().rev() {
            // A probe must stop before the next namesake, independent of Pkg's insertion order.
            ensure!(
                slots[home..next].contains(&1),
                "cannot reproduce Julia's order for {name} with colliding UUID slots"
            );
            next = home;
        }
    }
    Ok(groups)
}

// Julia 1.13 (64-bit) hashes the two UUID words as a tuple, then mixes in the UUID seed.
fn uuid_hash(id: Uuid) -> u64 {
    let (high, low) = id.as_u64_pair();
    let mut h = 0xbdd89aa982704029_u64 ^ 0x77cfa1eef01bca90;
    for word in [low, high, 0xd06fa04f86f11b53] {
        let x = h.wrapping_mul(3).wrapping_sub(word);
        let y = (x ^ (x >> 32)).wrapping_mul(0x63652a4cd374b267);
        h = y ^ (y >> 33);
    }
    h
}

fn string_list<'a>(names: impl Iterator<Item = &'a str>) -> String {
    format!("[{}]", names.map(quoted).collect::<Vec<_>>().join(", "))
}

fn toml_key(s: &str) -> String {
    if !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        s.to_owned()
    } else {
        escaped(s, "\"")
    }
}

fn quoted(s: &str) -> String {
    escaped(s, if s.contains('\n') { "\"\"\"" } else { "\"" })
}

fn escaped(s: &str, delimiter: &str) -> String {
    let mut out = delimiter.to_owned();
    for c in s.chars() {
        match c {
            '\u{8}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            _ => out.push(c),
        }
    }
    out.push_str(delimiter);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolver::{Links, SelectedPackage};

    fn manifest(names: &[&str]) -> Result<String> {
        let registry = RegistryHeader {
            name: "A.B".into(),
            uuid: Uuid::from_u128(100).to_string(),
            repo: Some("https://example.org/\"repo\"".into()),
        };
        let packages = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let pkg = SelectedPackage {
                    name: name.to_string(),
                    source: Source::Registered {
                        tree: "a".repeat(40),
                    },
                    version: "1.0.0".into(),
                    dependencies: Links::default(),
                };
                (Uuid::from_u128(i as u128 + 1).to_string(), pkg)
            })
            .collect();
        let graph = SolveGraph {
            registry_uuid: registry.uuid.clone(),
            roots: Links::default(),
            packages,
        };
        Ok(String::from_utf8(render(
            &graph,
            "1.13.5",
            "2.1",
            &"f".repeat(40),
            &registry,
            &graph
                .packages
                .keys()
                .map(|id| (id.clone(), Metadata::default()))
                .collect(),
        )?)?)
    }

    #[test]
    fn empty_environment_and_quoted_registry() -> Result<()> {
        let empty = manifest(&[])?;
        assert!(empty.ends_with("\n\n[deps]\n"));
        assert!(!empty.contains("registries"));
        let lock = manifest(&["Δ"])?;
        assert!(lock.contains("[[deps.\"Δ\"]]\n"));
        assert!(
            lock.contains("\n[registries.\"A.B\"]\nurl = \"https://example.org/\\\"repo\\\"\"\n")
        );
        Ok(())
    }

    #[test]
    fn repeated_name_order_tracks_julia_dict_growth() -> Result<()> {
        let names = ["Twin", "Twin", "A", "B", "C", "D", "E", "F", "G", "H", "I"];
        for (n, first) in [(10, 1), (11, 2)] {
            let lock = manifest(&names[..n])?;
            let parsed = toml::from_str::<toml::Table>(&lock)?;
            assert_eq!(
                parsed["deps"]["Twin"][0]["uuid"].as_str().unwrap(),
                Uuid::from_u128(first).to_string()
            );
        }
        manifest(&["Twin", "B", "C", "D", "E", "F", "G", "H", "I", "Twin"])?;
        assert!(
            manifest(&["A", "B", "C", "Twin", "D", "E", "F", "G", "H", "Twin"])
                .unwrap_err()
                .to_string()
                .contains("colliding UUID slots")
        );
        Ok(())
    }
}
