//! Paired desktop relays are retained Backmux services. Readiness identifies a
//! specific managed execution; it never supplies process-lifetime authority.
use super::acme::write_atomic_private;
use crate::{
    api::{
        launch::{LaunchMode, LaunchPlan},
        Config, ExecutionRef, Host, LaunchSetting, ProcessObservation, ProcessState, RecordEdit,
        Reply,
    },
    events::{DirWatcher, Notification},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    net::SocketAddr,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Deserialize, Serialize)]
struct RelayReady {
    ok: bool,
    device_id: String,
    local_relay_url: String,
    execution: ExecutionRef,
}

fn diagnostic(reply: Reply) -> String {
    reply.body["error"]["message"]
        .as_str()
        .unwrap_or("The process manager could not complete the pairing relay operation.")
        .trim()
        .into()
}

fn host(store: &Path) -> Result<Host, String> {
    Host::open(Config {
        store_dir: store.into(),
        verbs: ["manager", "run", "server", "set", "start"]
            .map(String::from)
            .into(),
        ..Default::default()
    })
    .map_err(|e| e.to_string())
}

fn observe(host: &mut Host, target: &str) -> Result<Option<ProcessObservation>, String> {
    match host.observe_process(target) {
        Ok(record) => Ok(Some(record)),
        Err(reply) if reply.body["error"]["code"] == "not_found" => Ok(None),
        Err(reply) => Err(diagnostic(reply)),
    }
}

fn service_name(device: &str) -> Result<String, String> {
    if device.is_empty()
        || device.len() > 128
        || !device
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
    {
        return Err("Invalid paired device identifier.".into());
    }
    Ok(format!("backmux-pair-{device}"))
}

fn managed_ready_path(argv: &[Value], device: &str, web: &Path) -> Option<PathBuf> {
    let [exe, command, pair, reconnect, id, no_open, managed, listen, addr, ready, path] = argv
    else {
        return None;
    };
    let address = addr.as_str()?.parse::<SocketAddr>().ok()?;
    let path = PathBuf::from(path.as_str()?);
    (exe.as_str().is_some_and(|s| !s.is_empty())
        && command == "web"
        && pair == "pair"
        && reconnect == "--reconnect"
        && id == device
        && no_open == "--no-open"
        && managed == "--managed-relay"
        && listen == "--listen"
        && address.ip().is_loopback()
        && ready == "--ready-file"
        && path.parent() == Some(web)
        && path.file_name()?.to_str()?.starts_with("pair-relay-"))
    .then_some(path)
}

fn ready_url(
    ready: &RelayReady,
    execution: &ExecutionRef,
    device: &str,
    requested: SocketAddr,
) -> Option<String> {
    let bound: SocketAddr = ready
        .local_relay_url
        .strip_prefix("http://")?
        .parse()
        .ok()?;
    (ready.ok
        && ready.execution == *execution
        && ready.device_id == device
        && bound.ip().is_loopback()
        && bound.ip() == requested.ip()
        && bound.port() != 0
        && (requested.port() == 0 || requested.port() == bound.port()))
    .then(|| ready.local_relay_url.clone())
}

