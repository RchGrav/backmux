//! Self-contained HTTPS + HTTP/2 + WebSocket + ACME server and Backmux web UI.
pub mod acme;
pub mod acme_http01;
pub mod api;
mod api_extra;
pub mod auth;
pub mod auth_config;
mod auth_guards;
pub mod auth_handlers;
pub(crate) mod browser;
#[cfg(feature = "ai")]
mod chat_admin;
mod cli;
mod cli_auth;
mod cord_history;
mod cord_registry;
pub mod cord_ws;
pub mod diag;
pub mod discovery;
pub mod events;
pub mod lan_ca;
mod legacy_daemon;
pub(crate) mod listeners;
pub mod manage;
mod manage_snapshot;
mod manage_tx;
#[cfg(feature = "ai")]
pub mod mcp_http;
#[cfg(feature = "ai")]
pub(crate) mod mcp_oauth;
#[cfg(feature = "ai")]
mod mcp_oauth_handlers;
#[cfg(feature = "ai")]
pub(crate) mod mcp_todo_http;
#[cfg(all(test, feature = "ai"))]
mod mcp_todo_tests;
pub mod oauth_oidc;
pub mod pair_helper;
mod pair_relay;
mod pair_service;
mod paired_ws;
pub mod pairing;
pub mod pairing_http;
pub mod peer_ws;
pub mod port_diag;
pub mod proxy_proto;
pub mod server;
pub mod server_args;
pub use server_args as server_config;
pub mod server_loops;
mod service;
pub(crate) mod access;
pub(crate) mod windows;
pub mod sessions;
pub mod spake2p;
mod spake2p_field;
pub mod spake2p_js;
pub mod state;
mod term_behavior;
pub use term_behavior::{install_behavior_renderer, Projection, TrackReader};
mod term_export;
mod term_ui;
pub mod term_ws;
pub mod tls_resolver;
mod ui_css;
#[cfg(feature = "ai")]
mod ui_html;
mod ui_js_auth;
mod ui_js_chat;
mod ui_js_core;
mod ui_js_extra;
mod ui_js_live_issues;
mod ui_js_today_review;
mod upgrade_watch;
pub mod webauthn;
pub mod ws;

pub use server::{parse_args, run_cli, run_server, ServerConfig};

pub fn run_cli_with_default(
    args: &[String],
    store_dir: std::path::PathBuf,
    default_board: bool,
) -> Result<i32, String> {
    if let Some(res) = cli::try_run_subcommand(args, store_dir.as_path(), default_board) {
        return res;
    }
    server::run_cli(args, store_dir)
}
