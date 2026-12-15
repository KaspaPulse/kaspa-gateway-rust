//! Runtime presentation is derived from observed state, never from startup claims.
use super::{get_property, js_boolean, set_property};
use js_sys::{Function, JsString, Number, Object, Reflect, RegExp, Symbol, TypeError};
use wasm_bindgen::{JsCast, prelude::*};

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = Object)]
    fn boxed(value: &JsValue) -> Object;
    #[wasm_bindgen(catch, js_name = String)]
    fn string_value(value: &JsValue) -> Result<JsString, JsValue>;
    #[wasm_bindgen(catch, js_name = Number)]
    fn number_value(value: &JsValue) -> Result<f64, JsValue>;
}

fn property(target: &JsValue, name: &str) -> Result<JsValue, JsValue> {
    if target.is_null() || target.is_undefined() {
        return Err(TypeError::new("Runtime state cannot be null or undefined").into());
    }
    get_property(boxed(target).as_ref(), name)
}

fn default_property(target: &JsValue, name: &str, default: JsValue) -> Result<JsValue, JsValue> {
    let value = property(target, name)?;
    Ok(if value.is_undefined() { default } else { value })
}

fn equals_text(value: &JsValue, expected: &str) -> bool {
    value.as_string().as_deref() == Some(expected)
}

fn object_like(value: &JsValue) -> bool {
    value.is_object() || value.is_function()
}

fn abstract_string(value: &JsValue) -> Result<String, JsValue> {
    if value.is_symbol() {
        return Err(TypeError::new("Cannot convert a Symbol value to a string").into());
    }
    string_value(value).map(String::from)
}

// JavaScript concatenation uses the default primitive hint, unlike String(object).
fn concatenated_text(value: &JsValue) -> Result<String, JsValue> {
    if !object_like(value) {
        return abstract_string(value);
    }
    let exotic = Reflect::get(value, Symbol::to_primitive().as_ref())?;
    if !exotic.is_null() && !exotic.is_undefined() {
        let function = exotic
            .dyn_ref::<Function>()
            .ok_or_else(|| JsValue::from(TypeError::new("Symbol.toPrimitive must be callable")))?;
        let primitive = function.call1(value, &JsValue::from_str("default"))?;
        if object_like(&primitive) {
            return Err(TypeError::new("Cannot convert object to primitive value").into());
        }
        return abstract_string(&primitive);
    }
    for name in ["valueOf", "toString"] {
        let candidate = get_property(value, name)?;
        if let Some(function) = candidate.dyn_ref::<Function>() {
            let primitive = function.call0(value)?;
            if !object_like(&primitive) {
                return abstract_string(&primitive);
            }
        }
    }
    Err(TypeError::new("Cannot convert object to primitive value").into())
}

fn process_state(transition: &str, failed: bool, running: bool) -> &'static str {
    match transition {
        "starting" => "Starting",
        "stopping" => "Stopping",
        _ if failed => "Failed",
        _ if running => "Running",
        _ => "Stopped",
    }
}

fn network_state(running: bool, synced: Option<bool>) -> &'static str {
    match (running, synced) {
        (false, _) => "Not connected",
        (true, Some(true)) => "Synchronized",
        (true, Some(false)) => "Not synchronized",
        (true, None) => "Synchronization not reported",
    }
}

fn semantic_readiness_state(
    role: &str,
    running: bool,
    transition: &str,
    failed: bool,
    observation_fresh: bool,
    rpc_ready: Option<bool>,
    synced: Option<bool>,
) -> &'static str {
    match transition {
        "starting" => return "Starting",
        "stopping" => return "Stopping",
        _ => {}
    }
    if failed {
        return "Failed";
    }
    if !running {
        return "Not ready";
    }
    if !observation_fresh {
        return "Awaiting telemetry";
    }
    if rpc_ready != Some(true) {
        return "Degraded";
    }
    match synced {
        Some(true) => "Verified",
        Some(false) if role.eq_ignore_ascii_case("bridge") => "Waiting for node sync",
        Some(false) => "Synchronizing",
        None => "Awaiting sync",
    }
}

