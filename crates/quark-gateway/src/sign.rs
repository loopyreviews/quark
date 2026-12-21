//! Signed tokens: the session cookie, the single sign-on grant, the CSRF token and the notice
//! shown after a control action.
//!
//! Each kind is signed with its own key, derived from the one secret the server gives, so a
//! token of one kind can never be passed off as another. A token is `base64url(json) "."
//! base64url(hmac-sha256)`.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;

/// What a key is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Session,
    Grant,
    Csrf,
    Notice,
    /// Fingerprints of password secrets, so a session ends when the password changes.
    Fingerprint,
    /// Answers to the reachability probe, which prove the answer came from this gateway.
    Probe,
}

impl Purpose {
    fn label(self) -> &'static [u8] {
        match self {
            Purpose::Session => b"quark-gateway session v1",
            Purpose::Grant => b"quark-gateway grant v1",
            Purpose::Csrf => b"quark-gateway csrf v1",
            Purpose::Notice => b"quark-gateway notice v1",
            Purpose::Fingerprint => b"quark-gateway fingerprint v1",
            Purpose::Probe => b"quark-gateway probe v1",
        }
    }
}

/// The keys the gateway signs with.
#[derive(Clone)]
pub struct Keys {
    session: [u8; 32],
    grant: [u8; 32],
    csrf: [u8; 32],
    notice: [u8; 32],
    fingerprint: [u8; 32],
    probe: [u8; 32],
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Keys(<redacted>)")
    }
}

fn mac(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    // HMAC is defined for keys of every length, so this is not a failure that can happen.
    #[allow(clippy::expect_used)]
    let mut m = <HmacSha256 as Mac>::new_from_slice(key).expect("HMAC takes keys of any length");
    for p in parts {
        m.update(&(p.len() as u64).to_be_bytes());
        m.update(p);
    }
    m.finalize().into_bytes().into()
}

impl Keys {
    /// Derives every key from the server's secret.
    pub fn derive(secret: &[u8]) -> Keys {
        let d = |p: Purpose| mac(secret, &[p.label()]);
        Keys {
            session: d(Purpose::Session),
            grant: d(Purpose::Grant),
            csrf: d(Purpose::Csrf),
            notice: d(Purpose::Notice),
            fingerprint: d(Purpose::Fingerprint),
            probe: d(Purpose::Probe),
        }
    }

    fn key(&self, p: Purpose) -> &[u8; 32] {
        match p {
            Purpose::Session => &self.session,
            Purpose::Grant => &self.grant,
            Purpose::Csrf => &self.csrf,
            Purpose::Notice => &self.notice,
            Purpose::Fingerprint => &self.fingerprint,
            Purpose::Probe => &self.probe,
        }
    }

    /// Signs a value.
    pub fn sign<T: Serialize>(&self, p: Purpose, value: &T) -> String {
        // Serialising the gateway's own small structs cannot fail.
        let json = serde_json::to_vec(value).unwrap_or_default();
        let body = URL_SAFE_NO_PAD.encode(&json);
        let sig = URL_SAFE_NO_PAD.encode(mac(self.key(p), &[body.as_bytes()]));
        format!("{body}.{sig}")
    }

    /// The value of a token this gateway signed for this purpose, or `None`.
    pub fn verify<T: DeserializeOwned>(&self, p: Purpose, token: &str) -> Option<T> {
        let (body, sig) = token.split_once('.')?;
        let sig = URL_SAFE_NO_PAD.decode(sig).ok()?;
        let expected = mac(self.key(p), &[body.as_bytes()]);
        if !bool::from(expected.as_slice().ct_eq(sig.as_slice())) {
            return None;
        }
        let json = URL_SAFE_NO_PAD.decode(body).ok()?;
        serde_json::from_slice(&json).ok()
    }

    /// A short keyed digest of some parts, for CSRF tokens and fingerprints.
    pub fn digest(&self, p: Purpose, parts: &[&[u8]]) -> String {
        URL_SAFE_NO_PAD.encode(&mac(self.key(p), parts)[..24])
    }
}

/// Compares two secrets in time that depends on neither their contents nor their lengths.
pub fn secrets_equal(a: &[u8], b: &[u8]) -> bool {
    let ha = Sha256::digest(a);
    let hb = Sha256::digest(b);
    bool::from(ha.as_slice().ct_eq(hb.as_slice()))
}

/// Compares two strings in constant time for their length.
pub fn tokens_equal(a: &str, b: &str) -> bool {
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

/// A random value for nonces, base64url.
pub fn nonce() -> String {
    let bytes: [u8; 18] = rand::random();
    URL_SAFE_NO_PAD.encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct T {
        a: String,
    }

    #[test]
    fn tokens_round_trip_and_resist_tampering() {
        let k = Keys::derive(b"0123456789abcdef0123456789abcdef");
        let t = k.sign(Purpose::Session, &T { a: "ada".into() });
        assert_eq!(
            k.verify::<T>(Purpose::Session, &t),
            Some(T { a: "ada".into() })
        );
        // Another purpose, another key.
        assert_eq!(k.verify::<T>(Purpose::Grant, &t), None);
        // Another secret.
        let other = Keys::derive(b"fedcba9876543210fedcba9876543210");
        assert_eq!(other.verify::<T>(Purpose::Session, &t), None);
        // A changed body.
        let (_, sig) = t.split_once('.').unwrap();
        let forged = format!("{}.{sig}", URL_SAFE_NO_PAD.encode(br#"{"a":"grace"}"#));
        assert_eq!(k.verify::<T>(Purpose::Session, &forged), None);
        assert_eq!(k.verify::<T>(Purpose::Session, "garbage"), None);
        assert_eq!(k.verify::<T>(Purpose::Session, ""), None);
    }

    #[test]
    fn secret_comparison() {
        assert!(secrets_equal(b"hunter2", b"hunter2"));
        assert!(!secrets_equal(b"hunter2", b"hunter3"));
        assert!(!secrets_equal(b"hunter2", b"hunter22"));
        assert!(tokens_equal("abc", "abc"));
        assert!(!tokens_equal("abc", "abd"));
        assert_ne!(nonce(), nonce());
    }
}
