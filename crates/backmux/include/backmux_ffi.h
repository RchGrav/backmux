/* backmux_ffi.h - C interface to backmux (secrets vault and masker).
 *
 * Every fallible function accepts an optional error buffer (`err`, `err_cap`).
 * When `err` is non-NULL and `err_cap > 0`, the function writes a NUL-terminated
 * error message on failure and an empty string on success.
 *
 * Secret values returned by `bm_vault_get` must be freed with `bm_secret_free`,
 * which zeroes the buffer before releasing it. Byte buffers returned by masker
 * functions must be freed with `bm_bytes_free`.
 *
 * Note: FFI `catch_unwind` guards are a dev/test safeguard only; release
 * builds compiled with `panic=abort` abort directly on panic. */
#ifndef BACKMUX_FFI_H
#define BACKMUX_FFI_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef enum {
    BM_OK              =  0,
    BM_ERR_INVALID_ARG = -1,
    BM_ERR_IO          = -2,
    BM_ERR_DECRYPT     = -3,
    BM_ERR_CORRUPT     = -4,
    BM_ERR_MACHINE_ID  = -5,
    BM_ERR_NOT_FOUND   = -6,
    BM_ERR_INTERNAL    = -7
} bm_status_t;

typedef struct bm_vault       bm_vault_t;
typedef struct bm_masker      bm_masker_t;
typedef struct bm_mask_stream bm_mask_stream_t;

/* --- Secrets vault --- */

/* Checks a borrowed NUL-terminated name before showing it in a prompt.
 * Returns BM_OK for a valid name. The optional error buffer borrows err_cap
 * writable bytes for this call. Diagnostics omit the supplied name. */
int bm_vault_validate_name(const char *name, char *err, size_t err_cap);

/* Opens an existing vault at `path`, or prepares a new empty vault if the file
 * does not exist. Derives the vault key from the machine ID and current user
 * account. Returns NULL on failure. */
bm_vault_t *bm_vault_open(const char *path, char *err, size_t err_cap);

/* Zeroes the vault key and secret map in memory and frees the vault handle. */
void bm_vault_close(bm_vault_t *vault);

/* Reads the secret named `name` into a newly allocated NUL-terminated string
 * stored in `*out_value`. Free with `bm_secret_free`. Returns BM_ERR_NOT_FOUND
 * if the secret does not exist. */
int bm_vault_get(const bm_vault_t *vault,
                 const char *name,
                 char **out_value,
                 char *err,
                 size_t err_cap);

/* Borrows vault and name for the call. Returns an owned masked confirmation
 * or NULL on failure. Release the string with bm_secret_free. */
char *bm_vault_confirmation(const bm_vault_t *vault, const char *name);

/* Borrows vault and name for the call. Returns an owned masked list preview
 * or NULL on failure. Release the string with bm_secret_free. */
char *bm_vault_list_preview(const bm_vault_t *vault, const char *name);

/* Sets or updates the secret named `name` to `value` and atomically writes the
 * encrypted vault file with mode 0600. */
int bm_vault_set(bm_vault_t *vault,
                 const char *name,
                 const char *value,
                 char *err,
                 size_t err_cap);

/* Borrows all buffers. Under the vault lock, require an existing name
 * for replace, or an unused name when creating a credential. */
int bm_vault_write(bm_vault_t *vault, const char *name, const char *value,
                   bool replace, char *err, size_t err_cap);

/* Removes the secret named `name` and atomically writes the updated vault file.
 * Returns BM_ERR_NOT_FOUND if the secret does not exist. */
int bm_vault_remove(bm_vault_t *vault,
                    const char *name,
                    char *err,
                    size_t err_cap);

/* Lists all secret names in sorted order. Allocates an array of `*out_count`
 * NUL-terminated strings in `*out_names`. Free with `bm_vault_list_free`. */
int bm_vault_list(const bm_vault_t *vault,
                  char ***out_names,
                  size_t *out_count,
                  char *err,
                  size_t err_cap);

/* Frees a list returned by `bm_vault_list`. */
void bm_vault_list_free(char **names, size_t count);

/* Zeroes and frees a string returned by bm_vault_get, bm_vault_confirmation or bm_vault_list_preview. */
void bm_secret_free(char *secret);

/* Frees a byte buffer returned by `bm_masker_apply` or `bm_mask_stream_*`. */
void bm_bytes_free(uint8_t *buf, size_t len);

/* --- Secret masker --- */
#include "backmux_mask.h"

/* --- OAuth loopback relay --- */

typedef struct bm_oauth_relay bm_oauth_relay_t;

/* Callback table bridging local loopback connections to the remote tunnel
 * (SHIM_TCP_OPEN / SHIM_TCP_DATA / SHIM_TCP_CLOSE). Callbacks are invoked from
 * background relay threads and must remain valid until `bm_oauth_relay_stop`
 * returns. */
typedef struct {
    void *ctx;
    void (*on_open)(void *ctx, uint32_t conn_id, uint16_t port);
    void (*on_data)(void *ctx, uint32_t conn_id, const uint8_t *data, size_t len);
    void (*on_close)(void *ctx, uint32_t conn_id);
    void (*on_complete)(void *ctx);
} bm_oauth_callbacks_t;

