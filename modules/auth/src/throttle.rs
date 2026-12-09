//! In-memory login throttle: at most `max_failures` failed attempts per
//! key (client IP + identifier) inside a sliding `window`.
//!
//! LIMITATION: state lives in this process only. Behind a load balancer
//! with N instances the effective limit is N x `max_failures`, and a
//! restart resets it. The hosted edition must replace this with a shared
//! store (e.g. Postgres/Redis) behind the same `check` / `record_failure`
//! / `clear` interface. Fine for single-instance CE.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MAX_KEYS: usize = 10_000;

#[derive(Debug)]
pub struct LoginThrottle {
    max_failures: usize,
    window: Duration,
    failures: Mutex<HashMap<String, Vec<Instant>>>,
}

impl Default for LoginThrottle {
    /// 5 failures / 15 minutes.
    fn default() -> Self {
        LoginThrottle::new(5, Duration::from_secs(15 * 60))
    }
}

impl LoginThrottle {
    pub fn new(max_failures: usize, window: Duration) -> Self {
        LoginThrottle {
            max_failures,
            window,
            failures: Mutex::new(HashMap::new()),
        }
    }

    /// Throttle key. The identifier is lower-cased so `Bob`/`bob` share a bucket.
    pub fn key(ip: &str, identifier: &str) -> String {
        format!("{}|{}", ip, identifier.trim().to_lowercase())
    }

    /// Is this key currently locked out?
    pub fn is_blocked(&self, key: &str) -> bool {
        self.is_blocked_at(key, Instant::now())
    }

    pub fn is_blocked_at(&self, key: &str, now: Instant) -> bool {
        let mut g = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        match g.get_mut(key) {
            Some(v) => {
                v.retain(|t| now.duration_since(*t) < self.window);
                if v.is_empty() {
                    g.remove(key);
                    false
                } else {
                    v.len() >= self.max_failures
                }
            }
            None => false,
        }
    }

    pub fn record_failure(&self, key: &str) {
        self.record_failure_at(key, Instant::now())
    }

    pub fn record_failure_at(&self, key: &str, now: Instant) {
        let mut g = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        if g.len() >= MAX_KEYS && !g.contains_key(key) {
            let window = self.window;
            g.retain(|_, v| {
                v.retain(|t| now.duration_since(*t) < window);
                !v.is_empty()
            });
            if g.len() >= MAX_KEYS {
                g.clear(); // under a flood, forget rather than grow unbounded
            }
        }
        g.entry(key.to_owned()).or_default().push(now);
    }

    /// Forget failures for `key` (after a successful login).
    pub fn clear(&self, key: &str) {
        self.failures
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_after_max_and_expires() {
        let t = LoginThrottle::new(3, Duration::from_secs(60));
        let k = LoginThrottle::key("1.2.3.4", " Bob ");
        assert_eq!(k, "1.2.3.4|bob");
        let t0 = Instant::now();
        for _ in 0..2 {
            t.record_failure_at(&k, t0);
        }
        assert!(!t.is_blocked_at(&k, t0));
        t.record_failure_at(&k, t0);
        assert!(t.is_blocked_at(&k, t0));
        assert!(!t.is_blocked_at("other", t0));
        assert!(!t.is_blocked_at(&k, t0 + Duration::from_secs(61)));
    }

    #[test]
    fn clear_resets() {
        let t = LoginThrottle::new(1, Duration::from_secs(60));
        t.record_failure("k");
        assert!(t.is_blocked("k"));
        t.clear("k");
        assert!(!t.is_blocked("k"));
    }
}
