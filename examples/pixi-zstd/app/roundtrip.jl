using Artifacts
using CodecZstd
using Libdl
using Zstd_jll

bindir = realpath(Sys.BINDIR)
project = Base.active_project()
depot = realpath(first(DEPOT_PATH))
codec = realpath(pathof(CodecZstd))
println("Julia ", VERSION, " at ", bindir)
println("Project ", project)
println("Task directory ", pwd())
println("CodecZstd ", pkgversion(CodecZstd), " at ", codec)
@assert bindir == realpath(joinpath(ENV["CONDA_PREFIX"], "bin"))
@assert project == joinpath(@__DIR__, "Project.toml")
@assert startswith(codec, joinpath(depot, "packages", "CodecZstd", ""))

tree = artifact_hash("Zstd", joinpath(pkgdir(Zstd_jll), "Artifacts.toml"))
handle = Zstd_jll.libzstd_handle
library = realpath(Libdl.dlpath(handle))
version = ccall(Libdl.dlsym(handle, :ZSTD_versionNumber), Cuint, ())
println("Zstd ", version, " at ", library)
@assert dirname(library) == joinpath(depot, "artifacts", string(tree), "lib")
@assert version == 10507

original = collect(0x00:0xff)
compressed = transcode(ZstdCompressor, original)
@assert transcode(ZstdDecompressor, compressed) == original
println("Round trip matched all ", length(original), " bytes")
println("ARGS = ", ARGS)
if !isempty(ARGS) && first(ARGS) == "--exit"
    exit(parse(Int, ARGS[2]))
end
