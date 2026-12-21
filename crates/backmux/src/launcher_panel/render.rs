//! Rendering for the floating Native Agent Launcher panel (`Ctrl-Space /`).
use super::{LauncherFrame, LauncherPanel, LauncherSpan};

const ROLE_NORMAL: u8 = 0;
const ROLE_DIM: u8 = 1;
const ROLE_HEAD: u8 = 2;
const ROLE_SEL: u8 = 3;
const ROLE_KEY: u8 = 10;
const ROLE_OK: u8 = 13;
const ROLE_ERR: u8 = 14;

fn clip_cols(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else if max <= 1 {
        "…".into()
    } else {
        let mut out: String = s.chars().take(max - 1).collect();
        out.push('…');
        out
    }
}

impl LauncherPanel {
    pub fn render(&mut self, body_rows: u16, body_cols: u16) -> LauncherFrame {
        let cols = usize::from(body_cols.max(20));
        let rows = body_rows.max(4);
        let target_label = self
            .selected_machine()
            .map(|m| format!("@{m}"))
            .unwrap_or_else(|| "local".into());
        let title_right = format!("target: {target_label}");
        let mut spans = Vec::new();

        // Row 0: target machine selector.
        let cwd_str = self
            .active_cwd
            .as_deref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| ".".into());
        let hdr = format!(
            " Target: {target_label}  [Tab] switch   cwd: {}",
            clip_cols(&cwd_str, cols.saturating_sub(36))
        );
        spans.push(LauncherSpan {
            row: 0,
            role: ROLE_HEAD,
            text: clip_cols(&hdr, cols),
        });

        // Row 1: compact legend / separator (fits cleanly inside 68-col window).
        spans.push(LauncherSpan {
            row: 1,
            role: ROLE_DIM,
            text: clip_cols(" Shell-hosted CLI + auto-MCP (Enter launch · Tab host · Esc close)", cols),
        });

        // Reserve bottom row for status/message if present.
        let footer_rows = u16::from(self.message.is_some());
        let list_cap = rows.saturating_sub(2 + footer_rows).max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll.saturating_add(list_cap) {
            self.scroll = self.selected + 1 - list_cap;
        }

        for i in 0..list_cap {
            let idx = self.scroll.saturating_add(i);
            let Some(entry) = self.entries.get(usize::from(idx)) else {
                break;
            };
            let selected = idx == self.selected;
            let marker = if selected { "▸ " } else { "  " };
            let status = if entry.is_profile() && entry.is_installed() {
                "profile · MCP"
            } else if entry.is_profile() {
                "profile · missing CLI"
            } else if entry.is_installed() {
                "installed · MCP"
            } else {
                "not on PATH"
            };
            let line = format!("{marker}{:<24} {}", entry.display_name, status);
            let role = if selected {
                ROLE_SEL
            } else if entry.is_profile() {
                ROLE_KEY
            } else if entry.is_installed() {
                ROLE_OK
            } else {
                ROLE_DIM
            };
            spans.push(LauncherSpan {
                row: 2 + i,
                role,
                text: clip_cols(&line, cols),
            });
        }

        if let Some(msg) = &self.message {
            spans.push(LauncherSpan {
                row: rows - 1,
                role: if self.msg_is_err() { ROLE_ERR } else { ROLE_NORMAL },
                text: clip_cols(&format!(" {msg}"), cols),
            });
        }

        LauncherFrame {
            title: "Launch Agent".into(),
            title_right,
            spans,
        }
    }
}
