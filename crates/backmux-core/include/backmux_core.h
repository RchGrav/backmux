/* backmux_core.h - C interface to backmux-core (secrets vault and masker).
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
#ifndef BACKMUX_CORE_FFI_H
#define BACKMUX_CORE_FFI_H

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

/* Sets or updates the secret named `name` to `value` and atomically writes the
 * encrypted vault file with mode 0600. */
int bm_vault_set(bm_vault_t *vault,
                 const char *name,
                 const char *value,
                 char *err,
                 size_t err_cap);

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

/* Zeroes and frees a secret string returned by `bm_vault_get`. */
void bm_secret_free(char *secret);

/* Frees a byte buffer returned by `bm_masker_apply` or `bm_mask_stream_*`. */
void bm_bytes_free(uint8_t *buf, size_t len);

/* --- Secret masker --- */

/* Builds a masker from all secrets currently stored in `vault`. */
bm_masker_t *bm_masker_new(const bm_vault_t *vault, char *err, size_t err_cap);

/* Builds a masker from explicit parallel arrays of secret names and values. */
bm_masker_t *bm_masker_new_from_pairs(const char *const *names,
                                      const char *const *values,
                                      size_t count,
                                      char *err,
                                      size_t err_cap);

/* Frees a masker handle. Existing streams created from it remain valid. */
void bm_masker_free(bm_masker_t *masker);

/* Masks all occurrences of active secret values in `input[0..input_len]`,
 * replacing each with `[secret:NAME]`. Writes a newly allocated buffer to
 * `*out_buf` and its byte length to `*out_len`. Free with `bm_bytes_free`. */
int bm_masker_apply(const bm_masker_t *masker,
                    const uint8_t *input,
                    size_t input_len,
                    uint8_t **out_buf,
                    size_t *out_len,
                    char *err,
                    size_t err_cap);

/* Returns sorted disjoint (start, end) byte ranges of matched secrets in
 * `input[0..input_len]` as `2 * (*out_pair_count)` elements in `*out_ranges`.
 * Free with `bm_ranges_free`. */
int bm_masker_match_ranges(const bm_masker_t *masker,
                           const uint8_t *input,
                           size_t input_len,
                           size_t **out_ranges,
                           size_t *out_pair_count,
                           char *err,
                           size_t err_cap);

/* Frees a range array returned by `bm_masker_match_ranges`. */
void bm_ranges_free(size_t *ranges, size_t pair_count);

/* Creates a streaming masker that handles secrets split across chunk boundaries. */
bm_mask_stream_t *bm_mask_stream_new(const bm_masker_t *masker,
                                     char *err,
                                     size_t err_cap);

/* Feeds a chunk of bytes into the stream and returns any bytes that are safe
 * to emit now in `*out_buf` / `*out_len`. Free with `bm_bytes_free`. */
int bm_mask_stream_push(bm_mask_stream_t *stream,
                        const uint8_t *chunk,
                        size_t chunk_len,
                        uint8_t **out_buf,
                        size_t *out_len,
                        char *err,
                        size_t err_cap);

/* Flushes any buffered tail bytes at end-of-stream and returns the final
 * masked bytes in `*out_buf` / `*out_len`. Free with `bm_bytes_free`. */
int bm_mask_stream_finish(bm_mask_stream_t *stream,
                          uint8_t **out_buf,
                          size_t *out_len,
                          char *err,
                          size_t err_cap);

/* Exposes the bytes currently held back in `stream` (e.g. a partial secret
 * prefix). The returned pointer borrows internal state until the next
 * mutating call on `stream`. */
void bm_mask_stream_pending(const bm_mask_stream_t *stream,
                            const uint8_t **out_ptr,
                            size_t *out_len);

/* Zeroes any buffered state and frees a streaming masker. */
void bm_mask_stream_free(bm_mask_stream_t *stream);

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

/* --- ACP stdio broker --- */

typedef struct {
    const char *backmux_bin;        /* NULL resolves to current exe (local) or remote abs path (--host) */
    const char *backmux_session_id; /* NULL disables automatic mcpServers injection */
    const char *host;               /* Optional --host <name> SSH target */
    const char *cwd;                /* Optional --cwd <dir> */
    const char *harness;            /* Optional built-in harness name */
    const char *vault_path;         /* Optional vault path for secrets & masking */
    const char *const *command;     /* Optional explicit argv (-- <cmd> ...) */
    size_t command_argc;
} bm_acp_broker_cfg_t;

/* Returns 1 if `name` is a built-in ACP harness, 0 otherwise. */
int bm_acp_has_harness(const char *name);

/* Runs the ACP stdio broker until EOF on stdin/stdout. When `exit_code_out`
 * is non-null, writes the target process exit status (or `128 + sig`). */
int bm_acp_run_broker(const bm_acp_broker_cfg_t *cfg,
                      int *exit_code_out,
                      char *err,
                      size_t err_cap);

