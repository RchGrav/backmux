use super::*;
use crate::acp::{
    event_log::{EventDir, EventLog},
    sock,
};
use serde_json::json;

#[test]
fn descriptions_match_validation_and_never_expose_launcher_internals() {
    let config = Config::default();
    let mut count = 0;
    for spec in config.actions() {
        count += 1;
        let name = spec["name"].as_str().unwrap();
        assert_eq!(spec, config.describe_action(name).unwrap());
        assert!(spec.get("command").is_none());
        assert!(config.validate(name, &spec["example"]).is_ok(), "{name}");
    }
    assert!(count > 0);
    assert!(config.describe_action("policy.apply").is_ok());
    assert!(config.describe_action("bmux.providers.list").is_err());
    let mut host = Host::open(config).unwrap();
    assert!(host.call("bmux.credentials.list", json!({}), None).is_err());
}

#[test]
fn recorded_sessions_retain_distinct_identities_when_a_harness_reuses_an_id() {
    let tmp = tempfile::tempdir().unwrap();
    let id = "812345abcdef";
    let path = sock::broker_event_log_path(tmp.path(), id).unwrap();
    let mask = SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap();
    let mut log = EventLog::open_latest_segment(&path, Arc::new(mask)).unwrap();
    log.append(
        EventDir::Broker,
        json!({"type":"session_started","sessionId":"reused"}),
    )
    .unwrap();
    log.append(EventDir::A2c, json!({"text":"before"})).unwrap();
    log.start_next_segment().unwrap();
    log.append(
        EventDir::Broker,
        json!({"type":"session_replaced","old":"reused","new":"reused"}),
    )
    .unwrap();
    log.append(EventDir::A2c, json!({"text":"after"})).unwrap();
    drop(log);
    let mut app = Application::new(tmp.path().to_owned());
    // An exact record ID and the log suffice even when no executable exists.
    app.actions().unwrap().config.backmux_bin = "/missing/backmux".into();
    let result = app
        .call("bmux.sessions.history", json!({"broker":id,"limit":1}))
        .unwrap();
    let new = &result["data"]["sessions"][0];
    let older = app
        .dispatch("agent.history", result["next"]["arguments"].clone(), None)
        .unwrap()
        .body;
    let next = &result["next"];
    assert_eq!(
        app.call(next["action"].as_str().unwrap(), next["arguments"].clone())
            .unwrap(),
        older
    );
    assert!(app.call("agent.start", json!({})).is_err());
    let old = &older["data"]["sessions"][0];
    assert_eq!(new["segment"], 2);
    assert_eq!(old["segment"], 1);
    for (session, word) in [(new, "after"), (old, "before")] {
        let restored: SessionRef = serde_json::from_value(session.clone()).unwrap();
        let args = json!({"broker":id,"reference":restored});
        let page = app
            .dispatch("agent.events", args.clone(), None)
            .unwrap()
            .body;
        assert_eq!(app.call("bmux.sessions.events", args).unwrap(), page);
        assert_eq!(page["data"]["events"][1]["msg"]["text"], word);
        assert_eq!(page["data"]["has_more"], false);
    }
    let err = app
        .call(
            "bmux.sessions.events",
            json!({"broker":id,"reference":new,"cursor":"1:0"}),
        )
        .unwrap();
    assert_eq!(err["error"]["code"], "stale_reference");
    std::fs::remove_file(crate::acp::event_log::segment_path(&path, 1)).unwrap();
    let err = app
        .call("bmux.sessions.events", json!({"broker":id,"reference":old}))
        .unwrap();
    assert_eq!(err["error"]["code"], "stale_reference");
}

