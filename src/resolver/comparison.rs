use super::*;
use std::fs;
use std::io::Write;

#[test]
#[ignore = "run through tests/solvers.py with a local Julia runtime and registry"]
fn export_graph() -> anyhow::Result<()> {
    let start = Instant::now();
    let project = Path::new("project");
    let runtime = runtime::Runtime::read(project, OsStr::new("runtime/bin/julia"), None, None)?;
    assert_eq!(runtime.version.to_string(), "1.13.2");
    let snapshot = PathBuf::from(env::var("RGV_TEST_REGISTRY")?);
    let registry = Registry::open(
        RegistrySource::Snapshot(&snapshot),
        false,
        false,
        runtime.stdlibs,
        runtime.version.to_string(),
        &mut Default::default(),
    )?;
    let add = env::var("RGV_TEST_ADD").ok();
    let update = env::var("RGV_TEST_UPDATE").ok();
    let task = environment::load(
        project,
        &runtime.version,
        registry,
        add.as_deref(),
        update.as_deref(),
    );
    let benchmark = env::var_os("RGV_TEST_BENCHMARK").is_some();
    if !benchmark && env::var("RGV_TEST_SOLVER")? == "resolvo" {
        let preview = task
            .map_err(resolvo::SolveError::Metadata)
            .and_then(|task| task.preview_resolvo());
        match preview {
            Ok(Preview { graph, report }) => {
                fs::write("preview.txt", report)?;
                write_graph(&graph, "")?;
            }
            Err(resolvo::SolveError::Conflict(message)) => fs::write("conflict.txt", message)?,
            Err(resolvo::SolveError::Metadata(error)) => {
                fs::write("metadata.txt", error.to_string())?
            }
        }
        return Ok(());
    }
    let task = task?;
    let setup = ms(start.elapsed());
    if !benchmark {
        return solve(&task, "");
    }
    let mut timing = fs::File::create("timing.tsv")?;
    let mut previous = 0;
    for (prefix, setup) in [("", setup), ("warm-", 0.0)] {
        let start = Instant::now();
        solve(&task, prefix)?;
        let elapsed = ms(start.elapsed());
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
    let graph = match env::var("RGV_TEST_SOLVER")?.as_str() {
        "pubgrub" => match task.solve_pubgrub(false, &mut Profile::default()) {
            Err(message) if message.starts_with("no compatible dependency resolution\n") => {
                Err(message)
            }
            other => Ok(other.map_err(anyhow::Error::msg)?),
        },
        "resolvo" => match task.solve_resolvo() {
            Ok(graph) => Ok(graph),
            Err(resolvo::SolveError::Conflict(message)) => Err(message),
            Err(error) => anyhow::bail!("{error}"),
        },
        other => anyhow::bail!("unknown solver {other}"),
    };
    let graph = match graph {
        Ok(graph) => graph,
        Err(message) => {
            fs::write(format!("{prefix}conflict.txt"), message)?;
            return Ok(());
        }
    };

    write_graph(&graph, prefix)
}

fn write_graph(graph: &SolveGraph, prefix: &str) -> anyhow::Result<()> {
    let mut out = fs::File::create(format!("{prefix}graph.tsv"))?;
    for (uuid, package) in &graph.packages {
        let source = match &package.source {
            Source::Registered { tree } => tree.as_str(),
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
