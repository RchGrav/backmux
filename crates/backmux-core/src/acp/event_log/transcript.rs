//! A broker has no PTY. Project the already masked conversation onto
//! libth logical lines so the standard terminal reader can reflow it.
use super::EventRecord;
use crate::acp::messages::{content_text, Change, Message, Role};
use std::{fs::OpenOptions, os::unix::fs::OpenOptionsExt, path::Path};
use th::{
    gop::TRANSPORT_PIPE,
    io::FileStorage,
    lines::THEME_LEN,
    rec::{recorder::CellIn, save::FileRecorder},
    style::Style,
    text::{Glyph, NO_CURSOR, SOURCE_PTY},
    writer::{Writer, WriterConfig},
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
    writer: Writer<FileStorage>,
    theme: u32,
    at: u64,
    line: Option<(u64, u64)>,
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
            .open(base.with_extension("thst"))
            .map_err(|_| th::Error::Io)?;
        let meta = file.metadata().map_err(|_| th::Error::Io)?;
        if !meta.is_file() {
            return Err(th::Error::Io);
        }
        let mut writer = Writer::open(FileStorage::new(file), WriterConfig::default())?;
        let path = base.with_extension("th5");
        if path.symlink_metadata().is_ok_and(|m| !m.is_file()) {
            return Err(th::Error::Io);
        }
        let screens = FileRecorder::append(&path, ROWS, COLS, now, 3)?;
        let now = screens.run_start_ns();
        writer.begin_run(now, TRANSPORT_PIPE, b"ACP")?;
        writer.begin_logical_span(now)?;
        let theme = writer.register_theme(&[0; THEME_LEN])?;
        Ok(Self {
            writer,
            screens: Some(screens),
            row: 0,
            col: 0,
            at: now,
            line: None,
            theme,
            speaker: "",
        })
    }
    fn next_row(&mut self) -> th::Result<()> {
        self.col = 0;
        if self.row + 1 == ROWS {
            self.screens
                .as_mut()
                .unwrap()
                .recorder()
                .scroll(self.at, 0, ROWS - 1, 1)?;
        } else {
            self.row += 1;
        }
        Ok(())
    }
    fn newline(&mut self) -> th::Result<()> {
        if let Some((id, _)) = self.line.take() {
            self.writer.end_line(self.at, id, 1)?;
            self.next_row()?;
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
        self.screens.as_mut().unwrap().recorder().begin_change();
        let mut prefix = String::new();
        if self.speaker != speaker || !chunk {
            self.newline()?;
            self.speaker = speaker;
            prefix = format!("{speaker}> ");
        }
        let mut glyphs: Vec<Glyph> = Vec::new();
        for c in prefix.chars().chain(text.chars()) {
            if c == '\n' {
                self.insert(&mut glyphs)?;
                self.newline()?;
                continue;
            }
            let c = if c == '\t' { ' ' } else { c };
            let Some(width) = c.width() else {
                continue;
            };
            let mut buf = [0u8; 4];
            let bytes = c.encode_utf8(&mut buf).as_bytes();
            if width == 0 {
                if let Some(prev) = glyphs.last_mut().filter(|g| g.text.len() < 24) {
                    prev.text.extend_from_slice(bytes);
                }
                continue;
            }
            glyphs.push(Glyph {
                text: bytes.to_vec(),
                width: width as u8,
                style: Style::default(),
            });
            if glyphs.len() >= 2048 {
                self.insert(&mut glyphs)?;
            }
        }
        if !glyphs.is_empty() {
            self.insert(&mut glyphs)?;
        }
        let screens = self.screens.as_mut().unwrap();
        screens
            .recorder()
            .cursor(self.at, self.row, self.col.min(COLS - 1))?;
        screens.recorder().try_end_change()?;
        screens.flush()?;
        self.writer.commit()
    }
    fn insert(&mut self, glyphs: &mut Vec<Glyph>) -> th::Result<()> {
        let (id, pos) = match self.line {
            Some(line) => line,
            None => (self.writer.begin_line(self.at, SOURCE_PTY)?, 0),
        };
        for g in glyphs.iter() {
            let width = u16::from(g.width);
            if self.col + width > COLS {
                self.next_row()?;
            }
            let pair = [
                CellIn {
                    text: &g.text,
                    attr: if width == 2 { 2 << 12 } else { 0 },
                    ..Default::default()
                },
                CellIn::default(),
            ];
            self.screens.as_mut().unwrap().recorder().write(
                self.at,
                self.row,
                self.col,
                &pair[..width as usize],
            )?;
            self.col += width;
        }
        let refs: Vec<_> = glyphs.iter().map(Glyph::as_ref).collect();
        if !refs.is_empty() {
            self.writer
                .edit_line(self.at, id, pos, 0, &refs, self.theme, NO_CURSOR)?;
            self.writer.keep_line(id)?;
        }
        self.line = Some((id, pos + refs.len() as u64));
        glyphs.clear();
        Ok(())
    }
}

impl Drop for Archive {
    fn drop(&mut self) {
        if let Some((id, _)) = self.line.take() {
            let _ = self.writer.end_line(self.at, id, 1);
        }
        if let Some(screen) = self.screens.take() {
            let _ = screen.finish(self.at);
        }
        let _ = self
            .writer
            .commit()
            .and_then(|_| self.writer.end_span(self.at))
            .and_then(|_| self.writer.end_run(self.at, 1, 0));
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
            fs::File::open(base.with_extension("thst")).unwrap(),
        ))
        .unwrap();
        assert_eq!(reader.committed_run_count().unwrap(), 1);
        let mut rec = th::rec::file::Recording::open(&base.with_extension("th5")).unwrap();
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
}
