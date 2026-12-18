//! Index project Backmux terminal recordings (`.thst` logical lines and `.screen`
//! snapshots) alongside ACP broker logs and external harness transcripts.

use crate::acp::{
    identity::AgentMatcher,
    records::{broker_record, is_acp_or_interface_record, read_broker_record_json},
    sock::broker_socket_path,
};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{modified, regular, Catalog, Source};
use crate::acp::harnesses::find_harness;

impl Catalog<'_> {
    pub(super) fn scan_recordings(&mut self, store: &Path) {
        let matcher = AgentMatcher::cached(&self.home);
        let mut seen = HashSet::new();
        for dir in [store.join("runs"), store.to_path_buf()] {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if self.cancel.is_cancelled() {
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
                if path.file_stem().and_then(|s| s.to_str()) != Some(id)
                    || !(12..=32).contains(&id.len())
                    || !id.bytes().all(|b| b.is_ascii_hexdigit())
                    || !seen.insert(id.to_string())
                {
                    continue;
                }
                let broker = broker_record(&rec);
                let Some(cwd) = broker
                    .as_ref()
                    .and_then(|b| b.cwd.as_deref())
                    .or_else(|| record_cwd(&rec))
                else {
                    continue;
                };
                if !self.matches_record(Path::new(cwd), &rec) {
                    continue;
                }
                let Some(media) = find_recording_media(store, id) else {
                    continue;
                };
                // A broker's diagnostic log is separate from its ACP transcript.
                // Include a real recording when the broker owns one.
                if (rec["acp_broker"] == true || broker.is_some())
                    && !media.extension().is_some_and(|ext| ext == "thst")
                {
                    continue;
                }
                let harness = broker
                    .as_ref()
                    .map(|b| b.harness.clone())
                    .unwrap_or_else(|| infer_record_harness(store, id, &rec, &matcher));
                let program = record_program(&rec);
                let title = format_record_title(&rec, id, program);
                let updated = modified(&media);
                self.push(
                    ("terminal", id),
                    &harness,
                    Path::new(cwd),
                    &title,
                    updated,
                    Source::Recording(media, program.map(str::to_owned)),
                );
            }
        }
    }
}

fn record_cwd(rec: &Value) -> Option<&str> {
    [
        rec["working"].as_str(),
        rec.pointer("/initial_launch/cwd").and_then(Value::as_str),
        rec.pointer("/observed/cwd").and_then(Value::as_str),
        rec.pointer("/terminal/workload/cwd")
            .and_then(Value::as_str),
        rec.pointer("/terminal/cwd").and_then(Value::as_str),
    ]
    .into_iter()
    .flatten()
    .find(|s| !s.is_empty())
}

fn find_recording_media(store: &Path, id: &str) -> Option<PathBuf> {
    ["thst", "log", "screen"]
        .into_iter()
        .flat_map(|ext| {
            let file = format!("{id}.{ext}");
            [store.join(&file), store.join("logs").join(file)]
        })
        .find(|p| regular(p) && p.metadata().is_ok_and(|m| m.len() > 0))
}

fn interface_harness(store: &Path, id: &str, rec: &Value) -> Option<String> {
    let file = store.join("console").join(format!("{id}.broker"));
    let marker = regular(&file)
        .then(|| fs::read_to_string(file).ok())
        .flatten();
    let broker = marker.as_deref().map(str::trim).or_else(|| {
        rec["argv"]
            .as_array()?
            .windows(2)
            .find(|a| a[0] == "-r" || a[0] == "--resume")?[1]
            .as_str()
    })?;
    let sock = broker_socket_path(store, broker).ok()?;
    let (_, _, record) = read_broker_record_json(&sock)?;
    Some(broker_record(&record)?.harness)
}