pub(crate) fn runtime_semantic_readiness(
    fields: &JsValue,
    running: bool,
    transition: &str,
    failed: bool,
    role: &str,
) -> Result<&'static str, JsValue> {
    let fresh = running && equals_text(&property(fields, "observation_state")?, "fresh");
    let rpc_ready = if !fresh {
        None
    } else if equals_text(&property(fields, "rpc_ready")?, "true") {
        Some(true)
    } else if equals_text(&property(fields, "rpc_ready")?, "false") {
        Some(false)
    } else {
        None
    };
    let synced = if !fresh {
        None
    } else if equals_text(&property(fields, "synced")?, "true") {
        Some(true)
    } else if equals_text(&property(fields, "synced")?, "false") {
        Some(false)
    } else {
        None
    };
    Ok(semantic_readiness_state(
        role, running, transition, failed, fresh, rpc_ready, synced,
    ))
}

#[wasm_bindgen(js_name = runtimePresentation)]
pub fn runtime_presentation(state: JsValue) -> Result<JsValue, JsValue> {
    // Preserve destructuring order and undefined-only defaults from the public ABI.
    let role = default_property(&state, "role", JsValue::from_str("Node"))?;
    let enabled = default_property(&state, "enabled", JsValue::TRUE)?;
    let running = default_property(&state, "running", JsValue::FALSE)?;
    let transition = default_property(&state, "transition", JsValue::from_str(""))?;
    let error = default_property(&state, "error", JsValue::from_str(""))?;
    let synced = property(&state, "synced")?;
    let running = js_boolean(&running);
    let process = process_state(
        transition.as_string().as_deref().unwrap_or(""),
        js_boolean(&error),
        running,
    );
    let result = Object::new();
    set_property(result.as_ref(), "application", &JsValue::from_str("Ready"))?;
    set_property(
        result.as_ref(),
        "profile",
        &JsValue::from_str(if js_boolean(&enabled) {
            "Enabled"
        } else {
            "Disabled"
        }),
    )?;
    set_property(result.as_ref(), "process", &JsValue::from_str(process))?;
    set_property(
        result.as_ref(),
        "processLabel",
        &JsValue::from_str(&format!("{}: {process}", concatenated_text(&role)?)),
    )?;
    set_property(
        result.as_ref(),
        "network",
        &JsValue::from_str(network_state(running, synced.as_bool())),
    )?;
    Ok(result.into())
}

fn decimal_property(target: &JsValue, name: &str) -> Result<bool, JsValue> {
    let value = property(target, name)?;
    let value = if js_boolean(&value) {
        value
    } else {
        JsValue::from_str("")
    };
    // Retain ECMAScript anchor/coercion behavior and never round integer counters.
    Ok(RegExp::new(r"^\d+$", "").test(&abstract_string(&value)?))
}

/// An absent, malformed or non-finite sample is unknown, never zero.
fn observed_rate(value: &JsValue) -> Option<f64> {
    let value = value.as_f64().or_else(|| {
        value.as_string().and_then(|s| {
            if s.is_empty() || s.trim() != s { return None; }
            s.parse::<f64>().ok()
        })
    })?;
    (value.is_finite() && value >= 0.0).then_some(value)
}

fn observed_flag(value: &JsValue) -> Option<bool> {
    match value.as_string().as_deref() {
        Some("true") => Some(true),
        Some("false") => Some(false),
        _ => None,
    }
}

/// Only explicit, fresh observations identify a device. Legacy V1
/// reports a single selected backend; do not invent another device.
fn observed_backend(fresh: bool, backend: Option<&str>) -> &'static str {
    match (fresh, backend) {
        (true, Some("cpu")) => "CPU",
        (true, Some("cuda")) => "GPU (CUDA)",
        _ => "Miner",
    }
}

