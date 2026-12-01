#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/runtime_internal.h"
#include "backmux/store.h"

int backmux_launch_layout_recipe(const struct backmux_invocation *inv, const struct backmux_store *store) {
    char *json = malloc(MAX_RECORD_BYTES + 1u);
    if (!json) return 1;
    size_t len = fread(json, 1, MAX_RECORD_BYTES + 1u, stdin);
    struct backmux_run_record recipe;
    bool read = len <= MAX_RECORD_BYTES && !ferror(stdin) && !memchr(json, '\0', len);
    if (read) json[len] = '\0';
    int rc = read ? backmux_parse_layout_recipe(json, &recipe) : -1;
    free(json);
    if (rc != 0) {
        fprintf(stderr, "backmux: error: invalid layout recipe\n");
        return BACKMUX_EXIT_USAGE;
    }

    struct backmux_restore plan;
    rc = backmux_restore_plan(&recipe, &plan);
    if (rc != 0) goto out;
    if (plan.note[0]) backmux_sig_note(inv, "backmux: %s\n", plan.note);
    const struct backmux_recipe *r = &recipe.recipe;
    const char *cwd = plan.dir[0] ? plan.dir : r->has_working ? r->working : NULL;
    if (cwd && chdir(cwd) != 0) {
        fprintf(stderr, "backmux: error: cannot enter %s: %s\n", cwd, strerror(errno));
        rc = 1;
        goto out;
    }
    bool observed_size = backmux_term_size_valid(recipe.term.cols, recipe.term.rows);
    bool recipe_size = r->has_size && backmux_term_size_valid(r->size_cols, r->size_rows);
    struct backmux_start_options opts = {
        .console_mode = true,
        .auto_remove = recipe.auto_remove,
        .wait = r->mode_wait,
        .interactive_stdin = r->mode_interactive,
        .split_output = r->split_output,
        .argc = plan.argc ? plan.argc : r->argc,
        .argv = plan.argv ? plan.argv : r->argv,
        .exec_path = plan.exec_path ? plan.exec_path : r->has_executable ? r->executable : r->argv[0],
        .envc = r->envc,
        .env = r->env,
        .restart_delay_seconds = BACKMUX_RESTART_BACKOFF,
        .size_cols = observed_size ? (int)recipe.term.cols : recipe_size ? r->size_cols : 0,
        .size_rows = observed_size ? (int)recipe.term.rows : recipe_size ? r->size_rows : 0,
        .user_mode = r->mode_chat,
        .working = r->explicit_working && r->has_working ? r->working : NULL,
        .no_working = !r->has_working,
        .initial_input = plan.input,
        .env_source = r->has_env_source ? r->env_source : NULL,
    };
    rc = backmux_perform_start_options(inv, store, &opts);
out:
    backmux_restore_free(&plan);
    backmux_free_run_record(&recipe);
    return rc ? 1 : 0;
}
