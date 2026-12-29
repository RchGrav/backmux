#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"

static bool all_lower_hex(const char *s, size_t len) {
    for (size_t i = 0; i < len; i++) {
        if (!isdigit((unsigned char)s[i]) && !(s[i] >= 'a' && s[i] <= 'f')) return false;
    }
    return true;
}

bool backmux_valid_id(const char *id) {
    return id && strlen(id) == ID_HEX_LEN && all_lower_hex(id, ID_HEX_LEN);
}

bool backmux_record_json_filename_id(const char *name, char *id, size_t n) {
    if (!name || !backmux_has_suffix(name, ".json")) return false;
    size_t id_len = strlen(name) - 5;
    if (id_len + 1 > n) return false;
    memcpy(id, name, id_len);
    id[id_len] = '\0';
    return backmux_valid_id(id);
}

/* A pane's label (docs/map-spec.md, section 2): "2C" is window 2's quad
 * C, and with "z3" after it in zone 3. With a w first ("w2C", "w2"), the
 * quad may be left out (window 2) and either case is read. *zone is 0 when
 * no zone is given (the zone on screen) and *quad 0 when no quad is. Why a
 * capital quad without the w: a label is never read as a number, a size,
 * a PID or a process ID, which is lowercase hex. */
bool backmux_parse_label(const char *word, int *zone, int *win, char *quad) {
    bool w = word && (word[0] == 'w' || word[0] == 'W');
    if (w) word++;
    if (!word || word[0] < '1' || word[0] > '9') return false;
    size_t i = 1;
    char q = 0;
    int z = 0;
    if (word[i] && strchr(w ? "ABCDabcd" : "ABCD", word[i])) q = (char)toupper((unsigned char)word[i++]);
    if (!w && !q) return false;
    if (word[i] == 'z' || word[i] == 'Z') {
        if (word[i + 1] < '1' || word[i + 1] > '9') return false;
        z = word[i + 1] - '0';
        i += 2;
    }
    if (word[i]) return false;
    *zone = z;
    *win = word[0] - '0';
    *quad = q;
    return true;
}

/* The label as people see it: "2", "2C", "2Cz3" (zone 0: none). */
void backmux_format_label(char *out, size_t n, int zone, int win, char quad) {
    char z[12] = "";
    if (zone > 0) snprintf(z, sizeof(z), "z%d", zone);
    if (quad) snprintf(out, n, "%d%c%s", win, quad, z);
    else snprintf(out, n, "%d%s", win, z);
}

bool backmux_valid_id_prefix(const char *id) {
    if (!id) return false;
    size_t len = strlen(id);
    return len >= 1 && len <= ID_HEX_LEN && all_lower_hex(id, len);
}

/* A peer sender or alias token in an @machine claim: 1..=ALIAS_MAX_LEN ASCII
 * bytes from [A-Za-z0-9_.-], never starting with '-' or '.', never ending
 * with '.', and never containing "..". Kept aligned with Rust
 * chat_addresses::valid_peer_token() so broker.c never strips valid peer claims. */
static bool valid_peer_token(const char *s) {
    if (!s) return false;
    size_t len = strlen(s);
    if (len == 0 || len > ALIAS_MAX_LEN || s[0] == '-' || s[0] == '.' || s[len - 1] == '.') return false;
    bool prev_dot = false;
    for (size_t i = 0; i < len; i++) {
        unsigned char c = (unsigned char)s[i];
        if (c == '.') {
            if (prev_dot) return false;
            prev_dot = true;
        } else if (isalnum(c) || c == '_' || c == '-') {
            prev_dot = false;
        } else {
            return false;
        }
    }
    return true;
}

bool backmux_valid_at_machine(const char *word) {
    const char *at = word ? strchr(word, '@') : NULL;
    char name[ALIAS_MAX_LEN + 1];
    if (!at || (size_t)(at - word) >= sizeof(name) || strchr(at + 1, '@')) return false;
    memcpy(name, word, (size_t)(at - word));
    name[at - word] = '\0';
    return (valid_peer_token(name) || backmux_valid_id_prefix(name)) && valid_peer_token(at + 1);
}

