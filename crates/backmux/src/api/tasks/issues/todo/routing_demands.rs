//! Task-demand classification, operator override storage, automatic retry/rework
//! escalation ladder, and default Google + OpenAI starting pool (`P3` / `#205`).
use super::*;
use serde::{Deserialize, Serialize};

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS todo_ticket_routing(
  issue INTEGER PRIMARY KEY REFERENCES issues(id),
  override_agent TEXT,
  override_provider TEXT,
  override_model TEXT,
  override_reasoning_effort TEXT,
  override_persona TEXT,
  note TEXT,
  updated_by TEXT NOT NULL,
  updated_ms INTEGER NOT NULL
);";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct TicketRoutingOverride {
    pub override_agent: Option<String>,
    pub override_provider: Option<String>,
    pub override_model: Option<String>,
    pub override_reasoning_effort: Option<String>,
    pub override_persona: Option<String>,
    pub note: Option<String>,
}

impl TicketRoutingOverride {
    pub fn is_any_set(&self) -> bool {
        self.override_agent.is_some()
            || self.override_provider.is_some()
            || self.override_model.is_some()
            || self.override_reasoning_effort.is_some()
            || self.override_persona.is_some()
    }
}

pub(super) fn load_ticket_override(j: &Journal, issue_id: i64) -> Option<TicketRoutingOverride> {
    j.db.query_row(
        "SELECT override_agent,override_provider,override_model,override_reasoning_effort,override_persona,note
         FROM todo_ticket_routing WHERE issue=?1",
        [issue_id],
        |r| {
            Ok(TicketRoutingOverride {
                override_agent: r.get(0)?,
                override_provider: r.get(1)?,
                override_model: r.get(2)?,
                override_reasoning_effort: r.get(3)?,
                override_persona: r.get(4)?,
                note: r.get(5)?,
            })
        },
    )
    .optional()
    .ok()
    .flatten()
    .filter(TicketRoutingOverride::is_any_set)
}

pub(super) fn save_ticket_override(
    j: &Journal,
    issue_id: i64,
    ov: &TicketRoutingOverride,
    actor_id: &str,
) -> Result<()> {
    j.summary(issue_id)?;
    if !ov.is_any_set() {
        j.db.execute("DELETE FROM todo_ticket_routing WHERE issue=?1", [issue_id])
            .map_err(failure)?;
        return Ok(());
    }
    j.db.execute(
        "INSERT INTO todo_ticket_routing(
           issue,override_agent,override_provider,override_model,override_reasoning_effort,override_persona,note,updated_by,updated_ms
         ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
         ON CONFLICT(issue) DO UPDATE SET
           override_agent=excluded.override_agent,
           override_provider=excluded.override_provider,
           override_model=excluded.override_model,
           override_reasoning_effort=excluded.override_reasoning_effort,
           override_persona=excluded.override_persona,
           note=excluded.note,
           updated_by=excluded.updated_by,
           updated_ms=excluded.updated_ms",
        params![
            issue_id,
            ov.override_agent,
            ov.override_provider,
            ov.override_model,
            ov.override_reasoning_effort,
            ov.override_persona,
            ov.note,
            actor_id,
            now(),
        ],
    )
    .map_err(failure)?;
    Ok(())
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct TaskDemands {
    pub task_family: String,
    pub complexity: String,
    pub recommended_tier: &'static str,
    pub recommended_effort: &'static str,
    pub prior_failures: i64,
    pub prior_reworks: i64,
    pub escalated: bool,
    pub escalated_from: Option<String>,
}

fn contains_any(hay: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| hay.contains(n))
}

