use super::*;
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::time::Instant;

#[test]
#[ignore = "run through tests/solvers.py with a local Julia runtime and registry"]
fn export_graph() -> anyhow::Result<()> {
    let start = Instant::now();
    let project = Path::new("project");
    let runtime = runtime::Runtime::read(project, OsStr::new("runtime/bin/julia"), None, None)?;
    assert_eq!(runtime.version.to_string(), "1.13.2");
    let snapshot = PathBuf::from(env::var("RGV_TEST_REGISTRY")?);
    let registry = Registry::local(&snapshot, runtime.stdlibs, &runtime.version)?;
    let task = environment::load(project, &runtime.version, registry, None)?;
    let benchmark = env::var_os("RGV_TEST_BENCHMARK").is_some();
    let setup = start.elapsed().as_secs_f64() * 1000.0;
    if !benchmark {
        return solve(&task, "");
    }
    let mut timing = fs::File::create("timing.tsv")?;
    let mut previous = 0;
    for (prefix, setup) in [("", setup), ("warm-", 0.0)] {
        let start = Instant::now();
        solve(&task, prefix)?;
        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        let loaded = task.registry.borrow().loaded_packages();
        let status = fs::read_to_string("/proc/self/status")?;
        let peak = status
            .lines()
            .find(|line| line.starts_with("VmHWM:"))
            .and_then(|line| line.split_whitespace().nth(1))
            .ok_or_else(|| anyhow::anyhow!("missing process peak RSS"))?;
        writeln!(timing, "{setup}\t{elapsed}\t{peak}\t{}", loaded - previous)?;
        previous = loaded;
    }
    Ok(())
}

fn solve(task: &SolveTask, prefix: &str) -> anyhow::Result<()> {
    let graph = match task.solve_resolvo() {
        Ok(graph) => graph,
        Err(resolvo::SolveError::Conflict(message)) => {
            fs::write(format!("{prefix}conflict.txt"), message)?;
            return Ok(());
        }
        Err(error) => anyhow::bail!("{error}"),
    };
    write_graph(&graph, prefix)
}

fn write_graph(graph: &SolveGraph, prefix: &str) -> anyhow::Result<()> {
    let mut out = fs::File::create(format!("{prefix}graph.tsv"))?;
    for (uuid, package) in &graph.packages {
        let source = match &package.source {
            Source::Registered { tree } | Source::Git { tree, .. } => tree.as_str(),
            Source::Path { path, .. } => path.as_str(),
            Source::Stdlib => "stdlib",
        };
        // Pkg reports weak links only when their targets were selected.
        let mut links = package.dependencies.required.clone();
        links.extend(
            package
                .dependencies
                .weak
                .iter()
                .filter(|id| graph.packages.contains_key(*id))
                .cloned(),
        );
        links.sort();
        writeln!(
            out,
            "{uuid}\t{}\t{}\t{}\t{source}",
            package.name,
            package.version,
            links.join(",")
        )?;
    }
    Ok(())
}
