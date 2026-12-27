using YAML, Libdl

@assert pkgversion(YAML) == v"0.4.17"
text = "\ufeffname: 中文😀\nitems: [7, 8, 9]\n"
bytes = reinterpret(UInt8, transcode(UInt16, text))
doc = YAML.load(IOBuffer(bytes))
@assert doc == Dict("name" => "中文😀", "items" => [7, 8, 9])
wrapper = YAML.StringEncodings.Libiconv_jll
@assert pkgversion(wrapper) == v"1.18.0+0"
tree = "5acd766faaca59c3c1f3cfa67e2bf6dcf1e3e883"
root = isempty(ARGS) ? joinpath(first(DEPOT_PATH), "artifacts", tree) : ENV["CONDA_PREFIX"]
for (handle, file) in ((wrapper.libiconv_handle, "libiconv.so.2.7.0"),
                       (wrapper.libcharset_handle, "libcharset.so.1.0.0"))
    @assert realpath(Libdl.dlpath(handle)) == joinpath(root, "lib", file)
end
println("verified UTF-16 YAML and both handles")
