//! Read-only projection of authenticated scoped miner evidence.
//! UI admission is intentionally conservative; native admission is authoritative.
use js_sys::{Array, Object, Reflect};
use std::collections::HashSet;
use wasm_bindgen::{JsCast, prelude::*};

const OBSERVATION_MAX_AGE: f64 = 2500.0;
const METRIC_MAX_AGE: f64 = 6000.0;
const MAX_DEVICES: u32 = 17;

fn prop(v: &JsValue, key: &str) -> JsValue {
    if v.is_null() || v.is_undefined() {
        return JsValue::UNDEFINED;
    }
    Reflect::get(v, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}
fn text(v: &JsValue, key: &str) -> Option<String> {
    prop(v, key).as_string()
}
fn is(v: &JsValue, key: &str, expected: &str) -> bool {
    text(v, key).as_deref() == Some(expected)
}
fn flag(v: &JsValue, key: &str, expected: bool) -> bool {
    prop(v, key).as_bool() == Some(expected)
}
fn number(v: &JsValue, key: &str) -> Option<f64> {
    prop(v, key).as_f64()
}
fn pid(v: &JsValue, key: &str) -> Option<u32> {
    let n = number(v, key)?;
    (n.is_finite() && n.fract() == 0.0 && n > 0.0 && n <= f64::from(u32::MAX)).then_some(n as u32)
}
fn decimal(value: &str) -> Option<u64> {
    if value.is_empty() || value.len() > 20 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = value.parse::<u64>().ok()?;
    (n.to_string() == value).then_some(n)
}
fn positive_decimal(v: &JsValue, key: &str) -> Option<u64> {
    decimal(&text(v, key)?).filter(|n| *n > 0)
}
fn profile_id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
fn gpu_id(s: &str) -> Option<&str> {
    let id = s.strip_prefix("gpu:")?;
    let uuid = id.strip_prefix("GPU-")?;
    if uuid.len() != 36 {
        return None;
    }
    uuid.bytes()
        .enumerate()
        .all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
        .then_some(id)
}
fn put(obj: &Object, key: &str, value: &JsValue) {
    let _ = Reflect::set(obj, &JsValue::from_str(key), value);
}
fn put_text(obj: &Object, key: &str, value: &str) {
    put(obj, key, &JsValue::from_str(value));
}

#[wasm_bindgen(js_name=scopedMinerObservationAge)]
pub fn observation_age(start: f64, now: f64) -> f64 {
    if !start.is_finite() || !now.is_finite() || start < 0.0 || now < start {
        f64::INFINITY
    } else {
        now - start
    }
}
#[wasm_bindgen(js_name=scopedMinerFreshAge)]
pub fn fresh_age(age: f64) -> bool {
    age.is_finite() && (0.0..=OBSERVATION_MAX_AGE).contains(&age)
}

fn valid_public_profile(p: &JsValue) -> bool {
    is(p, "network", "testnet10")
        && text(p, "id").is_some_and(|id| profile_id(&id))
        && text(p, "endpoint").is_some_and(|ep| {
            ep.starts_with("https://")
                && (9..=2048).contains(&ep.len())
                && !ep.chars().any(char::is_control)
        })
}

/// Only a structurally valid no-owner observation may reveal managed controls.
/// A valid active but disconnected owner remains scoped; it is not "no owner".
#[wasm_bindgen(js_name = scopedOwnerStatusValid)]
pub fn owner_status_valid(s: &JsValue) -> bool {
    let p = prop(s, "selected_profile");
    let state = text(s, "bridge_state");
    let attached = prop(s, "controlled_miner_attached").as_bool();
    if !matches!(
        state.as_deref(),
        Some("stopped" | "running" | "stopping" | "faulted")
    ) || attached.is_none()
    {
        return false;
    }
    if p.is_null() {
        return matches!(state.as_deref(), Some("stopped" | "faulted"))
            && attached == Some(false)
            && prop(s, "remote").is_null();
    }
    valid_public_profile(&p)
}

#[wasm_bindgen(js_name = scopedOwnerProfilesValid)]
pub fn owner_profiles_valid(v: &JsValue) -> bool {
    if !Array::is_array(v) {
        return false;
    }
    let rows: Array = v.clone().unchecked_into();
    if rows.length() > 16 {
        return false;
    }
    let mut ids = HashSet::new();
    rows.iter()
        .all(|p| valid_public_profile(&p) && text(&p, "id").is_some_and(|id| ids.insert(id)))
}

#[wasm_bindgen(js_name=scopedMinerVerified)]
pub fn verified(s: &JsValue) -> bool {
    let p = prop(s, "selected_profile");
    let r = prop(s, "remote");
    is(&p, "network", "testnet10")
        && text(&p, "id").is_some_and(|v| profile_id(&v))
        && text(&p, "endpoint").is_some_and(|ep| {
            ep.starts_with("https://")
                && ep.len() > 8
                && text(&r, "endpoint").as_deref() == Some(ep.as_str())
        })
        && is(&r, "network", "testnet10")
        && is(&r, "state", "attached")
        && flag(&r, "attached", true)
        && flag(&r, "network_verified", true)
        && flag(&r, "persistent_connection", true)
        && flag(&r, "local_core_started", false)
        && flag(&r, "mining_enabled", false)
}
#[wasm_bindgen(js_name=scopedMinerCanAttach)]
pub fn can_attach(s: &JsValue, known: bool) -> bool {
    known
        && flag(s, "controlled_miner_release_qualified", true)
        && flag(s, "can_start_controlled_miner", true)
        && flag(s, "controlled_miner_attached", false)
        && verified(s)
}
#[wasm_bindgen(js_name=scopedMinerValidReward)]
pub fn valid_reward(value: &JsValue) -> bool {
    value.as_string().is_some_and(|s| {
        s.strip_prefix("kaspatest:").is_some_and(|body| {
            (10..=148).contains(&body.len())
                && s.len() <= 160
                && body
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
    })
}

struct Device {
    engine: String,
    backend: String,
    last_state: String,
    requested: bool,
    raw: JsValue,
}
fn matching_frame(s: &JsValue, v: &JsValue) -> Option<JsValue> {
    let owner = pid(v, "workerPid")?;
    let epoch = positive_decimal(v, "bridgeEpoch")?;
    if !is(v, "network", "testnet10")
        || !flag(v, "sessionOpen", true)
        || pid(s, "controlled_miner_pid") != Some(owner)
        || positive_decimal(s, "controlled_miner_epoch") != Some(epoch)
    {
        return None;
    }
    let f = prop(&prop(v, "devices"), "frame");
    if number(&f, "version") != Some(2.0)
        || !is(&f, "network", "testnet10")
        || pid(&f, "workerPid") != Some(owner)
        || positive_decimal(&f, "bridgeEpoch") != Some(epoch)
        || !flag(&f, "sessionOpen", true)
        || positive_decimal(&f, "sequence").is_none()
    {
        return None;
    }
    Some(f)
}
/// A page-lifetime watermark for the in-process native desktop owner.
/// Native read_seq is incremented for each device frame; the bridge epoch
/// is allocated monotonically in the same desktop process. Clearing a
/// presentation, switching tabs, or failing an action must not reset it.
#[wasm_bindgen]
#[derive(Default)]
pub struct ScopedFrameWatermark {
    last: Option<(u32, u64, u64)>,
}

impl ScopedFrameWatermark {
    fn advance(&mut self, pid: u32, epoch: u64, sequence: u64) -> bool {
        if pid == 0 || epoch == 0 || sequence == 0 {
            return false;
        }
        if let Some((old_pid, old_epoch, old_sequence)) = self.last {
            if pid != old_pid
                || epoch < old_epoch
                || (epoch == old_epoch && sequence <= old_sequence)
            {
                return false;
            }
        }
        self.last = Some((pid, epoch, sequence));
        true
    }
}

#[wasm_bindgen]
impl ScopedFrameWatermark {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    /// No raw-only view, malformed frame or stale scope can renew the
    /// device evidence. The native admission gate is still authoritative.
    pub fn accept(&mut self, s: &JsValue, v: &JsValue, age: f64) -> bool {
        if !verified(s) || !flag(s, "controlled_miner_attached", true) || !fresh_age(age) {
            return false;
        }
        let Some(f) = matching_frame(s, v) else {
            return false;
        };
        let Some(current) = prop(&f, "measurementsCurrent").as_bool() else {
            return false;
        };
        // Even a valid non-current frame consumes its sequence. It cannot
        // authorize control, nor can an older current frame supersede it.
        if current && devices(s, v, true, age).is_none() {
            return false;
        }
        let Some(pid) = pid(&f, "workerPid") else {
            return false;
        };
        let Some(epoch) = positive_decimal(&f, "bridgeEpoch") else {
            return false;
        };
        let Some(sequence) = positive_decimal(&f, "sequence") else {
            return false;
        };
        self.advance(pid, epoch, sequence)
    }
}

fn devices(s: &JsValue, v: &JsValue, known: bool, age: f64) -> Option<Vec<Device>> {
    if !known
        || !verified(s)
        || !flag(s, "controlled_miner_attached", true)
        || !is(s, "bridge_state", "running")
        || !fresh_age(age)
    {
        return None;
    }
    let f = matching_frame(s, v)?;
    if !flag(&f, "measurementsCurrent", true) {
        return None;
    }
    let rows = prop(&f, "devices");
    if !Array::is_array(&rows) {
        return None;
    }
    let rows: Array = rows.unchecked_into();
    if rows.length() > MAX_DEVICES {
        return None;
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for d in rows.iter() {
        let backend = text(&d, "backend")?;
        let device_id = text(&d, "deviceId")?;
        let last_state = text(&d, "lastState")?;
        let requested = prop(&d, "requested").as_bool()?;
        if !matches!(
            last_state.as_str(),
            "stopped"
                | "starting"
                | "running"
                | "stop_required"
                | "stopping"
                | "faulted"
                | "stop_failed"
        ) {
            return None;
        }
        let engine = match backend.as_str() {
            "cpu" if device_id == "cpu" => "cpu".to_owned(),
            "gpu" => gpu_id(&device_id)?.to_owned(),
            _ => return None,
        };
        // UUID hexadecimal case cannot create a second physical device.
        if !seen.insert(engine.to_ascii_lowercase()) {
            return None;
        }
        out.push(Device {
            engine,
            backend,
            last_state,
            requested,
            raw: d,
        });
    }
    Some(out)
}
#[wasm_bindgen(js_name=scopedMinerFreshDevices)]
pub fn fresh_devices(s: &JsValue, v: &JsValue, known: bool, age: f64) -> Array {
    let out = Array::new();
    for d in devices(s, v, known, age).unwrap_or_default() {
        let row = Object::new();
        put_text(&row, "engine", &d.engine);
        put_text(&row, "backend", &d.backend);
        put_text(&row, "lastState", &d.last_state);
        put(&row, "requested", &JsValue::from_bool(d.requested));
        out.push(&row);
    }
    out
}
fn metric(d: &Device, age: f64) -> Option<Object> {
    if d.last_state != "running" || !d.requested || positive_decimal(&d.raw, "ticket").is_none() {
        return None;
    }
    let m = prop(&d.raw, "live");
    let sample_age = number(&m, "sampleAgeMs")?;
    if !sample_age.is_finite()
        || sample_age < 0.0
        || sample_age.fract() != 0.0
        || sample_age + age > METRIC_MAX_AGE
    {
        return None;
    }
    let hashes = text(&m, "hashes")?;
    let submitted = text(&m, "submitted")?;
    let confirmed = text(&m, "confirmedBlue")?;
    decimal(&hashes)?;
    if decimal(&confirmed)? > decimal(&submitted)? {
        return None;
    }
    let rate = prop(&m, "hashrateHs");
    if !rate.is_null() && !rate.as_f64().is_some_and(|n| n.is_finite() && n >= 0.0) {
        return None;
    }
    let row = Object::new();
    put_text(&row, "engine", &d.engine);
    put(&row, "hashrateHs", &rate);
    put_text(&row, "hashes", &hashes);
    put_text(&row, "submitted", &submitted);
    put_text(&row, "confirmedBlue", &confirmed);
    put(
        &row,
        "expiresAfterMs",
        &JsValue::from_f64((OBSERVATION_MAX_AGE - age).min(METRIC_MAX_AGE - sample_age - age)),
    );
    Some(row)
}
#[wasm_bindgen(js_name=scopedMinerDeviceMetrics)]
pub fn device_metrics(s: &JsValue, v: &JsValue, known: bool, age: f64) -> Array {
    let out = Array::new();
    for d in devices(s, v, known, age).unwrap_or_default() {
        if let Some(row) = metric(&d, age) {
            out.push(&row);
        }
    }
    out
}
fn decision(
    s: &JsValue,
    v: &JsValue,
    known: bool,
    age: f64,
    operation: &str,
) -> Option<&'static str> {
    if !known {
        return Some("status_unavailable");
    }
    if !flag(s, "controlled_miner_release_qualified", true) {
        return Some("release_unqualified");
    }
    if !verified(s) {
        return Some("network_unverified");
    }
    if !is(s, "bridge_state", "running") {
        return Some("bridge_not_running");
    }
    if !flag(s, "controlled_miner_attached", true) || !flag(s, "can_control_miner", true) {
        return Some("owner_unavailable");
    }
    if v.is_null() || v.is_undefined() {
        return Some("observation_unavailable");
    }
    if !fresh_age(age) {
        return Some("observation_stale");
    }
    let Some(f) = matching_frame(s, v) else {
        return Some("observation_unavailable");
    };
    if !flag(&f, "measurementsCurrent", true) {
        return Some("safety_closed");
    }
    let list = devices(s, v, known, age).unwrap_or_default();
    if list.is_empty() {
        return Some("device_unavailable");
    }
    if operation == "stop-all" {
        return None;
    }
    let Some(d) = list.iter().find(|d| {
        operation == format!("enable {}", d.engine) || operation == format!("disable {}", d.engine)
    }) else {
        return Some("device_unavailable");
    };
    if operation.starts_with("disable ") {
        return (!(d.requested || matches!(d.last_state.as_str(), "running" | "starting")))
            .then_some("transition_pending");
    }
    if matches!(
        d.last_state.as_str(),
        "faulted" | "stop_failed" | "stop_required"
    ) {
        return Some("fault_ack_required");
    }
    (d.requested || d.last_state != "stopped").then_some("transition_pending")
}
#[wasm_bindgen(js_name=scopedMinerOperationBlocker)]
pub fn operation_blocker(
    s: &JsValue,
    v: &JsValue,
    known: bool,
    age: f64,
    operation: &str,
) -> JsValue {
    decision(s, v, known, age, operation)
        .map(JsValue::from_str)
        .unwrap_or(JsValue::NULL)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frame_watermark_rejects_duplicate_backward_and_retired_epoch() {
        let mut g = ScopedFrameWatermark::new();
        assert!(g.advance(42, 1, 3));
        assert!(!g.advance(42, 1, 3));
        assert!(!g.advance(42, 1, 2));
        assert!(g.advance(42, 1, 4));
        assert!(g.advance(42, 2, 1));
        assert!(!g.advance(42, 1, u64::MAX));
        assert!(!g.advance(43, 3, 1));
        assert!(g.advance(42, 2, 2));
    }

    #[test]
    fn frame_watermark_preserves_exact_u64_without_wrap_or_poisoning() {
        let mut g = ScopedFrameWatermark::new();
        for (pid, epoch, seq) in [(0, 1, 1), (42, 0, 1), (42, 1, 0)] {
            assert!(!g.advance(pid, epoch, seq));
        }
        assert!(g.advance(42, 1, 9_007_199_254_740_993));
        assert!(g.advance(42, 1, 9_007_199_254_740_994));
        assert!(g.advance(42, 1, u64::MAX));
        assert!(!g.advance(42, 1, 1));
        assert!(g.advance(42, u64::MAX, 1));
        assert!(!g.advance(42, 1, u64::MAX));
    }

    #[test]
    fn exact_u64_and_device_identity() {
        assert_eq!(decimal("18446744073709551615"), Some(u64::MAX));
        assert_eq!(decimal("18446744073709551616"), None);
        assert_eq!(decimal("01"), None);
        assert_eq!(
            gpu_id("gpu:GPU-470e9dbb-3b60-dba7-b2ba-153671dc6f09"),
            Some("GPU-470e9dbb-3b60-dba7-b2ba-153671dc6f09")
        );
        assert!(gpu_id("gpu:GPU-470e9dbb-3b60-dba7-b2ba-153671dc6f0x").is_none());
    }
    #[test]
    fn monotonic_age_boundaries_and_profile_validation() {
        assert!(fresh_age(2500.0));
        assert!(!fresh_age(2500.1));
        assert!(!fresh_age(f64::NAN));
        assert_eq!(observation_age(5.0, 4.0), f64::INFINITY);
        assert_eq!(observation_age(5.0, 10.0), 5.0);
        assert!(profile_id("qa_tn10"));
        assert!(!profile_id("../qa"));
        assert!(!profile_id(&"a".repeat(65)));
    }
}
