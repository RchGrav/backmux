//! Remote-pane & linked-machine export (`<target>@<machine>`).
//!
//! Streams recording chunks (`runs`, `pinot`, `th6*`) and logs (`log`) from a
//! peer via `backmux remote _files <machine> <id>` into an isolated temporary
//! store, then runs local Pinot/HTML/MP4/clean-log/raw export so local `ffmpeg`,
//! user CRT/view preferences, Vault masking, and destination paths all work
//! uniformly across local and linked machines.

use super::ExportKind;
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

const MAX_READ_PIECE: usize = 1024 * 1024;
const PNCH_MAGIC: &[u8; 7] = b"PNCH006";
const PNCH_HEADER_LEN: usize = 48;

fn valid_part(s: &str) -> bool {
    !s.is_empty() && !s.contains('/') && !s.contains("..") && !s.contains('\0') && !s.contains('@')
}

/// Split `<name_or_id>@<machine>` into valid non-empty components.
pub fn split_remote_target(token: &str) -> Option<(&str, &str)> {
    let (target, machine) = token.split_once('@')?;
    if valid_part(target) && valid_part(machine) {
        Some((target, machine))
    } else {
        None
    }
}

fn is_hex_id(s: &str) -> bool {
    s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_hex_prefix(s: &str) -> bool {
    s.len() >= 4 && s.len() <= 12 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn lookup_in_list(list_path: &Path, token: &str) -> Result<Option<(String, String)>, String> {
    let Ok(text) = fs::read_to_string(list_path) else {
        return Ok(None);
    };
    let mut matches: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("p ") else {
            continue;
        };
        let mut it = rest.split_whitespace();
        let (Some(id), Some(_kind), Some(_saved), Some(name)) =
            (it.next(), it.next(), it.next(), it.next())
        else {
            continue;
        };
        if !is_hex_id(id) {
            continue;
        }
        let clean_name = if name == "-" { "" } else { name };
        if id == token {
            return Ok(Some((id.to_owned(), clean_name.to_owned())));
        }
        if (!clean_name.is_empty() && clean_name == token)
            || (is_hex_prefix(token) && id.starts_with(&token.to_ascii_lowercase()))
        {
            matches.push((id.to_owned(), clean_name.to_owned()));
        }
    }
    match matches.len() {
        0 => Ok(None),
        1 => Ok(Some(matches.remove(0))),
        _ => Err(format!("Multiple processes match '{token}'. Use a full ID.")),
    }
}

/// Resolve `<name_or_id>` on `<machine>` to `(12-hex id, name)`.
pub fn resolve_remote_id(store: &Path, target: &str, machine: &str) -> Result<(String, String), String> {
    let links_dir = store.join("links");
    let primary = links_dir.join(format!("{machine}.list"));
    if let Some(found) = lookup_in_list(&primary, target)? {
        return Ok(found);
    }
    if let Ok(rd) = fs::read_dir(&links_dir) {
        for ent in rd.flatten() {
            let name = ent.file_name();
            let Some(fname) = name.to_str() else { continue };
            let Some(alias) = fname.strip_suffix(".as") else { continue };
            if let Ok(mapped) = fs::read_to_string(ent.path()) {
                if mapped.trim() == machine {
                    if let Some(found) = lookup_in_list(&links_dir.join(format!("{alias}.list")), target)? {
                        return Ok(found);
                    }
                }
            }
        }
    }
    if is_hex_id(target) {
        return Ok((target.to_ascii_lowercase(), target.to_owned()));
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    super::apply_store_env(&mut cmd, store);
    let out = cmd
        .args(["inspect", "--format", "{{.Id}}", &format!("{target}@{machine}")])
        .output()
        .map_err(|e| format!("Failed to resolve '{target}@{machine}': {e}"))?;
    if out.status.success() {
        let id = String::from_utf8_lossy(&out.stdout).trim().to_ascii_lowercase();
        if is_hex_id(&id) {
            return Ok((id, target.to_owned()));
        }
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let msg = err.trim();
    if msg.is_empty() {
        Err(format!("Target '{target}@{machine}' not found."))
    } else {
        Err(msg.to_owned())
    }
}

struct FilesClient {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl FilesClient {
    fn open(store: &Path, machine: &str, id: &str) -> Result<Self, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut cmd = Command::new(exe);
        super::apply_store_env(&mut cmd, store);
        let mut child = cmd
            .args(["remote", "_files", machine, id])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to connect to {machine}: {e}"))?;
        let stdin = child.stdin.take().ok_or("Missing helper stdin.")?;
        let stdout = BufReader::new(child.stdout.take().ok_or("Missing helper stdout.")?);
        Ok(Self { child, stdin, stdout })
    }

    fn size(&mut self, kind: &str) -> Result<Option<u64>, String> {
        writeln!(self.stdin, "s {kind}").map_err(|e| format!("Remote link write failed: {e}"))?;
        self.stdin.flush().map_err(|e| format!("Remote link flush failed: {e}"))?;
        let mut line = String::new();
        let n = self.stdout.read_line(&mut line).map_err(|e| format!("Remote link read failed: {e}"))?;
        if n == 0 {
            return Err("Remote file stream closed unexpectedly.".into());
        }
        let mut it = line.split_whitespace();
        match it.next() {
            Some("o") => {
                let sz = it.next().ok_or("Malformed remote size reply.")?.parse::<u64>()
                    .map_err(|_| "Invalid remote size reply.")?;
                Ok(Some(sz))
            }
            Some("n") => Ok(None),
            _ => Err("Malformed remote file reply.".into()),
        }
    }

    fn fetch_all(&mut self, kind: &str) -> Result<Option<Vec<u8>>, String> {
        let Some(total) = self.size(kind)? else {
            return Ok(None);
        };
        let mut out = Vec::with_capacity(usize::try_from(total).unwrap_or(0));
        let mut off = 0u64;
        while off < total {
            let want = (total - off).min(MAX_READ_PIECE as u64) as usize;
            writeln!(self.stdin, "r {kind} {off} {want}")
                .map_err(|e| format!("Remote read request failed: {e}"))?;
            self.stdin.flush().map_err(|e| format!("Remote flush failed: {e}"))?;
            let mut line = String::new();
            if self.stdout.read_line(&mut line).map_err(|e| format!("Remote read failed: {e}"))? == 0 {
                return Err("Remote file stream ended mid-read.".into());
            }
            let mut it = line.split_whitespace();
            let (Some("d"), Some(got_s)) = (it.next(), it.next()) else {
                return Err(format!("Remote read of '{kind}' failed."));
            };
            let got = got_s.parse::<usize>().map_err(|_| "Invalid remote chunk length.")?;
            if got != want {
                return Err("Remote returned unexpected byte count.".into());
            }
            let start = out.len();
            out.resize(start + got, 0);
            self.stdout.read_exact(&mut out[start..]).map_err(|e| format!("Remote payload read failed: {e}"))?;
            off += got as u64;
        }
        Ok(Some(out))
    }
}

impl Drop for FilesClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn unpack_pinot_chunks(temp_store: &Path, id: &str, stream: &[u8]) -> Result<(), String> {
    let root = temp_store.join(format!("{id}.pinot"));
    let mut at = 0usize;
    let mut count = 0usize;
    while at < stream.len() {
        if stream.len() - at < 8 {
            return Err("Truncated remote Pinot chunk length.".into());
        }
        let len = u64::from_le_bytes(stream[at..at + 8].try_into().unwrap()) as usize;
        at += 8;
        if len > stream.len() - at || len < PNCH_HEADER_LEN {
            return Err("Corrupt remote Pinot chunk stream.".into());
        }
        let chunk = &stream[at..at + len];
        at += len;
        if &chunk[..7] != PNCH_MAGIC {
            return Err("Unsupported recording format on remote machine.".into());
        }
        let session = u64::from_le_bytes(chunk[16..24].try_into().unwrap());
        let ns = u64::from_le_bytes(chunk[24..32].try_into().unwrap());
        let index = u32::from_le_bytes(chunk[40..44].try_into().unwrap());
        let sdir = root.join(format!("{session:016x}"));
        fs::create_dir_all(&sdir).map_err(|e| e.to_string())?;
        fs::write(sdir.join(format!("{index}_{ns:x}")), chunk).map_err(|e| e.to_string())?;
        count += 1;
    }
    if count == 0 {
        return Err("Remote Pinot recording is empty.".into());
    }
    Ok(())
}

fn link_local_vault(store: &Path, temp_store: &Path) {
    let src = store.join("vault");
    let dst = temp_store.join("vault");
    if src.is_dir() && !dst.exists() {
        #[cfg(unix)]
        let _ = std::os::unix::fs::symlink(&src, &dst);
    }
}

/// Stage a remote process's recording and/or log files into `temp_store`.
pub fn stage_remote_into_dir(
    temp_store: &Path,
    store: &Path,
    id: &str,
    machine: &str,
    need_rec: bool,
    need_log: bool,
) -> Result<(bool, bool), String> {
    link_local_vault(store, temp_store);
    let mut client = FilesClient::open(store, machine, id)?;
    let mut got_rec = false;
    let mut got_log = false;
    if need_rec {
        if let Some(runs) = client.fetch_all("runs")? {
            fs::write(temp_store.join(format!("{id}.runs")), runs).map_err(|e| e.to_string())?;
            got_rec = true;
        }
        if let Some(pinot) = client.fetch_all("pinot")? {
            unpack_pinot_chunks(temp_store, id, &pinot)?;
            got_rec = true;
        } else {
            for (kind, ext) in [("th6", ".th6"), ("closing", ".th6.closing"), ("tail", ".th6.tail")] {
                if let Some(bytes) = client.fetch_all(kind)? {
                    fs::write(temp_store.join(format!("{id}{ext}")), bytes).map_err(|e| e.to_string())?;
                    got_rec = true;
                }
            }
        }
    }
    if need_log {
        if let Some(log) = client.fetch_all("log")? {
            fs::write(temp_store.join(format!("{id}.log")), log).map_err(|e| e.to_string())?;
            got_log = true;
        } else {
            // Pre-upgrade peers may not serve `log` over `remote serve --files`.
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let mut cmd = Command::new(exe);
            super::apply_store_env(&mut cmd, store);
            let out = cmd
                .args(["logs", &format!("{id}@{machine}")])
                .output();
            if let Ok(o) = out {
                if o.status.success() {
                    fs::write(temp_store.join(format!("{id}.log")), o.stdout)
                        .map_err(|e| e.to_string())?;
                    got_log = true;
                }
            }
        }
    }
    Ok((got_rec, got_log))
}

/// Probe remote export capabilities with metadata-only `s <kind>` requests.
pub fn export_remote_capabilities(store: &Path, token: &str, is_operator: bool) -> Result<Value, String> {
    let (name_or_id, machine) = split_remote_target(token)
        .ok_or_else(|| format!("Invalid remote target '{token}'."))?;
    let (id, _) = resolve_remote_id(store, name_or_id, machine)?;
    let mut client = FilesClient::open(store, machine, &id)?;
    let has_runs = client.size("runs")?.is_some();
    let has_pinot = client.size("pinot")?.is_some();
    let has_th6 = if has_pinot { false } else { client.size("th6")?.is_some() };
    let has_log = client.size("log")?.is_some();
    let has_rec = has_runs || has_pinot || has_th6;
    let has_player = cfg!(feature = "player");
    let can_mp4 = has_player && is_operator && has_rec && super::ffmpeg_available();
    Ok(json!({
        "pinot": is_operator && has_pinot,
        "archive": is_operator && has_rec,
        "archive_ext": if has_pinot { "pinot" } else if has_th6 { "th6" } else { "runs" },
        "log": has_log || has_pinot,
        "raw": is_operator && has_log,
        "text": has_log || has_pinot || (has_th6 && has_runs),
        "html": has_player && is_operator && has_rec,
        "video": can_mp4,
    }))
}

/// Fetch remote files into a temp store and run local `export_bytes`.
pub fn export_remote_bytes(
    store: &Path,
    token: &str,
    kind: ExportKind,
) -> Result<(String, &'static str, Vec<u8>), String> {
    let (name_or_id, machine) = split_remote_target(token)
        .ok_or_else(|| format!("Invalid remote target '{token}'."))?;
    let (id, _) = resolve_remote_id(store, name_or_id, machine)?;
    let temp = tempfile::Builder::new().prefix("bm-rexp-").tempdir().map_err(|e| e.to_string())?;
    let temp_store = temp.path().join("backmux");
    fs::create_dir_all(&temp_store).map_err(|e| e.to_string())?;
    let need_rec = !matches!(kind, ExportKind::Raw);
    let need_log = matches!(kind, ExportKind::Log | ExportKind::Raw | ExportKind::Text | ExportKind::Html);
    let (got_rec, got_log) = stage_remote_into_dir(&temp_store, store, &id, machine, need_rec, need_log)?;
    if matches!(kind, ExportKind::Pinot | ExportKind::Archive | ExportKind::Video) && !got_rec {
        return Err(format!("No recording of '{token}' is available on {machine}."));
    }
    if matches!(kind, ExportKind::Raw) && !got_log {
        return Err(format!("No raw log of '{token}' is available on {machine}."));
    }
    if !got_rec && !got_log {
        return Err(format!("No recording or log of '{token}' is available on {machine}."));
    }
    super::export_bytes(&temp_store, &id, kind)
}

/// Run `backmux manager runs|export` for a remote primary target or remote `--clip` chapters.
pub fn run_remote_manager_recording(
    store: &Path,
    home: Option<&Path>,
    target: &str,
    args: &[String],
    json: bool,
) -> i32 {
    let result = (|| -> Result<i32, String> {
        let temp = tempfile::Builder::new().prefix("bm-rmgr-").tempdir().map_err(|e| e.to_string())?;
        let temp_store = temp.path().join("backmux");
        fs::create_dir_all(&temp_store).map_err(|e| e.to_string())?;
        let verb = args.first().map(String::as_str).unwrap_or("");
        let format = if verb == "export" { args.get(2).map(String::as_str).unwrap_or("") } else { "" };
        let need_rec = verb == "runs" || matches!(format, "archive" | "html" | "video");
        let need_log = verb == "export" && matches!(format, "log" | "raw" | "html");

        let primary_id = if let Some((name_or_id, machine)) = split_remote_target(target) {
            let (id, _) = resolve_remote_id(store, name_or_id, machine)?;
            let (got_rec, got_log) = stage_remote_into_dir(&temp_store, store, &id, machine, need_rec, need_log)?;
            if matches!(format, "archive" | "video") && !got_rec {
                return Err(format!("No recording of '{target}' is available on {machine}."));
            }
            if matches!(format, "log" | "raw") && !got_log && !got_rec {
                return Err(format!("No log of '{target}' is available on {machine}."));
            }
            id
        } else {
            // Local primary target used with one or more remote `--clip` chapters.
            let local = super::resolve_target(store, target)?;
            stage_local_into_dir(&temp_store, store, &local);
            local.id().to_owned()
        };

        let mut cmd_args: Vec<String> = vec!["manager".into()];
        if json {
            cmd_args.push("--json".into());
        }
        cmd_args.push(verb.into());
        cmd_args.push(primary_id);
        let mut i = 2usize;
        while i < args.len() {
            if args[i] == "--clip" && i + 1 < args.len() {
                cmd_args.push(args[i].clone());
                let clip_tok = &args[i + 1];
                if let Some((cn, cm)) = split_remote_target(clip_tok) {
                    let (cid, _) = resolve_remote_id(store, cn, cm)?;
                    stage_remote_into_dir(&temp_store, store, &cid, cm, true, true)?;
                    cmd_args.push(cid);
                } else {
                    if let Ok(local) = super::resolve_target(store, clip_tok) {
                        stage_local_into_dir(&temp_store, store, &local);
                        cmd_args.push(local.id().to_owned());
                    } else {
                        cmd_args.push(clip_tok.clone());
                    }
                }
                i += 2;
                continue;
            }
            cmd_args.push(args[i].clone());
            i += 1;
        }
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut cmd = Command::new(exe);
        cmd.env("XDG_STATE_HOME", temp.path())
            .env("BACKMUX_STORE", &temp_store)
            .args(&cmd_args);
        if let Some(h) = home {
            cmd.env("HOME", h);
        }
        let status = cmd.status().map_err(|e| format!("manager export failed: {e}"))?;
        Ok(status.code().unwrap_or(1))
    })();
    match result {
        Ok(code) => code,
        Err(msg) => {
            eprintln!("backmux: {msg}");
            1
        }
    }
}

fn stage_local_into_dir(temp_store: &Path, store: &Path, target: &super::ResolvedTarget) {
    link_local_vault(store, temp_store);
    let (_, data_dir) = super::store_dirs(store);
    let id = target.id();
    for ext in [".runs", ".pinot", ".th6", ".th6.closing", ".th6.tail", ".log", ".log.idx"] {
        let src = data_dir.join(format!("{id}{ext}"));
        let dst = temp_store.join(format!("{id}{ext}"));
        if src.exists() && !dst.exists() {
            #[cfg(unix)]
            let _ = std::os::unix::fs::symlink(&src, &dst);
        }
    }
}
