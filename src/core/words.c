#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"

/* core/words.c - a command line split into words, as a POSIX shell splits
 * one it is given: blanks separate words; single quotes keep everything up
 * to the next single quote; double quotes keep everything up to the next
 * double quote, where a backslash escapes ", \, $ and `; elsewhere a
 * backslash keeps the next character. No expansion of any kind. It reads
 * what backmux_format_argv_human writes. */

static int push_word(char ***argv, int *argc, int *cap, const char *word, size_t len) {
    if (*argc + 2 > *cap) {
        int next = *cap ? *cap * 2 : 8;
        char **grown = realloc(*argv, (size_t)next * sizeof(*grown));
        if (!grown) return -1;
        *argv = grown;
        *cap = next;
    }
    char *copy = malloc(len + 1);
    if (!copy) return -1;
    memcpy(copy, word, len);
    copy[len] = '\0';
    (*argv)[(*argc)++] = copy;
    (*argv)[*argc] = NULL;
    return 0;
}

int backmux_split_words(const char *line, char ***argv_out, int *argc_out) {
    char **argv = NULL;
    int argc = 0, cap = 0;
    size_t n = strlen(line);
    char *word = malloc(n + 1);
    if (!word) return -1;
    const char *p = line;
    while (*p) {
        while (*p == ' ' || *p == '\t' || *p == '\n' || *p == '\r') p++;
        if (!*p) break;
        size_t len = 0;
        while (*p && *p != ' ' && *p != '\t' && *p != '\n' && *p != '\r') {
            if (*p == '\'') {
                const char *end = strchr(p + 1, '\'');
                if (!end) goto unclosed;
                memcpy(word + len, p + 1, (size_t)(end - p - 1));
                len += (size_t)(end - p - 1);
                p = end + 1;
            } else if (*p == '"') {
                for (p++; *p != '"'; p++) {
                    if (!*p) goto unclosed;
                    if (*p == '\\' && p[1] && strchr("\"\\$`", p[1])) p++;
                    word[len++] = *p;
                }
                p++;
            } else if (*p == '\\' && p[1]) {
                word[len++] = p[1];
                p += 2;
            } else {
                word[len++] = *p++;
            }
        }
        if (push_word(&argv, &argc, &cap, word, len) != 0) {
            free(word);
            backmux_free_argv_alloc(argv, argc);
            return -1;
        }
    }
    free(word);
    *argv_out = argv;
    *argc_out = argc;
    return 0;
unclosed:
    free(word);
    backmux_free_argv_alloc(argv, argc);
    errno = EINVAL;
    return -1;
}