/// Call on a blocking worker when invoked from an async command. Credentials
/// remain in the paired-host store; argv contains only the association ID.
pub(super) fn launch_relay(
    store: &Path,
    device: &str,
    listen: SocketAddr,
) -> Result<(String, String), String> {
    if !listen.ip().is_loopback() {
        return Err("Pairing relays must listen on a loopback address.".into());
    }
    let name = service_name(device)?;
    let web = store.join("web");
    fs::create_dir_all(&web).map_err(|e| format!("Cannot create relay directory: {e}"))?;
    fs::set_permissions(&web, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    let store = fs::canonicalize(store).map_err(|e| e.to_string())?;
    let web = store.join("web");
    let mut watcher = DirWatcher::new();
    // Arm both atomic readiness publication and exit-record changes first.
    if watcher
        .sync_dirs(&[store.clone(), web.clone()].into())
        .len()
        != 2
    {
        return Err("Cannot watch pairing relay readiness.".into());
    }
    let ready = Notification::new().map_err(|e| e.to_string())?;
    let mut host = host(&store)?;
    let nonce = crate::api::ExecutionId::generate().map_err(|e| e.to_string())?;
    let mut ready_path = web.join(format!("pair-relay-{}.json", nonce.id()));
    let exe = fs::canonicalize(crate::executable::resolve_installed_self_exe()?)
        .map_err(|e| format!("Cannot resolve the Backmux executable: {e}"))?;
    let exe = exe.to_str().ok_or("Invalid Backmux executable path.")?;
    let argv: Vec<String> = vec![
        exe.into(),
        "web".into(),
        "pair".into(),
        "--reconnect".into(),
        device.into(),
        "--no-open".into(),
        "--managed-relay".into(),
        "--listen".into(),
        listen.to_string(),
        "--ready-file".into(),
        ready_path
            .to_str()
            .ok_or("Invalid relay readiness path.")?
            .into(),
    ];
    let execution = if let Some(record) = observe(&mut host, &name)? {
        let target = record.id.id();
        let info = host
            .call("process.inspect", json!({"target":target}), None)
            .map_err(|e| e.to_string())?;
        let saved = &info.body["data"]["record"];
        let arguments = if record.state == ProcessState::Running {
            &saved["observed"]["argv"]
        } else {
            &saved["argv"]
        };
        let conflict =
            || format!("Another program uses {name}; rename it before opening the paired host.");
        let existing_ready = arguments
            .as_array()
            .and_then(|args| managed_ready_path(args, device, &web))
            .ok_or_else(conflict)?;
        if record.kind != "Service" || !record.records_exit {
            return Err(conflict());
        }
        if record.state == ProcessState::Running {
            let prior: SocketAddr = arguments[8]
                .as_str()
                .unwrap_or_default()
                .parse()
                .map_err(|_| "Invalid managed relay listener.")?;
            // An ephemeral launch keeps port 0 in argv. Its published bound
            // endpoint below is authoritative when reopening a specific port.
            if prior.ip() != listen.ip() {
                return Err(format!("Relay {} is already running with another listener. Stop it with backmux stop {target} before changing the address.", record.id.id()));
            }
            ready_path = existing_ready;
            record
                .execution
                .ok_or("Missing relay execution identity.")?
        } else {
            host.edit_process(
                RecordEdit::Setting(LaunchSetting::Set {
                    key: "program",
                    value: exe,
                }),
                target,
            )
            .map_err(diagnostic)?;
            host.edit_process(
                RecordEdit::Setting(LaunchSetting::Arguments(&argv[1..])),
                target,
            )
            .map_err(diagnostic)?;
            host.start(target)
                .map_err(diagnostic)?
                .execution
                .ok_or("Missing relay execution identity.")?
        }
    } else {
        let mut plan = LaunchPlan::new(LaunchMode::Service, argv);
        plan.name = Some(name);
        plan.track_exit = true;
        host.launch(plan).map_err(diagnostic)?.execution
    };
    let id = execution.process.id();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        watcher.drain();
        let record = observe(&mut host, id)?
            .filter(|r| r.execution.as_ref() == Some(&execution))
            .ok_or("The pairing relay was replaced during startup.")?;
        if record.state != ProcessState::Running {
            return Err(format!(
                "Pairing relay exited during startup. Run backmux logs {id} for details."
            ));
        }
        if let Some(status) = fs::read(&ready_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<RelayReady>(&bytes).ok())
        {
            if let Some(url) = ready_url(&status, &execution, device, listen) {
                return Ok((url, id.into()));
            }
            if let Some(url) =
                ready_url(&status, &execution, device, SocketAddr::new(listen.ip(), 0))
            {
                return Err(format!("Relay {id} is already listening at {url}. Stop it with backmux stop {id} before changing the port."));
            }
        }
        if Instant::now() >= deadline {
            return Err(format!("Pairing relay is still starting. Run backmux logs {id} for details; stop it with backmux stop {id}."));
        }
        ready
            .wait_with(Some(&watcher), Some(deadline))
            .map_err(|e| e.to_string())?;
    }
}

