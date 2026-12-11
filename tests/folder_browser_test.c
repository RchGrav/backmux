/* Unit tests for the reusable Folder Browser and New Folder dialog
 * (src/console/folder_browser.c). */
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
    for (const char *p = s; *p; p++)
        (void)folder_browser_key(fb, (const unsigned char *)p, 1);
}

int main(void) {
    char tmpl[] = "/tmp/backmux-fb-test.XXXXXX";
    char *root = mkdtemp(tmpl);
    assert(root != NULL);

    char sub_a[BACKMUX_PATH_MAX], sub_ab[BACKMUX_PATH_MAX], sub_b[BACKMUX_PATH_MAX];
    char sub_hidden[BACKMUX_PATH_MAX], reg_file[BACKMUX_PATH_MAX];
    snprintf(sub_a, sizeof(sub_a), "%s/alpha", root);
    snprintf(sub_ab, sizeof(sub_ab), "%s/alpine", root);
    snprintf(sub_b, sizeof(sub_b), "%s/beta", root);
    snprintf(sub_hidden, sizeof(sub_hidden), "%s/.secret_dir", root);
    snprintf(reg_file, sizeof(reg_file), "%s/readme.txt", root);
    assert(mkdir(sub_a, 0755) == 0);
    assert(mkdir(sub_ab, 0755) == 0);
    assert(mkdir(sub_b, 0755) == 0);
    assert(mkdir(sub_hidden, 0755) == 0);
    FILE *f = fopen(reg_file, "w");
    assert(f != NULL);
    fputs("hi\n", f);
    fclose(f);

    struct folder_browser fb;
    folder_browser_open(&fb, root);
    assert(fb.open);
    assert(fb.count == 4); /* "..", "alpha", "alpine", "beta" */
    assert(!strcmp(fb.entries[0], ".."));
    assert(!strcmp(fb.entries[1], "alpha"));
    assert(!strcmp(fb.entries[2], "alpine"));
    assert(!strcmp(fb.entries[3], "beta"));
    assert(!has_entry(&fb, ".secret_dir"));
    assert(!has_entry(&fb, "readme.txt"));

    /* 1. Hidden folder toggle shows and hides dotfiles. */
    folder_browser_toggle_hidden(&fb);
    assert(fb.show_hidden);
    assert(has_entry(&fb, ".secret_dir"));
    folder_browser_toggle_hidden(&fb);
    assert(!fb.show_hidden);
    assert(!has_entry(&fb, ".secret_dir"));

    /* 2. Navigating into child directory and back via "..". */
    fb.selected = 1; /* alpha */
    assert(folder_browser_key(&fb, (const unsigned char *)"\r", 1) == FB_OPEN);
    assert(strstr(folder_browser_path(&fb), "/alpha") != NULL);
    assert(fb.count == 1 && !strcmp(fb.entries[0], ".."));
    fb.selected = 0; /* .. */
    assert(folder_browser_key(&fb, (const unsigned char *)"\r", 1) == FB_OPEN);
    assert(strstr(folder_browser_path(&fb), "/alpha") == NULL);

    /* 3. Directory path completion: common prefix then unique match. */
    snprintf(fb.location, sizeof(fb.location), "%s/al", folder_browser_path(&fb));
    fb.loc_cursor = strlen(fb.location);
    assert(folder_browser_complete(&fb));
    assert(strstr(fb.location, "/alp") != NULL);
    snprintf(fb.location, sizeof(fb.location), "%s/be", folder_browser_path(&fb));
    fb.loc_cursor = strlen(fb.location);
    assert(folder_browser_complete(&fb));
    assert(strstr(fb.location, "/beta/") != NULL);

    /* 4. New Folder: failure retains name and sets error; success enters dir. */
    fb.focus = FB_FOCUS_NEW;
    assert(folder_browser_key(&fb, (const unsigned char *)"\r", 1) == FB_OPEN);
    assert(fb.new_open);
    send_str(&fb, "beta"); /* already exists -> EEXIST */
    assert(folder_browser_key(&fb, (const unsigned char *)"\r", 1) == FB_OPEN);
    assert(fb.new_open);
    assert(fb.new_error[0] != '\0');
    assert(!strcmp(fb.new_name, "beta")); /* retained for correction */

    /* Fix name to "beta2" and create. */
    send_str(&fb, "2");
    assert(folder_browser_key(&fb, (const unsigned char *)"\r", 1) == FB_OPEN);
    assert(!fb.new_open);
    assert(fb.new_error[0] == '\0');
    assert(strstr(folder_browser_path(&fb), "/beta2") != NULL);

    /* 5. Select returns FB_SELECTED; Esc returns FB_CANCELLED. */
    fb.focus = FB_FOCUS_SELECT;
    assert(folder_browser_key(&fb, (const unsigned char *)"\r", 1) == FB_SELECTED);
    assert(strstr(folder_browser_path(&fb), "/beta2") != NULL);
    assert(folder_browser_key(&fb, (const unsigned char *)"\x1b", 1) == FB_CANCELLED);

    folder_browser_close(&fb);
    assert(!fb.open);

    /* Cleanup temp directory tree. */
    char sub_beta2[BACKMUX_PATH_MAX];
    snprintf(sub_beta2, sizeof(sub_beta2), "%s/beta2", root);
    rmdir(sub_beta2);
    unlink(reg_file);
    rmdir(sub_hidden);
    rmdir(sub_b);
    rmdir(sub_ab);
    rmdir(sub_a);
    rmdir(root);
    puts("folder_browser_test: PASS");
    return 0;
}
