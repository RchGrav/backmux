//! An ACP broker has no PTY. Render the masked conversation once into
//! Format 6. The run directory only records launch and exit boundaries.
use super::EventRecord;
use crate::acp::messages::{content_text, Change, Message, Role};
use std::{fs::OpenOptions, os::unix::fs::OpenOptionsExt, path::Path};
use th::{
    calls::Calls,
    gop::TRANSPORT_PIPE,
    io::FileStorage,
    lifetimes::Runs,
    rec::{recorder::CellIn, save::FileRecorder},
};
use unicode_width::UnicodeWidthChar;

#[derive(Default)]
pub(super) struct Transcript {
    archive: Option<Archive>,
    failed: bool,
}

const ROWS: u16 = 30;
const COLS: u16 = 100;

struct Archive {
    screens: Option<FileRecorder>,
    row: u16,
    col: u16,
    writer: Runs<FileStorage>,
    wraps: u64,
    at: u64,
    speaker: &'static str,
}

fn visible(record: &EventRecord) -> Option<(&'static str, String, bool)> {
    let msg = &record.msg;
    let p = &msg["params"];
    match msg["method"].as_str()? {
        "session/prompt" => Some(("You", content_text(&p["prompt"]), false)),
        "session/update" => {
            let u = &p["update"];
            if u["sessionUpdate"] == "tool_call" {
                return Some(("Tool", u["title"].as_str()?.to_string(), false));
            }
            let m = Message::parse(u)?;
            let who = match m.role {
                Role::Agent => "Agent",
                Role::Session => "Session",
                Role::User => "You",
                Role::Thought => return None,
            };
            match m.change {
                Change::Append(t) => Some((who, t, true)),
                Change::Replace(t) => Some((who, t, false)),
                Change::Keep => None,
            }
        }
        _ => None,
    }
}

impl Transcript {
    pub(super) fn append(&mut self, base: &Path, r: &EventRecord) {
        if self.failed {
            return;
        }
        let Some((speaker, text, chunk)) = visible(r) else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let now = r.ts_ms.saturating_mul(1_000_000);
        if self.archive.is_none() {
            let Some(id) = base.file_stem().and_then(|x| x.to_str()) else {
                return;
            };
            if !base.extension().is_some_and(|x| x == "acp")
                || id.len() != 12
                || !id.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return;
            }
            let Some(logs) = base.parent().filter(|p| p.ends_with("logs")) else {
                return;
            };
            let Some(store) = logs.parent() else {
                return;
            };
            let dir = if store.join("runs").is_dir() {
                logs
            } else {
                store
            };
            self.archive = Archive::open(&dir.join(id), now).ok();
        }
        self.failed = self
            .archive
            .as_mut()
            .is_none_or(|a| a.write(speaker, &text, chunk, now).is_err());
    }
}

impl Archive {
    fn open(base: &Path, now: u64) -> th::Result<Self> {
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(base.with_extension("runs"))
            .map_err(|_| th::Error::Io)?;
        let meta = file.metadata().map_err(|_| th::Error::Io)?;
        if !meta.is_file() {
            return Err(th::Error::Io);
        }
        let mut writer = Runs::open(FileStorage::new(file))?;
        let path = base.with_extension("th6");
        if path.symlink_metadata().is_ok_and(|m| !m.is_file()) {
            return Err(th::Error::Io);
        }
        let screens = FileRecorder::append(&path, ROWS, COLS, now, 3)?;
        let now = screens.run_start_ns();
        writer.begin_run(now, TRANSPORT_PIPE, b"ACP")?;
        // Every scroll is explicit. No redraw inference or synchronized
        // update should combine the characters of a streamed reply.
        Ok(Self {
            writer,
            screens: Some(screens),
            row: 0,
            col: 0,
            at: now,
            wraps: 0,
            speaker: "",
        })
    }
    fn next_row(&mut self, wrapped: bool) -> th::Result<()> {
        if wrapped {
            self.wraps |= 1 << self.row;
        }
        self.col = 0;
        if self.row + 1 == ROWS {
            self.screens.as_mut().unwrap().recorder().scroll_rows(
                self.at,
                0,
                ROWS - 1,
                1,
                Some(self.wraps & 1),
            )?;
            self.wraps >>= 1;
        } else {
            self.row += 1;
        }
        Ok(())
    }

    fn write(
        &mut self,
        speaker: &'static str,
        text: &str,
        chunk: bool,
        now: u64,
    ) -> th::Result<()> {
        self.at = self.at.max(now);
        if self.speaker != speaker || !chunk {
            if self.col != 0 {
                self.next_row(false)?;
            }
            self.speaker = speaker;
            self.write_text(&format!("{speaker}> "))?;
        }
        self.write_text(text)?;
        let screens = self.screens.as_mut().unwrap();
        let mut mode = *b"\0BM6T\x20\x04\0\0\0\0\0";
        let len = if self.wraps == 0 { 6 } else {
            mode[5] |= 128;
            mode[8..].copy_from_slice(&(self.wraps as u32).to_le_bytes());
            mode.len()
        };
        screens.recorder().extra(self.at, &mode[..len])?;
        screens
            .recorder()
            .cursor(self.at, self.row, self.col.min(COLS - 1))?;
        screens.flush()
    }

