use super::{Record, pixi::Active, records};
use crate::resolver::{
    cache_root,
    environment::{
        self,
        locked::{self, LockedEnvironment, Source},
    },
    install::{self, overrides::Overrides},
    runtime::Runtime,
};
use anyhow::{Context, Result, ensure};
use gix_hash::ObjectId;
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};
use toml::Table;
use uuid::Uuid;

type Bindings = BTreeMap<ObjectId, Vec<(Option<Uuid>, String, String)>>;

pub(crate) fn plan(cli: &crate::Cli, project: &Path, names: &[String]) -> Result<String> {
    let active = Active::read(cli)?;
    let path = cli.depot_path().map_err(anyhow::Error::msg)?;
    let runtime = Runtime::for_cli(cli, project, path.as_deref())?;
    let lock = locked::read_for(project, &runtime.version)?
        .validate(&runtime.version, &runtime.stdlibs)?;
    let plan = Plan::select(&active, &lock, &runtime, names)?;
    let cache = cache_root();
    let mut roots = BTreeMap::new();
    for (&id, pkg) in &lock.packages {
        let path = match &pkg.source {
            Source::Stdlib => continue,
            Source::Local { root } => root.clone(),
            Source::Tree { tree, .. } => {
                let slug = install::slug(id, *tree);
                let path = [slug.as_str(), &slug[..4]]
                    .into_iter()
                    .flat_map(|s| {
                        runtime
                            .depots
                            .iter()
                            .map(move |d| d.join("packages").join(&pkg.name).join(s))
                    })
                    .chain(
                        cache
                            .as_ref()
                            .map(|c| c.join("trees").join(tree.to_string())),
                    )
                    .find(|p| p.symlink_metadata().is_ok())
                    .with_context(|| format!("missing source for {} {tree}", pkg.name))?;
                install::verify(&path, *tree)?;
                path
            }
        };
        roots.insert(id, path);
    }
    plan.check(project, &lock, &runtime, &roots)?;
    plan.contents()
}

pub(super) struct Plan {
    prefix: PathBuf,
    selected: BTreeMap<ObjectId, Record>,
}

impl Plan {
    pub(super) fn select(
        active: &Active,
        lock: &LockedEnvironment,
        runtime: &Runtime,
        names: &[String],
    ) -> Result<Self> {
        for var in ["LD_LIBRARY_PATH", "LD_PRELOAD", "LD_AUDIT"] {
            ensure!(
                env::var_os(var).is_none_or(|s| s.is_empty()),
                "unsafe loader setting {var}"
            );
        }
        let mut selected = BTreeMap::new();
        for name in names {
            let mut candidates = records()?.into_iter().filter(|r| {
                &r.artifact.name == name && lock.packages.contains_key(&r.wrapper.uuid)
            });
            let record = candidates
                .next()
                .with_context(|| format!("no reviewed {name} for this project"))?;
            ensure!(candidates.next().is_none(), "ambiguous Artifact {name}");
            record.check_julia(lock, runtime)?;
            active
                .verify(&record)
                .with_context(|| format!("cannot reuse {name}"))?;
            ensure!(
                selected
                    .insert(record.artifact.tree.parse()?, record)
                    .is_none(),
                "duplicate requested tree for {name}"
            );
        }
        ensure!(
            selected.len() == 1,
            "unqualified combination of requested Artifacts"
        );
        Ok(Self {
            prefix: active.prefix.clone(),
            selected,
        })
    }

    pub(super) fn contents(&self) -> Result<String> {
        let mapping: BTreeMap<_, _> = self
            .selected
            .keys()
            .map(|tree| (tree.to_string(), &self.prefix))
            .collect();
        Ok(toml::to_string(&mapping)?)
    }

    pub(super) fn check(
        &self,
        project: &Path,
        lock: &LockedEnvironment,
        runtime: &Runtime,
        roots: &BTreeMap<Uuid, PathBuf>,
    ) -> Result<()> {
        let overrides = Overrides::load(&runtime.depots)?;
        let mut bindings = Bindings::new();
        for dir in environment::workspace_dirs(project)? {
            self.check_preferences(&dir)?;
            index(&dir, None, "project", &mut bindings)?;
        }
        for (id, root) in roots {
            let pkg = &lock.packages[id];
            index(root, Some(*id), &pkg.name, &mut bindings)?;
        }
        for (&tree, record) in &self.selected {
            let id = record.wrapper.uuid;
            let name = &record.artifact.name;
            let root = roots.get(&id).context("missing JLL source")?;
            ensure!(
                !root.join("override").try_exists()?,
                "local override for {}",
                record.wrapper.name
            );
            let owners = bindings
                .get(&tree)
                .with_context(|| format!("missing {name} tree {tree}"))?;
            for (owner, package, binding) in owners {
                ensure!(
                    *owner == Some(id) && binding == name,
                    "{name} shares tree {tree} with {package} {binding}"
                );
            }
            overrides.check_reuse(id, name, tree)?;
            let target = install::Target {
                arch: "x86_64",
                os: "linux",
                libc: "glibc",
                julia_version: &runtime.version.to_string(),
                tags: &|| anyhow::bail!("unverified platform tags"),
                allow_build_scripts: false,
                selector: None,
            };
            ensure!(
                install::artifacts::read(root, target, Default::default())?
                    .iter()
                    .any(|a| a.name == *name && a.tree == tree),
                "wrong selected Artifact for {name}"
            );
        }
        Ok(())
    }

    fn check_preferences(&self, dir: &Path) -> Result<()> {
        let project = environment::project_file(dir).context("missing project")?;
        let local = ["JuliaLocalPreferences.toml", "LocalPreferences.toml"].map(|p| dir.join(p));
        let mut sources = vec![project];
        for file in local {
            if file.try_exists()? {
                sources.push(file);
                break;
            }
        }
        for (index, path) in sources.iter().enumerate() {
            let input: Table = toml::from_str(&fs::read_to_string(path)?)?;
            let table = if index == 0 {
                input.get("preferences").and_then(|v| v.as_table())
            } else {
                Some(&input)
            };
            for r in self.selected.values() {
                let Some(values) = table.and_then(|t| t.get(&r.wrapper.name)) else {
                    continue;
                };
                let values = values.as_table().context("invalid JLL preferences")?;
                for product in &r.products {
                    let key = format!("{}_path", product.name);
                    ensure!(
                        !values.contains_key(&key),
                        "conflicting {} {key} in {}",
                        r.wrapper.name,
                        path.display()
                    );
                }
            }
        }
        Ok(())
    }
}

fn index(root: &Path, id: Option<Uuid>, package: &str, trees: &mut Bindings) -> Result<()> {
    for hook in [".pkg/select_artifacts.jl", ".pkg/platform_augmentation.jl"] {
        ensure!(
            !root.join(hook).try_exists()?,
            "cannot determine aliases for {package} with {hook}"
        );
    }
    for file in ["JuliaArtifacts.toml", "Artifacts.toml"] {
        let file = root.join(file);
        if !file.try_exists()? {
            continue;
        }
        let table: Table = toml::from_str(&fs::read_to_string(&file)?)?;
        for (name, entries) in table {
            for row in entries
                .as_array()
                .map_or(std::slice::from_ref(&entries), Vec::as_slice)
            {
                let tree = row
                    .get("git-tree-sha1")
                    .and_then(|v| v.as_str())
                    .with_context(|| format!("unknown Artifact tree for {package} {name}"))?
                    .parse()?;
                trees
                    .entry(tree)
                    .or_default()
                    .push((id, package.to_owned(), name.clone()));
            }
        }
        break;
    }
    Ok(())
}
