//! Terminal pages join the same soft-wrapped rows as the live viewport.
//! Search also returns overwritten text through occurrence references.
#[path = "pinot_pages.rs"]
mod pinot;

#[cfg(test)]
use super::Turn;
use super::{snippet, Catalog, Session};
pub(crate) use pinot::visit_pinot_archive_lines;
use pinot::{paginate_pinot_runs_with, paginate_single_archive};
use serde_json::{json, Value};
use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

const PAGE_CHARS: usize = 32_000;
const UNREADABLE: &str = "Cannot read the terminal recording.";

fn open_file(path: &Path) -> Result<File, String> {
    File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()
        .filter(|file| file.metadata().is_ok_and(|m| m.is_file()))
        .ok_or_else(|| UNREADABLE.into())
}

fn text_lines(
    path: &Path,
    cancelled: &std::sync::atomic::AtomicBool,
    mut visit: impl FnMut(usize, &str) -> bool,
) -> Result<(), String> {
    let file = open_file(path)?;
    // Finish at the size observed when the read started, even for a live log.
    let len = file.metadata().map_err(|_| UNREADABLE)?.len();
    let mut input = BufReader::new(file.take(len));
    if path.extension().is_some_and(|e| e == "screen")
        && input
            .fill_buf()
            .map_err(|_| UNREADABLE)?
            .starts_with(b"HSNAP3\0\0")
    {
        return super::snapshot::rows(input, visit).map_err(|_| UNREADABLE.to_owned());
    }
    let mut bytes = Vec::new();
    let mut index = 0;
    loop {
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("History request cancelled.".into());
        }
        let block = input.fill_buf().map_err(|_| UNREADABLE)?;
        if block.is_empty() {
            if !bytes.is_empty() {
                visit(index, &String::from_utf8_lossy(&bytes));
            }
            break;
        }
        let count = block
            .iter()
            .position(|&b| b == b'\n')
            .unwrap_or(block.len());
        let newline = count < block.len();
        bytes.extend_from_slice(&block[..count]);
        input.consume(count + usize::from(newline));
        if newline {
            if !visit(index, &String::from_utf8_lossy(&bytes)) {
                break;
            }
            bytes.clear();
            index += 1;
        }
    }
    Ok(())
}

impl Catalog<'_> {
    /// Stream text-only logs and reuse the conversation readers for harness
    /// sessions. The recording worker owns searches of indexed archives.
    pub fn search_text(
        &self,
        session: &Session,
        query: &str,
        mut visit: impl FnMut(usize, &'static str, String) -> bool,
    ) -> Result<(), String> {
        if let Some(path) = session.recording_path() {
            if path.extension().is_some_and(|e| e == "runs") {
                return Err("Search indexed terminal history with recording.search.open.".into());
            }
            return text_lines(path, self.cancel.flag(), |i, text| {
                !self.cancel.is_cancelled()
                    && snippet(&self.clean(text), query).is_none_or(|s| visit(i, "terminal", s))
            });
        }
        for (index, turn) in self.read(session)?.iter().enumerate().rev() {
            if self.cancel.is_cancelled()
                || snippet(&turn.text, query).is_some_and(|s| !visit(index, turn.role, s))
            {
                break;
            }
        }
        Ok(())
    }

    fn rows(
        &self,
        session: &Session,
        context: bool,
        offset: usize,
        limit: usize,
        mut visit: impl FnMut(usize, &'static str, String) -> bool,
    ) -> Result<usize, String> {
        let start = |total: usize| {
            if context {
                total.saturating_sub(limit)
            } else {
                offset
            }
        };
        let Some(path) = session.recording_path() else {
            let turns = self.read(session)?;
            let total = turns.len();
            for (i, turn) in turns.into_iter().enumerate().skip(start(total)).take(limit) {
                if !visit(i, turn.role, turn.text) {
                    break;
                }
            }
            return Ok(total);
        };
        if path.extension().is_some_and(|e| e == "runs") {
            if self.cancel.is_cancelled() {
                return Err("History request cancelled.".into());
            }
            let pinot_dir = path.with_extension("pinot");
            let (total, saw_any) = paginate_pinot_runs_with(
                path,
                context,
                offset,
                limit,
                self.cancel.flag(),
                |start_ns| th::pinot::chunks::at_time(&pinot_dir, start_ns).ok().flatten(),
                |i, line| !self.cancel.is_cancelled() && visit(i, "terminal", self.clean(line)),
            )
            .map_err(str::to_owned)?;
            if !saw_any {
                if let Ok((archive, _)) = th::pinot::chunks::open(&pinot_dir) {
                    let single_total = paginate_single_archive(
                        &archive,
                        context,
                        offset,
                        limit,
                        self.cancel.flag(),
                        |i, line| {
                            !self.cancel.is_cancelled() && visit(i, "terminal", self.clean(line))
                        },
                    )
                    .map_err(str::to_owned)?;
                    if self.cancel.is_cancelled() {
                        return Err("History request cancelled.".into());
                    }
                    return Ok(single_total);
                }
            }
            if self.cancel.is_cancelled() {
                return Err("History request cancelled.".into());
            }
            return Ok(total);
        }
        // Legacy logs have no line index. Keep only the requested offsets
        // and count the remaining lines so the client receives a total.
        let mut total = 0;
        let mut tail = std::collections::VecDeque::new();
        let mut done = false;
        text_lines(path, self.cancel.flag(), |i, line| {
            total = i + 1;
            if context {
                if tail.len() == limit {
                    tail.pop_front();
                }
                tail.push_back((i, self.clean(line).chars().take(PAGE_CHARS + 1).collect()));
            } else if !done && i >= offset && i - offset < limit {
                done = !visit(i, "terminal", self.clean(line));
            }
            !self.cancel.is_cancelled()
        })?;
        if self.cancel.is_cancelled() {
            return Err("History request cancelled.".into());
        }
        for (i, line) in tail {
            if !visit(i, "terminal", line) {
                break;
            }
        }
        Ok(total)
    }

    pub fn page(
        &self,
        session: &Session,
        context: bool,
        offset: usize,
        character: usize,
        limit: usize,
    ) -> Result<Value, String> {
        let mut messages = vec![];
        let mut budget = PAGE_CHARS;
        let mut next = None;
        let mut end = offset;
        let total = self.rows(session, context, offset, limit, |i, role, line| {
            let skip = if i == offset && !context {
                character
            } else {
                0
            };
            let mut chars = line.chars().skip(skip);
            let text: String = chars.by_ref().take(budget).collect();
            let count = text.chars().count();
            budget -= count;
            messages.push(json!({"message":i, "role":role, "text":text}));
            end = i + 1;
            if chars.next().is_some() {
                next = Some(json!({"offset":i,"character":skip + count}));
            }
            next.is_none() && budget > 0
        })?;
        if end < total && next.is_none() {
            next = Some(json!({"offset":end}));
        }
        Ok(json!({"session":session,"messages":messages,"total":total,"next":next}))
    }

    #[cfg(test)]
    pub fn recent(&self, session: &Session, limit: usize) -> Result<Vec<Turn>, String> {
        let mut turns = vec![];
        self.rows(session, true, 0, limit, |_, role, text| {
            turns.push(Turn { role, text });
            true
        })?;
        Ok(turns)
    }
}

#[cfg(test)]
#[path = "pages_tests.rs"]
mod tests;
