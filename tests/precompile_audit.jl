# Julia workers compile with Main closed. Use existing functions as callbacks.
let io = open(joinpath(ENV["RGV_AUDIT_LOG"], string(getpid())), "w")
    println(io, "start ", keys(Base.loaded_modules))
    push!(Base.package_callbacks, Base.Fix1(println, io))
    atexit(Base.Fix1(println, io) ∘ Base.Fix1(string, "exit ") ∘ Returns(keys(Base.loaded_modules)))
end

# Base.julia_cmd() must pass through the same test launcher in compile workers.
Sys.BINDIR = ENV["RGV_AUDIT_BIN"]
