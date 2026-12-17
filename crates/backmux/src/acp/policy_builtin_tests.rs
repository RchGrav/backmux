use super::*;
use crate::acp::policy::{PermissionDecision, ToolKind};

#[test]
fn builtin_roles_have_expected_permissions_and_system_flag() {
    let d = builtin_policy("default").unwrap();
    assert!(!d.builtin_system);
    assert_eq!(d.skip_permissions, Some(true));
    assert_eq!(d.permission_for(ToolKind::Execute), PermissionDecision::Allow);

    let a = builtin_policy("ask").unwrap();
    assert!(!a.builtin_system);
    assert_eq!(a.skip_permissions, Some(false));
    assert_eq!(a.permission_for(ToolKind::Execute), PermissionDecision::Ask);

    let s = builtin_policy("system").unwrap();
    assert!(s.builtin_system);
    assert_eq!(s.skip_permissions, Some(true));
    assert_eq!(s.permission_for(ToolKind::Execute), PermissionDecision::Allow);

    assert!(builtin_policy("nope").is_none());
    for name in BUILTIN_POLICY_NAMES {
        assert!(builtin_role(name).is_some(), "{name} has no summary");
        assert_eq!(builtin_policy(name).unwrap().name, name);
    }
}
