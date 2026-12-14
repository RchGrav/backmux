//! Recognize a Backmux command from a process record. Command arguments
//! after the harness separator never select a broker, host or workspace.
use crate::acp::sock::{connect_unix_socket, validate_broker_id};
use serde_json::Value;
use std::{
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::OnceLock,
};

fn is_backmux(rec: &Value, command: &str) -> bool {
    let base = command.rsplit('/').next().unwrap_or(command);
    if base == "backmux"
        || base.starts_with("backmux-")
        || command == "/proc/self/exe"
        || rec["acp_broker"] == true
    {
        return true;
    }
    // A private or renamed build may run under an arbitrary file name.
    // Never classify an unrelated program just because it takes "interface".
    static IMAGE: OnceLock<Option<(u64, u64)>> = OnceLock::new();
    let image = IMAGE.get_or_init(|| {
        let md = std::env::current_exe().ok()?.metadata().ok()?;
        Some((md.dev(), md.ino()))
    });
    image.is_some_and(|(dev, ino)| {
        rec["exe_dev"].as_u64() == Some(dev) && rec["exe_ino"].as_u64() == Some(ino)
    })
}

pub(crate) fn is_acp_or_interface_record(rec: &Value) -> bool {
    if rec["acp_broker"] == true {
        return true;
    }
    let args = &rec["argv"];
    let terminal = args[1] == "interface" || (args[1] == "acp" && args[2] == "_serve");
    terminal && args[0].as_str().is_some_and(|name| is_backmux(rec, name))
}

/// A broker's record, as `backmux inspect` describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerRecord {
    pub id: String,
    pub harness: String,
    pub host: Option<String>,
    pub cwd: Option<String>,
}

/// The broker details in a record's `argv`, which runs
/// `backmux acp _serve [--agent H] [--host M] ... [-- COMMAND...]`.
pub(crate) fn broker_record(rec: &Value) -> Option<BrokerRecord> {
    let argv = rec["argv"].as_array()?;
    if argv.get(1)? != "acp"
        || argv.get(2)? != "_serve"
        || !is_backmux(rec, argv.first()?.as_str()?)
    {
        return None;
    }
    let rest = argv[3..]
        .iter()
        .map(Value::as_str)
        .collect::<Option<Vec<_>>>()?;
    let value = |flag: &str| {
        let opts_end = rest.iter().position(|a| *a == "--").unwrap_or(rest.len());
        rest[..opts_end]
            .windows(2)
            .find(|w| w[0] == flag)
            .map(|w| w[1].to_string())
    };
    let program = rest
        .iter()
        .position(|a| *a == "--")
        .and_then(|i| rest.get(i + 1))
        .map(|p| p.rsplit('/').next().unwrap_or(p).to_string());
    let cwd = value("--cwd")
        .or_else(|| rec["working"].as_str().map(str::to_string))
        .or_else(|| rec["initial_launch"]["cwd"].as_str().map(str::to_string))
        .or_else(|| rec["observed"]["cwd"].as_str().map(str::to_string));
    Some(BrokerRecord {
        id: rec["id"].as_str()?.to_string(),
        harness: value("--agent")
            .or(program)
            .unwrap_or_else(|| "agent".to_string()),
        host: value("--host"),
        cwd,
    })
}

pub(crate) fn read_broker_record_json(sock: &Path) -> Option<(PathBuf, String, serde_json::Value)> {
    let name = sock.file_name()?.to_str()?;
    let id = name.strip_suffix(".acp.sock")?;
    validate_broker_id(id).ok()?;
    let store = sock.parent()?.parent()?;
    for cand in [
        store.join(format!("{id}.json")),
        store.join("runs").join(format!("{id}.json")),
    ] {
        if !cand.symlink_metadata().is_ok_and(|m| m.is_file()) {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&cand) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                if v["id"].as_str().is_some_and(|record| record != id) {
                    continue;
                }
                return Some((store.to_path_buf(), id.to_string(), v));
            }
        }
    }
    None
}

/// The IDs of the brokers whose socket in `<store>/console` accepts a
/// connection, sorted. A connection that sends nothing changes nothing.
pub fn running_brokers(store: &Path) -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(store.join("console")) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = dir
        .flatten()
        .filter_map(|e| {
            e.file_name()
                .to_str()?
                .strip_suffix(".acp.sock")
                .map(str::to_string)
        })
        .filter(|id| validate_broker_id(id).is_ok())
        .filter(|id| {
            connect_unix_socket(&store.join("console").join(format!("{id}.acp.sock"))).is_ok()
        })
        .collect();
    ids.sort();
    ids
}

/// Check live socket IDs against their records without launching one
/// inspect process per broker. Explicit /agent <id> can cross folders.
pub fn live_brokers(store: &Path, cwd: &Path) -> Result<Vec<BrokerRecord>, String> {
    let folder = cwd.canonicalize().unwrap_or_else(|_| cwd.to_owned());
    Ok(live_brokers_from(&running_brokers(store), |id| {
        let socket = store.join("console").join(format!("{id}.acp.sock"));
        let (_, _, rec) = read_broker_record_json(&socket)
            .ok_or_else(|| "The broker record is unavailable.".to_owned())?;
        broker_record(&rec)
            .filter(|r| {
                r.id == id
                    && r.cwd
                        .as_ref()
                        .is_some_and(|dir| std::fs::canonicalize(dir).is_ok_and(|p| p == folder))
            })
            .ok_or_else(|| "No matching broker in this folder.".into())
    }))
}

fn live_brokers_from<F>(ids: &[String], mut inspect: F) -> Vec<BrokerRecord>
where
    F: FnMut(&str) -> Result<BrokerRecord, String>,
{
    ids.iter().filter_map(|id| inspect(id).ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn private_executable_names_use_the_image_identity() {
        let md = std::env::current_exe().unwrap().metadata().unwrap();
        let mut rec = json!({"id":"b7b2d1c5d98f","argv":["/tmp/private","interface"],
            "exe_dev":md.dev(),"exe_ino":md.ino()});
        assert!(is_acp_or_interface_record(&rec));
        rec["exe_ino"] = Value::Null;
        assert!(!is_acp_or_interface_record(&rec));
        rec["argv"] = json!(["/bin/echo", "words", "acp", "_serve", "--cwd", "/other"]);
        assert!(broker_record(&rec).is_none());
        rec["argv"] = json!([
            "/opt/backmux-compact",
            "acp",
            "_serve",
            "--agent",
            "demo",
            "--",
            "fake",
            "--cwd",
            "/other"
        ]);
        assert!(is_acp_or_interface_record(&rec));
        let broker = broker_record(&rec).unwrap();
        assert_eq!(broker.harness, "demo");
        assert!(broker.cwd.is_none());
    }
    #[test]
    fn live_brokers_drops_vanished_and_keeps_running() {
        let ids = vec!["gone1".into(), "live1".into(), "stopped2".into()];
        let live = live_brokers_from(&ids, |id| match id {
            "live1" => Ok(BrokerRecord {
                id: "live1".into(),
                harness: "fake".into(),
                host: None,
                cwd: Some("/tmp".into()),
            }),
            "stopped2" => Err("Agent stopped2 is not running.".into()),
            _ => Err(format!(
                "No harness or agent is named {id}: no process matches '{id}'"
            )),
        });
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].id, "live1");

        // When every candidate has vanished, live_brokers_from yields empty so
        // bare `/agent` falls through to the picker instead of printing an error.
        let none = live_brokers_from(&["gone1".into()], |_| Err("no process matches".into()));
        assert!(none.is_empty());
    }
}
