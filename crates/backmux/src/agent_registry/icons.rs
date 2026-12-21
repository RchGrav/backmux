//! Fetch and cache SVG watermark artwork for the agent harness in view.
use super::{load_manifest_cached_only, same_harness_or_id, NativeAgentManifest};
use crate::util::sys::{parse_https_host, resolve_home_dir};
use sha2::{Digest, Sha256};
#[cfg(feature = "http")]
use std::time::Duration;
use std::{fs, io::Read, path::Path};

const LIMIT: u64 = 512 * 1024;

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
        })?;
    let url = agent.icon.as_deref()?;
    if manifest.source_is_local_file {
        if let Some(local) = url.strip_prefix("file://") {
            return read_svg(Path::new(local));
        }
    }
    parse_https_host(url).ok()?;
    let key = Sha256::digest(format!("{url}\n{}", agent.version));
    let path = home
        .join(".cache/backmux/icons")
        .join(format!("{key:x}.svg"));
    if let Some(text) = read_svg(&path) {
        return Some(text);
    }
    #[cfg(feature = "http")]
    {
        let opts = crate::http_client::RequestOpts {
            timeout: Duration::from_secs(6),
            max_bytes: LIMIT as usize,
            ..Default::default()
        };
        let text = crate::http_client::get_text(url, &[("Accept", "image/svg+xml")], &[], &opts).ok()?;
        if !text.contains("<svg") {
            return None;
        }
        let _ = super::write_cache_atomic(&path, &text);
        Some(text)
    }
    #[cfg(not(feature = "http"))]
    {
        let _ = (url, path);
        None
    }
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
}
