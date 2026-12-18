//! Read the selected installation's provider declarations as data. No
//! account settings, extra CLI commands or provider requests are necessary.
use super::{by_name, find_harness, KEYS};
use crate::acp::registry::find_on_path;
use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Definition {
    pub provider: String,
    pub label: String,
    pub variable: String,
    pub doc: Option<String>,
    pub description: Option<String>,
}

impl Definition {
    pub fn matches(&self, name: &str) -> bool {
        self.variable == name || by_name(name).is_some_and(|k| k.variable == self.variable)
    }
    pub fn target(&self, harness: &str) -> &str {
        if harness == "cline" {
            "CLINE_API_KEY"
        } else {
            &self.variable
        }
    }
    pub fn description(&self) -> String {
        self.description.clone().unwrap_or_else(|| {
            format!(
                "Use a {} API key to connect directly through this agent.",
                self.label
            )
        })
    }
}

impl From<super::Key> for Definition {
    fn from(k: super::Key) -> Self {
        Self {
            provider: k.provider.into(),
            label: k.label.into(),
            variable: k.variable.into(),
            doc: None,
            description: None,
        }
    }
}

fn definition(id: &str, var: &str, name: Option<&str>) -> Option<Definition> {
    if !crate::bmux::providers::valid(id)
        || !crate::bmux::models_dev::variable(var)
        || matches!(
            var,
            "CLINE_API_KEY" | "AZURE_OPENAI_API_KEY" | "GOOGLE_CLOUD_API_KEY"
        )
        || !id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"-_".contains(&c))
    {
        return None;
    }
    let label = name
        .filter(|s| crate::bmux::models_dev::safe_text(s))
        .or_else(|| by_name(var).map(|k| k.label))
        .unwrap_or(id);
    Some(Definition {
        provider: id.into(),
        label: label.into(),
        variable: var.into(),
        doc: None,
        description: None,
    })
}

fn field<'a>(s: &'a str, pattern: &str) -> Option<&'a str> {
    let (_, value) = s.split_once(pattern)?;
    value.split_once('"').map(|(v, _)| v)
}

fn embedded(id: &str, bytes: &[u8]) -> Option<Definition> {
    let s = std::str::from_utf8(&bytes[..bytes.iter().position(|b| *b == b'}')?]).ok()?;
    let (provider, rest) = s.split_once('"')?;
    let (var, doc) = if id == "cline" {
        // Local model discovery supersedes the bundled cloud record.
        if provider == "ollama" {
            return None;
        }
        if !rest.starts_with(",name:\"")
            || !rest.contains(",family:")
            || !rest.contains(",defaultModelId:")
            || !rest.contains(",modelsProviderId:")
        {
            return None;
        }
        let raw = rest.split_once(",apiKeyEnv:[")?.1.split_once(']')?.0;
        let vars = serde_json::from_str::<Vec<String>>(&format!("[{raw}]")).ok()?;
        let key = match vars.as_slice() {
            [k] => k.clone(),
            _ if provider == "gemini" && vars.iter().any(|k| k == "GEMINI_API_KEY") => {
                "GEMINI_API_KEY".into()
            }
            _ => return None,
        };
        (key, field(rest, ",docsUrl:\""))
    } else {
        let (key, tail) = rest.strip_prefix(",env:[\"")?.split_once("\"]")?;
        let key = if provider == "google" && key.split("\",\"").any(|v| v == "GEMINI_API_KEY") {
            "GEMINI_API_KEY"
        } else {
            key
        };
        // The OpenCode ACP model selector omits these SDK records. Recheck
        // against the installed adapter with tests/check_installed_providers.py.
        if matches!(provider, "lilac" | "perplexity") {
            return None;
        }
        if !tail.starts_with(",npm:\"")
            || !tail.contains(",models:{")
            || tail.ends_with(",models:{")
        {
            return None;
        }
        (key.to_owned(), field(tail, ",doc:\""))
    };
    let mut def = definition(provider, &var, field(rest, ",name:\""))?;
    def.doc = doc
        .filter(|s| crate::bmux::models_dev::public_url(s))
        .map(str::to_owned);
    if id == "cline" {
        def.description = field(rest, ",description:\"")
            .filter(|s| {
                !s.ends_with("provider from models.dev") && crate::bmux::models_dev::safe_text(s)
            })
            .map(str::to_owned);
    }
    Some(def)
}

