//! Persistent Agent Persona accounts, Coin economy, bounded heat-decay reincarnation,
//! project-scoped self-notes, transfers/consolidation, and autonomy perks (#133).
#[cfg(feature = "ai")]
pub mod awards;
pub mod briefing;
#[cfg(feature = "ai")]
pub mod cli;
#[cfg(feature = "ai")]
pub(crate) mod cli_extra;
#[cfg(feature = "ai")]
pub mod economy;
#[cfg(feature = "ai")]
pub mod help_read;
#[cfg(feature = "ai")]
pub mod launch_claim;
#[cfg(feature = "ai")]
pub mod leases;
pub mod lottery;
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

pub const REENTRY_COST: u64 = 10;
pub const PERK_CUSTOM_NAME_COST: u64 = 15;
pub const PERK_CUSTOM_COLOR_COST: u64 = 10;
pub const PERK_PERSONAL_WORKSPACE_COST: u64 = 20;
pub const PERK_CHOOSE_ASSIGNMENT_COST: u64 = 15;
pub const PERK_ESTABLISH_TEAM_COST: u64 = 30;
pub const PERK_TEAM_EMBLEM_COST: u64 = 10;
pub const PERK_INDEPENDENT_PROJECT_COST: u64 = 50;
pub const PERK_SCRATCH_CREATION_COST: u64 = 25;
pub const MAX_ACCOMPLISHMENT_CHARS: usize = 140;
pub const MAX_SELF_NOTE_CHARS: usize = 280;
pub const MAX_PROJECT_NOTES_RING: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersonaStatus {
    Active,
    Eligible,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AwardKind {
    TicketCompletion,
    EpicSupervision,
    InvestigationOrIntegrity,
}

impl AwardKind {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "completion" | "ticket" | "ticket_completion" => Ok(Self::TicketCompletion),
            "supervision" | "epic" | "epic_supervision" => Ok(Self::EpicSupervision),
            "integrity" | "investigation" | "commendation" | "investigation_or_integrity" => {
                Ok(Self::InvestigationOrIntegrity)
            }
            other => Err(format!(
                "Unknown award kind '{other}' (use completion, supervision, or integrity)."
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::TicketCompletion => "ticket_completion",
            Self::EpicSupervision => "epic_supervision",
            Self::InvestigationOrIntegrity => "investigation_or_integrity",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerkKind {
    CustomName,
    CustomColor,
    PersonalWorkspace,
    IndependentProject,
    ScratchCreation,
    PreferredTicketClaim,
    TeamEmblem,
}

/// Persistent portable identity and independent coin/recognition accounting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonaAccount {
    pub persona_id: String,
    pub display_name: String,
    pub is_custom_name: bool,
    pub custom_color: Option<u8>,
    pub status: PersonaStatus,
    pub consolidated_into: Option<String>,
    pub coin_balance: u64,
    pub lifetime_earned_coins: u64,
    pub gifted_coins_received: u64,
    pub gifted_coins_sent: u64,
    pub reincarnations: u64,
    pub projects_count: u64,
    pub completed_tickets: u64,
    pub supervisor_commendations: u64,
    pub recency_heat: u32,
    pub skip_streak: u32,
    pub last_selected_seq: u64,
    pub created_ms: i64,
    pub updated_ms: i64,
    #[serde(default)]
    pub has_personal_workspace: bool,
    #[serde(default)]
    pub team_name: Option<String>,
    #[serde(default)]
    pub team_emblem: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamRecord {
    pub team_name: String,
    pub emblem: String,
    pub founder_persona_id: String,
    pub created_ms: i64,
    pub updated_ms: i64,
}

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

pub fn default_bounty_for_priority(priority: &str) -> u64 {
    match priority.trim().to_ascii_lowercase().as_str() {
        "low" => 5,
        "high" => 20,
        "critical" | "urgent" => 30,
        _ => 10,
    }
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
    let proj = crate::project::Project::resolve(cwd)?;
    if let Ok(out) = std::process::Command::new("git")
        .args(["rev-list", "--max-parents=0", "HEAD"])
        .current_dir(&proj.root)
        .output()
    {
        if out.status.success() {
            if let Some(first) = String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::trim)
                .find(|l| l.len() >= 12 && l.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return Some(format!("git:{}", first.to_ascii_lowercase()));
            }
        }
    }
    Some(format!("scope:{}", proj.scope))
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