#[test]
fn trusted_methods_preserve_legacy_results_and_require_confirmation_before_network_io() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = Application::new(tmp.path().to_owned());
    for method in [
        "bmux.providers.list",
        "bmux.connections.list",
        "bmux.usage.summary",
        "bmux.help",
    ] {
        let reply = app.dispatch(method, json!({}), None).unwrap().body;
        assert_eq!(reply["status"], "ok");
        assert_eq!(app.call(method, json!({})).unwrap(), reply["data"]);
    }
    let err = app
        .call(
            "bmux.providers.test",
            json!({"provider":"venice","model":"m"}),
        )
        .unwrap_err();
    assert!(err.contains("confirmed"), "{err}");
    assert!(app
        .dispatch(
            "bmux.compatibility.test",
            json!({"id":"codex-acp","route":{"provider":"p","model":"m"}}),
            Some(true)
        )
        .unwrap_err()
        .contains("confirmed"));
}

#[test]
fn validation_identifies_the_field_without_returning_submitted_values() {
    let config = Config {
        control: true,
        verbs: vec!["send".into(), "manager".into(), "open".into()],
        ..Default::default()
    };
    let cases = [
        (
            "step",
            json!({"target":"x","events":[{"text":"sensitive"},{"mouse":"sensitive"}]}),
            "events[1].mouse",
        ),
        (
            "send",
            json!({"target":"x","events":[{"mouse":"click","col":0}]}),
            "events[0] requires row",
        ),
        (
            "step",
            json!({"target":"x","events":[{"mouse":"click","row":1,"col":0,"button":4}]}),
            "events[0].button must be at most 3",
        ),
        (
            "step",
            json!({"target":"x","when":{"match":"sensitive","regex":"."}}),
            "when cannot include match and regex",
        ),
        (
            "step",
            json!({"target":"x","sensitive":"sensitive"}),
            "accepts only",
        ),
        (
            "step",
            json!({"target":"x","events":[]}),
            "events must contain at least one item",
        ),
        (
            "recording.search.open",
            json!({"target":"x","region":{"row":2}}),
            "region requires col",
        ),
        (
            "recording.search.open",
            json!({"target":"x","region":"sensitive"}),
            "region must be one of",
        ),
        (
            "screenshot",
            json!({"target":"x","scale":0}),
            "scale must be at least 1",
        ),
    ];
    for (name, args, detail) in cases {
        let message = config.validate(name, &args).unwrap_err().to_string();
        assert!(message.contains(detail), "{name} {message}");
        assert!(!message.contains("sensitive"));
    }
    let restricted = Config {
        control: false,
        ..Config::default()
    };
    let e = restricted
        .validate("screenshot", &json!({"target":"x","machine":"sensitive"}))
        .unwrap_err();
    assert!(e.to_string().contains("control session"));
}

#[test]
fn recorded_changes_match_the_pinned_picker_and_skip_unrelated_sessions() {
    let tmp = tempfile::tempdir().unwrap();
    let id = "912345abcdef";
    let path = sock::broker_event_log_path(tmp.path(), id).unwrap();
    let mask = SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap();
    let mut log = EventLog::open_latest_segment(&path, Arc::new(mask)).unwrap();
    let marker = json!({"type":"session_started","sessionId":"root"});
    log.append(EventDir::Broker, marker.clone()).unwrap();
    let update = |sid: &str, patch: Value| json!({"method":"session/update","params":{"sessionId":sid,"update":patch}});
    let change = |sid: &str, name: &str| {
        update(
            sid,
            json!({"sessionUpdate":"tool_call_content_chunk","toolCallId":"shared",
        "content":{"type":"diff","changes":[{"operation":"copy","path":name,"oldPath":"/orig"}]}}),
        )
    };
    log.append(
        EventDir::A2c,
        update(
            "root",
            json!({"sessionUpdate":"subagent_update","sessionId":"child"}),
        ),
    )
    .unwrap();
    log.append(EventDir::A2c, change("child", "/reported"))
        .unwrap();
    log.append(EventDir::A2c, change("other", "/unrelated"))
        .unwrap();
    log.append(EventDir::C2a, change("root", "/spoof")).unwrap();
    log.append(EventDir::A2c, change("root", "/main")).unwrap();
    let picked = agent_history::selections(tmp.path(), id).unwrap().remove(0);
    log.start_next_segment().unwrap();
    log.append(EventDir::Broker, marker).unwrap();
    log.append(EventDir::A2c, change("root", "/later")).unwrap();
    drop(log);
    let changes = picked.changes(tmp.path()).unwrap();
    let mut app = Application::new(tmp.path().to_owned());
    let result = app
        .call(
            "bmux.sessions.changes",
            json!({"broker":id,"reference":picked.reference,"diff":true}),
        )
        .unwrap();
    let files = result["data"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "{result}");
    assert_eq!(changes.files().len(), files.len());
    assert_eq!(files[0]["path"], "/reported");
    assert_eq!(files[1]["path"], "/main");
    for (file, row) in changes.files().iter().zip(files) {
        assert_eq!(file.path, row["path"]);
        assert_eq!(row["source"], "metadata");
        assert_eq!(row["operation"], "copy");
        assert_eq!(row["old_path"], "/orig");
        assert!(row["added"].is_null() && row["removed"].is_null() && row["diff"].is_null());
    }
}

