//! Build the default remote login from the same built-in harness as deployment.
use super::find_harness;

pub fn remote_login_script(harness: &str) -> Option<String> {
    let spec = find_harness(harness)?;
    // Only the canonical, compiled-in executable and arguments enter the script.
    let name = spec.name;
    let args = spec.login_args.join(" ");
    let cache = format!("$HOME/.cache/backmux/agents/{name}");
    let mut paths = vec![format!("$HOME/.local/bin/{name}")];
    match name {
        "opencode" => {
            paths.push(format!("$HOME/.opencode/bin/{name}"));
            paths.push(format!("{cache}/{name}"));
        }
        "agy" => {}
        _ => paths.push(format!("{cache}/node_modules/.bin/{name}")),
    }
    let paths = paths.join("\" \"");
    Some(format!(
        r#"for cli in "{paths}"; do
    if [ -x "$cli" ]; then exec "$cli" {args}; fi
done
if command -v {name} >/dev/null 2>&1; then exec {name} {args}; fi
echo 'backmux: {name} CLI is not installed on this machine; install it or pass a login command after --' >&2
exit 127"#
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::harnesses::all_harnesses;
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};

    #[test]
    fn remote_login_accepts_registry_names_and_uses_registered_arguments() {
        let home = tempfile::tempdir().unwrap();
        let bin = home.path().join(".local/bin");
        fs::create_dir_all(&bin).unwrap();
        for spec in all_harnesses() {
            let cli = bin.join(spec.name);
            fs::write(&cli, "#!/bin/sh\nprintf '%s' \"$*\"\n").unwrap();
            fs::set_permissions(&cli, fs::Permissions::from_mode(0o700)).unwrap();
            let script = remote_login_script(spec.registry_id).unwrap();
            assert_eq!(script, remote_login_script(spec.name).unwrap());
            for alias in spec.aliases {
                assert_eq!(script, remote_login_script(alias).unwrap());
            }
            let output = Command::new("/bin/sh")
                .env_clear()
                .env("HOME", home.path())
                .args(["-c", &script])
                .output()
                .unwrap();
            assert!(output.status.success());
            assert_eq!(output.stdout, spec.login_args.join(" ").as_bytes());
        }
        assert!(remote_login_script("unknown").is_none());
    }
}
