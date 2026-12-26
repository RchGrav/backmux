//! Curated native agent harness database backed by `assets/harnesses.json`.
//!
//! All 46 upstream ACP registry entries (unwrapped to real native CLIs with
//! `-acp` flags stripped) plus `aider` (= 47 harnesses) live in the embedded
//! database with zero hardcoded tiny `BUILTINS` list.

use serde::Deserialize;
use std::sync::OnceLock;

const CURATED_DB_JSON: &str = include_str!("../../assets/harnesses.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinHarness {
    pub id: &'static str,
    pub registry_raw_id: &'static str,
    pub version: &'static str,
    pub display_name: &'static str,
    pub compact_name: &'static str,
    pub description: &'static str,
    pub bin: &'static str,
    pub aliases: &'static [&'static str],
    pub icon_url: Option<&'static str>,
    pub login_args: &'static [&'static str],
    pub skip_permissions_args: &'static [&'static str],
    pub permission_conflict_flags: &'static [&'static str],
    pub env_overrides: &'static [(&'static str, &'static str)],
    pub secret_mappings: &'static [(&'static str, &'static str)],
    pub account_markers: &'static [&'static str],
    pub default_models: &'static [&'static str],
    pub legacy_of: Option<&'static str>,
    pub detail_toggle_key: Option<&'static str>,
    pub distribution_json: &'static str,
}

impl BuiltinHarness {
    pub fn is_legacy(&self) -> bool {
        self.legacy_of.is_some()
    }
}

#[derive(Deserialize)]
struct RawDb {
    harnesses: Vec<RawHarness>,
}

#[derive(Deserialize)]
struct RawHarness {
    id: String,
    registry_raw_id: String,
    #[serde(default = "default_version")]
    version: String,
    display_name: String,
    compact_name: String,
    #[serde(default)]
    description: String,
    bin: String,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    icon_url: Option<String>,
    #[serde(default)]
    login_args: Vec<String>,
    #[serde(default)]
    skip_permissions_args: Vec<String>,
    #[serde(default)]
    permission_conflict_flags: Vec<String>,
    #[serde(default)]
    env_overrides: Vec<(String, String)>,
    #[serde(default)]
    secret_mappings: Vec<(String, String)>,
    #[serde(default)]
    account_markers: Vec<String>,
    #[serde(default)]
    default_models: Vec<String>,
    #[serde(default)]
    legacy_of: Option<String>,
    #[serde(default)]
    detail_toggle_key: Option<String>,
    #[serde(default)]
    distribution: serde_json::Value,
}

fn default_version() -> String {
    "latest".to_string()
}

fn leak_str(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

fn leak_str_slice(v: Vec<String>) -> &'static [&'static str] {
    let items: Vec<&'static str> = v.into_iter().map(leak_str).collect();
    Box::leak(items.into_boxed_slice())
}

fn leak_pair_slice(v: Vec<(String, String)>) -> &'static [(&'static str, &'static str)] {
    let items: Vec<(&'static str, &'static str)> =
        v.into_iter().map(|(a, b)| (leak_str(a), leak_str(b))).collect();
    Box::leak(items.into_boxed_slice())
}

/// Returns all 47 curated native harness records loaded once from the embedded database.
pub(super) fn curated_harnesses() -> &'static [BuiltinHarness] {
    static HARNESSES: OnceLock<Vec<BuiltinHarness>> = OnceLock::new();
    HARNESSES
        .get_or_init(|| {
            let db: RawDb =
                serde_json::from_str(CURATED_DB_JSON).expect("embedded harnesses.json must be valid");
            db.harnesses
                .into_iter()
                .map(|r| BuiltinHarness {
                    id: leak_str(r.id),
                    registry_raw_id: leak_str(r.registry_raw_id),
                    version: leak_str(r.version),
                    display_name: leak_str(r.display_name),
                    compact_name: leak_str(r.compact_name),
                    description: leak_str(r.description),
                    bin: leak_str(r.bin),
                    aliases: leak_str_slice(r.aliases),
                    icon_url: r.icon_url.map(leak_str),
                    login_args: leak_str_slice(r.login_args),
                    skip_permissions_args: leak_str_slice(r.skip_permissions_args),
                    permission_conflict_flags: leak_str_slice(r.permission_conflict_flags),
                    env_overrides: leak_pair_slice(r.env_overrides),
                    secret_mappings: leak_pair_slice(r.secret_mappings),
                    account_markers: leak_str_slice(r.account_markers),
                    default_models: leak_str_slice(r.default_models),
                    legacy_of: r.legacy_of.map(leak_str),
                    detail_toggle_key: r.detail_toggle_key.map(leak_str),
                    distribution_json: leak_str(
                        serde_json::to_string(&r.distribution).unwrap_or_else(|_| "{}".to_string()),
                    ),
                })
                .collect()
        })
        .as_slice()
}
