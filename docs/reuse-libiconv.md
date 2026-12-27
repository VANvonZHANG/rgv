# Libiconv qualification for StringEncodings

The [locked Julia project](../tests/libiconv/Manifest.toml) uses StringEncodings 0.3.7, Libiconv_jll 1.18.0+0 and JLLWrappers 1.8.0. Its two library products passed the comparison with conda-forge `linux-64` libiconv 1.18 `h0cb94f2_3` in the [E4 lock](../examples/pixi-zstd-reuse/pixi.lock). This result covers Julia 1.12.7 `h192eb0c_0`, Pixi 0.86.0 and Linux x86-64 with glibc. Other consumers and combinations need separate tests.

The wrapper at tree `be484f5c92fad0bd8acfef35fe017900b0b73809` selects Artifact `5acd766faaca59c3c1f3cfa67e2bf6dcf1e3e883`. It declares only `lib/libiconv.so` and `lib/libcharset.so`. The native `bin/iconv` searches `$ORIGIN/../lib` for `libiconv.so.2`. The Pixi package supplies no such command. Consumers that call this executable or depend on other Artifact contents fall outside the comparison.

## ABI differences

All three public headers matched byte for byte. The [C probe](../tests/libiconv/abi.c) builds once with native headers and checks the loaded symbols in each provider. It checks caller-allocated conversion state, invalid and incomplete sequences, the C locale and the four-byte `_libiconv_version` object with value `0x0112`.

The two builds agree on SONAMEs `libiconv.so.2` and `libcharset.so.1`. Each library needs only `libc.so.6`. The native libraries have no search path. The Pixi libraries have RPATH `$ORIGIN/.`. The native libraries and Pixi libcharset import GLIBC_2.2.5 symbols. Pixi libiconv also imports GLIBC_2.4 and GLIBC_2.14 symbols, both within the package's glibc 2.17 minimum. The test pins the declared libgcc dependency separately.

The test compares exported names including version suffixes, binding, visibility, type and data size. Each native library also exports three linker boundaries. Each has type `NOTYPE`, size zero and no declaration in the headers.

| Native symbol | What the test checks in each native ELF file |
| --- | --- |
| `__bss_start` | The symbol belongs to `.bss` and marks the end of initialized data before alignment. |
| `_edata` | The symbol belongs to `.data` at its end. |
| `_end` | The symbol belongs to `.bss` at its end. |

StringEncodings calls the conversion API and uses none of these addresses. The test accepts only these three differences. The remaining 12 libiconv exports and four libcharset exports match. The Zstd test keeps its full export check.

## Workload and controls

The [Julia workload](../tests/libiconv/check.jl) checks exact bytes and round trips for GB18030, BIG5, ISO-8859-1, UTF-16LE and SHIFT_JIS. Both providers report `InvalidSequenceError` for an invalid byte and an unrepresentable character. For a single truncated SHIFT_JIS lead byte, `decode` returns an empty string. Closing the decoder explicitly raises `IncompleteSequenceError`. The C API reports `EINVAL`.

A temporary `libiconv_path` preference makes Julia load native libiconv alongside Pixi libcharset despite the directory override. All conversions still pass. The workload rejects the mixed handles. Separate controls remove one library and change a build in a private copy.

## Replay in Linux CI

Use Python 3.11 or later, curl, GNU binutils, a C compiler and Pixi 0.86.0 as an unprivileged user.

```sh
cargo +1.92.0 build --locked
PATH="${CARGO_TARGET_DIR:-$PWD/target}/debug:$PATH" python3 tests/pixi_libiconv.py
```

The [test](../tests/pixi_libiconv.py) downloads public Julia sources and the native reference into a temporary directory. It checks each Julia tree through locked restoration and compares a fresh qualification record byte for byte. Only the native depot requests the Artifact. To review a new candidate, pass `--emit` with a new file path.

To reproduce the Julia Manifest, unpack the [pinned General snapshot](../profiles/README.md#restore-the-baseline). Copy [Project.toml](../tests/libiconv/Project.toml) into an empty directory. In that directory run `rgv --julia "$JULIA_112" lock --registry "$GENERAL"` with Julia 1.12.7 and the unpacked registry.
