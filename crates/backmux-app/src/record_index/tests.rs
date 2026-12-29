use super::actor::RecordIndexActor;
use super::model::{diff_stamps, FileStamp, PK_ENDED};
use super::parse::{
    format_command_text, format_remote_state, parse_config_settings, parse_history_json,
    parse_layout_came_from, parse_record_json, parse_said_line,
};
use super::scan::StorePaths;
use backmux::th::calls::Calls;
use backmux::th::io::FileStorage;
use backmux::th::lifetimes::Runs;
use std::collections::BTreeMap;
use std::fs;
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

fn write_runs_file(path: &std::path::Path, runs: usize) {
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .expect("create .runs");
    let mut w = Runs::open(FileStorage::new(f)).expect("init runs writer");
    for i in 0..runs {
        let ts = 1_000_000_000u64 * (i as u64 + 1);
        w.begin_run(ts, 1, b"xterm").expect("open run");
        w.end_run(ts + 500_000_000, 1, 0).expect("close run");
    }
    w.commit().expect("commit runs");
}

#[test]
fn pure_core_diff_stamps_detects_add_modify_remove() {
    let mut prev = BTreeMap::new();
    prev.insert("a.json".to_string(), FileStamp { size: 10, ..Default::default() });
    prev.insert("b.json".to_string(), FileStamp { size: 20, ..Default::default() });

    let mut next = BTreeMap::new();
    next.insert("a.json".to_string(), FileStamp { size: 10, ..Default::default() });
    next.insert("b.json".to_string(), FileStamp { size: 25, ..Default::default() });
    next.insert("c.json".to_string(), FileStamp { size: 30, ..Default::default() });

    let d = diff_stamps(&prev, &next);
    assert_eq!(d.added, vec!["c.json"]);
    assert_eq!(d.modified, vec!["b.json"]);
    assert!(d.removed.is_empty());

    next.remove("a.json");
    let d2 = diff_stamps(&prev, &next);
    assert_eq!(d2.removed, vec!["a.json"]);
}

#[test]
fn pure_core_parsers_match_store_formats() {
    let json = r#"{
        "version": 1,
        "id": "012345abcdef",
        "name": "agent-1",
        "pid": 999999,
        "saved": true,
        "state": "exited",
        "exit_code": 0,
        "created_unix_ns": 1700000000000000000,
        "working": "/tmp/proj",
        "argv": ["/bin/sh", "-c", "echo hi world"],
        "mode": {"tty": true, "shell": false}
    }"#;
    let rec =
        parse_record_json("012345abcdef", json, Some("boot-1"), None).expect("parse record");
    assert_eq!(rec.name, "agent-1");
    assert!(rec.saved);
    assert!(!rec.keep_running);
    assert_eq!(rec.detail.program, "/bin/sh");
    assert_eq!(rec.detail.args, "-c 'echo hi world'");
    assert_eq!(rec.detail.working, "/tmp/proj");
    assert_eq!(rec.command, "sh -c 'echo hi world'");

    let hist = parse_history_json(
        r#"{"name":"old","created_ns":42,"log_protected":true,"recording_protected":false}"#,
    )
    .expect("parse history");
    assert!(hist.log_protected && !hist.recording_protected && hist.created_ns == 42);

    let cfg = parse_config_settings(
        "# comment\nremote.pi ssh pi\nlink.pi on\ncolor.pi 3\nlayout-default-2 work\n",
    );
    assert_eq!(cfg.remotes.len(), 1);
    assert_eq!(cfg.remotes[0].name, "pi");
    assert_eq!(cfg.remotes[0].command, "ssh pi");
    assert!(cfg.remotes[0].linked);
    assert_eq!(cfg.remotes[0].color, 3);
    assert_eq!(cfg.autoload[1], "work");

    assert_eq!(
        parse_layout_came_from("pane 1A foo\nfrom 1A pi shell\nfrom 1B box db\n"),
        "shell@pi, db@box"
    );
    assert_eq!(format_remote_state(true, false, "linked"), "Remote");
    assert_eq!(format_remote_state(true, true, "linked"), "Linked");
    assert_eq!(
        format_remote_state(true, true, "needs sign-in: expired"),
        "Sign-in"
    );
    assert_eq!(parse_said_line("line1\nbackmux: Connected ok\n"), "Connected ok");
    assert_eq!(
        format_command_text(&["-bash".into(), "--norc".into()]),
        "bash --norc"
    );
}

