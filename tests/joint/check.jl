using Artifacts, Libdl

order, mapped... = ARGS
@assert order in ("Zstd", "Libiconv")
@assert all(name -> name in ("Zstd", "Libiconv"), mapped)
if order == "Zstd"
    using CodecZstd, Zstd_jll
    include("../libiconv/check.jl")
else
    include("../libiconv/check.jl")
    using CodecZstd, Zstd_jll
end

function provider(name, wrapper)
    tree = artifact_hash(name, joinpath(pkgdir(wrapper), "Artifacts.toml"))
    name in mapped && return ENV["CONDA_PREFIX"]
    paths = (joinpath(depot, "artifacts", string(tree)) for depot in DEPOT_PATH)
    return first(path for path in paths if isdir(path))
end

check_encodings(provider("Libiconv", Libiconv_jll))
@assert pkgversion(CodecZstd) == v"0.8.7"
@assert pkgversion(Zstd_jll) == v"1.5.7+2"
root = provider("Zstd", Zstd_jll)
library = realpath(Libdl.dlpath(Zstd_jll.libzstd_handle))
@assert library == joinpath(root, "lib/libzstd.so.1.5.7")
println("libzstd ", library)

bytes = collect(0x00:0xff)
@assert transcode(ZstdDecompressor, transcode(ZstdCompressor, bytes)) == bytes
text = "中文😀"
encoded = encode(text, "GB18030")
for (name, cmd) in (("zstd", Zstd_jll.zstd()), ("zstdmt", Zstd_jll.zstdmt()))
    @assert first(cmd) == joinpath(root, "bin", name)
    @assert realpath(first(cmd)) == joinpath(root, "bin/zstd")
    trace = read(addenv(cmd, "LD_TRACE_LOADED_OBJECTS" => "1"), String)
    for soname in ("libzstd.so.1", "libz.so.1")
        lines = filter(s -> startswith(strip(s), soname * " => "), split(trace, '\n'))
        if soname == "libz.so.1" && !("Zstd" in mapped)
            @assert isempty(lines)
            continue
        end
        path = first(split(last(split(only(lines), " => ")), " ("))
        @assert realpath(path) == realpath(joinpath(root, "lib", soname))
    end
    compressed = read(pipeline(`$cmd -q -c`, stdin=IOBuffer(encoded)))
    @assert decode(transcode(ZstdDecompressor, compressed), "GB18030") == text
    @assert read(pipeline(`$cmd -q -dc`, stdin=IOBuffer(transcode(ZstdCompressor, bytes)))) == bytes
    println(first(cmd))
end
println(order, " first, both codecs and commands matched")
