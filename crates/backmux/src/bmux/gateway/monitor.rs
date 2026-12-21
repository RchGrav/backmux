//! Gateway failure counter helper.
use super::Stats;

impl Stats {
    pub(super) fn failure(&mut self, message: &str) {
        self.errors += 1;
        self.error = Some(message.into());
    }
}
