//! 7-word one-time `SPAKE2+` LAN device pairing invitations, remembered paired-device
//! credentials, and immediate revocation (`#198` / `A3`).
//!
//! Security invariants:
//! - The 7-word CSPRNG phrase is held ONLY in `Zeroizing<String>` memory by the creator
//!   and is NEVER persisted to disk, URLs, QR codes, `status.json`, `config.json`, or logs.
//! - `<store_dir>/web/pairing_invite.json` (`0600`) stores ONLY the salted `SPAKE2+`
//!   verifier `(w0, L)`, expiry, attempt budget, and single-use consumption state.
//! - `<store_dir>/web/paired_devices.json` (`0600`) stores ONLY `SHA-256(reconnect_secret)`.
use super::acme::write_atomic_private;
use super::auth::{ct_eq, hex_bytes, random_hex_32, sha256_bytes, unix_now, AuthStore};
use super::auth_config::{Spake2Verifier, WebAuthConfig};
use super::spake2p;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

pub const PAIRING_INVITE_FILE: &str = "pairing_invite.json";
pub const PAIRED_DEVICES_FILE: &str = "paired_devices.json";
pub const PAIRING_TTL_SECS: u64 = 300;
pub const PAIRING_MAX_ATTEMPTS: u8 = 5;
pub const PAIRING_PBKDF2_ITERS: u32 = 25_000;

/// 256 distinct, plain lowercase English words (8 bits of CSPRNG entropy per word;
/// 7 words = 56 bits of CSPRNG entropy for a 5-minute, 5-attempt single-use PAKE invite).
pub const WORDS: [&str; 256] = [
    "acorn", "agate", "alder", "amber", "anchor", "anvil", "apple", "apron", "arbor", "arrow",
    "aspen", "atlas", "autumn", "badger", "bamboo", "banjo", "barley", "basin", "beacon", "beaver",
    "belfry", "berry", "birch", "bison", "blade", "blaze", "bloom", "board", "bonnet", "boulder",
    "bramble", "brass", "breeze", "brick", "bridge", "brook", "brush", "bucket", "button", "cabin",
    "cable", "cactus", "camel", "cameo", "canal", "candle", "canopy", "canyon", "caravan",
    "carbon", "carpet", "carrot", "castle", "cedar", "cellar", "chalk", "cherry", "chisel",
    "cider", "cinder", "circle", "citron", "cliff", "cloak", "clover", "cobalt", "cobble", "comet",
    "compass", "copper", "coral", "cotton", "cradle", "crane", "crater", "creek", "crest",
    "cricket", "crocus", "crown", "crystal", "cypress", "dagger", "dahlia", "daisy", "delta",
    "denim", "desert", "dolphin", "acacia", "dragon", "drift", "droplet", "dune", "eagle", "earth",
    "echo", "eclipse", "elder", "ember", "emerald", "engine", "falcon", "feather", "fennel",
    "ferry", "fiddle", "field", "fig", "finch", "fjord", "flame", "flannel", "flint", "flora",
    "flute", "forest", "forge", "fossil", "fountain", "fox", "fresco", "frost", "galaxy", "garden",
    "garnet", "gazebo", "geyser", "ginger", "glacier", "glade", "granite", "grape", "gravel",
    "grove", "guitar", "harbor", "harvest", "hazel", "hearth", "heather", "helmet", "heron",
    "hickory", "hollow", "honey", "horizon", "hornet", "hunter", "icicle", "indigo", "inlet",
    "iris", "iron", "island", "ivory", "jacket", "jade", "jasper", "juniper", "kettle", "kernel",
    "lagoon", "lantern", "larch", "laurel", "lava", "ledger", "lemon", "lichen", "lilac", "linen",
    "lizard", "locket", "lotus", "lumber", "magnet", "magpie", "mallet", "mango", "mantle",
    "maple", "marble", "margin", "marina", "market", "marsh", "meadow", "melon", "meteor",
    "millet", "mirror", "mitten", "monarch", "mortar", "mosaic", "moss", "mountain", "mulberry",
    "musket", "mustard", "myrtle", "nebula", "nectar", "needle", "nettle", "nickel", "nutmeg",
    "oasis", "obsidian", "ocean", "olive", "onyx", "opal", "orange", "orbit", "orchid", "osprey",
    "otter", "outfit", "oyster", "paddle", "palace", "pallet", "panther", "papaya", "parcel",
    "parlor", "parrot", "pebble", "pecan", "pelican", "pepper", "petal", "pewter", "phoenix",
    "picnic", "pillar", "pine", "pioneer", "planet", "plaza", "plover", "plum", "pocket", "poplar",
    "poppy", "portal", "pottery", "prairie", "prism", "pumpkin", "quartz", "quiver", "rabbit",
    "radish",
];

fn word_at(idx: u8) -> &'static str {
    WORDS[idx as usize]
}

