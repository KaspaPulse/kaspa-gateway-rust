//! Explicit, user-requested third-party covenant index lookup only.
//! The result is provider-supplied evidence, NEVER script/consensus verification.
use serde_json::Value;
use std::time::Duration;

const BASE: &str = "https://kascov.io";
const MAX_RESPONSE_BYTES: usize = 1_500_000;

pub(super) fn checked_provider_document(id: &str, bytes: &[u8]) -> Result<Value, String> {
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err("KCV_PUBLIC_INDEX_RESPONSE_TOO_LARGE".into());
    }
    let doc: Value =
        serde_json::from_slice(bytes).map_err(|_| "KCV_PUBLIC_INDEX_INVALID_JSON".to_owned())?;
    let actual = doc
        .get("covenant_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "KCV_PUBLIC_INDEX_MISSING_ID".to_owned())?;
    if !actual.eq_ignore_ascii_case(id) {
        return Err("KCV_PUBLIC_INDEX_ID_MISMATCH".into());
    }
    Ok(doc)
}

pub(super) enum ProviderLookup {
    Found(Value),
    NotFound,
}

pub(super) async fn lookup(id: &str) -> Result<ProviderLookup, String> {
    lookup_at(id, BASE).await
}

// Restrict alternate endpoints to tests: production always uses the fixed public HTTPS host.
#[cfg(test)]
pub(super) async fn lookup_test_endpoint(id: &str, base: &str) -> Result<ProviderLookup, String> {
    lookup_at(id, base).await
}

async fn lookup_at(id: &str, base: &str) -> Result<ProviderLookup, String> {
    // Caller validates a literal 64-byte hexadecimal identifier.
    // URL host and path format are fixed: no arbitrary redirects or user URLs.
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|_| "KCV_PUBLIC_INDEX_CLIENT_ERROR".to_owned())?;
    let url = format!("{base}/data/mainnet/c/{id}.json");
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|_| "KCV_PUBLIC_INDEX_SOURCE_UNAVAILABLE".to_owned())?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(ProviderLookup::NotFound);
    }
    if response.status() != reqwest::StatusCode::OK {
        return Err("KCV_PUBLIC_INDEX_HTTP_ERROR".into());
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if !content_type.starts_with("application/json") {
        return Err("KCV_PUBLIC_INDEX_CONTENT_TYPE_INVALID".into());
    }
    if response
        .content_length()
        .is_some_and(|size| size > MAX_RESPONSE_BYTES as u64)
    {
        return Err("KCV_PUBLIC_INDEX_RESPONSE_TOO_LARGE".into());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "KCV_PUBLIC_INDEX_SOURCE_UNAVAILABLE".to_owned())?
    {
        if chunk.len() > MAX_RESPONSE_BYTES.saturating_sub(body.len()) {
            return Err("KCV_PUBLIC_INDEX_RESPONSE_TOO_LARGE".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(ProviderLookup::Found(checked_provider_document(id, &body)?))
}

/// Explicit, read-only single page. Cursor and returned sequence are validated
/// against the selected covenant: no silent skip, duplicate or trust promotion.
pub(super) fn validate_event_page(
    id: &str,
    after: Option<u64>,
    bytes: &[u8],
) -> Result<Value, String> {
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err("KCV_EVENT_PAGE_TOO_LARGE".into());
    }
    let doc: Value =
        serde_json::from_slice(bytes).map_err(|_| "KCV_EVENT_PAGE_INVALID_JSON".to_owned())?;
    if doc
        .get("covenant_id")
        .and_then(Value::as_str)
        .is_none_or(|v| !v.eq_ignore_ascii_case(id))
        || doc.get("network").and_then(Value::as_str) != Some("mainnet")
    {
        return Err("KCV_EVENT_PAGE_SOURCE_ID_OR_NETWORK_MISMATCH".into());
    }
    let events = doc
        .get("events")
        .and_then(Value::as_array)
        .ok_or("KCV_EVENT_PAGE_MISSING_EVENTS")?;
    if events.is_empty() || events.len() > 50 {
        return Err("KCV_EVENT_PAGE_INVALID_COUNT".into());
    }
    for (i, event) in events.iter().enumerate() {
        let seq = event
            .get("seq")
            .and_then(Value::as_u64)
            .ok_or("KCV_EVENT_PAGE_SEQ_INVALID")?;
        let expected = after.map_or(i as u64, |v| v.saturating_add(i as u64).saturating_add(1));
        if seq != expected {
            return Err("KCV_EVENT_PAGE_SEQ_GAP_OR_DUPLICATE".into());
        }
        if event
            .get("txid")
            .and_then(Value::as_str)
            .is_none_or(|v| v.len() != 64 || !v.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("KCV_EVENT_PAGE_INVALID_TXID".into());
        }
    }
    let last_seq = events
        .last()
        .and_then(|e| e.get("seq"))
        .and_then(Value::as_u64)
        .unwrap();
    if let Some(cursor) = doc.get("next_after_seq").filter(|v| !v.is_null()) {
        if cursor.as_u64() != Some(last_seq) {
            return Err("KCV_EVENT_PAGE_CURSOR_MISMATCH".into());
        }
    }
    if doc
        .get("event_count")
        .and_then(Value::as_u64)
        .is_none_or(|n| n < last_seq + 1)
    {
        return Err("KCV_EVENT_PAGE_TOTAL_INVALID".into());
    }
    Ok(doc)
}

pub(super) async fn events_page(id: &str, after: Option<u64>) -> Result<Value, String> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(9))
        .build()
        .map_err(|_| "KCV_EVENT_PAGE_CLIENT_ERROR".to_owned())?;
    let url = match after {
        Some(after) => format!("{BASE}/data/mainnet/c/{id}/events?limit=50&after_seq={after}"),
        None => format!("{BASE}/data/mainnet/c/{id}/events?limit=50"),
    };
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|_| "KCV_EVENT_PAGE_SOURCE_UNAVAILABLE".to_owned())?;
    if response.status() != reqwest::StatusCode::OK {
        return Err("KCV_EVENT_PAGE_HTTP_ERROR".into());
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if !content_type.starts_with("application/json") {
        return Err("KCV_EVENT_PAGE_CONTENT_TYPE_INVALID".into());
    }
    if response
        .content_length()
        .is_some_and(|size| size > MAX_RESPONSE_BYTES as u64)
    {
        return Err("KCV_EVENT_PAGE_TOO_LARGE".into());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "KCV_EVENT_PAGE_SOURCE_UNAVAILABLE".to_owned())?
    {
        if chunk.len() > MAX_RESPONSE_BYTES.saturating_sub(body.len()) {
            return Err("KCV_EVENT_PAGE_TOO_LARGE".into());
        }
        body.extend_from_slice(&chunk);
    }
    validate_event_page(id, after, &body)
}

