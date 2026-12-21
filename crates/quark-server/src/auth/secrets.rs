//! Random secrets the server hands out, and how it stores them: only as a SHA-256.
//!
//! Every secret here is at least 190 random bits, so a plain SHA-256 is enough to store it: there
//! is nothing to guess, and a fast hash keeps the lookup by hash a single indexed query.

use quark_model::user::TOKEN_PREFIX;
use rand::Rng;
use sha2::{Digest, Sha256};

const ALPHANUMERIC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
/// Letters a person can read out and type without confusing them: no vowels (no words), no I, O.
const USER_CODE_LETTERS: &[u8] = b"BCDFGHJKLMNPQRSTVWXZ";

/// `len` characters drawn uniformly from `alphabet` with the thread's CSPRNG.
fn draw(alphabet: &[u8], len: usize) -> String {
    let mut rng = rand::rng();
    (0..len)
        .map(|_| alphabet[rng.random_range(0..alphabet.len())] as char)
        .collect()
}

/// A secret for a cookie, an invite link or a device code: 43 characters, 256 bits.
pub fn opaque() -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}

/// An API token's secret: `qk_` and 40 letters and digits (about 238 bits).
pub fn api_token() -> String {
    format!("{TOKEN_PREFIX}{}", draw(ALPHANUMERIC, 40))
}

/// The characters of a token shown to tell tokens apart.
pub fn token_prefix(secret: &str) -> String {
    secret.chars().take(TOKEN_PREFIX.len() + 5).collect()
}

/// A device flow's user code: eight letters, shown as `BCDF-GHJK`.
pub fn user_code() -> String {
    draw(USER_CODE_LETTERS, 8)
}

/// A user code as typed (any case, with or without the hyphen or spaces) in its stored form.
pub fn normalize_user_code(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '-' | ' '))
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// A stored user code as people see it: `BCDF-GHJK`.
pub fn display_user_code(code: &str) -> String {
    if code.len() == 8 && code.is_ascii() {
        format!("{}-{}", &code[..4], &code[4..])
    } else {
        code.to_string()
    }
}

/// SHA-256 of a secret, hex: the only form in which secrets are stored.
pub fn hash(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

/// Compares two strings in time that depends only on their lengths.
pub fn same(a: &str, b: &str) -> bool {
    subtle::ConstantTimeEq::ct_eq(a.as_bytes(), b.as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes() {
        let t = api_token();
        assert!(t.starts_with("qk_"));
        assert_eq!(t.len(), 43);
        assert!(t[3..].bytes().all(|b| b.is_ascii_alphanumeric()));
        assert_eq!(token_prefix(&t).len(), 8);
        assert_ne!(api_token(), api_token());
        assert_eq!(opaque().len(), 43);
        let c = user_code();
        assert_eq!(c.len(), 8);
        assert!(c.bytes().all(|b| USER_CODE_LETTERS.contains(&b)));
    }

    #[test]
    fn user_codes_normalize_and_display() {
        assert_eq!(normalize_user_code("bcdf-ghjk"), "BCDFGHJK");
        assert_eq!(normalize_user_code(" BCDF GHJK "), "BCDFGHJK");
        assert_eq!(display_user_code("BCDFGHJK"), "BCDF-GHJK");
    }

    #[test]
    fn hashing_and_comparing() {
        assert_eq!(hash("a"), hash("a"));
        assert_ne!(hash("a"), hash("b"));
        assert_eq!(hash("a").len(), 64);
        assert!(same("abc", "abc"));
        assert!(!same("abc", "abd"));
        assert!(!same("abc", "abcd"));
    }
}
