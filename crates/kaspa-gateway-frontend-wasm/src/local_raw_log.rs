//! Read-only, bounded raw log evidence and polling. No runtime actions.
use js_sys::{Array, Function, JsString, Object, Promise, Reflect};
use std::cell::{Cell, RefCell};
use wasm_bindgen::{JsCast, closure::Closure, prelude::*};
use wasm_bindgen_futures::{JsFuture, spawn_local};

const MAX_BYTES: usize = 128 * 1024;
const MAX_SAFE: f64 = 9_007_199_254_740_991.0;
const DISPLAY_MAX_AGE_MS: f64 = 8000.0;

fn within_deadline(start: f64, now: f64, limit: f64) -> bool {
    start.is_finite() && now.is_finite() && start >= 0.0 && now >= start && now - start < limit
}

/// Shared conservative age check for presentation and clipboard admission.
#[wasm_bindgen(js_name = localRawLogFresh)]
pub fn evidence_fresh(observed_at: f64, now: f64) -> bool {
    within_deadline(observed_at, now, DISPLAY_MAX_AGE_MS)
}

fn property(v: &JsValue, key: &str) -> JsValue {
    Reflect::get(v, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}
fn text(v: &JsValue, key: &str) -> Option<String> {
    property(v, key).as_string()
}
fn integer(v: &JsValue, key: &str) -> Option<u64> {
    let n = property(v, key).as_f64()?;
    (n.is_finite() && n >= 0.0 && n <= MAX_SAFE && n.fract() == 0.0).then_some(n as u64)
}
fn pid(v: &JsValue, key: &str) -> Option<u64> {
    integer(v, key).filter(|n| *n > 0 && *n <= u64::from(u32::MAX))
}
fn canonical_decimal(value: &str, zero: bool) -> bool {
    !value.is_empty()
        && value.len() <= 20
        && value.bytes().all(|b| b.is_ascii_digit())
        && (value == "0" || !value.starts_with('0'))
        && value.parse::<u64>().is_ok_and(|n| zero || n > 0)
}
fn bounded_text(v: &JsValue, key: &str) -> Option<String> {
    let raw = property(v, key);
    if !raw.is_string() {
        return None;
    }
    let js: JsString = raw.unchecked_into();
    // Reject obviously oversized strings before allocating a Rust UTF-8 copy.
    // UTF-16 units are a lower bound on the UTF-8 byte count.
    if js.length() as usize > MAX_BYTES {
        return None;
    }
    js.as_string().filter(|s| s.len() <= MAX_BYTES)
}
fn node_selection(network: &str, stream: &str) -> bool {
    matches!(network, "mainnet" | "testnet10") && matches!(stream, "stdout" | "stderr")
}
fn node_valid(v: &JsValue, network: &str, stream: &str) -> Option<()> {
    if !node_selection(network, stream)
        || integer(v, "version")? != 1
        || text(v, "network")? != network
        || text(v, "stream")? != stream
    {
        return None;
    }
    let configured = property(v, "configured").as_bool()?;
    let available = property(v, "available").as_bool()?;
    if !configured {
        return (!available && property(v, "text").is_null()).then_some(());
    }
    if !available {
        return (property(v, "text").is_null()
            && text(v, "reason").is_some_and(|s| !s.is_empty() && s.len() <= 4096))
        .then_some(());
    }
    pid(v, "pid")?;
    bounded_text(v, "text")?;
    Some(())
}
fn pair_valid(v: &JsValue, network: &str) -> Option<()> {
    if network != "testnet10" || integer(v, "version")? != 1 || text(v, "network")? != network {
        return None;
    }
    if !property(v, "configured").as_bool()? {
        return ["workerPid", "readerState", "cpu", "gpu"]
            .iter()
            .all(|k| property(v, k).is_null())
            .then_some(());
    }
    pid(v, "workerPid")?;
    if !canonical_decimal(&text(v, "epoch")?, false)
        || !matches!(
            text(v, "readerState")?.as_str(),
            "waiting" | "open" | "ended"
        )
    {
        return None;
    }
    integer(v, "invalid")?;
    for engine in ["cpu", "gpu"] {
        let item = property(v, engine);
        bounded_text(&item, "text")?;
        integer(&item, "discarded")?;
    }
    Some(())
}
fn scoped_valid(v: &JsValue) -> Option<()> {
    if text(v, "network")? != "testnet10" {
        return None;
    }
    let worker = pid(v, "workerPid")?;
    let epoch = text(v, "bridgeEpoch")?;
    if !canonical_decimal(&epoch, false) {
        return None;
    }
    property(v, "sessionOpen").as_bool()?;
    for engine in ["cpu", "gpu"] {
        let item = property(v, engine);
        let generation = text(&item, "generation")?;
        let active = property(&item, "active").as_bool()?;
        let payload = bounded_text(&item, "text")?;
        integer(&item, "discarded")?;
        if !canonical_decimal(&generation, true)
            || (generation == "0" && (active || !payload.is_empty()))
        {
            return None;
        }
    }
    let devices = property(v, "devices");
    if !devices.is_null() {
        let frame = property(&devices, "frame");
        let rows = property(&frame, "devices");
        if text(&frame, "network")? != "testnet10"
            || pid(&frame, "workerPid")? != worker
            || text(&frame, "bridgeEpoch")? != epoch
            || !Array::is_array(&rows)
            || rows.unchecked_into::<Array>().length() > 17
        {
            return None;
        }
    }
    Some(())
}
#[wasm_bindgen(js_name = localRawLogValidateNode)]
pub fn validate_node(v: &JsValue, network: &str, stream: &str) -> bool {
    node_valid(v, network, stream).is_some()
}
#[wasm_bindgen(js_name = localRawLogValidatePair)]
pub fn validate_pair(v: &JsValue, network: &str) -> bool {
    pair_valid(v, network).is_some()
}
#[wasm_bindgen(js_name = localRawLogValidateScoped)]
pub fn validate_scoped(v: &JsValue) -> bool {
    scoped_valid(v).is_some()
}

#[derive(Clone, Copy)]
enum Kind {
    Node,
    Miner,
    Scoped,
}
impl Kind {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "node" => Some(Self::Node),
            "miner" => Some(Self::Miner),
            "scoped" => Some(Self::Scoped),
            _ => None,
        }
    }
    fn index(self) -> usize {
        match self {
            Self::Node => 0,
            Self::Miner => 1,
            Self::Scoped => 2,
        }
    }
    fn period(self) -> f64 {
        match self {
            Self::Node => 2000.0,
            Self::Miner => 1800.0,
            Self::Scoped => 1500.0,
        }
    }
    fn timeout(self) -> f64 {
        match self {
            Self::Node => 8000.0,
            Self::Miner => 7000.0,
            Self::Scoped => 2500.0,
        }
    }
    fn command(self) -> &'static str {
        match self {
            Self::Node => "kgw_local_node_raw_log_v1",
            Self::Miner => "kgw_local_miner_raw_pair_v1",
            Self::Scoped => "kgw_scoped_desktop_miner_view_v1",
        }
    }
    fn selection(self, network: &str, stream: &str) -> bool {
        match self {
            Self::Node => node_selection(network, stream),
            Self::Miner => network == "testnet10" && stream.is_empty(),
            Self::Scoped => network == "testnet10" && stream.is_empty(),
        }
    }
    fn valid(self, v: &JsValue, network: &str, stream: &str) -> bool {
        match self {
            Self::Node => validate_node(v, network, stream),
            Self::Miner => validate_pair(v, network),
            Self::Scoped => validate_scoped(v),
        }
    }
}
struct Timer {
    id: JsValue,
    _callback: Closure<dyn FnMut()>,
}
#[derive(Default)]
struct Owner {
    callback: Option<Function>,
    timer: Option<Timer>,
    busy: bool,
    generation: u64,
}
thread_local! {
    static OWNERS: RefCell<[Owner; 3]> = RefCell::new(std::array::from_fn(|_| Owner::default()));
}
fn state<R>(kind: Kind, f: impl FnOnce(&mut Owner) -> R) -> R {
    OWNERS.with(|owners| f(&mut owners.borrow_mut()[kind.index()]))
}
fn window() -> JsValue {
    property(&js_sys::global(), "window")
}
fn document() -> JsValue {
    property(&js_sys::global(), "document")
}
fn method(v: &JsValue, key: &str) -> Result<Function, JsValue> {
    property(v, key)
        .dyn_into()
        .map_err(|_| JsValue::from_str("raw log browser API unavailable"))
}
fn monotonic_now() -> f64 {
    let clock = property(&window(), "performance");
    method(&clock, "now")
        .and_then(|f| f.call0(&clock))
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(f64::NAN)
}
fn visible() -> bool {
    text(&document(), "visibilityState").as_deref() == Some("visible")
}
fn generation(kind: Kind) -> u64 {
    state(kind, |s| s.generation)
}
fn invalidate(kind: Kind) {
    state(kind, |s| s.generation = s.generation.wrapping_add(1));
}
fn tick(kind: Kind) {
    if visible()
        && let Some(callback) = state(kind, |s| s.callback.clone())
    {
        let _ = callback.call0(&JsValue::UNDEFINED);
    }
}
fn reconcile(kind: Kind) {
    let win = window();
    if !visible() {
        invalidate(kind);
        if let Some(timer) = state(kind, |s| s.timer.take()) {
            let _ = method(&win, "clearInterval").and_then(|f| f.call1(&win, &timer.id));
        }
        return;
    }
    if state(kind, |s| s.timer.is_some()) {
        return;
    }
    let callback = Closure::<dyn FnMut()>::new(move || tick(kind));
    if let Ok(id) = method(&win, "setInterval")
        .and_then(|f| f.call2(&win, callback.as_ref(), &JsValue::from_f64(kind.period())))
    {
        state(kind, |s| {
            s.timer = Some(Timer {
                id,
                _callback: callback,
            })
        });
        tick(kind);
    }
}
#[wasm_bindgen(js_name = localRawLogInstall)]
pub fn install(kind: &str, callback: Function) -> Result<(), JsValue> {
    let kind = Kind::parse(kind).ok_or_else(|| JsValue::from_str("unknown raw log owner"))?;
    if state(kind, |s| s.callback.is_some()) {
        return Ok(());
    }
    let doc = document();
    let listener = Closure::<dyn FnMut()>::new(move || reconcile(kind));
    method(&doc, "addEventListener")?.call2(
        &doc,
        &JsValue::from_str("visibilitychange"),
        listener.as_ref(),
    )?;
    listener.forget();
    state(kind, |s| s.callback = Some(callback));
    reconcile(kind);
    Ok(())
}
#[wasm_bindgen(js_name = localRawLogInvalidate)]
pub fn invalidate_owner(kind: &str) {
    if let Some(kind) = Kind::parse(kind) {
        invalidate(kind);
    }
}
fn current(kind: Kind, generation_at_start: u64, predicate: &Function) -> bool {
    visible()
        && generation(kind) == generation_at_start
        && predicate
            .call0(&JsValue::UNDEFINED)
            .ok()
            .and_then(|v| v.as_bool())
            == Some(true)
}
struct Flight(Kind);
impl Drop for Flight {
    fn drop(&mut self) {
        state(self.0, |s| s.busy = false);
    }
}

