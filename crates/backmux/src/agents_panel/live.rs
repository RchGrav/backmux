//! Running agent rows (legacy ACP broker records were removed in BM-61).
use super::AgentProfile;

#[derive(Clone)]
pub(super) struct LiveBrokerRow {
    pub profile: AgentProfile,
    pub note: Option<String>,
}
