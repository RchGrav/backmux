/* A capture returns a serialized frame through a private file. Open the
 * reader before submitting the request so the compositor can unlink it. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/screen.h"
#include <sys/mman.h>

static int request(const struct backmux_store *store, const char *action) {
    const char *id = getenv("BACKMUX_VIEW_SESSION");
    if (!id) id = "-";
    char req[240], answer[512];
    if (strlen(action) > 150 || strpbrk(action, " \t\n\r") || !*action ||
        backmux_checked_snprintf(req, sizeof(req), "view %s %s", id, action) != 0) {
        fprintf(stderr, "backmux: use send --mux --mouse move,COL,ROW or see backmux help send\n");
        return 1;
    }
    if (backmux_ask_terminal(store, req, 3000, "screenshot --mux", answer, sizeof(answer)) != 0) return 1;
    if (strncmp(answer, "ok", 2)) {
        fprintf(stderr, "backmux: %s\n", answer);
        return 1;
    }
    return 0;
}

int backmux_mux_pointer(const struct backmux_store *store, int argc, char **argv) {
    if (argc == 3 && !strcmp(argv[1], "--mouse") && strpbrk(argv[2], ".,") &&
        argv[2][0] != '.' && strncmp(argv[2], "share", 5)) return request(store, argv[2]);
    if (argc == 3 && !strcmp(argv[1], "--share") && !getenv("BACKMUX_VIEW_SESSION")) {
        char action[64];
        if (backmux_checked_snprintf(action, sizeof(action), "share,%s", argv[2]) == 0) {
            int rc = request(store, action);
            if (!rc) {
                if (!strcmp(argv[2], "off")) puts("Terminal access off.");
                else printf("Broker %s can see all panes and control the pointer. Use /view off in the interface to stop access.\n", argv[2]);
            }
            return rc;
        }
    }
    fprintf(stderr, "usage: backmux send --mux --mouse ACTION,COL,ROW[,END_COL,END_ROW]\n"
                    "       backmux send --mux --share BROKER_ID|off\n");
    return 1;
}

int backmux_mux_snapshot(const struct backmux_store *store, struct backmux_snapshot *snap) {
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(dir, sizeof(dir), "%s/chat", store->base) != 0) return 1;
    int writer = backmux_open_unique_temp(dir, "view", 0600, path, sizeof(path));
    if (writer < 0) {
        fprintf(stderr, "backmux: cannot prepare a frame. Open a terminal with backmux shell.\n");
        return 1;
    }
    int fd = backmux_open_owned_file_no_symlink(path, NULL);
    close(writer);
    int rc = 1;
    if (fd >= 0 && !request(store, strrchr(path, '/') + 1)) {
        struct stat st;
        if (fstat(fd, &st) == 0 && st.st_size > 0 && st.st_size <= 128 * 1024 * 1024) {
            size_t len = (size_t)st.st_size;
            void *buf = mmap(NULL, len, PROT_READ, MAP_PRIVATE, fd, 0);
            if (buf != MAP_FAILED) {
                rc = backmux_snapshot_parse(buf, len, snap) != 0;
                munmap(buf, len);
            }
        }
        /* Overlay cells carry palette indexes. Resolve them with the same
         * palette as pane screenshots before rendering the PNG. */
        if (!rc) {
            struct backmux_screen *screen = backmux_screen_new(2, 2);
            if (screen) {
                uint8_t fg[3], bg[3], palette[256][3];
                backmux_screen_palette(screen, fg, bg, palette);
                backmux_screen_free(screen);
                for (size_t i = 0; i < (size_t)snap->cols * snap->rows; i++) {
                    struct backmux_cell *c = &snap->cells[i];
                    if (c->flags & BACKMUX_CELL_FG_INDEXED) memcpy(c->fg, palette[c->fg_idx], 3);
                    if (c->flags & BACKMUX_CELL_BG_INDEXED) memcpy(c->bg, palette[c->bg_idx], 3);
                }
            }
        }
        if (rc) fprintf(stderr, "backmux: could not read the terminal frame. Check the terminal version.\n");
    }
    if (fd >= 0) close(fd);
    unlink(path);
    return rc;
}
