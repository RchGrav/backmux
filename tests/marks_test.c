/* Unit tests for the marks a cell holds after its base character: stacked
 * diacritics on the headless terminal, the 30-mark limit, the mark tables
 * (libvterm's per screen, Backmux's per process), and HSNAP3 round trips. */
#include "backmux/config.h"
#include "backmux/screen.h"

static int failures = 0;
#define CHECK(cond, ...)                                                   \
    do {                                                                   \
        if (!(cond)) {                                                     \
            failures++;                                                    \
            fprintf(stderr, "FAIL %s:%d: ", __FILE__, __LINE__);           \
            fprintf(stderr, __VA_ARGS__);                                  \
            fputc('\n', stderr);                                           \
        }                                                                  \
    } while (0)

/* The UTF-8 of combining mark U+0300 + i, for i below 0x70. */
static size_t mark_utf8(unsigned i, char *out) {
    uint32_t cp = 0x300 + i;
    out[0] = (char)(0xc0 | cp >> 6);
    out[1] = (char)(0x80 | (cp & 0x3f));
    return 2;
}

static size_t count(const uint32_t *marks) {
    size_t n = 0;
    while (marks[n]) n++;
    return n;
}

static void test_stacked_marks(void) {
    struct backmux_screen *s = backmux_screen_new(3, 20);
    char in[256];
    size_t n = 0;
    in[n++] = 'a';
    for (unsigned i = 0; i < 8; i++) n += mark_utf8(i, in + n);
    in[n++] = 'b';
    backmux_screen_feed(s, in, n);
    backmux_screen_feed(s, "\r\na", 3);
    for (unsigned i = 0; i < 8; i++) n += mark_utf8(i, in + n); /* the same marks again, after "b" */
    backmux_screen_feed(s, in + n - 16, 16);
    struct backmux_snapshot snap;
    CHECK(backmux_screen_snapshot(s, &snap) == 0, "snapshot");
    const struct backmux_cell *a = &snap.cells[0], *b = &snap.cells[1], *again = &snap.cells[20];
    const uint32_t *marks = backmux_marks(a->marks);
    CHECK(a->ch == 'a' && a->width == 1 && count(marks) == 8, "a with %zu marks", count(marks));
    bool in_order = true;
    for (unsigned i = 0; i < 8 && marks[i]; i++) in_order &= marks[i] == 0x300 + i;
    CHECK(in_order, "the marks are kept in order");
    CHECK(b->ch == 'b' && b->marks == 0, "a cell without marks carries id 0");
    CHECK(again->marks == a->marks, "one sequence has one id (%u, %u)", again->marks, a->marks);
    char text[512];
    backmux_snapshot_row_text(&snap, 0, text, sizeof(text));
    CHECK(strlen(text) == 2 + 16 && !memcmp(text, in, 18), "row text keeps every mark");
    backmux_snapshot_free(&snap);
    backmux_screen_free(s);
}

/* A cell keeps 30 marks, as many as the Stream-Safe Text Format allows;
 * the rest are dropped and the next character takes the next cell. */
static void test_mark_limit(void) {
    struct backmux_screen *s = backmux_screen_new(2, 10);
    char in[128];
    size_t n = 0;
    in[n++] = 'x';
    for (unsigned i = 0; i < 35; i++) n += mark_utf8(i, in + n);
    in[n++] = 'y';
    backmux_screen_feed(s, in, n);
    /* Marks that arrive in a later write join the glyph before them. */
    backmux_screen_feed(s, "e", 1);
    backmux_screen_feed(s, "\xcc\x81", 2);
    struct backmux_snapshot snap;
    CHECK(backmux_screen_snapshot(s, &snap) == 0, "snapshot");
    CHECK(snap.cells[0].ch == 'x' && count(backmux_marks(snap.cells[0].marks)) == 30, "x keeps %zu marks",
          count(backmux_marks(snap.cells[0].marks)));
    CHECK(snap.cells[1].ch == 'y' && snap.cells[1].marks == 0, "y takes the next cell");
    const uint32_t *late = backmux_marks(snap.cells[2].marks);
    CHECK(snap.cells[2].ch == 'e' && late[0] == 0x301 && late[1] == 0, "a mark in a later write joins its glyph");
    backmux_snapshot_free(&snap);
    backmux_screen_free(s);
}

/* The screen's table is rebuilt from the cells on the screen when it
 * fills: a screen that has shown hundreds of thousands of distinct
 * sequences still keeps the marks of every cell it shows. */
static void test_screen_table_compacts(void) {
    struct backmux_screen *s = backmux_screen_new(2, 10);
    char kept[16];
    size_t kn = 0;
    kept[kn++] = 'q';
    kn += mark_utf8(0x10, kept + kn);
    kn += mark_utf8(0x20, kept + kn);
    backmux_screen_feed(s, kept, kn);
    enum { GLYPHS = 300000 }; /* 4 characters each: more than the 2^20 a screen's table holds */
    char *in = malloc((size_t)GLYPHS * 8);
    size_t n = 0;
    unsigned last = 0;
    for (unsigned g = 0; g < GLYPHS; g++) {
        if (g % 9 == 0) memcpy(in + n, "\033[2;1H", 6), n += 6;
        last = g;
        in[n++] = 'z';
        n += mark_utf8(g % 0x70, in + n);
        n += mark_utf8(g / 0x70 % 0x70, in + n);
        n += mark_utf8(g / 0x70 / 0x70 % 0x70, in + n);
    }
    backmux_screen_feed(s, in, n);
    free(in);
    struct backmux_snapshot snap;
    CHECK(backmux_screen_snapshot(s, &snap) == 0, "snapshot");
    const uint32_t *first = backmux_marks(snap.cells[0].marks);
    CHECK(snap.cells[0].ch == 'q' && first[0] == 0x310 && first[1] == 0x320 && first[2] == 0,
          "a cell written before the table filled keeps its marks");
    const struct backmux_cell *end = &snap.cells[10 + last % 9];
    const uint32_t *marks = backmux_marks(end->marks);
    CHECK(end->ch == 'z' && marks[0] == 0x300 + last % 0x70 && marks[1] == 0x300 + last / 0x70 % 0x70 &&
              marks[2] == 0x300 + last / 0x70 / 0x70 % 0x70 && marks[3] == 0,
          "a cell written after the table filled has its marks");
    backmux_snapshot_free(&snap);
    backmux_screen_free(s);
}

