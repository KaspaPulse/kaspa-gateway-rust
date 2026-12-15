//! Read-only, on-demand KCV lookup using the existing configured KGW API client.
//! Discovery is not covenant verification. No scheduler, database writes or fetch loop.
use kaspa_gateway_api::{ApiClientConfig, KaspaApiClient};
use kaspa_gateway_config::load_default_config;
use kaspa_gateway_core::KaspaAddress;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[path = "kcv_free_fallback.rs"]
mod free_fallback;
#[path = "kcv_public_indexer.rs"]
mod public_indexer;
use crate::kcv_history_archive;
use tauri::AppHandle;

#[derive(Debug, Deserialize)]
pub struct KcvLookupRequestV1 {
    pub kind: String,
    pub value: String,
    pub limit: Option<u32>,
    #[serde(default)]
    pub use_public_indexer: bool,
    /// Only an explicit button with external consent may bypass a saved archive.
    #[serde(default)]
    pub bypass_local_cache: bool,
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

#[derive(Debug, Deserialize)]
pub struct KcvEventsPageRequestV1 {
    pub covenant_id: String,
    #[serde(default)]
    pub after_seq: Option<u64>,
    #[serde(default)]
    pub use_public_indexer: bool,
}

/// Two independent free indexes; source incompleteness is visible, never
/// promoted to independent script verification or a canonical full archive.
async fn public_covenant_sources(id: &str) -> Result<KcvLookupResponseV1, String> {
    let kascov = public_indexer::lookup(id).await;
    if let Ok(public_indexer::ProviderLookup::Found(document)) = &kascov {
        return Ok(KcvLookupResponseV1 {
            kind: "covenant".into(),
            query: id.into(),
            status: "FOUND_EXTERNAL_INDEX_DATA".into(),
            verification_status: "NOT_VERIFIED".into(),
            coverage: "KASCOV_THIRD_PARTY_INDEXER_CLAIM_ONLY".into(),
            source: "https://kascov.io (free public indexer)".into(),
            payload: capped_payload(document.clone())?,
        });
    }
    match free_fallback::lookup(id).await {
        Ok(free_fallback::Lookup::Found(partial)) => Ok(KcvLookupResponseV1 {
            kind: "covenant".into(),
            query: id.into(),
            status: "FOUND_PARTIAL_FALLBACK".into(),
            verification_status: "NOT_VERIFIED".into(),
            coverage: "KASPACOM_PARTIAL_ACTIONS_ACTIVE_UTXOS_NOT_FULL_HISTORY".into(),
            source: "https://indexer.kaspa.com (free partial indexer) + api.kaspa.org sample"
                .into(),
            payload: capped_payload(partial)?,
        }),
        Ok(free_fallback::Lookup::NotFound) => Ok(KcvLookupResponseV1 {
            kind: "covenant".into(),
            query: id.into(),
            status: "EXTERNAL_INDEX_NO_RECORD".into(),
            verification_status: "NOT_VERIFIED".into(),
            coverage: "BOTH_INDEXES_NO_RECORD_NOT_PROOF_OF_ABSENCE".into(),
            source: "https://kascov.io and https://indexer.kaspa.com".into(),
            payload: json!({"results":[],"reason":"No record in available free indexes"}),
        }),
        Err(_) => Err("KCV_BOTH_PUBLIC_INDEXES_UNAVAILABLE_OR_INCONSISTENT".into()),
    }
}

#[derive(Debug, Deserialize)]
pub struct KcvFreeFallbackPageRequestV1 {
    pub covenant_id: String,
    pub category: String,
    pub offset: u64,
    pub expected_total: u64,
    #[serde(default)]
    pub use_public_indexer: bool,
}

/// A single user-click, bounded 50-row page. Never discover hidden transactions,
/// call the source without consent, or claim KaspaCom's index is complete history.
#[tauri::command]
pub async fn kgw_kcv_fallback_page_v1(
    request: KcvFreeFallbackPageRequestV1,
) -> Result<Value, String> {
    if !request.use_public_indexer {
        return Err("KCV_FALLBACK_PAGE_EXPLICIT_CONSENT_REQUIRED".into());
    }
    if !valid_hex_64(&request.covenant_id) {
        return Err("KCV_FALLBACK_PAGE_ID_REQUIRES_64_HEX".into());
    }
    free_fallback::page(
        &request.covenant_id.to_ascii_lowercase(),
        &request.category,
        request.offset,
        request.expected_total,
    )
    .await
}

#[tauri::command]
pub async fn kgw_kcv_events_page_v1(
    app: AppHandle,
    request: KcvEventsPageRequestV1,
) -> Result<Value, String> {
    if !valid_hex_64(&request.covenant_id) {
        return Err("KCV_EVENT_PAGE_ID_REQUIRES_64_HEX".into());
    }
    let id = request.covenant_id.to_ascii_lowercase();
    // First use the cryptographically checked local snapshot. It needs no consent
    // because no identifier leaves this computer.
    if let Some(page) = kcv_history_archive::offline_events_page(&app, &id, request.after_seq)? {
        return Ok(page);
    }
    if !request.use_public_indexer {
        return Err("KCV_EVENT_PAGE_REQUIRES_EXPLICIT_INDEXER_CONSENT".into());
    }
    public_indexer::events_page(&id, request.after_seq).await
}

#[tauri::command]
pub async fn kgw_kcv_lookup_v1(
    app: AppHandle,
    request: KcvLookupRequestV1,
) -> Result<KcvLookupResponseV1, String> {
    let input = request.value.trim();
    if input.is_empty() || input.len() > 256 {
        return Err("KCV_QUERY_INVALID_LENGTH".into());
    }
    let kind = request.kind.trim().to_ascii_lowercase();
    if request.bypass_local_cache {
        if !request.use_public_indexer
            || !valid_hex_64(input)
            || !matches!(kind.as_str(), "covenant" | "auto")
        {
            return Err("KCV_REFRESH_REQUIRES_EXPLICIT_EXTERNAL_CONSENT_AND_COVENANT_ID".into());
        }
        return public_covenant_sources(&input.to_ascii_lowercase()).await;
    }
    // Truly local-first. This branch performs no HTTPS requests and works with
    // external search disabled. Corrupted caches stop here fail-closed.
    if matches!(kind.as_str(), "covenant" | "auto") && valid_hex_64(input) {
        let id = input.to_ascii_lowercase();
        if let Some(snapshot) = kcv_history_archive::offline_lookup(&app, &id)? {
            return Ok(KcvLookupResponseV1 {
                kind: "covenant".into(),
                query: id,
                status: "FOUND_LOCAL_ARCHIVE".into(),
                verification_status: "NOT_INDEPENDENTLY_VERIFIED".into(),
                coverage: "COMPLETE_AT_SAVED_SOURCE_SNAPSHOT_NOT_LIVE".into(),
                source: "Local disk snapshot (Kascov indexer replay, no network)".into(),
                payload: capped_payload(snapshot)?,
            });
        }
    }
    if kind == "covenant" && request.use_public_indexer {
        if !valid_hex_64(input) {
            return Err("KCV_ID_REQUIRES_64_HEX_CHARACTERS".into());
        }
        return public_covenant_sources(&input.to_ascii_lowercase()).await;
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
        "auto" | "transaction" => {
            if !valid_hex_64(input) {
                return Err("KCV_TXID_REQUIRES_64_HEX_CHARACTERS".into());
            }
            let txid = input.to_ascii_lowercase();
            // Automatic detection is unavoidably ambiguous for a 64-hex value.
            // External indexer is consulted ONLY after this checkbox was explicitly
            // enabled by the user, never as an implicit fallback on network errors.
            if kind == "auto" && request.use_public_indexer {
                if let Ok(result) = public_covenant_sources(&txid).await {
                    if matches!(
                        result.status.as_str(),
                        "FOUND_EXTERNAL_INDEX_DATA" | "FOUND_PARTIAL_FALLBACK"
                    ) {
                        return Ok(result);
                    }
                }
            }
            match client.get_json(&format!("/transactions/{txid}")).await {
                Ok(payload) => Ok(KcvLookupResponseV1 {
                    kind: "transaction".into(),
                    query: txid,
                    status: "FOUND_SOURCE_DATA".into(),
                    verification_status: "NOT_VERIFIED".into(),
                    coverage: "ONE_TRANSACTION_FROM_CONFIGURED_API".into(),
                    source,
                    payload: capped_payload(payload)?,
                }),
                Err(_) if request.use_public_indexer => {
                    let payload = free_fallback::check_known_transaction(&txid)
                        .await?
                        .ok_or("KCV_REST_FALLBACK_TX_NOT_FOUND")?;
                    Ok(KcvLookupResponseV1 {
                        kind: "transaction".into(),
                        query: txid,
                        status: if payload.get("is_accepted").and_then(Value::as_bool) == Some(true)
                        {
                            "FOUND_SOURCE_DATA".into()
                        } else {
                            "PARTIAL_SOURCE_DATA".into()
                        },
                        verification_status: "NOT_VERIFIED".into(),
                        coverage: "KASPA_REST_ONE_KNOWN_TRANSACTION_NOT_CONSENSUS_PROOF".into(),
                        source: "https://api.kaspa.org (free REST fallback)".into(),
                        payload: capped_payload(payload)?,
                    })
                }
                Err(_) => Err("KCV_TRANSACTION_SOURCE_UNAVAILABLE".into()),
            }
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
