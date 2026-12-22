//! Self-contained HTTPS + HTTP/2 + WebSocket + ACME server and Backmux web UI.
pub mod acme;
pub mod acme_http01;
pub mod api;
mod api_extra;
pub mod auth;
mod browser;
#[cfg(feature = "ai")]
mod chat_admin;
mod cli;
mod cord_history;
mod cord_registry;
pub mod cord_ws;
pub mod events;
pub mod manage;
#[cfg(feature = "ai")]
pub mod mcp_http;
pub mod proxy_proto;
pub mod server;
pub mod sessions;
pub mod state;
mod term_ui;
pub mod term_ws;
pub mod tls_resolver;
mod ui_css;
#[cfg(feature = "ai")]
mod ui_html;
mod ui_js_chat;
mod ui_js_core;
mod ui_js_extra;
mod ui_js_live_issues;
mod ui_js_today_review;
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