/// Generate a fresh 7-word CSPRNG pairing phrase (`"w1 w2 w3 w4 w5 w6 w7"`).
pub fn generate_seven_word_phrase() -> Zeroizing<String> {
    let mut entropy = [0u8; 7];
    rand::thread_rng().fill_bytes(&mut entropy);
    let mut out = String::with_capacity(56);
    for (i, &b) in entropy.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(word_at(b));
    }
    Zeroizing::new(out)
}

/// Normalize user-typed 7-word input (case-insensitive, spaces or hyphens) into
/// canonical `"w1 w2 w3 w4 w5 w6 w7"` form, validating word count and dictionary membership.
pub fn normalize_phrase(raw: &str) -> Result<Zeroizing<String>, String> {
    let tokens: Vec<String> = raw
        .trim()
        .split(|c: char| c.is_whitespace() || c == '-')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect();
    if tokens.len() != 7 {
        return Err(format!(
            "Pairing phrase must have 7 words (received {}).",
            tokens.len()
        ));
    }
    for tok in &tokens {
        if !(0..=255u8).any(|i| word_at(i) == tok) {
            return Err(format!("Unknown word '{tok}' in 7-word pairing phrase."));
        }
    }
    Ok(Zeroizing::new(tokens.join(" ")))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PersistedPairingInvite {
    pub pairing_id: String,
    pub verifier: Spake2Verifier,
    pub created_unix: u64,
    pub expires_unix: u64,
    pub attempts_left: u8,
    pub consumed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumed_by_device: Option<String>,
}

impl PersistedPairingInvite {
    pub fn is_open(&self, now: u64) -> bool {
        !self.consumed && self.attempts_left > 0 && now < self.expires_unix
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairedDevice {
    pub device_id: String,
    pub device_name: String,
    pub route_used: String,
    pub paired_unix: u64,
    pub last_seen_unix: u64,
    pub credential_sha256: String,
    pub revoked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_unix: Option<u64>,
}

pub fn invite_path(store_dir: &Path) -> PathBuf {
    store_dir.join("web").join(PAIRING_INVITE_FILE)
}

pub fn devices_path(store_dir: &Path) -> PathBuf {
    store_dir.join("web").join(PAIRED_DEVICES_FILE)
}

pub fn load_invite(store_dir: &Path) -> Option<PersistedPairingInvite> {
    let bytes = std::fs::read(invite_path(store_dir)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn save_invite(store_dir: &Path, invite: &PersistedPairingInvite) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(invite)
        .map_err(|e| format!("Failed to serialize pairing invite: {e}"))?;
    write_atomic_private(&invite_path(store_dir), &bytes)
}

pub fn clear_invite(store_dir: &Path) {
    let _ = std::fs::remove_file(invite_path(store_dir));
}

/// Mint a new single-use 7-word `SPAKE2+` invitation and enable LAN pairing bind policy.
/// Returns `(persisted_invite, secret_seven_word_phrase)`.
pub fn mint_pairing_invite(
    store_dir: &Path,
) -> Result<(PersistedPairingInvite, Zeroizing<String>), String> {
    let phrase = generate_seven_word_phrase();
    mint_pairing_invite_with_phrase(store_dir, &phrase).map(|inv| (inv, phrase))
}

pub fn mint_pairing_invite_with_phrase(
    store_dir: &Path,
    phrase_raw: &str,
) -> Result<PersistedPairingInvite, String> {
    let normalized = normalize_phrase(phrase_raw)?;
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    let verifier = spake2p::derive_verifier(&normalized, &salt, PAIRING_PBKDF2_ITERS)?;
    let now = unix_now();
    let invite = PersistedPairingInvite {
        pairing_id: random_hex_32()[..16].to_string(),
        verifier,
        created_unix: now,
        expires_unix: now + PAIRING_TTL_SECS,
        attempts_left: PAIRING_MAX_ATTEMPTS,
        consumed: false,
        consumed_by_device: None,
    };
    save_invite(store_dir, &invite)?;
    let mut auth_cfg = WebAuthConfig::load(store_dir);
    if !auth_cfg.lan_pairing_enabled {
        auth_cfg.lan_pairing_enabled = true;
        auth_cfg.save(store_dir)?;
    }
    Ok(invite)
}

pub fn list_paired_devices(store_dir: &Path) -> Vec<PairedDevice> {
    std::fs::read(devices_path(store_dir))
        .ok()
        .and_then(|b| serde_json::from_slice::<Vec<PairedDevice>>(&b).ok())
        .unwrap_or_default()
}

fn save_paired_devices(store_dir: &Path, devices: &[PairedDevice]) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(devices)
        .map_err(|e| format!("Failed to serialize paired devices: {e}"))?;
    write_atomic_private(&devices_path(store_dir), &bytes)
}

/// Register a newly paired device and mint its 32-byte remembered reconnect secret.
pub fn record_paired_device(
    store_dir: &Path,
    device_name: &str,
    route_used: &str,
) -> Result<(PairedDevice, Zeroizing<String>), String> {
    let clean_name: String = device_name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(48)
        .collect();
    let name = if clean_name.is_empty() {
        "Paired device".to_string()
    } else {
        clean_name
    };
    let secret = Zeroizing::new(random_hex_32());
    let cred_hash = hex_bytes(&sha256_bytes(secret.as_bytes()));
    let now = unix_now();
    let dev = PairedDevice {
        device_id: format!("dev_{}", &random_hex_32()[..12]),
        device_name: name,
        route_used: route_used.to_string(),
        paired_unix: now,
        last_seen_unix: now,
        credential_sha256: cred_hash,
        revoked: false,
        revoked_unix: None,
    };
    let mut all = list_paired_devices(store_dir);
    all.push(dev.clone());
    save_paired_devices(store_dir, &all)?;
    Ok((dev, secret))
}

fn unhex_32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// Constant-time verification of a remembered paired-device reconnect credential.
pub fn verify_reconnect_credential(
    store_dir: &Path,
    device_id: &str,
    secret: &str,
) -> Option<PairedDevice> {
    let mut all = list_paired_devices(store_dir);
    let idx = all
        .iter()
        .position(|d| d.device_id == device_id && !d.revoked)?;
    let expected = unhex_32(&all[idx].credential_sha256)?;
    let actual = sha256_bytes(secret.trim().as_bytes());
    if !ct_eq(&expected, &actual) {
        return None;
    }
    let now = unix_now();
    if now.saturating_sub(all[idx].last_seen_unix) >= 60 {
        all[idx].last_seen_unix = now;
        let _ = save_paired_devices(store_dir, &all);
    }
    Some(all[idx].clone())
}

/// Verify `Authorization: Bearer bm_pair_<device_id>:<secret>` used by `backmux web pair` relay.
pub fn verify_paired_bearer(store_dir: &Path, token: &str) -> Option<String> {
    let rest = token.trim().strip_prefix("bm_pair_")?;
    let (device_id, secret) = rest.split_once(':')?;
    verify_reconnect_credential(store_dir, device_id, secret).map(|d| d.device_id)
}

pub fn is_device_revoked(store_dir: &Path, device_id: &str) -> bool {
    let all = list_paired_devices(store_dir);
    match all.iter().find(|d| d.device_id == device_id) {
        Some(d) => d.revoked,
        None => true,
    }
}

/// Revoke a paired device, immediately invalidating both its reconnect credential
/// and any active `AuthStore` browser cookies.
pub fn revoke_paired_device(
    store_dir: &Path,
    auth: Option<&AuthStore>,
    device_id: &str,
) -> Result<bool, String> {
    let mut all = list_paired_devices(store_dir);
    let mut found = false;
    let now = unix_now();
    for d in &mut all {
        if d.device_id == device_id && !d.revoked {
            d.revoked = true;
            d.revoked_unix = Some(now);
            found = true;
        }
    }
    if found {
        save_paired_devices(store_dir, &all)?;
    }
    if let Some(store) = auth {
        store.revoke_device_sessions(device_id);
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn dictionary_has_256_unique_lowercase_words_and_never_persists_phrase() {
        let words: HashSet<&str> = (0..=255u8).map(word_at).collect();
        assert_eq!(
            words.len(),
            256,
            "all 256 dictionary entries must be unique"
        );
        for w in &words {
            assert!(
                w.chars().all(|c| c.is_ascii_lowercase()),
                "non-lowercase word: {w}"
            );
        }

        let dir = tempfile::tempdir().unwrap();
        let (inv, phrase) = mint_pairing_invite(dir.path()).unwrap();
        assert!(inv.is_open(unix_now()));
        let norm = normalize_phrase(&phrase.replace(' ', "-").to_uppercase()).unwrap();
        assert_eq!(*norm, *phrase);

        let disk = std::fs::read_to_string(invite_path(dir.path())).unwrap();
        assert!(
            !disk.contains(phrase.as_str()),
            "7-word phrase must never touch disk"
        );
        let first_two: String = phrase
            .split_whitespace()
            .take(2)
            .collect::<Vec<_>>()
            .join(" ");
        assert!(!disk.contains(&first_two));

        let (dev, secret) =
            record_paired_device(dir.path(), "MacBook Air", "desktop-helper-loopback").unwrap();
        let dev_disk = std::fs::read_to_string(devices_path(dir.path())).unwrap();
        assert!(
            !dev_disk.contains(secret.as_str()),
            "raw reconnect secret must never touch disk"
        );
        assert!(verify_paired_bearer(
            dir.path(),
            &format!("bm_pair_{}:{}", dev.device_id, *secret)
        )
        .is_some());

        assert!(revoke_paired_device(dir.path(), None, &dev.device_id).unwrap());
        assert!(is_device_revoked(dir.path(), &dev.device_id));
        assert!(verify_paired_bearer(
            dir.path(),
            &format!("bm_pair_{}:{}", dev.device_id, *secret)
        )
        .is_none());
    }
}
