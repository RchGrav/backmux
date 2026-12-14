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
