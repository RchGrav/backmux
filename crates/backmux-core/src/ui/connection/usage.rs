//! Navigate a fixed view of the journal. A refresh starts a new view.
use super::{Browser, Page};
use crate::{
    api::{Application, HistoryCursor, HistoryPage, InferenceHistory},
    ui::{
        format_ui::{price, sanitize_agent_text as clean},
        input_wrap::display_width,
        menu_render::truncate_width,
        session_mgr::{format_relative_time, now_ms},
    },
};
use crossterm::event::KeyCode;
use ratatui::{
    style::{Color, Modifier, Style},
    text::Line,
};
use serde_json::Value;

const COUNT: usize = 32;

pub(super) struct Usage {
    history: InferenceHistory,
    previous: Vec<Option<HistoryCursor>>,
    page: HistoryPage,
}

impl Browser {
    pub(super) fn open_usage(&mut self) {
        self.index = 0;
        self.page = Page::Usage;
        self.usage = Application::new(self.store.clone())
            .usage_history()
            .and_then(|history| {
                let page = history.page(None, COUNT)?;
                Ok(Usage {
                    history,
                    page,
                    previous: vec![None],
                })
            })
            .map_err(|e| self.note = e)
            .ok();
    }

    pub(super) fn navigate_usage(&mut self, k: KeyCode) {
        use KeyCode::*;
        let Some(usage) = self.usage.as_mut() else {
            return;
        };
        let last = usage.page.rows.len().saturating_sub(1);
        let target = match k {
            Home => {
                self.index = 0;
                return;
            }
            End => {
                self.index = last;
                return;
            }
            Up if self.index > 0 => {
                self.index -= 1;
                return;
            }
            Down if self.index < last => {
                self.index += 1;
                return;
            }
            Down | PageDown => {
                let Some(cursor) = usage.page.next else {
                    self.index = last;
                    return;
                };
                Some(cursor)
            }
            Up | PageUp if usage.previous.len() > 1 => usage.previous[usage.previous.len() - 2],
            Up | PageUp => {
                self.index = 0;
                return;
            }
            _ => return,
        };
        match usage.history.page(target, COUNT) {
            Ok(page) if page.rows.is_empty() => usage.page.next = None,
            Ok(page) => {
                self.index = 0;
                if matches!(k, Up | PageUp) {
                    usage.previous.pop();
                    if k == Up {
                        self.index = page.rows.len() - 1;
                    }
                } else {
                    usage.previous.push(target);
                }
                usage.page = page;
            }
            Err(message) => self.note = message,
        }
    }
}

fn field(v: &Value) -> String {
    clean(v.as_str().unwrap_or("—")).replace('\n', " ")
}
fn count(v: &Value) -> String {
    v.as_u64()
        .map(|n| n.to_string())
        .unwrap_or_else(|| "—".into())
}

impl Usage {
    pub(super) fn title(&self) -> String {
        format!("Inference usage · page {}", self.previous.len())
    }
    pub(super) fn lines(
        &self,
        selected: usize,
        width: usize,
        height: usize,
    ) -> (Vec<Line<'static>>, Vec<Line<'static>>) {
        let mut detail = Vec::new();
        let mut rows = Vec::new();
        let accent = Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD);
        let now = now_ms();
        let fit = |s: &str| truncate_width(s, width);
        for (i, u) in self.page.rows.iter().enumerate() {
            let provider = field(&u["provider"]);
            let model = field(&u["model"]);
            let mode = if u["offline"] == true {
                "offline"
            } else {
                "live"
            };
            let time = u["time"]
                .as_u64()
                .map(|t| format_relative_time(t.saturating_mul(1000), now))
                .unwrap_or_else(|| "—".into());
            let cost = match (u["offline"] == true, u["usd"].as_f64()) {
                (true, _) => "offline".into(),
                (_, None) => "unpriced".into(),
                (_, Some(usd)) if u["estimated"] == true => format!("{} est.", price(Some(usd))),
                (_, Some(usd)) => price(Some(usd)),
            };
            let amount = format!("{} in · {} out", count(&u["input"]), count(&u["output"]));
            let label = if width >= 60 {
                format!("{mode:<7} {provider} · {model}")
            } else {
                format!("{mode:<7} {model}")
            };
            let tail = if width >= 74 {
                format!("{amount} · {cost}")
            } else {
                time.clone()
            };
            let room = width.saturating_sub(display_width(&tail) + 4);
            let name = truncate_width(&label, room);
            let mark = if i == selected { "▸ " } else { "  " };
            let line = format!(
                "{mark}{name}{}  {tail}",
                " ".repeat(room.saturating_sub(display_width(&name)))
            );
            rows.push(Line::styled(
                fit(&line),
                if i == selected {
                    accent
                } else {
                    Style::default()
                },
            ));
            if i == selected {
                let id = field(&u["session"]);
                let kind = if id.starts_with("eval-") {
                    "Test"
                } else {
                    "Broker"
                };
                if height >= 8 {
                    detail.push(Line::from(fit(&format!(" {kind} {id} · {time}"))));
                }
                if height >= 7 {
                    detail.push(Line::from(fit(&format!(" {provider} · {model}"))));
                }
                let actual = field(&u["reported_model"]);
                if height >= 10 && actual != "—" && actual != model {
                    detail.push(Line::from(fit(&format!(" Reported model · {actual}"))));
                }
                detail.push(Line::styled(fit(&format!(" {amount} · {cost}")), accent));
            }
        }
        (rows, detail)
    }
}
