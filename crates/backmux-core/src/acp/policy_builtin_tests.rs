use super::*;
use crate::acp::policy::{PermissionDecision, ToolKind};
use crate::acp::server_policy::named_decision;

#[test]
fn builtin_roles_have_the_documented_sandbox_and_network() {
    let d = builtin_policy("default").unwrap();
    assert_eq!((d.sandbox, d.network.as_deref()), (Some(true), Some("default")));
    let o = builtin_policy("open-network").unwrap();
    assert_eq!((o.sandbox, o.network.as_deref()), (Some(true), Some("host")));
    let s = builtin_policy("system").unwrap();
    assert_eq!(s.sandbox, Some(false));
    assert!(builtin_policy("nope").is_none());
    for name in BUILTIN_POLICY_NAMES {
        assert!(builtin_role(name).is_some(), "{name} has no summary");
        assert_eq!(builtin_policy(name).unwrap().name, name);
    }
}

#[test]
fn system_role_allows_outside_a_sandbox_but_a_failed_sandbox_asks() {
    let system = builtin_policy("system").unwrap();
    let default = builtin_policy("default").unwrap();
    for kind in [ToolKind::Edit, ToolKind::Execute, ToolKind::Delete] {
        assert_eq!(named_decision(&system, kind, false), PermissionDecision::Allow);
        assert_eq!(named_decision(&default, kind, true), PermissionDecision::Allow);
        // `default` asked for a sandbox; running without one asks the person.
        assert_eq!(named_decision(&default, kind, false), PermissionDecision::Ask);
    }
}
