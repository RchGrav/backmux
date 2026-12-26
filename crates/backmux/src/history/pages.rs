//! Terminal pages join the same soft-wrapped rows as the live viewport.
//! Search also returns overwritten text through occurrence references.
use super::{snippet, Catalog, Session};
#[cfg(test)]
use super::Turn;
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
            let mut lines = Vec::new();
            let count = visit_pinot_runs(
                path,
                &pinot_dir,
                self.cancel.flag(),
                None,
                |_off, _run, _hit_line, text| {
                    lines.push(text.to_owned());
                    true
                },
            )
            .map_err(str::to_owned)?;
            if count == 0 {
                if let Ok((archive, _)) = th::pinot::chunks::open(&pinot_dir) {
                    visit_pinot_archive_lines(&archive, self.cancel.flag(), None, |_, text| {
                        lines.push(text.to_owned());
                        true
                    })
                    .map_err(str::to_owned)?;
                }
            }
            let total = lines.len();
            for (i, line) in lines.into_iter().enumerate().skip(start(total)).take(limit) {
                if self.cancel.is_cancelled() || !visit(i, "terminal", self.clean(&line)) {
                    break;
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

pub(crate) fn visit_pinot_archive_lines(
    pa: &th::pinot::archive::PinotArchive,
    cancelled: &std::sync::atomic::AtomicBool,
    deadline: Option<std::time::Instant>,
    mut visit: impl FnMut(u64, &str) -> bool,
) -> Result<(), &'static str> {
    let mut player = th::pinot::player::PinotPlayer::from_archive(pa.clone());
    for blk in &pa.blocks {
        for rec in &blk.records {
            if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
                return Err("History request cancelled.");
            }
            if deadline.is_some_and(|t| std::time::Instant::now() >= t) {
                return Err("timeout");
            }
            player.apply_forward(rec).map_err(|_| UNREADABLE)?;
        }
    }
    let total_log = (player.logical_head as usize).max(pa.logical.lines.len());
    let skip = usize::from(pa.logical.inherited_rows).min(total_log);
    for id in skip..total_log {
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("History request cancelled.");
        }
        if deadline.is_some_and(|t| std::time::Instant::now() >= t) {
            return Err("timeout");
        }
        if let Some(line) = player.get_line(id) {
            if !line.truncated && !visit(id as u64 + 1, line.text.trim_end()) {
                return Ok(());
            }
        }
    }
    if player.spatial.h_spatial > 0 {
        let text = th::pinot::search_pinot::dump_screen_text(&player.spatial.grid, &player.glyphs);
        let lines: Vec<&str> = text.lines().collect();
        let live = lines.iter().rposition(|l| !l.is_empty()).map_or(0, |idx| idx + 1);
        for (r, line) in lines[..live].iter().enumerate() {
            if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
                return Err("History request cancelled.");
            }
            if deadline.is_some_and(|t| std::time::Instant::now() >= t) {
                return Err("timeout");
            }
            let hit_line = player.logical_head + r as u64 + 1;
            if !visit(hit_line, line) {
                return Ok(());
            }
        }
    }
    Ok(())
}

pub(crate) fn visit_pinot_runs(
    runs_path: &Path,
    pinot_dir: &Path,
    cancelled: &std::sync::atomic::AtomicBool,
    deadline: Option<std::time::Instant>,
    mut visit: impl FnMut(usize, u64, u64, &str) -> bool,
) -> Result<usize, &'static str> {
    let file = open_file(runs_path).map_err(|_| UNREADABLE)?;
    let reader = th::reader::Reader::open(th::io::FileStorage::new(file)).map_err(|_| UNREADABLE)?;
    let count = reader.committed_run_count().map_err(|_| UNREADABLE)?;
    let mut global_offset = 0usize;
    for run_num in 1..=count {
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("History request cancelled.");
        }
        if deadline.is_some_and(|t| std::time::Instant::now() >= t) {
            return Err("timeout");
        }
        let Ok((window, _)) = reader.run_window(run_num, None) else {
            continue;
        };
        let Ok(Some((origin, pa))) = th::pinot::chunks::at_time(pinot_dir, window.start_ns) else {
            continue;
        };
        if origin != window.start_ns {
            continue;
        }
        let mut keep_going = true;
        visit_pinot_archive_lines(&pa, cancelled, deadline, |hit_line, text| {
            let cont = visit(global_offset, run_num, hit_line, text);
            global_offset += 1;
            if !cont {
                keep_going = false;
            }
            cont
        })?;
        if !keep_going {
            break;
        }
    }
    Ok(global_offset)
}
