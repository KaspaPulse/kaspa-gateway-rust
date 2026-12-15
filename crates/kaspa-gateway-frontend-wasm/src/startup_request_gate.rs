//! Single-flight startup preference IPC admission, independent of DOM timers.
//! Expiry revokes presentation authority, never native execution ownership.
use wasm_bindgen::prelude::*;

const READ_TIMEOUT_MS: f64 = 8000.0;
const WRITE_TIMEOUT_MS: f64 = 30000.0;

#[derive(Clone, Copy)]
struct Flight {
    token: u32,
    start: f64,
    timeout: f64,
    expired: bool,
}

#[wasm_bindgen]
#[derive(Default)]
pub struct StartupRequestGate {
    last_token: u32,
    flight: Option<Flight>,
}

#[wasm_bindgen]
impl StartupRequestGate {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    /// Zero is a refusal, never a usable request identity.
    pub fn begin(&mut self, write: bool, now: f64) -> u32 {
        self.begin_with_timeout(
            now,
            if write {
                WRITE_TIMEOUT_MS
            } else {
                READ_TIMEOUT_MS
            },
        )
    }

    pub fn active(&self) -> bool {
        self.flight.is_some()
    }

    #[wasm_bindgen(js_name = timeoutMs)]
    pub fn timeout_ms(&self, token: u32) -> f64 {
        self.flight
            .filter(|f| f.token == token)
            .map_or(0.0, |f| f.timeout)
    }

    /// A deadline callback may withdraw evidence but never release the flight.
    pub fn expire(&mut self, token: u32) -> bool {
        let Some(f) = self.flight.as_mut().filter(|f| f.token == token) else {
            return false;
        };
        if f.expired {
            return false;
        }
        f.expired = true;
        true
    }

    /// Only real IPC settlement releases its matching flight.
    pub fn finish(&mut self, token: u32, now: f64) -> bool {
        if !self.flight.is_some_and(|f| f.token == token) {
            return false;
        }
        let accepted = self.accepts(token, now);
        self.flight = None;
        accepted
    }
}

impl StartupRequestGate {
    fn begin_with_timeout(&mut self, now: f64, timeout: f64) -> u32 {
        if self.flight.is_some() || !now.is_finite() || now < 0.0 {
            return 0;
        }
        let Some(token) = self.last_token.checked_add(1) else {
            return 0;
        };
        self.last_token = token;
        self.flight = Some(Flight {
            token,
            start: now,
            timeout,
            expired: false,
        });
        token
    }

    fn accepts(&self, token: u32, now: f64) -> bool {
        self.flight.is_some_and(|f| {
            f.token == token
                && !f.expired
                && now.is_finite()
                && now >= f.start
                && now - f.start < f.timeout
        })
    }
}

/// Discovery, profile refresh and recovery share one read-only scoped owner
/// flight. An intermediate profile reply cannot extend the overall deadline.
#[wasm_bindgen]
#[derive(Default)]
pub struct BridgeStatusGate {
    gate: StartupRequestGate,
}

#[wasm_bindgen]
impl BridgeStatusGate {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin(&mut self, now: f64) -> u32 {
        self.gate.begin_with_timeout(now, 6000.0)
    }
    pub fn active(&self) -> bool {
        self.gate.active()
    }
    pub fn accepts(&self, token: u32, now: f64) -> bool {
        self.gate.accepts(token, now)
    }
    pub fn expire(&mut self, token: u32) -> bool {
        self.gate.expire(token)
    }
    pub fn finish(&mut self, token: u32, now: f64) -> bool {
        self.gate.finish(token, now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_and_write_share_one_native_flight() {
        let mut g = StartupRequestGate::new();
        let r = g.begin(false, 0.0);
        assert_ne!(r, 0);
        assert_eq!(g.timeout_ms(r), 8000.0);
        assert_eq!(g.begin(true, 1.0), 0);
        assert!(g.finish(r, 7999.0));
        let w = g.begin(true, 8000.0);
        assert_ne!(w, r);
        assert_eq!(g.timeout_ms(w), 30000.0);
        assert_eq!(g.begin(false, 8001.0), 0);
        assert!(g.finish(w, 37999.0));
    }

    #[test]
    fn timer_expiry_retains_owner_until_actual_settlement() {
        let mut g = StartupRequestGate::new();
        let t = g.begin(true, 0.0);
        assert!(g.expire(t));
        assert!(!g.expire(t));
        assert!(g.active());
        assert_eq!(g.begin(false, 30001.0), 0);
        assert_eq!(g.begin(true, 30001.0), 0);
        assert!(!g.finish(t, 30002.0));
        assert!(!g.active());
    }

    #[test]
    fn delayed_timer_cannot_admit_late_result() {
        let mut g = StartupRequestGate::new();
        let t = g.begin(false, 500.0);
        assert!(!g.finish(t, 8500.0));
        let t = g.begin(true, 9000.0);
        assert!(!g.finish(t, 39000.0));
    }

    #[test]
    fn stale_callback_never_releases_a_new_request() {
        let mut g = StartupRequestGate::new();
        let a = g.begin(false, 0.0);
        assert!(g.finish(a, 1.0));
        let b = g.begin(false, 2.0);
        assert!(!g.expire(a));
        assert!(!g.finish(a, 3.0));
        assert_eq!(g.timeout_ms(a), 0.0);
        assert!(g.active());
        assert!(g.finish(b, 3.0));
    }

    #[test]
    fn malformed_or_regressing_clock_fails_closed() {
        let mut g = StartupRequestGate::new();
        for n in [f64::NAN, f64::INFINITY, -1.0] {
            assert_eq!(g.begin(false, n), 0);
        }
        for n in [f64::NAN, f64::INFINITY, 99.0] {
            let t = g.begin(false, 100.0);
            assert!(!g.finish(t, n));
            assert!(!g.active());
        }
    }

    #[test]
    fn bridge_profile_and_status_share_deadline_and_slot() {
        let mut g = BridgeStatusGate::new();
        let t = g.begin(100.0);
        assert_ne!(t, 0);
        assert!(g.accepts(t, 6099.0));
        assert!(!g.accepts(t, 6100.0));
        assert!(g.active());
        assert_eq!(g.begin(6101.0), 0);
        assert!(!g.finish(t, 6101.0));
        assert!(!g.active());
    }

    #[test]
    fn bridge_timeout_and_stale_callbacks_never_release_new_owner() {
        let mut g = BridgeStatusGate::new();
        let a = g.begin(0.0);
        assert!(g.expire(a));
        assert!(!g.accepts(a, 1.0));
        assert!(g.active());
        assert!(!g.finish(a, 6001.0));
        let b = g.begin(6002.0);
        assert_ne!(a, b);
        assert!(!g.expire(a));
        assert!(!g.finish(a, 6003.0));
        assert!(g.accepts(b, 6003.0));
        assert!(g.finish(b, 6004.0));
    }

    #[test]
    fn request_identity_never_wraps() {
        let mut g = StartupRequestGate {
            last_token: u32::MAX - 1,
            flight: None,
        };
        let t = g.begin(false, 0.0);
        assert_eq!(t, u32::MAX);
        assert!(g.finish(t, 1.0));
        assert_eq!(g.begin(false, 2.0), 0);
    }
}
