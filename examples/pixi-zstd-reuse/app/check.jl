using Artifacts, CodecZstd, Libdl, Zstd_jll

@assert VERSION == v"1.12.7"
@assert Base.active_project() == joinpath(@__DIR__, "Project.toml")
@assert pkgversion(CodecZstd) == v"0.8.7"
@assert pkgversion(Zstd_jll) == v"1.5.7+2"
@assert realpath(Sys.BINDIR) == joinpath(ENV["CONDA_PREFIX"], "bin")
tree = artifact_hash("Zstd", joinpath(pkgdir(Zstd_jll), "Artifacts.toml"))
@assert string(tree) == "46f066e0d9925de14f970beba5788ffad21e4adc"
origin = ARGS[1]
@assert origin in ("native", "pixi", "control")
root = origin == "native" ? joinpath(first(DEPOT_PATH), "artifacts", string(tree)) : ENV["CONDA_PREFIX"]
expected = origin == "control" ? "1.6.0" : "1.5.7"
handle = Zstd_jll.libzstd_handle
library = realpath(Libdl.dlpath(handle))
version = ccall(Libdl.dlsym(handle, :ZSTD_versionNumber), Cuint, ())
@assert library == joinpath(root, "lib", "libzstd.so.$expected")
@assert version == (origin == "control" ? 10600 : 10507)
println("Zstd ", version, " at ", library)

bytes = collect(0x00:0xff)
@assert transcode(ZstdDecompressor, transcode(ZstdCompressor, bytes)) == bytes
for (name, cmd) in (("zstd", Zstd_jll.zstd()), ("zstdmt", Zstd_jll.zstdmt()))
    @assert first(cmd) == joinpath(root, "bin", name)
    @assert realpath(first(cmd)) == joinpath(root, "bin", "zstd")
    @assert occursin("v$expected,", read(`$cmd --version`, String))
    compressed = read(pipeline(`$cmd -q -c`, stdin=IOBuffer(bytes)))
    @assert read(pipeline(`$cmd -q -dc`, stdin=IOBuffer(compressed))) == bytes
    println(first(cmd), " ", expected)
end
println("CodecZstd, zstd and zstdmt matched all 256 bytes")
if length(ARGS) == 2
    symbols = readlines(ARGS[2])
    absent = filter(name -> Libdl.dlsym_e(handle, name) == C_NULL, symbols)
    println("Missing exports from ", length(symbols), " native symbols: ", absent)
    @assert absent == (origin == "control" ? ["ZSTD_copyCCtx", "ZSTD_copyDCtx"] : String[])
end
