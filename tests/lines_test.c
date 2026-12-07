/* Unit tests for box-drawing lines (src/screen/lines.c): lines join where
 * they meet, a heavy arm wins over a light one, a box laid over light lines
 * keeps the lines that reach its edge, and lines past the grid are cut. */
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

#define PIECE(l, x, y, want) CHECK(backmux_lines_piece(l, x, y) == (want), "(%d,%d) is U+%04X, want U+%04X", x, y, \
                                   (unsigned)backmux_lines_piece(l, x, y), (unsigned)(want))

int main(void) {
    uint8_t cells[9 * 9];
    struct backmux_lines l;

    /* a light grid: corners, tees and a crossing */
    backmux_lines_init(&l, cells, 9, 9);
    backmux_lines_rect(&l, 0, 0, 9, 9, BACKMUX_LINE_LIGHT);
    backmux_lines_hline(&l, 4, 0, 8, BACKMUX_LINE_LIGHT);
    backmux_lines_vline(&l, 4, 0, 8, BACKMUX_LINE_LIGHT);
    PIECE(&l, 0, 0, 0x250c); /* ┌ */
    PIECE(&l, 8, 8, 0x2518); /* ┘ */
    PIECE(&l, 4, 0, 0x252c); /* ┬ */
    PIECE(&l, 4, 4, 0x253c); /* ┼ */
    PIECE(&l, 2, 2, 0);      /* no line */

    /* a heavy box drawn over it joins the light lines it crosses */
    backmux_lines_rect(&l, 4, 4, 5, 5, BACKMUX_LINE_HEAVY);
    PIECE(&l, 4, 4, 0x2546); /* ╆: light up and left, heavy down and right */
    PIECE(&l, 8, 8, 0x251b); /* ┛: the grid's corner under the box's */
    PIECE(&l, 6, 4, 0x2501); /* ━ */
    CHECK(backmux_lines_weight(&l, 6, 4) == BACKMUX_LINE_HEAVY, "the box's edge is not heavy");
    CHECK(backmux_lines_weight(&l, 2, 4) == BACKMUX_LINE_LIGHT, "the grid's line is not light");

    /* a box laid over the grid: inside it only the arms leading out stay */
    backmux_lines_init(&l, cells, 9, 9);
    backmux_lines_rect(&l, 0, 0, 9, 9, BACKMUX_LINE_LIGHT);
    backmux_lines_hline(&l, 4, 0, 8, BACKMUX_LINE_LIGHT);
    backmux_lines_vline(&l, 4, 0, 8, BACKMUX_LINE_LIGHT);
    backmux_lines_cut(&l, 2, 2, 5, 5);
    PIECE(&l, 4, 2, 0x2575); /* ╵: the grid's line from above */
    PIECE(&l, 2, 4, 0x2574); /* ╴: the grid's line from the left */
    PIECE(&l, 4, 4, 0);      /* hidden */
    PIECE(&l, 4, 1, 0x2502); /* outside: untouched */
    backmux_lines_rect(&l, 2, 2, 5, 5, BACKMUX_LINE_HEAVY);
    backmux_lines_vline(&l, 4, 2, 6, BACKMUX_LINE_HEAVY);
    PIECE(&l, 4, 2, 0x2548); /* ╈: the grid's line meets the box's middle line */
    PIECE(&l, 2, 4, 0x2528); /* ┨ */
    PIECE(&l, 6, 4, 0x2520); /* ┠ */
    PIECE(&l, 4, 4, 0x2503); /* ┃: the grid's line under the box is hidden */
    PIECE(&l, 3, 2, 0x2501); /* ━ */

    /* lines that run past the grid keep their arms to its edge */
    backmux_lines_init(&l, cells, 9, 9);
    backmux_lines_hline(&l, 0, -3, 2, BACKMUX_LINE_LIGHT);
    backmux_lines_vline(&l, 8, 6, 20, BACKMUX_LINE_HEAVY);
    PIECE(&l, 0, 0, 0x2500); /* ─ */
    PIECE(&l, 2, 0, 0x2574); /* ╴ */
    PIECE(&l, 8, 8, 0x2503); /* ┃ */
    PIECE(&l, 8, 6, 0x257b); /* ╻ */
    CHECK(backmux_line_piece(0, 0, 0, 0) == 0, "no arms is not 0");
    CHECK(backmux_line_piece(2, 2, 2, 2) == 0x254b, "four heavy arms is not ╋");

    if (failures) fprintf(stderr, "lines-test: %d failed\n", failures);
    else printf("PASS: box-drawing lines\n");
    return failures ? 1 : 0;
}
