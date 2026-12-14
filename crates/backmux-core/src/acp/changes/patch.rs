//! A patch is optional display data. Match its explicit paths against ACP
//! changes. Never use the ambiguous space-separated paths after diff --git.
use crate::diff::{DiffLine, FileDiff, Hunk, LineKind};
use std::collections::HashMap;

pub(super) struct Section {
    old: String,
    new: String,
    operation: Option<&'static str>,
    diff: FileDiff,
}

impl Section {
    pub fn matching(self, operation: &str, path: &str, from: Option<&str>) -> Option<FileDiff> {
        if self.operation.is_some_and(|op| op != operation) {
            return None;
        }
        let (old, new) = match operation {
            "add" => ("/dev/null", path),
            "delete" => (path, "/dev/null"),
            "move" | "copy" => (from?, path),
            "modify" => (path, path),
            _ => return None,
        };
        (old == self.old && new == self.new).then_some(self.diff)
    }
}

fn unquote(raw: &str) -> Option<String> {
    let raw = raw.strip_suffix('\t').unwrap_or(raw);
    let Some(quoted) = raw.strip_prefix('"') else {
        return Some(raw.to_owned());
    };
    let mut bytes = quoted.strip_suffix('"')?.bytes();
    let mut out = Vec::new();
    while let Some(b) = bytes.next() {
        out.push(if b == b'\\' {
            match bytes.next()? {
                b'\\' => b'\\',
                b'"' => b'"',
                b'a' => 7,
                b'b' => 8,
                b't' => 9,
                b'n' => 10,
                b'v' => 11,
                b'f' => 12,
                b'r' => 13,
                n @ b'0'..=b'3' => {
                    let mut value = n - b'0';
                    for _ in 0..2 {
                        let d = bytes.next()?.checked_sub(b'0').filter(|d| *d < 8)?;
                        value = value * 8 + d;
                    }
                    value
                }
                _ => return None,
            }
        } else {
            b
        });
    }
    String::from_utf8(out).ok()
}

fn range(spec: &str, sign: char) -> Option<(usize, usize)> {
    let value = spec.strip_prefix(sign)?;
    let (start, length) = value.split_once(',').unwrap_or((value, "1"));
    let start = start.parse::<usize>().ok()?;
    let length = length.parse::<usize>().ok()?;
    if length > 0 && start == 0 {
        return None;
    }
    start.checked_add(length)?;
    Some((start, length))
}

fn hunk<'a>(header: &str, lines: &mut impl Iterator<Item = &'a str>) -> Option<Hunk> {
    let mut words = header.strip_prefix("@@ ")?.split_whitespace();
    let (old_start, old_len) = range(words.next()?, '-')?;
    let (new_start, new_len) = range(words.next()?, '+')?;
    if words.next()? != "@@" || old_len.max(new_len) == 0 {
        return None;
    }
    let mut h = Hunk {
        old_start,
        old_len,
        new_start,
        new_len,
        lines: Vec::new(),
    };
    let (mut old, mut new) = (old_start, new_start);
    let (end_old, end_new) = (old_start + old_len, new_start + new_len);
    while old < end_old || new < end_new {
        let line = lines.next()?;
        let (kind, before, after) = match line.as_bytes().first()? {
            b'-' => (LineKind::Removed, Some(old), None),
            b'+' => (LineKind::Added, None, Some(new)),
            b' ' => (LineKind::Context, Some(old), Some(new)),
            b'\\' if line == "\\ No newline at end of file" => continue,
            _ => return None,
        };
        if before.is_some() {
            if old == end_old {
                return None;
            }
            old += 1;
        }
        if after.is_some() {
            if new == end_new {
                return None;
            }
            new += 1;
        }
        h.lines.push(DiffLine {
            kind,
            old: before,
            new: after,
            text: line[1..].into(),
        });
    }
    Some(h)
}

fn section(text: &str) -> Option<Section> {
    let mut lines = text.lines();
    let mut operation = None;
    let mut from = None;
    let mut to = None;
    let old = loop {
        let header = lines.next()?;
        if let Some(path) = header.strip_prefix("--- ") {
            break unquote(path)?;
        }
        if let Some(path) = header.strip_prefix("rename from ") {
            operation = Some("move");
            from = Some(unquote(path)?);
        } else if let Some(path) = header.strip_prefix("copy from ") {
            operation = Some("copy");
            from = Some(unquote(path)?);
        } else if let Some(path) = header
            .strip_prefix("rename to ")
            .or_else(|| header.strip_prefix("copy to "))
        {
            to = Some(unquote(path)?);
        } else if header.starts_with("new file mode ") {
            operation = Some("add");
        } else if header.starts_with("deleted file mode ") {
            operation = Some("delete");
        }
    };
    let new = unquote(lines.next()?.strip_prefix("+++ ")?)?;
    if from.is_some_and(|p| p != old) || to.is_some_and(|p| p != new) {
        return None;
    }
    let mut diff = FileDiff::default();
    while let Some(header) = lines.next() {
        if header == "\\ No newline at end of file" || header.is_empty() {
            continue;
        }
        let change = hunk(header, &mut lines)?;
        for line in &change.lines {
            diff.added += usize::from(line.kind == LineKind::Added);
            diff.removed += usize::from(line.kind == LineKind::Removed);
        }
        diff.hunks.push(change);
    }
    (!diff.hunks.is_empty()).then_some(Section {
        old,
        new,
        operation,
        diff,
    })
}

pub(super) fn parse(patch: &serde_json::Value) -> HashMap<String, Section> {
    let mut sections = HashMap::new();
    if patch["format"] != "git_patch" {
        return sections;
    }
    let Some(text) = patch["text"].as_str() else {
        return sections;
    };
    // Keep the file list usable for large patches without allocating one
    // display row per untrusted line or using declared hunk sizes as capacities.
    if text.len() > 4 * 1024 * 1024 || text.lines().count() > 65536 {
        return sections;
    }
    let mut offset = None;
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            if let Some(start) = offset {
                insert(&mut sections, &text[start..at]);
            }
            offset = Some(at + line.len());
        }
        at += line.len();
    }
    if let Some(start) = offset {
        insert(&mut sections, &text[start..]);
    }
    sections
}

fn insert(out: &mut HashMap<String, Section>, text: &str) {
    if let Some(section) = section(text) {
        let key = if section.new == "/dev/null" {
            &section.old
        } else {
            &section.new
        };
        out.insert(key.clone(), section);
    }
}
