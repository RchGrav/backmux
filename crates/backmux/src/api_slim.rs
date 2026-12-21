//! Minimal `api` surface compiled in pure-mux `slim` builds (`api-core` disabled).
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use std::fmt::{self, Write};
use std::io;
use std::os::fd::{FromRawFd, OwnedFd};
use std::path::PathBuf;

const CONTEXT: &str = "For context only. No action or reply requested. ";
const RETAIN: usize = 32;

#[derive(Debug)]
pub enum Error {
    InvalidArg(String),
    Io(String),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArg(s) => f.write_str(s),
            Self::Io(s) => write!(f, "I/O error: {s}"),
        }
    }
}
impl std::error::Error for Error {}

#[derive(Clone, Debug, Default)]
pub struct Config {
    pub session_id: String,
    pub store_dir: PathBuf,
    pub system_processes: bool,
    pub vault_path: Option<PathBuf>,
    pub backmux_bin: String,
    pub verbs: Vec<String>,
    pub control: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConsoleProbe {
    Unix,
    FifoRequested,
    SocketsDenied(i32),
    Failed(i32),
}

impl ConsoleProbe {
    pub fn inspect() -> Self {
        if std::env::var_os("BACKMUX_CONSOLE_TRANSPORT").as_deref() == Some("fifo".as_ref()) {
            return Self::FifoRequested;
        }
        #[cfg(target_os = "linux")]
        let flags = libc::SOCK_STREAM | libc::SOCK_CLOEXEC;
        #[cfg(not(target_os = "linux"))]
        let flags = libc::SOCK_STREAM;
        let fd = unsafe { libc::socket(libc::AF_UNIX, flags, 0) };
        if fd < 0 {
            let err = io::Error::last_os_error();
            return match err.raw_os_error().unwrap_or(libc::EIO) {
                code @ (libc::EPERM | libc::EACCES | libc::EAFNOSUPPORT) => Self::SocketsDenied(code),
                code => Self::Failed(code),
            };
        }
        let _socket = unsafe { OwnedFd::from_raw_fd(fd) };
        Self::Unix
    }

    pub fn uses_fifo(self) -> bool {
        matches!(self, Self::FifoRequested | Self::SocketsDenied(_))
    }
}

pub fn addressed_text(to: &str, cc: &str, channel: &str, context: bool, text: &str) -> String {
    let mut heading = String::from("[");
    if context {
        heading.push_str(CONTEXT);
    }
    if !channel.is_empty() {
        heading.push_str(&format!("#{channel} | "));
    }
    heading.push_str(&format!("To: {to}"));
    if !cc.is_empty() {
        heading.push_str(&format!(" | Cc: {cc}"));
    }
    format!("{heading}] {text}")
}

pub fn message_channel(text: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(text).ok()?.strip_prefix('[')?;
    let text = text.strip_prefix(CONTEXT).unwrap_or(text);
    let (channel, rest) = text.strip_prefix('#')?.split_once(" | To: ")?;
    (!channel.is_empty() && rest.contains("] ")).then_some(channel)
}

fn lower_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Completion {
    pub code: u8,
    pub signal: Option<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct ExecutionId(String);

impl TryFrom<String> for ExecutionId {
    type Error = Error;
    fn try_from(text: String) -> Result<Self, Error> {
        if lower_hex(&text, 32) {
            Ok(Self(text))
        } else {
            Err(Error::InvalidArg("Expected a 32-digit lowercase hexadecimal execution ID.".into()))
        }
    }
}

impl ExecutionId {
    pub fn generate() -> Result<Self, Error> {
        let mut bytes = [0u8; 16];
        OsRng.try_fill_bytes(&mut bytes).map_err(|e| Error::Io(e.to_string()))?;
        Ok(Self(format!("{:032x}", u128::from_be_bytes(bytes))))
    }

    pub fn id(&self) -> &str {
        &self.0
    }

    pub fn remember(&self, prior: &str, result: Option<Completion>) -> String {
        let mut out = String::new();
        let iter = std::iter::once((self.id(), result))
            .chain(recent(prior).filter(|(id, _)| *id != self.id()));
        for (id, exit) in iter.take(RETAIN) {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(id);
            if let Some(exit) = exit {
                let _ = write!(out, ":{}:{}", exit.code, exit.signal.unwrap_or(0));
            } else {
                out.push_str(":-");
            }
        }
        out
    }

    pub fn previous(&self, prior: &str) -> Option<Option<Completion>> {
        recent(prior)
            .find(|(id, _)| *id == self.id())
            .map(|(_, result)| result)
    }
}

fn recent(text: &str) -> impl Iterator<Item = (&str, Option<Completion>)> {
    text.split_ascii_whitespace().filter_map(|entry| {
        let (id, value) = entry.split_once(':')?;
        if !lower_hex(id, 32) {
            return None;
        }
        if value == "-" {
            return Some((id, None));
        }
        let (status, term) = value.split_once(':')?;
        let code = status.parse().ok()?;
        let signal = Some(term.parse().ok()?).filter(|s| *s != 0);
        Some((id, Some(Completion { code, signal })))
    })
}
