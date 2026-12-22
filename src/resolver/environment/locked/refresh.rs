use super::{LockedPackage, Manifest, Origin, Requirements, RestoreState, Source};
use crate::resolver::{NamedUpgrade, Registry, registry::JULIA, versions::Release};
use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub(in crate::resolver) struct CurrentManifest {
    direct: BTreeMap<String, Uuid>,
    packages: BTreeMap<Uuid, LockedPackage>,
}

impl CurrentManifest {
    pub(in crate::resolver) fn upgrade(self, name: &str) -> Result<NamedUpgrade> {
        let &target = self
            .direct
            .get(name)
            .with_context(|| format!("{name} is not a direct dependency"))?;
        let mut reachable = BTreeSet::new();
        let mut stack = vec![target];
        while let Some(id) = stack.pop() {
            if reachable.insert(id) {
                stack.extend(self.packages[&id].deps.values().copied());
            }
        }
        for direct in self.direct.values() {
            reachable.remove(direct);
        }
        Ok(NamedUpgrade {
            target: target.to_string(),
            indirect: reachable.iter().map(Uuid::to_string).collect(),
        })
    }
}

pub(in crate::resolver) fn current_manifest(
    projects: &super::super::ProjectSet<'_>,
    version: &Release,
    registry: &mut Registry,
    bytes: &[u8],
) -> Result<Option<CurrentManifest>> {
    let (project, current) = match projects.state(version, Some(bytes))? {
        RestoreState::Current(project) => (project, true),
        RestoreState::Stale(project, _) => (project, false),
        RestoreState::Missing(_) => unreachable!("provided Manifest bytes"),
    };
    let lock = project.lock;
    let requirements = if current {
        project.requirements
    } else {
        Requirements::default()
    };
    let packages = lock.validate(
        &requirements,
        version,
        registry.builtins(),
        project.manifest.parent().unwrap(),
    )?;
    for (name, reg) in &lock.registries {
        ensure!(
            name == registry.name() && registry.uuid().eq_ignore_ascii_case(&reg.uuid.to_string()),
            "registry identity mismatch for {name}"
        );
    }
    if current {
        for (&uuid, package) in &packages {
            if let Source::Tree {
                version,
                tree,
                origin: Origin::Git(source),
            } = &package.source
            {
                let (cache, offline) = registry.git.as_ref().context("missing Git cache")?;
                let verified =
                    super::super::sources::git_package(cache, *offline, source, None, Some(*tree))
                        .with_context(|| format!("verify {} ({uuid}, {tree})", package.name))?;
                package.check_git(uuid, version, &verified.root)?;
            }
        }
    }
    let ordinals = check_sources(registry, &packages)?;
    check_links(&lock, registry, &ordinals)?;
    Ok(current.then_some(CurrentManifest {
        direct: requirements.deps,
        packages,
    }))
}

fn check_sources(
    registry: &mut Registry,
    packages: &BTreeMap<Uuid, LockedPackage>,
) -> Result<BTreeMap<String, usize>> {
    let mut ordinals = BTreeMap::from([(JULIA.to_owned(), 1)]);
    for (uuid, package) in packages {
        let id = uuid.to_string();
        let name = &package.name;
        let ordinal = match &package.source {
            Source::Stdlib => 1,
            Source::Tree {
                version,
                tree,
                origin: Origin::Registered,
            } => {
                ensure!(
                    registry.package_name(&id) == Some(name),
                    "registry identity mismatch for {name} ({id})"
                );
                let release = version.to_string();
                let index = registry
                    .versions(&id)?
                    .iter()
                    .position(|v| v == &release)
                    .with_context(|| format!("{name} {release} unavailable in registry"))?;
                ensure!(
                    registry
                        .tree(&id, index + 1)
                        .is_some_and(|s| s.eq_ignore_ascii_case(&tree.to_string())),
                    "{name} {release}: git-tree-sha1 mismatch"
                );
                index + 1
            }
            Source::Local { .. }
            | Source::Tree {
                origin: Origin::Git(_),
                ..
            } => continue,
        };
        ordinals.insert(id, ordinal);
    }
    Ok(ordinals)
}

fn check_links(
    lock: &Manifest,
    registry: &mut Registry,
    ordinals: &BTreeMap<String, usize>,
) -> Result<()> {
    for (name, group) in &lock.deps {
        for entry in group {
            let id = entry.uuid.to_string();
            if entry.path.is_some() || entry.url.is_some() {
                continue;
            }
            let expected = registry.dependencies(&id, ordinals[&id])?;
            for (links, targets) in [
                (&entry.deps, &expected.links.required),
                (&entry.weakdeps, &expected.links.weak),
            ] {
                let actual = lock.dependencies(links.as_ref());
                let ids: BTreeSet<_> = actual.values().map(ToString::to_string).collect();
                ensure!(
                    actual.len() == targets.len() && ids.iter().eq(targets),
                    "{name}: dependencies differ from registry"
                );
                for (dep, uuid) in actual {
                    if let Some(registered) = registry.package_name(&uuid.to_string()) {
                        ensure!(
                            registered == dep,
                            "{name}: dependency {dep} does not match {uuid}"
                        );
                    }
                }
            }
            for edge in &expected.edges {
                if let Some(&index) = ordinals.get(&edge.package.uuid) {
                    ensure!(
                        edge.ranges
                            .iter()
                            .any(|[lo, hi]| (*lo..=*hi).contains(&index)),
                        "{name}: incompatible locked dependency {} (requires {})",
                        edge.package.name,
                        edge.compat
                    );
                }
            }
        }
    }
    Ok(())
}
