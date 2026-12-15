//! KCV export: bounded and explicit, covering only the currently loaded result.
//! Never fetches network data or silently claims full history or consensus proof.
use js_sys::{Array, Date, JSON};
use std::cell::RefCell;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::spawn_local;

use super::{bind_click, display, element, get, put, read_value};

const HEADERS: [&str; 7] = [
    "Section", "Row", "Identifier", "Status / Action",
    "Value (sompi)", "Time (UTC)", "Full source record (JSON)",
];
const MAX_ROWS: usize = 10_000;
const MAX_CELL_CHARS: usize = 8_192;
const MAX_REPORT_CHARS: usize = 12_000_000;
const DISCLAIMER: &str =
    "Loaded source response only. Not complete lineage or independent consensus proof. \
    A saved archive is not live; public indexer data may be partial.";

thread_local! {
    static LAST_RESULT: RefCell<Option<(String, JsValue)>> = const { RefCell::new(None) };
}

fn text(value: &JsValue) -> String {
    if let Some(v) = value.as_string() { return v; }
    if value.is_undefined() || value.is_null() { return String::new(); }
    JSON::stringify(value).ok().and_then(|s| s.as_string()).unwrap_or_default()
}

fn prop_text(value: &JsValue, field: &str) -> String {
    text(&get(value, field))
}

fn first(value: &JsValue, names: &[&str]) -> String {
    names.iter().map(|f| prop_text(value, f))
        .find(|v| !v.is_empty()).unwrap_or_default()
}

fn has_items(value: &JsValue) -> bool {
    !value.is_null() && !value.is_undefined()
}

fn allowed_status(value: &str) -> bool {
    matches!(value,
        "FOUND_LOCAL_ARCHIVE" | "FOUND_EXTERNAL_INDEX_DATA" |
        "FOUND_PARTIAL_FALLBACK" | "FOUND_SOURCE_DATA" |
        "PARTIAL_SOURCE_DATA")
}

fn bounded_cell(value: &str) -> Result<String, JsValue> {
    if value.chars().count() > MAX_CELL_CHARS {
        return Err(JsValue::from_str("KCV_EXPORT_CELL_TOO_LARGE: narrow the loaded result."));
    }
    Ok(value.replace('\0', ""))
}

fn push_row(
    rows: &Array, total_chars: &mut usize,
    section: &str, index: &str, id: &str,
    status: &str, amount: &str, time: &str, raw: &str
) -> Result<(), JsValue> {
    if rows.length() as usize >= MAX_ROWS {
        return Err(JsValue::from_str("KCV_EXPORT_BOUNDED_ROWS_EXCEEDED: narrow the loaded result."));
    }
    let values = [section,index,id,status,amount,time,raw];
    let item = Array::new();
    for value in values {
        let value = bounded_cell(value)?;
        *total_chars = total_chars.saturating_add(value.chars().count());
        if *total_chars > MAX_REPORT_CHARS {
            return Err(JsValue::from_str("KCV_EXPORT_TOTAL_SIZE_EXCEEDED: use smaller result."));
        }
        item.push(&JsValue::from_str(&value));
    }
    rows.push(item.as_ref());
    Ok(())
}

fn utc_time(value: &JsValue) -> String {
    let n = value.as_f64().or_else(|| value.as_string().and_then(|v| v.parse::<f64>().ok()));
    let Some(n) = n.filter(|n| n.is_finite() && *n > 0.0) else {
        return String::new();
    };
    let ms = if n > 10_000_000_000.0 {n} else {n*1000.0};
    let date=Date::new(&JsValue::from_f64(ms));
    if date.get_time().is_nan() {return String::new();}
    date.to_iso_string().as_string().unwrap_or_default()
}

fn source_json(value: &JsValue) -> String {
    JSON::stringify(value).ok().and_then(|value| value.as_string()).unwrap_or_default()
}

