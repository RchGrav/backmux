//! Multidimensional independent clock scheduler returning exact `next_due_ms`
//! deadlines for `poll()` / `epoll` (zero busy-waiting, zero `sleep`).

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ClockId {
    CollisionSubstep,
    ActiveAnimation,
    SlowSnowfall,
    Accumulation,
    CloudDrift,
    SolarPosition,
    Seasonal,
    StationaryAsset,
}

#[derive(Clone, Copy, Debug)]
pub struct ClockSpec {
    pub id: ClockId,
    pub period_ms: u64,
    pub enabled: bool,
    pub next_due_ms: u64,
}

/// Schedules heterogeneous simulation cadences independently so a fast
/// particle never forces slow or dormant assets to tick.
#[derive(Clone, Debug, Default)]
pub struct MultiClockScheduler {
    clocks: Vec<ClockSpec>,
    focused: bool,
}

impl MultiClockScheduler {
    pub fn new() -> Self {
        Self {
            clocks: Vec::new(),
            focused: true,
        }
    }

    pub fn register(&mut self, id: ClockId, period_ms: u64, now_ms: u64, enabled: bool) {
        if let Some(existing) = self.clocks.iter_mut().find(|c| c.id == id) {
            existing.period_ms = period_ms.max(1);
            existing.enabled = enabled;
            existing.next_due_ms = now_ms.saturating_add(existing.period_ms);
        } else {
            self.clocks.push(ClockSpec {
                id,
                period_ms: period_ms.max(1),
                enabled,
                next_due_ms: now_ms.saturating_add(period_ms.max(1)),
            });
        }
    }

    pub fn set_enabled(&mut self, id: ClockId, enabled: bool, now_ms: u64) {
        if let Some(c) = self.clocks.iter_mut().find(|c| c.id == id) {
            if c.enabled != enabled {
                c.enabled = enabled;
                if enabled {
                    c.next_due_ms = now_ms.saturating_add(c.period_ms);
                }
            }
        }
    }

    pub fn set_focused(&mut self, focused: bool, now_ms: u64) {
        if self.focused == focused {
            return;
        }
        self.focused = focused;
        if focused {
            for c in &mut self.clocks {
                if c.enabled {
                    c.next_due_ms = now_ms.saturating_add(c.period_ms);
                }
            }
        }
    }

    pub fn is_focused(&self) -> bool {
        self.focused
    }

    /// Relative wait timeout in milliseconds for `poll()`, or `None` when
    /// unfocused or when every clock is dormant/disabled.
    pub fn next_due_ms(&self, now_ms: u64) -> Option<u64> {
        if !self.focused {
            return None;
        }
        self.clocks
            .iter()
            .filter(|c| c.enabled)
            .map(|c| c.next_due_ms.saturating_sub(now_ms))
            .min()
    }

    /// Collect all clocks due at `now_ms` and advance their deadlines.
    pub fn take_due(&mut self, now_ms: u64) -> Vec<ClockId> {
        if !self.focused {
            return Vec::new();
        }
        let mut due = Vec::new();
        for c in &mut self.clocks {
            if c.enabled && now_ms >= c.next_due_ms {
                due.push(c.id);
                c.next_due_ms = now_ms.saturating_add(c.period_ms);
            }
        }
        due
    }
}
