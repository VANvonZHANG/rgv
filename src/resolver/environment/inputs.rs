use super::{locked::workspace, project_metadata, sources::Declaration, workspace_root};
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

pub(in crate::resolver) fn project_dirs(
    dir: &Path,
    additional: Option<&Path>,
) -> io::Result<BTreeSet<PathBuf>> {
    let mut pending = workspace::collect(workspace_root(dir)?)?;
    if let Some(path) = additional {
        pending.insert(path.to_owned(), project_metadata(path)?);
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
