//! Retained persona metrics and constant-time presentation.
use super::PersonaStatus;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersonaRoleTier {
    #[default]
    Worker,
    Reviewer,
    Supervisor,
}
impl PersonaRoleTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Worker => "worker",
            Self::Reviewer => "reviewer",
            Self::Supervisor => "supervisor",
        }
    }
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "worker" => Ok(Self::Worker),
            "reviewer" => Ok(Self::Reviewer),
            "supervisor" => Ok(Self::Supervisor),
            _ => Err("Role must be worker, reviewer, or supervisor".into()),
        }
    }
}

/// Persistent portable identity and independent coin/recognition accounting.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PersonaAccount {
    pub persona_id: String,
    pub display_name: String,
    pub is_custom_name: bool,
    pub status: PersonaStatus,
    pub consolidated_into: Option<String>,
    pub reincarnations: u64,
    pub projects_count: u64,
    pub completed_tickets: u64,
    #[serde(skip)]
    pub recency_heat: u32,
    #[serde(skip)]
    pub skip_streak: u32,
    pub last_selected_seq: u64,
    pub created_ms: i64,
    pub updated_ms: i64,
    #[serde(default)]
    pub has_personal_workspace: bool,
    pub total_coins: i64,
    pub evaluated_tickets: u64,
    pub last_review_score: Option<u8>,
    pub role_tier: PersonaRoleTier,
    pub retired_by_operator: bool,
    pub mark_counts: [u64; 6],
    pub first_pass_tickets: u64,
    pub verified_projects_count: u64,
    pub whammy_count: u64,
    pub reviews_completed: u64,
    pub defects_caught: u64,
    pub escaped_defects: u64,
    pub prev_session_end_ms: Option<i64>,
    pub current_session_start_ms: Option<i64>,
    pub is_returned_session: bool,
}

impl PersonaAccount {
    pub fn rating(&self) -> Option<f64> {
        (self.evaluated_tickets > 0)
            .then(|| self.total_coins as f64 / self.evaluated_tickets as f64)
    }
    pub fn experience_level(&self) -> &'static str {
        match self.reincarnations {
            0 => "Newcomer",
            1..=2 => "Apprentice",
            3..=5 => "Practitioner",
            6..=9 => "Rising Star",
            10..=19 => "Experienced",
            20..=34 => "Specialist",
            35..=59 => "Veteran",
            _ => "Elder",
        }
    }
    pub fn modifiers(&self) -> Vec<&'static str> {
        let mut out = Vec::with_capacity(2);
        if self.retired_by_operator
            || (self.role_tier == PersonaRoleTier::Worker
                && self.reincarnations >= 5
                && self.evaluated_tickets > 0
                && i128::from(self.total_coins) < 10 * i128::from(self.evaluated_tickets))
        {
            out.push("Emeritus");
        }
        let reviews: u128 = self.mark_counts.iter().map(|n| u128::from(*n)).sum();
        let weighted: u128 = self
            .mark_counts
            .iter()
            .enumerate()
            .map(|(i, n)| i as u128 * u128::from(*n))
            .sum();
        if self.role_tier == PersonaRoleTier::Worker
            && self.reincarnations <= 5
            && self.evaluated_tickets >= 3
            && self.mark_counts[..3].iter().all(|n| *n == 0)
            && reviews > 0
            && weighted * 10 >= 43 * reviews
        {
            out.push("Prodigy");
        }
        if self.reincarnations >= 25
            && self.evaluated_tickets >= 25
            && u128::from(self.first_pass_tickets) * 10 >= 9 * u128::from(self.evaluated_tickets)
        {
            out.push("Lifer");
        }
        if self.reincarnations >= 5
            && self.is_returned_session
            && self
                .current_session_start_ms
                .zip(self.prev_session_end_ms)
                .is_some_and(|(start, end)| {
                    i128::from(start) - i128::from(end) >= 14 * 24 * 60 * 60 * 1000
                })
        {
            out.push("Returning Vet");
        }
        if self.verified_projects_count >= 3 && self.reincarnations >= 5 {
            out.push("Journeyman");
        }
        out.truncate(2);
        out
    }
}
