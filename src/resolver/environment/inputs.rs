use super::{locked::workspace, project_metadata, sources::Declaration, workspace_root};
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub(in crate::resolver) enum SourceChange {
    Add(PathBuf),
    Remove(String),
}

pub(in crate::resolver) fn project_dirs(
    dir: &Path,
    change: Option<&SourceChange>,
) -> io::Result<BTreeSet<PathBuf>> {
    let mut pending = workspace::collect(workspace_root(dir)?)?;
    match change {
        Some(SourceChange::Add(path)) => {
            pending.insert(path.clone(), project_metadata(path)?);
        }
        Some(SourceChange::Remove(name)) => {
            let project = pending
                .get_mut(dir)
                .ok_or_else(|| io::Error::other("project left workspace"))?;
            if !project.extras.contains_key(name) {
                project.sources.remove(name);
            }
        }
        None => {}
    }
    let mut dirs = BTreeSet::new();
    while let Some((dir, project)) = pending.pop_first() {
        dirs.insert(dir.clone());
        for (name, _, source) in project.declarations(&dir)? {
            if project.deps.contains_key(name)
                && let Declaration::Path { path } = source
                && !dirs.contains(&path)
                && !pending.contains_key(&path)
            {
                let local = project_metadata(&path)?;
                pending.insert(path, local);
            }
        }
    }
    Ok(dirs)
}
