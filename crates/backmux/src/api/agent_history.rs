//! Read recorded broker sessions without attaching to a live controller.
//! One cursor always refers to one segment, even after a conversation reset.
use super::{agents::failed, ProcessRef, Reply, SessionRef};
use crate::{
    acp::changes::{SessionDiffs, Source},
    acp::{
        event_log::{self, Segment},
        sock,
    },
};
use serde_json::{json, Value};
use std::path::Path;

type Result<T> = std::result::Result<T, Reply>;

fn reference(base: &Path, broker: &ProcessRef, segment: u32) -> Result<Option<SessionRef>> {
    let path = event_log::segment_path(base, segment);
    let Some(mut reader) = Segment::open(&path).map_err(failed)? else {
        return Ok(None);
    };
    identify(&mut reader, broker, segment)
}

/// Bind the log segment while the selected session is still attached.
pub(super) fn current_source(store: &Path, broker: &str, session: &Value) -> Option<String> {
    let process = ProcessRef::try_from(broker.to_owned()).ok()?;
    let base = sock::broker_event_log_path(store, broker).ok()?;
    let segment = event_log::latest_segment(&base).ok()??;
    let recorded = reference(&base, &process, segment).ok()??;
    (recorded.session_id == session.as_str()?).then(||format!("backmux:{broker}:{segment}"))
}

fn identify(
    reader: &mut Segment<'_>,
    broker: &ProcessRef,
    segment: u32,
) -> Result<Option<SessionRef>> {
    let segment = segment.try_into().map_err(|_| stale())?;
    Ok(reader
        .session_id()
        .map_err(failed)?
        .map(|session_id| SessionRef {
            broker: broker.clone(),
            segment,
            session_id,
        }))
}

/// Keep a selection on its original segment even if the broker starts a
/// replacement session while the picker is open.
#[derive(Clone, Debug)]
pub(crate) struct Selection {
    broker: ProcessRef,
    pub segment: u32,
    pub reference: Option<SessionRef>,
}

pub(crate) fn selections(store: &Path, id: &str) -> Result<Vec<Selection>> {
    let broker = ProcessRef::try_from(id.to_owned()).map_err(failed)?;
    let base = sock::broker_event_log_path(store, broker.id()).map_err(failed)?;
    event_log::segments(&base)
        .map_err(failed)?
        .into_iter()
        .map(|segment| {
            Ok(Selection {
                broker: broker.clone(),
                segment,
                reference: reference(&base, &broker, segment)?,
            })
        })
        .collect()
}

impl Selection {
    pub(crate) fn changes(&self, store: &Path) -> Result<SessionDiffs> {
        let base = sock::broker_event_log_path(store, self.broker.id()).map_err(failed)?;
        let (actual, files) = changes(&base, &self.broker, self.segment)?;
        if actual != self.reference {
            return Err(stale());
        }
        Ok(files)
    }
}

fn changes(
    base: &Path,
    broker: &ProcessRef,
    segment: u32,
) -> Result<(Option<SessionRef>, SessionDiffs)> {
    let path = event_log::segment_path(base, segment);
    if !path.is_file() {
        return Err(stale());
    }
    let mut diffs = SessionDiffs::default();
    let sid = diffs.read_segment(&path).map_err(failed)?;
    let segment = segment.try_into().map_err(|_| stale())?;
    let session = sid.map(|session_id| SessionRef {
        broker: broker.clone(),
        segment,
        session_id,
    });
    Ok((session, diffs))
}

fn sessions(base: &Path, broker: &ProcessRef, args: &Value) -> Result<Reply> {
    let segments = event_log::segments(base).map_err(failed)?;
    let before = args["before"].as_u64().unwrap_or(u64::MAX);
    let limit = args["limit"].as_u64().unwrap_or(20) as usize;
    let mut remaining = segments.iter().copied().filter(|&s| u64::from(s) < before);
    let mut sessions = vec![];
    let mut unresolved = vec![];
    let mut last = None;
    for segment in remaining.by_ref().take(limit) {
        last = Some(segment);
        if let Some(session) = reference(base, broker, segment)? {
            sessions.push(session)
        } else {
            unresolved.push(segment)
        }
    }
    let mut reply =
        Reply::ok(json!({"broker":broker,"sessions":sessions,"unidentified_segments":unresolved}));
    if remaining.next().is_some() {
        reply.body["next"] = json!({"action":"agent.history","arguments":{"broker":broker,"before":last,"limit":limit}});
    }
    Ok(reply)
}

