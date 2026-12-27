#define _GNU_SOURCE
#include <assert.h>
#include <dlfcn.h>
#include <errno.h>
#include <iconv.h>
#include <libcharset.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void check_origin(const char *symbol, const char *expected) {
    Dl_info info;
    char loaded[PATH_MAX];
    assert(dladdr(dlsym(RTLD_DEFAULT, symbol), &info));
    assert(realpath(info.dli_fname, loaded));
    printf("%s at %s\n", symbol, loaded);
    assert(strcmp(loaded, expected) == 0);
}

int main(int argc, char **argv) {
    assert(argc == 3);
    check_origin("libiconv_open", argv[1]);
    check_origin("_libiconv_version", argv[1]);
    check_origin("locale_charset", argv[2]);
    assert(_LIBICONV_VERSION == 0x0112 && _libiconv_version == _LIBICONV_VERSION);
    assert(strcmp(locale_charset(), "ANSI_X3.4-1968") == 0);

    iconv_allocation_t storage;
    assert(iconv_open_into("UTF-8", "SHIFT_JIS", &storage) == 0);
    iconv_t cd = (iconv_t)&storage;
    int trivial = 1;
    assert(iconvctl(cd, ICONV_TRIVIALP, &trivial) == 0 && !trivial);
    char input[] = "\x93\xfa\x82", output[8];
    char *in = input, *out = output;
    size_t left = sizeof(input) - 1, space = sizeof(output);
    assert(iconv(cd, &in, &left, &out, &space) == (size_t)-1 && errno == EINVAL);
    assert(left == 1 && space == sizeof(output) - 3 && memcmp(output, "\xe6\x97\xa5", 3) == 0);
    *in = (char)0xff;
    assert(iconv(cd, &in, &left, &out, &space) == (size_t)-1 && errno == EILSEQ);
    cd = iconv_open("UTF-8", "SHIFT_JIS");
    assert(cd != (iconv_t)-1 && iconv_close(cd) == 0);
    return 0;
}
