//! DimCode imports providers from its private home on the first command.
use super::{json, Command, Path, Result};
use crate::acp::pid_wait::wait_child_exit;
use std::fs;
use std::process::Stdio;
use std::time::Duration;

pub(super) fn configure(cmd: &Command, home: &Path, api: &str, token: &str) -> Result<()> {
    let program = Path::new(cmd.get_program());
    if !program.is_absolute() || !cmd.get_args().eq(["acp"]) {
        return Err("Use the installed DimCode ACP command to select a provider.".into());
    }
    let dir = home.join(".dimcode/v2");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    fs::write(
        dir.join("config.json"),
        json!({"defaultProvider":"backmux","defaultModel":"bmux"}).to_string(),
    )
    .map_err(|e| e.to_string())?;
    fs::write(
        dir.join("providers.json"),
        json!({"providers":[{
            "providerId":"backmux","adapter":"openai-compatible","apiKey":token,"baseUrl":api
        }]})
        .to_string(),
    )
    .map_err(|e| e.to_string())?;

    // Version 0.5.38 imports the endpoint and key but omits custom models.
    // Register the alias before ACP starts. Keep the token out of argv.
    let path = cmd
        .get_envs()
        .find(|(k, _)| *k == "PATH")
        .and_then(|(_, v)| v.map(ToOwned::to_owned))
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    let mut child = Command::new(program)
        .args(["provider", "update", "backmux", "--model", "bmux"])
        .env_clear()
        .env("HOME", home)
        .env("PATH", path)
        .current_dir(home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Cannot start DimCode provider setup. {e}"))?;
    let error = match wait_child_exit(&mut child, Duration::from_secs(7)) {
        Ok(Some(status)) if status.success() => return Ok(()),
        Ok(Some(status)) => return Err(format!("DimCode rejected the provider model ({status}).")),
        Ok(None) => "DimCode provider setup timed out.".to_string(),
        Err(e) => format!("Cannot wait for DimCode provider setup. {e}"),
    };
    let _ = child.kill();
    let _ = child.wait();
    Err(error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn dimcode_imports_a_private_provider_before_registering_its_model() {
        assert!(super::super::verified_proxy("dimcode"));
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("private home");
        let exe = root.path().join("dimcode");
        fs::write(
            &exe,
            r#"#!/bin/sh
test "$HOME" -ef . && test -s .dimcode/v2/providers.json || exit 1
printf '%s\n' "$@" > args
"#,
        )
        .unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        let mut cmd = Command::new(&exe);
        cmd.arg("acp");
        super::super::setup(
            &mut cmd,
            "dimcode",
            "http://127.0.0.1:1234",
            "local-token",
            &home,
        )
        .unwrap();
        assert!(cmd.get_args().eq(["acp"]));
        assert_eq!(
            fs::read_to_string(home.join("args")).unwrap(),
            "provider\nupdate\nbackmux\n--model\nbmux\n"
        );
        let read = |name: &str| -> serde_json::Value {
            serde_json::from_slice(&fs::read(home.join(".dimcode/v2").join(name)).unwrap()).unwrap()
        };
        let prefs = read("config.json");
        let provider = &read("providers.json")["providers"][0];
        assert_eq!(prefs["defaultProvider"], provider["providerId"]);
        assert_eq!(prefs["defaultModel"], "bmux");
        assert_eq!(provider["baseUrl"], "http://127.0.0.1:1234/v1");
        assert_eq!(provider["apiKey"], "local-token");
        assert_eq!(provider["adapter"], "openai-compatible");
        fs::write(&exe, "#!/bin/sh\nexit 3\n").unwrap();
        assert!(configure(&cmd, &home, "unused", "unused").is_err());
    }

    #[test]
    fn dimcode_does_not_run_provider_setup_for_custom_commands() {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = Command::new("/bin/true");
        cmd.args(["acp", "--custom"]);
        assert!(configure(&cmd, dir.path(), "unused", "unused").is_err());
        assert!(!dir.path().join(".dimcode").exists());
    }
}