/* --- Durable headless ACP broker server --- */

typedef struct {
    int pid;
    int stdin_fd;
    int stdout_fd;
    int stderr_fd;
    int life_fd; /* host sandbox proxy lifetime fd; -1 if none */
} bm_acp_sandbox_child_t;

/* Spawns an ACP harness child inside Backmux's sandbox.
 * Returns 0 on success (filling `out`), 1 when the sandbox cannot start
 * (caller falls back to unsandboxed + Ask), or -1 on non-sandbox fatal error. */
typedef int (*bm_acp_sandbox_spawn_fn)(void *ctx,
                                       const char *id,
                                       const char *cwd,
                                       const char *policy_name,
                                       const char *mcp_bridge_dir,
                                       const char *const *argv,
                                       size_t argc,
                                       const char *const *env_pairs,
                                       size_t env_count,
                                       bm_acp_sandbox_child_t *out,
                                       char *err,
                                       size_t err_cap);

typedef struct {
    const char *id;                 /* Backmux process/session ID (required) */
    const char *store_dir;          /* Backmux store base directory (required) */
    const char *backmux_bin;        /* Absolute path to backmux binary (NULL defaults to current exe) */
    const char *host;               /* Optional --host <name> SSH target */
    const char *cwd;                /* Optional --cwd <dir> */
    const char *harness;            /* Optional built-in harness name */
    const char *vault_path;         /* Optional vault path for secrets & masking */
    const char *policy;             /* Optional permission policy name (--policy) */
    int sandbox_mode;               /* -1 follow policy, 0 --no-sandbox, 1 --sandbox */
    bm_acp_sandbox_spawn_fn sandbox_spawn; /* Optional C sandbox child launcher */
    void *sandbox_ctx;              /* Opaque context passed to sandbox_spawn */
    const char *const *command;     /* Optional explicit argv (-- <cmd> ...) */
    size_t command_argc;
} bm_acp_serve_cfg_t;

/* Runs the durable headless ACP broker server on `<store_dir>/console/<id>.acp.sock`
 * with append-only masked event log segments `<store_dir>/logs/<id>.acp.<N>`,
 * one per harness session, holding the lock `<store_dir>/console/<id>.acp.lock`. */
int bm_acp_serve(const bm_acp_serve_cfg_t *cfg,
                 int *exit_code_out,
                 char *err,
                 size_t err_cap);

/* Connects stdin/stdout to an existing ACP broker socket at
 * `<store_dir>/console/<id>.acp.sock`. */
int bm_acp_connect(const char *store_dir,
                   const char *id,
                   char *err,
                   size_t err_cap);

typedef enum {
    BM_ACP_MSG_SENT           = 0,
    BM_ACP_MSG_QUEUED         = 1,
    BM_ACP_MSG_QUEUED_DOWN    = 2,
    BM_ACP_MSG_QUEUE_FULL     = 3,
    BM_ACP_MSG_QUEUED_TIMEOUT = 4
} bm_acp_msg_status_t;

typedef struct {
    const char *store_dir;    /* Backmux store base directory */
    const char *id;           /* Target ACP broker record ID */
    const char *text;         /* Message bytes (may contain embedded NULs) */
    size_t text_len;          /* Byte length of `text` */
    const char *from;         /* Optional sender display name */
    const char *from_id;      /* Optional sender Backmux ID */
    int is_operator;          /* Non-zero if sender is an outside inbox or remote */
    int want_reply;           /* Non-zero to include reply instructions */
    const char *payload_json; /* Optional JSON object string (NULL if none) */
} bm_acp_msg_req_t;

typedef struct {
    int status;         /* bm_acp_msg_status_t */
    char id[16];        /* 6-hex message ID */
    uint32_t position;  /* 1-based queue position when queued */
    char reason[128];   /* optional detail when queued (e.g. agent stdin closed) */
} bm_acp_msg_res_t;

/* Sends a message to an ACP broker via `_backmux/msg`, or enqueues it directly
 * into `<msg_dir>/<id>.acp.queue` when the broker is not running. */
int bm_acp_msg_send(const bm_acp_msg_req_t *req,
                    bm_acp_msg_res_t *out,
                    char *err,
                    size_t err_cap);

typedef void (*bm_acp_queued_cb_t)(void *ctx,
                                   const char *id,
                                   int64_t ts_secs,
                                   const char *from,
                                   const char *status,
                                   const char *error_msg,
                                   const char *text,
                                   size_t text_len);

/* Iterates over pending queued messages for ACP broker `id` under a shared lock. */
int bm_acp_queue_for_each(const char *store_dir,
                          const char *id,
                          bm_acp_queued_cb_t cb,
                          void *ctx,
                          char *err,
                          size_t err_cap);

/* Returns 1 if ACP broker `id` has pending queued messages in its durable queue
 * (or an unreadable queue file is present), 0 otherwise. */
int bm_acp_queue_has_pending(const char *store_dir, const char *id);

