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
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};
use toml::Table;
use uuid::Uuid;

// Manifest SHA-256 and the reviewed record digests in Artifact tree order.
const COMBINATIONS: &[(&str, &[&str])] = &[(
    "bfdbd5a343ca9a1f1cb1ca1802e6ce81f24e741eca03558a40bc181ca61a5ed2",
    &[
        "59d07bc336cf57be59aae062471371e12dec68ecff201dc2f4543cdb9c48ccf2",
        "2f2043529d54d2db97de83f231e6b7347df750919267e57b9c907c07a2cead23",
    ],
)];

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
    plan.check(project, &lock, &runtime.depots, &roots)?;
    plan.contents()
}

pub(super) struct Plan {
    prefix: PathBuf,
    julia: String,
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
        if selected.len() != 1 {
            let manifest = format!("{:x}", Sha256::digest(fs::read(&lock.manifest)?));
            ensure!(
                COMBINATIONS.iter().any(|(digest, approvals)| {
                    *digest == manifest
                        && selected
                            .values()
                            .map(|r| r.approval.as_str())
                            .eq(approvals.iter().copied())
                }),
                "unqualified combination of requested Artifacts for Manifest {manifest}. Choose a single reviewed provider or restore natively"
            );
        }
        Ok(Self {
            prefix: active.prefix.clone(),
            julia: runtime.version.to_string(),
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
        depots: &[PathBuf],
        roots: &BTreeMap<Uuid, PathBuf>,
    ) -> Result<()> {
        let overrides = Overrides::load(depots)?;
        let mut bindings = Bindings::new();
        for dir in environment::workspace_dirs(project)? {
            self.check_preferences(&dir)?;
            index(&dir, None, "project", &mut bindings)?;
        }
        for (id, root) in roots {
            let pkg = &lock.packages[id];
            ensure!(
                !root.join("deps/build.jl").try_exists()?,
                "{} requires a native build",
                pkg.name
            );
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
                julia_version: &self.julia,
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
        let config: Table = toml::from_str(&fs::read_to_string(&project)?)?;
        let check = |path: &Path, prefs: &Table| -> Result<()> {
            for (name, values) in prefs {
                for record in self.selected.values() {
                    if !record.preference_name(&config, name) {
                        continue;
                    }
                    let values = values.as_table().context("invalid JLL preferences")?;
                    for product in &record.products {
                        let key = format!("{}_path", product.name);
                        ensure!(
                            !values.contains_key(&key),
                            "conflicting {name} {key} in {}",
                            path.display()
                        );
                    }
                }
            }
            Ok(())
        };
        if let Some(exported) = config.get("preferences") {
            check(
                &project,
                exported.as_table().context("invalid project preferences")?,
            )?;
        }
        for name in ["JuliaLocalPreferences.toml", "LocalPreferences.toml"] {
            let path = dir.join(name);
            if path.try_exists()? {
                check(&path, &toml::from_str(&fs::read_to_string(&path)?)?)?;
                break;
            }
        }
        Ok(())
    }
}

impl Record {
    fn preference_name(&self, project: &Table, name: &str) -> bool {
        let matches = |value: &toml::Value| {
            value.as_str().and_then(|id| id.parse().ok()) == Some(self.wrapper.uuid)
        };
        name == self.wrapper.name
            || (project.get("name").and_then(|v| v.as_str()) == Some(name)
                && project.get("uuid").is_some_and(matches))
            || ["deps", "weakdeps", "extras"].iter().any(|section| {
                project
                    .get(*section)
                    .and_then(|table| table.get(name))
                    .is_some_and(matches)
            })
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

#[derive(PartialEq)]
pub(in crate::resolver) enum Use {
    Restore,
    Existing,
}

pub(in crate::resolver) fn revalidate(
    cli: &crate::Cli,
    project: &Path,
    runtime: &mut Runtime,
    names: &[String],
) -> Result<()> {
    let lock = locked::read_for(project, &runtime.version)?
        .validate(&runtime.version, &runtime.stdlibs)?;
    let mapping = Mapping::attach(cli, project, &lock, runtime, names, Use::Existing)?;
    let path = mapping.depot.join("artifacts/Overrides.toml");
    ensure!(
        path.canonicalize().is_ok_and(|p| p == path)
            && path.is_file()
            && fs::read(&path)? == mapping.plan.contents()?.as_bytes(),
        "missing or changed private mapping at {}. Repeat the locked restore with the same --reuse choices",
        path.display()
    );
    let required = lock.packages.keys().copied().collect();
    let (depots, roots) = install::verify_installed(runtime, project, &lock, &required, true)?;
    ensure!(
        depots == runtime.depots,
        "unexpected build depot in reuse plan"
    );
    mapping.plan.check(project, &lock, &depots[1..], &roots)?;
    let [major, minor, _] = runtime.version.core;
    let compiled = format!("compiled/v{major}.{minor}");
    for depot in &mut runtime.depots[1..] {
        for package in lock.packages.values() {
            if !matches!(package.source, Source::Stdlib)
                && depot.join(&compiled).join(&package.name).try_exists()?
            {
                *depot = mapping.objects_only(depot)?;
                break;
            }
        }
    }
    Ok(())
}

pub(in crate::resolver) struct Mapping {
    plan: Plan,
    project: PathBuf,
    depot: PathBuf,
}

impl Mapping {
    pub(in crate::resolver) fn attach(
        cli: &crate::Cli,
        project: &Path,
        lock: &LockedEnvironment,
        runtime: &mut Runtime,
        names: &[String],
        mode: Use,
    ) -> Result<Self> {
        use std::os::unix::fs::DirBuilderExt;
        let active = Active::read(cli)?;
        let plan = Plan::select(&active, lock, runtime, names)?;
        ensure!(
            !project.starts_with(&active.prefix),
            "cannot write a project depot inside the Pixi prefix"
        );
        let mut key = Sha256::new();
        key.update(b"isolated-compiled-v1");
        key.update(project.as_os_str().as_encoded_bytes());
        key.update([0]);
        key.update(Sha256::digest(fs::read(&lock.manifest)?));
        key.update(plan.contents()?);
        for record in plan.selected.values() {
            key.update(&record.approval);
        }
        let id = format!("{:x}", key.finalize());
        let mut depot = project.to_owned();
        for name in [".rgv", "reuse", &id] {
            depot.push(name);
            if mode == Use::Existing {
                ensure!(
                    depot.symlink_metadata().is_ok_and(|m| m.is_dir()),
                    "missing private mapping in {}. Repeat the locked restore with --reuse",
                    depot.display()
                );
            } else if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&depot) {
                ensure!(
                    e.kind() == std::io::ErrorKind::AlreadyExists
                        && depot.symlink_metadata()?.is_dir(),
                    "unsafe private depot {}: {e}",
                    depot.display()
                );
            }
        }
        ensure!(
            !runtime
                .depots
                .iter()
                .any(|d| d.canonicalize().is_ok_and(|d| d == depot)),
            "private depot already in Julia depot path"
        );
        runtime.depots.insert(0, depot.clone());
        Ok(Self {
            plan,
            project: project.to_owned(),
            depot,
        })
    }

    // A lower compiled JLL may have captured a wrapper-local override at compile time.
    fn objects_only(&self, depot: &Path) -> Result<PathBuf> {
        use sha2::{Digest, Sha256};
        use std::os::unix::fs::symlink;
        let source = std::path::absolute(depot)?;
        let key = Sha256::digest(source.as_os_str().as_encoded_bytes());
        let view = self.depot.join(format!("objects-{key:x}"));
        fs::create_dir_all(&view)?;
        ensure!(
            view.symlink_metadata()?.is_dir() && !view.join("compiled").try_exists()?,
            "unexpected compiled cache or linked object depot at {}",
            view.display()
        );
        for name in ["packages", "artifacts"] {
            let target = source.join(name);
            let path = view.join(name);
            if let Err(error) = symlink(&target, &path) {
                ensure!(
                    error.kind() == std::io::ErrorKind::AlreadyExists
                        && fs::read_link(&path)? == target,
                    "conflicting object link at {}: {error}",
                    path.display()
                );
            }
        }
        Ok(view)
    }

    pub(in crate::resolver) fn provider(&self, tree: ObjectId) -> Option<&Path> {
        self.plan
            .selected
            .contains_key(&tree)
            .then_some(&self.plan.prefix)
    }

    pub(in crate::resolver) fn publish(
        &self,
        lock: &LockedEnvironment,
        depots: &[PathBuf],
        roots: &BTreeMap<Uuid, PathBuf>,
    ) -> Result<()> {
        use std::io::Write;
        ensure!(
            depots.first() == Some(&self.depot),
            "private depot must be first"
        );
        self.plan.check(&self.project, lock, &depots[1..], roots)?;
        let contents = self.plan.contents()?;
        let dir = self.depot.join("artifacts");
        fs::create_dir_all(&dir)?;
        ensure!(
            dir.canonicalize()? == dir,
            "linked private artifacts directory"
        );
        let path = dir.join("Overrides.toml");
        for depot in &depots[1..] {
            ensure!(
                !depot
                    .join("artifacts")
                    .canonicalize()
                    .is_ok_and(|other| other == dir),
                "private override also visible in {}",
                depot.display()
            );
        }
        let mut stage = tempfile::NamedTempFile::new_in(&dir)?;
        stage.write_all(contents.as_bytes())?;
        stage.as_file().sync_all()?;
        if let Err(e) = fs::hard_link(stage.path(), &path) {
            ensure!(
                e.kind() == std::io::ErrorKind::AlreadyExists
                    && path.symlink_metadata()?.is_file()
                    && fs::read(&path)? == contents.as_bytes(),
                "conflicting or unavailable private mapping {}: {e}",
                path.display()
            );
        }
        Ok(())
    }
}