/// Exercise a caller's event loop using only a borrowed descriptor.
pub(super) fn event_ready(events: &Subscription, timeout_ms: i32) -> bool {
    use std::os::fd::{AsFd, AsRawFd};
    let mut fd = libc::pollfd {
        fd: events.as_fd().as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: the subscription owns the read end throughout poll.
    let rc = unsafe { libc::poll(&mut fd, 1, timeout_ms) };
    assert!(rc >= 0);
    rc == 1 && fd.revents & libc::POLLIN != 0
}

pub(super) fn read_event(events: &mut Subscription) -> Value {
    let deadline = std::time::Instant::now() + Duration::from_secs(4);
    loop {
        let limit = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(!limit.is_zero() && event_ready(events, limit.as_millis().max(1) as i32));
        if let Some(reply) = events.try_read().unwrap() {
            return reply.body;
        }
    }
}

#[test]
fn local_discovery_describes_the_method_and_rejects_silent_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = Application::new(dir.path().into());
    for (method, args, field) in [
        ("bmux.usage.list", json!({"limti":1}), "limit"),
        (
            "bmux.models.list",
            json!({"provider":"demo","tools":"true"}),
            "tools",
        ),
        (
            "bmux.providers.inspect",
            json!({"provider":"venice","credential":"redacted-value"}),
            "provider",
        ),
        (
            "bmux.compatibility.test",
            json!({"id":"demo","route":{"provider":"demo","model":"m","offline":"yes"}}),
            "route.offline",
        ),
    ] {
        let error = app.call(method, args).unwrap_err();
        assert!(error.contains(field), "{error}");
        assert!(!error.contains("redacted-value"));
    }
    let method = "bmux.sessions.changes";
    let desc = app.call("bmux.help", json!({"method":method})).unwrap();
    let action = app
        .actions()
        .unwrap()
        .config()
        .describe_action("agent.changes")
        .unwrap();
    assert_eq!(desc["name"], method);
    assert_eq!(desc["action"], "agent.changes");
    for key in ["inputSchema", "example", "returns", "resultLinks"] {
        assert_eq!(desc[key], action[key]);
    }
}

#[test]
fn result_links_supply_required_inputs_for_visible_actions() {
    let config = Config {
        control: true,
        verbs: vec!["run".into(), "acp".into(), "layout".into(), "create".into()],
        ..Config::default()
    };
    let create = config.describe_action("process.create").unwrap();
    assert_eq!(create["resultLinks"], json!([
        {"action":"process.observe","lifetime":"process","arguments":{"target":"data.process"}}
    ]));
    let launch = config.describe_action("process.launch").unwrap();
    assert_eq!(
        launch["resultLinks"][0],
        json!({
            "action":"wait","lifetime":"execution","arguments":{"target":"data.execution"}
        })
    );
    for spec in config.actions() {
        let Some(links) = spec["resultLinks"].as_array() else {
            continue;
        };
        for link in links {
            let target = config
                .describe_action(link["action"].as_str().unwrap())
                .unwrap();
            let schema = &target["inputSchema"];
            let inputs = link["arguments"].as_object().unwrap();
            if let Some(optional) = link["optionalArguments"].as_object() {
                for key in optional.keys() {
                    assert!(schema["properties"].get(key).is_some(), "{link}");
                    assert!(!inputs.contains_key(key), "{link}");
                }
            }
            for key in inputs.keys() {
                assert!(schema["properties"].get(key).is_some(), "{link}");
            }
            if let Some(required) = schema["required"].as_array() {
                for key in required {
                    assert!(inputs.contains_key(key.as_str().unwrap()), "{link}");
                }
            }
        }
    }
}

