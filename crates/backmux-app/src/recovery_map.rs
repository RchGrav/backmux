//! Ephemeral `crash_map.json` persistence, slot addressing, and Lost record helpers.
use libc::c_char;
use libc::O_NOFOLLOW;
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CrashSlot {
    pub id: String,
    pub name: String,
    pub zone: u8,
    pub window: u8,
    pub subquad: u8,
    pub wide: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CrashMapFile {
    pub boot_id: String,
    pub slots: Vec<CrashSlot>,
    pub prior_boot_id: String,
    pub prior_slots: Vec<CrashSlot>,
    pub dismissed_boot_id: String,
}

pub(crate) fn slot_from_zws(zone: u8, window: u8, subquad: u8) -> i16 {
    if zone >= 9 || window >= 9 || subquad >= 4 {
        return -1;
    }
    let y = (zone / 3) * 6 + (window / 3) * 2 + (subquad / 2);
    let x = (zone % 3) * 6 + (window % 3) * 2 + (subquad % 2);
    i16::from(y) * 18 + i16::from(x)
}

pub(crate) fn format_slot_label(zone: u8, window: u8, subquad: u8) -> String {
    if zone >= 9 || window >= 9 || subquad >= 4 {
        return "--".to_owned();
    }
    let letter = b"ABCD"[subquad as usize] as char;
    if zone == 0 {
        format!("{}{letter}", window + 1)
    } else {
        format!("Z{}:{}{letter}", zone + 1, window + 1)
    }
}

pub(crate) fn cbuf_to_string(buf: &[c_char]) -> String {
    let bytes: Vec<u8> = buf.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

pub(crate) fn copy_cstr(dst: &mut [c_char], src: &str) {
    dst.fill(0);
    let max = dst.len().saturating_sub(1);
    let b = src.as_bytes();
    let mut n = b.len().min(max);
    while n > 0 && !src.is_char_boundary(n) {
        n -= 1;
    }
    for (i, &byte) in b[..n].iter().enumerate() {
        dst[i] = byte as c_char;
    }
}

fn parse_slot_vec(v: Option<&Value>) -> Vec<CrashSlot> {
    let Some(arr) = v.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(id) = entry.get("id").and_then(Value::as_str) else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        out.push(CrashSlot {
            id: id.to_owned(),
            name: entry.get("name").and_then(Value::as_str).unwrap_or("").to_owned(),
            zone: entry.get("zone").and_then(Value::as_u64).unwrap_or(0) as u8,
            window: entry.get("window").and_then(Value::as_u64).unwrap_or(0) as u8,
            subquad: entry.get("subquad").and_then(Value::as_u64).unwrap_or(0) as u8,
            wide: entry.get("wide").and_then(Value::as_bool).unwrap_or(false),
        });
    }
    out
}

pub(crate) fn slots_to_json(slots: &[CrashSlot]) -> Value {
    Value::Array(
        slots
            .iter()
            .map(|s| {
                json!({
                    "id": s.id,
                    "name": s.name,
                    "zone": s.zone,
                    "window": s.window,
                    "subquad": s.subquad,
                    "wide": s.wide,
                })
            })
            .collect(),
    )
}

pub(crate) fn load_crash_map(path: &Path) -> CrashMapFile {
    let Ok(raw) = fs::read_to_string(path) else {
        return CrashMapFile::default();
    };
    let Ok(v) = serde_json::from_str::<Value>(&raw) else {
        return CrashMapFile::default();
    };
    CrashMapFile {
        boot_id: v.get("boot_id").and_then(Value::as_str).unwrap_or("").to_owned(),
        slots: parse_slot_vec(v.get("slots")),
        prior_boot_id: v.get("prior_boot_id").and_then(Value::as_str).unwrap_or("").to_owned(),
        prior_slots: parse_slot_vec(v.get("prior_slots")),
        dismissed_boot_id: v.get("dismissed_boot_id").and_then(Value::as_str).unwrap_or("").to_owned(),
    }
}

pub(crate) fn encode_crash_map(map: &CrashMapFile) -> String {
    json!({
        "boot_id": map.boot_id,
        "slots": slots_to_json(&map.slots),
        "prior_boot_id": map.prior_boot_id,
        "prior_slots": slots_to_json(&map.prior_slots),
        "dismissed_boot_id": map.dismissed_boot_id,
    })
    .to_string()
}

pub(crate) fn atomic_write_0600(path: &Path, payload: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_file_name(format!(".crash_map.json.tmp.{}", std::process::id()));
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(O_NOFOLLOW)
        .open(&tmp)?;
    f.write_all(payload.as_bytes())?;
    f.sync_all()?;
    drop(f);
    fs::rename(&tmp, path)
}

pub(crate) fn format_workload(v: &Value) -> String {
    if let Some(arr) = v.get("argv").and_then(Value::as_array) {
        let joined: Vec<&str> = arr.iter().filter_map(Value::as_str).collect();
        if !joined.is_empty() {
            return joined.join(" ");
        }
    }
    for key in ["command", "executable", "shell"] {
        if let Some(s) = v.get(key).and_then(Value::as_str) {
            if !s.is_empty() {
                return s.to_owned();
            }
        }
    }
    String::new()
}

pub(crate) fn record_is_lost(v: &Value, current_boot: &str) -> bool {
    if v.get("host").and_then(Value::as_str).is_some_and(|h| !h.is_empty()) {
        return false;
    }
    let state = v.get("state").and_then(Value::as_str).unwrap_or("");
    if state == "lost" {
        return true;
    }
    if v.get("exit_code").is_some_and(|x| !x.is_null())
        || v.get("term_signal").is_some_and(|x| !x.is_null())
    {
        return false;
    }
    if v.get("launch_error").and_then(Value::as_str).is_some_and(|e| !e.is_empty()) {
        return false;
    }
    if matches!(state, "failed" | "created" | "exited") {
        return false;
    }
    let rec_boot = v.get("boot_id").and_then(Value::as_str).unwrap_or("");
    !rec_boot.is_empty() && !current_boot.is_empty() && rec_boot != current_boot
}
