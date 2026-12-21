using Artifacts
using Libdl
using Zstd_jll

println("Julia ", VERSION, " at ", realpath(Sys.BINDIR))
println("Project ", Base.active_project())

# YX1LN is Julia's depot slug for the locked Zstd_jll UUID and source tree.
source_dir = joinpath(first(DEPOT_PATH), "packages", "Zstd_jll", "YX1LN")
bindings = joinpath(source_dir, "Artifacts.toml")
tree = artifact_hash("Zstd", bindings)
println("Zstd tree: ", tree)
artifact_dir = joinpath(first(DEPOT_PATH), "artifacts", string(tree))
wrapper = realpath(pathof(Zstd_jll))
library = realpath(Libdl.dlpath(Zstd_jll.libzstd_handle))
zstd = Zstd_jll.zstd()
executable = realpath(first(zstd))
println("Wrapper: ", wrapper, "\nLibrary: ", library, "\nExecutable: ", executable)
@assert wrapper == joinpath(realpath(source_dir), "src", "Zstd_jll.jl")
@assert startswith(library, realpath(artifact_dir) * "/")
@assert executable == joinpath(realpath(artifact_dir), "bin", "zstd")
@assert pkgversion(Zstd_jll) == v"1.5.7+1"
version = ccall(Libdl.dlsym(Zstd_jll.libzstd_handle, :ZSTD_versionNumber), Cuint, ())
@assert version == 10507

original = collect(typemin(UInt8):typemax(UInt8))
compressed = read(pipeline(`$zstd -q -c`, stdin=IOBuffer(original)))
restored = read(pipeline(`$zstd -q -d -c`, stdin=IOBuffer(compressed)))
@assert restored == original
println("Zstd version ", version, "; round trip matched all ", length(original), " bytes")
