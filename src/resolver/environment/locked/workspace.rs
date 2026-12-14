use super::{Manifest, ProjectFile, VersionSpec};
use crate::resolver::environment::project_metadata;
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub(super) type Projects = BTreeMap<PathBuf, ProjectFile>;

pub(super) fn collect(root: &Path) -> io::Result<Projects> {
    let project = project_metadata(root)?;
    let mut projects = BTreeMap::new();
    for member in &project.workspace.projects {
        let path = root.join(member);
        let dir = path.canonicalize().map_err(|e| {
            io::Error::new(
                e.kind(),
                format!(
                    "{}: workspace member {}: {e}",
                    root.display(),
                    path.display()
                ),
            )
        })?;
        let child = project_metadata(&dir)?;
        if !child.workspace.projects.is_empty() {
            return Err(io::Error::other(format!(
                "{}: nested workspaces are unsupported",
                dir.display()
            )));
        }
        projects.insert(dir, child);
    }
    projects.insert(root.to_owned(), project);
    Ok(projects)
}

#[derive(Default)]
pub(super) struct Requirements {
    pub deps: BTreeMap<String, Uuid>,
    pub weakdeps: BTreeMap<String, Uuid>,
    pub specs: BTreeMap<String, VersionSpec>,
}

impl Requirements {
    pub fn from_projects(projects: &Projects) -> io::Result<Self> {
        let mut all = Self::default();
        for (dir, project) in projects {
            let add = |table: &mut BTreeMap<String, Uuid>, name: &String, id: Uuid| {
                if table.insert(name.clone(), id).is_some_and(|old| old != id) {
                    return Err(io::Error::other(format!(
                        "{}: conflicting workspace UUIDs for {name}",
                        dir.display()
                    )));
                }
                Ok(())
            };
            for (name, id) in &project.deps {
                add(&mut all.deps, name, *id)?;
            }
            for (name, id) in &project.weakdeps {
                add(&mut all.weakdeps, name, *id)?;
            }
            if projects.len() > 1
                && let (Some(name), Some(id)) = (&project.name, project.uuid)
            {
                add(&mut all.deps, name, id)?;
            }
            for (name, raw) in &project.compat {
                let spec = VersionSpec::parse(raw).map_err(|e| {
                    io::Error::other(format!("{}: [compat] {name}: {e}", dir.display()))
                })?;
                all.specs
                    .entry(name.clone())
                    .and_modify(|existing| existing.intersect(&spec))
                    .or_insert(spec);
            }
            for (name, source) in &project.sources {
                let member = source
                    .as_table()
                    .filter(|t| t.len() == 1)
                    .and_then(|t| t.get("path")?.as_str())
                    .and_then(|path| dir.join(path).canonicalize().ok())
                    .and_then(|path| projects.get(&path));
                if projects.len() == 1
                    || !member.is_some_and(|target| {
                        target.name.as_ref() == Some(name)
                            && target.uuid.is_some()
                            && target.uuid.as_ref() == project.deps.get(name)
                    })
                {
                    return Err(io::Error::other(format!(
                        "{}: [sources] {name} requires Pkg's resolver",
                        dir.display()
                    )));
                }
            }
        }
        Ok(all)
    }
}

pub(super) fn check_members(
    projects: &Projects,
    lock: &Manifest,
    manifest_dir: &Path,
) -> io::Result<()> {
    if projects.len() == 1 {
        return Ok(());
    }
    for (dir, project) in projects {
        let (Some(name), Some(id)) = (&project.name, project.uuid) else {
            continue;
        };
        let locked = lock
            .deps
            .get(name)
            .and_then(|group| group.iter().find(|e| e.uuid == id))
            .and_then(|entry| entry.path.as_deref())
            .and_then(|path| manifest_dir.join(path).canonicalize().ok());
        if locked.as_ref() != Some(dir) {
            return Err(io::Error::other(format!(
                "{}: workspace package {name}={id} must be locked at its project path",
                dir.display()
            )));
        }
    }
    Ok(())
}
