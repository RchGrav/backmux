//! Read only conversation text. Tool results, reasoning, environment snapshots,
//! developer instructions and file attachments are not conversation turns.
use super::*;
use crate::{read_bounded_line_recovering, BoundedLine};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::BufReader,
    os::unix::fs::OpenOptionsExt,
};

fn collect(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    if depth == 0 || !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return;
    }
    let Ok(paths) = fs::read_dir(dir) else { return };
    for entry in paths.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect(&p, depth - 1, out)
        } else if regular(&p)
            && matches!(
                p.extension().and_then(|s| s.to_str()),
                Some("jsonl" | "json")
            )
        {
            out.push(p)
        }
    }
}
fn content(v: &Value) -> String {
    if let Some(t) = v.as_str() {
        return t.into();
    }
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|b| {
            b["thought"] != true
                && matches!(
                    b["type"].as_str(),
                    None | Some("text" | "input_text" | "output_text")
                )
        })
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
fn lines(path: &Path, mut visit: impl FnMut(&Value) -> bool) -> Result<(), String> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "Cannot open history file.")?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err("Invalid history file.".into());
    }
    if path.extension().is_some_and(|s| s == "json") {
        if file.metadata().is_ok_and(|m| m.len() <= 64 * 1024 * 1024) {
            if let Ok(v) = serde_json::from_reader(BufReader::new(file)) {
                visit(&v);
            }
        }
        return Ok(());
    }
    let mut reader = BufReader::new(file);
    loop {
        let l = match read_bounded_line_recovering(&mut reader, crate::MAX_LINE_BYTES) {
            Ok(BoundedLine::Line(s)) => s,
            Ok(BoundedLine::Eof) => break,
            Ok(_) => continue,
            Err(_) => return Err("Cannot read history file.".into()),
        };
        if let Ok(v) = serde_json::from_str(&l) {
            if !visit(&v) {
                break;
            }
        }
    }
    Ok(())
}
fn gemini_turn(m: &Value, turns: &mut Turns) {
    let role = match m["type"].as_str() {
        Some("gemini") => "assistant",
        Some("user") => "user",
        _ => return,
    };
    turns.add(role, &content(&m["content"]));
}
fn codex_turn(m: &Value, turns: &mut Turns, events: &mut Turns) {
    let p = &m["payload"];
    if m["type"] == "event_msg" {
        match p["type"].as_str() {
            Some("user_message") => events.add("user", p["message"].as_str().unwrap_or("")),
            Some("agent_message") => events.add("assistant", p["message"].as_str().unwrap_or("")),
            _ => {}
        }
    }
    if m["type"] != "response_item" || p["type"] != "message" {
        return;
    }
    let role = p["role"].as_str().unwrap_or("");
    if !matches!(role, "assistant" | "user") {
        return;
    }
    let t = content(&p["content"]);
    if role == "user"
        && [
            "<environment_context>",
            "# AGENTS.md instructions",
            "<codex_internal_context",
            "<permissions instructions>",
        ]
        .iter()
        .any(|s| t.trim_start().starts_with(s))
    {
        return;
    }
    turns.add(role, &t);
}
impl Catalog<'_> {
    pub(super) fn files(&mut self, name: &str, harness: &str) {
        let mut files = vec![];
        let base = |key: &str, def: &str| {
            std::env::var_os(key)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| self.home.join(def))
        };
        match name {
            "codex" => {
                let dir = base("CODEX_HOME", ".codex");
                for sub in ["sessions", "archived_sessions"] {
                    collect(&dir.join(sub), 4, &mut files)
                }
            }
            "claude" => collect(
                &base("CLAUDE_CONFIG_DIR", ".claude").join("projects"),
                2,
                &mut files,
            ),
            "gemini" => collect(
                &base("GEMINI_CLI_HOME", "").join(".gemini/tmp"),
                3,
                &mut files,
            ),
            _ => return,
        }
        for path in files {
            if self.cancel.load(Ordering::Relaxed) {
                break;
            }
            if name == "gemini" && !path.parent().is_some_and(|p| p.ends_with("chats")) {
                continue;
            }
            if name != "gemini" && !path.extension().is_some_and(|s| s == "jsonl") {
                continue;
            }
            if let Ok((id, cwd, title, _)) = self.parse(name, &path, true) {
                self.push(
                    name,
                    &id,
                    harness,
                    &cwd,
                    &title,
                    modified(&path),
                    Source::Json(path),
                );
            }
        }
    }

    fn parse(
        &self,
        name: &str,
        path: &Path,
        summary: bool,
    ) -> Result<(String, PathBuf, String, Turns), String> {
        let mut id = String::new();
        let mut cwd = PathBuf::new();
        let mut turns = Turns::default();
        let mut events = Turns::default();
        let mut title = String::new();
        let mut positions = std::collections::HashMap::new();
        let mut valid = false;
        lines(path, |m| {
            if self.cancel.load(Ordering::Relaxed) {
                return false;
            }
            let kind = m["type"].as_str().unwrap_or("");
            match name {
                "codex" => {
                    if kind == "session_meta" {
                        let meta = &m["payload"];
                        if valid {
                            valid = false;
                            return false;
                        }
                        cwd = PathBuf::from(meta["cwd"].as_str().unwrap_or(""));
                        id = meta["id"].as_str().unwrap_or("").into();
                        valid = self.matches(&cwd);
                        return valid;
                    }
                    if valid {
                        codex_turn(m, &mut turns, &mut events)
                    }
                }
                "claude" => {
                    if !matches!(kind, "assistant" | "user")
                        || m["isSidechain"] == true
                        || m["isMeta"] == true
                    {
                        return true;
                    }
                    let dir = Path::new(m["cwd"].as_str().unwrap_or(""));
                    if !valid {
                        cwd = dir.into();
                        id = m["sessionId"].as_str().unwrap_or("").into();
                        valid = self.matches(dir);
                        if !valid {
                            return false;
                        }
                    }
                    if m["sessionId"] == id && (dir == cwd || self.matches(dir)) {
                        turns.add(kind, &content(&m["message"]["content"]));
                    }
                }
                "gemini" => {
                    let meta = m.get("$set").unwrap_or(m);
                    if let Some(hash) = meta["projectHash"].as_str() {
                        let Some(dir) = [&self.root, &self.cwd].into_iter().find(|p| {
                            format!("{:x}", Sha256::digest(p.as_os_str().as_encoded_bytes()))
                                == hash
                        }) else {
                            valid = false;
                            return false;
                        };
                        cwd = dir.clone();
                        valid = true;
                    }
                    if let Some(k) = meta["sessionId"].as_str() {
                        id = k.into()
                    }
                    if let Some(t) = meta["summary"].as_str() {
                        title = t.into()
                    }
                    if valid {
                        if let Some(messages) = meta["messages"].as_array() {
                            turns.0.clear();
                            positions.clear();
                            for msg in messages {
                                gemini_turn(msg, &mut turns)
                            }
                        } else if let Some(key) = m["id"].as_str() {
                            let i = turns.0.len();
                            gemini_turn(m, &mut turns);
                            if turns.0.len() > i {
                                if let Some(prev) = positions.insert(key.to_owned(), i) {
                                    let new = turns.0.pop().unwrap();
                                    turns.0[prev] = new;
                                    positions.insert(key.to_owned(), prev);
                                }
                            }
                        }
                    }
                }
                _ => return false,
            }
            !summary || turns.0.is_empty() && events.0.is_empty() && title.is_empty()
        })?;
        if !valid || id.is_empty() {
            return Err("Missing project or session identity.".into());
        }
        if turns.0.is_empty() {
            turns = events
        }
        if title.is_empty() {
            title = turns
                .0
                .first()
                .map(|t| t.text.clone())
                .unwrap_or_else(|| id.clone())
        }
        Ok((id, cwd, title, turns))
    }
    pub(super) fn read_file(
        &self,
        s: &Session,
        path: &Path,
        turns: &mut Turns,
    ) -> Result<(), String> {
        let (id, cwd, _, data) = self.parse(s.id.split(':').next().unwrap(), path, false)?;
        if id != s.key() || cwd != s.cwd {
            return Err("The session identity changed.".into());
        }
        *turns = data;
        Ok(())
    }
}
