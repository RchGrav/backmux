#pragma once
#ifndef BACKMUX_CORE_H
#define BACKMUX_CORE_H

#include "backmux/config.h"
#include "backmux/types.h"

int backmux_capture_gap(const char *log_path, const char *suffix, uint64_t through);

struct sha256_ctx {
    uint32_t h[8];
    uint64_t len;
    unsigned char buf[64];
    size_t off;
};

/* util */
_Noreturn void backmux_die_errno(const char *msg);
void backmux_sig_note(const struct backmux_invocation *inv, const char *fmt, ...);
int backmux_checked_snprintf(char *dst, size_t n, const char *fmt, ...);
/* True when s contains any C0 (< 0x20, 0x7f) or C1 (U+0080..U+009F) control character. */
bool backmux_has_control_chars(const char *s);
bool backmux_has_suffix(const char *s, const char *suffix);
int backmux_write_all(int fd, const void *buf, size_t n);
/* Milliseconds on a clock that only goes forward: for waits that must
 * last as long as they say, however long each look takes. */
int64_t backmux_monotonic_ms(void);
void backmux_close_stdio_to_devnull(void);
int backmux_format_argv_human(char *dst, size_t n, int argc, char **argv);
/* Splits a command line into words as a POSIX shell would, without
 * expansion: the reverse of backmux_format_argv_human (core/words.c). The
 * words are allocated (backmux_free_argv_alloc); argv ends with NULL. -1
 * with EINVAL for an unclosed quote. */
int backmux_split_words(const char *line, char ***argv, int *argc);
int backmux_read_exec_handshake(int fd, int *child_errno);
int backmux_read_exec_handshake_msg(int fd, int *child_errno, char *msg, size_t msg_cap);
void backmux_write_exec_handshake_msg(int fd, int err_no, const char *msg);
void backmux_format_rfc3339_utc_from_ns(int64_t unix_ns, char *out, size_t n);
void backmux_format_duration_human(int64_t seconds, char *out, size_t n);
bool backmux_parse_rfc3339_utc_to_ns(const char *s, int64_t *out_ns);
const char *backmux_run_id_display(const char *id, char out[ID_DISPLAY_HEX_LEN + 1]);
int backmux_copy_argv(char ***out, int argc, char **argv);
/* THE terminal-size grammar, shared by --size, backmux config set detach-size
 * and backmux resize: two words "COLS ROWS", or one word "COLSxROWS". second
 * may be NULL. Returns how many words the size took (1 or 2), or -1 with a
 * one-line reason in why: missing or non-numeric words, zero, negative, and
 * anything beyond BACKMUX_TERM_MAX_DIM are all refused. */
int backmux_parse_term_size(const char *first, const char *second, int *cols, int *rows, char *why, size_t why_n);
bool backmux_term_size_valid(long cols, long rows);

/* validate */
bool backmux_valid_id(const char *id);
bool backmux_valid_id_prefix(const char *id);
bool backmux_parse_label(const char *word, int *zone, int *win, char *quad);
void backmux_format_label(char *out, size_t n, int zone, int win, char quad);
#define BACKMUX_LABEL_MAX 8 /* "w9Dz9" and its end */
bool backmux_valid_alias(const char *alias);
/* NAME@MACHINE: a process name or ID (or an inbox name) on a remote machine,
 * as a command's target or a message's sender
 * (docs/linked-workspaces.md, section 11, rule 2). */
#define BACKMUX_AT_MACHINE_MAX (2 * ALIAS_MAX_LEN + 2)
bool backmux_valid_at_machine(const char *word);
bool backmux_friendly_name(const char *word, char *out, size_t n);
void backmux_friendly_display(const char *name, char *out, size_t n);
bool backmux_name_starts_like(const char *s, const char *want, size_t n);
bool backmux_valid_record(const struct backmux_run_record *r);
bool backmux_record_json_filename_id(const char *name, char *id, size_t n);
int backmux_parse_uid_env(const char *s, uid_t *out);
int backmux_parse_gid_env(const char *s, gid_t *out);

/* sha256 */
void backmux_sha256_init(struct sha256_ctx *c);
void backmux_sha256_update(struct sha256_ctx *c, const void *data, size_t n);
void backmux_sha256_final(struct sha256_ctx *c, unsigned char out[32]);
void backmux_sha256_update_nul_field(struct sha256_ctx *ctx, const char *s);
void backmux_hex_encode(const unsigned char *bytes, size_t n, char *out, size_t out_n);
/* Drop control characters from untrusted message text, escape sequences whole;
 * keeps newlines and tabs. Edits t in place; returns the new length. */
size_t backmux_strip_controls(char *t, size_t n);

/* fs */
int backmux_mkdir_p_mode(const char *dir, mode_t mode);
int backmux_chmod_dir_no_symlink(const char *dir, mode_t mode);
int backmux_chown_dir_no_symlink_if_root(const char *dir, uid_t uid, gid_t gid);
int backmux_read_owned_file_no_symlink(const char *path, char **out);
int backmux_read_owned_file_capped(const char *path, size_t max, char **out, size_t *len_out);
/* Whether two owned files of at most max bytes hold the same bytes; false
 * when either cannot be read. */
bool backmux_same_owned_files(const char *a, const char *b, size_t max);
int backmux_open_owned_file_no_symlink(const char *path, struct stat *st_out);
void backmux_supervisor_lock_log(const char *log_path);
int backmux_open_unique_temp(const char *dir, const char *prefix, mode_t mode, char *tmp, size_t tmp_n);
int backmux_open_append_no_symlink(const char *path);
bool backmux_path_exists(const char *path);

/* json */
void backmux_json_escape(FILE *f, const char *s);
int backmux_write_json_argv(FILE *f, int argc, char **argv);
int backmux_parse_json_string(const char *p, char *out, size_t n, const char **endp);
int backmux_json_value_length(const char *value, size_t *length);
int backmux_json_find_key(const char *j, const char *k, const char **v);
int backmux_json_get_i64(const char *j, const char *k, int64_t *out);
int backmux_json_get_u64(const char *j, const char *k, uint64_t *out);
int backmux_json_get_bool(const char *j, const char *k, bool *out);
int backmux_json_get_str(const char *j, const char *k, char *out, size_t n);
int backmux_json_get_argv_display(const char *j, char *out, size_t n);
int backmux_json_get_argv_alloc(const char *j, char ***argv_out, int *argc_out);
int backmux_json_get_env_alloc(const char *j, char ***env_out, int *envc_out);
int backmux_json_get_secrets_alloc(const char *j, char ***out, int *count_out);
int backmux_json_get_str_array_alloc(const char *j, const char *key, char ***out, int *count_out);
void backmux_free_argv_alloc(char **argv, int argc);

#endif /* BACKMUX_CORE_H */