    fn write_text(&mut self, text: &str) -> th::Result<()> {
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\n' {
                self.next_row(false)?;
                continue;
            }
            let c = if c == '\t' { ' ' } else { c };
            let Some(width @ 1..=2) = c.width() else {
                continue;
            };
            if usize::from(self.col) + width > usize::from(COLS) {
                self.next_row(true)?;
            }
            let mut bytes = [0; 28];
            let mut n = c.encode_utf8(&mut bytes).len();
            while let Some(c) = chars.next_if(|c| c.width() == Some(0)) {
                if n < 24 {
                    n += c.encode_utf8(&mut bytes[n..]).len();
                }
            }
            let pair = [
                CellIn {
                    text: &bytes[..n],
                    attr: if width == 2 { 2 << 12 } else { 0 },
                    ..Default::default()
                },
                CellIn::default(),
            ];
            self.screens.as_mut().unwrap().recorder().write(
                self.at,
                self.row,
                self.col,
                &pair[..width],
            )?;
            self.col += width as u16;
        }
        Ok(())
    }
}

impl Drop for Archive {
    fn drop(&mut self) {
        if let Some(screen) = self.screens.take() {
            let _ = screen.finish(self.at);
        }
        let _ = self.writer.end_run(self.at, 1, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::event_log::{EventDir, EventLog};
    use crate::vault::mask::SecretMasker;
    use serde_json::json;
    use std::{fs, sync::Arc};

    #[test]
    fn broker_replays_only_masked_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        fs::create_dir(&logs).unwrap();
        let id = "123456abcdef";
        let masker = SecretMasker::from_pairs([("KEY", "private-credential")]).unwrap();
        let mut log =
            EventLog::open_latest_segment(logs.join(format!("{id}.acp")), Arc::new(masker))
                .unwrap();
        log.append(EventDir::C2a,json!({"method":"session/prompt","params":{"prompt":[{"type":"text","text":"hello private-credential"}]}})).unwrap();
        for (kind, value) in [
            ("agent_thought_chunk", "internal"),
            ("agent_message_chunk", "hi"),
            ("agent_message_chunk", "你好"),
        ] {
            log.append(
                EventDir::A2c,
                json!({"method":"session/update","params":{"update":{
                    "sessionUpdate":kind,"content":{"type":"text","text":value}
                }}}),
            )
            .unwrap();
        }
        drop(log);
        let base = dir.path().join(id);
        let reader = th::reader::Reader::open(FileStorage::new(
            fs::File::open(base.with_extension("runs")).unwrap(),
        ))
        .unwrap();
        assert_eq!(reader.committed_run_count().unwrap(), 1);
        let mut rec = th::rec::file::Recording::open(&base.with_extension("th6")).unwrap();
        let end = rec.end_ns().unwrap();
        let frame = rec.seek(end, None).unwrap();
        let text: String = (0..3000)
            .filter_map(|i| rec.text(frame.screens[0].cell(i)[0]))
            .map(|v| std::str::from_utf8(v).unwrap())
            .collect();
        assert!(text.contains("You> hello [secret:KEY]"), "{text:?}");
        assert!(text.contains("Agent> hi你好"), "{text:?}");
        assert!(!text.contains("private-credential") && !text.contains("internal"));
    }

    #[test]
    fn streamed_text_has_one_recording_and_constant_run_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("123456abcdef");
        let index = base.with_extension("runs");
        let file = base.with_extension("th6");
        let mut archive = Archive::open(&base, 1_000_000_000).unwrap();
        let start_size = fs::metadata(&index).unwrap().len();
        for i in 0..6203 {
            let text = format!("{i:04} sample text\n");
            archive
                .write("Agent", &text, true, 1_000_000_000 + i * 10_000_000)
                .unwrap();
        }
        assert_eq!(fs::metadata(&index).unwrap().len(), start_size);
        let mut running = Some(archive);
        for closed in [false, true] {
            if closed {
                // End the run without creating another transcript.
                drop(running.take());
            }
            let reader =
                th::reader::Reader::open(FileStorage::new(fs::File::open(&index).unwrap()))
                    .unwrap();
            assert_eq!(reader.committed_run_count().unwrap(), 1);
            assert_eq!(reader.end, start_size + if closed { 20 } else { 0 });
            let mut rec = th::rec::file::Recording::open(&file).unwrap();
            let end = rec.end_ns().unwrap();
            let (window, _) = reader.run_window(1, Some(end)).unwrap();
            assert!(window.end_ns >= 63_000_000_000);
            for (at, expected) in [
                (end, "6202 sample text"),
                (window.start_ns, "0000 sample text"),
            ] {
                let frame = rec.seek(at, None).unwrap();
                let text: String = (0..3000)
                    .filter_map(|i| rec.text(frame.screens[0].cell(i)[0]))
                    .map(|v| std::str::from_utf8(v).unwrap())
                    .collect();
                assert!(text.contains(expected), "missing {expected}");
            }
            if closed {
                break;
            }
        }
        assert!(fs::metadata(index).unwrap().len() < 4096);
    }
}