/* Process and inbox names exclude full process IDs to avoid ambiguity with
 * ID resolution. A leading hyphen is also invalid because it denotes an option. */
bool backmux_valid_alias(const char *alias) {
    if (!alias) return false;
    size_t len = strlen(alias);
    /* A leading dash would read as a flag wherever the name is a target. */
    if (len == 0 || len > ALIAS_MAX_LEN || alias[0] == '-' || backmux_valid_id(alias)) return false;
    for (size_t i = 0; i < len; i++) {
        unsigned char c = (unsigned char)alias[i];
        if (!(isalnum(c) || c == '_' || c == '-')) return false;
    }
    return true;
}

/* A name as help shows it ("Sleek Carbon") back to the name: lower case,
 * spaces for underscores. Why: help shows names in that polite form, so
 * whoever types one back - in a command, or in chat's recipient search -
 * must reach the process. True only when the word needed it (a space or a
 * capital) and the result is a valid name. */
bool backmux_friendly_name(const char *word, char *out, size_t n) {
    if (!word || !out || n == 0) return false;
    size_t len = strlen(word);
    if (len >= n) return false;
    bool changed = false;
    for (size_t i = 0; i <= len; i++) {
        unsigned char c = (unsigned char)word[i];
        if (c == ' ') c = '_', changed = true;
        else if (isupper(c)) c = (unsigned char)tolower(c), changed = true;
        out[i] = (char)c;
    }
    return changed && backmux_valid_alias(out);
}

/* Whether s starts with the first n bytes of want, as names are searched:
 * any case, and a space matches an underscore, so a name typed as help
 * shows it ("sleek carbon") finds sleek_carbon (chat's recipient search). */
bool backmux_name_starts_like(const char *s, const char *want, size_t n) {
    for (size_t i = 0; i < n; i++) {
        int a = tolower((unsigned char)s[i]), b = tolower((unsigned char)want[i]);
        if (a == ' ') a = '_';
        if (b == ' ') b = '_';
        if (!s[i] || a != b) return false;
    }
    return true;
}

/* The polite form of a name, for people and agents to read: "sleek_carbon"
 * shows as "Sleek Carbon". The underscore form exists for the Docker
 * resemblance; help shows this one (backmux_friendly_name reads it back). */
void backmux_friendly_display(const char *name, char *out, size_t n) {
    if (!out || n == 0) return;
    size_t i = 0;
    bool start = true;
    for (; name && name[i] && i + 1 < n; i++) {
        unsigned char c = (unsigned char)name[i];
        if (c == '_') {
            out[i] = ' ';
            start = true;
            continue;
        }
        out[i] = (char)(start ? toupper(c) : c);
        start = c == '-';
    }
    out[i] = '\0';
}

bool backmux_valid_record(const struct backmux_run_record *r) {
    if (!r || !backmux_valid_id(r->id) || (r->run_id[0] && !backmux_valid_id(r->run_id))) return false;
    if (r->has_state && !strcmp(r->state, "created"))
        return r->pid == 0 && r->pgid == 0 && r->sid == 0 && !r->has_started_at;
    return r->pid > 0 && r->pgid > 1;
}

static int parse_id_number_env(const char *s, unsigned long long *out) {
    if (!s || !*s) return -1;
    char *end = NULL;
    errno = 0;
    unsigned long long v = strtoull(s, &end, 10);
    if (end == s || *end != '\0' || errno != 0) return -1;
    *out = v;
    return 0;
}

int backmux_parse_uid_env(const char *s, uid_t *out) {
    unsigned long long v = 0;
    if (parse_id_number_env(s, &v) != 0) return -1;
    uid_t narrowed = (uid_t)v;
    if ((unsigned long long)narrowed != v) return -1;
    *out = narrowed;
    return 0;
}

int backmux_parse_gid_env(const char *s, gid_t *out) {
    unsigned long long v = 0;
    if (parse_id_number_env(s, &v) != 0) return -1;
    gid_t narrowed = (gid_t)v;
    if ((unsigned long long)narrowed != v) return -1;
    *out = narrowed;
    return 0;
}
