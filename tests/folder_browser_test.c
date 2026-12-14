/* Unit tests for the reusable Folder Browser, New Folder dialog, and
 * settings control-character hardening. Uses CHECK() instead of assert()
 * so all checks execute identically under -DNDEBUG -Werror. */
#include "folder_browser.h"
#include "mux_field.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#define CHECK(cond)                                                                                     \
    do {                                                                                                \
        if (!(cond)) {                                                                                  \
            fprintf(stderr, "folder_browser_test: FAIL at %s:%d: %s\n", __FILE__, __LINE__, #cond);     \
            exit(1);                                                                                    \
        }                                                                                               \
    } while (0)

/* Stubs for compositor/console symbols not exercised by logic tests. */
int mux_put(struct mux *m, int r, int c, int w, const char *t, const struct comp_style *st) {
    (void)m; (void)r; (void)c; (void)w; (void)t; (void)st;
    return 0;
}
int mux_text_cols(const char *s) { return s ? (int)strlen(s) : 0; }
char mux_arrow_of(const unsigned char *b, size_t n, int *mod, bool allow_mod) {
    (void)allow_mod;
    if (mod) *mod = 0;
    if (n == 3 && b[0] == 27 && (b[1] == '[' || b[1] == 'O') && b[2] >= 'A' && b[2] <= 'D') return (char)b[2];
    return 0;
}
const char *backmux_console_home(void) { return getenv("HOME"); }

static bool has_entry(const struct folder_browser *fb, const char *name) {
    for (size_t i = 0; i < fb->count; i++)
        if (!strcmp(fb->entries[i], name)) return true;
    return false;
}

static void send_str(struct folder_browser *fb, const char *s) {
    for (const char *p = s; *p; p++)
        CHECK(folder_browser_key(fb, (const unsigned char *)p, 1) == FB_OPEN);
}

static void test_field_rejects_invalid_text(void) {
    char field[32] = "";
    const unsigned char input[] = "a\xc0\xaf" "b\xed\xa0\x80" "c\xf4\x90\x80\x80" "d\xe2\x9c\x93\xe2";
    size_t pos = 0;
    CHECK(mux_field_key(field, sizeof(field) - 1, &pos, input, sizeof(input) - 1, NULL) == FIELD_CHANGED);
    CHECK(!strcmp(field, "abcd✓"));
    CHECK(pos == strlen(field));
}

int main(void) {
    test_field_rejects_invalid_text();
    char tmpl[] = "/tmp/backmux-fb-test.XXXXXX";
    char *root = mkdtemp(tmpl);
    CHECK(root != NULL);

    char sub_a[BACKMUX_PATH_MAX], sub_ab[BACKMUX_PATH_MAX], sub_b[BACKMUX_PATH_MAX];
    char sub_hidden[BACKMUX_PATH_MAX], sub_locked[BACKMUX_PATH_MAX], sub_sym[BACKMUX_PATH_MAX];
    char sub_nested[BACKMUX_PATH_MAX], sub_nl[BACKMUX_PATH_MAX], sub_sym_nl[BACKMUX_PATH_MAX];
    char reg_file[BACKMUX_PATH_MAX], cfg_home[BACKMUX_PATH_MAX];
    snprintf(sub_a, sizeof(sub_a), "%s/alpha", root);
    snprintf(sub_ab, sizeof(sub_ab), "%s/alpine", root);
    snprintf(sub_b, sizeof(sub_b), "%s/beta", root);
    snprintf(sub_hidden, sizeof(sub_hidden), "%s/.secret_dir", root);
    snprintf(sub_locked, sizeof(sub_locked), "%s/locked", root);
    snprintf(sub_sym, sizeof(sub_sym), "%s/link_beta", root);
    snprintf(sub_nested, sizeof(sub_nested), "%s/alpha/deep", root);
    snprintf(sub_nl, sizeof(sub_nl), "%s/bad\ndir", root);
    snprintf(sub_sym_nl, sizeof(sub_sym_nl), "%s/link_nl", root);
    snprintf(reg_file, sizeof(reg_file), "%s/readme.txt", root);
    snprintf(cfg_home, sizeof(cfg_home), "%s/home", root);

    CHECK(mkdir(sub_a, 0755) == 0);
    CHECK(mkdir(sub_ab, 0755) == 0);
    CHECK(mkdir(sub_b, 0755) == 0);
    CHECK(mkdir(sub_hidden, 0755) == 0);
    CHECK(mkdir(sub_locked, 0000) == 0);
    CHECK(mkdir(sub_nested, 0755) == 0);
    CHECK(mkdir(sub_nl, 0755) == 0);
    CHECK(mkdir(cfg_home, 0700) == 0);
    CHECK(symlink(sub_b, sub_sym) == 0);
    CHECK(symlink(sub_nl, sub_sym_nl) == 0);
    FILE *f = fopen(reg_file, "w");
    CHECK(f != NULL);
    fputs("hi\n", f);
    fclose(f);

    struct folder_browser fb;
    folder_browser_open(&fb, root);
    CHECK(fb.open);
    CHECK(has_entry(&fb, ".."));
    CHECK(has_entry(&fb, "alpha"));
    CHECK(has_entry(&fb, "alpine"));
    CHECK(has_entry(&fb, "beta"));
    CHECK(has_entry(&fb, "link_beta"));
    CHECK(!has_entry(&fb, ".secret_dir"));
    CHECK(!has_entry(&fb, "readme.txt"));

    /* 1. Hidden folder toggle shows and hides dotfiles. */
    folder_browser_toggle_hidden(&fb);
    CHECK(fb.show_hidden);
    CHECK(has_entry(&fb, ".secret_dir"));
    folder_browser_toggle_hidden(&fb);
    CHECK(!fb.show_hidden);
    CHECK(!has_entry(&fb, ".secret_dir"));

    /* 2. Navigating into symlink and back via "..". */
    size_t sym_idx = 0;
    for (size_t i = 0; i < fb.count; i++)
        if (!strcmp(fb.entries[i], "link_beta")) sym_idx = i;
    CHECK(sym_idx > 0);
    fb.selected = sym_idx;
    CHECK(folder_browser_key(&fb, (const unsigned char *)"\r", 1) == FB_OPEN);
    CHECK(strstr(folder_browser_path(&fb), "/beta") != NULL);
    fb.selected = 0; /* .. */
    CHECK(folder_browser_key(&fb, (const unsigned char *)"\r", 1) == FB_OPEN);
    CHECK(strstr(folder_browser_path(&fb), "/beta") == NULL);

    /* 3. Unreadable folder: opendir failure preserves previous dir and entries. */
    if (geteuid() != 0) {
        char before[BACKMUX_PATH_MAX];
        snprintf(before, sizeof(before), "%s", folder_browser_path(&fb));
        size_t before_count = fb.count;
        CHECK(!folder_browser_navigate(&fb, sub_locked));
        CHECK(!strcmp(folder_browser_path(&fb), before));
        CHECK(fb.count == before_count);
        CHECK(fb.status[0] != '\0');
    }

    /* 4. Exact directory path completion: common prefix, ambiguous keep-focus, relative '/'. */
    char want_alp[BACKMUX_PATH_MAX], want_deep[BACKMUX_PATH_MAX];
    snprintf(want_alp, sizeof(want_alp), "%s/alp", folder_browser_path(&fb));
    snprintf(want_deep, sizeof(want_deep), "%s/alpha/deep/", folder_browser_path(&fb));
    fb.focus = FB_FOCUS_LOCATION;
    snprintf(fb.location, sizeof(fb.location), "%s/al", folder_browser_path(&fb));
    fb.loc_cursor = strlen(fb.location);
    CHECK(folder_browser_complete(&fb));
    CHECK(!strcmp(fb.location, want_alp));
    CHECK(folder_browser_key(&fb, (const unsigned char *)"\t", 1) == FB_OPEN);
    CHECK(fb.focus == FB_FOCUS_LOCATION);
    snprintf(fb.location, sizeof(fb.location), "alpha/de");
    fb.loc_cursor = strlen(fb.location);
    CHECK(folder_browser_complete(&fb));
    CHECK(!strcmp(fb.location, want_deep));

    /* 5. Control chars in path, symlink realpath target, overlong path, and settings_put_many. */
    CHECK(!folder_browser_navigate(&fb, "/tmp/bad\nname"));
    CHECK(!folder_browser_navigate(&fb, sub_sym_nl)); /* symlink -> target with '\n' rejected */
    char bad_out[BACKMUX_PATH_MAX];
    CHECK(!folder_browser_resolve_path("/tmp/bad\xc2\x9bpath", NULL, bad_out, sizeof(bad_out)));
    char huge[BACKMUX_PATH_MAX + 64];
    memset(huge, 'a', sizeof(huge) - 1);
    huge[0] = '/';
    huge[sizeof(huge) - 1] = '\0';
    CHECK(!folder_browser_resolve_path(huge, NULL, bad_out, sizeof(bad_out)));
    const char *k[1] = {"export-dest"}, *v[1] = {"/tmp/bad\nexport-crt off"};
    errno = 0;
    CHECK(backmux_settings_put_many(cfg_home, k, v, 1) == -1 && errno == EINVAL);

    /* 6. New Folder: failure retains name and sets error; control chars rejected; success enters dir. */
    fb.focus = FB_FOCUS_NEW;
    CHECK(folder_browser_key(&fb, (const unsigned char *)"\r", 1) == FB_OPEN);
    CHECK(fb.new_open);
    snprintf(fb.new_name, sizeof(fb.new_name), "bad\nfolder");
    CHECK(!folder_browser_create_dir(&fb));
    CHECK(fb.new_error[0] != '\0');
    fb.new_name[0] = '\0';
    fb.new_cursor = 0;

    send_str(&fb, "beta"); /* already exists -> EEXIST */
    CHECK(folder_browser_key(&fb, (const unsigned char *)"\r", 1) == FB_OPEN);
    CHECK(fb.new_open && fb.new_error[0] != '\0');
    CHECK(!strcmp(fb.new_name, "beta")); /* retained for correction */

    send_str(&fb, "2");
    CHECK(folder_browser_key(&fb, (const unsigned char *)"\r", 1) == FB_OPEN);
    CHECK(!fb.new_open && fb.new_error[0] == '\0');
    CHECK(strstr(folder_browser_path(&fb), "/beta2") != NULL);

    /* 7. Select returns FB_SELECTED; Esc returns FB_CANCELLED. */
    fb.focus = FB_FOCUS_SELECT;
    CHECK(folder_browser_key(&fb, (const unsigned char *)"\r", 1) == FB_SELECTED);
    CHECK(strstr(folder_browser_path(&fb), "/beta2") != NULL);
    CHECK(folder_browser_key(&fb, (const unsigned char *)"\x1b", 1) == FB_CANCELLED);

    folder_browser_close(&fb);
    CHECK(!fb.open);

    char sub_beta2[BACKMUX_PATH_MAX];
    snprintf(sub_beta2, sizeof(sub_beta2), "%s/beta2", root);
    chmod(sub_locked, 0755);
    rmdir(sub_beta2);
    rmdir(sub_nested);
    unlink(sub_sym_nl);
    unlink(sub_sym);
    unlink(reg_file);
    rmdir(sub_nl);
    rmdir(cfg_home);
    rmdir(sub_locked);
    rmdir(sub_hidden);
    rmdir(sub_b);
    rmdir(sub_ab);
    rmdir(sub_a);
    rmdir(root);
    puts("folder_browser_test: PASS");
    return 0;
}
