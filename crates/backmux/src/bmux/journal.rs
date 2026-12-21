//! The gateway and compatibility tests append independent JSON records.
//! Readers use the size at open, so later writes cannot move the page.
#[cfg(test)]
use super::gateway::Route;
use super::providers::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
#[cfg(test)]
use std::collections::HashSet;
use std::{
    fs::{File, OpenOptions},
    io::{ErrorKind, Write},
    os::unix::fs::{FileExt, OpenOptionsExt},
    path::Path,
};

pub(crate) const USAGE: &str = "usage.jsonl";
pub(crate) const COMPATIBILITY: &str = "compatibility.jsonl";
const BLOCK: usize = 64 * 1024;

fn open(store: &Path, name: &str, writing: bool) -> std::io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .create(writing)
        .append(writing)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(store.join("inference").join(name))?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other(
            "Expected a regular inference history file.",
        ));
    }
    Ok(file)
}

pub fn append(store: &Path, name: &str, v: &impl Serialize) -> Result<()> {
    super::providers::dir(&store.join("inference"))?;
    let mut line = serde_json::to_vec(v).map_err(|e| e.to_string())?;
    if line.len() > crate::MAX_LINE_BYTES {
        return Err("The inference record exceeds 16 MiB.".into());
    }
    line.push(b'\n');
    let mut file = open(store, name, true).map_err(|e| e.to_string())?;
    // A writer interrupted mid-record must not spoil the next writer's line.
    file.lock().map_err(|e| e.to_string())?;
    let end = file.metadata().map_err(|e| e.to_string())?.len();
    if end > 0 {
        let mut last = [0];
        file.read_exact_at(&mut last, end - 1)
            .map_err(|e| e.to_string())?;
        if last != *b"\n" {
            line.insert(0, b'\n');
        }
    }
    file.write_all(&line).map_err(|e| e.to_string())
}

/// A snapshot of an append-only inference journal. The file descriptor and
/// end position keep later appends from moving a reader between pages.
pub struct InferenceHistory {
    file: Option<File>,
    name: String,
    end: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct HistoryCursor(u64);

#[derive(Debug)]
pub struct HistoryPage {
    pub rows: Vec<Value>,
    pub next: Option<HistoryCursor>,
}

impl InferenceHistory {
    pub(crate) fn open(store: &Path, name: &str) -> Result<Self> {
        let file = match open(store, name, false) {
            Ok(file) => Some(file),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(format!("Cannot open {name}. {e}")),
        };
        let end = file
            .as_ref()
            .map(File::metadata)
            .transpose()
            .map_err(|e| e.to_string())?
            .map_or(0, |m| m.len());
        Ok(Self {
            file,
            name: name.to_owned(),
            end,
        })
    }

    /// Read up to `limit` complete records in reverse order. Reuse the same
    /// snapshot for all cursors. A damaged record is skipped.
    pub fn page(&self, before: Option<HistoryCursor>, limit: usize) -> Result<HistoryPage> {
        if limit == 0 {
            return Err("Choose a positive page size.".into());
        }
        let mut rows = Vec::new();
        let position = self.visit(before, |line| {
            if let Ok(row) = serde_json::from_slice::<Value>(line) {
                rows.push(row);
            }
            rows.len() < limit
        })?;
        Ok(HistoryPage {
            rows,
            next: (position > 0).then_some(HistoryCursor(position)),
        })
    }

