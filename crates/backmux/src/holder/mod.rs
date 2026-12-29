//! Unified Rust PTY holder built on `th::pinot` (`BM-30` / Wave 7B-1).
//!
//! One holder architecture covers local Unix domain sockets, direct SSH
//! stdin/stdout cords (`--stdio`), and Bomgar-style outbound `ws://`/`wss://`
//! backchannels with Vault `SecretMasker` redaction, idle-typing `pty_msg`
//! queuing, durable `PNK2`/`PNLG`/`PNUN` disk spooling, and anti-orphan tombstones.

pub mod broker_tap;
mod broker_tap_loop;
mod broker_tap_queue;
mod broker_tap_size;
pub mod size_authority;
mod size_types;
mod pointer;
pub mod cli;
pub mod client;
pub mod hooks;
pub mod pty_typing;
pub mod ws_proto;
pub mod wss_client;

#[cfg(test)]
mod tests;

pub use client::CordClient;
pub use hooks::{BackmuxHolderHooks, MetaStampConfig};
pub use pty_typing::{PtyTyping, DEFAULT_HOLD_MS};
pub use wss_client::{run_wss_holder, WssHolderConfig};
