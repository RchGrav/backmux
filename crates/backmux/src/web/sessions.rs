//! Unified Backmux web session discovery & spawning (zero duplicate PTY loops).
//!
//! Discovers:
//! 1. Local managed Backmux processes with `<console_dir>/<id>.pinot.sock` (live two-way Pinot).
//! 2. Pre-upgrade local Backmux processes without `.pinot.sock` (`legacy_broker: true`, `rewind: false`).
//! 3. Registered remote `wss://` cords from `CordRegistry`.
//!
//! New web shells spawn via `backmux detach --size <cols> <rows> ...` (`Command::current_dir`)
//! so they appear in `backmux ps` / TUI with full Vault masking and a real broker tap socket.

use crate::export::store_dirs;
use serde_json::{json, Value};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct LocalSessionInfo {
    pub id: String,
    pub name: String,
    pub pinot_sock: PathBuf,
    pub has_pinot_sock: bool,
    pub live: bool,
}

fn pid_alive(pid: i64) -> bool {
    if pid <= 1 {
        return false;
    }
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn is_hex_session_id(s: &str) -> bool {
    s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

enum RecordLookup {
    Live(LocalSessionInfo),
    Exited(String),
    Missing,
}

fn parse_session_record(path: &Path, console_dir: &Path) -> RecordLookup {
    let Ok(raw) = fs::read_to_string(path) else {
        return RecordLookup::Missing;
    };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else {
        return RecordLookup::Missing;
    };
    let id = v.get("id").and_then(Value::as_str).unwrap_or("").to_owned();
    if id.is_empty() {
        return RecordLookup::Missing;
    }
    let name = v
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&id)
        .to_owned();
    let bpid = v.get("broker_pid").and_then(Value::as_i64).unwrap_or(0);
    let ppid = v.get("pid").and_then(Value::as_i64).unwrap_or(0);
    let state = v.get("state").and_then(Value::as_str).unwrap_or("");
    let pinot_sock = console_dir.join(format!("{id}.pinot.sock"));
    let proc_alive = state != "exited" && state != "lost" && (pid_alive(bpid) || pid_alive(ppid));
    // A detached service also has a live PID, but no terminal to attach.
    if !proc_alive || (v["mode"].is_object() && v["mode"]["tty"] != true && bpid <= 1) {
        return RecordLookup::Exited(id);
    }
    let has_pinot_sock = pinot_sock.exists() && (bpid <= 1 || pid_alive(bpid));
    RecordLookup::Live(LocalSessionInfo {
        id,
        name,
        pinot_sock,
        has_pinot_sock,
        live: true,
    })
}

pub fn list_local_sessions(store: &Path) -> Vec<LocalSessionInfo> {
    let (record_dir, _) = store_dirs(store);
    let console_dir = store.join("console");
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(&record_dir) else {
        return out;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let RecordLookup::Live(info) = parse_session_record(&p, &console_dir) {
            out.push(info);
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    out
}

pub fn find_local_session(store: &Path, target: &str) -> Option<LocalSessionInfo> {
    if is_hex_session_id(target) {
        let (record_dir, _) = store_dirs(store);
        let console_dir = store.join("console");
        let direct = record_dir.join(format!("{target}.json"));
        match parse_session_record(&direct, &console_dir) {
            RecordLookup::Live(sess) if sess.id == target => return Some(sess),
            RecordLookup::Exited(id) if id == target => return None,
            _ => {}
        }
    }
    list_local_sessions(store)
        .into_iter()
        .find(|s| s.id == target || s.name == target)
}

pub fn list_session_json(store: &Path, cords: &[Value]) -> Vec<Value> {
    let mut out = Vec::new();
    for s in list_local_sessions(store) {
        out.push(json!({
            "id": s.id,
            "name": s.name,
            "kind": if s.has_pinot_sock { "local-pinot" } else { "legacy-broker" },
            "live": s.live,
            "rewind": s.has_pinot_sock,
            "legacy_broker": !s.has_pinot_sock,
        }));
    }
    for c in cords {
        if let Some(id) = c["session_id"].as_str() {
            if !out.iter().any(|t| t["id"].as_str() == Some(id)) {
                out.push(json!({
                    "id": id,
                    "name": id,
                    "kind": "remote-cord",
                    "live": c["connected"].as_bool().unwrap_or(false),
                    "rewind": true,
                    "legacy_broker": false,
                }));
            }
        }
    }
    let links_dir = store.join("links");
    if let Ok(rd) = fs::read_dir(&links_dir) {
        let mut lists: Vec<_> = rd.flatten().collect();
        lists.sort_by_key(|e| e.file_name());
        for ent in lists {
            let fname = ent.file_name();
            let Some(name) = fname.to_str() else { continue };
            let Some(machine) = name.strip_suffix(".list") else { continue };
            let Ok(text) = fs::read_to_string(ent.path()) else { continue };
            let keeper = text
                .lines()
                .next()
                .and_then(|l| l.strip_prefix("pid "))
                .and_then(|s| s.trim().parse::<i64>().ok())
                .unwrap_or(0);
            if !pid_alive(keeper) {
                continue;
            }
            for line in text.lines() {
                let Some(rest) = line.strip_prefix("p ") else { continue };
                let mut it = rest.split_whitespace();
                let (Some(id), Some(kind), Some(_saved), Some(rname)) =
                    (it.next(), it.next(), it.next(), it.next())
                else {
                    continue;
                };
                if id.len() != 12 {
                    continue;
                }
                let display = if rname == "-" { id } else { rname };
                let full_id = format!("{id}@{machine}");
                if !out.iter().any(|t| t["id"].as_str() == Some(full_id.as_str())) {
                    out.push(json!({
                        "id": full_id,
                        "name": format!("{display}@{machine}"),
                        "kind": "linked-remote",
                        "live": kind != "ended",
                        "rewind": false,
                        "legacy_broker": false,
                    }));
                }
            }
        }
    }
    out
}

/// Launch a real managed Backmux PTY session (never an isolated web-only PTY or process-wide `chdir`).
pub fn spawn_managed_shell(
    store: &Path,
    name: Option<String>,
    rows: u16,
    cols: u16,
    cwd: &Path,
    command: Option<Vec<String>>,
    console: bool,
) -> Result<(String, String), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let command: Vec<OsString> = match (console, command) {
        (true, Some(_)) => return Err("Choose a console or a command.".to_owned()),
        (true, None) => vec![exe.as_os_str().to_os_string(), OsString::from("shell")],
        (false, args) => args.unwrap_or_default().into_iter().map(OsString::from).collect(),
    };
    let rows = rows.clamp(5, 200);
    let cols = cols.clamp(20, 400);
    let mut cmd = Command::new(&exe);
    cmd.arg("detach");
    if let Some(n) = name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        cmd.args(["--name", n]);
    }
    cmd.args(["--size", &cols.to_string(), &rows.to_string(), "--"]);
    if command.is_empty() {
        cmd.arg(std::env::var_os("SHELL").unwrap_or_else(|| OsString::from("/bin/sh")));
    } else {
        cmd.args(&command);
    }
    if cwd.is_dir() {
        cmd.current_dir(cwd);
    }
    cmd.env("BACKMUX_STORE", store);
    let out = cmd.output().map_err(|e| format!("Failed to spawn managed shell: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("backmux detach failed: {}", err.trim()));
    }
    let id = String::from_utf8_lossy(&out.stdout)
        .lines()
        .last()
        .unwrap_or("")
        .trim()
        .to_owned();
    if id.is_empty() {
        return Err("backmux detach returned no session ID.".into());
    }
    let display = name.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| id.clone());
    Ok((id, display))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn list_local_sessions_excludes_stale_pinot_sockets_from_dead_records() {
        let dir = tempfile::tempdir().unwrap();
        let console = dir.path().join("console");
        fs::create_dir_all(&console).unwrap();
        let my_pid = unsafe { libc::getpid() };

        for (id, name, state, bpid) in [
            ("dead_lost001", "a_lost", "lost", 999_999_991i64),
            ("dead_exit002", "b_exited", "exited", my_pid as i64),
            ("live_run0003", "c_live", "running", my_pid as i64),
        ] {
            let rec = json!({
                "id": id,
                "name": name,
                "state": state,
                "broker_pid": bpid,
                "pid": bpid,
            });
            fs::write(dir.path().join(format!("{id}.json")), rec.to_string()).unwrap();
            fs::write(console.join(format!("{id}.pinot.sock")), b"").unwrap();
        }

        let got = list_local_sessions(dir.path());
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].id, "live_run0003");
        assert!(got[0].has_pinot_sock);
        assert!(got[0].live);
    }

    fn write_live_record(record_dir: &Path, console_dir: &Path, id: &str, name: &str, has_sock: bool) {
        fs::create_dir_all(record_dir).unwrap();
        fs::create_dir_all(console_dir).unwrap();
        let pid = std::process::id() as i64;
        fs::write(
            record_dir.join(format!("{id}.json")),
            json!({ "id": id, "name": name, "pid": pid, "state": "running" }).to_string(),
        )
        .unwrap();
        if has_sock {
            fs::write(console_dir.join(format!("{id}.pinot.sock")), b"").unwrap();
        }
    }

    #[test]
    fn find_local_session_uses_o1_direct_hex_fast_path_without_dir_scan() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let (record_dir, _) = store_dirs(store);
        let console_dir = store.join("console");
        let id = "deadbeef1234";
        write_live_record(&record_dir, &console_dir, id, "shell-main", true);

        // Remove read permission on record_dir (execute-only 0o111) so fs::read_dir fails
        // while direct open of <record_dir>/<id>.json still succeeds.
        fs::set_permissions(&record_dir, fs::Permissions::from_mode(0o111)).unwrap();
        let is_root = unsafe { libc::geteuid() } == 0;
        let scan_len = list_local_sessions(store).len();
        let found = find_local_session(store, id);
        fs::set_permissions(&record_dir, fs::Permissions::from_mode(0o755)).unwrap();

        if !is_root {
            assert_eq!(scan_len, 0, "directory scan should fail under mode 0o111");
        }
        let sess = found.expect("O(1) direct 12-hex lookup must succeed without read_dir");
        assert_eq!(sess.id, id);
        assert_eq!(sess.name, "shell-main");
        assert!(sess.has_pinot_sock);

        // Non-hex name lookup still falls back to directory scan.
        let by_name = find_local_session(store, "shell-main").expect("name fallback must work");
        assert_eq!(by_name.id, id);

        // Exited 12-hex session returns None in O(1) directly without directory scan.
        let dead_id = "001122334455";
        fs::write(
            record_dir.join(format!("{dead_id}.json")),
            json!({ "id": dead_id, "name": "dead", "pid": 0, "state": "exited" }).to_string(),
        )
        .unwrap();
        fs::set_permissions(&record_dir, fs::Permissions::from_mode(0o111)).unwrap();
        let dead_found = find_local_session(store, dead_id);
        fs::set_permissions(&record_dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(dead_found.is_none());
    }

    #[tokio::test]
    async fn term_ws_lookup_local_session_runs_via_spawn_blocking() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().to_path_buf();
        let (record_dir, _) = store_dirs(&store);
        let console_dir = store.join("console");
        let id = "abcdef012345";
        write_live_record(&record_dir, &console_dir, id, "ws-pane", true);

        let found = super::super::term_ws::lookup_local_session(store.clone(), id.to_owned())
            .await
            .expect("spawn_blocking lookup should resolve local session");
        assert_eq!(found.id, id);
        assert!(found.has_pinot_sock);
        assert!(super::super::term_ws::lookup_local_session(store, "ffffffffffff".into()).await.is_none());
    }
}
