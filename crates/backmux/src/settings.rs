use std::path::{Path, PathBuf};

/// `<home>/.config/backmux/config`.
pub fn settings_path(home: &Path) -> PathBuf {
    home.join(".config/backmux/config")
}

/// The value of setting `name` in the config text, or `None` when unset.
pub fn setting_in(text: &str, name: &str) -> Option<String> {
    let mut found = None;
    for line in text.lines() {
        let line = line.trim_start_matches([' ', '\t']);
        if line.starts_with('#') {
            continue;
        }
        let end = line.find([' ', '\t']).unwrap_or(line.len());
        if &line[..end] == name {
            found = Some(line[end..].trim_matches([' ', '\t', '\r']).to_string());
        }
    }
    found
}