#[test]
fn trusted_catalog_matches_its_examples_and_selected_commands_without_opening_a_vault() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("unopened");
    let plain = Application::new(store.clone());
    assert!(plain.describe("process.launch").is_err());
    let app = Application::with_local_commands(store.clone(), &["run", "send", "send"]);
    let mut seen = std::collections::HashSet::new();
    for desc in app.catalog().unwrap() {
        let name = desc["name"].as_str().unwrap();
        assert!(seen.insert(name.to_owned()), "{name}");
        assert_eq!(app.describe(name).unwrap(), desc);
        validation::verify(name, &desc["inputSchema"], &desc["example"]).unwrap();
        if name.starts_with("bmux.sessions.") {
            let canonical = app.describe(desc["action"].as_str().unwrap()).unwrap();
            assert_eq!(canonical["inputSchema"], desc["inputSchema"]);
        } else if name.starts_with("bmux.") {
            services::verify(name, &desc["example"]).unwrap();
        }
    }
    for name in [
        "bmux.help",
        "bmux.usage.list",
        "bmux.sessions.events",
        "agent.events",
        "recording.search.open",
        "operation.read",
        "process.launch",
        "step",
    ] {
        assert!(seen.contains(name), "{name}");
    }
    for name in [
        "cli.run",
        "bmux.sessions.start",
        "bmux.sessions.install",
    ] {
        assert!(!seen.contains(name));
        assert!(app.describe(name).is_err(), "{name}");
    }
    assert!(seen.contains("policy.apply"));
    assert!(!store.exists());
}

#[test]
fn saved_provider_and_route_fields_allow_absent_values_and_fractional_budgets() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = Application::new(dir.path().into());
    let provider = json!({"id":"local","name":"Local","base":"http://127.0.0.1:8000/v1",
                          "credential":null,"messages":false,"responses":false});
    let saved = app
        .call("bmux.providers.configure", json!({"endpoint":provider}))
        .unwrap();
    assert_eq!(saved, provider);
    for amount in [json!(0.50), json!(null)] {
        let args = json!({"id":"codex-acp","route":{"provider":"local","model":"test","offline":true,
                       "credential":null,"budget":amount}});
        services::verify("bmux.compatibility.test", &args).unwrap();
    }
    let args = json!({"provider":"local","tools":true,"sort":null,"search":null});
    services::verify("bmux.models.list", &args).unwrap();
    assert_eq!(
        app.call("bmux.usage.list", json!({"limit":0})).unwrap(),
        json!([])
    );
}

#[test]
fn routed_launch_describes_continuations_and_checks_consent_before_acceptance() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = Application::new(dir.path().into());
    let method = "bmux.connections.create";
    let spec = app.describe(method).unwrap();
    assert_eq!(spec["background"], true);
    for (index, next) in ["bmux.sessions.attach", "bmux.connections.inspect"].iter().enumerate() {
        let link = &spec["resultLinks"][index];
        assert_eq!(link["action"], *next);
        assert_eq!(link["arguments"]["broker"], "data.broker");
        assert_eq!(link["lifetime"], "process");
        assert_eq!(app.describe(next).unwrap()["inputSchema"]["required"], json!(["broker"]));
    }
    let live = json!({"id":"codex-acp","route":{"provider":"p","model":"m"}});
    assert!(app.dispatch(method, live, Some(true)).unwrap_err().contains("confirmed"));
}

