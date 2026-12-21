//! Two-tier Monty Python recipe registry: built-in `include_str!` recipes
//! shipped with the binary, overridden safely by `.backmux/scripts/<name>.py`.
use crate::api::{Config, Reply};
use crate::project::Project;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

const MAX_RECIPE_BYTES: usize = 65_536;

pub(super) struct BuiltinRecipe {
    pub name: &'static str,
    pub description: &'static str,
    pub source: &'static str,
}

const BUILTINS: &[BuiltinRecipe] = &[
    BuiltinRecipe {
        name: "todo_rollup",
        description: "Summarize project Todo counts by normalized state, open priority, proposals, and active runs.",
        source: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../scripts/recipes/todo_rollup.py"
        )),
    },
    BuiltinRecipe {
        name: "agent_discover",
        description: "Discover installed native agent CLIs, saved named profiles, activated accounts, and Vault key names.",
        source: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../scripts/recipes/agent_discover.py"
        )),
    },
    BuiltinRecipe {
        name: "agent_plan",
        description: "Build a multi-angle (by_harness / by_model) agent matrix filtered to activated accounts and Vault keys.",
        source: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../scripts/recipes/agent_plan.py"
        )),
    },
    BuiltinRecipe {
        name: "agent_custom",
        description: "Custom Agents Menu hook triggered by the [Custom] button (override in .backmux/scripts/agent_custom.py).",
        source: include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../scripts/recipes/agent_custom.py"
        )),
    },
];

pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

fn project_root(config: &Config) -> Option<std::path::PathBuf> {
    config
        .caller
        .cwd
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .and_then(|p| Project::resolve(&p))
        .map(|p| p.root)
}

fn read_override(root: &Path, name: &str) -> Result<Option<String>, Reply> {
    let dir = root.join(".backmux").join("scripts");
    if !dir.is_dir() {
        return Ok(None);
    }
    let path = dir.join(format!("{name}.py"));
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(&path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(Reply::fail(
                "invalid_recipe",
                "Cannot open project recipe override. Avoid symlinks and verify permissions.",
                "script",
            ))
        }
    };
    let meta = file.metadata().map_err(|_| {
        Reply::fail("invalid_recipe", "Cannot inspect recipe file.", "script")
    })?;
    if !meta.is_file() {
        return Err(Reply::fail(
            "invalid_recipe",
            "Recipe override must be a regular file.",
            "script",
        ));
    }
    if meta.len() > MAX_RECIPE_BYTES as u64 {
        return Err(Reply::fail(
            "invalid_recipe",
            "Recipe override exceeds 64 KiB.",
            "script",
        ));
    }
    let mut text = String::new();
    file.take(MAX_RECIPE_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .map_err(|_| {
            Reply::fail("invalid_recipe", "Recipe override must be UTF-8 text.", "script")
        })?;
    if text.len() > MAX_RECIPE_BYTES {
        return Err(Reply::fail(
            "invalid_recipe",
            "Recipe override exceeds 64 KiB.",
            "script",
        ));
    }
    Ok(Some(text))
}

pub(super) fn resolve(config: &Config, name: &str) -> Result<(String, &'static str), Reply> {
    if !valid_name(name) {
        return Err(Reply::fail(
            "invalid_recipe",
            "Recipe name must use lowercase letters, digits, '_' or '-' (1..64 chars).",
            "script",
        ));
    }
    if let Some(root) = project_root(config) {
        if let Some(src) = read_override(&root, name)? {
            return Ok((src, "project"));
        }
    }
    if let Some(b) = BUILTINS.iter().find(|r| r.name == name) {
        return Ok((b.source.to_owned(), "builtin"));
    }
    Err(Reply::fail(
        "recipe_not_found",
        "Unknown Monty recipe. See script.catalog for available recipes.",
        "script",
    ))
}

pub(super) fn list(config: &Config) -> Vec<Value> {
    let mut entries: BTreeMap<String, Value> = BTreeMap::new();
    for b in BUILTINS {
        entries.insert(
            b.name.to_owned(),
            json!({"name": b.name, "description": b.description, "tier": "builtin"}),
        );
    }
    if let Some(root) = project_root(config) {
        let dir = root.join(".backmux").join("scripts");
        if let Ok(rd) = std::fs::read_dir(dir) {
            for ent in rd.flatten() {
                let path = ent.path();
                if path.extension().and_then(|s| s.to_str()) != Some("py") {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                if !valid_name(stem) {
                    continue;
                }
                let desc = BUILTINS
                    .iter()
                    .find(|b| b.name == stem)
                    .map_or("Project Monty recipe override.", |b| b.description);
                entries.insert(
                    stem.to_owned(),
                    json!({"name": stem, "description": desc, "tier": "project"}),
                );
            }
        }
    }
    entries.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_at(root: &Path) -> Config {
        let mut c = Config::default();
        c.caller.cwd = Some(root.to_path_buf());
        c
    }

    #[test]
    fn resolves_builtin_and_prefers_project_override() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        let cfg = cfg_at(dir.path());
        let (src, tier) = resolve(&cfg, "todo_rollup").unwrap();
        assert_eq!(tier, "builtin");
        assert!(src.contains("todo.status"));

        let sdir = dir.path().join(".backmux/scripts");
        std::fs::create_dir_all(&sdir).unwrap();
        std::fs::write(sdir.join("todo_rollup.py"), "{\"override\": True}\n").unwrap();
        let (src2, tier2) = resolve(&cfg, "todo_rollup").unwrap();
        assert_eq!(tier2, "project");
        assert_eq!(src2, "{\"override\": True}\n");
        let items = list(&cfg);
        assert_eq!(items.iter().find(|v| v["name"] == "todo_rollup").unwrap()["tier"], "project");
    }

    #[test]
    fn rejects_invalid_names_symlinks_and_oversized_overrides() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        let cfg = cfg_at(dir.path());
        for bad in ["", "../etc", "UPPER", "a/b", "bad.py"] {
            assert!(resolve(&cfg, bad).is_err(), "{bad}");
        }
        let sdir = dir.path().join(".backmux/scripts");
        std::fs::create_dir_all(&sdir).unwrap();
        let target = dir.path().join("outside.py");
        std::fs::write(&target, "1\n").unwrap();
        std::os::unix::fs::symlink(&target, sdir.join("link.py")).unwrap();
        assert!(resolve(&cfg, "link").is_err());

        std::fs::write(sdir.join("huge.py"), "a".repeat(MAX_RECIPE_BYTES + 1)).unwrap();
        assert!(resolve(&cfg, "huge").is_err());
    }
}
