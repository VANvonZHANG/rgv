use super::{
    environment::{
        ProjectSet,
        locked::{LockedEnvironment, LockedProject},
    },
    install,
};
use anyhow::{Context, Result, ensure};
pub(super) use bridge::Bridge;
use bridge::Scope;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use uuid::Uuid;

mod bridge;

pub(super) enum Selection<'a> {
    Workspace,
    Packages(&'a [String]),
    Added {
        requested: Vec<Uuid>,
        before: Option<Box<LockedProject>>,
    },
}

struct Member<'a> {
    project: &'a Path,
    id: Option<Uuid>,
    required: BTreeSet<Uuid>,
    targets: BTreeMap<Uuid, String>,
}

fn closure(lock: &LockedEnvironment, mut queue: Vec<Uuid>) -> BTreeSet<Uuid> {
    let mut required = BTreeSet::new();
    while let Some(id) = queue.pop() {
        if let Some(package) = lock.packages.get(&id)
            && required.insert(id)
        {
            queue.extend(package.deps.values().copied());
        }
    }
    required
}

impl<'a> Member<'a> {
    fn plan(
        project: &'a Path,
        projects: &ProjectSet<'_>,
        manifest: &LockedProject,
        lock: &LockedEnvironment,
        selection: &Selection<'_>,
    ) -> Result<Self> {
        let (id, deps) = projects.precompile_roots(project);
        let available = closure(lock, deps.values().copied().chain(id).collect());
        let mut selected = BTreeSet::new();
        let extensions = manifest.extensions();
        let triggers = |id: &Uuid| {
            extensions
                .get(id)
                .into_iter()
                .flatten()
                .filter(|group| group.iter().all(|t| available.contains(t)))
                .flatten()
                .copied()
        };
        match selection {
            Selection::Workspace => {}
            Selection::Packages(names) => {
                for name in *names {
                    selected.insert(*deps.get(name).with_context(|| {
                        format!("{name} is not a direct dependency of {}", project.display())
                    })?);
                }
            }
            Selection::Added { requested, before } => {
                let mut affected = manifest.changed(before.as_deref());
                // Another member may already have locked the newly visible triggers.
                let added = closure(lock, requested.clone());
                affected.extend(
                    available
                        .iter()
                        .filter(|id| triggers(id).any(|t| added.contains(&t))),
                );
                loop {
                    let count = affected.len();
                    for pkg in &available {
                        if lock.packages[pkg]
                            .deps
                            .values()
                            .copied()
                            .chain(triggers(pkg))
                            .any(|d| affected.contains(&d))
                        {
                            affected.insert(*pkg);
                        }
                    }
                    if affected.len() == count {
                        break;
                    }
                }
                selected.extend(affected.intersection(&available));
                selected.extend(requested);
            }
        }
        let mut targets = BTreeMap::new();
        let required = if selected.is_empty() {
            available
        } else {
            let mut required = closure(lock, selected.iter().copied().collect());
            loop {
                let count = selected.len();
                for parent in &required {
                    selected.extend(triggers(parent));
                }
                if selected.len() == count {
                    break;
                }
                required = closure(lock, selected.iter().copied().collect());
            }
            for id in selected {
                let name = &lock.packages[&id].name;
                // Both supported Base versions filter PkgId requests by name.
                ensure!(
                    available
                        .iter()
                        .all(|other| *other == id || lock.packages[other].name != *name),
                    "ambiguous precompile target {name} in {}",
                    project.display()
                );
                targets.insert(id, name.clone());
            }
            required
        };
        Ok(Self {
            project,
            id,
            required,
            targets,
        })
    }
}

impl Bridge<'_> {
    pub(super) fn precompile(&self, directory: &Path, selection: Selection<'_>) -> Result<()> {
        let projects = ProjectSet::read(directory)?;
        let runtime = self.runtime;
        let manifest = projects
            .state(&runtime.version, None)
            .and_then(|state| state.require_current())
            .context("precompile requires a current Manifest, run `rgv sync` first")?;
        let lock = manifest
            .validate(&runtime.version, &runtime.stdlibs)
            .context("invalid Manifest, run `rgv sync` first")?;
        let workspace = matches!(selection, Selection::Workspace);
        let mut members = projects
            .directories()
            .filter(|dir| workspace || *dir == directory)
            .map(|dir| Member::plan(dir, &projects, &manifest, &lock, &selection))
            .collect::<Result<Vec<_>>>()?;
        let required = members
            .iter()
            .flat_map(|m| m.required.iter().copied())
            .collect();
        let (depots, roots) =
            install::verify_installed(runtime, directory, &lock, &required, self.offline)?;
        let invoke = |member: &Member<'_>, check: bool| -> Result<_> {
            let roots: BTreeMap<Uuid, PathBuf> = roots
                .iter()
                .filter(|(id, _)| member.required.contains(id))
                .map(|(id, path)| (*id, path.clone()))
                .collect();
            let scope = Scope {
                project: member.project,
                manifest: &lock.manifest,
                depots: &depots,
                roots: &roots,
                targets: &member.targets,
            };
            if check {
                self.check(&scope)?;
                return Ok(None);
            }
            let status = self.run(&scope)?;
            Ok((!status.success()).then_some(status))
        };
        if workspace {
            for member in &members {
                invoke(member, true)
                    .with_context(|| format!("check {}", member.project.display()))?;
            }
        }
        let mut blocked = Vec::new();
        let mut failed = Vec::new();
        let mut unavailable = BTreeSet::new();
        let mut exit = None;
        while !members.is_empty() {
            let i = members
                .iter()
                .position(|m| {
                    !members.iter().any(|dependency| {
                        dependency
                            .id
                            .is_some_and(|d| Some(d) != m.id && m.required.contains(&d))
                    })
                })
                .context("workspace dependency cycle")?;
            let member = members.remove(i);
            let name = member.project.display().to_string();
            if !member.required.is_disjoint(&unavailable) {
                blocked.push(name);
            } else if let Some(status) = invoke(&member, false)? {
                exit.get_or_insert(status);
                failed.push(name);
            } else {
                continue;
            }
            unavailable.extend(member.id);
        }
        if let Some(status) = exit {
            let mut message = format!("precompile failed in {}", failed.join(", "));
            if !blocked.is_empty() {
                message.push_str(&format!(". Blocked: {}", blocked.join(", ")));
            }
            if self.offline {
                message.push_str(". For missing lazy Artifacts, run `rgv sync --locked --prefetch-artifact PACKAGE:NAME` first");
            }
            return Err(anyhow::Error::msg(status).context(message));
        }
        Ok(())
    }
}
