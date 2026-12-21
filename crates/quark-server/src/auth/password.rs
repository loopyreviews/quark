//! Password hashing with argon2id.
//!
//! Parameters: 19 MiB of memory, 2 passes, 1 lane: the first of OWASP's recommended argon2id
//! settings, about 20–40 ms on a server core. Memory-hard enough that guessing is expensive on a
//! GPU, cheap enough that a login stays quick. The PHC string records the parameters, so they can
//! be raised later without invalidating existing hashes.
//!
//! Hashing runs on the blocking pool, never on the async threads, and at most a few at a time so a
//! burst of logins cannot take all the memory. Checking a login against an account that does not
//! exist runs the same work against a dummy hash, so the answer takes the same time either way.

use std::sync::Arc;

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use quark_model::{ApiError, Violation};
use tokio::sync::{OnceCell, Semaphore};

/// The shortest password accepted.
pub const MIN_LEN: usize = quark_model::user::PASSWORD_MIN;
/// The longest password accepted. Long enough for any passphrase; bounded so hashing stays cheap.
pub const MAX_LEN: usize = 512;
/// How many hashes may run at once (19 MiB each).
const CONCURRENT: usize = 4;

const M_COST_KIB: u32 = 19 * 1024;
const T_COST: u32 = 2;
const P_COST: u32 = 1;

pub struct Passwords {
    permits: Semaphore,
    dummy: OnceCell<Arc<str>>,
}

impl Default for Passwords {
    fn default() -> Self {
        Passwords {
            permits: Semaphore::new(CONCURRENT),
            dummy: OnceCell::new(),
        }
    }
}

fn argon2() -> Argon2<'static> {
    let params = Params::new(M_COST_KIB, T_COST, P_COST, None)
        .unwrap_or_else(|_| unreachable!("the constant parameters are valid"));
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
}

fn hash_blocking(password: &str) -> anyhow::Result<String> {
    let salt = SaltString::encode_b64(&rand::random::<[u8; 16]>())
        .map_err(|e| anyhow::anyhow!("cannot encode a salt: {e}"))?;
    let hash = argon2()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| anyhow::anyhow!("cannot hash a password: {e}"))?;
    Ok(hash.to_string())
}

fn verify_blocking(password: &str, phc: &str) -> bool {
    match PasswordHash::new(phc) {
        // The parameters come from the stored hash, so older hashes keep verifying.
        Ok(parsed) => argon2()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok(),
        Err(_) => false,
    }
}

impl Passwords {
    /// Checks a new password's length. `field` is where it was in the request.
    pub fn check(field: &str, password: &str) -> Result<(), ApiError> {
        let len = password.chars().count();
        if len < MIN_LEN {
            return Err(ApiError::validation(vec![Violation::new(
                field,
                "password_too_short",
                format!("Choose a password of at least {MIN_LEN} characters."),
            )]));
        }
        if len > MAX_LEN {
            return Err(ApiError::validation(vec![Violation::new(
                field,
                "password_too_long",
                format!("Choose a password of at most {MAX_LEN} characters."),
            )]));
        }
        Ok(())
    }

    /// Hashes a password for storing.
    pub async fn hash(&self, password: &str) -> anyhow::Result<String> {
        let _permit = self.permits.acquire().await?;
        let password = password.to_string();
        tokio::task::spawn_blocking(move || hash_blocking(&password)).await?
    }

    /// Whether `password` matches `stored`. With no stored hash (no such account, or one that has
    /// not set a password yet) it does the same work and answers false.
    pub async fn verify(&self, password: &str, stored: Option<&str>) -> bool {
        let phc: Arc<str> = match stored {
            Some(s) => Arc::from(s),
            None => match self.dummy().await {
                Ok(d) => d,
                Err(_) => return false,
            },
        };
        let is_real = stored.is_some();
        let Ok(_permit) = self.permits.acquire().await else {
            return false;
        };
        // Passwords longer than any we accept cannot match; checking them anyway keeps the timing
        // the same and bounds nothing, so cut them to the limit first.
        let password: String = password.chars().take(MAX_LEN + 1).collect();
        let ok = tokio::task::spawn_blocking(move || verify_blocking(&password, &phc))
            .await
            .unwrap_or(false);
        ok && is_real
    }

    async fn dummy(&self) -> anyhow::Result<Arc<str>> {
        self.dummy
            .get_or_try_init(|| async {
                let random = super::secrets::opaque();
                let h = tokio::task::spawn_blocking(move || hash_blocking(&random)).await??;
                Ok::<_, anyhow::Error>(Arc::from(h.as_str()))
            })
            .await
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hash_and_verify() {
        let p = Passwords::default();
        let h = p.hash("correct horse battery").await.unwrap();
        assert!(h.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"), "{h}");
        assert!(p.verify("correct horse battery", Some(&h)).await);
        assert!(!p.verify("correct horse batterz", Some(&h)).await);
        assert!(!p.verify("anything", None).await);
        assert!(!p.verify("anything", Some("not a phc string")).await);
    }

    #[test]
    fn length_rules() {
        assert!(Passwords::check("password", "short").is_err());
        assert!(Passwords::check("password", "exactly-10").is_ok());
        let e = Passwords::check("new", &"x".repeat(MAX_LEN + 1)).unwrap_err();
        assert_eq!(e.violations[0].field, "new");
        assert_eq!(e.violations[0].code, "password_too_long");
    }
}