fn infer_record_harness(store: &Path, id: &str, rec: &Value, matcher: &AgentMatcher) -> String {
    if is_acp_or_interface_record(rec) {
        return interface_harness(store, id, rec).unwrap_or_else(|| "terminal".to_string());
    }
    for ptr in [
        "/terminal/workload/argv",
        "/terminal/argv",
        "/argv",
        "/initial_launch/argv",
    ] {
        if let Some(arr) = rec.pointer(ptr).and_then(Value::as_array) {
            let argv: Vec<_> = arr.iter().filter_map(Value::as_str).collect();
            if let Some(name) = matcher.identify(&argv) {
                return find_harness(name).map_or(name, |h| h.name).to_string();
            }
        }
    }
    "terminal".to_string()
}

fn record_program(rec: &Value) -> Option<&str> {
    [
        "/terminal/workload/argv/0",
        "/terminal/argv/0",
        "/argv/0",
        "/initial_launch/argv/0",
    ]
    .into_iter()
    .find_map(|ptr| {
        rec.pointer(ptr)?
            .as_str()?
            .rsplit('/')
            .next()
            .filter(|p| !p.is_empty() && !p.starts_with('-'))
    })
}

fn format_record_title(rec: &Value, id: &str, cmd: Option<&str>) -> String {
    let name = rec["name"].as_str().filter(|s| !s.is_empty());
    match (name, cmd) {
        (Some(n), Some(c)) => format!("{n} · {c}"),
        (Some(n), None) => n.to_string(),
        (None, Some(c)) => format!("{} · {c}", &id[..12.min(id.len())]),
        (None, None) => id[..12.min(id.len())].to_string(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use std::fs::File;
    use th::io::FileStorage;
    use th::lines::THEME_LEN;
    use th::style::Style;
    use th::text::{Glyph, NO_CURSOR, SOURCE_PTY};
    use th::writer::{Writer, WriterConfig};

    use super::*;

    #[test]
    fn archive_pages_cover_early_and_late_lines_and_include_broker_recordings() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        let work = dir.path().join("project");
        fs::create_dir_all(&store).unwrap();
        fs::create_dir_all(&work).unwrap();

        let term_id = "a123456789ab";
        let acp_id = "b123456789ab";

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
                "argv": ["backmux", "acp", "_serve", "--agent", "codex-acp"],
            }))
            .unwrap(),
        )
        .unwrap();

        fs::write(
            store.join(format!("{acp_id}.log")),
            "Internal broker output",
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
        for index in 1..=4200 {
            let timestamp = 2_000 + index * 2;
            let id = writer.begin_line(timestamp, SOURCE_PTY).unwrap();
            writer
                .edit_line(timestamp, id, 0, 0, &glyphs[..1], theme, NO_CURSOR)
                .unwrap();
            writer.end_line(timestamp + 1, id, 1).unwrap();
        }
        writer.flush_lines().unwrap();
        writer.commit().unwrap();
        drop(writer);

        let cancel = crate::acp::probe::CancelPipe::new().unwrap();
        let mut cat = Catalog::open(&store, &work, &cancel).unwrap();
        cat.scan(&store, Some("terminal"), None);
        assert_eq!(cat.sessions.len(), 1);
        assert_eq!(cat.sessions[0].id, format!("terminal:{term_id}"));
        assert_eq!(cat.sessions[0].harness, "codex");

        let session = &cat.sessions[0];
        assert_eq!(session.source, "recording");
        assert_eq!(session.process.as_deref(), Some(term_id));
        assert_eq!(session.program.as_deref(), Some("codex"));
        assert!(!session.title.contains("--full-auto"));
        let page = cat.page(session, false, 0, 0, 2).unwrap();
        assert_eq!(page["total"], 4201);
        assert_eq!(page["messages"][0]["text"], line_str);
        assert_eq!(page["next"]["offset"], 2);
        let tail = cat.page(session, true, 0, 0, 2).unwrap();
        assert_eq!(tail["messages"][0]["message"], 4199);
        assert_eq!(tail["messages"][1]["text"], "D");
        assert!(tail["next"].is_null());
        fs::copy(&thst_path, store.join(format!("{acp_id}.thst"))).unwrap();
        let mut agents = Catalog::open(&store, &work, &cancel).unwrap();
        let broker_session = format!("terminal:{acp_id}");
        agents.scan_source(
            &store,
            Some("codex"),
            Some(&broker_session),
            Some("recording"),
        );
        assert_eq!(agents.sessions.len(), 1);
        let broker = &agents.sessions[0];
        assert_eq!(broker.harness, "codex-acp");
        assert_eq!(agents.recent(broker, 8).unwrap().len(), 8);
        assert_eq!(
            agents.page(broker, false, 0, 0, 1).unwrap()["messages"][0]["text"],
            line_str
        );
        cancel.cancel();
        assert!(cat.page(session, false, 0, 0, 1).is_err());
    }

    #[test]
    fn interface_capture_uses_its_broker_and_stays_in_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        let work = dir.path().join("project");
        fs::create_dir_all(store.join("runs")).unwrap();
        fs::create_dir_all(store.join("logs")).unwrap();
        fs::create_dir_all(&work).unwrap();

        let broker = "b123456789ab";
        let interface = "a123456789ab";
        let foreign = "c123456789ab";
        let write = |id: &str, cwd: &Path, argv: Value| {
            let record = json!({"id":id,"working":cwd,"argv":argv});
            fs::write(store.join(format!("runs/{id}.json")), record.to_string()).unwrap();
            fs::write(store.join(format!("logs/{id}.log")), "Output").unwrap();
        };
        write(
            broker,
            &work,
            json!(["backmux", "acp", "_serve", "--agent", "portable-acp"]),
        );
        write(
            interface,
            &work,
            json!(["backmux", "interface", "-r", broker]),
        );
        write(
            foreign,
            dir.path(),
            json!(["backmux", "interface", "-r", broker]),
        );
        let cancel = crate::acp::probe::CancelPipe::new().unwrap();
        let mut cat = Catalog::open(&store, &work, &cancel).unwrap();
        cat.scan_source(&store, Some("portable-acp"), None, Some("recording"));
        assert_eq!(cat.sessions.len(), 1);
        assert_eq!(cat.sessions[0].id, format!("terminal:{interface}"));
    }

    #[test]
    fn long_log_pages_retain_utf8_offsets_and_mask_hits_beyond_the_first_page() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let id = "a123456789ab";
        let rec = json!({"id":id, "working":store, "argv":["/bin/echo","codex"]});
        fs::write(store.join(format!("{id}.json")), rec.to_string()).unwrap();
        let line = "界".repeat(55_000);
        let log = format!("first\n{line}end\nold-token secret-value\n");
        fs::write(store.join(format!("{id}.log")), log).unwrap();
        fs::write(store.join(format!("{id}.screen")), "only the final screen").unwrap();
        let cancel = crate::acp::probe::CancelPipe::new().unwrap();
        let mut cat = Catalog::open(store, store, &cancel).unwrap();
        cat.masker = std::sync::Arc::new(
            crate::vault::mask::SecretMasker::from_pairs([("test", "secret-value")]).unwrap(),
        );
        cat.scan_source(store, None, None, Some("recording"));
        let session = &cat.sessions[0];
        assert_eq!(session.harness, "terminal");
        let mut hits = vec![];
        cat.search_text(session, "OLD-token", |i, role, text| {
            hits.push((i, role, text));
            true
        })
        .unwrap();
        assert_eq!(
            hits,
            vec![(2, "terminal", "old-token [secret:test]".to_string())]
        );
        let page = cat.page(session, false, 1, 0, 2).unwrap();
        assert_eq!(page["next"], json!({"offset":1,"character":32000}));
        let rest = cat.page(session, false, 1, 32000, 2).unwrap();
        assert_eq!(
            rest["messages"][0]["text"],
            format!("{}end", "界".repeat(23_000))
        );
        assert_eq!(rest["messages"][1]["text"], "old-token [secret:test]");
        assert!(rest["next"].is_null());
        let tail = cat.page(session, true, 0, 0, 1).unwrap();
        assert_eq!(tail["messages"][0], rest["messages"][1]);
    }
}
