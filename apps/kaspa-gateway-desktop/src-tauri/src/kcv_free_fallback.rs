//! Free public, strictly read-only fallbacks for covenant lookup.
//! KaspaCom actions do not equal Kascov events. Never claim complete lineage.
//! Kaspa REST checks one explicitly known txid; not a consensus proof.
use serde_json::{Value, json};
use std::time::Duration;

const INDEXER: &str = "https://indexer.kaspa.com";
const REST: &str = "https://api.kaspa.org";
const MAX_BYTES: usize = 600_000;
fn hex64(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
}
fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(9))
        .user_agent("KaspaGateway/1.0 read-only public fallback")
        .build()
        .map_err(|_| "KCV_FALLBACK_HTTP_CLIENT_ERROR".into())
}
async fn fetch(
    client: &reqwest::Client,
    url: String,
) -> Result<Option<(Value, Option<u64>)>, String> {
    // Call sites provide only fixed hosts and validated lowercase 64-hex IDs.
    if !(url.starts_with(&format!("{INDEXER}/covenants/by-id/"))
        || url.starts_with(&format!("{REST}/transactions/")))
    {
        return Err("KCV_FALLBACK_ENDPOINT_NOT_ALLOWED".into());
    }
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|_| "KCV_FALLBACK_SOURCE_UNAVAILABLE".to_owned())?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err("KCV_FALLBACK_RATE_LIMITED".into());
    }
    if response.status() != reqwest::StatusCode::OK {
        return Err("KCV_FALLBACK_SOURCE_HTTP_ERROR".into());
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !content_type.starts_with("application/json") {
        return Err("KCV_FALLBACK_NON_JSON_RESPONSE".into());
    }
    let total = response
        .headers()
        .get("X-Total-Count")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok());
    if response
        .content_length()
        .is_some_and(|x| x > MAX_BYTES as u64)
    {
        return Err("KCV_FALLBACK_TOO_LARGE".into());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "KCV_FALLBACK_RESPONSE_READ_ERROR".to_owned())?
    {
        if chunk.len() > MAX_BYTES.saturating_sub(body.len()) {
            return Err("KCV_FALLBACK_TOO_LARGE".into());
        }
        body.extend_from_slice(&chunk);
    }
    let value =
        serde_json::from_slice(&body).map_err(|_| "KCV_FALLBACK_INVALID_JSON".to_owned())?;
    Ok(Some((value, total)))
}
pub(super) enum Lookup {
    Found(Value),
    NotFound,
}
fn validate_kaspacom_summary(id: &str, value: &Value) -> Result<(Value, Vec<Value>, u64), String> {
    let cov = value
        .get("covenant")
        .ok_or("KCV_FALLBACK_COVENANT_MISSING")?;
    if cov
        .get("covenantIdHex")
        .and_then(Value::as_str)
        .is_none_or(|given| !given.eq_ignore_ascii_case(id))
        || cov.get("canonicalCovenantIdKnown").and_then(Value::as_bool) != Some(true)
    {
        return Err("KCV_FALLBACK_CANONICAL_ID_MISMATCH".into());
    }
    let actions_total = value
        .get("actionsTotal")
        .and_then(Value::as_u64)
        .ok_or("KCV_FALLBACK_ACTIONS_TOTAL_MISSING")?;
    let actions = value
        .get("actions")
        .and_then(Value::as_array)
        .ok_or("KCV_FALLBACK_ACTIONS_PAGE_MISSING")?;
    if actions.len() > 50 || actions.len() as u64 > actions_total {
        return Err("KCV_FALLBACK_ACTIONS_PAGE_INVALID".into());
    }
    for row in actions {
        if row
            .get("covenantIdHex")
            .and_then(Value::as_str)
            .is_none_or(|v| !v.eq_ignore_ascii_case(id))
            || row
                .get("txidHex")
                .and_then(Value::as_str)
                .is_none_or(|v| !hex64(v))
        {
            return Err("KCV_FALLBACK_ACTION_ID_MISMATCH".into());
        }
    }
    Ok((cov.clone(), actions.clone(), actions_total))
}
fn check_page_params(category: &str, offset: u64, total: u64) -> Result<(), String> {
    if !matches!(category, "actions" | "utxos")
        || offset == 0
        || offset % 50 != 0
        || offset >= total
        || offset > 50_000
        || total > 2_000_000
    {
        return Err("KCV_FALLBACK_PAGE_INVALID_BOUNDS".into());
    }
    Ok(())
}
fn parse_kaspacom_actions(id: &str, records: &Value, total: u64) -> Result<Vec<Value>, String> {
    let actions = records.as_array().ok_or("KCV_FALLBACK_ACTIONS_NOT_ARRAY")?;
    if actions.is_empty() || actions.len() > 50 || actions.len() as u64 > total {
        return Err("KCV_FALLBACK_ACTIONS_PAGE_INVALID".into());
    }
    let mut out = Vec::with_capacity(actions.len());
    for row in actions {
        if row
            .get("covenantIdHex")
            .and_then(Value::as_str)
            .is_none_or(|s| !s.eq_ignore_ascii_case(id))
            || row
                .get("txidHex")
                .and_then(Value::as_str)
                .is_none_or(|s| !hex64(s))
        {
            return Err("KCV_FALLBACK_ACTION_ID_MISMATCH".into());
        }
        out.push(json!({
            "txid":row.get("txidHex"),
            "kind":row.get("action"),
            "block_time_ms":row.get("blockTimeMs"),
            "covenant_id":id,
            "source":"KaspaCom_action_not_Kascov_event"
        }));
    }
    Ok(out)
}
fn parse_kaspacom_utxos(id: &str, records: &Value, total: u64) -> Result<Vec<Value>, String> {
    let array = records.as_array().ok_or("KCV_FALLBACK_UTXOS_NOT_ARRAY")?;
    if array.len() > 50 || array.len() as u64 > total {
        return Err("KCV_FALLBACK_UTXO_PAGE_INVALID".into());
    }
    let mut out = Vec::with_capacity(array.len());
    let mut keys = std::collections::HashSet::new();
    for item in array {
        let given = item
            .get("covenantIdHex")
            .and_then(Value::as_str)
            .ok_or("KCV_FALLBACK_UTXO_ID_MISSING")?;
        if !given.eq_ignore_ascii_case(id) {
            return Err("KCV_FALLBACK_UTXO_ID_MISMATCH".into());
        }
        let txid = item
            .get("txidHex")
            .and_then(Value::as_str)
            .filter(|v| hex64(v))
            .ok_or("KCV_FALLBACK_UTXO_TXID_INVALID")?;
        let vout = item
            .get("vout")
            .and_then(Value::as_u64)
            .filter(|v| *v <= u32::MAX as u64)
            .ok_or("KCV_FALLBACK_UTXO_INDEX_INVALID")?;
        let value = item
            .get("amountSompi")
            .and_then(Value::as_u64)
            .ok_or("KCV_FALLBACK_UTXO_AMOUNT_INVALID")?;
        let key = format!("{}:{vout}", txid.to_ascii_lowercase());
        if !keys.insert(key.clone()) {
            return Err("KCV_FALLBACK_UTXO_DUPLICATE".into());
        }
        if item.get("status").and_then(Value::as_str) != Some("active")
            || item.get("spentByTxidHex").is_some_and(|x| !x.is_null())
        {
            return Err("KCV_FALLBACK_NOT_ACTIVE_UTXO".into());
        }
        out.push(json!({
            "outpoint":key,"value":value,"live":true,
            "address":item.get("address"),"covenant_id":id,
            "source":"KaspaCom_active_utxo_not_consensus_verified",
        }));
    }
    Ok(out)
}
/// Fetch exactly one page after the preview. Changing source totals fence stale
/// results; UI additionally checks the selected ID and page offset before merging.
pub(super) async fn page(
    id: &str,
    category: &str,
    offset: u64,
    expected_total: u64,
) -> Result<Value, String> {
    if !hex64(id) {
        return Err("KCV_FALLBACK_PAGE_BAD_ID".into());
    }
    check_page_params(category, offset, expected_total)?;
    let c = client()?;
    let url = if category == "actions" {
        format!("{INDEXER}/covenants/by-id/{id}/actions?limit=50&offset={offset}&sort=asc")
    } else {
        format!("{INDEXER}/covenants/by-id/{id}/utxos?limit=50&offset={offset}")
    };
    let Some((records, Some(total))) = fetch(&c, url).await? else {
        return Err("KCV_FALLBACK_PAGE_UNAVAILABLE_OR_TOTAL_MISSING".into());
    };
    if total != expected_total {
        return Err("KCV_FALLBACK_SOURCE_TOTAL_CHANGED_RESTART_LOOKUP".into());
    }
    let entries = if category == "actions" {
        parse_kaspacom_actions(id, &records, total)?
    } else {
        parse_kaspacom_utxos(id, &records, total)?
    };
    if entries.is_empty() || entries.len() as u64 > total - offset {
        return Err("KCV_FALLBACK_PAGE_COUNT_INCONSISTENT".into());
    }
    let next = offset.saturating_add(entries.len() as u64);
    if next < total && entries.len() != 50 {
        return Err("KCV_FALLBACK_PAGE_SHORT_WITH_MORE_REMAINING".into());
    }
    Ok(json!({
        "covenant_id":id,
        "provider_id":"KaspaCom",
        "category":category,
        "offset":offset,
        "total":total,
        "entries":entries,
        "next_offset":if next < total {Some(next)} else {None},
        "historical_lineage_verified":false,
        "coverage":"INDEXED_ACTIONS_OR_ACTIVE_OUTPUTS_ONLY_NOT_FULL_HISTORY",
    }))
}

