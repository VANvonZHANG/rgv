using Pkg

VERSION == v"1.13.2" || error("expected Julia 1.13.2, got $VERSION")
registry = Pkg.Registry.RegistryInstance(only(ARGS))
env = Pkg.Types.EnvCache()
packages, deps = try
    Pkg.Operations.targeted_resolve(
        env, [registry], Pkg.Types.PackageSpec[], Pkg.PRESERVE_ALL, VERSION
    )
catch err
    err isa Pkg.Resolve.ResolverError || rethrow()
    write("conflict.txt", sprint(showerror, err))
    exit(0)
end
open("graph.tsv", "w") do io
    for pkg in sort!(packages; by=p -> p.name)
        pkg.uuid == env.project.uuid && continue
        source = Pkg.Types.is_stdlib(pkg.uuid) ? "stdlib" : something(pkg.tree_hash)
        links = join(sort!(collect(values(deps[pkg.uuid]))), ',')
        println(io, join((pkg.uuid, pkg.name, pkg.version, links, source), '\t'))
    end
end
