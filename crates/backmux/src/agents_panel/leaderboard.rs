//! Read-only off-thread Persona & Coin Leaderboard view for `AgentsPanel` (#160).
//!
//! Queries `PersonaStore::open_readonly` on `AgentsWorker` so opening or
//! refreshing `AgentsView::Leaderboard` never blocks the compositor thread
//! and never creates directories or SQLite files on an empty store.

use crate::changes_inbox::{CellRole, InboxSpan, RenderedInbox};
use crate::personas::{
    store::PersonaStore,
    PersonaAccount, PersonaStatus,
};
use std::path::Path;

use super::render::{footer_hints, pad, plain, wrap_prefixed};
use super::AgentsPanel;

pub fn load_leaderboard_rows(store_dir: &Path) -> Vec<PersonaAccount> {
    let Ok(Some(store)) = PersonaStore::open_readonly(store_dir) else {
        return Vec::new();
    };
    store.leaderboard(false, false, false, 200).unwrap_or_default()
}

fn status_label(status: &PersonaStatus) -> &'static str {
    match status {
        PersonaStatus::Active => "Active",
        PersonaStatus::Eligible => "Eligible",
        PersonaStatus::Retired => "Retired",
        PersonaStatus::ConsolidatedInto(_) => "Merged",
    }
}

fn format_persona_team(p: &PersonaAccount) -> String {
    match p.team_name.as_deref().filter(|s| !s.is_empty()) {
        Some(team) => match p.team_emblem.as_deref().filter(|s| !s.is_empty()) {
            Some(emblem) => format!("{} [{emblem} {team}]", p.display_name),
            None => format!("{} [{team}]", p.display_name),
        },
        None => p.display_name.clone(),
    }
}

impl AgentsPanel {
    pub(super) fn selected_leaderboard_summary(&self) -> String {
        let Some(p) = self.leaderboard_rows.get(self.selected) else {
            return "Persistent Agent Coin Leaderboard (global earned rank · retired 0-coin personas preserved).".into();
        };
        let team_part = match p.team_name.as_deref().filter(|s| !s.is_empty()) {
            Some(t) => format!(
                " · Team {} {}",
                p.team_emblem.as_deref().unwrap_or("★"),
                t
            ),
            None => String::new(),
        };
        format!(
            "{} ({}){} · {} bal / {} earned / {} gifted · {} tkts · {} comm · {} returns · heat {}",
            p.display_name,
            p.persona_id,
            team_part,
            p.coin_balance,
            p.lifetime_earned_coins,
            p.gifted_coins_received,
            p.completed_tickets,
            p.supervisor_commendations,
            p.reincarnations,
            p.recency_heat,
        )
    }

    pub(super) fn render_leaderboard(
        &self,
        mut rows: Vec<Vec<InboxSpan>>,
        body_rows: usize,
        body_cols: usize,
        w: usize,
    ) -> RenderedInbox {
        let wide = body_cols >= 92;
        if wide {
            let rk_w = 4;
            let st_w = 8;
            let num_w = 6; // BAL, EARN, GIFT, RET, TKT, COMM (6 * 7 = 42)
            let name_w = body_cols
                .saturating_sub(rk_w + st_w + 6 * (num_w + 1) + 4)
                .max(14);
            rows.push(plain(
                CellRole::Accent,
                format!(
                    " {} {} {:>nw$} {:>nw$} {:>nw$} {:>nw$} {:>nw$} {:>nw$} {}",
                    pad("#", rk_w),
                    pad("PERSONA / TEAM", name_w),
                    "BAL",
                    "EARN",
                    "GIFT",
                    "RET",
                    "TKTS",
                    "COMM",
                    pad("STATUS", st_w),
                    nw = num_w,
                ),
            ));
            self.fill_leaderboard_rows(&mut rows, body_rows, body_cols, |rank, p| {
                format!(
                    "{} {} {:>nw$} {:>nw$} {:>nw$} {:>nw$} {:>nw$} {:>nw$} {}",
                    pad(&format!("#{rank}"), rk_w),
                    pad(&format_persona_team(p), name_w),
                    p.coin_balance,
                    p.lifetime_earned_coins,
                    p.gifted_coins_received,
                    p.reincarnations,
                    p.completed_tickets,
                    p.supervisor_commendations,
                    pad(status_label(&p.status), st_w),
                    nw = num_w,
                )
            });
        } else {
            let rk_w = 3;
            let st_w = 8;
            let stats_w = 17.min(body_cols / 3);
            let name_w = body_cols
                .saturating_sub(rk_w + stats_w + st_w + 5)
                .max(8);
            rows.push(plain(
                CellRole::Accent,
                format!(
                    " {} {} {} {}",
                    pad("#", rk_w),
                    pad("PERSONA/TEAM", name_w),
                    pad("BAL/EARN/TKT", stats_w),
                    pad("STATUS", st_w),
                ),
            ));
            self.fill_leaderboard_rows(&mut rows, body_rows, body_cols, |rank, p| {
                let compact_stats = format!(
                    "{}c/{}e/{}t",
                    p.coin_balance, p.lifetime_earned_coins, p.completed_tickets
                );
                format!(
                    "{} {} {} {}",
                    pad(&format!("{rank}"), rk_w),
                    pad(&format_persona_team(p), name_w),
                    pad(&compact_stats, stats_w),
                    pad(status_label(&p.status), st_w),
                )
            });
        }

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
            pad(&format!(" {}", self.selected_leaderboard_summary()), body_cols)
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
            title: "Agents · Coin Leaderboard".into(),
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
                rows.push(plain(CellRole::Dim, "  Loading agent coin leaderboard…"));
            } else {
                rows.push(plain(
                    CellRole::Normal,
                    "  No persistent agent personas recorded yet.",
                ));
                rows.push(plain(
                    CellRole::Dim,
                    "  Launch an agent harness or complete supervised Todo tickets to earn coins.",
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
                let role = if sel { CellRole::Selected } else { CellRole::Normal };
                let mark = if sel { "▸" } else { " " };
                let line = format!("{mark}{}", fmt_row(idx + 1, p));
                rows.push(plain(
                    role,
                    pad(&line, body_cols).trim_end().to_string(),
                ));
            }
        }
        while rows.len() + footer_rows < body_rows {
            rows.push(plain(CellRole::Normal, ""));
        }
    }
}
