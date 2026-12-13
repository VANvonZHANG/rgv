use super::environment::locked::{self, Source};
use super::runtime::Runtime;
use super::versions::Release;
use rattler::install::Installer;
use rattler_conda_types::{Channel, ChannelConfig, MatchSpec, ParseStrictness, Subdir};
use rattler_repodata_gateway::Gateway;
use rattler_solve::{SolverImpl, SolverTask, resolvo::Solver};
use rattler_virtual_packages::VirtualPackages;
use std::error::Error;
use std::fs;
use std::path::Path;
use std::process::Command;

pub fn provision(project: &Path) -> Result<(), Box<dyn Error>> {
    let inputs = locked::read(project)?;
    let version = inputs.runtime_version()?;
    if Subdir::current() != Some(Subdir::Linux64) {
        return Err("runtime provisioning currently requires Linux x86-64".into());
    }
    let root = project.join(".rgv");
    let prefix = root.join("env");
    if root.is_symlink() || prefix.is_symlink() {
        return Err("refusing to install through a symlink at .rgv or .rgv/env".into());
    }
    fs::create_dir_all(&root)?;
    let lock = fs::File::open(&root)?;
    lock.lock()?;
    eprintln!(
        "Installing Julia {version} from conda-forge into {}",
        prefix.display()
    );
    let runtime = Runtime::provision(project, &prefix, &version)?;
    let environment = inputs.validate(&runtime.version, &runtime.stdlibs)?;
    let stdlibs = environment
        .packages
        .values()
        .filter(|p| matches!(p.source, Source::Stdlib))
        .count();
    println!("Julia {} at {}", runtime.version, runtime.binary.display());
    println!(
        "{}: {} packages, {stdlibs} standard libraries",
        environment.manifest.display(),
        environment.packages.len()
    );
    Ok(())
}

impl Runtime {
    fn provision(project: &Path, prefix: &Path, version: &Release) -> Result<Self, Box<dyn Error>> {
        tokio::runtime::Runtime::new()?
            .block_on(install(prefix, version))
            .map_err(|e| {
                format!(
                    "install Julia {version} from conda-forge into {}: {e}",
                    prefix.display()
                )
            })?;
        let binary = prefix.join("bin/julia");
        let runtime = Self::read(project, binary.as_os_str(), None, None)?;
        if runtime.version != *version || !runtime.binary.starts_with(prefix) {
            return Err(format!("expected Julia {version} in {}", prefix.display()).into());
        }
        let status = Command::new(&runtime.binary)
            .args([
                "--startup-file=no",
                "-e",
                "@assert string(VERSION) == ARGS[1]; @assert 6 * 7 == 42",
            ])
            .arg(version.to_string())
            .status()?;
        if !status.success() {
            return Err(format!(
                "{} failed its runtime check ({status})",
                runtime.binary.display()
            )
            .into());
        }
        Ok(runtime)
    }
}

async fn install(prefix: &Path, version: &Release) -> Result<(), Box<dyn Error>> {
    let channel = Channel::from_str(
        "conda-forge",
        &ChannelConfig::default_with_root_dir(prefix.into()),
    )?;
    let spec = MatchSpec::from_str(&format!("julia =={version}"), ParseStrictness::Strict)?;
    let gateway = Gateway::builder()
        .with_cache_dir(rattler::default_cache_dir()?)
        .finish();
    let available = gateway
        .query([channel], [Subdir::Linux64, Subdir::NoArch], [spec.clone()])
        .recursive(true)
        .await
        .map_err(|e| format!("query conda-forge: {e}"))?;
    let mut task = SolverTask::from_iter(&available);
    task.specs = vec![spec.clone()];
    task.virtual_packages = VirtualPackages::detect(&Default::default(), None)?
        .into_generic_virtual_packages()
        .collect();
    let solution = Solver
        .solve(task)
        .map_err(|e| format!("solve for linux-64: {e}"))?;
    Installer::new()
        .with_requested_specs(vec![spec])
        .with_package_cache(gateway.package_cache().clone())
        .install(prefix, solution.records)
        .await?;
    Ok(())
}