/// Publish only after binding the relay. Resolve the inherited process ID
/// through the manager and require this process's current tracked execution.
pub(super) fn publish_ready(
    store: &Path,
    path: &Path,
    device: &str,
    local_url: &str,
) -> Result<(), String> {
    let store = fs::canonicalize(store).map_err(|e| e.to_string())?;
    let mut host = host(&store)?;
    let id = std::env::var("BACKMUX_ID").map_err(|_| "Start the relay with backmux web pair.")?;
    let mut watcher = DirWatcher::new();
    if watcher.sync_dirs(&[store.clone()].into()).is_empty() {
        return Err("Cannot watch the managed relay record.".into());
    }
    let ready = Notification::new().map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        watcher.drain();
        if let Some(record) = observe(&mut host, &id)?.filter(|r| {
            r.kind == "Service"
                && r.records_exit
                && r.state == ProcessState::Running
                && r.pid == Some(std::process::id() as i32)
        }) {
            let status = RelayReady {
                ok: true,
                device_id: device.into(),
                local_relay_url: local_url.into(),
                execution: record
                    .execution
                    .ok_or("Missing relay execution identity.")?,
            };
            return write_atomic_private(
                path,
                &serde_json::to_vec(&status).map_err(|e| e.to_string())?,
            );
        }
        if Instant::now() >= deadline {
            return Err("Cannot identify this pairing relay in the process manager.".into());
        }
        ready
            .wait_with(Some(&watcher), Some(deadline))
            .map_err(|e| e.to_string())?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn execution() -> ExecutionRef {
        serde_json::from_value(json!({
            "store": "0123456789abcdef", "process": "0123456789ab",
            "id": "0123456789abcdef0123456789abcdef"
        }))
        .unwrap()
    }

    #[test]
    fn ready_status_requires_exact_execution_and_loopback_listener() {
        let execution = execution();
        let mut ready = RelayReady {
            ok: true,
            device_id: "dev_123".into(),
            local_relay_url: "http://127.0.0.1:10001".into(),
            execution: execution.clone(),
        };
        let requested = "127.0.0.1:0".parse().unwrap();
        assert!(ready_url(&ready, &execution, "dev_123", requested).is_some());
        assert!(ready_url(&ready, &execution, "dev_other", requested).is_none());
        assert!(ready_url(
            &ready,
            &execution,
            "dev_123",
            "127.0.0.1:10002".parse().unwrap()
        )
        .is_none());
        ready.local_relay_url = "http://192.168.1.2:10001".into();
        assert!(ready_url(&ready, &execution, "dev_123", requested).is_none());
        ready.local_relay_url = "http://127.0.0.1:10001".into();
        ready.execution.id = crate::api::ExecutionId::generate().unwrap();
        assert!(ready_url(&ready, &execution, "dev_123", requested).is_none());
    }

    #[test]
    fn managed_record_match_rejects_other_program_arguments_and_paths() {
        let web = Path::new("/store/web");
        let mut argv = json!([
            "/bin/backmux",
            "web",
            "pair",
            "--reconnect",
            "dev_123",
            "--no-open",
            "--managed-relay",
            "--listen",
            "127.0.0.1:0",
            "--ready-file",
            "/store/web/pair-relay-123.json"
        ])
        .as_array()
        .unwrap()
        .clone();
        assert!(managed_ready_path(&argv, "dev_123", web).is_some());
        assert!(managed_ready_path(&argv, "dev_other", web).is_none());
        argv[10] = json!("/other/pair-relay-123.json");
        assert!(managed_ready_path(&argv, "dev_123", web).is_none());
        assert!(service_name("../../unsafe").is_err());
        assert!(service_name("dev_123").is_ok());
    }

    #[test]
    fn ephemeral_relay_can_be_reopened_at_its_actual_published_port() {
        let execution = execution();
        let ready = RelayReady {
            ok: true,
            device_id: "dev_123".into(),
            local_relay_url: "http://127.0.0.1:10345".into(),
            execution: execution.clone(),
        };
        for requested in ["127.0.0.1:0", "127.0.0.1:10345"] {
            assert_eq!(
                ready_url(&ready, &execution, "dev_123", requested.parse().unwrap()),
                Some("http://127.0.0.1:10345".into())
            );
        }
        assert!(ready_url(
            &ready,
            &execution,
            "dev_123",
            "127.0.0.1:10346".parse().unwrap()
        )
        .is_none());
    }
}
