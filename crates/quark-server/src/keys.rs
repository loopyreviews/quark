//! Keys derived from the master key, and sealing small secrets with them.
//!
//! One master key serves every purpose without being used for two: each purpose gets its own
//! subkey through HKDF-SHA256, with the purpose's name as the HKDF info. Sealed values use
//! XChaCha20-Poly1305 with a random 192-bit nonce (safe to draw at random for any number of
//! messages) and carry the purpose as associated data, so a value sealed for one purpose cannot
//! be opened as another.
//!
//! The sealed format is `version (1 byte) || nonce (24 bytes) || ciphertext and tag`. Version 1 is
//! the only one; a future change of algorithm gets a new version byte and keeps opening the old.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::Sha256;

const VERSION: u8 = 1;
const NONCE_LEN: usize = 24;
const SALT: &[u8] = b"quark/keys/v1";

/// Why a sealed value could not be opened.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum OpenError {
    #[error("the sealed value is too short or of an unknown version")]
    Malformed,
    #[error("the sealed value does not open with this key and purpose")]
    Rejected,
}

pub struct Keys {
    master: [u8; 32],
    seal: XChaCha20Poly1305,
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Keys(..)")
    }
}

impl Keys {
    pub fn new(master: [u8; 32]) -> Keys {
        let seal_key = derive(&master, "seal");
        Keys {
            master,
            seal: XChaCha20Poly1305::new(&seal_key.into()),
        }
    }

    /// A 32-byte key for `purpose` alone, like `"grafana-proxy"` or `"metrics-push"`.
    pub fn subkey(&self, purpose: &str) -> [u8; 32] {
        derive(&self.master, purpose)
    }

    /// An HMAC-SHA256 of `message` under the subkey of `purpose`: for signing things the server
    /// hands out and checks later.
    pub fn sign(&self, purpose: &str, message: &[u8]) -> [u8; 32] {
        let key = self.subkey(&format!("sign:{purpose}"));
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&key)
            .unwrap_or_else(|_| unreachable!("HMAC takes keys of any length"));
        mac.update(message);
        mac.finalize().into_bytes().into()
    }

    /// Checks a signature from [`Keys::sign`] in constant time.
    pub fn verify(&self, purpose: &str, message: &[u8], signature: &[u8]) -> bool {
        let expected = self.sign(purpose, message);
        subtle::ConstantTimeEq::ct_eq(&expected[..], signature).into()
    }

    /// Encrypts `plaintext` for `purpose`.
    pub fn seal(&self, purpose: &str, plaintext: &[u8]) -> Vec<u8> {
        let nonce_bytes: [u8; NONCE_LEN] = rand::random();
        let nonce = XNonce::from(nonce_bytes);
        let ciphertext = self
            .seal
            .encrypt(
                &nonce,
                Payload {
                    msg: plaintext,
                    aad: purpose.as_bytes(),
                },
            )
            .unwrap_or_else(|_| unreachable!("encryption only fails for inputs over 256 GiB"));
        let mut out = Vec::with_capacity(1 + NONCE_LEN + ciphertext.len());
        out.push(VERSION);
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ciphertext);
        out
    }

    /// Decrypts a value sealed for `purpose`.
    pub fn open(&self, purpose: &str, sealed: &[u8]) -> Result<Vec<u8>, OpenError> {
        if sealed.len() < 1 + NONCE_LEN + 16 || sealed[0] != VERSION {
            return Err(OpenError::Malformed);
        }
        let nonce = XNonce::from_slice(&sealed[1..1 + NONCE_LEN]);
        self.seal
            .decrypt(
                nonce,
                Payload {
                    msg: &sealed[1 + NONCE_LEN..],
                    aad: purpose.as_bytes(),
                },
            )
            .map_err(|_| OpenError::Rejected)
    }

    /// A value that identifies the master key without revealing it, stored on first start so a
    /// later start with a different key is refused instead of failing to open every secret.
    pub fn fingerprint(&self) -> String {
        hex::encode(self.sign("fingerprint", b"quark master key"))
    }
}

fn derive(master: &[u8; 32], purpose: &str) -> [u8; 32] {
    let hk = Hkdf::<Sha256>::new(Some(SALT), master);
    let mut out = [0u8; 32];
    hk.expand(purpose.as_bytes(), &mut out)
        .unwrap_or_else(|_| unreachable!("32 bytes is a valid HKDF-SHA256 output length"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_and_open() {
        let k = Keys::new([7; 32]);
        let sealed = k.seal("secret", b"hunter22");
        assert_eq!(sealed[0], 1);
        assert_eq!(k.open("secret", &sealed).unwrap(), b"hunter22");
        assert_ne!(k.seal("secret", b"hunter22"), sealed, "nonces are random");
    }

    #[test]
    fn opening_fails_for_another_purpose_key_or_a_changed_byte() {
        let k = Keys::new([7; 32]);
        let sealed = k.seal("secret", b"hunter22");
        assert_eq!(k.open("integration", &sealed), Err(OpenError::Rejected));
        assert_eq!(
            Keys::new([8; 32]).open("secret", &sealed),
            Err(OpenError::Rejected)
        );
        let mut tampered = sealed.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert_eq!(k.open("secret", &tampered), Err(OpenError::Rejected));
        assert_eq!(k.open("secret", &sealed[..10]), Err(OpenError::Malformed));
        let mut v2 = sealed;
        v2[0] = 2;
        assert_eq!(k.open("secret", &v2), Err(OpenError::Malformed));
    }

    #[test]
    fn subkeys_differ_by_purpose_and_never_equal_the_master() {
        let k = Keys::new([7; 32]);
        assert_ne!(k.subkey("a"), k.subkey("b"));
        assert_eq!(k.subkey("a"), Keys::new([7; 32]).subkey("a"));
        assert_ne!(k.subkey("a"), [7; 32]);
    }

    #[test]
    fn signatures() {
        let k = Keys::new([7; 32]);
        let s = k.sign("p", b"m");
        assert!(k.verify("p", b"m", &s));
        assert!(!k.verify("q", b"m", &s));
        assert!(!k.verify("p", b"n", &s));
        assert!(!k.verify("p", b"m", &s[..31]));
        assert_eq!(k.fingerprint(), Keys::new([7; 32]).fingerprint());
        assert_ne!(k.fingerprint(), Keys::new([8; 32]).fingerprint());
    }
}
