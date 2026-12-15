//! Bound export-related IPC *after* Tauri/Wry parses JSON, but BEFORE
//! Rust's typed ExportParityRequest deserialization and report generation.
//! This is defense-in-depth, NOT a raw IPC transport preparse size limit.
use serde_json::Value;

const MAX_IPC_TEXT_BYTES: usize = 34 * 1024 * 1024;
const MAX_IPC_JSON_ELEMENTS: usize = 4_000_000;
const MAX_IPC_ARRAY_CHILDREN: usize = 100_000;
const MAX_IPC_DEPTH: u8 = 12;
const MAX_SINGLE_TEXT_BYTES: usize = 16_384;

pub(crate) fn check_export_json(value: &Value) -> Result<(), &'static str> {
    let mut pending = vec![(value, 0_u8)];
    let mut nodes = 0_usize;
    let mut text_bytes = 0_usize;
    while let Some((node, depth)) = pending.pop() {
        nodes = nodes.saturating_add(1);
        if nodes > MAX_IPC_JSON_ELEMENTS {
            return Err("EXPORT_IPC_STRUCTURAL_BUDGET_EXCEEDED");
        }
        if depth > MAX_IPC_DEPTH {
            return Err("EXPORT_IPC_DEPTH_BUDGET_EXCEEDED");
        }
        match node {
            Value::String(s) => {
                if s.len() > MAX_SINGLE_TEXT_BYTES {
                    return Err("EXPORT_IPC_STRING_BUDGET_EXCEEDED");
                }
                text_bytes = text_bytes.saturating_add(s.len());
            }
            Value::Array(children) => {
                if children.len() > MAX_IPC_ARRAY_CHILDREN {
                    return Err("EXPORT_IPC_ARRAY_BUDGET_EXCEEDED");
                }
                for child in children {
                    pending.push((child, depth.saturating_add(1)));
                }
            }
            Value::Object(items) => {
                for (key, child) in items {
                    text_bytes = text_bytes.saturating_add(key.len());
                    pending.push((child, depth.saturating_add(1)));
                }
            }
            Value::Number(_) => {
                text_bytes = text_bytes.saturating_add(24);
            }
            Value::Null | Value::Bool(_) => {
                text_bytes = text_bytes.saturating_add(5);
            }
        }
        if text_bytes > MAX_IPC_TEXT_BYTES {
            return Err("EXPORT_IPC_TEXT_BUDGET_EXCEEDED");
        }
    }
    Ok(())
}

pub(crate) fn check_export_invoke_body(body: &tauri::ipc::InvokeBody) -> Result<(), &'static str> {
    match body {
        tauri::ipc::InvokeBody::Json(value) => check_export_json(value),
        tauri::ipc::InvokeBody::Raw(_) => Err("EXPORT_IPC_JSON_REQUIRED"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normal_structured_export_request_passes() {
        let request = json!({"request":{"reportType":"ExplorerTransactions",
            "format":"csv","outputPath":"C:\\isolated\\exports\\a.csv",
            "timeRange":"all","limit":100000,
            "clientTable":{"title":"Explorer","subtitle":"",
                "headers":["Transaction ID","Value"],
                "rows":[["x","1"],["y","2"]]}}});
        assert!(check_export_json(&request).is_ok());
    }

    #[test]
    fn oversize_single_cell_is_denied_before_typed_request_decode() {
        let request = json!({"request":{"clientTable":{"rows":[
            ["X".repeat(MAX_SINGLE_TEXT_BYTES+1)]]}}});
        assert_eq!(
            check_export_json(&request),
            Err("EXPORT_IPC_STRING_BUDGET_EXCEEDED")
        );
    }

    #[test]
    fn many_small_cells_cannot_bypass_total_text_bytes() {
        let cell = "x".repeat(8_192);
        let array = vec![Value::String(cell); MAX_IPC_TEXT_BYTES / 8_192 + 1];
        assert_eq!(
            check_export_json(&Value::Array(array)),
            Err("EXPORT_IPC_TEXT_BUDGET_EXCEEDED")
        );
    }

    #[test]
    fn deep_structure_is_denied_without_recursive_stack() {
        let mut nested = Value::Null;
        for _ in 0..16 {
            nested = Value::Array(vec![nested]);
        }
        assert_eq!(
            check_export_json(&nested),
            Err("EXPORT_IPC_DEPTH_BUDGET_EXCEEDED")
        );
    }
}
