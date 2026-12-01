/* Limit the host process table to the managed group and its descendants. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/store.h"

struct pid_set {
    pid_t *items;
    size_t length, capacity;
};

static int add_pid(pid_t pid, void *arg) {
    struct pid_set *set = arg;
    if (pid <= 1) return 0;
    for (size_t i = 0; i < set->length; i++)
        if (set->items[i] == pid) return 0;
    if (set->length == set->capacity) {
        if (set->capacity > SIZE_MAX / 2 / sizeof(*set->items)) return -1;
        size_t cap = set->capacity ? set->capacity * 2 : 32;
        pid_t *items = realloc(set->items, cap * sizeof(*items));
        if (!items) return -1;
        set->items = items;
        set->capacity = cap;
    }
    set->items[set->length++] = pid;
    return 0;
}

static int host_ps(struct pid_set *set, int argc, char **argv) {
    char *ids = NULL;
    size_t len = 0;
    FILE *mem = open_memstream(&ids, &len);
    if (!mem) return 3;
    for (size_t i = 0; i < set->length; i++)
        fprintf(mem, "%s%ld", i ? "," : "", (long)set->items[i]);
    if (fclose(mem) != 0) {
        free(ids);
        return 3;
    }
    char **args = calloc((size_t)argc + 6, sizeof(*args));
    if (!args) {
        free(ids);
        return 3;
    }
    args[0] = "ps";
    args[1] = "-p";
    args[2] = ids;
    if (argc) memcpy(args + 3, argv, (size_t)argc * sizeof(*argv));
    else {
        args[3] = "-o";
        args[4] = "pid,ppid,user,stat,time,command";
    }
    fflush(stdout);
    pid_t child = fork();
    if (child == 0) {
        execv("/bin/ps", args);
        fprintf(stderr, "backmux top: cannot start /bin/ps: %s\n", strerror(errno));
        _exit(127);
    }
    free(args);
    free(ids);
    if (child < 0) return 3;
    int status;
    pid_t got;
    do got = waitpid(child, &status, 0); while (got < 0 && errno == EINTR);
    return got == child && WIFEXITED(status) ? WEXITSTATUS(status) : 3;
}

int backmux_cmd_top(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                 const struct backmux_store *system_store, int argc, char **argv) {
    int i = 1;
    while (i < argc) {
        const char *a = argv[i++];
        if (!strcmp(a, "-o") && i < argc) { i++; continue; }
        if ((!strncmp(a, "-o", 2) && a[2]) || !strcmp(a, "-f") || !strcmp(a, "-l") || !strcmp(a, "-ww"))
            continue;
        fprintf(stderr, "backmux top: unsupported process-table option '%s'\n", a);
        return BACKMUX_EXIT_USAGE;
    }
    struct backmux_resolved_target target;
    bool found = false, loaded = false;
    int rc = backmux_resolve_single(inv, user_store, system_store, "inspect", "top", argv[0], &target, &found);
    if (!found) return rc;
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX], boot[128];
    rc = backmux_load_target_record(&target, false, &r, path, sizeof(path), &loaded);
    if (!loaded) return rc;
    uint64_t here = backmux_current_pid_ns();
    bool local = !r.pid_ns || !here || r.pid_ns == here;
    if (!local || backmux_eval_state(&r, backmux_boot_id_or_null(boot)) != STATE_RUNNING) {
        fprintf(stderr, "backmux top: %s: running processes are unavailable in this environment\n", argv[0]);
        backmux_free_run_record(&r);
        return 1;
    }

    struct pid_set set = {0};
    bool denied = false;
    rc = backmux_for_each_group_process(r.pgid, r.sid, add_pid, &set, &denied);
    for (size_t j = 0; rc == 0 && j < set.length; j++)
        rc = backmux_proc_for_each_child(set.items[j], add_pid, &set);
    if (rc == 0 && set.length) rc = host_ps(&set, argc - 1, argv + 1);
    else {
        fprintf(stderr, "backmux top: %s: managed process table is unavailable\n", argv[0]);
        rc = 3;
    }
    free(set.items);
    backmux_free_run_record(&r);
    return rc;
}
