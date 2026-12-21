//! Saved inference records are written by rename. A directory may contain
//! an incomplete temporary file or a record from a stopped broker.
use super::{
    gateway::Route,
    providers::{self, Result},
};
use crate::util::sys::validate_broker_id;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, BufReader},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

pub(super) fn read<T: DeserializeOwned>(path: &Path) -> io::Result<T> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("Expected a regular inference record."));
    }
    serde_json::from_reader(BufReader::new(file)).map_err(io::Error::other)
}

pub(super) fn ids(dir: &Path) -> io::Result<impl Iterator<Item = String>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => Some(entries),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    Ok(entries.into_iter().flatten().flatten().filter_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        let id = name.strip_suffix(".json")?;
        (!id.is_empty() && entry.file_type().ok()?.is_file()).then(|| id.to_owned())
    }))
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Connection {
    // Existing route files use "session" for the broker process ID.
    #[serde(rename = "session")]
    broker: String,
    agent: String,
    pub(crate) route: Route,
    time: u64,
}

const CONNECTIONS: &str = "inference/connections";

impl Connection {
    pub(crate) fn report(&self) -> serde_json::Value {
        let mut value = serde_json::json!(self);
        value["broker"] = serde_json::json!(self.broker);
        value
    }

    pub(crate) fn save(store: &Path, broker: &str, agent: &str, route: Route) -> Result<()> {
        validate_broker_id(broker).map_err(|_| "Invalid broker ID.")?;
        providers::write(
            &store.join(CONNECTIONS).join(format!("{broker}.json")),
            &Self {
                broker: broker.into(),
                agent: agent.into(),
                route,
                time: providers::now(),
            },
        )
    }

    pub(crate) fn get(store: &Path, broker: &str) -> Result<Self> {
        validate_broker_id(broker).map_err(|_| "Invalid broker ID.")?;
        let path = store.join(CONNECTIONS).join(format!("{broker}.json"));
        let c: Self = read(&path).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => "Unknown connection.",
            _ => "Cannot read this saved connection.",
        })?;
        if c.broker != broker {
            return Err("The saved connection belongs to a different broker.".into());
        }
        c.route.validate()?;
        Ok(c)
    }

    pub(crate) fn list(store: &Path) -> Result<Vec<Self>> {
        let mut rows: Vec<_> = ids(&store.join(CONNECTIONS))
            .map_err(|e| format!("Cannot list saved connections. {e}"))?
            .filter_map(|broker| Self::get(store, &broker).ok())
            .collect();
        rows.sort_unstable_by(|a, b| b.time.cmp(&a.time).then_with(|| a.broker.cmp(&b.broker)));
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bmux::providers::Endpoint;
    use serde_json::json;
    use std::os::unix::fs::symlink;

    #[test]
    fn saved_connections_require_the_selected_broker_and_a_regular_record() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(Connection::list(root).unwrap().is_empty());
        let folder = root.join(CONNECTIONS);
        let route: Route =
            serde_json::from_value(json!({"provider":"sample","model":"one"})).unwrap();
        Connection::save(root, "alpha", "codex-acp", route.clone()).unwrap();
        let orig = folder.join("alpha.json");
        for name in ["different.json", ".writing"] {
            fs::copy(&orig, folder.join(name)).unwrap();
        }
        symlink(&orig, folder.join("alias.json")).unwrap();
        fs::write(folder.join("invalid.json"), "invalid").unwrap();
        let beta = json!({"session":"beta","agent":"other","time":1,"route":route,
                          "private_field":"not in the public record"});
        providers::write(&folder.join("beta.json"), &beta).unwrap();
        assert!(Connection::get(root, "different")
            .err()
            .unwrap()
            .contains("different broker"));
        for id in ["alias", "../alpha", "invalid", "missing"] {
            assert!(Connection::get(root, id).is_err());
        }
        let valid = Connection::list(root).unwrap();
        assert_eq!(valid.len(), 2);
        assert_eq!(valid[0].broker, "alpha");
        assert_eq!(valid[1].broker, "beta");
        let old = valid[1].report();
        assert_eq!(old["broker"], "beta");
        assert_eq!(old["session"], old["broker"]);
        assert!(json!(valid).get(1).unwrap().get("private_field").is_none());
    }

    #[test]
    fn provider_ids_must_match_their_saved_names() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let ep: Endpoint = serde_json::from_value(json!({
            "id":"local","name":"Local","base":"http://127.0.0.1:8000/v1"
        }))
        .unwrap();
        ep.configure(root).unwrap();
        let folder = root.join("inference/providers");
        let path = folder.join("local.json");
        fs::rename(&path, folder.join("other.json")).unwrap();
        symlink("other.json", &path).unwrap();
        assert!(Endpoint::get(root, "local").is_err());
        assert!(Endpoint::get(root, "other").is_err());
        assert!(Endpoint::get(root, "../other").is_err());
        assert_eq!(Endpoint::list(root).len(), 2);
        ep.configure(root).unwrap();
        assert_eq!(Endpoint::get(root, "local").unwrap(), ep);
        assert_eq!(Endpoint::list(root).len(), 3);
    }
}
