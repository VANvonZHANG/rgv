#define _GNU_SOURCE
#include <dlfcn.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <zstd.h>

#define CHECK(expr) do {                        \
    if (!(expr)) {                              \
        fprintf(stderr, "Failed: %s\n", #expr); \
        return 1;                               \
    }                                           \
} while (0)

int main(int argc, char **argv) {
    CHECK(argc == 2);
    Dl_info library;
    char loaded[PATH_MAX], directory[PATH_MAX];
    CHECK(dladdr(dlsym(RTLD_DEFAULT, "ZSTD_versionNumber"), &library));
    CHECK(realpath(library.dli_fname, loaded));
    CHECK(realpath(argv[1], directory));
    printf("Zstd C ABI %u at %s\n", ZSTD_versionNumber(), loaded);
    CHECK(strncmp(loaded, directory, strlen(directory)) == 0);
    CHECK(strcmp(loaded + strlen(directory), "/libzstd.so.1.5.7") == 0);
    CHECK(ZSTD_VERSION_NUMBER == 10507 && ZSTD_versionNumber() == ZSTD_VERSION_NUMBER);

    ZSTD_bounds levels = ZSTD_cParam_getBounds(ZSTD_c_compressionLevel);
    CHECK(!ZSTD_isError(levels.error));
    CHECK(levels.lowerBound == ZSTD_minCLevel());
    CHECK(levels.upperBound == ZSTD_maxCLevel());

    unsigned char original[256], restored[256], frame[ZSTD_COMPRESSBOUND(256)];
    for (size_t i = 0; i < sizeof original; ++i)
        original[i] = (unsigned char)i;

    ZSTD_CCtx *encoder = ZSTD_createCCtx();
    CHECK(encoder);
    ZSTD_inBuffer input = {original, sizeof original, 0};
    ZSTD_outBuffer compressed = {frame, sizeof frame, 0};
    CHECK(ZSTD_compressStream2(encoder, &compressed, &input, ZSTD_e_end) == 0);
    CHECK(input.pos == sizeof original && compressed.pos <= sizeof frame);
    ZSTD_freeCCtx(encoder);

    ZSTD_DCtx *decoder = ZSTD_createDCtx();
    CHECK(decoder);
    ZSTD_inBuffer encoded = {frame, compressed.pos, 0};
    ZSTD_outBuffer output = {restored, sizeof restored, 0};
    CHECK(ZSTD_decompressStream(decoder, &output, &encoded) == 0);
    CHECK(encoded.pos == compressed.pos && output.pos == sizeof restored);
    CHECK(memcmp(original, restored, sizeof original) == 0);
    ZSTD_freeDCtx(decoder);
    return 0;
}