struct ReadRequest {
    kind: Kind,
    generation: u64,
    network: String,
    stream: String,
    predicate: Function,
    receive: Function,
    unavailable: Function,
}
async fn read(request: ReadRequest) {
    let ReadRequest {
        kind,
        generation,
        network,
        stream,
        predicate,
        receive,
        unavailable,
    } = request;
    let _flight = Flight(kind);
    if !current(kind, generation, &predicate) {
        return;
    }
    let win = window();
    let started_at = monotonic_now();
    if !within_deadline(started_at, started_at, kind.timeout()) {
        let _ = unavailable.call0(&JsValue::UNDEFINED);
        return;
    }
    let expired = std::rc::Rc::new(Cell::new(false));
    let timer_expired = expired.clone();
    let timer_predicate = predicate.clone();
    let timer_unavailable = unavailable.clone();
    let callback = Closure::<dyn FnMut()>::new(move || {
        if timer_expired.replace(true) {
            return;
        }
        if current(kind, generation, &timer_predicate) {
            let _ = timer_unavailable.call0(&JsValue::UNDEFINED);
        }
    });
    let Ok(timer) = method(&win, "setTimeout")
        .and_then(|f| f.call2(&win, callback.as_ref(), &JsValue::from_f64(kind.timeout())))
    else {
        let _ = unavailable.call0(&JsValue::UNDEFINED);
        return;
    };
    let result = async {
        let args = Object::new();
        if !matches!(kind, Kind::Scoped) {
            Reflect::set(
                &args,
                &JsValue::from_str("network"),
                &JsValue::from_str(&network),
            )?;
        }
        if matches!(kind, Kind::Node) {
            Reflect::set(
                &args,
                &JsValue::from_str("stream"),
                &JsValue::from_str(&stream),
            )?;
        }
        let core = property(&property(&win, "__TAURI__"), "core");
        let result =
            method(&core, "invoke")?.call2(&core, &JsValue::from_str(kind.command()), &args)?;
        JsFuture::from(Promise::resolve(&result)).await
    }
    .await;
    let _ = method(&win, "clearTimeout").and_then(|f| f.call1(&win, &timer));
    if expired.get() || !current(kind, generation, &predicate) {
        return;
    }
    // A throttled WebView can settle IPC before dispatching its overdue timer.
    // Monotonic age, not the timer callback order, authorizes presentation.
    if !within_deadline(started_at, monotonic_now(), kind.timeout()) {
        let _ = unavailable.call0(&JsValue::UNDEFINED);
        return;
    }
    match result {
        Ok(v) if kind.valid(&v, &network, &stream) => {
            let _ = receive.call1(&JsValue::UNDEFINED, &v);
        }
        _ => {
            let _ = unavailable.call0(&JsValue::UNDEFINED);
        }
    }
}
// One in-flight request per source even if a panel is replaced or a deadline
// expires. The slot remains owned until native IPC really returns.
#[wasm_bindgen(js_name = localRawLogRead)]
pub fn request(
    kind: &str,
    network: &str,
    stream: &str,
    predicate: Function,
    receive: Function,
    unavailable: Function,
) -> bool {
    let Some(kind) = Kind::parse(kind) else {
        return false;
    };
    if !visible()
        || !kind.selection(network, stream)
        || !state(kind, |s| {
            if s.busy {
                false
            } else {
                s.busy = true;
                true
            }
        })
    {
        return false;
    }
    spawn_local(read(ReadRequest {
        kind,
        generation: generation(kind),
        network: network.to_owned(),
        stream: stream.to_owned(),
        predicate,
        receive,
        unavailable,
    }));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raw_log_deadline_is_strict_and_fails_closed_on_clock_errors() {
        for kind in [Kind::Node, Kind::Miner, Kind::Scoped] {
            let limit = kind.timeout();
            assert!(within_deadline(100.0, 100.0 + limit - 0.1, limit));
            assert!(!within_deadline(100.0, 100.0 + limit, limit));
            assert!(!within_deadline(100.0, 99.0, limit));
            assert!(!within_deadline(f64::NAN, 100.0, limit));
            assert!(!within_deadline(100.0, f64::INFINITY, limit));
            assert!(!within_deadline(-1.0, 1.0, limit));
        }
    }

    #[test]
    fn raw_log_display_age_never_renews_on_render() {
        assert!(evidence_fresh(0.0, 0.0));
        assert!(evidence_fresh(100.0, 8099.0));
        assert!(!evidence_fresh(100.0, 8100.0));
        assert!(!evidence_fresh(100.0, 99.0));
        assert!(!evidence_fresh(f64::NAN, 100.0));
    }

    #[test]
    fn log_epoch_is_canonical_bounded_u64() {
        for valid in ["1", "18446744073709551615"] {
            assert!(canonical_decimal(valid, false));
        }
        for invalid in [
            "",
            "0",
            "01",
            "-1",
            "+1",
            "18446744073709551616",
            "1e4",
            " 1",
        ] {
            assert!(!canonical_decimal(invalid, false));
        }
        assert!(canonical_decimal("0", true));
    }
    #[test]
    fn raw_log_selection_is_fixed_and_local() {
        assert!(Kind::Node.selection("mainnet", "stderr"));
        assert!(Kind::Node.selection("testnet10", "stdout"));
        assert!(!Kind::Node.selection("testnet14", "stdout"));
        assert!(!Kind::Node.selection("mainnet", "../stdout"));
        assert!(Kind::Miner.selection("testnet10", ""));
        assert!(!Kind::Miner.selection("mainnet", ""));
        assert!(!Kind::Miner.selection("testnet10", "cpu"));
        assert!(Kind::Scoped.selection("testnet10", ""));
        assert!(!Kind::Scoped.selection("mainnet", ""));
        assert_eq!(Kind::Scoped.timeout(), 2500.0);
        assert_eq!(Kind::Scoped.command(), "kgw_scoped_desktop_miner_view_v1");
    }
}
