//! Read-only off-thread Persona Honor Leaderboard view for `AgentsPanel` (#160).
//!
//! Queries `PersonaStore::open_readonly` on `AgentsWorker` so opening or
//! refreshing `AgentsView::Leaderboard` never blocks the compositor thread
//! and never creates directories or SQLite files on an empty store.

use crate::changes_inbox::{CellRole, InboxSpan, RenderedInbox};
use crate::personas::{store::PersonaStore, PersonaAccount, PersonaStatus};
use std::path::Path;

use super::render::{footer_hints, pad, plain, wrap_prefixed};
use super::AgentsPanel;

pub fn load_leaderboard_rows(store_dir: &Path) -> Vec<PersonaAccount> {
    let Ok(Some(store)) = PersonaStore::open_readonly(store_dir) else {
        return Vec::new();
    };
    store
        .leaderboard(false, false, false, 200)
        .unwrap_or_default()
}

fn status_label(status: &PersonaStatus) -> &'static str {
    match status {
        PersonaStatus::Active => "Active",
        PersonaStatus::Eligible => "Eligible",
        PersonaStatus::Retired => "Retired",
        PersonaStatus::ConsolidatedInto(_) => "Merged",
    }
}

fn score(p: &PersonaAccount) -> String {
    p.last_review_score
        .map(|s| format!("{s}/5"))
        .unwrap_or_else(|| "—".into())
}

fn rating(p: &PersonaAccount) -> String {
    p.rating()
        .map(|r| format!("{r:.1}"))
        .unwrap_or_else(|| "—".into())
}

impl AgentsPanel {
    pub(super) fn selected_leaderboard_summary(&self) -> String {
        let Some(p) = self.leaderboard_rows.get(self.selected) else {
            return "Persistent persona review history and verified accomplishments.".into();
        };
        format!(
            "{} · {} · Score: {} · Tickets: {} · Rating: {} · Total Coins: {}",
            p.display_name,
            p.experience_level(),
            score(p),
            p.evaluated_tickets,
            rating(p),
            p.total_coins
        )
    }

    pub(super) fn render_leaderboard(
        &self,
        mut rows: Vec<Vec<InboxSpan>>,
        body_rows: usize,
        body_cols: usize,
        w: usize,
    ) -> RenderedInbox {
        let stats_w = if body_cols >= 92 {
            41
        } else {
            29.min(body_cols.saturating_sub(12))
        };
        let name_w = body_cols.saturating_sub(stats_w + 13).max(5);
        rows.push(plain(
            CellRole::Accent,
            format!(
                " {} {} STATUS",
                pad("PERSONA", name_w),
                pad("SCORE / TICKETS / RATING / COINS", stats_w)
            ),
        ));
        self.fill_leaderboard_rows(&mut rows, body_rows, body_cols, |_, p| {
            let stats = format!(
                "{} / {} / {} / {}",
                score(p),
                p.evaluated_tickets,
                rating(p),
                p.total_coins
            );
            format!(
                "{} {} {}",
                pad(&p.display_name, name_w),
                pad(&stats, stats_w),
                status_label(&p.status)
            )
        });

        let messages = self
            .notice
            .as_deref()
            .map(|note| wrap_prefixed(" ", note, body_cols.saturating_sub(1)))
            .unwrap_or_default();
        for line in messages {
            rows.push(plain(CellRole::Unread, line));
        }
        rows.push(plain(
            CellRole::Dim,
            pad(
                &format!(" {}", self.selected_leaderboard_summary()),
                body_cols,
            )
            .trim_end()
            .to_string(),
        ));
        rows.push(plain(CellRole::Dim, "─".repeat(w.min(body_cols).min(132))));
        let keys: &[(&str, &str)] = if body_cols >= 64 {
            &[
                ("l", "Profiles"),
                ("v", "Pivot"),
                ("Tab", "Changes"),
                ("Esc", "Close"),
            ]
        } else {
            &[("l", "Back"), ("v", "Pivot"), ("Esc", "Close")]
        };
        rows.push(footer_hints(keys));
        RenderedInbox {
            title: "Agents · Honor".into(),
            rows,
        }
    }

    fn fill_leaderboard_rows(
        &self,
        rows: &mut Vec<Vec<InboxSpan>>,
        body_rows: usize,
        body_cols: usize,
        fmt_row: impl Fn(usize, &PersonaAccount) -> String,
    ) {
        let msg_cnt = self
            .notice
            .as_deref()
            .map(|note| wrap_prefixed(" ", note, body_cols.saturating_sub(1)).len())
            .unwrap_or(0);
        let footer_rows = 3 + msg_cnt;
        let vp = body_rows.saturating_sub(2 + footer_rows).max(1);
        let total = self.leaderboard_rows.len();
        if total == 0 {
            rows.push(plain(CellRole::Normal, ""));
            if self.matrix_loading {
                rows.push(plain(CellRole::Dim, "  Loading persona review history…"));
            } else {
                rows.push(plain(
                    CellRole::Normal,
                    "  No persistent agent personas recorded yet.",
                ));
                rows.push(plain(
                    CellRole::Dim,
                    "  Verified Todo reviews record accomplishments here.",
                ));
            }
        } else {
            let start = if total > vp && self.selected >= vp {
                (self.selected + 1 - vp).min(total - vp)
            } else {
                0
            };
            for idx in start..(start + vp).min(total) {
                let p = &self.leaderboard_rows[idx];
                let sel = idx == self.selected;
                let role = if sel {
                    CellRole::Selected
                } else {
                    CellRole::Normal
                };
                let mark = if sel { "▸" } else { " " };
                let line = format!("{mark}{}", fmt_row(idx + 1, p));
                rows.push(plain(role, pad(&line, body_cols).trim_end().to_string()));
            }
        }
        while rows.len() + footer_rows < body_rows {
            rows.push(plain(CellRole::Normal, ""));
        }
    }
}
