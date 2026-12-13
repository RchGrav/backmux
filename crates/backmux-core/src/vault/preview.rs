//! Deliberate credential identification only. Log and screen masking must
//! continue to hide the entire value.
pub(crate) fn preview(value: &str) -> (usize, String) {
    let length = value.chars().count();
    let Some((start, _)) = value.char_indices().rev().nth(4) else {
        return (length, "*".repeat(length));
    };
    let suffix = &value[start..];
    if start == 0
        || suffix.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return (length, "*".repeat(length));
    }
    let mut masked = "*".repeat(length - 5);
    masked.push_str(suffix);
    (length, masked)
}

#[cfg(test)]
mod tests {
    use super::*;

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