fn cpu_activity(fresh: bool, enabled: bool, rate: f64, zero_hashes: bool) -> &'static str {
    if !fresh {
        "Not reported"
    } else if !enabled {
        "Disabled"
    } else if rate.is_finite() && rate > 0.0 {
        "Hashing"
    } else if zero_hashes {
        "Waiting for work"
    } else {
        "No recent hashing reported"
    }
}

/// Read-only device monitoring presentation. The existing native transport
/// supplies one selected backend, never a complete hardware inventory.
/// It cannot establish the other backend's state or a combined live rate.
#[wasm_bindgen(js_name = runtimeDeviceOverview)]
pub fn runtime_device_overview(
    fields: JsValue,
    running: bool,
    network: String,
    language: String,
) -> Result<String, JsValue> {
    if !matches!(network.as_str(), "testnet10" | "testnet13") {
        return Ok(String::new());
    }
    let ar = language.split(['-', '_']).next() == Some("ar");
    let tr = |en: &'static str, arabic: &'static str| if ar { arabic } else { en };
    let unknown = tr("Not reported", "غير متاح");
    let disabled = tr("Disabled", "متوقف");
    let unsupported = tr("Not supported", "غير مدعوم");

    let cpu_threads = concatenated_text(&property(&fields, "cpu_logical_threads")?)?;
    let cpu_hardware = if cpu_threads.parse::<u16>().ok().is_some_and(|v| v > 0) {
        format!("{} {}", tr("Available logical threads:", "الخيوط المنطقية المتاحة:"), cpu_threads)
    } else {
        unknown.to_owned()
    };

    let gpu_count = concatenated_text(&property(&fields, "gpu_count")?)?.parse::<u8>().ok().unwrap_or(0);
    let mut gpu_hardware = if network == "testnet13" { unsupported.to_owned() } else { unknown.to_owned() };
    if network == "testnet10" && gpu_count > 0 {
        let name = concatenated_text(&property(&fields, "gpu0_name")?)?;
        let uuid = concatenated_text(&property(&fields, "gpu0_uuid")?)?;
        if !name.is_empty() && uuid.starts_with("GPU-") {
            gpu_hardware = format!("{} ({})", name, uuid);
            let compute_cap = concatenated_text(&property(&fields, "gpu0_compute_cap")?)?;
            if !compute_cap.is_empty() && compute_cap != "unknown" {
                gpu_hardware.push_str(&format!(
                    "; {}: {}",
                    tr("Compute capability", "قدرة CUDA الحسابية"),
                    compute_cap
                ));
            }
            for (key, label, unit) in [
                ("gpu0_temperature_c", tr("Temperature", "الحرارة"), "°C"),
                ("gpu0_utilization_percent", tr("GPU utilization", "استخدام GPU"), "%"),
                ("gpu0_memory_used_mib", tr("VRAM used", "ذاكرة VRAM المستخدمة"), "MiB"),
                ("gpu0_memory_total_mib", tr("VRAM total", "إجمالي VRAM"), "MiB"),
                ("gpu0_power_w", tr("Measured board power", "قدرة اللوحة المقاسة"), "W"),
            ] {
                let value = concatenated_text(&property(&fields, key)?)?;
                if !value.is_empty() && value != "unknown" {
                    gpu_hardware.push_str(&format!("; {label}: {value} {unit}"));
                }
            }
        }
    }

    let mut cpu_engine = unknown.to_owned();
    let mut gpu_engine = if network == "testnet13" { unsupported.to_owned() } else { unknown.to_owned() };
    let coverage = tr("Hardware inventory + selected backend observation", "جرد العتاد + مراقبة المحرك المحدد").to_owned();
    if running && !fields.is_null() && !fields.is_undefined()
        && equals_text(&property(&fields, "observation_state")?, "fresh")
    {
        let backend = property(&fields, "miner_backend")?.as_string();
        let enabled = observed_flag(&property(&fields, "cpu_enabled")?);
        let valid_backend = matches!(backend.as_deref(), Some("cpu"))
            || (network == "testnet10" && backend.as_deref() == Some("cuda"));
        if valid_backend {
            let ready = observed_flag(&property(&fields, "rpc_ready")?) == Some(true)
                && equals_text(&property(&fields, "synced")?, "true");
            let mut row = unknown.to_owned();
            if enabled == Some(false) {
                row = disabled.to_owned();
            } else if ready && enabled == Some(true) {
                let rate = observed_rate(&property(&fields, "cpu_hashrate_hs")?);
                row = match rate {
                    Some(rate) if rate > 0.0 => tr("Hashing", "يعمل بالتعدين").to_owned(),
                    Some(_) => tr("No recent hashing reported", "لا توجد تجزئة حديثة").to_owned(),
                    None if equals_text(&property(&fields, "cpu_hashes_tried")?, "0") =>
                        tr("Waiting for work", "بانتظار العمل").to_owned(),
                    None => unknown.to_owned(),
                };
                if let Some(rate) = rate {
                    row.push_str(&format!(" ({rate:.2} H/s)"));
                }
                for (key, label) in [
                    ("cpu_hashes_tried", tr("Hashes", "التجزئات")),
                    ("cpu_blocks_submitted", tr("Submitted blocks", "الكتل المرسلة")),
                    ("cpu_blocks_confirmed_blue", tr("Confirmed blue blocks", "الكتل الزرقاء المؤكدة")),
                ] {
                    if decimal_property(&fields, key)? {
                        row.push_str(&format!("; {label}: {}", concatenated_text(&property(&fields, key)?)?));
                    }
                }
            }
            if backend.as_deref() == Some("cpu") { cpu_engine = row; } else { gpu_engine = row; }
        }
    }
    let owner_session = concatenated_text(&property(&fields, "independent_owner_session")?)?;
    let owner_devices = concatenated_text(&property(&fields, "independent_owner_device_count")?)?;
    let owner_requested = concatenated_text(&property(&fields, "independent_owner_requested_count")?)?;
    let owner_stopped = concatenated_text(&property(&fields, "independent_owner_all_stopped")?)?;
    let owner_gate = concatenated_text(&property(&fields, "independent_owner_start_gate_open")?)?;
    let owner_dispatch = concatenated_text(&property(&fields, "independent_owner_dispatch_exposed")?)?;
    let owner = if owner_session == "open" {
        format!(
            "{}: {}; {}: {}; {}: {}; {}: {}; {}: {}",
            tr("Owner session", "جلسة المالك"), tr("open", "مفتوحة"),
            tr("Owner devices", "أجهزة المالك"), owner_devices,
            tr("Requested", "المطلوب"), owner_requested,
            tr("Start gate", "بوابة التشغيل"), if owner_gate == "false" { tr("closed", "مغلقة") } else { unknown },
            tr("Dispatch", "الإرسال"), if owner_dispatch == "false" { tr("not exposed", "غير معروض") } else { unknown }
        )
    } else if owner_session == "closed" {
        format!(
            "{}: {}",
            tr("Owner session", "جلسة المالك"),
            tr("closed (worker exited)", "مغلقة (انتهت عملية العامل)")
        )    } else if owner_session == "unsupported" {
        format!("{}: {}", tr("Owner session", "جلسة المالك"), tr("not applicable", "غير مطبقة"))
    } else {
        format!("{}: {}", tr("Owner session", "جلسة المالك"), unknown)
    };
    let owner = if owner_session == "open" && owner_stopped == "true" {
        format!("{owner}; {}: {}", tr("State", "الحالة"), tr("all stopped", "الكل متوقف"))
    } else { owner };

    let control_inventory = concatenated_text(&property(&fields, "independent_control_inventory")?)?;
    let control_binding = concatenated_text(&property(&fields, "independent_control_binding")?)?;
    let control_cpu = concatenated_text(&property(&fields, "independent_control_cpu_registered")?)?;
    let control_gpu = concatenated_text(&property(&fields, "independent_control_gpu_registered_count")?)?;
    let control = if control_inventory == "registered" {
        format!(
            "{}: CPU {}; GPU {}; {}: {}",
            tr("Control registration", "تسجيل التحكم"),
            if control_cpu == "true" { tr("registered", "مسجل") } else { tr("not registered", "غير مسجل") },
            if control_gpu == "0" { tr("not registered", "غير مسجل").to_owned() } else { format!("{} {}", tr("registered", "مسجل"), control_gpu) },
            tr("Binding", "الربط"),
            if control_binding == "inactive" { tr("inactive", "غير نشط") } else { unknown }
        )
    } else {
        format!("{}: {}", tr("Control registration", "تسجيل التحكم"), unknown)
    };
    Ok(format!(
        "{} [{}] — {} | {} [{}] — {} | {}: {} | {} | {}",
        tr("CPU hardware", "عتاد CPU"), cpu_hardware, cpu_engine,
        tr("GPU hardware", "عتاد GPU"), gpu_hardware, gpu_engine,
        tr("Coverage", "التغطية"), coverage, control, owner
    ))
}
fn frame_decimal(value: &JsValue) -> Option<u64> {
    let text = value.as_string()?;
    if text.is_empty() || text.len() > 20 || !text.bytes().all(|c| c.is_ascii_digit()) { return None; }
    let n = text.parse::<u64>().ok()?;
    (n.to_string() == text).then_some(n)
}
fn frame_rate(value: &JsValue) -> Option<Option<f64>> {
    if value.is_null() { return Some(None); }
    let n = value.as_f64()?;
    (n.is_finite() && n >= 0.0).then_some(Some(n))
}
fn frame_integer(value: &JsValue, max: u32) -> Option<u32> {
    let n = value.as_f64()?;
    (n.is_finite() && n >= 0.0 && n <= f64::from(max) && n.fract() == 0.0).then_some(n as u32)
}

