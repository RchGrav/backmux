//! Rendering for the floating Backmux Web & ACME Server panel (80x24 and 120x40).
use super::{
    Field, RenderedWeb, Span, WebPanel, ROLE_ACCENT, ROLE_DIM, ROLE_ERR, ROLE_KEY, ROLE_NORMAL,
    ROLE_OK, ROLE_SELECTED, ROLE_WARN,
};
use crate::web::manage::local_base_url;
use crate::web::state::{now_unix, CertSlotStatus};

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else if max <= 3 {
        s.chars().take(max).collect()
    } else {
        let mut out: String = s.chars().take(max - 1).collect();
        out.push('…');
        out
    }
}

fn clip_tail(prefix: &str, path: &str, max: usize) -> String {
    let full = format!("{prefix}{path}");
    if full.chars().count() <= max {
        return full;
    }
    let avail = max.saturating_sub(prefix.chars().count() + 1);
    if avail == 0 {
        return clip(&full, max);
    }
    let chars: Vec<char> = path.chars().collect();
    let tail: String = chars[chars.len().saturating_sub(avail)..].iter().collect();
    format!("{prefix}…{tail}")
}

fn fmt_remaining(secs: u64) -> String {
    if secs >= 86_400 {
        format!("{}d {}h", secs / 86_400, (secs % 86_400) / 3600)
    } else if secs >= 3600 {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    } else {
        format!("{}m", secs / 60)
    }
}

fn cert_line(label: &str, slot: &CertSlotStatus, max: usize) -> (String, u8) {
    if !slot.enabled {
        return (format!("  {label:<5} off"), ROLE_DIM);
    }
    let exp = slot
        .remaining_secs
        .map(fmt_remaining)
        .unwrap_or_else(|| "pending".into());
    let ari = match (slot.ari_window_start_unix, slot.ari_window_end_unix) {
        (Some(s), Some(_e)) => {
            let delta = s.saturating_sub(now_unix());
            if delta <= 0 {
                " ARI:now".into()
            } else {
                format!(" ARI:{}", fmt_remaining(delta as u64))
            }
        }
        _ => String::new(),
    };
    let last = slot
        .last_result
        .as_deref()
        .map(|r| format!("  last:{r}"))
        .unwrap_or_default();
    let role = if slot.last_result.as_deref() == Some("ok")
        || slot.last_result.as_deref() == Some("cached")
    {
        ROLE_OK
    } else if slot.last_result.is_some() {
        ROLE_WARN
    } else {
        ROLE_NORMAL
    };
    (clip(&format!("  {label:<5} exp:{exp}{ari}{last}"), max), role)
}

impl WebPanel {
    pub fn render(&mut self, rows: usize, cols: usize) -> RenderedWeb {
        self.last_rows = rows.max(1);
        self.last_cols = cols.max(1);
        let w = cols.max(20);
        let mut out = RenderedWeb {
            title: "Server — Web & ACME".into(),
            title_right: if self.status.running {
                format!("PID {}", self.status.pid.unwrap_or(0))
            } else {
                "Stopped".into()
            },
            cursor_row: -1,
            cursor_col: -1,
            cursor_visible: false,
            ..Default::default()
        };

        let mut r: usize = 0;
        let push = |out: &mut RenderedWeb, row: usize, text: String, role: u8| {
            if row < rows {
                out.spans.push(Span {
                    text,
                    role,
                    row: row as u16,
                });
            }
        };

        // Row 0: Service status + clean URL
        let state_txt = if self.status.running {
            format!("● Running (PID {})", self.status.pid.unwrap_or(0))
        } else {
            "○ Stopped".into()
        };
        let state_role = if self.status.running { ROLE_OK } else { ROLE_DIM };
        let url = local_base_url(&self.status, &self.config);
        push(&mut out, r, clip(&format!(" {state_txt}  {url}"), w), state_role);
        r += 1;

        // Row 1: Action buttons bar
        if r < rows {
            let btns = if self.status.running {
                " [s] Stop  [R] Restart  [o] Open  [n] Renew  [r] Refresh"
            } else {
                " [s] Start  [o] Open  [m] Mode  [a] ACME  [r] Refresh"
            };
            push(&mut out, r, clip(btns, w), ROLE_KEY);
            r += 1;
        }

        // Editable config rows
        for (idx, &field) in Field::ALL.iter().enumerate() {
            if r + 3 >= rows {
                break;
            }
            let selected = idx == self.sel;
            let val = if self.editing == Some(field) {
                format!("{}_", self.edit_buf)
            } else {
                let v = self.field_value(field);
                if v.is_empty() {
                    "(unset)".into()
                } else {
                    v
                }
            };
            let prefix = if selected { "▸" } else { " " };
            let line = format!("{prefix} {:<11} {}", field.label(), val);
            let role = if self.editing == Some(field) {
                ROLE_ACCENT
            } else if selected {
                ROLE_SELECTED
            } else {
                ROLE_NORMAL
            };
            let clipped = clip(&line, w);
            if self.editing == Some(field) {
                out.cursor_visible = true;
                out.cursor_row = r as i16;
                out.cursor_col = (14 + self.edit_buf.chars().count()).min(w.saturating_sub(1)) as i16;
            }
            push(&mut out, r, clipped, role);
            r += 1;
        }

        // Certificate status lines (when space permits)
        if r + 2 < rows {
            let (ip_line, ip_role) = cert_line("IP", &self.status.ip_cert, w);
            push(&mut out, r, ip_line, ip_role);
            r += 1;
            let (fq_line, fq_role) = cert_line("FQDN", &self.status.fqdn_cert, w);
            push(&mut out, r, fq_line, fq_role);
            r += 1;
        }

        // Token FILE PATH only (never secret contents!); keep filename visible when clipped.
        if r + 1 < rows {
            let tok_path = self
                .status
                .operator_token_path
                .clone()
                .unwrap_or_else(|| self.store_dir.join("web/operator.token").display().to_string());
            push(&mut out, r, clip_tail("  Token file: ", &tok_path, w), ROLE_DIM);
            r += 1;
        }

        // Live project Todo summary
        if r + 1 < rows && self.todo_summary.is_object() {
            let proj = self.todo_summary["project"].as_str().unwrap_or("project");
            let sup = if self.todo_summary["supervisor_active"].as_bool() == Some(true) {
                "sup:on"
            } else {
                "sup:off"
            };
            let todo_n = self.todo_summary["counts"]["Todo"].as_i64().unwrap_or(0);
            let prog_n = self.todo_summary["counts"]["In Progress"].as_i64().unwrap_or(0);
            let rev_n = self.todo_summary["counts"]["Human Review"].as_i64().unwrap_or(0);
            push(
                &mut out,
                r,
                clip(
                    &format!("  Todo ({proj}): {todo_n} Todo  {prog_n} Active  {rev_n} Review  {sup}"),
                    w,
                ),
                ROLE_ACCENT,
            );
            r += 1;
        }

        // Footer hint pinned to bottom row
        let _ = r;
        let footer = if self.editing.is_some() {
            " Enter Save  Esc Cancel"
        } else {
            " j/k Move  e/Enter Edit  s Start/Stop  o Open  n Renew  q Close"
        };
        if rows > 0 {
            let last_role = if self.notice.as_deref().is_some_and(|s| s.contains("fail") || s.contains("Invalid")) {
                ROLE_ERR
            } else {
                ROLE_DIM
            };
            push(&mut out, rows - 1, clip(footer, w), last_role);
        }
        out
    }
}