#[test]
fn dirwatcher_wakeup_incremental_updates_and_clean_shutdown() {
    let tmp = std::env::temp_dir().join(format!(
        "backmux-recidx-test-{}-{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    let _ = fs::remove_dir_all(&tmp);
    let store = tmp.join("store");
    let home = tmp.join("home");
    let cfg_dir = home.join(".config/backmux");
    let layouts_dir = cfg_dir.join("layouts");
    let links_dir = store.join("links");
    let console_dir = store.join("console");
    for d in [&store, &layouts_dir, &links_dir, &console_dir] {
        fs::create_dir_all(d).expect("mkdir");
    }

    // Create a recording with a valid .runs (3 runs) and a corrupt/unreadable .pinot
    // to prove RecordIndexActor NEVER opens/decompresses .pinot chunks for run_count.
    let id1 = "012345abcdef";
    write_runs_file(&store.join(format!("{id1}.runs")), 3);
    let pinot_dir = store.join(format!("{id1}.pinot/0000000000000001"));
    fs::create_dir_all(&pinot_dir).expect("mkdir pinot");
    fs::write(pinot_dir.join("1_deadbeef"), vec![0xFFu8; 64 * 1024]).expect("write chunk");
    fs::write(
        store.join(format!("{id1}.json")),
        format!(
            r#"{{"version":1,"id":"{id1}","name":"sess1","pid":999999,"state":"exited","exit_code":0,"created_unix_ns":1000,"argv":["echo","hi"]}}"#
        ),
    )
    .expect("write rec1");

    let paths = StorePaths {
        store_base: store.clone(),
        record_dir: store.clone(),
        log_dir: store.clone(),
        console_dir,
        links_dir: links_dir.clone(),
        home_dir: Some(home),
        boot_id: Some("boot-test".into()),
        self_id: None,
        pid_ns: 0,
    };

    let actor = RecordIndexActor::spawn(paths).expect("spawn actor");
    // Initial scan wakes the compositor via the wake pipe (zero polling).
    assert!(wait_readable(actor.wake_fd(), 3000), "initial wake pipe fired");
    actor.drain_wake();
    let snap1 = actor.snapshot();
    assert_eq!(snap1.generation, 1);
    assert_eq!(snap1.n_ended, 1);
    assert_eq!(snap1.records.len(), 1);
    assert_eq!(snap1.records[0].id, id1);
    assert!(snap1.records[0].runs_known);
    assert_eq!(snap1.records[0].run_count, 3);
    assert_eq!(snap1.records[0].kind, PK_ENDED);
    assert!(snap1.recording_bytes > 0);

    // Mutate store, layouts, and remotes: DirWatcher must wake the pipe automatically.
    let id2 = "abcdef012345";
    fs::write(
        store.join(format!("{id2}.json")),
        format!(
            r#"{{"version":1,"id":"{id2}","name":"sess2","pid":999998,"state":"exited","exit_code":0,"created_unix_ns":2000,"argv":["ls"]}}"#
        ),
    )
    .expect("write rec2");
    fs::write(layouts_dir.join("dev"), "pane 1A sh\nfrom 1A box web\n").expect("write layout");
    fs::write(cfg_dir.join("config"), "remote.box ssh box\nlink.box on\nlayout-default-1 dev\n")
        .expect("write config");
    fs::write(links_dir.join("box.status"), "linked\n").expect("write status");
    fs::write(links_dir.join("box.said"), "backmux: Ready\n").expect("write said");

    // Wait for event-driven wakeup (drain coalesced notifications until expected state arrives).
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut snap2 = actor.snapshot();
    while Instant::now() < deadline {
        if snap2.records.len() == 2
            && snap2.layouts.len() == 1
            && snap2.remotes.len() == 1
            && snap2.remotes[0].state == "Linked"
            && snap2.remotes[0].said == "Ready"
        {
            break;
        }
        let rem = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .max(1) as i32;
        if wait_readable(actor.wake_fd(), rem) {
            actor.drain_wake();
            snap2 = actor.snapshot();
        }
    }
    assert!(snap2.generation > snap1.generation);
    assert_eq!(snap2.records.len(), 2);
    assert_eq!(snap2.records[0].id, id2);
    assert_eq!(snap2.layouts.len(), 1);
    assert_eq!(snap2.layouts[0].name, "dev");
    assert_eq!(snap2.layouts[0].autoload_zone, 1);
    assert_eq!(snap2.layouts[0].came_from, "web@box");
    assert_eq!(snap2.remotes.len(), 1);
    assert_eq!(snap2.remotes[0].state, "Linked");
    assert_eq!(snap2.remotes[0].said, "Ready");

    // Clean shutdown on Drop must join the actor thread promptly.
    let drop_start = Instant::now();
    drop(actor);
    assert!(
        drop_start.elapsed() < Duration::from_secs(2),
        "actor shutdown hung"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn sixty_sessions_with_large_pinot_zero_decompression_and_incremental_cache() {
    let tmp = std::env::temp_dir().join(format!(
        "backmux-recidx-60-{}-{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    let _ = fs::remove_dir_all(&tmp);
    let store = tmp.join("store");
    let console = store.join("console");
    fs::create_dir_all(&console).expect("mkdir");

    for i in 0..60u32 {
        let id = format!("{i:012x}");
        let runs = (i % 4) as usize + 1;
        write_runs_file(&store.join(format!("{id}.runs")), runs);
        if i < 3 {
            // Multi-MiB corrupt/random .pinot payload: opening or Zstd-decompressing it would
            // fail or stall; RecordIndexActor must only stat blocks and read .runs.
            let ldir = store.join(format!("{id}.pinot/0000000000000001"));
            fs::create_dir_all(&ldir).expect("mkdir pinot");
            fs::write(ldir.join("1_abcdef01"), vec![0xA5u8; 2 * 1024 * 1024])
                .expect("write large chunk");
        }
        fs::write(
            store.join(format!("{id}.json")),
            format!(
                r#"{{"version":1,"id":"{id}","name":"sess{i:02}","pid":999999,"state":"exited","exit_code":0,"created_unix_ns":{},"argv":["sh","-c","echo {i}"]}}"#,
                1_000_000 + i as i64
            ),
        )
        .expect("write json");
    }

    let paths = StorePaths {
        store_base: store.clone(),
        record_dir: store.clone(),
        log_dir: store.clone(),
        console_dir: console,
        links_dir: store.join("links"),
        home_dir: None,
        boot_id: Some("boot-60".into()),
        self_id: None,
        pid_ns: 0,
    };

    let actor = RecordIndexActor::spawn(paths).expect("spawn");
    assert!(wait_readable(actor.wake_fd(), 5000));
    actor.drain_wake();
    let snap = actor.snapshot();
    assert_eq!(snap.records.len(), 60);
    assert_eq!(snap.n_ended, 60);
    assert!(snap.recording_bytes >= 6 * 1024 * 1024);

    // Every session carries exact run_count without touching .pinot contents.
    for rec in &snap.records {
        let i = u32::from_str_radix(&rec.id, 16).expect("hex id");
        assert!(rec.runs_known);
        assert_eq!(rec.run_count, (i % 4) as u64 + 1);
    }

    // Incremental sync with no changes touches zero files and completes rapidly.
    let t0 = Instant::now();
    let snap2 = actor.sync_now();
    assert_eq!(snap2.records.len(), 60);
    assert!(
        t0.elapsed() < Duration::from_millis(200),
        "incremental sync took {:?}",
        t0.elapsed()
    );

    drop(actor);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn ffi_lifecycle_exposes_stats_records_layouts_remotes_and_closes_cleanly() {
    use super::*;
    use std::ffi::{CStr, CString};

    let tmp = std::env::temp_dir().join(format!(
        "backmux-recidx-ffi-{}-{}",
        std::process::id(),
        Instant::now().elapsed().as_nanos()
    ));
    let _ = fs::remove_dir_all(&tmp);
    let store = tmp.join("store");
    let home = tmp.join("home");
    let cfg_dir = home.join(".config/backmux");
    let layouts_dir = cfg_dir.join("layouts");
    let links_dir = store.join("links");
    let console_dir = store.join("console");
    for d in [&store, &layouts_dir, &links_dir, &console_dir] {
        fs::create_dir_all(d).expect("mkdir");
    }

    let id = "112233445566";
    write_runs_file(&store.join(format!("{id}.runs")), 2);
    fs::write(
        store.join(format!("{id}.json")),
        format!(
            r#"{{"version":1,"id":"{id}","name":"alpha","pid":999999,"state":"exited","exit_code":0,"created_unix_ns":500,"argv":["echo","ok"]}}"#
        ),
    )
    .expect("write rec");
    fs::write(layouts_dir.join("main"), "pane 1A sh\nfrom 1A srv app\n").expect("write lay");
    fs::write(
        cfg_dir.join("config"),
        "remote.srv ssh srv\nlink.srv on\ncolor.srv 5\nlayout-default-3 main\n",
    )
    .expect("write cfg");
    fs::write(links_dir.join("srv.status"), "linked\n").expect("write status");
    fs::write(links_dir.join("srv.said"), "backmux: Ok\n").expect("write said");

    let c_store = CString::new(store.to_str().unwrap()).unwrap();
    let c_console = CString::new(console_dir.to_str().unwrap()).unwrap();
    let c_home = CString::new(home.to_str().unwrap()).unwrap();
    let c_boot = CString::new("boot-ffi").unwrap();
    let c_main = CString::new("main").unwrap();
    let c_srv = CString::new("srv").unwrap();

    unsafe {
        let idx = bm_record_index_open(
            c_store.as_ptr(),
            c_store.as_ptr(),
            c_store.as_ptr(),
            c_console.as_ptr(),
            c_home.as_ptr(),
            c_boot.as_ptr(),
            std::ptr::null(),
            0,
        );
        assert!(!idx.is_null());
        assert!(bm_record_index_fd(idx) >= 0);
        assert!(bm_record_index_sync_now(idx));

        let mut st = std::mem::zeroed::<BmRecordStats>();
        assert!(bm_record_index_stats(idx, &mut st));
        assert_eq!(st.n_ended, 1);
        assert_eq!(bm_record_index_record_count(idx), 1);

        let mut row = std::mem::zeroed::<BmRecordRow>();
        assert!(bm_record_index_record_at(idx, 0, &mut row));
        assert_eq!(CStr::from_ptr(row.id).to_str().unwrap(), id);
        assert!(row.runs_known && row.run_count == 2);

        assert_eq!(bm_record_index_layout_count(idx), 1);
        assert_eq!(
            CStr::from_ptr(bm_record_index_autoload(idx, 3)).to_str().unwrap(),
            "main"
        );
        assert_eq!(
            CStr::from_ptr(bm_record_index_layout_from(idx, c_main.as_ptr()))
                .to_str()
                .unwrap(),
            "app@srv"
        );

        let mut rem = std::mem::zeroed::<BmRemoteRow>();
        assert!(bm_record_index_remote_find(idx, c_srv.as_ptr(), &mut rem));
        assert_eq!(CStr::from_ptr(rem.state).to_str().unwrap(), "Linked");
        assert_eq!(CStr::from_ptr(rem.said).to_str().unwrap(), "Ok");
        assert_eq!(rem.color, 5);

        bm_record_index_close(idx);
    }

    let _ = fs::remove_dir_all(&tmp);
}
