//! Reflow prose and two-column references on narrow terminals. Pipes and
//! regular-width terminals receive the authored line breaks.
use std::fmt::Write;
use unicode_width::UnicodeWidthStr;

pub(super) fn narrow(page: &str, cols: usize) -> String {
    let mut out = String::with_capacity(page.len());
    let mut lines = page.lines().peekable();
    while let Some(line) = lines.next() {
        let body = line.trim_start();
        let margin = line.len() - body.len();
        if body.is_empty() {
            out.push('\n');
            continue;
        }
        if let Some((left, value)) = columns(body, margin) {
            let start = line.width() - value.width();
            let mut detail = value.to_owned();
            while let Some(rest) = lines.next_if(|s| indent(s) == start && !s.trim().is_empty()) {
                detail.push(' ');
                detail.push_str(rest.trim_start());
            }
            let label = format!("{}{left}", " ".repeat(margin));
            if start <= cols / 2 {
                let prefix = format!("{label}{}", " ".repeat(start - label.width()));
                words(&mut out, &prefix, start, &detail, cols);
            } else if label.width() + 2 + detail.width() <= cols {
                let _ = writeln!(out, "{label}  {detail}");
            } else {
                words(&mut out, &" ".repeat(margin), margin + 2, left, cols);
                words(&mut out, &" ".repeat(margin + 2), margin + 2, &detail, cols);
            }
            continue;
        }
        if literal(body, margin) {
            let _ = writeln!(out, "{line}");
            continue;
        }

        let mut paragraph = body.to_owned();
        // A line continued at the same margin belongs to the paragraph.
        // Preserve headings, individual instructions and short labels.
        let mut previous = line;
        while previous.width() >= 54
            && !previous.ends_with(['.', ':', '?', '!'])
            && !previous.starts_with("usage:")
        {
            let Some(next) = lines.next_if(|s| {
                indent(s) == margin
                    && !s.trim().is_empty()
                    && columns(s.trim_start(), margin).is_none()
                    && !literal(s.trim_start(), margin)
                    && !s.starts_with("usage:")
            }) else {
                break;
            };
            paragraph.push(' ');
            paragraph.push_str(next.trim_start());
            previous = next;
        }
        let margin = margin.min(cols / 3);
        let hanging = if line.starts_with("usage:") {
            7
        } else {
            margin
        };
        words(&mut out, &" ".repeat(margin), hanging, &paragraph, cols);
    }
    out
}

fn indent(s: &str) -> usize {
    s.len() - s.trim_start().len()
}

fn columns(body: &str, margin: usize) -> Option<(&str, &str)> {
    let (left, rest) = body.split_once("  ")?;
    let right = rest.trim_start();
    (margin > 0
        && !left.is_empty()
        && !right.is_empty()
        && !left.ends_with('.')
        && !body.starts_with(['{', '$', '"']))
    .then_some((left, right))
}

fn literal(s: &str, margin: usize) -> bool {
    (margin > 0 && s.starts_with("backmux ")) || s.starts_with(['{', '$', '"'])
}

fn words(out: &mut String, prefix: &str, hanging: usize, text: &str, cols: usize) {
    out.push_str(prefix);
    let mut used = prefix.width();
    for (index, word) in text.split_whitespace().enumerate() {
        let width = word.width();
        if index > 0 && used + 1 + width > cols {
            out.push('\n');
            out.extend(std::iter::repeat_n(' ', hanging));
            used = hanging;
        } else if index > 0 {
            out.push(' ');
            used += 1;
        }
        out.push_str(word);
        used += width;
    }
    out.push('\n');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_rows_keep_labels_and_indented_explanations() {
        let input="  Ctrl-Space c                            Open chat or move into it\n  Ctrl-Space ?                            Show the keys\n";
        assert_eq!(
            narrow(input, 34),
            "  Ctrl-Space c\n    Open chat or move into it\n  Ctrl-Space ?  Show the keys\n"
        );
        let opt =
            "  --host <name>      Select a remote\n                     machine or SSH host\n";
        assert_eq!(
            narrow(opt, 48),
            "  --host <name>      Select a remote machine or\n                     SSH host\n"
        );
    }

    #[test]
    fn paragraphs_reflow_without_swallowing_the_following_task() {
        let input="Each command starts a new client. A running agent broker has its own\nprocess record and session history.\n\nRelated commands\n  backmux help provider\n";
        let text = narrow(input, 48);
        assert!(text.contains("broker has its own process"));
        assert!(text.ends_with("\n\nRelated commands\n  backmux help provider\n"));
        assert!(input.split_whitespace().eq(text.split_whitespace()));
    }
}
