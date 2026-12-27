using Artifacts, Libdl, Libiconv_jll, StringEncodings

function check_encodings(root)
    @assert VERSION == v"1.12.7"
    @assert pkgversion(StringEncodings) == v"0.3.7"
    @assert pkgversion(Libiconv_jll) == v"1.18.0+0"
    tree = artifact_hash("Libiconv", joinpath(pkgdir(Libiconv_jll), "Artifacts.toml"))
    @assert string(tree) == "5acd766faaca59c3c1f3cfa67e2bf6dcf1e3e883"

    for (encoding, text, hex) in (
        ("GB18030", "中文😀", "d6d0cec49439fc36"),
        ("BIG5", "中文", "a4a4a4e5"),
        ("ISO-8859-1", "café", "636166e9"),
        ("UTF-16LE", "A😀", "41003dd800de"),
        ("SHIFT_JIS", "日本語", "93fa967b8cea"),
    )
        bytes = encode(text, encoding)
        @assert bytes == hex2bytes(hex)
        @assert decode(bytes, encoding) == text
        println(encoding, " ", bytes2hex(bytes))
    end

    for (operation, invalid) in (
        (() -> decode(UInt8[0xff], "SHIFT_JIS"), "ff"),
        (() -> encode("中", "ISO-8859-1"), "e4b8ad"),
    )
        try
            operation()
            error("accepted invalid sequence")
        catch e
            @assert e isa InvalidSequenceError && e.args == (invalid,)
        end
    end
    @assert decode(UInt8[0x82], "SHIFT_JIS") == ""
    decoder = StringDecoder(IOBuffer(UInt8[0x82]), "SHIFT_JIS")
    @assert isempty(read(decoder))
    try
        close(decoder)
        error("accepted incomplete sequence on close")
    catch e
        @assert e isa IncompleteSequenceError
    end
    println("StringEncodings matched all conversions and error cases")

    charset = realpath(Libdl.dlpath(Libiconv_jll.libcharset_handle))
    iconv = realpath(Libdl.dlpath(Libiconv_jll.libiconv_handle))
    println("libcharset ", charset)
    println("libiconv ", iconv)
    @assert unsafe_load(Ptr{Cint}(Libdl.dlsym(Libiconv_jll.libiconv_handle, :_libiconv_version))) == 0x0112
    charset == joinpath(root, "lib/libcharset.so.1.0.0") || error("unexpected libcharset origin")
    iconv == joinpath(root, "lib/libiconv.so.2.7.0") || error("unexpected libiconv origin")
end

if abspath(PROGRAM_FILE) == @__FILE__
    check_encodings(only(ARGS))
end
