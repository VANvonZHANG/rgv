using Pkg

function preview()
    registries = [Pkg.Registry.RegistryInstance(only(ARGS))]
    env = Pkg.Types.EnvCache()
    requested = Pkg.Types.PackageSpec[]
    packages, _ = Pkg.Operations.targeted_resolve(
        env, registries, requested, Pkg.PRESERVE_ALL, VERSION
    )
    for package in sort!(packages; by=pkg -> pkg.name)
        (package.uuid == env.project.uuid || Pkg.Types.is_stdlib(package.uuid)) && continue
        println("+ ", package.name, " [", package.uuid, "] ", package.version)
    end
end

try
    preview()
catch err
    err isa Pkg.Resolve.ResolverError || rethrow()
    println(stderr, "no compatible dependency resolution")
    showerror(stderr, err)
    println(stderr)
    exit(1)
end