#[test]
fn local_client_methods_share_descriptions_and_respect_the_embedding_scope() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = Application::local_client(dir.path().into());
    let listing = app.call("bmux.help", json!({})).unwrap();
    let mut limited = Application::new(dir.path().into());
    let restricted = limited.call("bmux.help", json!({})).unwrap();
    for name in services::client_actions() {
        let spec = app.call("bmux.help", json!({"method":name})).unwrap();
        if !matches!(name,"screenshot"|"logs.read") {
            assert_eq!(spec["inputSchema"],app.describe(name).unwrap()["inputSchema"]);
        }
        let row = json!([name, spec["description"]]);
        assert!(listing.as_array().unwrap().contains(&row));
        if !name.starts_with("remote.") {
            assert!(restricted.as_array().unwrap().contains(&row));
            let limited_spec=limited.call("bmux.help", json!({"method":name})).unwrap();
            if name == "request.submit" {
                for (description, full) in [(&spec,true),(&limited_spec,false)] {
                    let args=&description["argumentSchemas"];
                    for method in ["step","process.launch"] {
                        assert_eq!(args[method].is_object(),full);
                        assert_eq!(description["inputSchema"]["properties"]["method"]["enum"]
                            .as_array().unwrap().contains(&json!(method)),full);
                    }
                    assert!(args["agent.delegate"]["properties"].get("host").is_none());
                }
            } else {
                assert_eq!(limited_spec,spec);
            }
            continue;
        }
        assert!(!restricted.as_array().unwrap().contains(&row));
        assert!(limited.call("bmux.help", json!({"method":name})).is_err());
    }
    for name in ["agent.install", "agent.auth", "cli.remote"] {
        assert!(app.call(name, json!({})).is_err());
        assert!(app.call("bmux.help", json!({"method":name})).is_err());
    }
}

#[test]
fn local_catalog_exposes_callable_links_and_single_reply_formats() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = Application::local_client(dir.path().into());
    let list = app.call("bmux.help", json!({})).unwrap();
    let names: Vec<_> = list.as_array().unwrap().iter()
        .map(|row| row[0].as_str().unwrap()).collect();
    for name in &names {
        let spec = app.call("bmux.help", json!({"method":name})).unwrap();
        for link in spec["resultLinks"].as_array().into_iter().flatten() {
            let next = services::client_method(link["action"].as_str().unwrap()).unwrap();
            assert!(names.contains(&next), "{name} -> {next}");
        }
    }
    for (method, args) in [
        ("screenshot", json!({"target":"test","format":"png"})),
        ("logs.read", json!({"target":"test","follow":true})),
    ] {
        let scoped = app.call("bmux.help", json!({"method":method})).unwrap();
        assert!(!catalog::valid(&scoped["inputSchema"], &args));
        assert!(catalog::valid(&app.describe(method).unwrap()["inputSchema"], &args));
        assert!(app.client_dispatch(method, args.clone(), true).is_err());
        assert!(app.call(method, args).is_err());
    }
    for name in ["process.launch", "agent.start", "step", "operation.read", "bmux.unknown"] {
        assert!(services::client_method(name).is_none(), "{name}");
    }
}

#[test]
fn monty_bindings_require_explicit_review() {
    let mut reads: Vec<_> = catalog::registry().iter()
        .filter(|a| a["monty"] == true)
        .map(|a| a["name"].as_str().unwrap()).collect();
    reads.sort_unstable();
    assert_eq!(reads, [
        "access.self", "agent.harnesses", "agent.list", "history.context", "history.list", "history.read", "history.search",
        "logs.read", "logs.search", "message.received", "process.list", "process.observe", "project.current",
        "recording.reconstruct", "request.read", "screenshot", "script.catalog", "task.activity",
        "task.current", "task.inbox", "task.list", "wait",
    ]);
}
