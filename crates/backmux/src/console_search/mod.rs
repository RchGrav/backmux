//! `.backmux/` SQLite FTS5 console search index over `.pinot` `LOGICAL_ARENA`,
//! unique `SPATIAL_ARENA` lines, and fallback Backmux process logs (`BM-31`).

pub mod discover;
pub mod extract;

#[cfg(test)]
mod tests;

use crate::project::Project;
use crate::vault::mask::SecretMasker;
use extract::{extract_source, DiscoveredSource, SourceKind};
use rusqlite::{params, types::Value as SqlValue, Connection, OpenFlags};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const DB_FILENAME: &str = "console_search.sqlite";
const INDEX_SCHEMA_VERSION: i64 = 2;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS sessions (
    session_id TEXT PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    format TEXT NOT NULL,
    record_id TEXT,
    handle TEXT,
    harness TEXT,
    command TEXT,
    cwd TEXT,
    peer_target TEXT,
    file_size INTEGER NOT NULL,
    mtime_ms INTEGER NOT NULL,
    line_count INTEGER NOT NULL,
    indexed_ms INTEGER NOT NULL
);
CREATE VIRTUAL TABLE IF NOT EXISTS lines_fts USING fts5(
    session_id UNINDEXED,
    source_kind UNINDEXED,
    line_no UNINDEXED,
    text,
    command,
    handle,
    tokenize = 'unicode61'
);
";

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn flock_exclusive(file: &File) -> Result<(), String> {
    use std::os::unix::io::AsRawFd;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
    if rc != 0 {
        return Err(format!(
            "cannot lock console search database: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

/// Build an FTS5 `MATCH` expression that safely quotes every term/phrase.
pub fn build_fts5_query(raw: &str) -> Result<String, String> {
    let mut terms = Vec::new();
    let mut chars = raw.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        let mut buf = String::new();
        if ch == '"' {
            chars.next();
            while let Some(c) = chars.next() {
                if c == '"' {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        buf.push('"');
                    } else {
                        break;
                    }
                } else {
                    buf.push(c);
                }
            }
        } else {
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                buf.push(c);
                chars.next();
            }
        }
        if !buf.trim().is_empty() {
            let escaped = buf.replace('"', "\"\"");
            terms.push(format!("\"{escaped}\""));
        }
    }
    if terms.is_empty() {
        return Err("Provide a non-empty search query.".into());
    }
    Ok(terms.join(" AND "))
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct IndexSummary {
    pub db_path: String,
    pub sessions_indexed: u64,
    pub files_updated: u64,
    pub files_skipped: u64,
    pub files_pruned: u64,
    pub lines_added: u64,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct SearchQuery {
    pub query: String,
    pub session: Option<String>,
    pub handle: Option<String>,
    pub harness: Option<String>,
    pub source: Option<SourceKind>,
    pub limit: u16,
    pub offset: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct SearchHit {
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub format: String,
    pub source_kind: String,
    pub line_no: u64,
    pub snippet: String,
    pub line: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peer_target: Option<String>,
    pub score: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct SearchOutput {
    pub query: String,
    pub matches: Vec<SearchHit>,
    pub total_hits: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<u64>,
}

pub struct ConsoleSearchStore {
    path: PathBuf,
    db: Connection,
    _lock: File,
}

impl ConsoleSearchStore {
    /// Open or create `<project.root>/.backmux/console_search.sqlite` with `0600` mode
    /// and a sibling flock lock (safe on macOS XNU where flock and fcntl share locks).
    pub(crate) fn open_for_project(project: &Project) -> Result<Self, String> {
        let dir = project.root.join(".backmux");
        Self::open_in_dir(&dir)
    }

    pub fn open_in_dir(dir: &Path) -> Result<Self, String> {
        if !dir.exists() {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        }
        let dir_meta = dir
            .symlink_metadata()
            .map_err(|e| format!("cannot stat {}: {e}", dir.display()))?;
        if !dir_meta.is_dir() || dir_meta.uid() != unsafe { libc::geteuid() } {
            return Err(format!(
                "refusing to use untrusted .backmux directory: {}",
                dir.display()
            ));
        }
        let real_dir = dir
            .canonicalize()
            .map_err(|e| format!("cannot resolve {}: {e}", dir.display()))?;
        let db_path = real_dir.join(DB_FILENAME);
        let lock_path = real_dir.join("console_search.sqlite.lock");
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .mode(0o600)
            .open(&lock_path)
            .map_err(|e| format!("cannot open search lock {}: {e}", lock_path.display()))?;
        let lock_meta = lock
            .metadata()
            .map_err(|e| format!("cannot stat search lock: {e}"))?;
        if !lock_meta.is_file() || lock_meta.uid() != unsafe { libc::geteuid() } {
            return Err("refusing to use untrusted search lock file".into());
        }
        flock_exclusive(&lock)?;

        let pre_existed = db_path.exists();
        if pre_existed {
            let m = db_path
                .symlink_metadata()
                .map_err(|e| format!("cannot stat {}: {e}", db_path.display()))?;
            if !m.is_file() || m.uid() != unsafe { libc::geteuid() } {
                return Err(format!(
                    "refusing to open untrusted search db: {}",
                    db_path.display()
                ));
            }
        }
        let db = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(|e| format!("cannot open console search sqlite: {e}"))?;
        let _ = fs::set_permissions(&db_path, fs::Permissions::from_mode(0o600));
        db.busy_timeout(Duration::from_millis(5000))
            .map_err(|e| format!("cannot configure sqlite busy_timeout: {e}"))?;
        db.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;",
        )
        .map_err(|e| format!("cannot configure sqlite WAL: {e}"))?;
        db.execute_batch(SCHEMA)
            .map_err(|e| format!("cannot initialize console search FTS5 schema: {e}"))?;
        let user_version: i64 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|e| format!("cannot read console search schema version: {e}"))?;
        if user_version < INDEX_SCHEMA_VERSION {
            db.execute_batch(&format!(
                "DELETE FROM lines_fts; DELETE FROM sessions; PRAGMA user_version = {INDEX_SCHEMA_VERSION};"
            ))
            .map_err(|e| format!("cannot reset stale console search index: {e}"))?;
        }
        Ok(Self {
            path: db_path,
            db,
            _lock: lock,
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.path
    }

    /// Incrementally index added/changed sources and prune deleted sources.
    pub fn sync(
        &mut self,
        sources: &[DiscoveredSource],
        masker: &SecretMasker,
        force_reindex: bool,
    ) -> Result<IndexSummary, String> {
        let mut summary = IndexSummary {
            db_path: self.path.display().to_string(),
            ..Default::default()
        };
        let tx = self
            .db
            .transaction()
            .map_err(|e| format!("cannot begin search index transaction: {e}"))?;

        let mut existing: HashMap<String, (String, i64, i64)> = HashMap::new();
        {
            let mut stmt = tx
                .prepare("SELECT path, session_id, file_size, mtime_ms FROM sessions")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        (
                            r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, i64>(3)?,
                        ),
                    ))
                })
                .map_err(|e| e.to_string())?;
            for row in rows {
                let (p, info) = row.map_err(|e| e.to_string())?;
                existing.insert(p, info);
            }
        }

        let live_paths: HashSet<String> = sources
            .iter()
            .map(|s| s.path.display().to_string())
            .collect();
        for (old_path, (old_sid, _, _)) in &existing {
            if !live_paths.contains(old_path) {
                tx.execute("DELETE FROM lines_fts WHERE session_id = ?1", [old_sid])
                    .map_err(|e| e.to_string())?;
                tx.execute("DELETE FROM sessions WHERE session_id = ?1", [old_sid])
                    .map_err(|e| e.to_string())?;
                summary.files_pruned += 1;
            }
        }

        let ts = now_ms();
        for src in sources {
            let path_str = src.path.display().to_string();
            if !force_reindex {
                if let Some((sid, sz, mt)) = existing.get(&path_str) {
                    if sid == &src.session_id && *sz == src.file_size && *mt == src.mtime_ms {
                        summary.files_skipped += 1;
                        continue;
                    }
                }
            }
            let lines = match extract_source(src, masker) {
                Ok(l) => l,
                Err(msg) => {
                    summary.warnings.push(msg);
                    continue;
                }
            };
            tx.execute(
                "DELETE FROM lines_fts WHERE session_id = ?1",
                [&src.session_id],
            )
            .map_err(|e| e.to_string())?;
            if let Some((old_sid, _, _)) = existing.get(&path_str) {
                if old_sid != &src.session_id {
                    tx.execute("DELETE FROM lines_fts WHERE session_id = ?1", [old_sid])
                        .map_err(|e| e.to_string())?;
                    tx.execute("DELETE FROM sessions WHERE session_id = ?1", [old_sid])
                        .map_err(|e| e.to_string())?;
                }
            }
            let cmd = src.command.as_deref().unwrap_or("");
            let handle = src.handle.as_deref().unwrap_or("");
            tx.execute(
                "INSERT INTO sessions(session_id, path, format, record_id, handle, harness,
                 command, cwd, peer_target, file_size, mtime_ms, line_count, indexed_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                 ON CONFLICT(session_id) DO UPDATE SET
                   path=excluded.path, format=excluded.format, record_id=excluded.record_id,
                   handle=excluded.handle, harness=excluded.harness, command=excluded.command,
                   cwd=excluded.cwd, peer_target=excluded.peer_target, file_size=excluded.file_size,
                   mtime_ms=excluded.mtime_ms, line_count=excluded.line_count,
                   indexed_ms=excluded.indexed_ms",
                params![
                    src.session_id,
                    path_str,
                    src.format.as_str(),
                    src.record_id,
                    src.handle,
                    src.harness,
                    src.command,
                    src.cwd,
                    src.peer_target,
                    src.file_size,
                    src.mtime_ms,
                    lines.len() as i64,
                    ts,
                ],
            )
            .map_err(|e| e.to_string())?;
            {
                let mut ins = tx
                    .prepare_cached(
                        "INSERT INTO lines_fts(session_id, source_kind, line_no, text, command, handle)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    )
                    .map_err(|e| e.to_string())?;
                for line in &lines {
                    ins.execute(params![
                        src.session_id,
                        line.kind.as_str(),
                        line.line_no as i64,
                        line.text,
                        cmd,
                        handle,
                    ])
                    .map_err(|e| e.to_string())?;
                }
            }
            summary.files_updated += 1;
            summary.lines_added += lines.len() as u64;
        }

        summary.sessions_indexed = tx
            .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get::<_, i64>(0))
            .map_err(|e| e.to_string())? as u64;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(summary)
    }

    pub fn search(&self, req: &SearchQuery) -> Result<SearchOutput, String> {
        let fts_query = build_fts5_query(&req.query)?;
        let limit = req.limit.clamp(1, 100) as i64;
        let offset = req.offset as i64;

        let mut clauses = vec!["lines_fts MATCH ?1".to_owned()];
        let mut vals: Vec<SqlValue> = vec![SqlValue::Text(fts_query)];
        if let Some(s) = &req.session {
            vals.push(SqlValue::Text(s.clone()));
            clauses.push(format!("s.session_id = ?{}", vals.len()));
        }
        if let Some(h) = &req.handle {
            vals.push(SqlValue::Text(h.clone()));
            clauses.push(format!("s.handle = ?{}", vals.len()));
        }
        if let Some(hr) = &req.harness {
            vals.push(SqlValue::Text(hr.clone()));
            clauses.push(format!("s.harness = ?{}", vals.len()));
        }
        if let Some(sk) = req.source {
            vals.push(SqlValue::Text(sk.as_str().to_owned()));
            clauses.push(format!("lines_fts.source_kind = ?{}", vals.len()));
        }
        let where_sql = clauses.join(" AND ");

        let count_sql = format!(
            "SELECT COUNT(*) FROM lines_fts JOIN sessions s ON s.session_id = lines_fts.session_id WHERE {where_sql}"
        );
        let total_hits = self
            .db
            .query_row(&count_sql, rusqlite::params_from_iter(vals.iter()), |r| {
                r.get::<_, i64>(0)
            })
            .map_err(|e| format!("console search count failed: {e}"))? as u64;

        let limit_idx = vals.len() + 1;
        let offset_idx = vals.len() + 2;
        vals.push(SqlValue::Integer(limit));
        vals.push(SqlValue::Integer(offset));

        let sql = format!(
            "SELECT s.session_id, s.record_id, s.handle, s.harness, s.command, s.cwd,
                    s.format, lines_fts.source_kind, CAST(lines_fts.line_no AS INTEGER),
                    snippet(lines_fts, 3, '«', '»', '…', 24),
                    lines_fts.text, s.peer_target, bm25(lines_fts)
             FROM lines_fts
             JOIN sessions s ON s.session_id = lines_fts.session_id
             WHERE {where_sql}
             ORDER BY bm25(lines_fts) ASC, s.mtime_ms DESC, CAST(lines_fts.line_no AS INTEGER) ASC
             LIMIT ?{limit_idx} OFFSET ?{offset_idx}"
        );
        let mut stmt = self
            .db
            .prepare(&sql)
            .map_err(|e| format!("console search query failed: {e}"))?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(vals.iter()), |r| {
                Ok(SearchHit {
                    session_id: r.get(0)?,
                    record_id: r.get(1)?,
                    handle: r.get(2)?,
                    harness: r.get(3)?,
                    command: r.get(4)?,
                    cwd: r.get(5)?,
                    format: r.get(6)?,
                    source_kind: r.get(7)?,
                    line_no: r.get::<_, i64>(8)? as u64,
                    snippet: r.get(9)?,
                    line: r.get(10)?,
                    peer_target: r.get(11)?,
                    score: r.get(12)?,
                })
            })
            .map_err(|e| format!("console search failed: {e}"))?;
        let mut matches = Vec::new();
        for row in rows {
            matches.push(row.map_err(|e| e.to_string())?);
        }
        let next_off = req.offset + matches.len() as u64;
        let next = (next_off < total_hits).then_some(next_off);
        Ok(SearchOutput {
            query: req.query.clone(),
            matches,
            total_hits,
            next,
        })
    }
}