/* Validates an incoming `https://` OAuth URL and extracts its loopback
 * `redirect_uri` port (1024..=65535) into `*out_port`. */
int bm_oauth_validate_url(const char *url,
                          uint16_t *out_port,
                          char *err,
                          size_t err_cap);

/* Validates `url`, binds the loopback port (`127.0.0.1:P` or `[::1]:P`), and
 * starts forwarding loopback connections through `callbacks`.
 * `timeout_secs == 0` uses the default 300s timeout. Returns NULL on failure. */
bm_oauth_relay_t *bm_oauth_relay_start(const char *url,
                                       const bm_oauth_callbacks_t *callbacks,
                                       uint32_t timeout_secs,
                                       char *err,
                                       size_t err_cap);

/* Returns 1 if `url` is a syntactically safe https:// URL on a known harness
 * OAuth sign-in host (even without an explicit redirect_uri= query param). */
int bm_oauth_is_known_signin_url(const char *url);

/* Binds loopback port `port` (>= 1024) directly and starts forwarding loopback
 * connections through `callbacks`. Used when the remote shim reports a
 * listening loopback port via SHIM_OAUTH_PORT. */
bm_oauth_relay_t *bm_oauth_relay_start_port(uint16_t port,
                                            const bm_oauth_callbacks_t *callbacks,
                                            uint32_t timeout_secs,
                                            char *err,
                                            size_t err_cap);

/* Returns the bound local loopback port, or 0 if `relay` is NULL. */
uint16_t bm_oauth_relay_port(const bm_oauth_relay_t *relay);

/* Writes remote tunnel bytes (SHIM_TCP_DATA) to local connection `conn_id`. */
int bm_oauth_relay_send(bm_oauth_relay_t *relay,
                        uint32_t conn_id,
                        const uint8_t *data,
                        size_t len,
                        char *err,
                        size_t err_cap);

/* Closes local connection `conn_id` in response to remote SHIM_TCP_CLOSE. */
void bm_oauth_relay_close_conn(bm_oauth_relay_t *relay, uint32_t conn_id);

/* Returns non-zero if the relay session timeout has elapsed. */
int bm_oauth_relay_is_expired(const bm_oauth_relay_t *relay);

/* Returns exact milliseconds left until relay expiration (0 if expired, -1 if NULL). */
int64_t bm_oauth_relay_remaining_ms(const bm_oauth_relay_t *relay);

/* Stops the listener, closes all active connections, joins relay threads, and
 * frees the relay handle. */
void bm_oauth_relay_stop(bm_oauth_relay_t *relay);

/* Uncovers one masked .env line (`ENV=bmv1:<vault_name>:<...tail5>`) only for a
 * verified Backmux-launched child/descendant matching `registry_id`.
 * Returned strings are freed via `bm_secret_free`. */
int bm_vault_uncover_dotenv_line(const bm_vault_t *vault,
                                 const char *line,
                                 const char *registry_id,
                                 const char *program,
                                 uint32_t child_pid,
                                 uint32_t launcher_pid,
                                 char **out_key,
                                 char **out_name,
                                 char **out_value,
                                 char *err,
                                 size_t err_cap);

/* --- MCP stdio server and registry --- */

typedef struct {
    const char *session_id;    /* Caller identity from --session <backmux_id> */
    const char *registry_path; /* NULL defaults to ~/.config/backmux/mcp.json */
    const char *vault_path;    /* Optional vault path for upstream secrets & masking */
    const char *backmux_bin;   /* NULL defaults to "backmux" */
    const char *expose_csv;    /* Optional comma-separated servers for --expose */
    const char *verbs_csv; /* Borrowed canonical names for the duration of bm_mcp_run_server. */
    int control;
    const char *store_dir; /* Borrowed until bm_mcp_run_server returns. */
} bm_mcp_server_cfg_t;

/* Borrowed read-only text valid for the process lifetime. */
const char *bm_mcp_preference(void);

/* Validate the direct server's command. All buffers are borrowed until return. */
int bm_mcp_check_direct(const char *verb, const char *const *args, size_t argc, char *err, size_t err_cap);

/* Runs the Backmux MCP stdio server loop until stdin EOF. */
int bm_mcp_run_server(const bm_mcp_server_cfg_t *cfg,
                      char *err,
                      size_t err_cap);

/* Registers or updates an upstream MCP server in `registry_path`.
 * `secret_refs_csv` accepts comma-separated `ENV=SECRET_NAME` entries. */
int bm_mcp_registry_add(const char *registry_path,
                        const char *name,
                        const char *command,
                        const char *const *args,
                        size_t argc,
                        const char *secret_refs_csv,
                        const char *tags_csv,
                        const char *description,
                        char *err,
                        size_t err_cap);

/* Removes a registered MCP server from `registry_path`. */
int bm_mcp_registry_remove(const char *registry_path,
                           const char *name,
                           char *err,
                           size_t err_cap);

#ifdef __cplusplus
}
#endif

#endif /* BACKMUX_FFI_H */
