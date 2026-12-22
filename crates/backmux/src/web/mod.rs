//! Self-contained HTTPS + HTTP/2 + WebSocket + ACME server and Backmux web UI.
pub mod acme;
pub mod acme_http01;
pub mod api;
mod api_extra;
pub mod auth;
mod browser;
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