fn append_records(
    rows: &Array, chars: &mut usize, payload: &JsValue,
    section: &str, field: &str,
) -> Result<u32, JsValue> {
    let records=get(payload, field);
    if !Array::is_array(&records) {return Ok(0);}
    let items=Array::from(&records);
    for (idx,item) in items.iter().enumerate() {
        let id = first(&item, &[
            "outpoint","txidHex","txid","transaction_id","transactionId","id"
        ]);
        let id = if section == "Outputs" && id.len() == 64 {
            let vout=first(&item,&["vout","index","output_index"]);
            if vout.is_empty(){id}else{format!("{id}:{vout}")}
        } else {id};
        let status=first(&item,&["status","action","kind","direction","tx_type","type"]);
        let status=if status.is_empty() {
            match get(&item,"live").as_bool() {
                Some(true)=>"active".to_string(),
                Some(false)=>"spent".to_string(),
                None=>String::new(),
            }
        } else {status};
        let amount=first(&item,&["valueSompi","amountSompi","amount_sompi","value"]);
        let time=utc_time(&get(&item,"blockTimeMs"));
        let time=if time.is_empty(){utc_time(&get(&item,"timestamp_ms"))}else{time};
        let raw=source_json(&item);
        push_row(rows,chars,section,&(idx+1).to_string(),&id,&status,&amount,&time,&raw)?;
    }
    Ok(items.length())
}

fn create_table(result: &JsValue) -> Result<JsValue, JsValue> {
    let status=prop_text(result,"status");
    if !allowed_status(&status) {
        return Err(JsValue::from_str("KCV_EXPORT_NO_LOADED_RESULT"));
    }
    let kind=prop_text(result,"kind");
    if !matches!(kind.as_str(),"covenant"|"transaction"|"address") {
        return Err(JsValue::from_str("KCV_EXPORT_UNSUPPORTED_RESULT_KIND"));
    }
    let query=prop_text(result,"query");
    if query.is_empty() || query.len()>256 {
        return Err(JsValue::from_str("KCV_EXPORT_INVALID_QUERY"));
    }
    let payload=get(result,"payload");
    if !has_items(&payload) || Array::is_array(&payload) {
        return Err(JsValue::from_str("KCV_EXPORT_PAYLOAD_MISSING"));
    }
    let source=prop_text(result,"source");
    let coverage=prop_text(result,"coverage");
    let verification=prop_text(result,"verification_status");
    let rows=Array::new();
    let mut total_chars=0usize;
    for (name,value) in [
        ("Warning", DISCLAIMER),
        ("Result kind",&kind),
        ("Query",&query),
        ("Source",&source),
        ("Response status",&status),
        ("Coverage",&coverage),
        ("Verification",&verification),
    ] {
        push_row(&rows,&mut total_chars,"Evidence",name,"",value,"","","")?;
    }
    for key in [
        "lineage_complete","events_truncated","utxos_truncated",
        "event_count","actions_total","utxo_count","snapshot_last_activity_daa",
        "provider_completeness","historical_lineage_verified"
    ] {
        let value=get(&payload,key);
        if has_items(&value) {
            push_row(&rows,&mut total_chars,"Source metadata",key,"",&text(&value),"","","")?;
        }
    }
    // Raw material from the currently loaded response only; never ask for other pages.
    let mut events=0u32;
    let mut outputs=0u32;
    events+=append_records(&rows,&mut total_chars,&payload,"Events","events")?;
    events+=append_records(&rows,&mut total_chars,&payload,"Transactions","transactions")?;
    outputs+=append_records(&rows,&mut total_chars,&payload,"Outputs","utxos")?;
    outputs+=append_records(&rows,&mut total_chars,&payload,"Outputs","outputs")?;
    if events==0 && outputs==0 {
        // A single transaction detail can have no array; preserve the source payload.
        push_row(&rows,&mut total_chars,"Source record","1",&query,&kind,"","",
                 &source_json(&payload))?;
    }
    // The source may report more records than the loaded arrays. Never silently promote coverage.
    push_row(&rows,&mut total_chars,"Loaded rows","Events/transactions","",
        &events.to_string(),"","","")?;
    push_row(&rows,&mut total_chars,"Loaded rows","Outputs","",
        &outputs.to_string(),"","","")?;

    let head=Array::new();
    for field in HEADERS {head.push(&JsValue::from_str(field));}
    let table=js_sys::Object::new();
    let obj:&JsValue=table.as_ref();
    put(obj,"title",&JsValue::from_str("Kaspa Gateway | Contracts Explorer"));
    put(obj,"subtitle",&JsValue::from_str(&format!(
        "{kind} | {query} | {status} | Loaded events: {events}; loaded outputs: {outputs}. {DISCLAIMER}"
    )));
    put(obj,"headers",head.as_ref());
    put(obj,"rows",rows.as_ref());
    Ok(table.into())
}

