//! Screen layout and widget rendering for the Backmux primary-screen interface.

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};
use ratatui::Frame;

use super::agent_picker::{
    render_agent_picker, render_install_prompt, AgentPicker, InstallPrompt,
};
use super::commands::TranscriptEntry;
use super::complete::{render_file_complete, FileComplete};
use super::diff_files::SessionDiffs;
use super::diff_panel::DiffPanel;
use super::diff_view::render_diff_panel;
use super::input::InputState;
use super::menu::{render_command_menu, CommandMenu};
use super::status::{render_status_line, StatusState};
use super::wizard::Wizard;
use super::wizard_view::{render_offer, render_wizard, wizard_height};

/// Optional inline popup rendered above the top horizontal input rule.
pub enum InlinePopup<'a> {
    None,
    CommandMenu(&'a CommandMenu),
    FileComplete(&'a FileComplete),
    /// The one-line first-run offer.
    Offer,
    Wizard(&'a Wizard),
    AgentPicker(&'a AgentPicker),
    InstallPrompt(&'a InstallPrompt),
    /// Rows that each fit the width: the agent's text still arriving, or
    /// the reasoning panel.
    Lines(Vec<Line<'static>>),
    /// The diff panel and the rows it needs.
    Diff(&'a DiffPanel, &'a SessionDiffs, usize),
}

impl InlinePopup<'_> {
    pub fn desired_height(&self, max_rows: u16) -> u16 {
        match self {
            InlinePopup::None => 0,
            InlinePopup::CommandMenu(menu) => menu.desired_height(max_rows),
            InlinePopup::FileComplete(comp) => comp.desired_height(max_rows),
            InlinePopup::Offer => max_rows.min(1),
            InlinePopup::Wizard(w) => wizard_height(w, max_rows),
            InlinePopup::AgentPicker(p) => p.desired_height(max_rows),
            InlinePopup::InstallPrompt(p) => p.desired_height(max_rows),
            InlinePopup::Lines(lines) => (lines.len() as u16).min(max_rows),
            InlinePopup::Diff(_, _, rows) => (*rows).min(max_rows as usize) as u16,
        }
    }
}

/// Welcome banner details printed on startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WelcomeInfo {
    pub version: String,
    pub cwd: String,
}

/// Builds the welcome lines printed into the primary screen on start.
pub fn welcome_lines(info: &WelcomeInfo) -> Vec<Line<'static>> {
    let title = if info.version.is_empty() {
        "Backmux".to_string()
    } else {
        format!("Backmux {}", info.version)
    };
    vec![
        Line::from(Span::styled(
            title,
            Style::default().add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            info.cwd.clone(),
            Style::default().fg(Color::Cyan),
        )),
        Line::from(Span::styled(
            "/ for commands · ! to run a shell command · /exit to quit",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(""),
    ]
}

/// Converts transcript entries into styled ratatui lines for `insert_before`,
/// with a blank line after them.
pub fn entries_to_lines(entries: &[TranscriptEntry]) -> Vec<Line<'static>> {
    let mut lines = session_lines(entries);
    if !lines.is_empty() {
        lines.push(Line::from(""));
    }
    lines
}

/// Converts transcript entries into styled lines with nothing added: the
/// agent's session prints its text as it arrives.
pub fn session_lines(entries: &[TranscriptEntry]) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for entry in entries {
        match entry {
            TranscriptEntry::UserMessage(text) => {
                for (idx, part) in text.split('\n').enumerate() {
                    let prefix = if idx == 0 { "> " } else { "  " };
                    lines.push(Line::from(vec![
                        Span::styled(
                            prefix,
                            Style::default()
                                .fg(Color::Green)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(part.to_string()),
                    ]));
                }
            }
            TranscriptEntry::Notice(text) => {
                lines.push(Line::from(Span::styled(
                    text.clone(),
                    Style::default().fg(Color::Yellow),
                )));
            }
            TranscriptEntry::Heading(text) => {
                lines.push(Line::from(Span::styled(
                    text.clone(),
                    Style::default().add_modifier(Modifier::BOLD),
                )));
            }
            TranscriptEntry::Plain(text) | TranscriptEntry::Agent(text) => {
                lines.push(Line::from(text.clone()));
            }
            TranscriptEntry::Tool(tool) => lines.push(super::tool_view::tool_line(tool)),
            TranscriptEntry::Dim(text) => {
                lines.push(Line::from(Span::styled(
                    text.clone(),
                    Style::default().fg(Color::DarkGray),
                )));
            }
        }
    }
    lines
}

/// Computes how many visual rows `lines` occupy when wrapped to `width` columns.
pub fn wrapped_row_count(lines: &[Line<'_>], width: u16) -> u16 {
    let w = width.max(1) as usize;
    let mut total: usize = 0;
    for line in lines {
        let line_width = line.width();
        let rows = if line_width == 0 {
            1
        } else {
            line_width.div_ceil(w)
        };
        total = total.saturating_add(rows);
    }
    total.min(u16::MAX as usize) as u16
}

/// Renders `lines` into a `Buffer` (used inside `Terminal::insert_before`).
pub fn render_lines_into_buffer(lines: Vec<Line<'static>>, buf: &mut Buffer) {
    let area = buf.area;
    Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .render(area, buf);
}

/// Computes the inline viewport height needed for any active popup, rules,
/// input area, and status line.
pub fn desired_viewport_height(
    input: &InputState,
    popup: &InlinePopup<'_>,
    term_height: u16,
) -> u16 {
    let max_input = term_height.saturating_sub(4).clamp(1, 8) as usize;
    let input_rows = input.line_count().clamp(1, max_input) as u16;
    // top rule (1) + input rows + bottom rule (1) + status line (1)
    let base_rows = input_rows.saturating_add(3);
    // The diff panel may take the pane above the input but 2 rows; other
    // popups take at most 12 rows.
    let max_popup = match popup {
        InlinePopup::Diff(..) => term_height.saturating_sub(base_rows + 2),
        _ => term_height.saturating_sub(base_rows).min(12),
    };
    let popup_rows = popup.desired_height(max_popup);
    base_rows.saturating_add(popup_rows).min(term_height.max(1))
}

/// Renders the inline chrome: optional popup, top rule, multi-line input,
/// bottom rule, and status line.
pub fn render_inline_chrome(
    frame: &mut Frame<'_>,
    input: &InputState,
    status: &StatusState,
    popup: &InlinePopup<'_>,
) {
    let area = frame.area();
    if area.height == 0 || area.width == 0 {
        return;
    }

    let popup_rows = popup.desired_height(area.height.saturating_sub(4));
    let chrome_height = area.height.saturating_sub(popup_rows);
    let input_rows = chrome_height.saturating_sub(3).max(1);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(popup_rows),
            Constraint::Length(1),
            Constraint::Length(input_rows),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(area);

    let mut popup_cursor = None;
    if popup_rows > 0 {
        match popup {
            InlinePopup::None => {}
            InlinePopup::CommandMenu(menu) => render_command_menu(frame, chunks[0], menu),
            InlinePopup::FileComplete(comp) => render_file_complete(frame, chunks[0], comp),
            InlinePopup::Offer => render_offer(frame, chunks[0]),
            InlinePopup::Wizard(w) => popup_cursor = render_wizard(frame, chunks[0], w),
            InlinePopup::AgentPicker(p) => render_agent_picker(frame, chunks[0], p),
            InlinePopup::InstallPrompt(p) => render_install_prompt(frame, chunks[0], p),
            InlinePopup::Diff(panel, diffs, _) => render_diff_panel(frame, chunks[0], panel, diffs),
            InlinePopup::Lines(lines) => {
                let skip = lines.len().saturating_sub(chunks[0].height as usize);
                let shown: Vec<Line<'static>> = lines.iter().skip(skip).cloned().collect();
                frame.render_widget(Paragraph::new(shown), chunks[0]);
            }
        }
    }

    let rule = "─".repeat(area.width as usize);
    let rule_style = Style::default().fg(Color::DarkGray);
    frame.render_widget(Paragraph::new(rule.clone()).style(rule_style), chunks[1]);
    render_input_area(frame, chunks[2], input);
    if let Some(pos) = popup_cursor {
        frame.set_cursor_position(pos);
    }
    if chrome_height >= 3 {
        frame.render_widget(Paragraph::new(rule).style(rule_style), chunks[3]);
    }
    if chrome_height >= 4 {
        render_status_line(frame, chunks[4], status);
    }
}

fn render_input_area(frame: &mut Frame<'_>, area: Rect, input: &InputState) {
    let visible_rows = area.height as usize;
    let (cursor_row, _) = input.cursor();
    let scroll_top = if cursor_row >= visible_rows {
        cursor_row + 1 - visible_rows
    } else {
        0
    };

    let prompt_style = Style::default()
        .fg(Color::Green)
        .add_modifier(Modifier::BOLD);
    let mut rendered = Vec::with_capacity(visible_rows);
    for (idx, line) in input
        .lines()
        .iter()
        .enumerate()
        .skip(scroll_top)
        .take(visible_rows)
    {
        let prefix = if idx == 0 { "> " } else { "  " };
        rendered.push(Line::from(vec![
            Span::styled(prefix, prompt_style),
            Span::raw(line.clone()),
        ]));
    }
    frame.render_widget(Paragraph::new(rendered), area);

    let cursor_y = area.y + (cursor_row.saturating_sub(scroll_top) as u16);
    let prefix_len: u16 = 2;
    let cursor_x = area
        .x
        .saturating_add(prefix_len)
        .saturating_add(input.cursor_char_col() as u16)
        .min(area.x + area.width.saturating_sub(1));
    frame.set_cursor_position(Position::new(cursor_x, cursor_y));
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    #[test]
    fn welcome_contains_version_cwd_and_tips() {
        let lines = welcome_lines(&WelcomeInfo {
            version: "0.9.0".into(),
            cwd: "/tmp/proj".into(),
        });
        let text: String = lines
            .iter()
            .map(|l| l.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("Backmux 0.9.0"));
        assert!(text.contains("/tmp/proj"));
        assert!(text.contains("/ for commands"));
        assert!(text.contains("! to run a shell command"));
        assert!(text.contains("/exit to quit"));
    }

    #[test]
    fn inline_chrome_renders_rules_input_and_status() {
        let backend = TestBackend::new(40, 4);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut input = InputState::new();
        for c in "hi".chars() {
            input.insert_char(c);
        }
        let status = StatusState::default();

        terminal
            .draw(|f| render_inline_chrome(f, &input, &status, &InlinePopup::None))
            .unwrap();

        let buf = terminal.backend().buffer();
        let row_str = |y: u16| -> String {
            (0..40).map(|x| buf[(x, y)].symbol()).collect::<String>()
        };
        assert!(row_str(0).starts_with("────"));
        assert!(row_str(1).starts_with("> hi"));
        assert!(row_str(2).starts_with("────"));
        assert!(row_str(3).starts_with("idle · no agent"));
    }
}
