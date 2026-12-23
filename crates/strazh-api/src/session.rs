//! Cookie session store for the web login form.
//!
//! Sessions are random opaque tokens kept in memory and never written to disk.
//! A token is derived from `/dev/urandom` and verified in constant time.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const TTL: Duration = Duration::from_secs(12 * 3600);

#[derive(Default)]
pub struct SessionStore {
    tokens: Mutex<HashMap<String, Instant>>,
}

fn random_token() -> String {
    let mut bytes = [0u8; 32];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .expect("/dev/urandom is required for session tokens");
    base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, bytes)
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

impl SessionStore {
    pub fn create(&self) -> String {
        let token = random_token();
        let mut tokens = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        tokens.retain(|_, issued| now.duration_since(*issued) < TTL);
        tokens.insert(token.clone(), now);
        token
    }

    pub fn validate(&self, token: &str) -> bool {
        let mut tokens = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        tokens.retain(|_, issued| now.duration_since(*issued) < TTL);
        tokens
            .keys()
            .any(|known| ct_eq(known.as_bytes(), token.as_bytes()))
    }

    pub fn revoke(&self, token: &str) {
        let mut tokens = self.tokens.lock().unwrap_or_else(|e| e.into_inner());
        tokens.retain(|known, _| !ct_eq(known.as_bytes(), token.as_bytes()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_validate_and_revoke() {
        let store = SessionStore::default();
        let token = store.create();
        assert_eq!(token.len(), 43);
        assert!(store.validate(&token));
        assert!(!store.validate("invalid"));
        store.revoke(&token);
        assert!(!store.validate(&token));
    }
}
