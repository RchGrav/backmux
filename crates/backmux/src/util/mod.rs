//! Shared non-ACP core utilities (event-driven waits, JSON-RPC 2.0, socket &
//! path helpers, provider key metadata, text width/wrapping, and system prompt).
pub mod cancel;
pub mod jsonrpc;
pub mod pid_wait;
#[cfg(feature = "ai")]
pub mod provider_keys;
pub mod sys;
#[cfg(feature = "ai")]
pub mod system_prompt;
pub mod text;
