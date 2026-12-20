//! Resolve artwork only for the harness in view. Run on the compositor's worker.
use super::{load_registry_cached_only, resolve_home_dir, write_cache_atomic, AcpRegistry};
use crate::acp::{harnesses::same_harness_or_id, registry_net::parse_https_host};
use sha2::{Digest, Sha256};
use std::{fs, io::Read, path::Path, time::Duration};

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

fn lookup(registry: &AcpRegistry, home: &Path, id: &str) -> Option<String> {
    let agent = registry
        .agents
        .iter()
        .find(|entry| entry.id.eq_ignore_ascii_case(id))
        .or_else(|| {
            registry
                .agents
                .iter()
                .find(|entry| same_harness_or_id(&entry.id, id))
        })?;
    let url = agent.icon.as_deref()?;
    if registry.source_is_local_file {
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
    let http: ureq::Agent = ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(6)))
        .build()
        .into();
    let text = http
        .get(url)
        .header("Accept", "image/svg+xml")
        .call()
        .ok()?
        .body_mut()
        .with_config()
        .limit(LIMIT)
        .read_to_string()
        .ok()?;
    if !text.contains("<svg") {
        return None;
    }
    let _ = write_cache_atomic(&path, &text);
    Some(text)
}

pub fn harness_icon(id: &str) -> Option<String> {
    let home = resolve_home_dir().ok()?;
    lookup(&load_registry_cached_only(&home), &home, id)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_artwork_requires_an_explicit_local_registry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("example.svg");
        fs::write(&path, "<svg/>").unwrap();
        let mut source = super::super::builtin_fallback_registry();
        let entry = source.agents.iter_mut().find(|a| a.id == "codex").unwrap();
        entry.icon = Some(format!("file://{}", path.display()));
        assert!(lookup(&source, dir.path(), "codex-acp").is_none());
        source.source_is_local_file = true;
        assert_eq!(
            lookup(&source, dir.path(), "codex-acp").as_deref(),
            Some("<svg/>")
        );
        assert!(lookup(&source, dir.path(), "unknown").is_none());
    }
}
