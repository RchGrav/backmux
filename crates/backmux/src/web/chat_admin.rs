//! Operator-only deletion of this server's Chat history. Linked machines track
//! byte offsets and the dashboard uses line numbers, so never compact a log.
use super::{
    api::WebState,
    auth::{check_same_origin, Role},
};
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::OpenOptions,
    io::{self, BufRead, BufReader},
    os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    path::Path,
    sync::Mutex,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    peer: Option<String>,
    message: Option<String>,
    source: Option<String>,
    confirm: Option<String>,
}

#[derive(Default)]
struct Preview {
    count: usize,
    hash: Sha256,
}

impl Preview {
    fn add(&mut self, inode: u64, offset: u64, line: &[u8]) {
        self.count += 1;
        self.hash.update(inode.to_le_bytes());
        self.hash.update(offset.to_le_bytes());
        self.hash.update(line);
    }

    fn summary(self) -> Value {
        json!({"count": self.count, "revision": format!("{:x}", self.hash.finalize())})
    }
}

fn manage(root: &Path, req: Request) -> io::Result<Value> {
    static EDIT: Mutex<()> = Mutex::new(());
    let _edit = EDIT.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = Preview::default();
    let mut groups = BTreeMap::<String, Preview>::new();
    let mut edits = Vec::new();
    for (dir, prefix) in [("chat", ""), ("links", "chat-")] {
        let path = root.join(dir);
        match path.symlink_metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Ok(m) if m.is_dir() => (),
            _ => return Err(io::Error::other("Invalid chat directory")),
        }
        let mut paths = std::fs::read_dir(path)?
            .map(|e| e.map(|e| e.path()))
            .collect::<io::Result<Vec<_>>>()?;
        paths.sort();
        for path in paths {
            let Some(owner) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_prefix(prefix))
                .and_then(|n| n.strip_suffix(".log"))
            else {
                continue;
            };
            let file = OpenOptions::new()
                .read(true)
                .write(req.confirm.is_some())
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&path)?;
            let meta = file.metadata()?;
            if !meta.is_file() || meta.nlink() != 1 || meta.uid() != unsafe { libc::geteuid() } {
                return Err(io::Error::other("Invalid chat file"));
            }
            let mut ranges = Vec::new();
            let mut reader = BufReader::new(&file);
            let mut offset = 0;
            let mut line = Vec::new();
            for index in 0_u64.. {
                line.clear();
                let n = reader.read_until(b'\n', &mut line)?;
                if n == 0 || line.last() != Some(&b'\n') {
                    break;
                }
                let start = offset;
                offset += n as u64;
                let Ok(raw) = std::str::from_utf8(&line[..n - 1]) else {
                    continue;
                };
                let mut parts = raw.splitn(4, ' ');
                let (Some(ts), Some(">" | "<"), Some(name), Some(_)) =
                    (parts.next(), parts.next(), parts.next(), parts.next())
                else {
                    continue;
                };
                let Some(ms) = ts.parse::<i64>().ok().and_then(|n| n.checked_mul(1000)) else {
                    continue;
                };
                let source = if dir == "links" {
                    "link_chat_log"
                } else {
                    "chat_log"
                };
                if req.message.is_some() || req.source.is_some() {
                    let id = format!("{owner}-{ms}-{index}");
                    if req.message.as_ref() != Some(&id) || req.source.as_deref() != Some(source) {
                        continue;
                    }
                }
                if name.is_empty() {
                    continue;
                }
                let peer = if dir == "links" && !name.contains('@') {
                    format!("{name}@{owner}")
                } else {
                    name.to_owned()
                };
                if req.peer.as_ref().is_some_and(|p| p != &peer) {
                    continue;
                }
                all.add(meta.ino(), start, &line);
                groups
                    .entry(peer)
                    .or_default()
                    .add(meta.ino(), start, &line);
                if req.confirm.is_some() {
                    ranges.push((start, n - 1));
                }
            }
            if !ranges.is_empty() {
                edits.push((file, ranges));
            }
        }
    }
    let summary = all.summary();
    let Some(revision) = req.confirm else {
        let peers = groups
            .into_iter()
            .map(|(peer, p)| json!({"peer":peer, "preview":p.summary()}))
            .collect::<Vec<_>>();
        return Ok(json!({"all": summary, "peers":peers}));
    };
    if summary["revision"] != revision
        || edits.is_empty()
        || (req.message.is_some() && summary["count"] != 1)
    {
        return Ok(json!({"error":"History changed. Review the message count again."}));
    }
    for (file, ranges) in edits {
        for (start, len) in ranges {
            file.write_all_at(&vec![b'-'; len], start)?;
        }
        file.sync_data()?;
    }
    Ok(json!({"deleted":summary["count"]}))
}

pub(super) async fn handle(
    State(state): State<WebState>,
    headers: HeaderMap,
    Json(req): Json<Request>,
) -> Response {
    if !check_same_origin(&headers)
        || state.auth.session_role(&headers) != Some(Role::Operator)
        || state.auth.verify_mutation_csrf(&headers).is_err()
    {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"Operator access required."})),
        )
            .into_response();
    }
    match tokio::task::spawn_blocking(move || manage(&state.store_dir, req)).await {
        Ok(Ok(body)) if body.get("error").is_some() => {
            (StatusCode::CONFLICT, Json(body)).into_response()
        }
        Ok(Ok(body)) => Json(body).into_response(),
        _ => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":"Could not finish. Refresh to check the remaining history."})),
        )
            .into_response(),
    }
}