    // Only lines spanning blocks need a separate buffer. Keep their suffix
    // in reverse order until the beginning of the record is found.
    fn visit(
        &self,
        before: Option<HistoryCursor>,
        mut visit: impl FnMut(&[u8]) -> bool,
    ) -> Result<u64> {
        let Some(file) = &self.file else {
            return Ok(0);
        };
        let name = &self.name;
        let mut end = before.map_or(self.end, |c| c.0);
        if end > self.end {
            return Err("The cursor is outside this inference history.".into());
        }
        let mut block = vec![0; BLOCK];
        let mut suffix = Vec::new();
        while end > 0 {
            let start = end.saturating_sub(BLOCK as u64);
            let bytes = &mut block[..(end - start) as usize];
            file.read_exact_at(bytes, start)
                .map_err(|e| e.to_string())?;
            let mut pos = end;
            let mut lines = bytes.rsplit(|b| *b == b'\n').peekable();
            while let Some(part) = lines.next() {
                pos -= part.len() as u64;
                if part.len() + suffix.len() > crate::MAX_LINE_BYTES {
                    return Err(format!("A record in {name} exceeds 16 MiB."));
                }
                if lines.peek().is_none() && start != 0 {
                    suffix.extend(part.iter().rev().copied());
                    break;
                }
                let line = if suffix.is_empty() {
                    part
                } else {
                    suffix.extend(part.iter().rev().copied());
                    suffix.reverse();
                    suffix.as_slice()
                };
                if !line.is_empty() && !visit(line) {
                    return Ok(pos);
                }
                pos = pos.saturating_sub(1);
                suffix.clear();
            }
            end = start;
        }
        Ok(0)
    }
}

fn newest(store: &Path, name: &str, visit: impl FnMut(&[u8]) -> bool) -> Result<()> {
    InferenceHistory::open(store, name)?
        .visit(None, visit)
        .map(|_| ())
}

pub(super) fn page(store: &Path, name: &str, offset: u64, limit: u64) -> Result<Vec<Value>> {
    let mut rows = vec![];
    let mut skip = offset;
    newest(store, name, |line| {
        if let Ok(row) = serde_json::from_slice::<Value>(line) {
            if skip > 0 {
                skip -= 1;
            } else if (rows.len() as u64) < limit {
                rows.push(row);
            }
        }
        (rows.len() as u64) < limit
    })?;
    Ok(rows)
}

pub fn records(store: &Path, name: &str) -> Vec<Value> {
    page(store, name, 0, u64::MAX).unwrap_or_default()
}

pub(crate) fn list(store: &Path, name: &str, args: &Value) -> Result<Value> {
    let number = |field: &str, default| match args.get(field) {
        None => Ok(default),
        Some(v) => v
            .as_u64()
            .ok_or_else(|| format!("Provide a nonnegative integer for {field}.")),
    };
    Ok(Value::Array(page(
        store,
        name,
        number("offset", 0)?,
        number("limit", u64::MAX)?,
    )?))
}

#[cfg(test)]
pub(crate) fn latest_tests(store: &Path, route: Option<&Route>) -> Result<Vec<Value>> {
    let mut seen = HashSet::new();
    let mut rows = vec![];
    newest(store, COMPATIBILITY, |line| {
        if let Ok(v) = serde_json::from_slice::<Value>(line) {
            if let Some(id) = v["id"].as_str() {
                if route.is_none_or(|r| {
                    v["route"]["provider"] == r.provider && v["route"]["model"] == r.model
                }) && seen.insert((id.to_owned(), v["route"]["offline"] == true))
                {
                    rows.push(v)
                }
            }
        }
        true
    })?;
    Ok(rows)
}

#[derive(Deserialize)]
struct Usage {
    offline: bool,
    input: Option<u64>,
    output: Option<u64>,
    usd: Option<f64>,
}

pub(crate) fn summary(store: &Path) -> Result<Value> {
    let (mut input, mut output, mut unpriced, mut incomplete) = (0u128, 0u128, 0u64, 0u64);
    let (mut known, mut rounding) = (0., 0.);
    newest(store, USAGE, |line| {
        let Ok(usage) = serde_json::from_slice::<Usage>(line) else {
            incomplete += 1;
            return true;
        };
        if !usage.offline {
            input += u128::from(usage.input.unwrap_or_default());
            output += u128::from(usage.output.unwrap_or_default());
            if usage.input.is_none() || usage.output.is_none() {
                incomplete += 1;
            }
            if let Some(cost) = usage.usd {
                let delta = cost - rounding;
                let sum = known + delta;
                rounding = (sum - known) - delta;
                known = sum;
            } else {
                unpriced += 1;
            }
        }
        true
    })?;
    if input > u128::from(u64::MAX) || output > u128::from(u64::MAX) || !known.is_finite() {
        return Err("The inference totals exceed the supported range.".into());
    }
    let mut result =
        json!({"input":input as u64,"output":output as u64,"known_usd":known,"unpriced":unpriced});
    if incomplete > 0 {
        result["incomplete"] = json!(incomplete);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn pages_preserve_order_across_boundaries_and_skip_damaged_lines() {
        let root = tempfile::tempdir().unwrap();
        let store = root.path();
        let file = store.join("inference").join(USAGE);
        let mut entries = Vec::new();
        for length in [1, BLOCK - 1, BLOCK, BLOCK + 1, BLOCK * 3, 3] {
            let v = json!({"seq":length, "text":"a".repeat(length)});
            append(store, USAGE, &v).unwrap();
            entries.push(v);
        }
        let mut partial = OpenOptions::new().append(true).open(file).unwrap();
        partial.write_all(b"{\"missing\":").unwrap();
        let last = json!({"seq":0});
        append(store, USAGE, &last).unwrap();
        entries.push(last);
        entries.reverse();
        assert_eq!(page(store, USAGE, 0, 100).unwrap(), entries);
        let history = crate::api::Application::new(store.into())
            .usage_history()
            .unwrap();
        let first = history.page(None, 2).unwrap();
        assert_eq!(first.rows, &entries[..2]);
        let mut before = first.next;
        let mut all = first.rows;
        append(store, USAGE, &json!({"seq":999})).unwrap();
        while let Some(cursor) = before {
            let page = history.page(Some(cursor), 2).unwrap();
            assert!(!page.rows.is_empty());
            all.extend(page.rows);
            before = page.next;
        }
        assert_eq!(all, entries);
        assert_eq!(history.page(None, 2).unwrap().rows, &entries[..2]);
        assert_eq!(
            list(store, USAGE, &json!({"offset":3,"limit":2})).unwrap(),
            json!(entries[2..4])
        );
        assert!(list(store, USAGE, &json!({"limit":-1})).is_err());
        assert!(page(store, USAGE, 0, 0).unwrap().is_empty());
    }

    #[test]
    fn usage_distinguishes_missing_prices_missing_counts_and_offline_requests() {
        let root = tempfile::tempdir().unwrap();
        let store = root.path();
        assert_eq!(summary(store).unwrap()["input"], 0);
        let file = store.join("inference").join(USAGE);
        for row in [
            json!({"offline":false,"input":14,"output":1,"usd":0.075}),
            json!({"offline":true,"input":4,"output":5,"usd":1.9}),
            json!({"offline":false,"input":1,"output":4,"usd":null}),
            json!({"offline":false,"input":null,"output":2,"usd":0.0}),
        ] {
            append(store, USAGE, &row).unwrap();
        }
        let expected = json!({"input":15,"output":7,"known_usd":0.075,"unpriced":1,"incomplete":1});
        assert_eq!(summary(store).unwrap(), expected);
        fs::write(&file, b"{bad json}\n").unwrap();
        assert_eq!(summary(store).unwrap()["incomplete"], 1);
        for _ in 0..2 {
            append(store, USAGE, &json!({"offline":false,"input":u64::MAX})).unwrap();
        }
        assert!(summary(store).is_err());
    }

    #[test]
    fn the_matrix_keeps_the_last_test_per_harness_route_and_test_kind() {
        let root = tempfile::tempdir().unwrap();
        let store = root.path();
        let route = Route {
            provider: "local".into(),
            model: "m".into(),
            ..Default::default()
        };
        for (n, offline, model) in [
            (0, true, "m"),
            (1, false, "m"),
            (2, true, "m"),
            (3, false, "other"),
        ] {
            append(
                store,
                COMPATIBILITY,
                &json!({"id":"example","test":n,"route":{
                    "model":model, "offline":offline, "provider":"local"
                }}),
            )
            .unwrap();
        }
        let rows = latest_tests(store, Some(&route)).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["test"], 2);
        assert_eq!(rows[1]["test"], 1);
    }

    #[test]
    fn concurrent_writers_preserve_each_others_records() {
        let root = tempfile::tempdir().unwrap();
        std::thread::scope(|scope| {
            for id in 1..=4 {
                let store = root.path();
                scope.spawn(move || {
                    for n in 0..16 {
                        append(
                            store,
                            USAGE,
                            &json!({"n":n,"worker":id,"pad":"✓".repeat(2048)}),
                        )
                        .unwrap();
                    }
                });
            }
        });
        let keys: HashSet<_> = records(root.path(), USAGE)
            .iter()
            .map(|v| (v["worker"].as_u64().unwrap(), v["n"].as_u64().unwrap()))
            .collect();
        assert_eq!(keys.len(), 64);
    }
}
