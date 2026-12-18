//! Persist record identities. Resolve them in the restoring caller's scope.
//! A reference conveys no control of the process, broker or terminal.

use super::{catalog::invalid, Error};
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};
use th::search::Hit;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ProcessRef(String);

/// A name or ID resolves the current process record. An execution
/// reference also requires the selected store and launch to match.
#[derive(Deserialize, Serialize)]
#[serde(untagged)]
pub enum ProcessTarget {
    Process(String),
    Execution(super::ExecutionRef),
}

impl ProcessRef {
    pub fn id(&self) -> &str {
        &self.0
    }
}
impl TryFrom<String> for ProcessRef {
    type Error = Error;
    fn try_from(id: String) -> Result<Self, Error> {
        if id.len() != 12 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid(
                "Expected a 12-digit hexadecimal process record ID.",
            ));
        }
        Ok(Self(id.to_ascii_lowercase()))
    }
}
impl From<ProcessRef> for String {
    fn from(p: ProcessRef) -> String {
        p.0
    }
}

/// A session refers to the broker record and one event log segment.
/// A replacement session may reuse a harness-provided ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionRef {
    pub broker: ProcessRef,
    pub segment: std::num::NonZeroU32,
    #[serde(rename = "sessionId")]
    pub session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunRef {
    pub process: ProcessRef,
    pub run: u64,
    #[serde(with = "decimal")]
    pub start_ns: u64,
}

// Nanosecond times and operation ordinals can exceed JavaScript's integer range.
pub(super) mod decimal {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(n: &u64, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(n)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct OccurrenceRef {
    pub recording: RunRef,
    pub hit: Hit,
}

impl fmt::Display for OccurrenceRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let r = &self.recording;
        let h = self.hit;
        write!(
            f,
            "th1.{}.{}.{}.{}.{}.{}.{}.{}",
            r.process.id(),
            r.run,
            r.start_ns,
            if h.logical { "l" } else { "s" },
            h.at,
            h.time,
            h.op,
            h.line
        )
    }
}

impl FromStr for OccurrenceRef {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bad = || invalid("Use the occurrence reference returned by recording.search.read.");
        if s.len() > 160 {
            return Err(bad());
        }
        let mut fields = s.split('.');
        if fields.next() != Some("th1") {
            return Err(bad());
        }
        let process = ProcessRef::try_from(fields.next().ok_or_else(bad)?.to_owned())?;
        let number = |n: Option<&str>| n.and_then(|s| s.parse::<u64>().ok()).ok_or_else(bad);
        let run = number(fields.next())?;
        let start_ns = number(fields.next())?;
        let logical = match fields.next() {
            Some("l") => true,
            Some("s") => false,
            _ => return Err(bad()),
        };
        let hit = Hit {
            logical,
            at: number(fields.next())?,
            time: number(fields.next())?,
            op: number(fields.next())?,
            line: number(fields.next())?,
        };
        if fields.next().is_some()
            || run == 0
            || hit.at < start_ns
            || (logical && (hit.time != hit.at || hit.line == 0))
        {
            return Err(bad());
        }
        let r = Self {
            recording: RunRef {
                process,
                run,
                start_ns,
            },
            hit,
        };
        if r.to_string() != s {
            return Err(bad());
        }
        Ok(r)
    }
}
impl TryFrom<String> for OccurrenceRef {
    type Error = Error;
    fn try_from(s: String) -> Result<Self, Error> {
        s.parse()
    }
}
impl From<OccurrenceRef> for String {
    fn from(r: OccurrenceRef) -> String {
        r.to_string()
    }
}
