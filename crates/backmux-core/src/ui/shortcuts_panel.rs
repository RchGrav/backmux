//! `?` keyboard shortcuts panel toggled when the input box is empty.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::input_wrap::{char_display_width, display_width};

/// Toggleable keyboard shortcut reference rendered above the input box.
#[derive(Debug, Default, Clone)]
pub struct ShortcutsPanel {
    open: bool,
}

const LEFT_ITEMS: &[(&str, &str)] = &[
    ("Ctrl-A / Ctrl-E", "Line start / end"),
    ("Alt-B / Alt-F", "Word back / forward"),
    ("Ctrl-K / Ctrl-U", "Kill to end / start"),
    ("Ctrl-W / Alt-D", "Kill word back / fwd"),
    ("Ctrl-Y / Alt-Y", "Yank / cycle kill ring"),
    ("Ctrl-_", "Undo last edit"),
    ("Ctrl-P / Ctrl-N", "Up / Down"),
    ("Ctrl-J / \\+Enter", "Insert newline"),
    ("Ctrl-R", "Reverse history search"),
    ("Ctrl-S", "Stash / restore prompt"),
];

const RIGHT_ITEMS: &[(&str, &str)] = &[
    ("PgUp / PgDn", "Scroll transcript"),
    ("Ctrl-L", "Redraw screen"),
    ("Ctrl-Z", "Suspend (fg to resume)"),
    ("Ctrl-O / Ctrl-G", "Transcript / diff panel"),
    ("Ctrl-T / Shift-Tab", "Take control / mode"),
    ("Ctrl-C / Ctrl-D", "Clear / exit (2x empty)"),
    ("Esc / Esc Esc", "Interrupt / clear input"),
    ("Up (empty) / Ctrl-Enter", "Edit / send queued"),
    ("Alt+1..9", "Answer permission"),
    ("/  .  !  @", "Cmds / Backmux / sh / @"),
    ("?", "Toggle shortcuts"),
];

impl ShortcutsPanel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn toggle(&mut self) {
        self.open = !self.open;
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    /// Handles a key while the shortcuts panel is open. Returns `true` if the
    /// key was consumed (closing on `?`, `Esc`, or `Ctrl-C`).
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Char('?') if !ctrl && !alt => {
                self.open = false;
                true
            }
            KeyCode::Esc => {
                self.open = false;
                true
            }
            KeyCode::Char('c') if ctrl => {
                self.open = false;
                true
            }
            _ => {
                self.open = false;
                false
            }
        }
    }

    /// Renders the compact shortcuts panel fitted to `width` columns.
    pub fn render_lines(&self, width: u16) -> Vec<Line<'static>> {
        let max_w = usize::from(width.max(20));
        let heading = Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD);
        let key_style = Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD);
        let dim = Style::default().fg(Color::DarkGray);

        let mut lines = vec![Line::from(vec![
            Span::styled("Keyboard shortcuts", heading),
            Span::styled("  (? or Esc to close)", dim),
        ])];

        if max_w >= 76 {
            let col_w = (max_w - 2) / 2;
            let rows = LEFT_ITEMS.len().max(RIGHT_ITEMS.len());
            for i in 0..rows {
                let mut spans = Vec::new();
                if let Some((k, d)) = LEFT_ITEMS.get(i) {
                    push_cell(&mut spans, k, d, 18, col_w, key_style);
                } else {
                    spans.push(Span::raw(" ".repeat(col_w)));
                }
                spans.push(Span::styled("  ", dim));
                if let Some((k, d)) = RIGHT_ITEMS.get(i) {
                    push_cell(&mut spans, k, d, 23, max_w - col_w - 2, key_style);
                }
                lines.push(Line::from(spans));
            }
        } else {
            for (k, d) in LEFT_ITEMS.iter().chain(RIGHT_ITEMS.iter()) {
                let mut spans = Vec::new();
                push_cell(&mut spans, k, d, 20, max_w, key_style);
                lines.push(Line::from(spans));
            }
        }
        lines
    }
}

fn push_cell(
    spans: &mut Vec<Span<'static>>,
    key: &str,
    desc: &str,
    key_col: usize,
    cell_w: usize,
    key_style: Style,
) {
    let kw = key_col.min(cell_w);
    let shown_key = pad_or_trunc(key, kw);
    let used_k = display_width(&shown_key);
    spans.push(Span::styled(shown_key, key_style));
    let rem = cell_w.saturating_sub(used_k);
    if rem == 0 {
        return;
    }
    let shown_desc = pad_or_trunc(&format!(" {desc}"), rem);
    spans.push(Span::raw(shown_desc));
}

fn pad_or_trunc(text: &str, width: usize) -> String {
    let w = display_width(text);
    if w == width {
        return text.to_string();
    }
    if w < width {
        let mut s = String::with_capacity(text.len() + (width - w));
        s.push_str(text);
        for _ in 0..(width - w) {
            s.push(' ');
        }
        return s;
    }
    if width == 0 {
        return String::new();
    }
    if width == 1 {
        return "…".to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let cw = char_display_width(c);
        if used + cw > width - 1 {
            break;
        }
        out.push(c);
        used += cw;
    }
    out.push('…');
    while used + 1 < width {
        out.push(' ');
        used += 1;
    }
    out
}