fn bump_effort(eff: &'static str, steps: usize) -> &'static str {
    let ladder = ["low", "medium", "high", "xhigh"];
    let cur = ladder.iter().position(|&e| e == eff).unwrap_or(1);
    ladder[(cur + steps).min(ladder.len() - 1)]
}

fn bump_tier(tier: &'static str, steps: usize) -> &'static str {
    let ladder = ["economical", "standard", "deep"];
    let cur = ladder.iter().position(|&t| t == tier).unwrap_or(1);
    ladder[(cur + steps).min(ladder.len() - 1)]
}

pub(super) fn classify_issue_family_and_complexity(
    j: &Journal,
    issue_id: i64,
    role: &str,
) -> (String, String) {
    let d = classify_task_demands(j, issue_id, role);
    (d.task_family, d.complexity)
}

pub(super) fn classify_task_demands(j: &Journal, issue_id: i64, role: &str) -> TaskDemands {
    let summary = j.summary(issue_id).unwrap_or_default();
    let title = summary["title"].as_str().unwrap_or("").to_ascii_lowercase();
    let priority = summary["priority"]
        .as_str()
        .unwrap_or("normal")
        .to_ascii_lowercase();
    let desc: String =
        j.db.query_row(
            "SELECT COALESCE(description,'') FROM todo_tickets WHERE issue=?1",
            [issue_id],
            |r| r.get::<_, String>(0),
        )
        .unwrap_or_default()
        .to_ascii_lowercase();
    let labels_vec: Vec<String> = summary["labels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(|s| s.to_ascii_lowercase()))
        .collect();
    let combined = format!("{title} {desc} {}", labels_vec.join(" "));
    let is_review = matches!(
        role,
        "review" | "reviewer" | "supervisor_review" | "orchestrator"
    );

    let (family, base_comp, mut rec_tier, mut rec_eff) = if contains_any(
        &combined,
        &[
            "race",
            "deadlock",
            "concurrency",
            "concurrent",
            "timing",
            "flock",
            "atomic",
            "synchronization",
            "async lock",
        ],
    ) {
        ("concurrency", "high", "deep", "high")
    } else if contains_any(
        &combined,
        &[
            "architecture",
            "architectural",
            "consensus",
            "protocol",
            "distributed",
            "cryptograph",
            "ambiguous",
            "redesign",
        ],
    ) {
        ("architecture", "high", "deep", "high")
    } else if contains_any(
        &combined,
        &[
            "investigate",
            "forensic",
            "root cause",
            "corrupt",
            "security",
            "adversarial",
            "hardening",
            "vulnerability",
        ],
    ) {
        ("investigation", "high", "deep", "high")
    } else if is_review {
        if matches!(priority.as_str(), "critical" | "high")
            || contains_any(&combined, &["security", "architecture", "race", "gate"])
        {
            ("review", "high", "deep", "high")
        } else {
            ("review", "medium", "standard", "medium")
        }
    } else if contains_any(
        &combined,
        &[
            "inventory",
            "triage",
            "catalog list",
            "status check",
            "audit list",
        ],
    ) {
        ("inventory", "low", "economical", "low")
    } else if contains_any(
        &combined,
        &[
            "doc",
            "docs",
            "readme",
            "glossary",
            "help page",
            "typo",
            "comment",
            "wording",
        ],
    ) && !contains_any(&combined, &["schema", "migration", "ffi", "sqlite"])
    {
        ("documentation", "low", "economical", "low")
    } else if contains_any(
        &combined,
        &[
            "lint",
            "format",
            "repeatable check",
            "isolated",
            "cleanup",
            "rename",
        ],
    ) && priority != "critical"
    {
        ("isolated_check", "low", "economical", "low")
    } else if matches!(priority.as_str(), "critical" | "urgent") {
        ("implementation", "high", "deep", "high")
    } else if priority == "low" {
        ("implementation", "low", "economical", "medium")
    } else {
        ("implementation", "medium", "standard", "medium")
    };

    let prior_failures: i64 = j
        .db
        .query_row(
            "SELECT COUNT(*) FROM todo_runs WHERE issue=?1 AND status IN ('retry','failed','blocked')",
            [issue_id],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
        + j.db
            .query_row(
                "SELECT COUNT(*) FROM todo_attempts a WHERE issue=?1 AND outcome='failed'
                 AND NOT EXISTS (SELECT 1 FROM todo_runs r WHERE r.run=a.run
                   AND r.status IN ('retry','failed','blocked'))",
                [issue_id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0);

    let prior_reworks: i64 = j
        .db
        .query_row(
            "SELECT COUNT(*) FROM issue_events WHERE issue=?1 AND state='Rework' AND action='state'",
            [issue_id],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
        .max(
            j.db.query_row(
                "SELECT COALESCE(SUM(rework_count),0) FROM todo_attempts WHERE issue=?1",
                [issue_id],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0),
        );

    let prev_desc: Option<String> = j
        .db
        .query_row(
            "SELECT COALESCE(harness,'agent') || ' (' || COALESCE(provider,'unknown') || '/' || COALESCE(resolved_model,'unknown') || '@' || COALESCE(reasoning_effort,'default') || ')'
             FROM todo_attempts WHERE issue=?1 ORDER BY attempt_id DESC LIMIT 1",
            [issue_id],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .ok()
        .flatten()
        .or_else(|| {
            j.db.query_row("SELECT agent FROM todo_runs WHERE issue=?1 ORDER BY run DESC LIMIT 1", [issue_id], |r| r.get(0))
                .optional()
                .ok()
                .flatten()
        });

    let steps = (prior_failures + prior_reworks).max(0) as usize;
    let escalated = steps > 0;
    let mut complexity = base_comp.to_string();
    let escalated_from = if escalated {
        rec_tier = bump_tier(rec_tier, steps);
        rec_eff = bump_effort(rec_eff, steps);
        if steps >= 1 && complexity == "low" {
            complexity = "medium".into();
        } else if steps >= 2 {
            complexity = "high".into();
        }
        Some(format!(
            "{} after {} failure(s) / {} rework(s)",
            prev_desc.unwrap_or_else(|| "previous_attempt".into()),
            prior_failures,
            prior_reworks
        ))
    } else {
        None
    };

    TaskDemands {
        task_family: family.into(),
        complexity,
        recommended_tier: rec_tier,
        recommended_effort: rec_eff,
        prior_failures,
        prior_reworks,
        escalated,
        escalated_from,
    }
}

/// Representative configured pool shared by routing regression tests.
#[cfg(test)]
pub(super) fn default_multi_provider_pool() -> Vec<pool::PoolEntry> {
    vec![
        pool::PoolEntry {
            name: "google-flash".into(),
            harness: Some("agy".into()),
            runner: Some(pool::RunnerKind::Native),
            provider: Some("google".into()),
            model: Some("gemini-2.5-flash".into()),
            reasoning_effort: Some("low".into()),
            cost_tier: Some("economical".into()),
            quota_pool: Some("google-default".into()),
            roles: vec![pool::HarnessRole::Worker],
            strengths: vec![
                "inventory".into(),
                "documentation".into(),
                "isolated_check".into(),
            ],
            ..Default::default()
        },
        pool::PoolEntry {
            name: "openai-codex-standard".into(),
            harness: Some("codex".into()),
            runner: Some(pool::RunnerKind::Native),
            provider: Some("openai".into()),
            model: Some("gpt-5-codex".into()),
            reasoning_effort: Some("medium".into()),
            cost_tier: Some("standard".into()),
            quota_pool: Some("openai-default".into()),
            roles: vec![pool::HarnessRole::Worker, pool::HarnessRole::Reviewer],
            strengths: vec!["implementation".into(), "review".into()],
            ..Default::default()
        },
        pool::PoolEntry {
            name: "google-pro-deep".into(),
            harness: Some("agy".into()),
            runner: Some(pool::RunnerKind::Native),
            provider: Some("google".into()),
            model: Some("gemini-2.5-pro".into()),
            reasoning_effort: Some("high".into()),
            cost_tier: Some("deep".into()),
            quota_pool: Some("google-default".into()),
            roles: vec![
                pool::HarnessRole::Worker,
                pool::HarnessRole::Reviewer,
                pool::HarnessRole::Orchestrator,
            ],
            strengths: vec![
                "architecture".into(),
                "concurrency".into(),
                "investigation".into(),
                "review".into(),
            ],
            ..Default::default()
        },
        pool::PoolEntry {
            name: "openai-codex-high".into(),
            harness: Some("codex".into()),
            runner: Some(pool::RunnerKind::Native),
            provider: Some("openai".into()),
            model: Some("gpt-5-codex".into()),
            reasoning_effort: Some("high".into()),
            cost_tier: Some("deep".into()),
            quota_pool: Some("openai-default".into()),
            roles: vec![
                pool::HarnessRole::Worker,
                pool::HarnessRole::Reviewer,
                pool::HarnessRole::Orchestrator,
            ],
            strengths: vec![
                "concurrency".into(),
                "architecture".into(),
                "investigation".into(),
                "review".into(),
            ],
            ..Default::default()
        },
    ]
}
