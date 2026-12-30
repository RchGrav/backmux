//! Administrative journal events need operator-enrolled transport authority.
use crate::api::Reply;
use serde_json::Value;
use std::path::Path;

fn administrative(page: &Value) -> bool {
    page["events"].as_array().is_some_and(|events| events.iter().any(|event| {
        matches!(event["action"].as_str(), Some("reopen" | "review-assign"))
    }))
}
pub(super) fn authorize(page: &Value, operator: bool) -> Result<(), Reply> {
    if administrative(page) && !operator {
        return Err(Reply::fail("forbidden", "Administrative Todo events require an operator-enrolled peer.", "todo.sync"));
    }
    Ok(())
}
pub(in crate::api::tasks::issues::todo) fn authorize_pull(store: &Path, peer: &str, page: &Value) -> Result<(), Reply> {
    if !administrative(page) { return Ok(()); }
    let roster=crate::peer_mesh::roster::PeerRoster::load(store)
        .map_err(|e| Reply::fail("forbidden", &e, "todo.sync"))?;
    let operator=roster.resolve_trusted(peer).is_some_and(|p| {
        p.capabilities.todo_sync && p.capabilities.shell_control && !roster.is_revoked(&p.node_id)
    });
    authorize(page,operator)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn member_and_unknown_pull_sources_cannot_replay_administrative_events() {
        let temp=tempfile::TempDir::new().unwrap();
        for action in ["reopen","review-assign"] {
            let page=json!({"events":[{"action":action}]});
            assert!(authorize(&page,false).is_err());
            assert!(authorize_pull(temp.path(),"untrusted-peer",&page).is_err());
            assert!(authorize(&page,true).is_ok());
        }
        assert!(authorize_pull(temp.path(),"untrusted-peer",&json!({"events":[{"action":"comment"}]})).is_ok());
        assert!(!temp.path().join("peers").exists());
    }
}
