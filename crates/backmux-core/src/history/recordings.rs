//! Index project Backmux terminal recordings (`.thst` logical lines and `.screen`
//! snapshots) alongside ACP broker logs and external harness transcripts.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use serde_json::Value;
use th::io::FileStorage;
use th::played::Cut;
use th::reader::Reader;

use super::{modified, regular, Catalog, Source, Turns};
use crate::acp::harnesses::find_harness;

const MAX_RECORDING_LINES: u64 = 4_000;
const TURN_CHAR_BUDGET: usize = 1_600;
const MAX_SCREEN_BYTES: usize = 128 * 1024;

impl Catalog<'_> {
    pub(super) fn scan_recordings(&mut self, store: &Path) {
        let mut seen = HashSet::new();
        for dir in [store.join("runs"), store.to_path_buf()] {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if self.cancel.load(Ordering::Relaxed) {
                    return;
                }
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("json") || !regular(&path) {
                    continue;
                }
                let Ok(bytes) = fs::read(&path) else {
                    continue;
                };
                let Ok(rec) = serde_json::from_slice::<Value>(&bytes) else {
                    continue;
                };
                let Some(id) = rec["id"].as_str() else {
                    continue;
                };
                if !(12..=32).contains(&id.len())
                    || !id.bytes().all(|b| b.is_ascii_hexdigit())
                    || !seen.insert(id.to_string())
                {
                    continue;
                }
                if is_acp_or_interface_record(&rec) {
                    continue;
                }
                let Some(cwd) = record_cwd(&rec) else {
                    continue;
                };
                let Some(media) = find_recording_media(store, id) else {
                    continue;
                };
                let harness = infer_record_harness(&rec);
                let title = format_record_title(&rec, id);
                let updated = modified(&media);
                self.push(
                    "terminal",
                    id,
                    &harness,
                    Path::new(cwd),
                    &title,
                    updated,
                    Source::Recording(media),
                );
            }
        }
    }

    pub(super) fn read_recording(&self, path: &Path, turns: &mut Turns) -> Result<(), String> {
        if path.extension().and_then(|e| e.to_str()) == Some("thst") {
            read_thst_lines(path, &self.cancel, turns);
            if turns.0.is_empty() {
                for ext in ["screen", "log"] {
                    let alt = path.with_extension(ext);
                    if regular(&alt) {
                        read_screen_text(&alt, turns);
                        if !turns.0.is_empty() {
                            break;
                        }
                    }
                }
            }
        } else {
            read_screen_text(path, turns);
        }
        Ok(())
    }
}

fn is_acp_or_interface_record(rec: &Value) -> bool {
    if rec["acp_broker"].as_bool() == Some(true) {
        return true;
    }
    let Some(argv) = rec["argv"].as_array() else {
        return false;
    };
    let words: Vec<&str> = argv.iter().filter_map(Value::as_str).collect();
    if words.len() >= 2 {
        let base = words[0].rsplit('/').next().unwrap_or(words[0]);
        if matches!(base, "backmux" | "backmux-test" | "exe") {
            if words[1] == "interface" {
                return true;
            }
            if words.len() >= 3 && words[1] == "acp" && words[2] == "_serve" {
                return true;
            }
        }
    }
    false
}

fn record_cwd(rec: &Value) -> Option<&str> {
    [
        rec["working"].as_str(),
        rec.pointer("/initial_launch/cwd").and_then(Value::as_str),
        rec.pointer("/observed/cwd").and_then(Value::as_str),
        rec.pointer("/terminal/workload/cwd").and_then(Value::as_str),
        rec.pointer("/terminal/cwd").and_then(Value::as_str),
    ]
    .into_iter()
    .flatten()
    .find(|s| !s.is_empty())
}

fn find_recording_media(store: &Path, id: &str) -> Option<PathBuf> {
    for candidate in [
        store.join("logs").join(format!("{id}.thst")),
        store.join(format!("{id}.thst")),
        store.join("logs").join(format!("{id}.screen")),
        store.join(format!("{id}.screen")),
        store.join("logs").join(format!("{id}.log")),
        store.join(format!("{id}.log")),
    ] {
        if regular(&candidate) && candidate.metadata().is_ok_and(|m| m.len() > 0) {
            return Some(candidate);
        }
    }
    None
}

fn infer_record_harness(rec: &Value) -> String {
    for ptr in ["/terminal/workload/argv", "/argv"] {
        if let Some(arr) = rec.pointer(ptr).and_then(Value::as_array) {
            for word in arr.iter().filter_map(Value::as_str) {
                if word.starts_with('-') {
                    continue;
                }
                let base = word.rsplit('/').next().unwrap_or(word);
                if let Some(spec) = find_harness(base) {
                    return spec.name.to_string();
                }
            }
        }
    }
    "terminal".to_string()
}

fn format_record_title(rec: &Value, id: &str) -> String {
    let name = rec["name"].as_str().filter(|s| !s.is_empty());
    let cmd = rec["argv"].as_array().map(|arr| {
        let mut parts = Vec::new();
        for (idx, val) in arr.iter().filter_map(Value::as_str).take(4).enumerate() {
            if idx == 0 {
                parts.push(val.rsplit('/').next().unwrap_or(val));
            } else {
                parts.push(val);
            }
        }
        parts.join(" ")
    });
    match (name, cmd.filter(|s| !s.is_empty())) {
        (Some(n), Some(c)) => format!("{n} · {c}"),
        (Some(n), None) => n.to_string(),
        (None, Some(c)) => format!("{} · {c}", &id[..12.min(id.len())]),
        (None, None) => id[..12.min(id.len())].to_string(),
    }
}

