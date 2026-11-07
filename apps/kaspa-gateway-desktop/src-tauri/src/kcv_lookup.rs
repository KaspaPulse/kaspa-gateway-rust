//! Read-only, on-demand KCV lookup using the existing configured KGW API client.
//! Discovery is not covenant verification. No scheduler, database writes or fetch loop.
use kaspa_gateway_api::{ApiClientConfig, KaspaApiClient};
use kaspa_gateway_config::load_default_config;
use kaspa_gateway_core::KaspaAddress;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[path = "kcv_public_indexer.rs"]
mod public_indexer;

#[derive(Debug, Deserialize)]
pub struct KcvLookupRequestV1 {
    pub kind: String,
    pub value: String,
    pub limit: Option<u32>,
    #[serde(default)]
    pub use_public_indexer: bool,
}

#[derive(Debug, Serialize)]
pub struct KcvLookupResponseV1 {
    pub kind: String,
    pub query: String,
    pub status: String,
    pub verification_status: String,
    pub coverage: String,
    pub source: String,
    pub payload: Value,
}

fn valid_hex_64(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|ch| ch.is_ascii_hexdigit())
}

fn capped_payload(value: Value) -> Result<Value, String> {
    if serde_json::to_vec(&value).map_err(|e| e.to_string())?.len() > 1_500_000 {
        return Err(
            "KCV_API_PAYLOAD_TOO_LARGE: refine the query; no data was truncated silently".into(),
        );
    }
    Ok(value)
}

