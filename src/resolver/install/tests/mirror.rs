use super::{Server, TARGET};
use crate::resolver::{
    environment::locked,
    install::{Target, artifacts, restore},
    runtime::Runtime,
};
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::{env, fs, process::Command};

#[test]
#[ignore = "requires Julia 1.12.7 and RGV_ZSTD_MIRROR prepared by zstd-smoke/prepare.sh"]
fn restore_zstd_project() -> Result<()> {
    let mirror = PathBuf::from(env::var("RGV_ZSTD_MIRROR")?);
    let julia = env::var_os("RGV_JULIA").unwrap_or_else(|| "julia".into());
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let project = root.join("project");
    fs::create_dir(&project)?;
    let inputs = ["Project.toml", "Manifest.toml", "smoke.jl"];
    for file in inputs {
        fs::copy(Path::new("zstd-smoke").join(file), project.join(file))?;
    }
    let runtime = Runtime::read(&project, &julia, None, None)?;
    assert_eq!(runtime.version.to_string(), "1.12.7");
    let lock = locked::read(&project)?.validate(&runtime.version, &runtime.stdlibs)?;
    let server = Server::with_failure(
        move |path| fs::read(mirror.join(path.strip_prefix('/')?)).ok(),
        b"HTTP/1.1 500 Missing fixture\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    );
    let cache_dir = tempfile::tempdir_in("/dev/shm").or_else(|_| tempfile::tempdir())?;
    let cache = cache_dir.path().join("cache");
    let shared = root.join("shared");
    let target = Target {
        arch: env::consts::ARCH,
        ..TARGET
    };
    let installed = restore(
        &lock,
        std::slice::from_ref(&shared),
        &cache,
        &server.url,
        false,
        target,
        Default::default(),
    )?;
    let artifact = fs::read_to_string(format!("zstd-smoke/{}-linux-gnu.sha256", target.arch))?;
    let mut expected: Vec<_> = include_str!("../../../../zstd-smoke/objects.sha256")
        .lines()
        .chain(artifact.lines())
        .filter_map(|line| line.split_once("  "))
        .filter(|(_, key)| key.starts_with("package/") || key.starts_with("artifact/"))
        .map(|(_, key)| format!("/{key}"))
        .collect();
    expected.sort();
    let mut requests = server.requests();
    requests.sort();
    assert_eq!(requests, expected);
    assert_eq!(installed.roots.len(), 3);
    let wrapper = shared.join("packages/Zstd_jll/YX1LN");
    let glibc = artifacts::read(&wrapper, target, Default::default())?;
    assert_eq!(glibc.len(), 1);
    let musl = artifacts::read(
        &wrapper,
        Target {
            libc: "musl",
            ..target
        },
        Default::default(),
    )?;
    assert_eq!(musl.len(), 1);
    assert_eq!(musl[0].name, "Zstd");
    let unmatched = Target {
        arch: "s390x",
        ..target
    };
    assert!(artifacts::read(&wrapper, unmatched, Default::default()).is_err());

    let relocated = root.join("second-project");
    fs::create_dir(&relocated)?;
    for file in inputs {
        fs::copy(project.join(file), relocated.join(file))?;
    }
    let second = locked::read(&relocated)?.validate(&runtime.version, &runtime.stdlibs)?;
    let fresh = root.join("fresh");
    let unused = root.join("unused-cache");
    let depots = [fresh.clone(), shared.clone()];
    let chmod = |mode| {
        Command::new("chmod")
            .args(["-R", mode])
            .arg(&shared)
            .status()
    };
    assert!(chmod("a-w")?.success());
    let reused = restore(
        &second,
        &depots,
        &unused,
        &server.url,
        false,
        target,
        Default::default(),
    );
    assert!(chmod("u+w")?.success());
    assert_eq!(reused?, installed);
    assert!(!fresh.exists() && !unused.exists());

    fs::remove_dir_all(cache.join("downloads"))?;
    let offline = restore(
        &second,
        std::slice::from_ref(&fresh),
        &cache,
        &server.url,
        true,
        target,
        Default::default(),
    )?;
    assert_eq!(offline.roots.len(), 3);
    assert_eq!(server.requests().len(), expected.len());
    fs::remove_dir_all(cache)?;

    for (project, depot) in [(project, shared), (relocated, fresh)] {
        let status = Command::new(&runtime.binary)
            .current_dir(&project)
            .env("JULIA_DEPOT_PATH", env::join_paths([depot.as_path(), Path::new("")])?)
            .env("JULIA_LOAD_PATH", "@:@stdlib")
            .args(["--startup-file=no", "--compiled-modules=existing", "--project=.", "-e", r#"
                include("smoke.jl")
                using Artifacts, Base.BinaryPlatforms, TOML, Pkg
                zstd_hash(arch, libc) = artifact_hash("Zstd", bindings; platform=Platform(arch, "linux"; libc))
                @assert string(tree) == ARGS[1]
                @assert string(zstd_hash(string(Sys.ARCH), "musl")) == ARGS[2]
                @assert isnothing(zstd_hash("s390x", "glibc"))
                @assert bytes2hex(Pkg.GitTools.tree_hash(artifact_dir)) == basename(artifact_dir)
                for (name, group) in TOML.parsefile("Manifest.toml")["deps"]
                    pkg = only(group)
                    haskey(pkg, "git-tree-sha1") || continue
                    uuid = Base.UUID(pkg["uuid"])
                    hash = pkg["git-tree-sha1"]
                    slug = Base.version_slug(uuid, Base.SHA1(hash))
                    path = joinpath(first(DEPOT_PATH), "packages", name, slug)
                    @assert Base.locate_package(Base.PkgId(uuid, name)) == joinpath(path, "src", name * ".jl")
                    @assert bytes2hex(Pkg.GitTools.tree_hash(path)) == hash
                    @assert !ispath(joinpath(path, "conda-meta"))
                end
            "#]).args([glibc[0].tree.to_string(), musl[0].tree.to_string()]).status()?;
        assert!(status.success());
        for file in inputs {
            assert_eq!(
                fs::read(project.join(file))?,
                fs::read(Path::new("zstd-smoke").join(file))?
            );
        }
    }
    Ok(())
}
