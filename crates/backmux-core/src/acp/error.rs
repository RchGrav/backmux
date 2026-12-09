//! Error type shared by the ACP client, proxy, and broker.

use std::fmt;

#[derive(Debug)]
pub enum AcpError {
    Io(String),
    Json(String),
    Rpc { code: i64, message: String },
    Protocol(String),
    Closed,
    /// Another broker process holds the lock for this broker id.
    AlreadyRunning(String),
}

impl fmt::Display for AcpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AcpError::Io(msg) => write!(f, "ACP I/O error: {msg}"),
            AcpError::Json(msg) => write!(f, "ACP JSON error: {msg}"),
            AcpError::Rpc { code, message } => write!(f, "ACP RPC error ({code}): {message}"),
            AcpError::Protocol(msg) => write!(f, "ACP protocol error: {msg}"),
            AcpError::Closed => write!(f, "ACP transport closed"),
            AcpError::AlreadyRunning(id) => write!(f, "error: broker {id} is already running"),
        }
    }
}

impl std::error::Error for AcpError {}
