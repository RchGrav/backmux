//! Running agent rows (legacy ACP broker records were removed in BM-61).
use super::AgentProfile;
use std::path::Path;

#[derive(Clone)]
pub(super) struct LiveBrokerRow {
    pub id: String,
    pub profile: AgentProfile,
    pub note: Option<String>,
}

impl LiveBrokerRow {
    pub fn load(_store: &Path, _id: &str) -> Option<Self> {
        None
    }
}
