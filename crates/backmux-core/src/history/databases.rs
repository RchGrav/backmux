//! Native SQLite stores stay read-only. Queries bind the selected session and
//! project, and only extract user and assistant message fields.
use super::*;
use rusqlite::{Connection, OpenFlags};

fn db(p: &Path) -> Result<Connection, String> {
    if !regular(p) {
        return Err("History database unavailable.".into());
    }
    let c = Connection::open_with_flags(
        p,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|_| "Cannot open history database.")?;
    c.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")
        .map_err(|_| "Cannot configure history reader.")?;
    Ok(c)
}
fn uri_path(uri: &str) -> Option<PathBuf> {
    let raw = uri.strip_prefix("file://").unwrap_or(uri);
    if !raw.starts_with('/') {
        return None;
    }
    let mut bytes = Vec::new();
    let mut it = raw.bytes();
    while let Some(b) = it.next() {
        bytes.push(if b == b'%' {
            let a = (it.next()? as char).to_digit(16)?;
            let b = (it.next()? as char).to_digit(16)?;
            (a * 16 + b) as u8
        } else {
            b
        })
    }
    Some(String::from_utf8(bytes).ok()?.into())
}

impl Catalog<'_> {
    pub(super) fn opencode(&mut self, id: &str) {
        let root = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| self.home.join(".local/share"));
        let path = root.join("opencode/opencode.db");
        let Ok(c) = db(&path) else { return };
        let Ok(mut st) = c.prepare("SELECT id,directory,title,time_updated FROM session") else {
            self.warnings.push("Unsupported OpenCode database.".into());
            return;
        };
        let Ok(rows) = st.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, u64>(3)?,
            ))
        }) else {
            return;
        };
        for (key, cwd, title, ms) in rows.flatten() {
            self.push(
                "opencode",
                &key,
                id,
                Path::new(&cwd),
                &title,
                ms,
                Source::OpenCode(path.clone()),
            );
        }
    }
    pub(super) fn agy(&mut self, id: &str) {
        let root = self.home.join(".gemini/antigravity-cli");
        let Ok(c) = db(&root.join("conversation_summaries.db")) else {
            return;
        };
        let Ok(mut st)=c.prepare("SELECT conversation_id,workspace_uris,title,last_modified_time FROM conversation_summaries")else{self.warnings.push("Unsupported Antigravity database.".into());return};
        let Ok(rows) = st.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        }) else {
            return;
        };
        for (key, uris, title, ts) in rows.flatten() {
            if !registry::safe_path_segment(&key) {
                continue;
            }
            let Ok(paths) = serde_json::from_str::<Vec<String>>(&uris) else {
                continue;
            };
            let paths: Vec<_> = paths.iter().filter_map(|s| uri_path(s)).collect();
            if paths.len() != 1 {
                continue;
            }
            let path = root.join("conversations").join(format!("{key}.db"));
            if regular(&path) {
                self.push(
                    "agy",
                    &key,
                    id,
                    &paths[0],
                    &title,
                    time(&ts),
                    Source::Agy(path),
                );
            }
        }
    }
}

pub(super) fn read_opencode(path: &Path, s: &Session, turns: &mut Turns) -> Result<(), String> {
    let c = db(path)?;
    let mut st = c
        .prepare(
            "SELECT m.data,p.data FROM part p JOIN message m ON m.id=p.message_id
        JOIN session s ON s.id=m.session_id WHERE s.id=?1 AND s.directory=?2 AND p.session_id=s.id
        ORDER BY m.time_created,m.id,p.time_created,p.id",
        )
        .map_err(|_| "Unsupported OpenCode message schema.")?;
    let rows = st
        .query_map([s.key(), s.cwd.to_str().unwrap_or("")], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|_| "Cannot read OpenCode messages.")?;
    for (m, p) in rows.flatten() {
        if let (Ok(m), Ok(p)) = (
            serde_json::from_str::<Value>(&m),
            serde_json::from_str::<Value>(&p),
        ) {
            if p["type"] == "text" && p["synthetic"] != true && p["ignored"] != true {
                turns.add(
                    m["role"].as_str().unwrap_or(""),
                    p["text"].as_str().unwrap_or(""),
                );
            }
        }
    }
    Ok(())
}

// Antigravity stores a protobuf step envelope. Only the visible user input
// (19.2) and assistant response (20.1) are used. Never stringify other fields.
fn varint(buf: &mut &[u8]) -> Option<usize> {
    let mut n = 0usize;
    for i in (0..usize::BITS).step_by(7) {
        let (&b, rest) = buf.split_first()?;
        *buf = rest;
        let value = usize::from(b & 127);
        if value > (usize::MAX >> i) {
            return None;
        }
        n |= value << i;
        if b < 128 {
            return Some(n);
        }
    }
    None
}
fn field(mut buf: &[u8], key: usize) -> Option<&[u8]> {
    while !buf.is_empty() {
        let tag = varint(&mut buf)?;
        let len = match tag & 7 {
            0 => {
                varint(&mut buf)?;
                continue;
            }
            1 => 8,
            2 => varint(&mut buf)?,
            5 => 4,
            _ => return None,
        };
        if tag == key * 8 + 2 {
            return buf.get(..len);
        }
        buf = buf.get(len..)?;
    }
    None
}
pub(super) fn read_agy(path: &Path, _s: &Session, turns: &mut Turns) -> Result<(), String> {
    let c = db(path)?;
    let mut st = c
        .prepare("SELECT step_type,step_payload FROM steps WHERE step_type IN (14,15) ORDER BY idx")
        .map_err(|_| "Unsupported Antigravity message schema.")?;
    let rows = st
        .query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, Vec<u8>>(1)?)))
        .map_err(|_| "Cannot read Antigravity messages.")?;
    for (kind, data) in rows.flatten() {
        let (role, outer, inner) = if kind == 14 {
            ("user", 19, 2)
        } else {
            ("assistant", 20, 1)
        };
        if let Some(text) = field(&data, outer)
            .and_then(|m| field(m, inner))
            .and_then(|v| std::str::from_utf8(v).ok())
        {
            turns.add(role, text);
        }
    }
    Ok(())
}