#[cfg(test)]
mod tests {
    use super::{MAX_RESPONSE_BYTES, checked_provider_document};
    #[test]
    fn rejects_provider_id_mismatch() {
        let id = "a".repeat(64);
        let wrong = format!(r#"{{"covenant_id":"{}"}}"#, "b".repeat(64));
        assert_eq!(
            checked_provider_document(&id, wrong.as_bytes()).unwrap_err(),
            "KCV_PUBLIC_INDEX_ID_MISMATCH"
        );
    }
    #[test]
    fn accepts_exact_id_but_does_not_verify_claims() {
        let id = "a".repeat(64);
        let body = format!(r#"{{"covenant_id":"{id}","lineage_complete":true}}"#);
        let doc = checked_provider_document(&id, body.as_bytes()).unwrap();
        assert_eq!(doc["lineage_complete"], true); // untrusted data only
    }
    #[test]
    fn event_page_fails_closed_on_gap_wrong_id_and_cursor() {
        use super::validate_event_page;
        let id = "a".repeat(64);
        let txid = "b".repeat(64);
        let page = serde_json::json!({
            "covenant_id":id,"network":"mainnet","event_count":100,
            "events":[{"seq":50,"txid":txid},{"seq":51,"txid":txid}],
            "next_after_seq":51
        });
        let body = serde_json::to_vec(&page).unwrap();
        assert!(validate_event_page(&id, Some(49), &body).is_ok());
        assert!(validate_event_page(&id, None, &body).is_err());
        assert!(validate_event_page(&id, Some(48), &body).is_err());
        assert!(validate_event_page(&"c".repeat(64), Some(49), &body).is_err());
        let mut bad = page;
        bad["next_after_seq"] = serde_json::json!(99);
        assert!(validate_event_page(&id, Some(49), &serde_json::to_vec(&bad).unwrap()).is_err());

        let first_page = serde_json::json!({
            "covenant_id":id,"network":"mainnet","event_count":2390,
            "events":[{"seq":0,"txid":txid},{"seq":1,"txid":txid}],
            "next_after_seq":1
        });
        assert!(validate_event_page(&id, None, &serde_json::to_vec(&first_page).unwrap()).is_ok());
        assert!(
            validate_event_page(&id, Some(0), &serde_json::to_vec(&first_page).unwrap()).is_err()
        );
    }

    #[test]
    fn refuses_oversized_and_malformed_payload() {
        let id = "a".repeat(64);
        assert!(checked_provider_document(&id, &vec![b'x'; MAX_RESPONSE_BYTES + 1]).is_err());
        assert!(checked_provider_document(&id, b"{").is_err());
    }
}
