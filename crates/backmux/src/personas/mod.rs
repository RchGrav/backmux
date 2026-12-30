//! Persistent personas, verified review history, and free identity continuity.
pub mod briefing;
#[cfg(feature = "ai")]
pub mod cli;
#[cfg(feature = "ai")]
pub(crate) mod cli_extra;
#[cfg(feature = "ai")]
pub mod help_read;
#[cfg(feature = "ai")]
pub mod launch_claim;
#[cfg(feature = "ai")]
pub mod leases;
pub mod lottery;
#[cfg(feature = "ai")]
pub mod honor;
#[cfg(feature = "ai")]
mod honor_schema;
#[cfg(feature = "ai")]
mod identity_history;
#[cfg(feature = "ai")]
mod honor_governance;
#[cfg(feature = "ai")]
mod honor_projection;
#[cfg(feature = "ai")]
mod honor_review_evidence;
#[cfg(feature = "ai")]
mod honor_invalidations;
#[cfg(feature = "ai")]
mod honor_review_schema;
#[cfg(feature = "ai")]
mod honor_ticket_projection;
#[cfg(feature = "ai")]
mod honor_consolidation_projection;
#[cfg(all(test, feature = "ai"))]
mod honor_projection_tests;

#[cfg(feature = "ai")]
mod notes;
#[cfg(feature = "ai")]
pub(crate) mod perk_dispatch;
#[cfg(feature = "ai")]
pub mod perks;
#[cfg(feature = "ai")]
pub mod perks_extra;
#[cfg(feature = "ai")]
pub mod store;
#[cfg(feature = "ai")]
pub mod sync;
#[cfg(feature = "ai")]
mod sync_apply;
#[cfg(all(test, feature = "ai"))]
mod tests;
#[cfg(all(test, feature = "ai"))]
mod tests_economy_complete;
#[cfg(all(test, feature = "ai"))]
mod tests_hardening;
#[cfg(all(test, feature = "ai"))]
mod tests_perks_and_sync;

use serde::{Deserialize, Serialize};

pub const MAX_ACCOMPLISHMENT_CHARS: usize = 140;
pub const MAX_SELF_NOTE_CHARS: usize = 280;
pub const MAX_PROJECT_NOTES_RING: usize = 3;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersonaStatus {
    Active,
    Eligible,
    #[default]
    Retired,
    ConsolidatedInto(String),
}

impl PersonaStatus {
    pub fn as_db_str(&self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Eligible => "eligible",
            Self::Retired => "retired",
            Self::ConsolidatedInto(_) => "consolidated",
        }
    }

    pub fn from_db(status: &str, consolidated_into: Option<String>) -> Self {
        match status {
            "active" => Self::Active,
            "eligible" => Self::Eligible,
            "consolidated" => Self::ConsolidatedInto(consolidated_into.unwrap_or_default()),
            _ => Self::Retired,
        }
    }
}

mod account;
pub use account::{PersonaAccount, PersonaRoleTier};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccomplishmentRecord {
    pub id: i64,
    pub persona_id: String,
    pub earned_by_persona_id: String,
    pub project_id: String,
    pub project_label: String,
    pub issue_id: Option<i64>,
    pub award_kind: String,
    pub supervisor_id: String,
    pub summary: String,
    pub created_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelfNoteRecord {
    pub id: i64,
    pub project_id: String,
    pub persona_id: String,
    pub body: String,
    pub created_ms: i64,
}

/// Read-only summary returned to `backmux help` (strictly project-filtered self-notes).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelpPersonaCard {
    pub account: PersonaAccount,
    pub run_id: Option<String>,
    pub leaderboard_rank: u64,
    pub accomplishments: Vec<AccomplishmentRecord>,
    pub project_notes: Vec<SelfNoteRecord>,
    #[serde(default)]
    pub current_project_label: Option<String>,
}

pub fn is_valid_persona_id(s: &str) -> bool {
    let Some(hex) = s.strip_prefix("ag_") else {
        return false;
    };
    hex.len() == 12 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn new_persona_id() -> String {
    use rand::RngCore;
    let mut buf = [0u8; 6];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    let mut out = String::from("ag_");
    for b in buf {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

#[cfg(feature = "ai")]
pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Resolve the caller's canonical `project_id` strictly read-only without creating any files.
pub fn resolve_current_project_id_readonly(cwd: &std::path::Path) -> Option<String> {
    #[cfg(feature="ai")]
    {
        let store=std::env::var_os("BACKMUX_STATE_DIR").map(std::path::PathBuf::from)
            .or_else(||crate::bmux::providers::store().ok());
        if let Some(store)=store {return resolve_project_id_in_store_readonly(cwd,&store);}
    }
    crate::project::Project::resolve(cwd)?.describe().ok().map(|p|p.id)
}

/// Read the selected store's retained project identity without walking commit history.
pub fn resolve_project_id_in_store_readonly(cwd:&std::path::Path,store_dir:&std::path::Path)->Option<String>{
    let project=crate::project::Project::resolve(cwd)?;
    #[cfg(feature="ai")]
    if let Some(id)=help_read::retained_project_id(store_dir,&project.scope) {return Some(id);}
    #[cfg(not(feature="ai"))]
    let _=store_dir;
    project.describe().ok().map(|p|p.id)
}

/// Stable note namespace followed by at most one retained legacy namespace.
pub fn resolve_project_note_ids_readonly(cwd:&std::path::Path,store_dir:&std::path::Path)->Vec<String>{
    let Some(project)=crate::project::Project::resolve(cwd) else {return Vec::new();};
    let Ok(description)=project.describe() else {return Vec::new();};
    let stable=description.id;
    #[cfg(feature="ai")]
    if let Some(legacy)=help_read::retained_project_id(store_dir,&project.scope){
        if legacy!=stable{return vec![stable,legacy];}
    }
    #[cfg(not(feature="ai"))]
    let _=store_dir;
    vec![stable]
}

/// Context-aware help preserves pre-Todo and legacy notes without changing their records.
pub fn read_only_help_card_for_project(store_dir:&std::path::Path,run_id:Option<&str>,
    persona_id:Option<&str>,cwd:Option<&std::path::Path>)->Option<HelpPersonaCard>{
    #[cfg(feature="ai")]
    { help_read::read_help_card_for_projects(store_dir,run_id,persona_id,
        &cwd.map(|cwd|resolve_project_note_ids_readonly(cwd,store_dir)).unwrap_or_default()) }
    #[cfg(not(feature="ai"))]
    { let _=(store_dir,run_id,persona_id,cwd);None }
}

#[cfg(feature = "ai")]
pub use perks::claim_or_reincarnate_on_launch;
#[cfg(feature = "ai")]
pub use store::read_only_help_card;

#[cfg(not(feature = "ai"))]
pub fn read_only_help_card(
    _store_dir: &std::path::Path,
    _run_id: Option<&str>,
    _env_persona_id: Option<&str>,
    _current_project_id: Option<&str>,
) -> Option<HelpPersonaCard> {
    None
}