pub(super) async fn check_known_transaction(txid: &str) -> Result<Option<Value>, String> {
    if !hex64(txid) {
        return Err("KCV_FALLBACK_TXID_INVALID".into());
    }
    let c = client()?;
    let Some((record, _)) = fetch(
        &c,
        format!("{REST}/transactions/{}", txid.to_ascii_lowercase()),
    )
    .await?
    else {
        return Ok(None);
    };
    if record
        .get("transaction_id")
        .and_then(Value::as_str)
        .is_none_or(|v| !v.eq_ignore_ascii_case(txid))
    {
        return Err("KCV_FALLBACK_REST_TXID_MISMATCH".into());
    }
    Ok(Some(record))
}
pub(super) async fn lookup(id: &str) -> Result<Lookup, String> {
    if !hex64(id) {
        return Err("KCV_FALLBACK_ID_INVALID".into());
    }
    let c = client()?;
    let Some((detail, _)) = fetch(
        &c,
        format!("{INDEXER}/covenants/by-id/{id}?limit=50&offset=0&sort=asc"),
    )
    .await?
    else {
        return Ok(Lookup::NotFound);
    };
    let (covenant, actions, actions_total) = validate_kaspacom_summary(id, &detail)?;
    let Some((utxo_list, Some(utxos_total))) = fetch(
        &c,
        format!("{INDEXER}/covenants/by-id/{id}/utxos?limit=50&offset=0"),
    )
    .await?
    else {
        return Err("KCV_FALLBACK_UTXOS_PAGE_UNAVAILABLE".into());
    };
    let utxos = parse_kaspacom_utxos(id, &utxo_list, utxos_total)?;
    let events = actions
        .iter()
        .map(|a| {
            json!({
                "txid":a.get("txidHex"),"kind":a.get("action"),"block_time_ms":a.get("blockTimeMs"),
                "covenant_id":id,"source":"KaspaCom_action_not_Kascov_event",
            })
        })
        .collect::<Vec<_>>();
    // Cross-check a known action with the independent free Kaspa REST service.
    // Errors never silently promote coverage or hide the supported indexer data.
    let rest_check = match actions
        .first()
        .and_then(|a| a.get("txidHex"))
        .and_then(Value::as_str)
    {
        Some(tx) if hex64(tx) => match check_known_transaction(tx).await {
            Ok(Some(v)) => json!({"source":REST,"txid":tx,
                "txid_matches":true,"is_accepted":v.get("is_accepted"),
                "coverage":"ONE_KNOWN_TRANSACTION_NOT_FULL_COVENANT_VERIFICATION"}),
            Ok(None) => json!({"source":REST,"status":"NOT_FOUND"}),
            Err(_) => json!({"source":REST,"status":"NOT_AVAILABLE"}),
        },
        _ => json!({"source":REST,"status":"NO_KNOWN_TXID"}),
    };
    let payload = json!({
        "covenant_id":id,
        "status":"KASPACOM_PARTIAL_ACTIONS_AND_ACTIVE_UTXOS",
        "lineage_complete":false,
        "name":covenant.get("classificationKind").and_then(Value::as_str),
        "genesis_txid":covenant.get("genesisTxidHex"),
        "address":covenant.get("address"),
        "events":events,
        "event_count":actions_total,
        "actions_total":actions_total,
        "events_truncated":actions_total>actions.len() as u64,
        "utxos":utxos,
        "utxo_count":utxos_total,
        "live_utxos":utxos_total,
        "utxos_truncated":utxos_total>utxos.len() as u64,
        "provider_id":"KaspaCom",
        "provider_completeness":"PARTIAL_NOT_HISTORICAL_LINEAGE",
        "rest_cross_check":rest_check,
    });
    Ok(Lookup::Found(payload))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_mismatch_and_malformed_utxos() {
        let id = "a".repeat(64);
        let bad = json!({"covenant":{"covenantIdHex":"b".repeat(64),
        "canonicalCovenantIdKnown":true},"actionsTotal":0,"actions":[]});
        assert!(validate_kaspacom_summary(&id, &bad).is_err());
        let bad_out = json!([{"covenantIdHex":id,"txidHex":"b".repeat(64),
            "vout":0,"amountSompi":10,"status":"spent"}]);
        assert!(parse_kaspacom_utxos(&id, &bad_out, 1).is_err());
    }
    #[test]
    fn pagination_rejects_invalid_categories_offsets_and_totals() {
        assert!(check_page_params("actions", 50, 51).is_ok());
        assert!(check_page_params("utxos", 1500, 1573).is_ok());
        for (cat, offset, total) in [
            ("bad", 50, 100),
            ("actions", 0, 100),
            ("utxos", 51, 150),
            ("actions", 150, 150),
            ("actions", 50_050, 60_000),
            ("actions", 50, 2_000_001),
        ] {
            assert!(check_page_params(cat, offset, total).is_err());
        }
        let id = "a".repeat(64);
        let rows = json!([{"covenantIdHex":id,"txidHex":"b".repeat(64),"action":"transfer"}]);
        assert_eq!(parse_kaspacom_actions(&id, &rows, 1).unwrap().len(), 1);
        assert!(parse_kaspacom_actions(&"c".repeat(64), &rows, 1).is_err());
    }
    #[test]
    fn parses_one_true_active_utxo_without_completeness_promotion() {
        let id = "a".repeat(64);
        let raw = json!([{"covenantIdHex":id,"txidHex":"b".repeat(64),"vout":0,
            "amountSompi":50000000,"status":"active","spentByTxidHex":null}]);
        let rows = parse_kaspacom_utxos(&id, &raw, 1).unwrap();
        assert_eq!(rows[0]["value"], 50_000_000);
        assert_eq!(rows[0]["live"], true);
    }
}
