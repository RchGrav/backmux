use super::*;
use crate::acp::{registry::*, registry_detect::resolve_installed_agent_in};
use serde_json::json;
use std::os::unix::fs::{symlink, PermissionsExt};

fn executable(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn args(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_owned).collect()
}

#[test]
fn minion_uses_the_exact_launcher_pins_from_one_python_environment() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let dir = agent_install_dir(home, "minion-code", "0.1.44");
    let wrapper = dir.join("acp-run");
    executable(&wrapper);
    let script = r#"#!/bin/sh
# This installation requires the older ACP library.
exec uvx --with agent-client-protocol==0.7.1 -- minion-code@0.1.44 acp "$@"
"#;
    fs::write(&wrapper, script).unwrap();
    let marker = json!({
        "version":"0.1.44","package":"minion-code@0.1.44","args":["acp"],"env":{}
    });
    fs::write(dir.join(".approved"), marker.to_string()).unwrap();
    let argv = vec![wrapper.to_str().unwrap().to_owned()];
    let cache = home.join("cache");
    let choose = || minion_launcher(home, &cache, &argv);
    let root = cache.join(".cache/uv/archive-v0");
    let package = |key: &str, name: &str, version: &str| {
        let meta = format!("{}-{version}.dist-info", name.replace('-', "_"));
        let site = root
            .join(key)
            .join("lib/python3.12/site-packages")
            .join(meta);
        fs::create_dir_all(&site).unwrap();
        fs::write(
            site.join("METADATA"),
            format!("Name: {name}\nVersion: {version}\n"),
        )
        .unwrap();
    };
    for key in ["a", "b"] {
        executable(&root.join(key).join("bin/minion-code"));
        executable(&root.join(key).join("bin/python"));
    }
    package("a", "minion-code", "0.1.44");
    package("a", "agent-client-protocol", "1.1.0");
    package("b", "agent-client-protocol", "0.7.1");
    assert!(choose().is_none());
    package("b", "minion-code", "0.1.44");
    assert_eq!(
        choose(),
        Some(root.join("b/bin/minion-code").canonicalize().unwrap())
    );
    assert!(minion_launcher(home, &cache, &[argv[0].clone(), "--other".into()]).is_none());
    fs::write(&wrapper, script.replace("0.7.1", "0.8.0")).unwrap();
    assert!(choose().is_none());
    fs::write(&wrapper, format!("{script}echo custom\n")).unwrap();
    assert!(choose().is_none());
    fs::write(&wrapper, script).unwrap();
    fs::remove_file(dir.join(".approved")).unwrap();
    assert!(choose().is_none());
}

#[test]
fn approval_selects_the_same_scoped_package_for_native_and_isolated_sessions() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let pkg = json!({"package":"@scope/example@1.2.3","args":["--stdio"],"env":{"EXAMPLE":"yes"}});
    let reg: AcpRegistry = serde_json::from_value(json!({"agents":[{
        "id":"example","version":"2.0.0","distribution":{"npx":pkg}
    }]}))
    .unwrap();
    let cache = home.join(".cache/backmux/eval/example");
    let dist = cache.join(".npm/_npx/one/node_modules/@scope/example");
    let program = dist.join("bin/main.js");
    executable(&program);
    executable(&home.join("npx"));
    fs::write(
        dist.join("package.json"),
        json!({"name":"@scope/example","version":"1.2.3","bin":"./bin/main.js"}).to_string(),
    )
    .unwrap();

    let launch = || resolve_installed_agent_in(&reg, "example", home.to_str().unwrap(), home);
    assert!(launch().is_none());
    let install = agent_install_dir(home, "example", "2.0.0");
    fs::create_dir_all(&install).unwrap();
    let mut marker = pkg;
    marker["version"] = json!("2.0.0");
    fs::write(install.join(".approved"), marker.to_string()).unwrap();

    let (argv, env) = launch().unwrap();
    assert_eq!(argv, [program.to_str().unwrap(), "--stdio"]);
    assert_eq!(env, [("EXAMPLE".into(), "yes".into())]);
    let mut argv = args("npx -y -- @scope/example@1.2.3 --stdio");
    resolve_package("example", &cache, Path::new("/work"), &mut argv).unwrap();
    assert_eq!(
        argv,
        [
            "/work/.npm/_npx/one/node_modules/@scope/example/bin/main.js",
            "--stdio"
        ]
    );
    fs::remove_file(program).unwrap();
    assert_eq!(
        launch().unwrap().0,
        args("npx -y -- @scope/example@1.2.3 --stdio")
    );
}

#[test]
fn invalid_cache_entries_leave_the_approved_command_unchanged() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let pkg = root.join(".npm/_npx/cache/node_modules/demo");
    let other = root.join("outside");
    executable(&other);
    executable(&pkg.join("demo"));
    symlink(&other, pkg.join("link")).unwrap();
    let original = args("npx -y -- demo@1.0.0 --stdio");
    for meta in [
        json!({"name":"demo","version":"2.0.0","bin":"demo"}),
        json!({"name":"other","version":"1.0.0","bin":"demo"}),
        json!({"name":"demo","version":"1.0.0","bin":other}),
        json!({"name":"demo","version":"1.0.0","bin":"../demo/demo"}),
        json!({"name":"demo","version":"1.0.0","bin":"link"}),
        json!({"name":"demo","version":"1.0.0","bin":"missing"}),
        json!({"name":"demo","version":"1.0.0","bin":{"one":"demo","two":"other"}}),
    ] {
        fs::write(pkg.join("package.json"), meta.to_string()).unwrap();
        let mut argv = original.clone();
        assert!(
            resolve_package("example", root, root, &mut argv).is_err(),
            "{meta}"
        );
        assert_eq!(argv, original);
    }
    for bad in [
        "../relative@1",
        "/absolute@1",
        "a/b@1",
        "@scope/../test@1",
        "pkg@latest",
        "pkg@^1",
    ] {
        assert!(npm_pin(&args(&format!("npx -y -- {bad}"))).is_err());
    }
    assert_eq!(
        npm_bin(&json!({"one":"demo","two":"demo"}), "demo"),
        Some("demo")
    );
    assert_eq!(
        npm_bin(
            &json!({"example":"not-this","demo":"actual"}),
            "@scope/demo"
        ),
        Some("actual")
    );
}

#[test]
fn uv_uses_the_approved_version_and_preserves_the_arguments() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let old = root.join(".cache/uv/archive-v0/a");
    let current = root.join(".cache/uv/archive-v0/b");
    for (env, version) in [(&old, "0.9.9"), (&current, "1.0.0")] {
        executable(&env.join("bin/fast-agent-acp"));
        let dir = env.join(format!(
            "lib/python3.12/site-packages/fast_agent_acp-{version}.dist-info"
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("METADATA"),
            format!("Name: fast-agent-acp\nVersion: {version}\n"),
        )
        .unwrap();
    }
    let mut argv = args("uvx -- fast-agent-acp==1.0.0 -x --extra");
    resolve_package("fast-agent", root, Path::new("/work"), &mut argv).unwrap();
    assert_eq!(
        argv,
        [
            "/work/.cache/uv/archive-v0/b/bin/fast-agent-acp",
            "-x",
            "--extra"
        ]
    );
    let mut custom = args("custom-agent --flag");
    resolve_package("fast-agent", root, root, &mut custom).unwrap();
    assert_eq!(custom, ["custom-agent", "--flag"]);
}