/// Presentation only. Accepts a current ReceivedView produced by the native
/// read-only StatusReceiver, with scope independently supplied by that owner
/// adapter. This is not authentication, hardware discovery, or a control path.
/// Do not reuse a previously rendered view when native freshness is unknown.
#[wasm_bindgen(js_name = runtimeDeviceStatusFrame)]
pub fn runtime_device_status_frame(view: JsValue, network: String, worker_pid: u32,
    bridge_epoch: String, language: String) -> String
{
    let unavailable = if language.split(['-', '_']).next() == Some("ar") {
        "قياسات المحركات: غير متاحة"
    } else {
        "Device measurements: Not reported"
    };
    checked_runtime_device_status_frame(view,network,worker_pid,bridge_epoch,language)
        .unwrap_or_else(||unavailable.to_owned())
}

/// Internal structured validity result. The caller must not use localized
/// display text as an admission or validation decision.
pub(crate) fn checked_runtime_device_status_frame(view: JsValue, network: String,
    worker_pid: u32, bridge_epoch: String, language: String) -> Option<String>
{
    let ar = language.split(['-', '_']).next() == Some("ar");
    let tr = |en: &'static str, arabic: &'static str| if ar { arabic } else { en };
    if !matches!(network.as_str(),"testnet10"|"testnet13") || worker_pid==0
        || frame_decimal(&JsValue::from_str(&bridge_epoch)).is_none_or(|v|v==0) {
        return None;
    }
    (|| -> Option<String> {
        let get=|obj:&JsValue,key:&str| property(obj,key).ok();
        let frame=get(&view,"frame")?;
        if frame_integer(&get(&frame,"version")?,u32::MAX)!=Some(2)
            || get(&frame,"network")?.as_string().as_deref()!=Some(network.as_str())
            || frame_integer(&get(&frame,"workerPid")?,u32::MAX)!=Some(worker_pid)
            || get(&frame,"bridgeEpoch")?.as_string().as_deref()!=Some(bridge_epoch.as_str())
            || frame_decimal(&get(&frame,"sequence")?).is_none_or(|v|v==0) { return None; }
        let open=get(&frame,"sessionOpen")?.as_bool()?;
        let current=get(&frame,"measurementsCurrent")?.as_bool()?;
        if current && !open { return None; }
        let list=get(&frame,"devices")?;
        if !js_sys::Array::is_array(&list) { return None; }
        let devices=js_sys::Array::from(&list);
        if devices.length()>17 { return None; }
        let mut seen=std::collections::BTreeSet::new();
        let mut lines=Vec::new();
        let mut complete=open&&current;
        let mut active=false;
        let mut total=0.0;
        let unknown=tr("Not reported","غير متاح");
        for device in devices.iter() {
            let id=get(&device,"deviceId")?.as_string()?;
            let backend=get(&device,"backend")?.as_string()?;
            let last=get(&device,"lastState")?.as_string()?;
            let requested=get(&device,"requested")?.as_bool()?;
            let ticket=frame_decimal(&get(&device,"ticket")?)?;
            if !seen.insert(id.clone()) || (ticket==0 && last!="stopped") { return None; }
            let (label,limits)=match backend.as_str(){
                "cpu" if id=="cpu"=>{
                    let n=frame_integer(&get(&device,"threads")?,u16::MAX as u32)?;
                    let max=frame_integer(&get(&device,"maxThreads")?,u16::MAX as u32)?;
                    if n==0||n>max||!get(&device,"computeDutyPercent")?.is_null()
                        ||!get(&device,"dutyControlVerified")?.is_null(){return None;}
                    (tr("CPU","المعالج CPU").to_owned(),format!("{} {n}/{max}",tr("Configured threads","الخيوط المضبوطة")))
                },
                "gpu" if network=="testnet10"=>{
                    let key=id.strip_prefix("gpu:")?;
                    if key.is_empty()||key.len()>64||!key.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.'|b':'))
                        ||!get(&device,"threads")?.is_null()||!get(&device,"maxThreads")?.is_null(){return None;}
                    let duty=frame_integer(&get(&device,"computeDutyPercent")?,100)?;
                    let verified=get(&device,"dutyControlVerified")?.as_bool()?;
                    if duty==0||(duty<100&&!verified){return None;}
                    (format!("{} ({key})",tr("GPU","كرت الشاشة GPU")),format!("{} {duty}%",tr("Configured compute duty","نسبة نشاط الحوسبة المضبوطة")))
                },
                _=>return None
            };
            let state=match last.as_str(){
                "stopped"=>tr("Stopped","متوقف"),
                "starting"=>tr("Starting","جارٍ التشغيل"),
                "running"=>tr("Running","يعمل"),
                "stop_required"=>tr("Stop required","يتطلب الإيقاف"),
                "stopping"=>tr("Stopping","جارٍ الإيقاف"),
                "faulted"=>tr("Faulted","خلل"),
                "stop_failed"=>tr("Stop unconfirmed","الإيقاف غير مؤكد"),
                _=>return None
            };
            if matches!(last.as_str(),"starting"|"stop_required"|"stopping"|"stop_failed")
                || (last=="running"&&!requested){complete=false;}
            let mut row=format!("{label}: {} {state}; {} {}; {limits}",tr("Last reported:","آخر حالة مؤكدة:"),tr("Requested:","مطلوب:"),if requested{tr("On","تشغيل")}else{tr("Off","إيقاف")});
            let metric=get(&device,"live")?;
            if last=="running"{active=true;}
            if !metric.is_null(){
                if !current||!open||last!="running"||!requested{return None;}
                let age=frame_integer(&get(&metric,"sampleAgeMs")?,6000)?;
                let hashes=frame_decimal(&get(&metric,"hashes")?)?;
                let submitted=frame_decimal(&get(&metric,"submitted")?)?;
                let blue=frame_decimal(&get(&metric,"confirmedBlue")?)?;
                if blue>submitted{return None;}
                let rate=frame_rate(&get(&metric,"hashrateHs")?)?;
                row.push_str(&format!("; {}: {hashes}; {}: {submitted}; {}: {blue}; {}: {age} ms",
                    tr("Hashes","التجزئات"),tr("Submitted","المرسلة"),tr("Confirmed blue","الزرقاء المؤكدة"),tr("Sample age","عمر العينة")));
                match rate{
                    Some(rate)=>{total+=rate;row.push_str(&format!("; {rate:.2} H/s"));},
                    None=>{complete=false;row.push_str(&format!("; {}: {unknown}",tr("Hashrate","معدل التجزئة")));},
                }
            }else if last=="running"{
                complete=false;
                row.push_str(&format!("; {}: {unknown}",tr("Hashrate","معدل التجزئة")));
            }
            lines.push(row);
        }
        let declared=frame_rate(&get(&view,"combinedLiveHashrateHs")?)?;
        let derived=(complete&&active&&total.is_finite()).then_some(total);
        if declared!=derived{return None;}
        let aggregate=derived.map(|v|format!("{v:.2} H/s")).unwrap_or_else(||unknown.to_owned());
        if lines.is_empty(){lines.push(tr("Registered engines: none reported","المحركات المسجلة: لا توجد بيانات").to_owned());}
        lines.push(format!("{}: {aggregate}",tr("Combined registered-engine hashrate","إجمالي معدل المحركات المسجلة")));
        Some(lines.join(" | "))
    })()
}