fn strip_terminal_controls(raw: &str) -> String {
    raw.chars()
        .filter(|&c| c == '\t' || (!c.is_control() && c != '\u{feff}'))
        .collect::<String>()
        .trim_end()
        .to_string()
}

fn read_thst_lines(path: &Path, cancel: &std::sync::atomic::AtomicBool, turns: &mut Turns) {
    let Ok(file) = File::open(path) else {
        return;
    };
    let io = FileStorage::new(file);
    let Ok(mut reader) = Reader::open(io) else {
        return;
    };
    let Some((first, last)) = reader.line_range().ok().flatten() else {
        return;
    };
    if first > last {
        return;
    }
    let start = first.max(last.saturating_sub(MAX_RECORDING_LINES - 1));
    let mut chunk = String::new();
    let mut cur_run: Option<u64> = None;
    for line_id in start..=last {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(ver) = reader.line_version_by(line_id, Cut::ALL) else {
            continue;
        };
        let Ok(bytes) = reader.line_text(&ver) else {
            continue;
        };
        let clean = strip_terminal_controls(&String::from_utf8_lossy(&bytes));
        if clean.trim().is_empty() {
            continue;
        }
        let run_changed = cur_run.is_some_and(|r| r != ver.run_id);
        if (!chunk.is_empty() && chunk.len() + clean.len() + 1 > TURN_CHAR_BUDGET) || run_changed {
            turns.add("terminal", &chunk);
            chunk.clear();
        }
        if !chunk.is_empty() {
            chunk.push('\n');
        }
        chunk.push_str(&clean);
        cur_run = Some(ver.run_id);
    }
    if !chunk.is_empty() {
        turns.add("terminal", &chunk);
    }
}

fn read_screen_text(path: &Path, turns: &mut Turns) {
    let Ok(mut file) = File::open(path) else {
        return;
    };
    let mut buf = Vec::new();
    let _ = (&mut file).take(MAX_SCREEN_BYTES as u64).read_to_end(&mut buf);
    let raw = String::from_utf8_lossy(&buf);
    let mut chunk = String::new();
    for line in raw.lines() {
        let clean = strip_terminal_controls(line);
        if clean.trim().is_empty() {
            continue;
        }
        if !chunk.is_empty() && chunk.len() + clean.len() + 1 > TURN_CHAR_BUDGET {
            turns.add("terminal", &chunk);
            chunk.clear();
        }
        if !chunk.is_empty() {
            chunk.push('\n');
        }
        chunk.push_str(&clean);
    }
    if !chunk.is_empty() {
        turns.add("terminal", &chunk);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use serde_json::json;
    use th::lines::THEME_LEN;
    use th::style::Style;
    use th::text::{Glyph, NO_CURSOR, SOURCE_PTY};
    use th::writer::{Writer, WriterConfig};

    use super::*;

    #[test]
    fn scans_and_reads_project_thst_recordings_while_skipping_acp_brokers() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        let work = dir.path().join("project");
        fs::create_dir_all(&store).unwrap();
        fs::create_dir_all(&work).unwrap();

        let term_id = "0123456789abcdef01234567";
        let acp_id = "abcdef0123456789abcdef01";

        fs::write(
            store.join(format!("{term_id}.json")),
            serde_json::to_vec(&json!({
                "id": term_id,
                "name": "build_pane",
                "working": work,
                "argv": ["/usr/bin/codex", "--full-auto"],
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            store.join(format!("{acp_id}.json")),
            serde_json::to_vec(&json!({
                "id": acp_id,
                "name": "acp_broker",
                "acp_broker": true,
                "working": work,
                "argv": ["backmux", "acp", "_serve"],
            }))
            .unwrap(),
        )
        .unwrap();

        let thst_path = store.join(format!("{term_id}.thst"));
        let file = File::options()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&thst_path)
            .unwrap();
        let mut writer = Writer::open(FileStorage::new(file), WriterConfig::default()).unwrap();
        let theme = writer.register_theme(&[0u8; THEME_LEN]).unwrap();
        writer.begin_run(1_000, 0, b"xterm").unwrap();
        writer.begin_logical_span(1_000).unwrap();
        let lid = writer.begin_line(1_000, SOURCE_PTY).unwrap();
        let line_str = "DECISION: switch migration lock to advisory_xact";
        let owned: Vec<Glyph> = line_str
            .chars()
            .map(|c| Glyph {
                text: c.to_string().into_bytes(),
                width: 1,
                style: Style::default(),
            })
            .collect();
        let glyphs: Vec<_> = owned.iter().map(Glyph::as_ref).collect();
        writer
            .edit_line(1_000, lid, 0, 0, &glyphs, theme, NO_CURSOR)
            .unwrap();
        writer.end_line(2_000, lid, 1).unwrap();
        writer.flush_lines().unwrap();
        writer.commit().unwrap();
        drop(writer);

        let cancel = AtomicBool::new(false);
        let mut cat = Catalog::open(&store, &work, &cancel, false).unwrap();
        cat.scan(&store, Some("terminal"), None);
        assert_eq!(cat.sessions.len(), 1);
        assert_eq!(cat.sessions[0].id, format!("terminal:{term_id}"));
        assert_eq!(cat.sessions[0].harness, "codex");

        let turns = cat.read(&cat.sessions[0]).unwrap();
        assert_eq!(turns.len(), 1);
        assert!(turns[0].text.contains("advisory_xact"));
    }
}
