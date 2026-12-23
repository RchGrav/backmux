//! Deliberate credential identification only. Log and screen masking must
//! continue to hide the entire value.
pub(crate) fn preview(value: &str) -> (usize, String) {
    let length = value.chars().count();
    let suffix = safe_suffix(value);
    let mut masked = "*".repeat(length - suffix.chars().count());
    masked.push_str(suffix);
    (length, masked)
}

pub(crate) fn list_preview(value: &str) -> String {
    let suffix = safe_suffix(value);
    let prefix = &value[..value.len() - suffix.len()];
    let mut masked: String = prefix
        .chars()
        .map(|c| if c == '-' { '-' } else { '*' })
        .collect();
    // Dashes and literal asterisks alone would leave the prefix unchanged.
    if masked == prefix {
        masked.extend(suffix.chars().map(|c| if c == '-' { '-' } else { '*' }));
        if masked == value {
            return "[hidden]".into();
        }
    } else {
        masked.push_str(suffix);
    }
    masked
}

fn safe_suffix(value: &str) -> &str {
    let Some((start, _)) = value.char_indices().rev().nth(4) else {
        return "";
    };
    let suffix = &value[start..];
    if start == 0
        || suffix.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return "";
    }
    suffix
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_preserves_dashes_without_revealing_the_entire_key() {
        assert_eq!(list_preview("clé--12αβγ"), "***--12αβγ");
        assert_eq!(list_preview("abc-def-12"), "***-*ef-12");
        assert_eq!(list_preview("ab-cd"), "**-**");
        assert_eq!(list_preview("-12345"), "-*****");
        assert_eq!(list_preview("*****"), "[hidden]");
        assert_eq!(list_preview("*12345"), "******");
        assert_eq!(list_preview("abc-\x1b[2J"), "***-****");
    }

    #[test]
    fn masks_the_prefix_by_character_and_never_shows_a_whole_key() {
        assert_eq!(preview("clé-12αβγ"), (9, "****12αβγ".into()));
        assert_eq!(preview("abcdef").1, "*bcdef");
        assert_eq!(preview("12345").1, "*****");
        assert_eq!(preview("abc").1, "***");
        assert_eq!(preview("abc\x1b[2J").1, "*******");
        assert_eq!(preview("").1, "");
    }
}
