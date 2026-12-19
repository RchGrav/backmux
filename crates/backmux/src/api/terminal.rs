//! A terminal request stays bound to one execution through input, a
//! condition and capture. Only the broker adapter handles wire frames.
use super::{ExecutionRef, ProcessRef, Reply};
use serde::{Deserialize, Serialize};
use std::{io, os::fd::BorrowedFd, sync::Arc, time::Duration};

mod protocol;
mod result;
pub(super) mod transaction;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum MouseAction {
    Click,
    Press,
    Release,
    Move,
    Drag,
    ScrollUp,
    ScrollDown,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Input {
    Text {
        text: String,
    },
    Key {
        key: String,
    },
    Paste {
        paste: String,
    },
    Mouse {
        mouse: MouseAction,
        col: u32,
        row: u32,
        #[serde(default = "left_button")]
        button: u8,
    },
}
fn left_button() -> u8 {
    1
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Condition {
    pub idle_ms: Option<u64>,
    #[serde(rename = "match")]
    pub literal: Option<String>,
    pub regex: Option<String>,
    pub since: Option<u64>,
    pub exit: bool,
    pub timeout_ms: Option<u64>,
}

impl Condition {
    pub fn is_screen(&self) -> bool {
        self.idle_ms.is_some() || self.regex.is_some() || self.literal.is_some()
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Json,
    Text,
    Ruler,
    Png,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Capture {
    pub format: Format,
    pub last_alt: bool,
    pub cursor_ring: Option<bool>,
    pub no_ruler: bool,
    pub no_footer: bool,
    pub no_mouse_marker: bool,
    pub scale: Option<u8>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Step {
    pub target: String,
    pub events: Vec<Input>,
    pub when: Option<Condition>,
    pub observe: Option<Capture>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Delivery {
    Sent,
    Partial,
    Undelivered,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Reason {
    Match,
    Idle,
    Exit,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Point {
    pub col: u16,
    pub row: u16,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Cursor {
    #[serde(flatten)]
    pub position: Point,
    pub visible: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct Frame {
    pub format: Format,
    pub cols: u16,
    pub rows: u16,
    pub cursor: Cursor,
    pub title: String,
    pub last_mouse: Option<Point>,
    pub mouse: &'static str,
    pub bracketed_paste: bool,
    pub alt_screen: bool,
    pub cursor_keys: &'static str,
    pub output_seq: u64,
    pub idle_ms: u32,
    pub size_set_by: &'static str,
    pub running: bool,
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<String>>,
    #[serde(skip)]
    pub image: Option<Arc<[u8]>>,
}

/// Delivery and completion are independent. Inspect delivery even when
/// waiting or taking a snapshot failed. A capture can follow a timeout.
#[derive(Clone, Debug)]
pub struct Outcome {
    pub process: ProcessRef,
    pub name: Option<String>,
    pub execution: Option<ExecutionRef>,
    pub delivery: Option<Delivery>,
    pub before_seq: Option<u64>,
    pub after_seq: Option<u64>,
    pub condition: Option<Reason>,
    pub exit_code: Option<u8>,
    pub frame: Option<Frame>,
    pub error: Option<Reply>,
    pub observation_error: Option<Reply>,
    pub mouse_clamped: bool,
}

#[derive(Clone, Copy)]
pub struct Limit<'a> {
    pub duration: Duration,
    pub cancel: BorrowedFd<'a>,
}

pub struct ExchangeError {
    pub error: io::Error,
    pub submitted: bool,
}

pub struct SavedMatch {
    pub matched: bool,
    pub sequence: u64,
    pub exit_code: Option<u8>,
}

/// An endpoint holds a private process observation for one transaction.
/// Returned bytes stay owned by the caller until the response is dropped.
pub trait Endpoint {
    fn keys(&self, keys: &[&str]) -> io::Result<()>;
    fn exchange(
        &self,
        request: &[u8],
        limit: Limit<'_>,
    ) -> Result<Box<dyn AsRef<[u8]>>, ExchangeError>;
    fn capture(
        &self,
        wire: Option<&[u8]>,
        options: &Capture,
        masker: &Arc<crate::vault::mask::SecretMasker>,
        limit: Limit<'_>,
    ) -> io::Result<Frame>;
    fn saved(&self, condition: &Condition, limit: Limit<'_>) -> io::Result<SavedMatch>;
}
