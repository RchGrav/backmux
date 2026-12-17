use super::SecretMasker;
impl SecretMasker {
    /// An event page can begin or end inside a value. Only read neighboring
    /// messages when they can affect masking inside the page.
    pub(crate) fn context(&self, data: &[u8], start: usize, end: usize) -> (bool, bool) {
        if data.is_empty() || start == end {
            return (false, false);
        }
        let mut before = false;
        let mut after = false;
        for pattern in &self.patterns {
            let max = (pattern.len() - 1).min(data.len());
            if data.len() + 1 < pattern.len()
                && pattern[1..pattern.len() - 1]
                    .windows(data.len())
                    .any(|s| s == data)
            {
                return (true, true);
            }
            if start < max && !before {
                before = (start + 1..=max).any(|n| pattern.ends_with(&data[..n]));
            }
            let right = data.len() - end;
            if right < max && !after {
                after = (right + 1..=max).any(|n| pattern.starts_with(&data[data.len() - n..]));
            }
            if before && after {
                break;
            }
        }
        (before, after)
    }

    pub(crate) fn context_limit(&self) -> usize {
        self.max_pattern_len.saturating_sub(1)
    }

    /// Project a masked byte stream back to the original fragments. A
    /// replacement belongs to the fragment containing the start of the match.
    pub(crate) fn masked_parts(&self, bytes: &[u8], start: usize, sizes: &[usize]) -> Vec<Vec<u8>> {
        let spans = self.merged_matches(bytes);
        let mut ranges = spans.into_iter().peekable();
        let mut pos = start;
        sizes
            .iter()
            .map(|size| {
                let end = pos + size;
                let mut part = Vec::new();
                while let Some(&(left, right, pat)) = ranges.peek() {
                    if left >= end {
                        break;
                    }
                    if left >= pos {
                        part.extend_from_slice(&bytes[pos..left]);
                        part.extend_from_slice(&self.replacements[pat]);
                    }
                    pos = pos.max(right.min(end));
                    if right > end {
                        break;
                    }
                    ranges.next();
                }
                part.extend_from_slice(&bytes[pos..end]);
                pos = end;
                part
            })
            .collect()
    }
}
