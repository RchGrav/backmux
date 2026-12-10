#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/access.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"

int backmux_detect_invocation(struct backmux_invocation *inv, bool requested_system) {
    memset(inv, 0, sizeof(*inv));
    inv->euid_root = (geteuid() == 0);
    inv->requested_system = requested_system;
    inv->invoking_uid = getuid();
    inv->invoking_gid = getgid();
    snprintf(inv->invoking_user, sizeof(inv->invoking_user), "%s", "");
    snprintf(inv->invoking_home, sizeof(inv->invoking_home), "%s", "");

    if (!inv->euid_root) {
        return 0;
    }

    const char *su = getenv("SUDO_UID");
    const char *sg = getenv("SUDO_GID");
    const char *sn = getenv("SUDO_USER");
    uid_t uid = 0;
    gid_t gid = 0;
    if (backmux_parse_uid_env(su, &uid) == 0 && backmux_parse_gid_env(sg, &gid) == 0 && sn && *sn) {
        struct backmux_passwd_entry pw;
        if (backmux_lookup_passwd_by_uid(uid, &pw) == 0 && pw.home[0]) {
            const char *home = pw.home;
#ifdef BACKMUX_TESTING
            const char *home_override = getenv("BACKMUX_TEST_INVOKING_HOME");
            if (home_override && *home_override) {
                home = home_override;
            }
#endif
            inv->have_sudo_user = true;
            inv->invoking_uid = uid;
            inv->invoking_gid = gid;
            if (backmux_checked_snprintf(inv->invoking_user, sizeof(inv->invoking_user), "%s", sn) != 0 ||
                backmux_checked_snprintf(inv->invoking_home, sizeof(inv->invoking_home), "%s", home) != 0) {
                return -1;
            }
            return 0;
        }
    }

    inv->have_sudo_user = false;
    inv->invoking_uid = 0;
    inv->invoking_gid = 0;
    if (backmux_checked_snprintf(inv->invoking_user, sizeof(inv->invoking_user), "%s", "root") != 0) {
        return -1;
    }
    return 0;
}

int backmux_init_invoking_user_store(const struct backmux_invocation *inv, struct backmux_store *store) {
    if (!inv || !inv->have_sudo_user || !inv->invoking_home[0]) {
        errno = EINVAL;
        return -1;
    }
    return backmux_init_user_store_from_home(inv->invoking_home, store);
}

int backmux_init_personal_store(const struct backmux_invocation *inv, struct backmux_store *store) {
    const char *home = inv && inv->have_sudo_user && inv->invoking_home[0] ? inv->invoking_home : getenv("HOME");
    return backmux_init_user_store_from_home(home, store);
}

int backmux_resolve_home(const struct backmux_invocation *inv, char *out, size_t cap) {
    if (!out || cap == 0) return -1;
    out[0] = '\0';
    if (inv && inv->euid_root && inv->have_sudo_user && inv->invoking_home[0] == '/') {
        return backmux_checked_snprintf(out, cap, "%s", inv->invoking_home) == 0 ? 0 : -1;
    }
    const char *env_home = getenv("HOME");
    if (env_home != NULL) {
        if (env_home[0] != '/') return -1; /* refuse empty or relative HOME */
        return backmux_checked_snprintf(out, cap, "%s", env_home) == 0 ? 0 : -1;
    }
    struct backmux_passwd_entry pw;
    if (backmux_lookup_passwd_by_uid(geteuid(), &pw) == 0 && pw.home[0] == '/') {
        return backmux_checked_snprintf(out, cap, "%s", pw.home) == 0 ? 0 : -1;
    }
    return -1;
}
