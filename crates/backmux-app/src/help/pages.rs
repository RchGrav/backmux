//! A topic can contain several screens. Prefer breaks between sections and
//! preserve every authored line, including the space between paragraphs.
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const HEIGHT: usize = 24;
const WIDTH: usize = 80;

fn rows(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    for mut line in text.split_inclusive('\n') {
        while line.trim_end_matches('\n').width() > WIDTH {
            let mut columns = 0;
            let mut word = None;
            let mut split = 0;
            for (i, c) in line.char_indices() {
                columns += c.width().unwrap_or(0);
                if columns > WIDTH {
                    split = word.unwrap_or(i);
                    break;
                }
                if c == ' ' && columns > WIDTH / 2 {
                    word = Some(i + 1);
                }
            }
            if split == 0 {
                break;
            }
            lines.push(&line[..split]);
            line = &line[split..];
        }
        lines.push(line);
    }
    lines
}

pub(super) fn screen(text: &str, topic: &str, full: bool, number: usize) -> Result<String, usize> {
    let lines = rows(text);
    let mut pages = Vec::new();
    let mut remaining = &lines[..];
    while remaining.len() > HEIGHT {
        let cut = (HEIGHT / 2..=HEIGHT)
            .rev()
            .find(|&i| remaining[i - 1].trim().is_empty())
            .or_else(|| {
                (HEIGHT * 3 / 4..=HEIGHT).rev().find(|&i| {
                    let row = remaining[i];
                    !row.trim().is_empty()
                        && !row.starts_with("    ")
                        && !remaining[i - 2].trim().is_empty()
                })
            })
            .unwrap_or(HEIGHT);
        pages.push(&remaining[..cut]);
        remaining = &remaining[cut..];
    }
    pages.push(remaining);
    let Some(body) = pages.get(number.saturating_sub(1)) else {
        return Err(pages.len());
    };
    let mut out = String::new();
    if pages.len() > 1 {
        let option = if full { "--full " } else { "" };
        let (link, next) = if number < pages.len() {
            ("Next", number + 1)
        } else {
            ("First", 1)
        };
        out = format!(
            "Page {number} of {}    {link}    backmux help {option}{topic} --page {next}\n\n",
            pages.len()
        );
    }
    for line in *body {
        out.push_str(line);
        if !line.ends_with('\n') {
            out.push('\n');
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breaks_between_sections_and_keeps_every_line() {
        let text = "first\n".repeat(19) + "\n" + &"second\n".repeat(24);
        let first = screen(&text, "keyboard", true, 1).unwrap();
        let last = screen(&text, "keyboard", true, 2).unwrap();
        assert!(first.contains("backmux help --full keyboard --page 2"));
        assert!(last.contains("second\n"));
        assert_eq!(
            first.split_once("\n\n").unwrap().1.to_owned() + last.split_once("\n\n").unwrap().1,
            text
        );
        assert_eq!(screen(&text, "keyboard", true, 3), Err(2));
    }

    #[test]
    fn limits_dynamic_names_by_display_width() {
        let name = "語".repeat(70);
        let text = format!("Reply to {name}\n");
        let result = screen(&text, "reply", false, 1).unwrap();
        assert!(result.lines().all(|s| s.width() <= 80));
        assert_eq!(result.replace('\n', ""), text.trim_end());
    }
}
