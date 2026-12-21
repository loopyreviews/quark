//! Limits on guessing: login attempts per address and per account, and a simple rate limit for
//! unauthenticated routes that create things.
//!
//! Failed logins are free up to a threshold, then each further failure locks the key for twice as
//! long as the last, up to a cap. A key forgets its failures after an hour without one. The
//! account key is the login as typed (lower-cased), whether or not such an account exists, so the
//! limiter's answers say nothing about which accounts exist.

use std::collections::HashMap;
use std::sync::Mutex;

use chrono::{DateTime, Duration, Utc};

/// Failures an address may make before backoff starts. Generous, because many people can share
/// one address behind a proxy or a NAT.
const IP_FREE: u32 = 30;
/// Failures an account may take before backoff starts.
const ACCOUNT_FREE: u32 = 5;
/// The longest lock.
const MAX_LOCK_SECS: i64 = 15 * 60;
/// How long a key remembers its failures.
const FORGET_AFTER_SECS: i64 = 3600;
/// Above this many keys the limiter drops the ones that have forgotten their failures.
const PRUNE_ABOVE: usize = 10_000;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    Ip(String),
    Account(String),
    Bucket(&'static str, String),
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    failures: u32,
    // Fixed for a bucket, extended by each failed login for backoff entries.
    expires_at: DateTime<Utc>,
    locked_until: Option<DateTime<Utc>>,
}

#[derive(Debug, Default)]
pub struct Limiter {
    entries: Mutex<HashMap<Key, Entry>>,
}

fn lock_secs(failures: u32, free: u32) -> Option<i64> {
    let over = failures.checked_sub(free)?;
    if over == 0 {
        return None;
    }
    Some((1i64 << (over - 1).min(20)).min(MAX_LOCK_SECS))
}

