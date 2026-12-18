//! Retained log inspection. A cursor counts UTF-8 bytes in the masked
//! standard output followed by the masked standard error, as in earlier pages.
use super::{native::Runner, ProcessRef, Reply};
use crate::vault::mask::{mask_json_value, MaskStream, SecretMasker};
use serde_json::{json, Value};
use std::{
    io,
    path::Path,
    sync::{Arc, OnceLock},
    time::Instant,
};
use th::search::{excluded, profile};

mod read;
mod remote;
#[cfg(test)]
mod tests;
pub use read::LogReceipt;

pub type LogSink<'a> = dyn FnMut(bool, &[u8]) -> bool + 'a;

/// The trusted decoder supplies raw chunks from the same byte ranges on
/// each visit. The flag identifies standard error. Stop when the sink
/// returns false. The decoder cannot keep a reference to the sink.
pub trait LogSnapshot: Send {
    /// Native snapshots supply the store and execution IDs for validation.
    /// An empty execution string denotes an older or unstarted process.
    fn identity(&self) -> Option<(&str, &str)> {
        None
    }
    /// Limit subsequent visits and follows to the current execution.
    /// A decoder without that boundary must refuse the selection.
    fn select_execution(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    /// Start at the beginning of the selected range. Return when the selected execution ends,
    /// the sink rejects a chunk or the borrowed cancellation fd is readable.
    fn follow(
        &mut self,
        _wake: std::os::fd::BorrowedFd<'_>,
        _sink: &mut LogSink<'_>,
    ) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn visit(&mut self, sink: &mut LogSink<'_>) -> io::Result<()>;
}

/// Return None for a record outside the local decoder's scope.
pub type LogReader = fn(&Path, &ProcessRef) -> io::Result<Option<Box<dyn LogSnapshot>>>;
static READER: OnceLock<LogReader> = OnceLock::new();

pub fn install_log_reader(reader: LogReader) -> Result<(), LogReader> {
    READER.set(reader)
}

const ACTION: &str = "logs.search";
const LIMIT: usize = 8 * 1024 * 1024;

fn invalid(message: &str) -> Reply {
    Reply::fail("invalid_operand", message, ACTION)
}
fn failed(error: io::Error) -> Reply {
    Reply::fail("log_read", &format!("Cannot read the log. {error}"), ACTION)
}

struct Captured(String);
impl LogSnapshot for Captured {
    fn visit(&mut self, sink: &mut LogSink<'_>) -> io::Result<()> {
        sink(false, self.0.as_bytes());
        Ok(())
    }
}

impl Runner<'_> {
    pub(super) fn search_logs(&self, x: &Value) -> Result<Reply, Reply> {
        let deadline = Instant::now() + self.timeout;
        let mut reply = if let (Some(masker), Some(mut bound)) =
            (self.stream_masker, self.bind_log(&x["target"], ACTION)?)
        {
            let id = bound.receipt.process.id();
            let mut result = self.log_page(id, &mut *bound.snapshot, Some(masker), deadline, x)?;
            bound.receipt.identify(&mut result);
            result
        } else {
            let token = x["target"].as_str().ok_or_else(|| {
                Reply::fail("unsupported", "Cannot search this execution log.", ACTION)
            })?;
            let id = self.resolve(token)?.0;
            let args = ["logs".into(), id.clone()];
            let out = self.command(&args, None, ACTION)?;
            let mut text = out.stdout;
            text.push_str(&out.stderr);
            self.log_page(&id, &mut Captured(text), None, deadline, x)?
        };
        if let Some(masker) = self.masker {
            mask_json_value(&mut reply.body["data"]["filter"], masker);
        }
        Ok(reply)
    }

    fn log_page(
        &self,
        id: &str,
        log: &mut dyn LogSnapshot,
        mask: Option<&Arc<SecretMasker>>,
        deadline: Instant,
        x: &Value,
    ) -> Result<Reply, Reply> {
        let parse = |s: &str| {
            s.parse::<u64>()
                .map_err(|_| invalid("Invalid line offset."))
        };
        let mut cursor = parse(x["cursor"].as_str().unwrap_or("0"))?;
        let mut offsets = vec![];
        for v in x["exclude"].as_array().into_iter().flatten() {
            if offsets.len() >= 8 {
                return Err(invalid("Use at most eight exclusions."));
            }
            let s = v
                .as_str()
                .and_then(|s| s.strip_prefix("line-"))
                .ok_or_else(|| invalid("Use a returned line ID."))?;
            offsets.push(parse(s)?);
        }
        let mut examples = Vec::new();
        if !offsets.is_empty() {
            offsets.sort_unstable();
            offsets.dedup();
            self.scan(log, mask, deadline, |pos, line| {
                let wanted = offsets[examples.len()];
                if pos > wanted {
                    return Err(invalid("Invalid line offset."));
                }
                if pos == wanted {
                    examples.push(profile(line.split(['\r', '\n']).next().unwrap_or_default()));
                }
                Ok(examples.len() < offsets.len())
            })?;
            if examples.len() != offsets.len() {
                return Err(invalid("The example line is missing."));
            }
        }
        let query = x["query"].as_str().unwrap_or("");
        let limit = x["limit"].as_u64().unwrap_or(50) as usize;
        let mut lines = vec![];
        let mut size = 0;
        let mut deferred = false;
        let (end, eof) = self.scan(log, mask, deadline, |pos, line| {
            if pos < cursor {
                return Ok(true);
            }
            if pos > cursor {
                return Err(invalid("Invalid line offset."));
            }
            if !offsets.contains(&pos) && line.contains(query) && !excluded(&examples, line) {
                size += line.len();
                if size > LIMIT {
                    deferred = true;
                    return Ok(false);
                }
                lines.push(json!({"id":format!("line-{pos}"),"text":line}));
            }
            cursor += line.len() as u64;
            Ok(lines.len() < limit)
        })?;
        if end < cursor || !deferred && end != cursor {
            return Err(invalid("Invalid line offset."));
        }
        let mut reply = Reply::ok(json!({
            "target":id,"cursor":cursor.to_string(),"eof":eof && !deferred,"lines":lines,
            "filter":{"query":x["query"],"exclude":x["exclude"]}
        }));
        // Keep the envelope cursor for existing clients. Monty reads data directly.
        reply.body["cursor"] = reply.body["data"]["cursor"].clone();
        Ok(reply)
    }

    /// Drop each line after filtering. Read a second time only when the
    /// standard error stream contributes to this page.
    fn scan(
        &self,
        log: &mut dyn LogSnapshot,
        masker: Option<&Arc<SecretMasker>>,
        deadline: Instant,
        mut line: impl FnMut(u64, &str) -> Result<bool, Reply>,
    ) -> Result<(u64, bool), Reply> {
        let mut offset = 0;
        let mut pending = String::new();
        let mut full = false;
        let mut stderr_seen = false;
        for stderr in [false, true] {
            if stderr && !stderr_seen {
                break;
            }
            let mut mask = masker.cloned().map(MaskStream::new);
            let mut utf8 = crate::utf8::Decoder::default();
            let mut push = |bytes: Vec<u8>, end| {
                let text = utf8.push(bytes, end);
                for part in text.split_inclusive('\n') {
                    if full {
                        return Ok(false);
                    }
                    if pending.len() + part.len() > LIMIT {
                        return Err(Reply::fail(
                            "output_limit",
                            "A single log line exceeds 8 MiB.",
                            ACTION,
                        ));
                    }
                    pending.push_str(part);
                    if part.ends_with('\n') {
                        full = !line(offset, &pending)?;
                        offset += pending.len() as u64;
                        pending.clear();
                    }
                }
                Ok(true)
            };
            let mut status = Ok(true);
            log.visit(&mut |is_err, chunk| {
                stderr_seen |= is_err;
                if self.operation.is_some_and(|op| op.cancelled()) {
                    status = Err(Reply::fail("cancelled", "Log search cancelled.", ACTION));
                } else if Instant::now() >= deadline {
                    status = Err(Reply::fail("timeout", "Log search timed out.", ACTION));
                } else if stderr == is_err {
                    status = push(
                        mask.as_mut()
                            .map_or_else(|| chunk.to_vec(), |m| m.push(chunk)),
                        false,
                    );
                }
                matches!(status, Ok(true))
            })
            .map_err(failed)?;
            if !status? || !push(mask.map(|mut m| m.finish()).unwrap_or_default(), true)? {
                return Ok((offset, false));
            }
        }
        if !pending.is_empty() {
            line(offset, &pending)?;
            offset += pending.len() as u64;
        }
        Ok((offset, true))
    }
}
