use super::{Record, component, pixi::Active, records};
use crate::resolver::{
    cache_root,
    environment::locked::{self, LockedEnvironment, Origin, Source},
    install,
    runtime::Runtime,
};
use anyhow::{Context, Result, bail, ensure};
use gix_hash::ObjectId;
use regex::Regex;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};
use uuid::Uuid;

impl Record {
    pub(super) fn check_julia(&self, lock: &LockedEnvironment, runtime: &Runtime) -> Result<()> {
        ensure!(
            self.packages
                .iter()
                .any(|p| p.name == "julia" && p.version == runtime.version.to_string()),
            "unreviewed Julia {}",
            runtime.version
        );
        for expected in std::iter::once(&self.wrapper)
            .chain(&self.support)
            .chain(&self.consumers)
        {
            let pkg = lock
                .packages
                .get(&expected.uuid)
                .with_context(|| format!("missing reviewed {}", expected.name))?;
            ensure!(
                pkg.name == expected.name
                    && matches!(
                        &pkg.source,
                        Source::Tree { version, tree, origin: Origin::Registered }
                            if version.to_string() == expected.version && tree.to_string() == expected.tree
                    ),
                "expected registered {} {} tree {}",
                expected.name,
                expected.version,
                expected.tree
            );
        }
        for (id, pkg) in &lock.packages {
            if pkg.deps.values().any(|dep| *dep == self.wrapper.uuid) {
                ensure!(
                    self.consumers.iter().any(|c| c.uuid == *id),
                    "unreviewed consumer {}",
                    pkg.name
                );
            }
        }
        Ok(())
    }
}

pub(crate) fn inspect(cli: &crate::Cli, project: &Path, cache: Option<&Path>) -> Result<()> {
    let active = Active::read(cli)?;
    let depots = cli.depot_path().map_err(anyhow::Error::msg)?;
    let runtime = Runtime::for_cli(cli, project, depots.as_deref())?;
    let lock = locked::read_for(project, &runtime.version)?
        .validate(&runtime.version, &runtime.stdlibs)?;
    let cache = cache.map(PathBuf::from).or_else(cache_root);
    let records = records()?;
    println!(
        "{} | Pixi {} at {}",
        lock.manifest.display(),
        active.name,
        active.prefix.display()
    );
    let mut saved = BTreeSet::new();
    for (&id, pkg) in &lock.packages {
        let Some(base) = pkg.name.strip_suffix("_jll") else {
            continue;
        };
        print!("\n{} ({id}) ", pkg.name);
        let tree = match &pkg.source {
            Source::Stdlib => {
                println!("bundled with Julia {}", runtime.version);
                continue;
            }
            Source::Local { .. } => {
                println!("unknown: local wrapper");
                continue;
            }
            Source::Tree { version, tree, .. } => {
                print!("{version} {tree} ");
                *tree
            }
        };
        if let Some(record) = records
            .iter()
            .find(|r| r.wrapper.uuid == id && r.wrapper.tree == tree.to_string())
        {
            let artifact = &record.artifact;
            print!(
                "\n  Artifact {} {}\n  Evidence {}\n  Products ",
                artifact.name, artifact.tree, record.evidence.source
            );
            for product in &record.products {
                print!("{}={} ", product.name, product.path);
            }
            print!("\n  Required builds ");
            for provider in &record.packages {
                print!("{} {} {} ", provider.name, provider.version, provider.build);
            }
            let verified = record
                .check_julia(&lock, &runtime)
                .and_then(|()| active.verify(record));
            if let Err(err) = verified {
                let status = if record
                    .products
                    .iter()
                    .any(|p| !active.prefix.join(&p.path).is_file())
                {
                    "missing product"
                } else {
                    "conflict"
                };
                println!("\n  {status}: {err:#}");
                continue;
            }
            let key = artifact.tree.parse()?;
            let available = runtime
                .depots
                .iter()
                .map(|d| d.join("artifacts").join(&artifact.tree))
                .chain(cache.iter().map(|c| c.join("trees").join(&artifact.tree)))
                .find(|path| path.symlink_metadata().is_ok());
            if let Some(path) = available {
                match install::verify(&path, key) {
                    Ok(_) => println!("\n  verified, native tree already available"),
                    Err(err) => println!("\n  conflict: {err:#}"),
                }
            } else {
                println!("\n  verified");
                saved.insert(key);
            }
        } else {
            match discover(
                &active,
                &runtime,
                cache.as_deref(),
                id,
                &pkg.name,
                tree,
                base,
            ) {
                Ok(reason) => println!("| {reason}"),
                Err(err) => println!("| unknown: {err:#}"),
            }
        }
    }
    let bytes = if saved.is_empty() {
        ""
    } else {
        " (bytes unknown)"
    };
    let noun = if saved.len() == 1 { "tree" } else { "trees" };
    println!(
        "\nPotential downloads avoided: {} unique {noun}{bytes}",
        saved.len()
    );
    Ok(())
}

fn discover(
    active: &Active,
    runtime: &Runtime,
    cache: Option<&Path>,
    id: Uuid,
    name: &str,
    tree: ObjectId,
    base: &str,
) -> Result<String> {
    let slug = install::slug(id, tree);
    let path = [slug.as_str(), &slug[..4]]
        .into_iter()
        .flat_map(|s| {
            runtime
                .depots
                .iter()
                .map(move |d| d.join("packages").join(name).join(s))
        })
        .chain(cache.map(|c| c.join("trees").join(tree.to_string())))
        .find(|p| p.symlink_metadata().is_ok())
        .context("wrapper source unavailable locally")?;
    install::verify(&path, tree)?;
    let target = install::Target {
        arch: "x86_64",
        os: "linux",
        libc: "glibc",
        julia_version: &runtime.version.to_string(),
        tags: &|| bail!("requires a Julia platform query"),
        allow_build_scripts: false,
        selector: None,
    };
    let bindings = install::artifacts::read(&path, target, BTreeSet::new())?;
    let [artifact] = bindings.as_slice() else {
        bail!("no single eager Artifact")
    };
    print!("Artifact {} {} ", artifact.name, artifact.tree);
    let wrapper = fs::read_to_string(path.join("src/wrappers/x86_64-linux-gnu.jl"))?;
    let pattern = Regex::new(r#"@init_(?:library|executable|file)_product\(\s*\w+,\s*"([^"]+)""#)?;
    let mut missing = Vec::new();
    let mut products = Vec::new();
    for capture in pattern.captures_iter(&wrapper) {
        let product = capture[1].to_string();
        ensure!(product.split('/').all(component), "invalid product path");
        if !active.prefix.join(&product).is_file() {
            missing.push(product.clone());
        }
        products.push(product);
    }
    ensure!(!products.is_empty(), "no static product declarations");
    let hint = base.to_ascii_lowercase();
    let lib = format!("lib{hint}");
    let candidate = active.candidate(&hint).or_else(|| active.candidate(&lib));
    if let Some(pkg) = candidate {
        print!(
            "name hint {} {} {} ",
            pkg.name.as_normalized(),
            pkg.version,
            pkg.build
        );
    }
    print!("products {} ", products.join(", "));
    if !missing.is_empty() {
        return Ok(format!("missing products: {}", missing.join(", ")));
    }
    ensure!(candidate.is_some(), "no matching Conda package");
    Ok("unreviewed candidate, no bundled evidence".into())
}
