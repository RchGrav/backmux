//! Screen layout and widget rendering for the Backmux primary-screen interface.

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Direction, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};
use ratatui::Frame;

use super::agent_picker::{
    render_agent_picker, render_install_prompt, AgentPicker, InstallPrompt,
};
use super::commands::TranscriptEntry;
use super::complete::{render_file_complete, FileComplete};
use super::config_picker::{render_config_picker, ConfigPicker};
use super::diff_files::SessionDiffs;
use super::diff_panel::DiffPanel;
use super::diff_view::render_diff_panel;
use super::format_ui::sanitize_agent_text;
use super::input::InputState;
use super::input_wrap::{max_input_rows, wrap_input, wrap_styled_lines};
use super::menu::{render_command_menu, CommandMenu};
use super::status::{render_status_line, StatusState};
use super::wizard::Wizard;
use super::wizard_view::{render_wizard, wizard_height};

/// Optional inline popup rendered above the working status line and input chrome.
pub enum InlinePopup<'a> {
    None,
    CommandMenu(&'a CommandMenu),
    FileComplete(&'a FileComplete),
    Wizard(&'a Wizard),
    AgentPicker(&'a AgentPicker),
    InstallPrompt(&'a InstallPrompt),
    ConfigPicker(&'a ConfigPicker),
    /// Live streaming rows above input (keeps cursor in `> ` and tails bottom rows).
    Lines(Vec<Line<'static>>),
    /// Modal panel rows (owns keyboard focus, hides `> ` cursor, preserves top header).
    ModalLines(Vec<Line<'static>>),
    /// The diff panel and the rows it needs.
    Diff(&'a DiffPanel, &'a SessionDiffs, usize),
}

impl InlinePopup<'_> {
    pub fn desired_height(&self, max_rows: u16) -> u16 {
        match self {
            InlinePopup::None => 0,
            InlinePopup::CommandMenu(menu) => menu.desired_height(max_rows),
            InlinePopup::FileComplete(comp) => comp.desired_height(max_rows),
            InlinePopup::Wizard(w) => wizard_height(w, max_rows),
            InlinePopup::AgentPicker(p) => p.desired_height(max_rows),
            InlinePopup::InstallPrompt(p) => p.desired_height(max_rows),
            InlinePopup::ConfigPicker(p) => p.desired_height(max_rows),
            InlinePopup::Lines(lines) | InlinePopup::ModalLines(lines) => {
                (lines.len() as u16).min(max_rows)
            }
            InlinePopup::Diff(_, _, rows) => (*rows).min(max_rows as usize) as u16,
        }
    }

    /// True when keyboard input drives this popup rather than the `> ` input line.
    pub fn captures_keys(&self) -> bool {
        matches!(
            self,
            InlinePopup::Wizard(_)
                | InlinePopup::AgentPicker(_)
                | InlinePopup::InstallPrompt(_)
                | InlinePopup::ConfigPicker(_)
                | InlinePopup::ModalLines(_)
                | InlinePopup::Diff(..)
        )
    }
}

/// Everything needed to size and render the inline chrome at the bottom of the
/// primary screen.
pub struct ChromeView<'a> {
    pub input: &'a InputState,
    pub status: &'a StatusState,
    pub popup: &'a InlinePopup<'a>,
    pub working: Option<&'a Line<'static>>,
    pub term_height: u16,
}

/// Subtle background tint for the live bottom input box.
pub const PROMPT_BG: Color = Color::Rgb(35, 38, 46);
/// High-contrast inverted banner style for user-submitted chat rows in the transcript.
pub const USER_ROW_FG: Color = Color::Rgb(206, 216, 232);
pub const USER_ROW_BG: Color = Color::Rgb(20, 24, 32);

pub fn user_turn_style() -> Style {
    Style::new()
        .fg(USER_ROW_FG)
        .bg(USER_ROW_BG)
        .add_modifier(Modifier::REVERSED)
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
            "/help for interface help · PgUp to scroll · /agent to choose an agent",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(""),
    ]
}

/// Converts transcript entries into styled ratatui lines for `insert_before`,
/// with a trailing inter-block separator blank line.
pub fn entries_to_lines(entries: &[TranscriptEntry]) -> Vec<Line<'static>> {
    let mut last_sep = false;
    render_entries(entries, true, &mut last_sep)
}

/// Converts transcript entries into styled lines with nothing added: the
/// agent's session prints its text as it arrives.
pub fn session_lines(entries: &[TranscriptEntry]) -> Vec<Line<'static>> {
    let mut last_sep = false;
    render_entries(entries, false, &mut last_sep)
}

/// Renders transcript entries into styled lines while collapsing only explicit
/// `TranscriptEntry::Separator` boundaries tracked by `last_was_sep`. Content
/// blank lines (`Plain("")`, `Styled("  ")`) are always preserved verbatim.
pub fn render_entries(
    entries: &[TranscriptEntry],
    trailing_sep: bool,
    last_was_sep: &mut bool,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for entry in entries {
        match entry {
            TranscriptEntry::Separator => {
                if !*last_was_sep {
                    lines.push(Line::from(""));
                    *last_was_sep = true;
                }
            }
            TranscriptEntry::UserMessage(text) => {
                *last_was_sep = false;
                let row_st = user_turn_style();
                let lead_st = row_st.add_modifier(Modifier::BOLD);
                let clean = sanitize_agent_text(text);
                for (idx, part) in clean.split('\n').enumerate() {
                    let prefix = if idx == 0 { "> " } else { "  " };
                    lines.push(
                        Line::from(vec![
                            Span::styled(prefix, lead_st),
                            Span::styled(part.to_string(), row_st),
                        ])
                        .style(row_st),
                    );
                }
            }
            TranscriptEntry::Notice(text) => {
                *last_was_sep = false;
                lines.push(Line::from(Span::styled(
                    sanitize_agent_text(text),
                    Style::default().fg(Color::Yellow),
                )));
            }
            TranscriptEntry::Heading(text) => {
                *last_was_sep = false;
                lines.push(Line::from(Span::styled(
                    sanitize_agent_text(text),
                    Style::new().fg(Color::Green).add_modifier(Modifier::BOLD),
                )));
            }
            TranscriptEntry::Plain(text) | TranscriptEntry::Agent(text) => {
                *last_was_sep = false;
                lines.push(Line::from(sanitize_agent_text(text)));
            }
            TranscriptEntry::Styled(line) => {
                *last_was_sep = false;
                lines.push(line.clone());
            }
            TranscriptEntry::Tool(tool) => {
                *last_was_sep = false;
                lines.push(super::tool_view::tool_line(tool));
            }
            TranscriptEntry::Dim(text) => {
                *last_was_sep = false;
                lines.push(Line::from(Span::styled(
                    sanitize_agent_text(text),
                    Style::default().fg(Color::DarkGray),
                )));
            }
        }
    }
    if trailing_sep && !entries.is_empty() && !*last_was_sep {
        lines.push(Line::from(""));
        *last_was_sep = true;
    }
    lines
}

pub(super) fn transcript_margin(width: u16) -> u16 {
    match width {
        0..=47 => 0,
        48..=89 => 1,
        _ => 2,
    }
}

pub(super) fn transcript_width(width: u16) -> u16 {
    width - 2 * transcript_margin(width)
}

/// Pre-wraps `lines` to exact `width` display columns so buffer height matches
/// rendered rows 1-to-1 and no agent message or replay tail is ever clipped.
pub fn prepare_transcript_lines(lines: &[Line<'static>], width: u16) -> Vec<Line<'static>> {
    wrap_styled_lines(lines, transcript_width(width))
}

/// Renders pre-wrapped `lines` into a `Buffer` (used inside `insert_before`).
/// Pre-fills full-width background bands for inverted user rows and fenced code blocks.
pub fn render_lines_into_buffer(lines: Vec<Line<'static>>, buf: &mut Buffer) {
    let area = buf.area.inner(ratatui::layout::Margin::new(transcript_margin(buf.area.width), 0));
    for (idx, line) in lines.iter().enumerate() {
        let y = area.y.saturating_add(idx as u16);
        if y >= area.bottom() {
            break;
        }
        if line.style.add_modifier.contains(Modifier::REVERSED) || line.style.bg.is_some() {
            for x in area.x..area.right() {
                buf[(x, y)].set_style(line.style);
            }
        }
    }
    Paragraph::new(lines).render(area, buf);
}

fn input_rows_for(input: &InputState, term_width: u16, term_height: u16) -> u16 {
    let inner_w = usize::from(term_width).saturating_sub(2).max(1);
    let max_rows = max_input_rows(term_height);
    input.wrapped_row_count(inner_w).clamp(1, max_rows) as u16
}

/// Computes the inline viewport height needed for any active popup, working
/// status line, rules, wrapped input, and bottom status line.
pub fn desired_viewport_height(chrome: &ChromeView<'_>, term_width: u16) -> u16 {
    let term_h = chrome.term_height.max(1);
    let working_rows = u16::from(chrome.working.is_some());
    if let InlinePopup::AgentPicker(picker) = chrome.popup {
        return (picker.desired_height(term_h) + working_rows + 1).min(term_h);
    }
    let input_rows = input_rows_for(chrome.input, term_width, term_h);
    // working (0..1) + top rule (1) + input_rows + bottom rule (1) + status (1)
    let base_rows = working_rows.saturating_add(input_rows).saturating_add(3);
    let max_popup = match chrome.popup {
        InlinePopup::AgentPicker(_) => term_h.saturating_sub(base_rows),
        InlinePopup::Diff(..) => term_h.saturating_sub(base_rows.saturating_add(2)),
        InlinePopup::Lines(_) | InlinePopup::ModalLines(_) => term_h.saturating_sub(base_rows),
        _ => term_h.saturating_sub(base_rows).min(20),
    };
    let popup_rows = chrome.popup.desired_height(max_popup);
    base_rows.saturating_add(popup_rows).min(term_h)
}

/// Renders the inline chrome: optional popup, optional working status line,
/// top rule, wrapped multi-line input, bottom rule, and bottom status line.
pub fn render_inline_chrome(frame: &mut Frame<'_>, chrome: &ChromeView<'_>) {
    let area = frame.area();
    if area.height == 0 || area.width == 0 {
        return;
    }
    let margin = ratatui::layout::Margin::new(transcript_margin(area.width), 0);

    if let InlinePopup::AgentPicker(picker) = chrome.popup {
        // The selector owns input until dismissed. Leave the draft untouched.
        let [panel, working, status] = Layout::vertical([
            Constraint::Fill(1), Constraint::Length(u16::from(chrome.working.is_some())), Constraint::Length(1),
        ]).areas(area);
        render_agent_picker(frame, panel.inner(margin), picker);
        if let Some(line) = chrome.working {
            frame.render_widget(Paragraph::new(line.clone()), working.inner(margin));
        }
        render_status_line(frame, status, chrome.status);
        return;
    }
    let want_input = input_rows_for(chrome.input, area.width, chrome.term_height);
    let input_rows = want_input.min(area.height.saturating_sub(3).max(1));
    let working_rows = u16::from(
        chrome.working.is_some() && area.height > input_rows.saturating_add(3),
    );
    let popup_budget = area
        .height
        .saturating_sub(input_rows.saturating_add(3).saturating_add(working_rows));
    let popup_rows = chrome.popup.desired_height(popup_budget);
    let chrome_height = area
        .height
        .saturating_sub(popup_rows)
        .saturating_sub(working_rows);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(popup_rows),
            Constraint::Length(working_rows),
            Constraint::Length(1),
            Constraint::Length(input_rows),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(area);

    let popup_cursor = if popup_rows > 0 {
        render_popup(frame, chunks[0].inner(margin), chrome.popup)
    } else {
        None
    };
    if let Some(wline) = chrome.working.filter(|_| working_rows > 0) {
        frame.render_widget(Paragraph::new(wline.clone()), chunks[1].inner(margin));
    }

    let rule = "─".repeat(area.width as usize);
    let rule_style = Style::default().fg(Color::DarkGray);
    frame.render_widget(Paragraph::new(rule.clone()).style(rule_style), chunks[2]);
    let ghost = ghost_completion_suffix(chrome.input, chrome.popup);
    let show_input_cursor = !chrome.popup.captures_keys();
    render_input_area(frame, chunks[3], chrome.input, ghost.as_deref(), show_input_cursor);
    if let Some(pos) = popup_cursor {
        frame.set_cursor_position(pos);
    }
    if chrome_height >= 3 {
        frame.render_widget(Paragraph::new(rule).style(rule_style), chunks[4]);
    }
    if chrome_height >= 4 {
        render_status_line(frame, chunks[5], chrome.status);
    }
}

fn render_popup(frame: &mut Frame<'_>, area: Rect, popup: &InlinePopup<'_>) -> Option<Position> {
    match popup {
        InlinePopup::None => None,
        InlinePopup::CommandMenu(menu) => {
            render_command_menu(frame, area, menu);
            None
        }
        InlinePopup::FileComplete(comp) => {
            render_file_complete(frame, area, comp);
            None
        }
        InlinePopup::Wizard(w) => render_wizard(frame, area, w),
        InlinePopup::AgentPicker(_) => unreachable!("picker owns the input area"),
        InlinePopup::InstallPrompt(p) => {
            render_install_prompt(frame, area, p);
            None
        }
        InlinePopup::ConfigPicker(p) => {
            render_config_picker(frame, area, p);
            None
        }
        InlinePopup::Diff(panel, diffs, _) => {
            render_diff_panel(frame, area, panel, diffs);
            None
        }
        InlinePopup::Lines(lines) => {
            let skip = lines.len().saturating_sub(area.height as usize);
            let shown: Vec<Line<'static>> = lines.iter().skip(skip).cloned().collect();
            frame.render_widget(Paragraph::new(shown), area);
            None
        }
        InlinePopup::ModalLines(lines) => {
            let shown: Vec<Line<'static>> = lines.iter().take(area.height as usize).cloned().collect();
            frame.render_widget(Paragraph::new(shown), area);
            None
        }
    }
}

fn ghost_completion_suffix(input: &InputState, popup: &InlinePopup<'_>) -> Option<String> {
    let lines = input.lines();
    let (row, col) = input.cursor();
    let line = lines.get(row)?;
    if col != line.len() {
        return None;
    }
    match popup {
        InlinePopup::CommandMenu(menu) if lines.len() == 1 => {
            let item = menu.selected_item()?;
            let full = item.completion_text();
            let full = full.trim_end();
            full.strip_prefix(line)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        }
        InlinePopup::FileComplete(complete) => {
            let (start, end, path) = complete.accept_selection()?;
            if end != col || start > end {
                return None;
            }
            let typed = &line[start..end];
            path.strip_prefix(typed)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        }
        _ => None,
    }
}

fn render_input_area(
    frame: &mut Frame<'_>,
    area: Rect,
    input: &InputState,
    ghost: Option<&str>,
    show_cursor: bool,
) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let visible_rows = area.height as usize;
    let inner_w = usize::from(area.width).saturating_sub(2).max(1);
    let (cursor_row, cursor_byte) = input.cursor();
    let wrapped = wrap_input(input.lines(), cursor_row, cursor_byte, inner_w);
    let scroll_top = input.adjust_scroll(wrapped.cursor_vrow, visible_rows, wrapped.rows.len());

    let bg = Style::default().bg(PROMPT_BG);
    let text_style = Style::default().fg(Color::White).bg(PROMPT_BG);
    let ghost_style = Style::default().fg(Color::DarkGray).bg(PROMPT_BG);
    let prompt_style = Style::default()
        .fg(Color::Green)
        .bg(PROMPT_BG)
        .add_modifier(Modifier::BOLD);
    let mut rendered = Vec::with_capacity(visible_rows);
    for (idx, vrow) in wrapped.rows.iter().enumerate().skip(scroll_top).take(visible_rows) {
        let prefix = if vrow.is_first { "> " } else { "  " };
        let seg = &input.lines()[vrow.logical_row][vrow.start_byte..vrow.end_byte];
        let mut spans = vec![
            Span::styled(prefix, prompt_style),
            Span::styled(seg.to_string(), text_style),
        ];
        if idx == wrapped.cursor_vrow {
            if let Some(g) = ghost {
                let avail = inner_w.saturating_sub(wrapped.cursor_vcol);
                let shown: String = g.chars().take(avail).collect();
                if !shown.is_empty() {
                    spans.push(Span::styled(shown, ghost_style));
                }
            }
        }
        rendered.push(Line::from(spans).style(bg));
    }
    frame.render_widget(Paragraph::new(rendered).style(bg), area);

    if show_cursor {
        let cursor_y = area.y + (wrapped.cursor_vrow.saturating_sub(scroll_top) as u16);
        let prefix_len: u16 = 2;
        let cursor_x = area
            .x
            .saturating_add(prefix_len)
            .saturating_add(wrapped.cursor_vcol as u16)
            .min(area.x + area.width.saturating_sub(1));
        frame.set_cursor_position(Position::new(cursor_x, cursor_y));
    }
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
        assert!(text.contains("/help for interface help"));
        assert!(text.contains("PgUp to scroll"));
        assert!(text.contains("/agent to choose an agent"));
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
        let chrome = ChromeView {
            input: &input,
            status: &status,
            popup: &InlinePopup::None,
            working: None,
            term_height: 24,
        };

        terminal.draw(|f| render_inline_chrome(f, &chrome)).unwrap();

        let buf = terminal.backend().buffer();
        let row_str = |y: u16| -> String { (0..40).map(|x| buf[(x, y)].symbol()).collect() };
        assert!(row_str(0).starts_with("────"));
        assert!(row_str(1).starts_with("> hi"));
        assert!(row_str(2).starts_with("────"));
        assert!(row_str(3).starts_with("idle · no agent"));
    }
}
