//! Adversarial & failure-path regression tests for `RecordIndexActor` (#22.1,
//! #22.3, #22.6, #22.11).
use super::actor::RecordIndexActor;
use super::model::{PK_ENDED, PK_SCROLL};
use super::parse::parse_record_json;
use super::scan::StorePaths;
use backmux::agent_registry::{load_manifest_cached_only_with, AgentMatcher};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

fn wait_readable(fd: i32, timeout_ms: i32) -> bool {
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
    rc > 0 && (pfd.revents & libc::POLLIN) != 0
}

fn temp_dir(label: &str) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!(
        "backmux-recidx-adv-{label}-{}-{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).expect("mkdir tmp");
    p
}

#[test]
fn drop_does_not_deadlock_when_command_channel_is_full() {
    let tmp = temp_dir("drop-full");
    let store = tmp.join("store");
    let console = store.join("console");
    fs::create_dir_all(&console).expect("mkdir");

    let paths = StorePaths {
        store_base: store.clone(),
        record_dir: store.clone(),
        log_dir: store.clone(),
        console_dir: console,
        links_dir: store.join("links"),
        home_dir: None,
        boot_id: Some("boot-drop".into()),
        self_id: None,
        pid_ns: 0,
    };

    let actor = RecordIndexActor::spawn(paths).expect("spawn");
    assert!(wait_readable(actor.wake_fd(), 3000));
    actor.drain_wake();

    // Saturate the 16-slot bounded command channel beyond capacity and drop
    // immediately: Drop must wake via AtomicBool + closing cmd_wake_tx and join
    // promptly without deadlocking.
    for _ in 0..64 {
        actor.request_refresh();
    }
    let t0 = Instant::now();
    drop(actor);
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "actor drop deadlocked or stalled: {:?}",
        t0.elapsed()
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn parse_record_json_matches_observed_cwd_zero_created_ns_and_agent_matcher() {
    let reg = load_manifest_cached_only_with(Path::new(""), None);
    let matcher = AgentMatcher::new(&reg, "");
    let json = r#"{
        "version": 1,
        "id": "abcdef012345",
        "name": "agent-obs",
        "pid": 424242,
        "state": "exited",
        "exit_code": 0,
        "start_unix_ns": 1700000000123456789,
        "created_unix_ns": 0,
        "observed": { "cwd": "/tmp/observed-dir", "exe": "/usr/local/bin/claude" },
        "argv": ["claude", "--resume"]
    }"#;
    let rec = parse_record_json("abcdef012345", json, Some("boot-1"), Some(&matcher))
        .expect("parse record");
    assert_eq!(rec.created_ns, 1700000000123456789);
    assert_eq!(rec.detail.working, "/tmp/observed-dir");
    assert!(!rec.detail.agent.is_empty(), "expected harness agent label");
}

#[test]
fn silent_sigkill_process_exit_wakes_actor_without_polling() {
    let tmp = temp_dir("sigkill");
    let store = tmp.join("store");
    let console = store.join("console");
    fs::create_dir_all(&console).expect("mkdir");

    let mut child = Command::new("/bin/sleep")
        .arg("60")
        .spawn()
        .expect("spawn sleep");
    let pid = child.id() as i32;
    let id = "deadbeef1234";
    fs::write(
        store.join(format!("{id}.json")),
        format!(
            r#"{{"version":1,"id":"{id}","name":"sleeper","pid":{pid},"state":"running","boot_id":"boot-live","start_unix_ns":1000,"created_unix_ns":0,"argv":["/bin/sleep","60"]}}"#
        ),
    )
    .expect("write running record");

    let paths = StorePaths {
        store_base: store.clone(),
        record_dir: store.clone(),
        log_dir: store.clone(),
        console_dir: console,
        links_dir: store.join("links"),
        home_dir: None,
        boot_id: Some("boot-live".into()),
        self_id: None,
        pid_ns: 0,
    };

    let actor = RecordIndexActor::spawn(paths).expect("spawn");
    assert!(wait_readable(actor.wake_fd(), 3000));
    actor.drain_wake();
    let snap1 = actor.snapshot();
    assert_eq!(snap1.n_scroll, 1);
    assert_eq!(snap1.n_ended, 0);
    assert_eq!(snap1.records[0].kind, PK_SCROLL);

    // SIGKILL child without touching .json: EVFILT_PROC / pidfd must wake actor!
    child.kill().expect("kill child");
    let _ = child.wait();

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut snap2 = actor.snapshot();
    while Instant::now() < deadline && snap2.records[0].kind != PK_ENDED {
        let rem = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .max(1) as i32;
        if wait_readable(actor.wake_fd(), rem) {
            actor.drain_wake();
            snap2 = actor.snapshot();
        }
    }
    assert_eq!(snap2.records[0].kind, PK_ENDED);
    assert_eq!(snap2.n_scroll, 0);
    assert_eq!(snap2.n_ended, 1);

    drop(actor);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn lazy_dot_config_creation_arms_watchers_and_publishes_layouts_and_remotes() {
    let tmp = temp_dir("lazy-cfg");
    let store = tmp.join("store");
    let console = store.join("console");
    let home = tmp.join("home");
    fs::create_dir_all(&console).expect("mkdir console");
    fs::create_dir_all(&home).expect("mkdir empty home");

    let paths = StorePaths {
        store_base: store.clone(),
        record_dir: store.clone(),
        log_dir: store.clone(),
        console_dir: console,
        links_dir: store.join("links"),
        home_dir: Some(home.clone()),
        boot_id: Some("boot-lazy".into()),
        self_id: None,
        pid_ns: 0,
    };

    let actor = RecordIndexActor::spawn(paths).expect("spawn");
    assert!(wait_readable(actor.wake_fd(), 3000));
    actor.drain_wake();
    assert!(actor.snapshot().layouts.is_empty());
    assert!(actor.snapshot().remotes.is_empty());

    // Create ~/.config/backmux/layouts and config AFTER actor started.
    let cfg_dir = home.join(".config/backmux");
    let layouts_dir = cfg_dir.join("layouts");
    fs::create_dir_all(&layouts_dir).expect("mkdir layouts");
    fs::write(layouts_dir.join("work"), "pane 1A sh\n").expect("write layout");
    fs::write(cfg_dir.join("config"), "remote.lab ssh lab\nlayout-default-1 work\n")
        .expect("write config");

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut snap = actor.snapshot();
    while Instant::now() < deadline && (snap.layouts.is_empty() || snap.remotes.is_empty()) {
        let rem = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .max(1) as i32;
        if wait_readable(actor.wake_fd(), rem) {
            actor.drain_wake();
            snap = actor.snapshot();
        }
    }
    assert_eq!(snap.layouts.len(), 1);
    assert_eq!(snap.layouts[0].name, "work");
    assert_eq!(snap.layouts[0].autoload_zone, 1);
    assert_eq!(snap.remotes.len(), 1);
    assert_eq!(snap.remotes[0].name, "lab");

    drop(actor);
    let _ = fs::remove_dir_all(&tmp);
}
