//! Launch identities survive record rewrites. The process record retains
//! recent outcomes when a new launch replaces the current one.
use super::{catalog::invalid, Error, ProcessRef};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use std::fmt::Write;

const RETAIN: usize = 32;

fn lower_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// The same local store identifier that a linked machine advertises.
/// An identifier never selects a store or grants access to it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct StoreRef(String);

impl TryFrom<String> for StoreRef {
    type Error = Error;
    fn try_from(text: String) -> Result<Self, Error> {
        if lower_hex(&text, 16) {
            Ok(Self(text))
        } else {
            Err(invalid(
                "Expected a 16-digit lowercase hexadecimal store ID.",
            ))
        }
    }
}

impl StoreRef {
    pub fn id(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct ExecutionId(String);

impl TryFrom<String> for ExecutionId {
    type Error = Error;
    fn try_from(text: String) -> Result<Self, Error> {
        if lower_hex(&text, 32) {
            Ok(Self(text))
        } else {
            Err(invalid(
                "Expected a 32-digit lowercase hexadecimal execution ID.",
            ))
        }
    }
}

impl ExecutionId {
    /// Assign once before launch. A restart supervisor keeps this identity
    /// while it supervises the children of that launch.
    pub fn generate() -> Result<Self, Error> {
        let mut bytes = [0u8; 16];
        OsRng
            .try_fill_bytes(&mut bytes)
            .map_err(|e| Error::Io(e.to_string()))?;
        Ok(Self(format!("{:032x}", u128::from_be_bytes(bytes))))
    }

    pub fn id(&self) -> &str {
        &self.0
    }

    /// Keep recent results in the same atomic replacement as the record.
    /// The compact field contains only IDs, exit codes and signal numbers.
    pub fn remember(&self, prior: &str, result: Option<Completion>) -> String {
        let mut out = String::new();
        for (id, exit) in std::iter::once((self.id(), result))
            .chain(recent(prior).filter(|(id, _)| *id != self.id()))
            .take(RETAIN)
        {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(id);
            if let Some(exit) = exit {
                let _ = write!(out, ":{}:{}", exit.code, exit.signal.unwrap_or(0));
            } else {
                out.push_str(":-");
            }
        }
        out
    }

    /// An absent outcome and an unknown exit status have distinct meanings.
    pub fn previous(&self, prior: &str) -> Option<Option<Completion>> {
        recent(prior)
            .find(|(id, _)| *id == self.id())
            .map(|(_, result)| result)
    }
}

/// A script can serialize this reference without any open descriptors.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionRef {
    pub store: StoreRef,
    pub process: ProcessRef,
    pub id: ExecutionId,
}

impl ExecutionRef {
    pub(super) fn identify(&self, reply: &mut super::Reply) {
        let data = &mut reply.body["data"];
        data["execution"] = serde_json::json!(self);
        data["process"] = serde_json::json!(self.process);
        data["store"] = serde_json::json!(self.store);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Completion {
    pub code: u8,
    pub signal: Option<u8>,
}

fn recent(text: &str) -> impl Iterator<Item = (&str, Option<Completion>)> {
    text.split_ascii_whitespace().filter_map(|entry| {
        let (id, value) = entry.split_once(':')?;
        if !lower_hex(id, 32) {
            return None;
        }
        if value == "-" {
            return Some((id, None));
        }
        let (status, term) = value.split_once(':')?;
        let code = status.parse().ok()?;
        let signal = Some(term.parse().ok()?).filter(|s| *s != 0);
        Some((id, Some(Completion { code, signal })))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_refs_validate_all_three_components() {
        let x = ExecutionRef {
            store: StoreRef::try_from("a".repeat(16)).unwrap(),
            process: ProcessRef::try_from("b".repeat(12)).unwrap(),
            id: ExecutionId::generate().unwrap(),
        };
        let v = serde_json::to_value(&x).unwrap();
        assert_eq!(
            serde_json::from_value::<ExecutionRef>(v.clone()).unwrap(),
            x
        );
        for key in ["store", "process", "id", "path"] {
            let mut y = v.clone();
            y[key] = serde_json::json!("../another");
            assert!(serde_json::from_value::<ExecutionRef>(y).is_err());
        }
    }

    #[test]
    fn history_is_bounded_and_never_substitutes_another_exit() {
        let id = |i: usize| ExecutionId(format!("{i:032x}"));
        let code = |c| {
            Some(Completion {
                code: c,
                signal: None,
            })
        };
        let mut prior = id(0).remember("", code(19));
        prior = id(1).remember(&prior, code(42));
        prior = id(2).remember(&prior, None);
        assert_eq!(id(0).previous(&prior), Some(code(19)));
        assert_eq!(id(1).previous(&prior), Some(code(42)));
        assert_eq!(id(2).previous(&prior), Some(None));
        assert_eq!(id(3).previous(&prior), None);
        for i in 3..=RETAIN {
            prior = id(i).remember(
                &prior,
                Some(Completion {
                    code: 143,
                    signal: Some(15),
                }),
            );
        }
        assert_eq!(id(0).previous(&prior), None);
        assert_eq!(id(1).previous(&prior), Some(code(42)));
        assert_eq!(id(3).previous(&prior).flatten().unwrap().signal, Some(15));
        assert_eq!(id(3).previous(&format!("{}:300:0", id(3).id())), None);
    }
}