fn stale() -> Reply {
    Reply::fail(
        "stale_reference",
        "The stored session does not match the broker and segment. Read agent.history again.",
        "acp",
    )
}

pub(super) fn read(
    store: &Path,
    broker: ProcessRef,
    args: &Value,
    action: &str,
    masker: &crate::vault::mask::SecretMasker,
) -> Result<Reply> {
    let base = sock::broker_event_log_path(store, broker.id()).map_err(failed)?;
    if action == "agent.history" {
        return sessions(&base, &broker, args);
    }
    let requested = args
        .get("reference")
        .map(|v| serde_json::from_value::<SessionRef>(v.clone()))
        .transpose()
        .map_err(|_| failed("Use the reference returned by agent.history."))?;
    let (segment, mut seq) = if let Some(cursor) = args["cursor"].as_str() {
        let (s, n) = cursor
            .split_once(':')
            .ok_or_else(|| failed("Invalid event cursor."))?;
        (
            s.parse::<u32>().map_err(failed)?,
            n.parse::<u64>().map_err(failed)?,
        )
    } else if let Some(r) = &requested {
        (r.segment.get(), 0)
    } else {
        (
            event_log::latest_segment(&base)
                .map_err(failed)?
                .ok_or_else(|| failed("No recorded sessions for this broker."))?,
            0,
        )
    };
    if segment == 0
        || requested
            .as_ref()
            .is_some_and(|r| r.broker != broker || r.segment.get() != segment)
    {
        return Err(stale());
    }
    if action == "agent.changes" {
        let (session, diffs) = changes(&base, &broker, segment)?;
        if requested.is_some() && session != requested {
            return Err(stale());
        }
        return Ok(Reply::ok(json!({
            "broker":broker, "reference":session, "files":files(&diffs,args["diff"]==true)
        })));
    }
    let path = event_log::segment_path(&base, segment);
    let mut reader = Segment::open(&path).map_err(failed)?.ok_or_else(stale)?;
    let session = identify(&mut reader, &broker, segment)?;
    if requested.is_some() && session != requested {
        return Err(stale());
    }
    let mut events = vec![];
    let limit = args["limit"].as_u64().unwrap_or(50).min(500) as usize;
    let mut more = false;
    reader
        .stream(seq, |r| {
            if events.len() == limit {
                more = true;
                return false;
            }
            seq = r.seq;
            events.push(r);
            true
        })
        .map_err(failed)?;
    crate::acp::masking::history::project(&mut reader, masker, &mut events, more)
        .map_err(failed)?;
    let mut reply =
        Reply::ok(json!({"broker":broker,"reference":session,"events":events,"has_more":more}));
    reply.body["cursor"] = json!(format!("{segment}:{seq}"));
    if more {
        let mut next = json!({"broker":broker,"cursor":reply.body["cursor"],"limit":limit});
        if let Some(r) = session {
            next["reference"] = json!(r);
        }
        reply.body["next"] = json!({"action":"agent.events","arguments":next});
    }
    Ok(reply)
}

fn files(diffs: &SessionDiffs, include: bool) -> Vec<Value> {
    diffs
        .files()
        .iter()
        .map(|f| {
            let known = f.source != Source::Metadata;
            let mut item = json!({
                "path":f.path, "operation":f.operation, "old_path":f.old_path,
                "file_type":f.file_type, "mime_type":f.mime_type, "source":f.source,
                "latest_only":f.latest_only, "added":known.then_some(f.diff.added),
                "removed":known.then_some(f.diff.removed)
            });
            if include && !known {
                item["diff"] = Value::Null;
            }
            if include && known {
                let mut text = String::new();
                for h in &f.diff.hunks {
                    text.push_str(&format!("{}\n", h.header()));
                    for line in &h.lines {
                        text.push(match (line.old, line.new) {
                            (None, _) => '+',
                            (_, None) => '-',
                            _ => ' ',
                        });
                        text.push_str(&line.text);
                        text.push('\n');
                    }
                }
                item["diff"] = json!(text);
            }
            item
        })
        .collect()
}