static bool same_cells(const struct backmux_snapshot *x, const struct backmux_snapshot *y) {
    if (x->rows != y->rows || x->cols != y->cols) return false;
    for (size_t i = 0; i < (size_t)x->rows * x->cols; i++) {
        const struct backmux_cell *a = &x->cells[i], *b = &y->cells[i];
        uint32_t ac = a->ch ? a->ch : ' ', bc = b->ch ? b->ch : ' ';
        if (a->width != b->width || (a->width && (ac != bc || a->marks != b->marks))) return false;
    }
    return true;
}

static void test_snapshot_round_trip(void) {
    struct backmux_screen *s = backmux_screen_new(3, 12);
    char in[128];
    size_t n = 0;
    memcpy(in, "plain ", 6), n = 6;
    in[n++] = 'o';
    for (unsigned i = 0; i < 12; i++) n += mark_utf8(i, in + n);
    memcpy(in + n, "\xe4\xb8\xad\xcc\x81", 5), n += 5; /* a wide character with a mark */
    backmux_screen_feed(s, in, n);
    struct backmux_snapshot a, b;
    CHECK(backmux_screen_snapshot(s, &a) == 0, "snapshot");
    unsigned char *blob = NULL;
    size_t len = 0;
    CHECK(backmux_snapshot_serialize(&a, &blob, &len) == 0, "serialize");
    size_t header = 8 + 8 + 2 + 8 + 4 + 1 + 4 + 4 + 2;
    CHECK(len == header + 36 * 16 + 13 * 4, "a plain cell takes 16 bytes and a mark 4 (%zu)", len);
    CHECK(backmux_snapshot_parse(blob, len, &b) == 0, "parse");
    CHECK(same_cells(&a, &b), "the parsed cells keep their marks");
    backmux_snapshot_free(&b);
    CHECK(backmux_snapshot_parse(blob, len - 1, &b) == -1, "a truncated snapshot is refused");
    unsigned char *longer = malloc(len + 1);
    memcpy(longer, blob, len);
    longer[len] = 0;
    CHECK(backmux_snapshot_parse(longer, len + 1, &b) == -1, "a snapshot with bytes after its cells is refused");
    free(longer);
    size_t o_marks = header + 6 * 16 + 15; /* the mark count of the 'o' */
    CHECK(blob[o_marks] == 12, "mark count where expected (%u)", blob[o_marks]);
    blob[o_marks] = 31;
    CHECK(backmux_snapshot_parse(blob, len, &b) == -1, "more than 30 marks is refused");
    blob[o_marks] = 12;
    blob[header + 6 * 16] = 0; /* the 'o' made blank, its marks left */
    CHECK(backmux_snapshot_parse(blob, len, &b) == -1, "marks on a blank cell are refused");
    free(blob);

    char *rep = NULL;
    size_t rlen = 0, cap = 0;
    CHECK(backmux_snapshot_repaint(&a, &rep, &rlen, &cap) == 0, "repaint");
    struct backmux_screen *t = backmux_screen_new(3, 12);
    backmux_screen_feed(t, rep, rlen);
    struct backmux_snapshot c;
    CHECK(backmux_screen_snapshot(t, &c) == 0, "snapshot of the repaint");
    CHECK(same_cells(&a, &c), "a repaint draws every mark");
    free(rep);
    backmux_snapshot_free(&c);
    backmux_snapshot_free(&a);
    backmux_screen_free(t);
    backmux_screen_free(s);
}

static void test_process_table(void) {
    uint32_t two[2] = {0x301, 0x302};
    uint32_t id = backmux_marks_of(two, 2);
    CHECK(id != 0 && backmux_marks_of(two, 2) == id, "one id for one sequence");
    CHECK(backmux_marks_of(two, 0) == 0 && backmux_marks(0)[0] == 0, "no marks: id 0, no characters");
    uint32_t three = backmux_marks_add(id, 0x303);
    const uint32_t *m = backmux_marks(three);
    CHECK(m[0] == 0x301 && m[1] == 0x302 && m[2] == 0x303 && m[3] == 0, "a mark added after the others");
    struct backmux_cell c = {.ch = 'e', .marks = three, .width = 1};
    char u[BACKMUX_CELL_UTF8];
    size_t n = backmux_cell_utf8(&c, u);
    CHECK(n == 7 && !memcmp(u, "e\xcc\x81\xcc\x82\xcc\x83", 7), "a cell's text in UTF-8");
}

int main(void) {
    test_stacked_marks();
    test_mark_limit();
    test_screen_table_compacts();
    test_snapshot_round_trip();
    test_process_table();
    if (failures) {
        fprintf(stderr, "marks_test: %d failure(s)\n", failures);
        return 1;
    }
    printf("marks_test: all passed\n");
    return 0;
}
