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
    fn refuses_oversized_and_malformed_payload() {
        let id = "a".repeat(64);
        assert!(checked_provider_document(&id, &vec![b'x'; MAX_RESPONSE_BYTES + 1]).is_err());
        assert!(checked_provider_document(&id, b"{").is_err());
    }
}
