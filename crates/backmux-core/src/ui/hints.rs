//! Bounded transient status-line hints for `Ctrl-C`/`Ctrl-D` exit confirmation
//! and `Ctrl-S` prompt stash notices (zero timer wakeups when idle).

use std::time::{Duration, Instant};

const CTRL_C_EXIT_WINDOW: Duration = Duration::from_secs(2);
const CTRL_D_EXIT_WINDOW: Duration = Duration::from_millis(800);
const NOTICE_WINDOW: Duration = Duration::from_secs(3);

/// Double-press exit confirmation and brief status notice state.
#[derive(Debug, Default)]
pub(super) struct ExitConfirm {
    ctrl_c_at: Option<Instant>,
    ctrl_d_at: Option<Instant>,
    notice: Option<(&'static str, Instant)>,
}

impl ExitConfirm {
    pub(super) fn clear(&mut self) {
        self.ctrl_c_at = None;
        self.ctrl_d_at = None;
        self.notice = None;
    }

    pub(super) fn set_notice(&mut self, text: &'static str) {
        self.ctrl_c_at = None;
        self.ctrl_d_at = None;
        self.notice = Some((text, Instant::now()));
    }

    pub(super) fn hint(&mut self) -> Option<&'static str> {
        let now = Instant::now();
        if let Some(t) = self.ctrl_c_at {
            if now.duration_since(t) <= CTRL_C_EXIT_WINDOW {
                return Some("Press Ctrl-C again to exit");
            }
            self.ctrl_c_at = None;
        }
        if let Some(t) = self.ctrl_d_at {
            if now.duration_since(t) <= CTRL_D_EXIT_WINDOW {
                return Some("Press Ctrl-D again to exit");
            }
            self.ctrl_d_at = None;
        }
        if let Some((text, t)) = self.notice {
            if now.duration_since(t) <= NOTICE_WINDOW {
                return Some(text);
            }
            self.notice = None;
        }
        None
    }

    /// Bounded wait timeout until an active hint expires (`None` when idle, so
    /// idle panes have zero timer wakeups).
    pub(super) fn next_expire_ms(&self) -> Option<i32> {
        let now = Instant::now();
        let mut best: Option<Duration> = None;
        if let Some(t) = self.ctrl_c_at {
            let rem = CTRL_C_EXIT_WINDOW.saturating_sub(now.duration_since(t));
            best = Some(best.map_or(rem, |b| b.min(rem)));
        }
        if let Some(t) = self.ctrl_d_at {
            let rem = CTRL_D_EXIT_WINDOW.saturating_sub(now.duration_since(t));
            best = Some(best.map_or(rem, |b| b.min(rem)));
        }
        if let Some((_, t)) = self.notice {
            let rem = NOTICE_WINDOW.saturating_sub(now.duration_since(t));
            best = Some(best.map_or(rem, |b| b.min(rem)));
        }
        best.map(|d| d.as_millis().clamp(1, i32::MAX as u128) as i32)
    }

    pub(super) fn press_ctrl_c(&mut self) -> bool {
        let now = Instant::now();
        self.ctrl_d_at = None;
        self.notice = None;
        if let Some(prev) = self.ctrl_c_at {
            if now.duration_since(prev) <= CTRL_C_EXIT_WINDOW {
                self.ctrl_c_at = None;
                return true;
            }
        }
        self.ctrl_c_at = Some(now);
        false
    }

    pub(super) fn press_ctrl_d(&mut self) -> bool {
        let now = Instant::now();
        self.ctrl_c_at = None;
        self.notice = None;
        if let Some(prev) = self.ctrl_d_at {
            if now.duration_since(prev) <= CTRL_D_EXIT_WINDOW {
                self.ctrl_d_at = None;
                return true;
            }
        }
        self.ctrl_d_at = Some(now);
        false
    }
}
