//! An owner lends one fixed run to a read-only consumer. This capability
//! lives in memory. A recording identity or a page cursor cannot open it.
use super::{
    failure, invalid,
    playback::Player,
    source::{authorize, Archive},
    ActionResult,
};
use crate::api::{masking::VaultRevision, references::decimal, Config, Host, Reply, RunRef};
use crate::vault::mask::SecretMasker;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::{Arc, Weak};

/// Keep this handle on the owner's side. Dropping it ends the view.
#[must_use = "Keep the lease until the owner ends the view."]
pub struct ViewLease(Arc<()>);

/// The only viewer input is an elapsed time and an optional acknowledgement
/// of the preceding frame. Times are decimal nanosecond strings in JSON.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewRequest {
    #[serde(with = "decimal")]
    pub elapsed_ns: u64,
    #[serde(default)]
    pub cursor: Option<String>,
}

struct Previous {
    cursor: String,
    cols: u32,
    alternate: bool,
    lines: Vec<String>,
}

/// A projection of the active screen. It carries no command dispatcher,
/// process names, other buffers, hyperlinks, titles or raw archive data.
pub struct RecordingView {
    owner: Weak<()>,
    host: Weak<()>,
    scope: Config,
    player: Player,
    masker: Arc<SecretMasker>,
    vault_revision: VaultRevision,
    previous: Option<Previous>,
}

impl Host {
    /// The local owner selects the recording and the logical viewport.
    /// The run's committed upper bound stays fixed for the life of this view.
    pub fn open_recording_view(
        &mut self,
        recording: &RunRef,
        cols: u32,
        rows: u32,
    ) -> Result<(ViewLease, RecordingView), Reply> {
        if !self.config.allows("manager") || self.config.caller_sandbox.sandboxed {
            return Err(failure(
                "access_denied",
                "Opening a view requires local Record Manager access.",
            ));
        }
        self.refresh_mask()?;
        let archive = Archive::open(&self.config, recording.process.clone())?;
        let player = Player::open(archive, recording.run, cols, rows)?;
        if player.run.reference != *recording {
            return Err(failure(
                "stale_reference",
                "The stored run no longer has the selected start time.",
            ));
        }
        let lease = ViewLease(Arc::new(()));
        let view = RecordingView {
            owner: Arc::downgrade(&lease.0),
            host: Arc::downgrade(&self.lifetime),
            scope: self.config.clone(),
            player,
            masker: self.masker.clone(),
            vault_revision: self.vault_revision,
            previous: None,
        };
        Ok((lease, view))
    }
}

impl RecordingView {
    fn check(&self) -> ActionResult<()> {
        if self.owner.strong_count() == 0 || self.host.strong_count() == 0 {
            return Err(failure(
                "view_closed",
                "The owner closed this recording view.",
            ));
        }
        authorize(&self.scope)?;
        self.vault_revision.check(&self.scope)
    }

    /// The first read returns all rows. A stale or missing cursor requests
    /// a fresh screen. A valid cursor returns just the changed text rows.
    pub fn frame(&mut self, request: ViewRequest) -> Reply {
        self.read(request).unwrap_or_else(|error| error)
    }

    fn read(&mut self, request: ViewRequest) -> ActionResult<Reply> {
        self.check()?;
        if request.cursor.as_ref().is_some_and(|s| s.len() > 64) {
            return Err(invalid("The frame cursor is too long."));
        }
        let at = self.player.run.at_ns(request.elapsed_ns)?;
        let (elapsed, frame) = self.player.frame(at, Some(&self.masker))?;
        let (cols, rows) = frame.state.dims();
        let alternate = frame.state.active_buffer() != 0;
        let prev = self.previous.as_ref().filter(|p| {
            request.cursor.as_ref() == Some(&p.cursor)
                && cols == p.cols
                && rows as usize == p.lines.len()
                && alternate == p.alternate
        });
        let lines = frame
            .lines
            .iter()
            .enumerate()
            .filter(|(row, text)| prev.is_none_or(|p| p.lines[*row] != **text))
            .map(|(row, text)| json!({"row":row, "text":text}))
            .collect::<Vec<_>>();
        let duration = self.player.run.end - self.player.run.reference.start_ns;
        let mut reply = Reply::ok(
            json!({"elapsed_ns":elapsed.to_string(),"duration_ns":duration.to_string(),
            "cols":cols,"rows":rows,"alternate":alternate,"cursor":frame.cursor()?,
            "full":prev.is_none(),"lines":lines}),
        );
        self.check()?;
        let cursor = format!("{:032x}", rand::random::<u128>());
        reply.body["cursor"] = json!(cursor);
        self.previous = Some(Previous {
            cursor,
            cols,
            alternate,
            lines: frame.lines,
        });
        Ok(reply)
    }
}
