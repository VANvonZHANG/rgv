function check_runtime(version, project, depots)
    if VERSION.major != 1 || VERSION.minor ∉ (12, 13) || string(VERSION) != version ||
            !isdefined(Base, :Precompilation) ||
            !isdefined(Base.Precompilation, :precompilepkgs) ||
            !hasmethod(Base.Precompilation.precompilepkgs, Tuple{Vector{Base.PkgId}},
                       (:strict, :timing, :internal_call))
        error("Julia $VERSION (expected $version) has no supported batch precompile interface. Select Julia 1.12.x or 1.13.x with --julia")
    end
    jobs = tryparse(Int, get(ENV, "JULIA_NUM_PRECOMPILE_TASKS", "1"))
    jobs !== nothing && jobs > 0 || error("JULIA_NUM_PRECOMPILE_TASKS must be a positive integer")
    Base.active_project() == project || error("Julia selected $(Base.active_project()), expected $project")
    LOAD_PATH == ["@", "@stdlib"] || error("unexpected Julia load path $LOAD_PATH")
    join(DEPOT_PATH, ':') == depots || error("Julia selected depots $DEPOT_PATH, expected $depots")
end

function opts_out(source, name)
    open(source) do io
        line = strip(readline(io))
        if line == "module $name"
            line = strip(readline(io))
        end
        return line == "__precompile__(false)"
    end
end

function check_packages(project, manifest, args, report)
    actual = Base.project_file_manifest_path(project)
    actual == normpath(manifest) || error("Julia selected Manifest $actual, expected $manifest")
    names = Base.Precompilation.ExplicitEnv().names
    for _ in 1:parse(Int, popfirst!(args))
        id = Base.UUID(popfirst!(args))
        root = popfirst!(args)
        name = names[id]
        source = Base.locate_package(Base.PkgId(id, name))
        source !== nothing && isfile(source) && startswith(realpath(source), joinpath(realpath(root), "")) ||
            error("$name ($id) resolved to $source outside $root. Run rgv sync")
        if report && opts_out(source, name)
            println(stderr, "Skipping $name because it declares __precompile__(false)")
        end
    end
    targets = Base.PkgId[]
    while !isempty(args)
        id = Base.UUID(popfirst!(args))
        name = popfirst!(args)
        get(names, id, nothing) == name || error("Julia cannot identify $name ($id) in $project")
        push!(targets, Base.PkgId(id, name))
    end
    return targets
end

action = pop!(ARGS)
version, project, depots = splice!(ARGS, 1:3)
check_runtime(version, project, depots)
if action != "probe"
    targets = check_packages(project, popfirst!(ARGS), ARGS, action == "run")
    if action == "run" && (isempty(targets) || !all(Base.in_sysimage, targets))
        Base.Precompilation.precompilepkgs(targets; strict=true, timing=true, internal_call=false)
    end
end
println("rgv-precompile-complete")