fn binary(id: &str, path: &Path) -> Option<Vec<Definition>> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut file = file.take(512 * 1024 * 1024);
    let mut map = BTreeMap::new();
    // Both Bun bundles expose literal provider records. Bound the record
    // length and carry partial records across read boundaries.
    let marker = aho_corasick::AhoCorasick::new(["{id:\""]).ok()?;
    const RECORD: usize = 4096;
    let mut buf = vec![0u8; 256 * 1024];
    let mut start = 0;
    loop {
        let n = file.read(&mut buf[start..]).ok()?;
        let len = start + n;
        let end = if n == 0 {
            len
        } else {
            len.saturating_sub(RECORD)
        };
        for m in marker
            .find_iter(&buf[..len])
            .take_while(|m| m.start() < end)
        {
            if let Some(k) = embedded(id, &buf[m.end()..len.min(m.end() + RECORD)]) {
                // Later definitions can override a generated model entry.
                map.insert(k.provider.clone(), k);
            }
        }
        if n == 0 {
            break;
        }
        buf.copy_within(end..len, 0);
        start = len - end;
    }
    Some(map.into_values().collect())
}

fn executable(arg: &str) -> Option<PathBuf> {
    if Path::new(arg).is_absolute() {
        Some(arg.into())
    } else {
        find_on_path(&std::env::var("PATH").ok()?, arg)
    }?
    .canonicalize()
    .ok()
}

fn pi() -> Option<Vec<Definition>> {
    let bin = executable("pi").or_else(|| {
        crate::acp::registry::resolve_home_dir()
            .ok()?
            .join(".cache/backmux/eval/pi-acp/pi/node_modules/.bin/pi")
            .canonicalize()
            .ok()
    })?;
    let dir = bin
        .ancestors()
        .find(|p| p.ends_with("node_modules"))?
        .join("@earendil-works/pi-ai/dist");
    let text = std::fs::read_to_string(dir.join("env-api-keys.js")).ok()?;
    let env = text.split_once("const envMap = {")?.1.split_once("};")?.0;
    let mut vars = env
        .lines()
        .filter_map(|s| {
            let (id, var) = s.trim().split_once(": \"")?;
            Some((id.trim_matches('"'), var.strip_suffix("\",")?))
        })
        .collect::<Vec<_>>();
    if text.contains("ANTHROPIC_API_KEY_ENV = \"ANTHROPIC_API_KEY\"")
        && text.contains("provider === \"anthropic\"")
    {
        vars.push(("anthropic", "ANTHROPIC_API_KEY"))
    }
    Some(
        vars.into_iter()
            .filter_map(|(id, var)| {
                // Cloudflare also needs an account or gateway ID.
                if var == "CLOUDFLARE_API_KEY" {
                    return None;
                }
                let k = definition(id, var, None)?;
                let path = dir.join(format!("providers/data/{id}.json"));
                let bytes = std::fs::read(path).ok()?;
                bytes
                    .windows(13)
                    .any(|s| s == br#""type":"chat""#)
                    .then_some(k)
            })
            .collect(),
    )
}

pub(crate) fn installed(id: &str, argv: &[String]) -> Vec<Definition> {
    match id {
        "cline" | "opencode" => {
            let Some(mut path) = argv.first().and_then(|a| executable(a)) else {
                return vec![];
            };
            if id == "cline"
                && path.ends_with("cline/bin/cline")
                && path.with_file_name(".cline").is_file()
            {
                path.set_file_name(".cline");
            }
            binary(id, &path).unwrap_or_default()
        }
        "pi-acp" => pi().unwrap_or_default(),
        _ => KEYS
            .iter()
            .copied()
            .filter(|k| {
                find_harness(id)
                    .is_some_and(|s| s.secret_mappings.iter().any(|(v, _)| *v == k.variable))
            })
            .map(Into::into)
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installed_declarations_drive_bindings_and_change_with_the_adapter() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let argv = [file.path().display().to_string()];
        let update = |record: &str| std::fs::write(file.path(), record).unwrap();
        update(
            r#"{id:"newvendor",env:["NEWVENDOR_API_KEY"],npm:"@sdk",name:"New Vendor",models:{demo:{}}}"#,
        );
        let keys = installed("opencode", &argv);
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].variable, "NEWVENDOR_API_KEY");
        assert!(installed("cline", &argv).is_empty());
        update(
            r#"{id:"newvendor",name:"New Vendor",family:"openai-compatible",modelsProviderId:"newvendor",defaultModelId:"chat",apiKeyEnv:["NEWVENDOR_API_KEY"]}"#,
        );
        assert!(installed("opencode", &argv).is_empty());
        let keys = installed("cline", &argv);
        assert_eq!(keys[0].target("cline"), "CLINE_API_KEY");
        update(r#"{id:"newvendor",env:["PATH"],npm:"@sdk",name:"New Vendor",models:{demo:{}}}"#);
        assert!(installed("opencode", &argv).is_empty());
    }
}