#[tauri::command]
pub async fn kgw_kcv_lookup_v1(request: KcvLookupRequestV1) -> Result<KcvLookupResponseV1, String> {
    let input = request.value.trim();
    if input.is_empty() || input.len() > 256 {
        return Err("KCV_QUERY_INVALID_LENGTH".into());
    }
    let kind = request.kind.trim().to_ascii_lowercase();
    if kind == "covenant" && request.use_public_indexer {
        if !valid_hex_64(input) {
            return Err("KCV_ID_REQUIRES_64_HEX_CHARACTERS".into());
        }
        let normalized = input.to_ascii_lowercase();
        let indexed = public_indexer::lookup(&normalized).await?;
        let (status, coverage, payload) = match indexed {
            public_indexer::ProviderLookup::Found(document) => (
                "FOUND_EXTERNAL_INDEX_DATA",
                "THIRD_PARTY_INDEXER_CLAIM_ONLY_NOT_CONSENSUS_OR_LINEAGE_VERIFICATION",
                capped_payload(document)?,
            ),
            public_indexer::ProviderLookup::NotFound => (
                "EXTERNAL_INDEX_NO_RECORD",
                "PROVIDER_NOT_FOUND_NOT_PROOF_OF_ABSENCE",
                json!({"results": [], "reason": "Public provider has no matching record"}),
            ),
        };
        return Ok(KcvLookupResponseV1 {
            kind,
            query: normalized,
            status: status.into(),
            verification_status: "NOT_VERIFIED".into(),
            coverage: coverage.into(),
            source: "https://kascov.io (public third-party indexer)".into(),
            payload,
        });
    }
    let config = load_default_config().map_err(|e| format!("KCV_CONFIGURATION_ERROR: {e}"))?;
    let profile = config.active_api_profile();
    // Only the API endpoint the owner already selected in KGW is contacted.
    let mut client_config = ApiClientConfig::new(&profile.base_url)
        .map_err(|e| format!("KCV_API_CONFIGURATION_ERROR: {e}"))?;
    client_config.retry_attempts = 1; // bounded single user-driven request, no retry loop
    client_config.timeout = std::time::Duration::from_secs(15);
    let client =
        KaspaApiClient::new(client_config).map_err(|e| format!("KCV_CLIENT_ERROR: {e}"))?;
    let source = profile.base_url.clone();
    match kind.as_str() {
        "address" => {
            let address =
                KaspaAddress::parse(input).map_err(|e| format!("KCV_INVALID_ADDRESS: {e}"))?;
            let normalized = address.as_str().to_owned();
            let limit = request.limit.unwrap_or(20).clamp(1, 50);
            let balance = tokio::time::timeout(
                std::time::Duration::from_secs(12),
                client.fetch_address_balance_raw(&normalized),
            )
            .await
            .map_err(|_| "KCV_ADDRESS_BALANCE_TIMEOUT_12S".to_owned())?
            .map_err(|e| format!("KCV_ADDRESS_BALANCE_SOURCE_ERROR: {e}"))?;
            // A very large mining wallet must never make the GUI wait forever.
            // A failed bounded transaction page is reported as partial source data,
            // never as verified transactions or complete history.
            let page_attempt = tokio::time::timeout(
                std::time::Duration::from_secs(12),
                client.fetch_full_transactions(&normalized, limit, 0),
            )
            .await;
            let (transactions, status, coverage, page_error) = match page_attempt {
                Ok(Ok(page)) => (
                    Some(page),
                    "FOUND_SOURCE_DATA",
                    "FIRST_PAGE_ONLY_NOT_HISTORICAL_COMPLETE",
                    None,
                ),
                Ok(Err(error)) => (
                    None,
                    "PARTIAL_SOURCE_DATA",
                    "BALANCE_ONLY_TRANSACTION_PAGE_UNAVAILABLE",
                    Some(format!("KCV_TRANSACTION_SOURCE_ERROR: {error}")),
                ),
                Err(_) => (
                    None,
                    "PARTIAL_SOURCE_DATA",
                    "BALANCE_ONLY_TRANSACTION_PAGE_TIMEOUT_12S",
                    Some("KCV_TRANSACTION_PAGE_TIMEOUT_12S".to_owned()),
                ),
            };
            let payload = capped_payload(json!({
                "balance": balance,
                "transactions": transactions,
                "transaction_page_error": page_error,
                "limit": limit,
                "offset": 0
            }))?;
            Ok(KcvLookupResponseV1 {
                kind,
                query: normalized,
                status: status.into(),
                verification_status: "NOT_VERIFIED".into(),
                coverage: coverage.into(),
                source,
                payload,
            })
        }
        "transaction" => {
            if !valid_hex_64(input) {
                return Err("KCV_TXID_REQUIRES_64_HEX_CHARACTERS".into());
            }
            let txid = input.to_ascii_lowercase();
            let payload: Value = client
                .get_json(&format!("/transactions/{txid}"))
                .await
                .map_err(|e| format!("KCV_TRANSACTION_SOURCE_ERROR: {e}"))?;
            Ok(KcvLookupResponseV1 {
                kind,
                query: txid,
                status: "FOUND_SOURCE_DATA".into(),
                verification_status: "NOT_VERIFIED".into(),
                coverage: "ONE_TRANSACTION_FROM_CONFIGURED_API".into(),
                source,
                payload: capped_payload(payload)?,
            })
        }
        "covenant" => {
            if !valid_hex_64(input) {
                return Err("KCV_ID_REQUIRES_64_HEX_CHARACTERS".into());
            }
            // Kaspa REST API offers tx/outpoint queries, not arbitrary covenant-id lineage.
            // Don't disguise a missing index as a verified covenant or make unbounded searches.
            Ok(KcvLookupResponseV1 {
                kind,
                query: input.to_ascii_lowercase(),
                status: "COVENANT_INDEX_NOT_CONFIGURED".into(),
                verification_status: "NOT_VERIFIED".into(),
                coverage: "NO_COVENANT_ID_INDEX; SUPPLY_AUTHORIZING_TRANSACTION_AND_OUTPUT".into(),
                source,
                payload: json!({"results": [], "reason": "No configured independent covenant-id index"}),
            })
        }
        _ => Err("KCV_QUERY_KIND_MUST_BE_ADDRESS_TRANSACTION_OR_COVENANT".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::valid_hex_64;
    #[test]
    fn valid_identifiers_are_strictly_bounded() {
        assert!(valid_hex_64(&"a".repeat(64)));
        assert!(!valid_hex_64(&"x".repeat(64)));
        assert!(!valid_hex_64(&"a".repeat(65)));
    }
}
