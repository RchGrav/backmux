#include "backmux/config.h"
#include "backmux/core.h"

/* Expand dotted field paths, with an optional json function to retain
 * quoting. The source object is the public response emitted above. */
bool backmux_render_json_format(FILE *f, const char *format, const char *doc) {
    while (*format) {
        if (strncmp(format, "{{", 2)) {
            int c = (unsigned char)*format++;
            if (c == '\\' && (*format == 't' || *format == 'n')) c = *format++ == 't' ? '\t' : '\n';
            if (f) fputc(c, f);
            continue;
        }
        const char *begin = format + 2, *close = strstr(begin, "}}");
        if (!close) return false;
        const char *end = close;
        while (begin < end && isspace((unsigned char)*begin)) begin++;
        while (end > begin && isspace((unsigned char)end[-1])) end--;
        bool json = end - begin >= 5 && !memcmp(begin, "json ", 5);
        if (json) begin += 5;
        if (begin == end || *begin++ != '.') return false;
        const char *value = doc;
        while (begin < end) {
            const char *dot = memchr(begin, '.', (size_t)(end - begin));
            size_t n = (size_t)((dot ? dot : end) - begin);
            char name[64];
            if (n == 0 || n >= sizeof(name)) return false;
            memcpy(name, begin, n);
            name[n] = 0;
            if (value && backmux_json_find_key(value, name, &value) != 0) value = NULL;
            if (!dot) {
                if (doc && !value) return false;
                if (f) {
                    size_t bytes;
                    if (!value || backmux_json_value_length(value, &bytes) != 0) return false;
                    if (!json && *value == '"') {
                        char *str = malloc(bytes + 1);
                        if (!str) return false;
                        bool ok = backmux_parse_json_string(value, str, bytes + 1, NULL) == 0 && fputs(str, f) != EOF;
                        free(str);
                        if (!ok) return false;
                    } else if (fwrite(value, 1, bytes, f) != bytes) return false;
                }
                break;
            }
            if (dot + 1 == end) return false;
            begin = dot + 1;
        }
        if (begin == end && f) fputs(doc, f);
        format = close + 2;
    }
    return true;
}