impl Limiter {
    fn with<R>(&self, f: impl FnOnce(&mut HashMap<Key, Entry>) -> R) -> R {
        f(&mut self.entries.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Seconds until a login from `ip` for `account` may be tried, or `None` when it may now.
    pub fn login_wait(&self, ip: Option<&str>, account: &str, now: DateTime<Utc>) -> Option<u64> {
        self.with(|m| {
            let keys = [
                ip.map(|i| Key::Ip(i.into())),
                Some(Key::Account(account_key(account))),
            ];
            keys.into_iter()
                .flatten()
                .filter_map(|k| m.get(&k).and_then(|e| e.locked_until))
                .filter(|until| *until > now)
                .map(|until| ceil_secs(until - now))
                .max()
        })
    }

    /// Records a failed login.
    pub fn login_failed(&self, ip: Option<&str>, account: &str, now: DateTime<Utc>) {
        self.with(|m| {
            if let Some(ip) = ip {
                bump(m, Key::Ip(ip.into()), IP_FREE, now);
            }
            bump(m, Key::Account(account_key(account)), ACCOUNT_FREE, now);
            if m.len() > PRUNE_ABOVE {
                prune(m, now);
            }
        });
    }

    /// Clears an account's failures after it signed in.
    pub fn login_succeeded(&self, account: &str) {
        self.with(|m| m.remove(&Key::Account(account_key(account))));
    }

    /// Counts a hit on `bucket` for `who`; `Some(seconds)` when over `max` per `per` and refused.
    pub fn hit(
        &self,
        bucket: &'static str,
        who: &str,
        max: u32,
        per: Duration,
        now: DateTime<Utc>,
    ) -> Option<u64> {
        self.with(|m| {
            let key = Key::Bucket(bucket, who.to_string());
            let e = m.entry(key).or_insert(Entry {
                failures: 0,
                expires_at: now + per,
                locked_until: None,
            });
            // A fixed window that starts at the first hit.
            if now >= e.expires_at {
                e.failures = 0;
                e.expires_at = now + per;
            }
            if e.failures >= max {
                return Some(ceil_secs(e.expires_at - now));
            }
            e.failures += 1;
            if m.len() > PRUNE_ABOVE {
                prune(m, now);
            }
            None
        })
    }

    /// Drops what no longer matters.
    pub fn prune(&self, now: DateTime<Utc>) {
        self.with(|m| prune(m, now));
    }

    pub fn len(&self) -> usize {
        self.with(|m| m.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Whole seconds, rounded up, at least one: what `Retry-After` should say.
fn ceil_secs(d: Duration) -> u64 {
    let ms = d.num_milliseconds().max(0);
    ((ms + 999) / 1000).max(1) as u64
}

fn account_key(login: &str) -> String {
    login.trim().to_lowercase()
}

fn bump(m: &mut HashMap<Key, Entry>, key: Key, free: u32, now: DateTime<Utc>) {
    let expires_at = now + Duration::seconds(FORGET_AFTER_SECS);
    let e = m.entry(key).or_insert(Entry {
        failures: 0,
        expires_at,
        locked_until: None,
    });
    if now >= e.expires_at {
        e.failures = 0;
    }
    e.failures = e.failures.saturating_add(1);
    e.expires_at = expires_at;
    e.locked_until = lock_secs(e.failures, free).map(|s| now + Duration::seconds(s));
}

fn prune(m: &mut HashMap<Key, Entry>, now: DateTime<Utc>) {
    m.retain(|_, e| e.expires_at > now || e.locked_until.is_some_and(|u| u > now));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + secs, 0).unwrap()
    }

    #[test]
    fn accounts_back_off_after_a_few_failures() {
        let l = Limiter::default();
        for i in 0..5 {
            assert_eq!(l.login_wait(Some("192.0.2.1"), "ada", t(i)), None);
            l.login_failed(Some("192.0.2.1"), "ada", t(i));
        }
        assert_eq!(l.login_wait(Some("192.0.2.1"), "Ada", t(5)), None);
        l.login_failed(Some("192.0.2.1"), "ada", t(5));
        assert_eq!(
            l.login_wait(Some("192.0.2.2"), "ADA ", t(5)),
            Some(1),
            "any address, any case"
        );
        l.login_failed(None, "ada", t(6));
        assert_eq!(l.login_wait(None, "ada", t(6)), Some(2));
        l.login_failed(None, "ada", t(8));
        assert_eq!(l.login_wait(None, "ada", t(8)), Some(4));
        assert_eq!(
            l.login_wait(None, "grace", t(8)),
            None,
            "other accounts are unaffected"
        );
        l.login_succeeded("ada");
        assert_eq!(l.login_wait(None, "ada", t(8)), None);
    }

    #[test]
    fn locks_are_capped_and_failures_are_forgotten() {
        let l = Limiter::default();
        for i in 0..40 {
            l.login_failed(None, "ada", t(i));
        }
        assert_eq!(l.login_wait(None, "ada", t(39)), Some(MAX_LOCK_SECS as u64));
        l.login_failed(None, "ada", t(39 + FORGET_AFTER_SECS));
        assert_eq!(l.login_wait(None, "ada", t(39 + FORGET_AFTER_SECS)), None);
    }

    #[test]
    fn addresses_back_off_across_accounts() {
        let l = Limiter::default();
        for i in 0..=IP_FREE {
            l.login_failed(Some("192.0.2.9"), &format!("user{i}"), t(0));
        }
        assert_eq!(
            l.login_wait(Some("192.0.2.9"), "someone-new", t(0)),
            Some(1)
        );
        assert_eq!(l.login_wait(Some("192.0.2.8"), "someone-new", t(0)), None);
    }

    #[test]
    fn buckets_count_hits_per_window() {
        let l = Limiter::default();
        let per = Duration::seconds(60);
        for _ in 0..3 {
            assert_eq!(l.hit("device", "192.0.2.1", 3, per, t(0)), None);
        }
        assert_eq!(l.hit("device", "192.0.2.1", 3, per, t(10)), Some(50));
        assert_eq!(l.hit("device", "192.0.2.2", 3, per, t(10)), None);
        assert_eq!(
            l.hit("device", "192.0.2.1", 3, per, t(60)),
            None,
            "a new window"
        );
    }

    #[test]
    fn pruning_respects_individual_bucket_windows() {
        let l = Limiter::default();
        let hour = Duration::hours(1);
        l.hit("forgot-account", "grace", 3, hour, t(0));
        l.hit("mail-test", "ada", 10, Duration::minutes(10), t(0));
        l.prune(t(1800));
        assert_eq!(l.len(), 1);
        assert_eq!(l.hit("forgot-account", "grace", 3, hour, t(1800)), None);
        assert_eq!(l.hit("forgot-account", "grace", 3, hour, t(1800)), None);
        assert_eq!(
            l.hit("forgot-account", "grace", 3, hour, t(1800)),
            Some(1800)
        );
        l.prune(t(3600));
        assert!(l.is_empty());
    }

    #[test]
    fn pruning_keeps_what_still_matters() {
        let l = Limiter::default();
        l.login_failed(Some("192.0.2.1"), "ada", t(0));
        assert_eq!(l.len(), 2);
        l.prune(t(10));
        assert_eq!(l.len(), 2);
        l.prune(t(FORGET_AFTER_SECS + 1));
        assert!(l.is_empty());
    }
}