#[wasm_bindgen(js_name = kcvBuildLoadedExportTableV1)]
pub fn build_loaded_export_table(result: JsValue) -> Result<JsValue, JsValue> {
    create_table(&result)
}

pub(super) fn reset() {
    LAST_RESULT.with(|state| *state.borrow_mut()=None);
    put(&element("kcvExportActions"),"hidden",&JsValue::TRUE);
    for id in ["kcvExportCsv","kcvExportHtml","kcvExportPdf"] {
        put(&element(id),"disabled",&JsValue::TRUE);
    }
    display("kcvExportStatus","");
}

pub(super) fn accept(result: &JsValue) {
    reset();
    if !allowed_status(&prop_text(result,"status")) {return;}
    if create_table(result).is_err() {return;}
    let query=prop_text(result,"query");
    LAST_RESULT.with(|state| *state.borrow_mut()=Some((query,result.clone())));
    put(&element("kcvExportActions"),"hidden",&JsValue::FALSE);
    for id in ["kcvExportCsv","kcvExportHtml","kcvExportPdf"] {
        put(&element(id),"disabled",&JsValue::FALSE);
    }
}

fn export_current(format: &'static str) {
    let current=LAST_RESULT.with(|s| s.borrow().clone());
    let Some((expected_query,result))=current else {return;};
    if read_value("kcvLookupValue").trim()!=expected_query {
        display("kcvExportStatus","Search changed. Run the lookup before exporting.");
        reset();
        return;
    }
    let table=match create_table(&result) {
        Ok(table)=>table,
        Err(_)=>{
            display("kcvExportStatus","Loaded result cannot be exported safely.");
            return;
        }
    };
    display("kcvExportStatus","Choose a file inside Kaspa Gateway exports.");
    spawn_local(async move {
        match crate::explorer_export::save_kcv_client_table(format,table,&expected_query).await {
            Ok(Some(_))=>display("kcvExportStatus","Saved. CSV/HTML contain full loaded records; PDF is a compact report."),
            Ok(None)=>display("kcvExportStatus","Export cancelled; no file written."),
            Err(_)=>display("kcvExportStatus","Export failed. No source data were changed. Check file path and size."),
        }
    });
}
fn export_csv(){export_current("csv");}
fn export_html(){export_current("html");}
fn export_pdf(){export_current("pdf");}

pub(super) fn bind() {
    bind_click("kcvExportCsv",export_csv);
    bind_click("kcvExportHtml",export_html);
    bind_click("kcvExportPdf",export_pdf);
    reset();
}

#[cfg(test)]
mod tests {
    use super::{allowed_status,MAX_ROWS,MAX_CELL_CHARS,MAX_REPORT_CHARS,HEADERS};
    #[test]
    fn loaded_only_status_contract() {
        assert!(allowed_status("FOUND_LOCAL_ARCHIVE"));
        assert!(allowed_status("FOUND_PARTIAL_FALLBACK"));
        assert!(!allowed_status("EXTERNAL_INDEX_NO_RECORD"));
        assert!(!allowed_status("COVENANT_INDEX_NOT_CONFIGURED"));
    }
    #[test]
    fn bounded_and_labeled_export_contract() {
        assert_eq!(HEADERS.len(),7);
        assert_eq!(MAX_ROWS,10_000);
        assert_eq!(MAX_CELL_CHARS,8_192);
        assert_eq!(MAX_REPORT_CHARS,12_000_000);
    }
}
