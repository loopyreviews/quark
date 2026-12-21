//! Limits password attempts per client and hostname.
//!
//! A client gets a few free tries. After that, each failure locks it out of that hostname for a
//! period that doubles with every further failure, up to a cap. A success clears the record.
//! IPv6 clients are counted per /64, since one host usually owns a whole /64 and could
//! otherwise rotate through it.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::Duration;

use tokio::time::Instant;

/// How strict the limit is.
#[derive(Clone, Debug)]
pub struct LoginLimit {
    /// Failures allowed before the first lockout.
    pub free_attempts: u32,
    /// The first lockout; each further failure doubles it.
    pub base_lockout: Duration,
    /// The longest lockout.
    pub max_lockout: Duration,
    /// A record with no failure for this long is forgotten.
    pub forget_after: Duration,
    /// The most clients remembered at once; the stalest are forgotten first.
    pub max_entries: usize,
}

impl Default for LoginLimit {
    fn default() -> Self {
        LoginLimit {
            free_attempts: 5,
            base_lockout: Duration::from_secs(30),
            max_lockout: Duration::from_secs(15 * 60),
            forget_after: Duration::from_secs(60 * 60),
            max_entries: 50_000,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    failures: u32,
    locked_until: Option<Instant>,
    last: Instant,
}

/// The attempts seen, by client and hostname.
#[derive(Debug)]
pub struct Limiter {
    limit: LoginLimit,
    entries: Mutex<HashMap<(IpAddr, String), Entry>>,
}

/// Groups IPv6 clients by their /64.
fn client_key(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let s = v6.segments();
                IpAddr::V6(std::net::Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
            }
        },
    }
}

impl Limiter {
    pub fn new(limit: LoginLimit) -> Limiter {
        Limiter {
            limit,
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<(IpAddr, String), Entry>> {
        // A panic while holding the lock leaves only counters behind; they are still usable.
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `Err` with the time left when the client is locked out of this hostname.
    pub fn check(&self, ip: IpAddr, host: &str) -> Result<(), Duration> {
        let now = Instant::now();
        let map = self.lock();
        match map.get(&(client_key(ip), host.to_string())) {
            Some(Entry {
                locked_until: Some(until),
                ..
            }) if *until > now => Err(*until - now),
            _ => Ok(()),
        }
    }

    /// Records a failure. Returns the lockout it started, if it started one.
    pub fn fail(&self, ip: IpAddr, host: &str) -> Option<Duration> {
        let now = Instant::now();
        let mut map = self.lock();
        if map.len() >= self.limit.max_entries {
            self.prune(&mut map, now);
        }
        let e = map
            .entry((client_key(ip), host.to_string()))
            .or_insert(Entry {
                failures: 0,
                locked_until: None,
                last: now,
            });
        if now.duration_since(e.last) > self.limit.forget_after {
            e.failures = 0;
        }
        e.failures = e.failures.saturating_add(1);
        e.last = now;
        if e.failures < self.limit.free_attempts {
            return None;
        }
        let doublings = (e.failures - self.limit.free_attempts).min(20);
        let lockout = self
            .limit
            .base_lockout
            .saturating_mul(1u32 << doublings)
            .min(self.limit.max_lockout);
        e.locked_until = Some(now + lockout);
        Some(lockout)
    }

    /// Clears the client's record for this hostname.
    pub fn succeed(&self, ip: IpAddr, host: &str) {
        self.lock().remove(&(client_key(ip), host.to_string()));
    }

    fn prune(&self, map: &mut HashMap<(IpAddr, String), Entry>, now: Instant) {
        map.retain(|_, e| {
            now.duration_since(e.last) <= self.limit.forget_after
                || e.locked_until.is_some_and(|u| u > now)
        });
        if map.len() >= self.limit.max_entries {
            // Still full of live records: drop the stalest tenth rather than grow without bound.
            let mut ages: Vec<((IpAddr, String), Instant)> =
                map.iter().map(|(k, e)| (k.clone(), e.last)).collect();
            ages.sort_by_key(|(_, last)| *last);
            for (k, _) in ages.into_iter().take(self.limit.max_entries / 10 + 1) {
                map.remove(&k);
            }
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.lock().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn locks_out_after_free_attempts_with_growing_backoff() {
        let l = Limiter::new(LoginLimit {
            free_attempts: 3,
            base_lockout: Duration::from_secs(10),
            max_lockout: Duration::from_secs(25),
            ..LoginLimit::default()
        });
        let a = ip("192.0.2.1");
        assert_eq!(l.fail(a, "demo.example.com"), None);
        assert_eq!(l.fail(a, "demo.example.com"), None);
        assert!(l.check(a, "demo.example.com").is_ok());
        assert_eq!(l.fail(a, "demo.example.com"), Some(Duration::from_secs(10)));
        assert!(l.check(a, "demo.example.com").is_err());
        // Other hostnames and other clients are not affected.
        assert!(l.check(a, "other.example.com").is_ok());
        assert!(l.check(ip("192.0.2.2"), "demo.example.com").is_ok());
        tokio::time::advance(Duration::from_secs(11)).await;
        assert!(l.check(a, "demo.example.com").is_ok());
        assert_eq!(l.fail(a, "demo.example.com"), Some(Duration::from_secs(20)));
        tokio::time::advance(Duration::from_secs(21)).await;
        assert_eq!(
            l.fail(a, "demo.example.com"),
            Some(Duration::from_secs(25)),
            "capped"
        );
        l.succeed(a, "demo.example.com");
        assert!(l.check(a, "demo.example.com").is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn ipv6_clients_count_per_slash_64() {
        let l = Limiter::new(LoginLimit {
            free_attempts: 1,
            ..LoginLimit::default()
        });
        l.fail(ip("2001:db8:1:2::1"), "h");
        assert!(l.check(ip("2001:db8:1:2::ffff"), "h").is_err());
        assert!(l.check(ip("2001:db8:1:3::1"), "h").is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn memory_is_bounded() {
        let l = Limiter::new(LoginLimit {
            max_entries: 100,
            ..LoginLimit::default()
        });
        for i in 0..1000u32 {
            l.fail(IpAddr::V4(std::net::Ipv4Addr::from(i)), "h");
        }
        assert!(l.len() <= 100, "{}", l.len());
    }
}
