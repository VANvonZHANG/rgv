use super::{Inputs, Registry, Release, environment, locked, publish, resolve};
use crate::resolver::{Edit, environment::Declaration};
use anyhow::{Context, Result, ensure};
use std::io::Write;
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, Item, Table, TableLike, value};
use uuid::Uuid;

pub(in crate::resolver) fn edit(
    dir: &Path,
    version: &Release,
    open_registry: impl FnOnce() -> Result<Registry>,
    edit: Edit<'_>,
    source: impl FnMut(Uuid, &str) -> Result<PathBuf>,
    install: impl FnOnce(&locked::LockedEnvironment) -> Result<()>,
) -> Result<()> {
    publish::recover_pair(dir, version)?;
    let inputs = match &edit {
        Edit::Path(path) => Inputs::with_local(dir, version, Some(path))?,
        _ => Inputs::read(dir, version)?,
    };
    let mut projects = environment::ProjectSet::read(dir)?;
    let path = environment::project_file(dir).context("missing project")?;
    let before = std::str::from_utf8(inputs.project_bytes(&path)?)?.to_owned();
    let mut document = before.parse::<DocumentMut>()?;
    let mut registry = match edit {
        Edit::Path(root) => {
            let path = environment::relative(&root, dir)?.into();
            add_source(
                &mut document,
                &projects,
                dir,
                &root,
                Declaration::Path { path },
            )?;
            open_registry()?
        }
        Edit::Git(repo) => {
            let registry = open_registry()?;
            let (root, source) = projects.prepare_git(repo, &inputs.destination, &registry)?;
            add_source(&mut document, &projects, dir, &root, source)?;
            registry
        }
        Edit::Remove(name) => {
            remove(&mut document, name)?;
            open_registry()?
        }
        Edit::Add(packages) => {
            let registry = open_registry()?;
            for spec in packages {
                let (name, compat) = spec
                    .split_once('@')
                    .map_or((spec.as_str(), None), |(n, c)| (n, Some(c)));
                let id = registry.uuid_for_name(name, projects.member_ids(name))?;
                ensure!(
                    document.get("sources").and_then(|s| s.get(name)).is_none(),
                    "{name} has an explicit source"
                );
                add(&mut document, name, id, compat)?;
            }
            registry
        }
    };
    let mut after = document.to_string();
    if before.contains("\r\n") {
        after = after.replace("\n", "\r\n");
    }
    if !before.is_empty() && !before.ends_with('\n') {
        after = after.trim_end_matches(['\r', '\n']).to_owned();
    }
    projects.replace(dir, after.as_bytes())?;
    if let Some(bytes) = inputs.original_bytes() {
        let current = locked::current_manifest(dir, version, &mut registry, bytes)?;
        if current.is_some() && after == before {
            let lock = projects
                .state(version, Some(bytes))?
                .require_current()?
                .validate(version, registry.builtins())?;
            install(&lock)?;
            return inputs.recheck(dir, version);
        }
    }
    let candidate = resolve(inputs, dir, version, &projects, registry, None, source)?
        .context("no solution for edited project")?;
    install(&candidate.lock)?;
    candidate.publish_pair(
        dir,
        version,
        &path,
        before.as_bytes(),
        after.as_bytes(),
        |_| Ok(()),
    )?;
    std::io::stdout().lock().write_all(&candidate.changes)?;
    Ok(())
}

fn table<'a>(doc: &'a mut DocumentMut, key: &str) -> Result<&'a mut dyn TableLike> {
    doc.entry(key)
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_like_mut()
        .with_context(|| format!("expected a [{key}] table"))
}

fn add_source(
    doc: &mut DocumentMut,
    projects: &environment::ProjectSet<'_>,
    dir: &Path,
    root: &Path,
    source: Declaration,
) -> Result<()> {
    let (name, id, insert) = projects.source_identity(dir, root, &source)?;
    add(doc, &name, id, None)?;
    if insert {
        let mut entry = toml_edit::InlineTable::new();
        match source {
            Declaration::Path { path } => {
                entry.insert("path", path.to_str().context("non-UTF-8 path")?.into());
            }
            Declaration::Git(repo) => {
                entry.insert("url", repo.url.into());
                if let Some(rev) = repo.rev {
                    entry.insert("rev", rev.into());
                }
                if let Some(subdir) = repo.subdir {
                    entry.insert("subdir", subdir.into());
                }
            }
        }
        table(doc, "sources")?.insert(&name, value(entry));
    }
    Ok(())
}

fn remove(doc: &mut DocumentMut, name: &str) -> Result<()> {
    table(doc, "deps")?
        .remove(name)
        .with_context(|| format!("{name} is not a direct dependency of this project"))?;
    let declared = |section: &str| doc.get(section).and_then(|t| t.get(name)).is_some();
    let weak = declared("weakdeps");
    let extra = declared("extras");
    for (section, retained) in [("targets", weak || extra), ("extensions", weak)] {
        if !retained && let Some(entries) = doc.get(section).and_then(Item::as_table_like) {
            for (key, trigger) in entries.iter() {
                let uses = trigger.as_str() == Some(name)
                    || trigger
                        .as_array()
                        .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(name)));
                ensure!(!uses, "[{section}] {key} still requires {name}");
            }
        }
    }
    for (section, retained) in [("compat", weak || extra), ("sources", extra)] {
        if !retained && let Some(entries) = doc.get_mut(section).and_then(Item::as_table_like_mut) {
            entries.remove(name);
        }
    }
    Ok(())
}

fn add(doc: &mut DocumentMut, name: &str, id: Uuid, compat: Option<&str>) -> Result<()> {
    ensure!(
        doc.get("uuid")
            .and_then(Item::as_str)
            .map(str::parse::<Uuid>)
            .transpose()?
            != Some(id),
        "cannot add {name} to itself"
    );
    ensure!(
        doc.get("weakdeps").and_then(|t| t.get(name)).is_none(),
        "{name} is a weak dependency"
    );
    for section in ["deps", "extras"] {
        if let Some(old) = doc.get(section).and_then(|t| t.get(name)) {
            let declared: Uuid = old
                .as_str()
                .context("expected a dependency UUID")?
                .parse()?;
            ensure!(declared == id, "{name} has a different UUID in [{section}]");
        }
    }
    let deps = table(doc, "deps")?;
    if !deps.contains_key(name) {
        deps.insert(name, value(id.to_string()));
    }
    if let Some(spec) = compat {
        let bounds = table(doc, "compat")?;
        if let Some(old) = bounds.get_mut(name) {
            let item = old
                .as_value_mut()
                .context("expected a Julia compatibility string")?;
            let prior = item
                .as_str()
                .context("expected a Julia compatibility string")?;
            if locked::narrow_compat(name, prior, spec)? {
                let decor = item.decor().clone();
                *item = spec.into();
                *item.decor_mut() = decor;
            }
        } else {
            bounds.insert(name, value(spec));
        }
    }
    Ok(())
}