#[wasm_bindgen(js_name = runtimeObservationSummary)]
pub fn runtime_observation_summary(
    fields: JsValue,
    running: JsValue,
    cpu_only: JsValue,
) -> Result<String, JsValue> {
    let fields = if fields.is_undefined() {
        Object::new().into()
    } else {
        fields
    };
    let fresh =
        js_boolean(&running) && equals_text(&property(&fields, "observation_state")?, "fresh");
    let rpc_ready = if fresh { observed_flag(&property(&fields, "rpc_ready")?) } else { None };
    let rpc = match rpc_ready {
        Some(true) => "Available",
        Some(false) => "Unavailable",
        None => "Unknown",
    };
    let sync = if !fresh || equals_text(&property(&fields, "synced")?, "unknown") {
        "Not reported"
    } else if equals_text(&property(&fields, "synced")?, "true") {
        "Synchronized"
    } else if equals_text(&property(&fields, "synced")?, "false") {
        "Not synchronized"
    } else {
        "Not reported"
    };
    let mut text = format!("RPC: {rpc} | Sync: {sync}");
    if fresh && decimal_property(&fields, "virtual_daa_score")? {
        text.push_str(&format!(
            " | DAA: {}",
            concatenated_text(&property(&fields, "virtual_daa_score")?)?
        ));
    }
    if js_boolean(&cpu_only) {
        let enabled = if fresh { observed_flag(&property(&fields, "cpu_enabled")?) } else { None };
        let backend = property(&fields, "miner_backend")?.as_string();
        let backend_label = observed_backend(fresh, backend.as_deref());
        let live_ready = fresh && rpc_ready == Some(true)
            && equals_text(&property(&fields, "synced")?, "true")
            && enabled == Some(true) && backend_label != "Miner";
        let rate = if live_ready {
            observed_rate(&property(&fields, "cpu_hashrate_hs")?)
        } else { None };
        let zero_hashes = live_ready
            && !(rate.is_some_and(|v| v > 0.0))
            && equals_text(&property(&fields, "cpu_hashes_tried")?, "0");
        let activity = if enabled == Some(false) {
            "Disabled"
        } else if !live_ready {
            "Not reported"
        } else {
            cpu_activity(true, true, rate.unwrap_or(f64::NAN), zero_hashes)
        };
        text.push_str(&format!(" | {backend_label}: {activity}"));
        if live_ready {
            for (field, label) in [
                ("cpu_hashes_tried", "Hashes"),
                ("cpu_blocks_submitted", "Submitted blocks"),
                ("cpu_blocks_confirmed_blue", "Confirmed blue blocks"),
            ] {
                if decimal_property(&fields, field)? {
                    text.push_str(&format!(
                        " | {label}: {}",
                        concatenated_text(&property(&fields, field)?)?
                    ));
                }
            }
            if let Some(rate) = rate {
                let fixed = String::from(Number::from(rate).to_fixed(2)?);
                text.push_str(&format!(" | {fixed} H/s"));
            }
        }
    }
    if fresh
        && js_boolean(&property(&fields, "observation_error")?)
        && !equals_text(&property(&fields, "observation_error")?, "none")
    {
        text.push_str(&format!(
            " | RPC error: {}",
            concatenated_text(&property(&fields, "observation_error")?)?
        ));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transitions_have_priority_over_running_and_error() {
        assert_eq!(process_state("starting", true, true), "Starting");
        assert_eq!(process_state("stopping", true, true), "Stopping");
        assert_eq!(process_state("", true, true), "Failed");
        assert_eq!(process_state("", false, true), "Running");
        assert_eq!(process_state("", false, false), "Stopped");
    }

    #[test]
    fn stopped_process_never_implies_network_connection() {
        for synced in [None, Some(false), Some(true)] {
            assert_eq!(network_state(false, synced), "Not connected");
        }
    }

    #[test]
    fn missing_sync_observation_is_not_a_positive_claim() {
        assert_eq!(network_state(true, None), "Synchronization not reported");
        assert_eq!(network_state(true, Some(false)), "Not synchronized");
        assert_eq!(network_state(true, Some(true)), "Synchronized");
    }

    #[test]
    fn running_process_is_not_semantically_ready_without_fresh_rpc_and_sync() {
        assert_eq!(
            semantic_readiness_state("node", true, "", false, false, None, None),
            "Awaiting telemetry"
        );
        assert_eq!(
            semantic_readiness_state("node", true, "", false, true, Some(false), None),
            "Degraded"
        );
        assert_eq!(
            semantic_readiness_state("node", true, "", false, true, Some(true), Some(false)),
            "Synchronizing"
        );
        assert_eq!(
            semantic_readiness_state("bridge", true, "", false, true, Some(true), Some(false)),
            "Waiting for node sync"
        );
        assert_eq!(
            semantic_readiness_state("node", true, "", false, true, Some(true), Some(true)),
            "Verified"
        );
    }

    #[test]
    fn transitions_and_failures_override_semantic_observation() {
        assert_eq!(
            semantic_readiness_state(
                "node",
                true,
                "starting",
                false,
                true,
                Some(true),
                Some(true)
            ),
            "Starting"
        );
        assert_eq!(
            semantic_readiness_state("bridge", true, "", true, true, Some(true), Some(true)),
            "Failed"
        );
        assert_eq!(
            semantic_readiness_state("node", false, "", false, true, Some(true), Some(true)),
            "Not ready"
        );
    }

    #[test]
    fn stale_and_disabled_cpu_states_override_old_hashrate() {
        assert_eq!(cpu_activity(false, true, 12.5, false), "Not reported");
        assert_eq!(cpu_activity(true, false, 12.5, false), "Disabled");
    }

    #[test]
    fn hashing_requires_positive_finite_observed_rate() {
        assert_eq!(cpu_activity(true, true, 0.01, true), "Hashing");
        for rate in [0.0, -0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(cpu_activity(true, true, rate, true), "Waiting for work");
            assert_eq!(
                cpu_activity(true, true, rate, false),
                "No recent hashing reported"
            );
        }
    }

    #[test]
    fn backend_label_needs_explicit_fresh_identity() {
        assert_eq!(observed_backend(true, Some("cpu")), "CPU");
        assert_eq!(observed_backend(true, Some("cuda")), "GPU (CUDA)");
        assert_eq!(observed_backend(true, None), "Miner");
        assert_eq!(observed_backend(true, Some("unknown")), "Miner");
        assert_eq!(observed_backend(false, Some("cuda")), "Miner");
    }
}
