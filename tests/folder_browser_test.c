/* Unit tests for the reusable Folder Browser and New Folder dialog
 * (src/console/folder_browser.c). No side effects inside assert() so the
 * tests behave identically under -DNDEBUG. */
#include "folder_browser.h"
#include "mux_field.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

/* Stubs for mux_field.c drawing/compositor symbols not exercised by logic tests. */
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

static bool has_entry(const struct folder_browser *fb, const char *name) {
    for (size_t i = 0; i < fb->count; i++)
        if (!strcmp(fb->entries[i], name)) return true;
    return false;
}

static void send_str(struct folder_browser *fb, const char *s) {
    for (const char *p = s; *p; p++) {
        enum folder_browser_action act = folder_browser_key(fb, (const unsigned char *)p, 1);
        assert(act == FB_OPEN);
    }
}

int main(void) {
    char tmpl[] = "/tmp/backmux-fb-test.XXXXXX";
    char *root = mkdtemp(tmpl);
    assert(root != NULL);

    char sub_a[BACKMUX_PATH_MAX], sub_ab[BACKMUX_PATH_MAX], sub_b[BACKMUX_PATH_MAX];
    char sub_hidden[BACKMUX_PATH_MAX], sub_locked[BACKMUX_PATH_MAX], sub_sym[BACKMUX_PATH_MAX];
    char sub_nested[BACKMUX_PATH_MAX], reg_file[BACKMUX_PATH_MAX];
    snprintf(sub_a, sizeof(sub_a), "%s/alpha", root);
    snprintf(sub_ab, sizeof(sub_ab), "%s/alpine", root);
    snprintf(sub_b, sizeof(sub_b), "%s/beta", root);
    snprintf(sub_hidden, sizeof(sub_hidden), "%s/.secret_dir", root);
    snprintf(sub_locked, sizeof(sub_locked), "%s/locked", root);
    snprintf(sub_sym, sizeof(sub_sym), "%s/link_beta", root);
    snprintf(sub_nested, sizeof(sub_nested), "%s/alpha/deep", root);
    snprintf(reg_file, sizeof(reg_file), "%s/readme.txt", root);

    int rc = mkdir(sub_a, 0755);
    assert(rc == 0);
    rc = mkdir(sub_ab, 0755);
    assert(rc == 0);
    rc = mkdir(sub_b, 0755);
    assert(rc == 0);
    rc = mkdir(sub_hidden, 0755);
    assert(rc == 0);
    rc = mkdir(sub_locked, 0000);
    assert(rc == 0);
    rc = mkdir(sub_nested, 0755);
    assert(rc == 0);
    rc = symlink(sub_b, sub_sym);
    assert(rc == 0);
    FILE *f = fopen(reg_file, "w");
    assert(f != NULL);
    fputs("hi\n", f);
    fclose(f);

    struct folder_browser fb;
    folder_browser_open(&fb, root);
    assert(fb.open);
    assert(fb.count == 6); /* "..", "alpha", "alpine", "beta", "link_beta", "locked" */
    assert(!strcmp(fb.entries[0], ".."));
    assert(!strcmp(fb.entries[1], "alpha"));
    assert(!strcmp(fb.entries[2], "alpine"));
    assert(!strcmp(fb.entries[3], "beta"));
    assert(!strcmp(fb.entries[4], "link_beta"));
    assert(!strcmp(fb.entries[5], "locked"));
    assert(!has_entry(&fb, ".secret_dir"));
    assert(!has_entry(&fb, "readme.txt"));

    /* 1. Hidden folder toggle shows and hides dotfiles. */
    folder_browser_toggle_hidden(&fb);
    assert(fb.show_hidden);
    assert(has_entry(&fb, ".secret_dir"));
    folder_browser_toggle_hidden(&fb);
    assert(!fb.show_hidden);
    assert(!has_entry(&fb, ".secret_dir"));

    /* 2. Navigating into symlink and child directory, and back via "..". */
    fb.selected = 4; /* link_beta -> beta */
    enum folder_browser_action act = folder_browser_key(&fb, (const unsigned char *)"\r", 1);
    assert(act == FB_OPEN);
    assert(strstr(folder_browser_path(&fb), "/beta") != NULL);
    fb.selected = 0; /* .. */
    act = folder_browser_key(&fb, (const unsigned char *)"\r", 1);
    assert(act == FB_OPEN);
    assert(strstr(folder_browser_path(&fb), "/beta") == NULL);

    /* 3. Unreadable folder: opendir failure preserves previous dir and entries. */
    if (geteuid() != 0) {
        char before[BACKMUX_PATH_MAX];
        snprintf(before, sizeof(before), "%s", folder_browser_path(&fb));
        size_t before_count = fb.count;
        bool ok = folder_browser_navigate(&fb, sub_locked);
        assert(!ok);
        assert(!strcmp(folder_browser_path(&fb), before));
        assert(fb.count == before_count);
        assert(fb.status[0] != '\0');
    }

    /* 4. Directory path completion: common prefix, ambiguous keep-focus, and relative path with '/'. */
    fb.focus = FB_FOCUS_LOCATION;
    snprintf(fb.location, sizeof(fb.location), "%s/al", folder_browser_path(&fb));
    fb.loc_cursor = strlen(fb.location);
    bool changed = folder_browser_complete(&fb);
    assert(changed);
    assert(strstr(fb.location, "/alp") != NULL);
    /* Second Tab on ambiguous prefix stays on Location and reports match count. */
    act = folder_browser_key(&fb, (const unsigned char *)"\t", 1);
    assert(act == FB_OPEN);
    assert(fb.focus == FB_FOCUS_LOCATION);
    /* Relative path containing '/' completes against browsed folder, not process cwd. */
    snprintf(fb.location, sizeof(fb.location), "alpha/de");
    fb.loc_cursor = strlen(fb.location);
    changed = folder_browser_complete(&fb);
    assert(changed);
    assert(strstr(fb.location, "/alpha/deep/") != NULL);

    /* 5. Control characters in path or New Folder name are rejected. */
    bool ok = folder_browser_navigate(&fb, "/tmp/bad\nname");
    assert(!ok);
    assert(fb.status[0] != '\0');
    char bad_out[BACKMUX_PATH_MAX];
    ok = folder_browser_resolve_path("/tmp/bad\xc2\x9bpath", NULL, bad_out, sizeof(bad_out));
    assert(!ok);
    /* Overlong path is rejected without truncation. */
    char huge[BACKMUX_PATH_MAX + 64];
    memset(huge, 'a', sizeof(huge) - 1);
    huge[0] = '/';
    huge[sizeof(huge) - 1] = '\0';
    ok = folder_browser_resolve_path(huge, NULL, bad_out, sizeof(bad_out));
    assert(!ok);

    /* 6. New Folder: failure retains name and sets error; control chars rejected; success enters dir. */
    fb.focus = FB_FOCUS_NEW;
    act = folder_browser_key(&fb, (const unsigned char *)"\r", 1);
    assert(act == FB_OPEN);
    assert(fb.new_open);
    snprintf(fb.new_name, sizeof(fb.new_name), "bad\nfolder");
    ok = folder_browser_create_dir(&fb);
    assert(!ok);
    assert(fb.new_error[0] != '\0');
    fb.new_name[0] = '\0';
    fb.new_cursor = 0;

    send_str(&fb, "beta"); /* already exists -> EEXIST */
    act = folder_browser_key(&fb, (const unsigned char *)"\r", 1);
    assert(act == FB_OPEN);
    assert(fb.new_open);
    assert(fb.new_error[0] != '\0');
    assert(!strcmp(fb.new_name, "beta")); /* retained for correction */

    /* Fix name to "beta2" and create. */
    send_str(&fb, "2");
    act = folder_browser_key(&fb, (const unsigned char *)"\r", 1);
    assert(act == FB_OPEN);
    assert(!fb.new_open);
    assert(fb.new_error[0] == '\0');
    assert(strstr(folder_browser_path(&fb), "/beta2") != NULL);

    /* 7. Select returns FB_SELECTED; Esc returns FB_CANCELLED without altering path. */
    fb.focus = FB_FOCUS_SELECT;
    act = folder_browser_key(&fb, (const unsigned char *)"\r", 1);
    assert(act == FB_SELECTED);
    assert(strstr(folder_browser_path(&fb), "/beta2") != NULL);
    act = folder_browser_key(&fb, (const unsigned char *)"\x1b", 1);
    assert(act == FB_CANCELLED);

    folder_browser_close(&fb);
    assert(!fb.open);

    /* Cleanup temp directory tree. */
    char sub_beta2[BACKMUX_PATH_MAX];
    snprintf(sub_beta2, sizeof(sub_beta2), "%s/beta2", root);
    chmod(sub_locked, 0755);
    rmdir(sub_beta2);
    rmdir(sub_nested);
    unlink(sub_sym);
    unlink(reg_file);
    rmdir(sub_locked);
    rmdir(sub_hidden);
    rmdir(sub_b);
    rmdir(sub_ab);
    rmdir(sub_a);
    rmdir(root);
    puts("folder_browser_test: PASS");
    return 0;
}
