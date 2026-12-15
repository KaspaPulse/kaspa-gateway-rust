//! Read-only validation of the native startup preference snapshot.
//! No service, registry, or startup changes are authorized here.
use js_sys::{Array, Reflect};
use std::collections::HashSet;
use wasm_bindgen::{JsCast, prelude::*};

const KEYS: [&str; 7] = [
    "gui",
    "node:mainnet",
    "node:testnet10",
    "node:testnet13",
    "bridge:mainnet",
    "bridge:testnet10",
    "bridge:testnet13",
];

fn property(v: &JsValue, key: &str) -> JsValue {
    Reflect::get(v, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}

fn valid_choice(key: &str, enabled: bool, available: bool, reason: &str) -> bool {
    if !KEYS.contains(&key) {
        return false;
    }
    // Testnet13 is deliberately held by rc21_startup_actual::slot_for.
    if matches!(key, "node:testnet13" | "bridge:testnet13") {
        return !enabled && !available && reason == "unavailable";
    }
    match reason {
        "enabled" => enabled && available,
        "disabled" => !enabled && available,
        // An enabled operator consent may still be revocable when its
        // binding/detail is held; preserve this native distinction.
        "unavailable" => !available || enabled,
        _ => false,
    }
}

fn snapshot(v: &JsValue) -> Option<()> {
    if property(v, "production_activation_available").as_bool() != Some(false) {
        return None;
    }
    let choices = property(v, "choices");
    if !Array::is_array(&choices) {
        return None;
    }
    let choices: Array = choices.unchecked_into();
    if choices.length() != KEYS.len() as u32 {
        return None;
    }
    let mut seen = HashSet::new();
    for choice in choices.iter() {
        let key = property(&choice, "key").as_string()?;
        let enabled = property(&choice, "enabled").as_bool()?;
        let available = property(&choice, "available").as_bool()?;
        let reason = property(&choice, "reason").as_string()?;
        let detail = property(&choice, "held_reason");
        if !valid_choice(&key, enabled, available, &reason)
            || !seen.insert(key)
            || (!detail.is_null() && !detail.is_undefined() && detail.as_string().is_none())
        {
            return None;
        }
    }
    Some(())
}

#[wasm_bindgen(js_name = startupSnapshotValid)]
pub fn validate_snapshot(v: &JsValue) -> bool {
    snapshot(v).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_evidence_preserves_qualified_consents_and_held_testnet13() {
        assert!(valid_choice("gui", true, true, "enabled"));
        assert!(valid_choice("node:mainnet", false, true, "disabled"));
        assert!(!valid_choice("node:mainnet", true, true, "disabled"));
        assert!(!valid_choice("node:mainnet", false, false, "disabled"));
        assert!(valid_choice("bridge:testnet10", true, true, "unavailable"));
        assert!(valid_choice("node:testnet13", false, false, "unavailable"));
        assert!(!valid_choice("node:testnet13", true, true, "enabled"));
        assert!(!valid_choice("bridge:testnet13", false, true, "disabled"));
        assert!(!valid_choice("node:testnet14", false, false, "unavailable"));
    }
}
