#pragma once
#include <stddef.h>

/* Return 0 for an incomplete scalar and 1 for a malformed byte. A bad
 * continuation must leave the following key or control sequence intact. */
static inline size_t mux_utf8_span(const unsigned char *s, size_t n) {
    if (!n) return 0;
    unsigned char b = s[0];
    if (b < 0xc2 || b > 0xf4) return 1;
    size_t want = b < 0xe0 ? 2 : b < 0xf0 ? 3 : 4;
    for (size_t i = 1; i < want; i++) {
        if (i >= n) return 0;
        if ((s[i] & 0xc0) != 0x80) return 1;
        if (i == 1 && ((b == 0xe0 && s[i] < 0xa0) || (b == 0xed && s[i] >= 0xa0) ||
                       (b == 0xf0 && s[i] < 0x90) || (b == 0xf4 && s[i] >= 0x90)))
            return 1;
    }
    return want;
}
