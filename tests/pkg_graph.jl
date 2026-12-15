using Pkg

VERSION == v"1.13.2" || error("expected Julia 1.13.2, got $VERSION")

function preview(registry, prefix, setup, previous, measure)
    start = time_ns()
    env = Pkg.Types.EnvCache()
    ready = time_ns()
    result = try
        Pkg.Operations.targeted_resolve(
            env, [registry], Pkg.Types.PackageSpec[], Pkg.PRESERVE_ALL, VERSION
        )
    catch err
        err isa Pkg.Resolve.ResolverError || rethrow()
        err
    end
    if result isa Exception
        write(prefix * "conflict.txt", sprint(showerror, result))
    else
        packages, deps = result
        open(prefix * "graph.tsv", "w") do io
            for pkg in sort!(packages; by=p -> p.name)
                pkg.uuid == env.project.uuid && continue
                source = Pkg.Types.is_stdlib(pkg.uuid) ? "stdlib" : something(pkg.tree_hash)
                links = join(sort!(collect(values(deps[pkg.uuid]))), ',')
                println(io, join((pkg.uuid, pkg.name, pkg.version, links, source), '\t'))
            end
        end
    end
    elapsed = (time_ns() - ready) / 1e6
    measure || return 0
    loaded = count(entry -> isdefined(entry, :info), values(registry.pkgs))
    open("timing.tsv", "a") do io
        println(io, join((setup + (ready - start) / 1e6, elapsed, Sys.maxrss() ÷ 1024, loaded - previous), '\t'))
    end
    return loaded
end

function main()
    start = time_ns()
    registry = Pkg.Registry.RegistryInstance(only(ARGS))
    length(registry.pkgs)
    setup = (time_ns() - start) / 1e6
    measure = haskey(ENV, "RGV_TEST_BENCHMARK")
    loaded = preview(registry, "", setup, 0, measure)
    measure && preview(registry, "warm-", 0.0, loaded, true)
end

main()
