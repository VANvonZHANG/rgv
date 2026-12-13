using Libdl
using Zstd_jll

# YX1LN is Julia's depot slug for the locked Zstd_jll UUID and source tree.
source_dir = joinpath(first(DEPOT_PATH), "packages", "Zstd_jll", "YX1LN")
artifact_dir = joinpath(first(DEPOT_PATH), "artifacts", "4db1e58d71ac6bbb35ecc832033264c630d5d3b3")
wrapper = realpath(pathof(Zstd_jll))
library = realpath(Libdl.dlpath(Zstd_jll.libzstd_handle))
println("Wrapper: ", wrapper, "\nLibrary: ", library)
@assert wrapper == joinpath(realpath(source_dir), "src", "Zstd_jll.jl")
@assert startswith(library, realpath(artifact_dir) * "/")
@assert pkgversion(Zstd_jll) == v"1.5.7+1"
version = ccall((:ZSTD_versionNumber, Zstd_jll.libzstd), Cuint, ())
@assert version == 10507

original = collect(typemin(UInt8):typemax(UInt8))
zstd = Zstd_jll.zstd()
compressed = read(pipeline(`$zstd -q -c`, stdin=IOBuffer(original)))
restored = read(pipeline(`$zstd -q -d -c`, stdin=IOBuffer(compressed)))
@assert restored == original
println("Zstd version ", version, "; round trip matched all ", length(original), " bytes")
