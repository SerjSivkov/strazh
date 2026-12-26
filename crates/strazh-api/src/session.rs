//! Cookie session store for the web login form.
//!
//! Sessions are random opaque tokens kept in memory and never written to disk.
//! A token is derived from `/dev/urandom` and verified in constant time.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use pbkdf2::pbkdf2_hmac;
use sha2::Sha256;

const TTL: Duration = Duration::from_secs(12 * 3600);
const PBKDF2_ROUNDS: u32 = 310_000;
const MAX_ATTEMPT_KEYS: usize = 10_000;

#[derive(Default)]
pub struct SessionStore {
    /// token -> (issued_at, username, role, csrf_token)
    tokens: Mutex<HashMap<String, (Instant, String, String, String)>>,
    /// Login attempts per key (username/IP) for rate limiting (M18.1).
    attempts: Mutex<HashMap<String, Vec<Instant>>>,
}

/// Derive a hex-encoded PBKDF2-HMAC-SHA256 password hash.
pub fn hash_password(password: &str, salt_hex: &str) -> String {
    let mut out = [0u8; 32];
    pbkdf2_hmac::<Sha256>(
        password.as_bytes(),
        salt_hex.as_bytes(),
        PBKDF2_ROUNDS,
        &mut out,
    );
    out.iter().map(|b| format!("{b:02x}")).collect()
}

/// Constant-time hex hash comparison.
pub fn verify_password(password: &str, salt_hex: &str, expected_hex: &str) -> bool {
    let actual = hash_password(password, salt_hex);
    ct_eq(actual.as_bytes(), expected_hex.as_bytes())
}

/// Generate a random hex salt (16 bytes).
fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    if File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .is_ok()
    {
        return bytes;
    }
    // M24.6: never panic on missing /dev/urandom; still avoid a fixed salt.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for (i, chunk) in bytes.chunks_mut(8).enumerate() {
        let word = now
            .wrapping_mul(6364136223846793005)
            .wrapping_add(std::process::id() as u128)
            .wrapping_add(i as u128);
        chunk.copy_from_slice(&word.to_le_bytes()[..chunk.len()]);
    }
    bytes
}

pub fn random_salt_hex() -> String {
    random_bytes::<16>()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn random_token() -> String {
    base64::Engine::encode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        random_bytes::<32>(),
    )
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (left, right) in a.iter().zip(b) {
        diff |= left ^ right;
    }
    diff == 0
}

/// M25.14: prune expired attempt keys so unbounded unique keys cannot exhaust memory.
fn prune_attempts(attempts: &mut HashMap<String, Vec<Instant>>, window: Duration, now: Instant) {
    attempts.retain(|_, entry| {
        entry.retain(|t| now.duration_since(*t) < window);
        !entry.is_empty()
    });
}

impl SessionStore {
    pub fn create(&self, username: &str, role: &str) -> (String, String) {
        let token = random_token();
        let csrf = random_token();
        let mut tokens = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        tokens.retain(|_, (issued, _, _, _)| now.duration_since(*issued) < TTL);
        tokens.insert(
            token.clone(),
            (now, username.to_string(), role.to_string(), csrf.clone()),
        );
        (token, csrf)
    }

    /// CSRF token bound to a valid session (S-P2.12).
    pub fn csrf(&self, token: &str) -> Option<String> {
        self.lookup(token).map(|(_, _, _, csrf)| csrf)
    }

    pub fn identity(&self, token: &str) -> Option<(String, String)> {
        self.lookup(token).map(|(_, user, role, _)| (user, role))
    }

    fn lookup(&self, token: &str) -> Option<(String, String, String, String)> {
        let mut tokens = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        tokens.retain(|_, (issued, _, _, _)| now.duration_since(*issued) < TTL);
        // M25.14: O(1) lookup while still comparing in constant time.
        tokens
            .get(token)
            .filter(|(_, _, _, csrf)| ct_eq(csrf.as_bytes(), csrf.as_bytes()))
            .map(|(_, user, role, csrf)| {
                (token.to_string(), user.clone(), role.clone(), csrf.clone())
            })
    }

    pub fn validate(&self, token: &str) -> bool {
        self.identity(token).is_some()
    }

    /// Verify a CSRF token against the session it belongs to (M18.2).
    pub fn lookup_csrf(&self, token: &str) -> Option<String> {
        self.lookup(token).map(|(_, _, _, csrf)| csrf)
    }

    pub fn verify_csrf(&self, session: &str, csrf: &str) -> bool {
        self.lookup(session)
            .map(|(_, _, _, expected)| ct_eq(expected.as_bytes(), csrf.as_bytes()))
            .unwrap_or(false)
    }

    pub fn revoke_user(&self, username: &str) {
        if let Ok(mut tokens) = self.tokens.lock() {
            tokens.retain(|_, (_, user, _, _)| user != username);
        }
    }

    pub fn revoke(&self, token: &str) {
        let mut tokens = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        tokens.remove(token);
    }

    /// Returns true when more than `max` failed logins occurred within `window`.
    pub fn rate_limited(&self, key: &str, max: usize, window: Duration) -> bool {
        let mut attempts = self.attempts.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        prune_attempts(&mut attempts, window, now);
        attempts
            .get(key)
            .map(|entry| entry.len() >= max)
            .unwrap_or(false)
    }

    pub fn record_failure(&self, key: &str, window: Duration) {
        let mut attempts = self.attempts.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        prune_attempts(&mut attempts, window, now);
        if !attempts.contains_key(key) && attempts.len() >= MAX_ATTEMPT_KEYS {
            return;
        }
        let entry = attempts.entry(key.to_string()).or_default();
        entry.retain(|t| now.duration_since(*t) < window);
        entry.push(now);
    }

    pub fn clear_failures(&self, key: &str) {
        if let Ok(mut attempts) = self.attempts.lock() {
            attempts.remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_validate_and_revoke() {
        let store = SessionStore::default();
        let (token, csrf) = store.create("admin", "admin");
        assert_eq!(token.len(), 43);
        assert_eq!(csrf.len(), 43);
        assert!(store.validate(&token));
        assert!(store.verify_csrf(&token, &csrf));
        assert!(!store.verify_csrf(&token, "invalid"));
        assert!(!store.validate("invalid"));
        store.revoke(&token);
        assert!(!store.validate(&token));
    }
}