typedef enum {
    BM_DEPLOY_ALREADY_INSTALLED = 0,
    BM_DEPLOY_INSTALLED         = 1
} bm_deploy_status_t;

typedef struct {
    int status;         /* bm_deploy_status_t */
    char os[32];
    char arch[32];
    char acp_path[512];
} bm_acp_deploy_result_t;

/* Probes and installs an ACP harness on a remote host using its configured
 * transport command (`transport[0..transport_argc]`). */
int bm_acp_remote_install(const char *const *transport,
                          size_t transport_argc,
                          const char *harness,
                          bm_acp_deploy_result_t *out_result,
                          char *err,
                          size_t err_cap);

/* --- MCP stdio server and registry --- */

typedef struct {
    const char *session_id;    /* Caller identity from --session <backmux_id> */
    const char *registry_path; /* NULL defaults to ~/.config/backmux/mcp.json */
    const char *vault_path;    /* Optional vault path for upstream secrets & masking */
    const char *backmux_bin;   /* NULL defaults to "backmux" */
    const char *expose_csv;    /* Optional comma-separated servers for --expose */
} bm_mcp_server_cfg_t;

/* Runs the Backmux MCP stdio server loop until stdin EOF. */
int bm_mcp_run_server(const bm_mcp_server_cfg_t *cfg,
                      char *err,
                      size_t err_cap);

/* Relays MCP JSON-RPC between stdio and a host-side bridge Unix socket. */
int bm_mcp_run_bridge(const char *sock_path, char *err, size_t err_cap);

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

/* --- Interactive interface --- */

typedef struct {
    const char *version; /* Backmux build version string (optional) */
    const char *cwd;     /* Working directory displayed on startup (optional) */
    const char *store_dir; /* The user's store, where ACP broker sockets are (optional) */
    int skip_permissions;  /* Nonzero for --dangerously-skip-permissions */
} bm_interface_cfg_t;

/* Runs the Backmux primary-screen interactive interface until exit. */
int bm_interface_run(const bm_interface_cfg_t *cfg,
                     char *err,
                     size_t err_cap);

/* --- Sandbox HTTP/HTTPS allow-list proxy and port forwarder --- */

typedef struct {
    const char *host_ip;
    uint16_t host_port;
    uint16_t sandbox_port;
} bm_sandbox_port_t;

typedef struct {
    const char *sandbox_dir;
    const char *network_name;
    const char *const *allow_hosts;
    size_t allow_host_count;
    const bm_sandbox_port_t *ports;
    size_t port_count;
    int allow_loopback;
    int ready_fd;
    int life_fd;
} bm_sandbox_proxy_cfg_t;

/* Runs the host-side sandbox proxy server on `<sandbox_dir>/bridge/proxy.sock`
 * and `<sandbox_dir>/ctl.sock` until `life_fd` reaches EOF. */
int bm_sandbox_proxy_run(const bm_sandbox_proxy_cfg_t *cfg,
                         char *err,
                         size_t err_cap);

/* Atomically replaces a running sandbox proxy's allow-list via `ctl_sock_path`. */
int bm_sandbox_proxy_reload(const char *ctl_sock_path,
                            const char *network_name,
                            const char *const *allow_hosts,
                            size_t allow_host_count,
                            char *err,
                            size_t err_cap);

/* --- Permission and sandbox policies --- */

typedef struct {
    int sandbox;          /* -1 unset, 0 off, 1 on */
    int read_only;        /* -1 unset, 0 off, 1 on */
    int skip_permissions; /* -1 unset, 0 off, 1 on */
    char *network;        /* NULL if unset */
    char **volumes;
    size_t volume_count;
    char **tmpfs;
    size_t tmpfs_count;
    char **ports;
    size_t port_count;
    char **exclude_sections;
    size_t exclude_section_count;
} bm_policy_t;

/* Loads policy `name` from `<home>/.config/backmux/policies/<name>.txt`
 * (or compiled-in `default` when `default.txt` is absent). Free with `bm_policy_free`. */
int bm_policy_load(const char *home,
                   const char *name,
                   bm_policy_t **out,
                   char *err,
                   size_t err_cap);

/* Frees a policy returned by `bm_policy_load`. */
void bm_policy_free(bm_policy_t *policy);

/* Looks up static skip-permission CLI flags for exact CLI binary `program`.
 * Returns 1 if found (setting `*out_args` and `*out_count`), 0 otherwise. */
int bm_acp_harness_skip_permissions_args(const char *program,
                                         const char *const **out_args,
                                         size_t *out_count);

/* Returns 1 if `arg` is a permission/approval flag already handled by CLI
 * binary `program` (exact match or `--flag=...`), 0 otherwise. */
int bm_acp_harness_has_permission_flag(const char *program, const char *arg);

#ifdef __cplusplus
}
#endif

#endif /* BACKMUX_CORE_FFI_H */
