//! Resolve a Todo activity event or attempt to its matching Format 6 recording
//! at the preceding frame without cross-contaminating simultaneous agents.
use super::*;
use crate::api::recording::{render_target_at, RenderFormat};

#[derive(Clone, Debug, Default)]
struct Candidate {
    event_seq: Option<i64>,
    event_time_ms: Option<i64>,
    run_id: Option<i64>,
    target: Option<String>,
    session_id: Option<String>,
    execution: Option<Value>,
}

fn extract_target(execution: Option<&Value>, session: Option<&str>) -> Option<String> {
    if let Some(exec) = execution {
        for key in ["process", "broker", "target", "id"] {
            if let Some(s) = exec[key].as_str().filter(|s| !s.is_empty()) {
                return Some(s.to_string());
            }
        }
        if let Some(s) = exec.as_str().filter(|s| !s.is_empty()) {
            return Some(s.split(':').next().unwrap_or(s).to_string());
        }
    }
    if let Some(s) = session.filter(|s| !s.is_empty()) {
        if let Some(id) = s.strip_prefix("recording:") {
            return Some(id.split('@').next().unwrap_or(id).to_string());
        }
    }
    None
}

fn load_candidate(j: &Journal, issue_id: i64, x: &Value) -> Result<Candidate> {
    let want_seq = x["event_seq"].as_i64();
    let want_run = x["run"].as_i64();
    let want_time = x["time_ms"].as_i64();

    // Load all runs for this issue ordered newest first.
    type RunRow = (
        i64,
        Option<String>,
        i64,
        Option<i64>,
        Option<String>,
        Option<String>,
    );
    let mut stmt =
        j.db.prepare(
            "SELECT run, task, started_ms, finished_ms, execution, session
             FROM todo_runs WHERE issue=?1 ORDER BY run DESC",
        )
        .map_err(failure)?;
    let runs: Vec<RunRow> = stmt
        .query_map([issue_id], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })
        .map_err(failure)?
        .collect::<rusqlite::Result<_>>()
        .map_err(failure)?;

    // Check task events first when event_seq is supplied or runs exist with linked tasks.
    let mut c = Candidate::default();
    if let Some(seq) = want_seq {
        let found: Option<(i64, String, i64, String)> = j
            .db
            .query_row(
                "SELECT seq, task, time_ms, detail FROM events WHERE seq=?1 AND task IN (SELECT task FROM todo_runs WHERE issue=?2)",
                params![seq,issue_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(failure)?;
        if let Some((ev_seq, task_id, time_ms, detail_str)) = found {
            let detail: Value = serde_json::from_str(&detail_str).unwrap_or_default();
            let linked_run = runs.iter().find(|r| {
                r.1.as_deref() == Some(task_id.as_str())
                    && detail["run"].as_i64().is_none_or(|dr| dr == r.0)
            });
            let exec = detail
                .get("execution")
                .filter(|v| !v.is_null())
                .cloned()
                .or_else(|| {
                    linked_run
                        .and_then(|r| r.4.as_deref())
                        .and_then(|s| serde_json::from_str(s).ok())
                });
            let session = detail["session_id"]
                .as_str()
                .map(str::to_string)
                .or_else(|| linked_run.and_then(|r| r.5.clone()));
            c.event_seq = Some(ev_seq);
            c.event_time_ms = Some(want_time.unwrap_or(time_ms));
            c.run_id = detail["run"].as_i64().or_else(|| linked_run.map(|r| r.0));
            c.target = extract_target(exec.as_ref(), session.as_deref());
            c.session_id = session;
            c.execution = exec;
            return Ok(c);
        }
        // Also allow matching issue_events.seq so callers can pass any timeline event.
        let ie: Option<(i64, i64)> =
            j.db.query_row(
                "SELECT seq, time_ms FROM issue_events WHERE issue=?1 AND seq=?2",
                params![issue_id, seq],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(failure)?;
        if let Some((ev_seq, time_ms)) = ie {
            c.event_seq = Some(ev_seq);
            c.event_time_ms = Some(want_time.unwrap_or(time_ms));
        }
    }

    if want_seq.is_some() && c.event_time_ms.is_none() {
        return Err(invalid("The event does not belong to this ticket."));
    }
    let picked = if let Some(rid) = want_run {
        runs.iter().find(|r| r.0 == rid)
    } else if let Some(tms) = c.event_time_ms.or(want_time) {
        // Pick the run covering tms, otherwise the most recent run that started <= tms.
        runs.iter()
            .find(|r| r.2 <= tms && r.3.is_none_or(|end| tms <= end))
            .or_else(|| runs.iter().find(|r| r.2 <= tms))
            .or_else(|| runs.first())
    } else {
        runs.first()
    };

    if let Some((rid, _task, started_ms, finished_ms, exec_str, session)) = picked {
        let exec: Option<Value> = exec_str
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok());
        c.run_id = Some(*rid);
        c.execution = exec.clone();
        c.session_id = session.clone();
        c.target = extract_target(exec.as_ref(), session.as_deref());
        if c.event_time_ms.is_none() {
            c.event_time_ms = Some(want_time.or(*finished_ms).unwrap_or(*started_ms));
        }
    } else if c.event_time_ms.is_none() {
        c.event_time_ms = want_time;
    }
    Ok(c)
}

fn interval(session: Option<&str>) -> Result<Option<(i64, Option<i64>)>> {
    let Some(raw) = session
        .and_then(|s| s.strip_prefix("recording:"))
        .and_then(|s| s.split_once('@').map(|p| p.1))
    else {
        return Ok(None);
    };
    let parse = |v: &str| v.parse::<i64>().ok().filter(|n| *n >= 0);
    let (start, end) = raw
        .split_once("..")
        .ok_or_else(|| invalid("Invalid recording interval."))?;
    let start = parse(start).ok_or_else(|| invalid("Invalid recording start_ns."))?;
    let end = if end.is_empty() {
        None
    } else {
        Some(parse(end).ok_or_else(|| invalid("Invalid recording end_ns."))?)
    };
    if end.is_some_and(|e| e < start) {
        return Err(invalid("Invalid recording interval order."));
    }
    Ok(Some((start, end)))
}

pub(super) fn resolve(r: &Runner<'_>, j: &Journal, x: &Value) -> Result<Value> {
    let issue_id = x["id"]
        .as_i64()
        .ok_or_else(|| invalid("Specify an issue id."))?;
    let cols = x["cols"].as_u64().unwrap_or(80) as u32;
    let rows = x["rows"].as_u64().unwrap_or(24) as u32;
    let format = x["format"].as_str().unwrap_or("json");
    let mut c = load_candidate(j, issue_id, x)?;
    let binding = c
        .run_id
        .map(|run| super::binding::details(j, run))
        .transpose()?
        .unwrap_or_default();
    // Session events are immutable snapshots and may still carry an open end.
    // The attempt binding owns the finalized interval for every event replay.
    if let (Some(proc_id), Some(start)) =
        (binding["proc_id"].as_str(), binding["start_ns"].as_i64())
    {
        c.target = Some(proc_id.to_owned());
        c.session_id = Some(format!(
            "recording:{proc_id}@{start}..{}",
            binding["end_ns"]
                .as_i64()
                .map(|n| n.to_string())
                .unwrap_or_default()
        ));
    }

    let unavailable = |reason: &str| -> Value {
        json!({
            "available": false,
            "issue_id": issue_id,
            "event_seq": c.event_seq,
            "event_time_ms": c.event_time_ms,
            "todo_run": c.run_id,
            "target": c.target,
            "session_id": c.session_id,
            "reason": reason,
        })
    };

    if let Some(reason) = binding["recording_missing"].as_str() {
        return Ok(unavailable(reason));
    }
    if let Some(host) = binding["host"].as_str().filter(|h| !h.is_empty()) {
        let mut out = unavailable("Remote recording playback requires the recording-owning peer.");
        out["host"] = json!(host);
        return Ok(out);
    }
    let Some(target) = c.target.as_deref() else {
        return Ok(unavailable(
            "No process or recording target is linked to this event.",
        ));
    };
    let Some(event_time_ms) = c.event_time_ms else {
        return Ok(unavailable("No timestamp is recorded for this event."));
    };
    let requested_ns = (event_time_ms.max(0) as u64).saturating_mul(1_000_000);
    let bounds = interval(c.session_id.as_deref())?;
    let event_ns = bounds.map_or(requested_ns, |(start, end)| {
        if x.get("time_ms").is_none() && x.get("event_seq").is_none() {
            end.unwrap_or(start) as u64
        } else {
            requested_ns.clamp(start as u64, end.map(|n| n as u64).unwrap_or(u64::MAX))
        }
    });
    let fmt = match format {
        "json" | "text" => None,
        "ruler" => Some(RenderFormat::Ruler),
        "png" => Some(RenderFormat::Png),
        _ => return Err(invalid("Select JSON, text, ruler or PNG.")),
    };
    match render_target_at(r, target, event_ns, cols, rows, fmt) {
        Ok(res) => {
            let mut out = json!({
                "available": true,
                "issue_id": issue_id,
                "event_seq": c.event_seq,
                "event_time_ms": event_time_ms,
                "frame_time_ms": res.frame_time_ns / 1_000_000,
                "elapsed_ms": res.elapsed_ns / 1_000_000,
                "clamped": res.clamped || requested_ns != event_ns,
                "event_time_ns": event_ns,
                "recording_start_ns": bounds.map(|b|b.0),
                "recording_end_ns": bounds.and_then(|b|b.1),
                "todo_run": c.run_id,
                "target": res.target,
                "run": res.run,
                "session_id": c.session_id,
                "cols": res.cols,
                "rows": res.rows,
                "format": format,
                "player_url": format!(
                    "/api/recording/{}/{}/player?at_ms={}",
                    res.target,
                    res.run,
                    res.elapsed_ns / 1_000_000
                ),
            });
            match format {
                "json" => out["lines"] = json!(res.lines),
                "text" | "ruler" => out["text"] = json!(res.text),
                _ => out["png_bytes"] = json!(res.image_len),
            }
            Ok(out)
        }
        Err(reply) => {
            let msg = reply.body["error"]["message"]
                .as_str()
                .or_else(|| reply.body["message"].as_str())
                .unwrap_or("Recording is unavailable.");
            Ok(unavailable(msg))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tasks::issues::todo::open;

    #[test]
    fn simultaneous_agents_and_restarts_match_event_execution_and_window() {
        let j = open(Path::new("/missing-bm10-test/journal"), false).unwrap();
        let actor = json!({"id": "tester"});
        j.write_ticket(true, &json!({"title": "Parallel"}), &actor, true)
            .unwrap();
        let task_a = j.create("Agent A").unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        let task_b = j.create("Agent B").unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        j.db.execute(
            "INSERT INTO todo_runs(issue,revision,owner,role,agent,attempt,status,started_ms,finished_ms,execution,session,task)
             VALUES(1,0,'o','impl','a',1,'done',1000,2000,?1,'sess-a1',?2)",
            params![json!({"process":"proc-a"}).to_string(), task_a],
        )
        .unwrap();
        j.db.execute(
            "INSERT INTO todo_runs(issue,revision,owner,role,agent,attempt,status,started_ms,finished_ms,execution,session,task)
             VALUES(1,0,'o','impl','b',1,'done',1000,3000,?1,'sess-b1',?2)",
            params![json!({"process":"proc-b"}).to_string(), task_b],
        )
        .unwrap();
        j.db.execute(
            "INSERT INTO todo_runs(issue,revision,owner,role,agent,attempt,status,started_ms,finished_ms,execution,session,task)
             VALUES(1,0,'o','impl','a',2,'done',2500,4000,?1,'sess-a2',?2)",
            params![json!({"process":"proc-a"}).to_string(), task_a],
        )
        .unwrap();
        j.event(
            &task_b,
            "tester",
            "todo.session",
            &json!({"run": 2, "issue": 1}),
        )
        .unwrap();
        let seq_b: i64 =
            j.db.query_row("SELECT max(seq) FROM events", [], |r| r.get(0))
                .unwrap();
        let cb = load_candidate(&j, 1, &json!({"event_seq": seq_b})).unwrap();
        assert_eq!(cb.target.as_deref(), Some("proc-b"));
        assert_eq!(cb.session_id.as_deref(), Some("sess-b1"));

        let cr = load_candidate(&j, 1, &json!({"time_ms": 2700})).unwrap();
        assert_eq!(cr.target.as_deref(), Some("proc-a"));
        assert_eq!(cr.session_id.as_deref(), Some("sess-a2"));
        assert_eq!(cr.event_time_ms, Some(2700));
    }

    #[test]
    fn interval_references_keep_process_identity_and_integer_boundaries() {
        assert_eq!(
            extract_target(None, Some("recording:abc@1000000001..2000000002")).as_deref(),
            Some("abc")
        );
        assert_eq!(
            interval(Some("recording:abc@1000000001..2000000002")).unwrap(),
            Some((1000000001, Some(2000000002)))
        );
        assert_eq!(interval(Some("recording:abc")).unwrap(), None);
        assert_eq!(
            interval(Some("recording:abc@1..")).unwrap(),
            Some((1, None))
        );
        assert!(interval(Some("recording:abc@2..1")).is_err());
    }

    #[test]
    fn missing_target_returns_unavailable_without_erroring() {
        let j = open(Path::new("/missing-bm10-test/journal"), false).unwrap();
        let actor = json!({"id": "tester"});
        j.write_ticket(true, &json!({"title": "No media"}), &actor, true)
            .unwrap();
        let c = load_candidate(&j, 1, &json!({})).unwrap();
        assert!(c.target.is_none());
    }

    #[test]
    fn resolves_preceding_frame_between_two_timestamps() {
        use th::{
            calls::Calls,
            gop::TRANSPORT_PTY,
            io::FileStorage,
            lifetimes::Runs,
            pinot::{chunks::ChunkWriter, recorder::PinotRecorder, vt::PinotVt, Codec},
            BEAT_NS as B,
        };
        let dir = tempfile::tempdir().unwrap();
        let proc_id = "012345abcdef";
        let start_ns = 1_700_000_000_000_000_000u64;
        let _second_ns = start_ns + 4 * B;
        let end_ns = start_ns + 8 * B;

        let runs_file = std::fs::File::options()
            .read(true)
            .write(true)
            .truncate(true)
            .create(true)
            .open(dir.path().join(format!("{proc_id}.runs")))
            .unwrap();
        let mut runs = Runs::open(FileStorage::new(runs_file)).unwrap();
        runs.begin_run(start_ns, TRANSPORT_PTY, b"").unwrap();
        let pinot_dir = dir.path().join(format!("{proc_id}.pinot"));
        let run_dir = pinot_dir.join(format!("{start_ns:016x}"));
        std::fs::create_dir_all(&run_dir).unwrap();
        let mut cw = ChunkWriter::new(&run_dir, start_ns).unwrap();
        let mut rec = PinotRecorder::new(6, 32, Codec::Stored);
        let mut vt = PinotVt::new(6, 32);
        vt.feed(&mut rec, b"\x1b[?1049h\x1b[Hframe-early");
        let f0 = rec.commit_beat(0).unwrap();
        cw.append(&rec, &f0).unwrap();
        vt.feed(&mut rec, b"\x1b[Hframe-late ");
        let f1 = rec.commit_beat(4).unwrap();
        cw.append(&rec, &f1).unwrap();
        cw.seal().unwrap();
        runs.end_run(end_ns, 1, 0).unwrap();
        runs.commit().unwrap();

        let j = open(Path::new("/missing-bm10-seek/journal"), false).unwrap();
        let actor = json!({"id": "tester"});
        j.write_ticket(true, &json!({"title": "Seek"}), &actor, true)
            .unwrap();
        let start_ms = (start_ns / 1_000_000) as i64;
        let mid_ms = ((start_ns + 2 * B) / 1_000_000) as i64;
        let end_ms = (end_ns / 1_000_000) as i64;
        j.db.execute(
            "INSERT INTO todo_runs(issue,revision,owner,role,agent,attempt,status,started_ms,finished_ms,execution,session)
             VALUES(1,0,'o','impl','a',1,'done',?1,?2,?3,'sess-1')",
            params![start_ms, end_ms, json!({"process": proc_id}).to_string()],
        )
        .unwrap();

        let cfg = crate::api::Config {
            store_dir: dir.path().to_path_buf(),
            backmux_bin: "/missing/backmux".into(),
            ..Default::default()
        };
        let runner = Runner::new(&cfg, None);
        let out = resolve(
            &runner,
            &j,
            &json!({ "id": 1, "time_ms": mid_ms, "format": "json", "cols": 32, "rows": 6 }),
        )
        .unwrap();
        assert_eq!(out["available"], true, "{out}");
        assert_eq!(out["event_time_ms"], mid_ms);
        assert!(out["frame_time_ms"].as_i64().unwrap() <= mid_ms, "{out}");
        assert_eq!(out["target"], proc_id);
        assert_eq!(out["run"], 1);
        assert!(
            out["player_url"].as_str().unwrap().contains("?at_ms="),
            "{out}"
        );
        let lines = out["lines"].as_array().unwrap();
        assert!(
            lines[0].as_str().unwrap().contains("frame-early"),
            "{lines:?}"
        );
        assert!(
            !lines[0].as_str().unwrap().contains("frame-late"),
            "{lines:?}"
        );
        let interval_start = start_ns + 2 * B + 1;
        let interval_end = start_ns + 6 * B + 2;
        j.db.execute(
            "UPDATE todo_runs SET session=?1",
            [format!(
                "recording:{proc_id}@{interval_start}..{interval_end}"
            )],
        )
        .unwrap();
        let before = resolve(
            &runner,
            &j,
            &json!({"id":1,"time_ms":start_ms,"cols":32,"rows":6}),
        )
        .unwrap();
        assert_eq!(before["event_time_ns"], interval_start);
        assert_eq!(before["clamped"], true);
        assert!(before["lines"][0].as_str().unwrap().contains("frame-early"));
        let after = resolve(
            &runner,
            &j,
            &json!({"id":1,"time_ms":end_ms+1000,"cols":32,"rows":6}),
        )
        .unwrap();
        assert_eq!(after["event_time_ns"], interval_end);
        assert_eq!(after["target"], proc_id);
        assert!(after["lines"][0].as_str().unwrap().contains("frame-late"));
        j.db.execute(
            "INSERT INTO todo_bindings(run,proc_id,start_ns,end_ns) VALUES(1,?1,?2,?3)",
            params![proc_id, interval_start, interval_end],
        )
        .unwrap();
        let task = j.create("Replay immutable event").unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        j.db.execute("UPDATE todo_runs SET task=?1 WHERE run=1", [&task])
            .unwrap();
        j.event(&task,"tester","todo.session",&json!({"run":1,"session_id":format!("recording:{proc_id}@{interval_start}.."),"execution":{"process":proc_id}})).unwrap();
        let seq: i64 =
            j.db.query_row("SELECT MAX(seq) FROM events", [], |r| r.get(0))
                .unwrap();
        let event = resolve(
            &runner,
            &j,
            &json!({"id":1,"event_seq":seq,"time_ms":end_ms+1000,"cols":32,"rows":6}),
        )
        .unwrap();
        assert_eq!(event["event_time_ns"], interval_end);
    }
}
