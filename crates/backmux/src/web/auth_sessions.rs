//! Cookie creation, persistence and association revocation.
use super::*;

impl AuthStore {
    pub fn create_session(&self, role: Role) -> String {
        self.create_session_with_origin(role, AuthOrigin::VerifiedOperator)
            .0
    }

    pub fn create_session_with_origin(&self, role: Role, origin: AuthOrigin) -> (String, String) {
        self.insert_session_record(role, origin, None)
    }

    pub fn create_paired_device_session(&self, role: Role, device_id: &str) -> (String, String) {
        self.insert_session_record(role, AuthOrigin::PairedDevice, Some(device_id.to_string()))
    }

    fn insert_session_record(
        &self,
        role: Role,
        origin: AuthOrigin,
        device_id: Option<String>,
    ) -> (String, String) {
        let sid = random_hex_32();
        let csrf = random_hex_32();
        let digest = sha256_bytes(sid.as_bytes());
        let ttl = if origin == AuthOrigin::PendingWebAuthn2fa {
            PENDING_2FA_TTL_SECS
        } else {
            SESSION_TTL_SECS
        };
        let mut map = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        let now = unix_now();
        map.retain(|_, v| v.expires_unix > now);
        while map.len() >= MAX_SESSIONS {
            if let Some(oldest) = map
                .iter()
                .min_by_key(|(_, v)| v.expires_unix)
                .map(|(k, _)| *k)
            {
                map.remove(&oldest);
            } else {
                break;
            }
        }
        map.insert(
            digest,
            PersistedSession {
                role,
                expires_unix: now + ttl,
                origin,
                csrf: csrf.clone(),
                device_id,
            },
        );
        self.save_sessions_locked(&map);
        (sid, csrf)
    }

    pub fn revoke_device_sessions(&self, device_id: &str) -> usize {
        let mut map = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        let before = map.len();
        map.retain(|_, v| v.device_id.as_deref() != Some(device_id));
        let removed = before.saturating_sub(map.len());
        if removed > 0 {
            self.save_sessions_locked(&map);
        }
        removed
    }

    pub fn revoke_session(&self, sid: &str) {
        let digest = sha256_bytes(sid.as_bytes());
        let mut map = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        if map.remove(&digest).is_some() {
            self.save_sessions_locked(&map);
        }
    }

    pub(super) fn save_sessions_locked(&self, map: &HashMap<[u8; 32], PersistedSession>) {
        let Some(path) = self.sessions_path.as_deref() else {
            return;
        };
        let encoded: HashMap<String, &PersistedSession> =
            map.iter().map(|(k, v)| (hex_bytes(k), v)).collect();
        if let Ok(bytes) = serde_json::to_vec(&encoded) {
            let _ = write_atomic_private(path, &bytes);
        }
    }
}
