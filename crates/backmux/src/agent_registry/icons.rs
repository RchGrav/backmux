//! Embedded offline SVG pack and cached/online watermark artwork lookup.
use super::{find_harness, load_manifest_cached_only, same_harness_or_id, NativeAgentManifest};
use crate::util::sys::{parse_https_host, resolve_home_dir};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::OnceLock;
#[cfg(feature = "http")]
use std::time::Duration;
use std::{fs, io::Read, path::Path};

const LIMIT: u64 = 512 * 1024;
const EMBEDDED_ICONS_JSON: &str = include_str!("../../assets/harness_icons.json");

fn embedded_icons() -> &'static HashMap<String, String> {
    static MAP: OnceLock<HashMap<String, String>> = OnceLock::new();
    MAP.get_or_init(|| {
        serde_json::from_str(EMBEDDED_ICONS_JSON).expect("embedded harness_icons.json must be valid")
    })
}

/// Returns the embedded offline SVG artwork for a curated harness ID or alias.
pub fn embedded_harness_icon(id: &str) -> Option<&'static str> {
    let map = embedded_icons();
    if let Some(svg) = map.get(id) {
        return Some(svg.as_str());
    }
    let key = id.trim().to_ascii_lowercase();
    if let Some(svg) = map.get(&key) {
        return Some(svg.as_str());
    }
    let spec = find_harness(id)?;
    map.get(spec.id)
        .or_else(|| spec.legacy_of.and_then(|parent| map.get(parent)))
        .map(String::as_str)
}

fn read_svg(path: &Path) -> Option<String> {
    let mut text = String::new();
    let file = fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    file.take(LIMIT + 1).read_to_string(&mut text).ok()?;
    (text.len() <= LIMIT as usize && text.contains("<svg")).then_some(text)
}

fn lookup(manifest: &NativeAgentManifest, home: &Path, id: &str) -> Option<String> {
    let agent = manifest
        .agents
        .iter()
        .find(|entry| entry.id.eq_ignore_ascii_case(id))
        .or_else(|| {
            manifest
                .agents
                .iter()
                .find(|entry| same_harness_or_id(&entry.id, id))
        });
    if let Some(agent) = agent {
        if let Some(url) = agent.icon.as_deref() {
            if let Some(local) = url.strip_prefix("file://") {
                return manifest.source_is_local_file.then(|| read_svg(Path::new(local))).flatten();
            }
            if parse_https_host(url).is_ok() {
                let key = Sha256::digest(format!("{url}\n{}", agent.version));
                let path = home
                    .join(".cache/backmux/icons")
                    .join(format!("{key:x}.svg"));
                if let Some(text) = read_svg(&path) {
                    return Some(text);
                }
                if let Some(svg) = embedded_harness_icon(&agent.id).or_else(|| embedded_harness_icon(id)) {
                    return Some(svg.to_string());
                }
                #[cfg(feature = "http")]
                {
                    let opts = crate::http_client::RequestOpts {
                        timeout: Duration::from_secs(6),
                        max_bytes: LIMIT as usize,
                        ..Default::default()
                    };
                    let text = crate::http_client::get_text(
                        url,
                        &[("Accept", "image/svg+xml")],
                        &[],
                        &opts,
                    )
                    .ok()?;
                    if !text.contains("<svg") {
                        return None;
                    }
                    let _ = super::write_cache_atomic(&path, &text);
                    return Some(text);
                }
                #[cfg(not(feature = "http"))]
                {
                    let _ = (url, path);
                    return None;
                }
            }
        }
    }
    embedded_harness_icon(id).map(str::to_string)
}

pub fn harness_icon(id: &str) -> Option<String> {
    let home = resolve_home_dir().ok()?;
    lookup(&load_manifest_cached_only(&home), &home, id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_artwork_requires_local_registry_override() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("example.svg");
        fs::write(&path, "<svg/>").unwrap();
        let mut source = super::super::builtin_manifest();
        let entry = source.agents.iter_mut().find(|a| a.id == "codex").unwrap();
        entry.icon = Some(format!("file://{}", path.display()));
        assert!(lookup(&source, dir.path(), "codex-acp").is_none());
        source.source_is_local_file = true;
        assert_eq!(lookup(&source, dir.path(), "codex-acp").as_deref(), Some("<svg/>"));
        assert!(lookup(&source, dir.path(), "unknown").is_none());
    }

    #[test]
    fn embedded_pack_covers_all_47_harnesses_offline() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = super::super::builtin_manifest();
        assert_eq!(manifest.agents.len(), 47);
        for agent in &manifest.agents {
            let svg = lookup(&manifest, dir.path(), &agent.id)
                .unwrap_or_else(|| panic!("missing offline SVG for {}", agent.id));
            assert!(svg.contains("<svg"), "invalid SVG for {}", agent.id);
        }
    }
}
