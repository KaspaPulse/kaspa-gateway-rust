use kaspa_gateway_config::default_user_data_dir;
use kaspa_gateway_core::KaspaAddress;
use kaspa_gateway_db::{AddressRecord, DatabaseManager, DatabasePaths, TransactionRecord};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportParityRequest {
    #[serde(alias = "reportType")]
    pub report_type: String,
    pub format: String,
    #[serde(alias = "outputPath")]
    pub output_path: String,
    #[serde(default, alias = "addressFilter")]
    pub address_filter: Option<String>,
    #[serde(alias = "timeRange")]
    pub time_range: String,
    pub limit: usize,
    #[serde(default)]
    pub locale: Option<String>,
    #[serde(default, alias = "clientTable")]
    pub client_table: Option<ExportClientTable>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportClientTable {
    pub title: String,
    pub subtitle: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportParityResult {
    pub report_type: String,
    pub format: String,
    pub output_path: String,
    pub rows_exported: usize,
    pub bytes_written: u64,
    pub message: String,
}

#[derive(Debug, Clone)]
struct ReportTable {
    title: String,
    subtitle: String,
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
}

#[tauri::command]
pub fn export_default_path(report_type: String, format: String) -> Result<String, String> {
    let report_type = normalize_report_type(&report_type)?;
    let format = normalize_format(&format)?;

    let root = default_user_data_dir().map_err(|error| error.to_string())?;
    let filename = format!(
        "kaspa_gateway_{}_{}.{}",
        report_type.to_ascii_lowercase(),
        now_file_stamp(),
        format
    );

    Ok(root.join("exports").join(filename).display().to_string())
}

#[tauri::command]
pub fn export_preview(request: ExportParityRequest) -> Result<Vec<Vec<String>>, String> {
    let request = normalize_request(request)?;
    let table = build_report_table(&request)?;

    let mut rows = Vec::new();
    rows.push(table.headers);
    rows.extend(table.rows.into_iter().take(100));

    Ok(rows)
}

#[tauri::command]
pub async fn export_report(app: tauri::AppHandle, request: ExportParityRequest) -> Result<ExportParityResult, String> {
    use tauri_plugin_dialog::DialogExt;
    static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    use std::sync::atomic::Ordering;
    tauri::async_runtime::spawn_blocking(move || {
        if BUSY.swap(true, Ordering::AcqRel) { return Err("Export already in progress".into()); }
        struct Reset;
        impl Drop for Reset { fn drop(&mut self) { BUSY.store(false, Ordering::Release); } }
        let _reset = Reset;
        let mut request = normalize_request(request)?;
        let suggested = PathBuf::from(&request.output_path);
        validate_output_path(&request.output_path)?;
        let fmt = &request.format;
        let file = app.dialog().file().set_title("Save export")
            .set_directory(suggested.parent().ok_or("Missing export directory")?)
            .set_file_name(suggested.file_name().and_then(|v| v.to_str()).ok_or("Invalid filename")?)
            .add_filter(fmt.to_uppercase(), &[fmt.as_str()])
            .blocking_save_file().ok_or("Export cancelled.")?;
        let path = file.into_path().map_err(|e|e.to_string())?;
        if !path.is_absolute() { return Err("Select a local file".into()); }
        let path = ensure_extension(path, fmt);
        let root = path.parent().ok_or("Missing export folder")?.canonicalize().map_err(|e|e.to_string())?;
        request.output_path = path.to_str().ok_or("Invalid export path")?.to_owned();
        validate_output_path_under_root(&request.output_path, &root)?;
        render_selected(request, path, &root)
    }).await.map_err(|e|e.to_string())?
}

fn render_selected(request: ExportParityRequest, output_path: PathBuf, root: &Path) -> Result<ExportParityResult,String> {
    let table = build_report_table(&request)?;

    // The validated parent must already exist inside the exports sandbox.
    // Never create directories based on a frontend-controlled path.
    match request.format.as_str() {
        "csv" => write_csv(root, &output_path, &table)?,
        "html" => write_html(root, &output_path, &table, request.locale.as_deref())?,
        "pdf" => write_pdf(root, &output_path, &table)?,
        _ => return Err("Unsupported export format.".to_string()),
    }

    let bytes_written = fs::metadata(&output_path)
        .map_err(|error| error.to_string())?
        .len();

    Ok(ExportParityResult {
        report_type: request.report_type,
        format: request.format,
        output_path: output_path.display().to_string(),
        rows_exported: table.rows.len(),
        bytes_written,
        message: "Export parity report completed successfully.".to_string(),
    })
}

fn normalize_request(mut request: ExportParityRequest) -> Result<ExportParityRequest, String> {
    request.report_type = normalize_report_type(&request.report_type)?;
    request.format = normalize_format(&request.format)?;
    request.time_range = normalize_time_range(&request.time_range)?;
    request.limit = request.limit.clamp(1, 100_000);

    if let Some(address) = request
        .address_filter
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let parsed = KaspaAddress::parse(address).map_err(|error| error.to_string())?;
        request.address_filter = Some(parsed.as_str().to_string());
    }

    Ok(request)
}

fn build_report_table(request: &ExportParityRequest) -> Result<ReportTable, String> {
    if let Some(client_table) = request.client_table.as_ref() {
        // Frontend-provided tables must never bypass the native export bounds.
        validate_client_table_limits(client_table, &request.format)?;
        if request.report_type == "Covenants" {
            validate_kcv_report_table(client_table, &request.format)?;
        }
        return client_report_table(client_table);
    }

    match request.report_type.as_str() {
        "Addresses" => addresses_report(request.limit),
        "Transactions" => transactions_report(
            request.address_filter.clone(),
            &request.time_range,
            request.limit,
        ),
        "Analysis" => analysis_report(
            request.address_filter.clone(),
            &request.time_range,
            request.limit,
        ),
        "Full" => full_report(
            request.address_filter.clone(),
            &request.time_range,
            request.limit,
        ),
        _ => Err("Unsupported report type.".to_string()),
    }
}

// Fail closed: never silently pad, truncate or promote a partial KCV result.
fn validate_kcv_report_table(table: &ExportClientTable, format: &str) -> Result<(), String> {
    if table.headers.len() != 7 || table.headers.first().map(String::as_str) != Some("Section")
        || table.headers.last().map(String::as_str) != Some("Full source record (JSON)")
    {
        return Err("KCV_EXPORT_SCHEMA_MISMATCH".into());
    }
    if table.rows.is_empty() || table.rows.len() > 10_000 {
        return Err("KCV_EXPORT_ROW_LIMIT".into());
    }
    if format == "pdf" && table.rows.len() > 10_000 {
        return Err("KCV_EXPORT_PDF_TOO_LARGE_USE_CSV_OR_HTML".into());
    }
    let disclaimer = table.rows.first();
    if disclaimer.and_then(|r| r.first()).map(String::as_str) != Some("Evidence")
        || !disclaimer.is_some_and(|r| {
            r.iter().any(|v| v.contains("Not complete lineage or independent consensus proof"))
        })
    {
        return Err("KCV_EXPORT_COVERAGE_DISCLAIMER_REQUIRED".into());
    }
    let mut size = 0usize;
    for row in &table.rows {
        if row.len() != 7 {return Err("KCV_EXPORT_ROW_SHAPE_MISMATCH".into());}
        for cell in row {
            if cell.chars().count() > 8_192 {
                return Err("KCV_EXPORT_CELL_TOO_LARGE".into());
            }
            size = size.saturating_add(cell.chars().count());
            if size > 12_000_000 {
                return Err("KCV_EXPORT_TOTAL_SIZE_LIMIT".into());
            }
        }
    }
    Ok(())
}

// Security boundary for untrusted IPC clientTable payloads. KCV has its
// additional stricter schema/disclaimer checks below. Keep export budgets
// bounded independently of the user-controlled request.limit.
fn validate_client_table_limits(table: &ExportClientTable, format: &str) -> Result<(), String> {
    const MAX_ROWS: usize = 100_000;
    const MAX_PDF_ROWS: usize = 10_000;
    const MAX_COLUMNS: usize = 32;
    const MAX_CELL_BYTES: usize = 16_384;
    const MAX_TOTAL_BYTES: usize = 32_000_000;

    let columns = table.headers.len();
    if columns == 0 || columns > MAX_COLUMNS {
        return Err("EXPORT_CLIENT_COLUMN_LIMIT".into());
    }
    if table.rows.len() > MAX_ROWS {
        return Err("EXPORT_CLIENT_ROW_LIMIT".into());
    }
    if format == "pdf" && table.rows.len() > MAX_PDF_ROWS {
        return Err("EXPORT_CLIENT_PDF_ROW_LIMIT_USE_CSV_OR_HTML".into());
    }
    if table.title.len() > 4_096 || table.subtitle.len() > 4_096
        || table.headers.iter().any(|header| header.len() > 512)
    {
        return Err("EXPORT_CLIENT_METADATA_LIMIT".into());
    }

    let mut bytes = table.title.len().saturating_add(table.subtitle.len());
    for header in &table.headers {
        bytes = bytes.saturating_add(header.len());
    }
    for row in &table.rows {
        if row.len() > columns {
            return Err("EXPORT_CLIENT_ROW_SHAPE_MISMATCH".into());
        }
        for cell in row {
            if cell.len() > MAX_CELL_BYTES {
                return Err("EXPORT_CLIENT_CELL_LIMIT".into());
            }
            bytes = bytes.saturating_add(cell.len());
            if bytes > MAX_TOTAL_BYTES {
                return Err("EXPORT_CLIENT_TOTAL_BYTES_LIMIT".into());
            }
        }
    }
    Ok(())
}

fn client_report_table(client_table: &ExportClientTable) -> Result<ReportTable, String> {
    if client_table.headers.is_empty() {
        return Err("Export table must contain at least one header.".to_string());
    }

    let column_count = client_table.headers.len();

    let rows = client_table
        .rows
        .iter()
        .map(|row| {
            let mut normalized = row
                .iter()
                .map(|cell| cell.replace('\0', "").replace(['\r', '\n'], " "))
                .collect::<Vec<_>>();

            if normalized.len() < column_count {
                normalized.resize(column_count, String::new());
            }

            normalized.truncate(column_count);
            normalized
        })
        .collect::<Vec<_>>();

    Ok(ReportTable {
        title: client_table.title.trim().to_string(),
        subtitle: client_table.subtitle.trim().to_string(),
        headers: client_table.headers.clone(),
        rows,
    })
}

fn addresses_report(limit: usize) -> Result<ReportTable, String> {
    let manager = database_manager()?;
    let repo = manager
        .addresses_repository()
        .map_err(|error| error.to_string())?;

    let records = repo.list().map_err(|error| error.to_string())?;

    let rows = records
        .into_iter()
        .take(limit)
        .map(address_row)
        .collect::<Vec<_>>();

    Ok(ReportTable {
        title: "Kaspa Gateway Addresses Report".to_string(),
        subtitle: "Address book export compatible with the Python report flow.".to_string(),
        headers: vec![
            "Name".to_string(),
            "Address".to_string(),
            "Network".to_string(),
            "Created At Ms".to_string(),
            "Updated At Ms".to_string(),
        ],
        rows,
    })
}

fn transactions_report(
    address_filter: Option<String>,
    time_range: &str,
    limit: usize,
) -> Result<ReportTable, String> {
    let records = load_transactions(address_filter, time_range, limit)?;
    let rows = records.into_iter().map(transaction_row).collect::<Vec<_>>();

    Ok(ReportTable {
        title: "Kaspa Gateway Transactions Report".to_string(),
        subtitle: format!("Time range: {time_range}"),
        headers: vec![
            "Timestamp Ms".to_string(),
            "Direction".to_string(),
            "Type".to_string(),
            "Amount KAS".to_string(),
            "Amount Sompi".to_string(),
            "Address".to_string(),
            "Counterparty".to_string(),
            "TXID".to_string(),
        ],
        rows,
    })
}

fn analysis_report(
    address_filter: Option<String>,
    time_range: &str,
    limit: usize,
) -> Result<ReportTable, String> {
    let records = load_transactions(address_filter, time_range, limit)?;

    let mut incoming_sompi = 0_i64;
    let mut outgoing_sompi = 0_i64;
    let mut incoming_count = 0_usize;
    let mut outgoing_count = 0_usize;
    let mut largest_inflow = 0_i64;
    let mut largest_outflow = 0_i64;
    let mut counterparty_map: BTreeMap<String, usize> = BTreeMap::new();
    let mut unique_addresses = BTreeSet::new();
    let mut first_tx = 0_i64;
    let mut last_tx = 0_i64;

    for record in &records {
        if first_tx == 0 || record.timestamp_ms < first_tx {
            first_tx = record.timestamp_ms;
        }

        if record.timestamp_ms > last_tx {
            last_tx = record.timestamp_ms;
        }

        unique_addresses.insert(record.address.clone());

        let amount = record.amount_sompi.max(0);
        let counterparty = record
            .counterparty
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "Unknown".to_string());

        *counterparty_map.entry(counterparty).or_insert(0) += 1;

        match record.direction.to_ascii_lowercase().as_str() {
            "incoming" => {
                incoming_sompi = incoming_sompi.saturating_add(amount);
                incoming_count += 1;
                largest_inflow = largest_inflow.max(amount);
            }
            "outgoing" => {
                outgoing_sompi = outgoing_sompi.saturating_add(amount);
                outgoing_count += 1;
                largest_outflow = largest_outflow.max(amount);
            }
            _ => {}
        }
    }

    let net_sompi = incoming_sompi.saturating_sub(outgoing_sompi);
    let duration_days = if first_tx > 0 && last_tx >= first_tx {
        ((last_tx - first_tx) / 86_400_000) + 1
    } else {
        0
    };

    let top_counterparty = counterparty_map
        .iter()
        .max_by_key(|(_, count)| **count)
        .map(|(counterparty, count)| format!("{counterparty} ({count})"))
        .unwrap_or_else(|| "N/A".to_string());

    let rows = vec![
        metric_row("Total Transactions", records.len().to_string(), "count"),
        metric_row(
            "Unique Addresses",
            unique_addresses.len().to_string(),
            "count",
        ),
        metric_row("Incoming Transactions", incoming_count.to_string(), "count"),
        metric_row("Outgoing Transactions", outgoing_count.to_string(), "count"),
        metric_row("Total Inflow KAS", sompi_to_kas(incoming_sompi), "kas"),
        metric_row("Total Outflow KAS", sompi_to_kas(outgoing_sompi), "kas"),
        metric_row("Net Flow KAS", sompi_to_kas(net_sompi), "kas"),
        metric_row("Largest Inflow KAS", sompi_to_kas(largest_inflow), "kas"),
        metric_row("Largest Outflow KAS", sompi_to_kas(largest_outflow), "kas"),
        metric_row(
            "Average Inflow KAS",
            average_kas(incoming_sompi, incoming_count),
            "kas",
        ),
        metric_row(
            "Average Outflow KAS",
            average_kas(outgoing_sompi, outgoing_count),
            "kas",
        ),
        metric_row(
            "Unique Counterparties",
            counterparty_map.len().to_string(),
            "count",
        ),
        metric_row("Top Counterparty", top_counterparty, "counterparty"),
        metric_row("Duration Days", duration_days.to_string(), "days"),
        metric_row("First Transaction Ms", first_tx.to_string(), "timestamp_ms"),
        metric_row("Last Transaction Ms", last_tx.to_string(), "timestamp_ms"),
    ];

    Ok(ReportTable {
        title: "Kaspa Gateway Analysis Report".to_string(),
        subtitle: format!("Time range: {time_range}"),
        headers: vec![
            "Metric".to_string(),
            "Value".to_string(),
            "Unit".to_string(),
        ],
        rows,
    })
}

fn full_report(
    address_filter: Option<String>,
    time_range: &str,
    limit: usize,
) -> Result<ReportTable, String> {
    let addresses = load_addresses(limit)?;
    let transactions = load_transactions(address_filter, time_range, limit)?;

    let mut rows = Vec::new();

    rows.push(vec![
        "Summary".to_string(),
        "Saved Addresses".to_string(),
        addresses.len().to_string(),
        String::new(),
    ]);

    rows.push(vec![
        "Summary".to_string(),
        "Transactions".to_string(),
        transactions.len().to_string(),
        format!("Time range: {time_range}"),
    ]);

    for address in addresses {
        rows.push(vec![
            "Address".to_string(),
            address.name,
            address.address,
            address.network,
        ]);
    }

    for record in transactions {
        rows.push(vec![
            "Transaction".to_string(),
            record.timestamp_ms.to_string(),
            sompi_to_kas(record.amount_sompi),
            format!(
                "{} | {} | {}",
                record.direction, record.tx_type, record.txid
            ),
        ]);
    }

    Ok(ReportTable {
        title: "Kaspa Gateway Full Report".to_string(),
        subtitle: "Combined addresses and transactions report.".to_string(),
        headers: vec![
            "Section".to_string(),
            "Field A".to_string(),
            "Field B".to_string(),
            "Field C".to_string(),
        ],
        rows,
    })
}

fn load_addresses(limit: usize) -> Result<Vec<AddressRecord>, String> {
    let manager = database_manager()?;
    let repo = manager
        .addresses_repository()
        .map_err(|error| error.to_string())?;

    let mut records = repo.list().map_err(|error| error.to_string())?;
    records.truncate(limit);

    Ok(records)
}

fn load_transactions(
    address_filter: Option<String>,
    time_range: &str,
    limit: usize,
) -> Result<Vec<TransactionRecord>, String> {
    let manager = database_manager()?;
    let tx_repo = manager
        .transactions_repository()
        .map_err(|error| error.to_string())?;

    let mut records = Vec::new();

    if let Some(address) = address_filter {
        let parsed = KaspaAddress::parse(&address).map_err(|error| error.to_string())?;

        records.extend(
            tx_repo
                .list_for_address(parsed.as_str(), limit)
                .map_err(|error| error.to_string())?,
        );
    } else {
        let address_repo = manager
            .addresses_repository()
            .map_err(|error| error.to_string())?;

        for address in address_repo.list().map_err(|error| error.to_string())? {
            let remaining = limit.saturating_sub(records.len());

            if remaining == 0 {
                break;
            }

            let mut rows = tx_repo
                .list_for_address(&address.address, remaining)
                .map_err(|error| error.to_string())?;

            records.append(&mut rows);
        }
    }

    apply_time_range(&mut records, time_range)?;
    records.sort_by_key(|record| std::cmp::Reverse(record.timestamp_ms));
    records.truncate(limit);

    Ok(records)
}

fn apply_time_range(records: &mut Vec<TransactionRecord>, time_range: &str) -> Result<(), String> {
    let Some(start_ms) = time_range_start_ms(time_range)? else {
        return Ok(());
    };

    records.retain(|record| record.timestamp_ms >= start_ms);
    Ok(())
}

fn time_range_start_ms(value: &str) -> Result<Option<i64>, String> {
    let now = now_ms();

    let days: i64 = match value {
        "all" | "All" | "" => return Ok(None),
        "last_3_days" | "Last3Days" => 3,
        "last_week" | "LastWeek" => 7,
        "last_month" | "LastMonth" => 30,
        "last_3_months" | "Last3Months" => 90,
        "last_6_months" | "Last6Months" => 180,
        "last_year" | "LastYear" => 365,
        _ => return Err("Unsupported time range.".to_string()),
    };

    Ok(Some(now.saturating_sub(days.saturating_mul(86_400_000))))
}

fn address_row(record: AddressRecord) -> Vec<String> {
    vec![
        record.name,
        record.address,
        record.network,
        record.created_at_ms.to_string(),
        record.updated_at_ms.to_string(),
    ]
}

fn transaction_row(record: TransactionRecord) -> Vec<String> {
    vec![
        record.timestamp_ms.to_string(),
        record.direction,
        record.tx_type,
        sompi_to_kas(record.amount_sompi),
        record.amount_sompi.to_string(),
        record.address,
        record.counterparty.unwrap_or_default(),
        record.txid,
    ]
}

fn metric_row(metric: &str, value: String, unit: &str) -> Vec<String> {
    vec![metric.to_string(), value, unit.to_string()]
}

fn kgw_export_csv_metadata_comment_v13(value: &str) -> String {
    let normalized = value.replace(['\r', '\n'], " ").trim().to_string();

    if normalized.is_empty() {
        String::new()
    } else {
        normalized
    }
}

fn kgw_export_csv_generated_on_v13() -> String {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => format!("Unix Time: {}", duration.as_secs()),
        Err(_) => "Unix Time: unavailable".to_string(),
    }
}

fn kgw_export_csv_write_comment_v13(output: &mut String, label: Option<&str>, value: &str) {
    let value = kgw_export_csv_metadata_comment_v13(value);
    if value.is_empty() {
        return;
    }

    let mut comment = String::from("# ");
    if let Some(label) = label {
        let label = kgw_export_csv_metadata_comment_v13(label);
        if !label.is_empty() {
            comment.push_str(&label);
            comment.push_str(": ");
        }
    }
    comment.push_str(&value);
    // A title may contain a delimiter. Quote the entire metadata field so
    // spreadsheet software cannot interpret the remainder as another cell.
    if comment.contains([',', ';', '\t', '"']) {
        output.push_str(&csv_cell(&comment));
    } else {
        output.push_str(&comment);
    }
    output.push('\n');
}

fn write_csv(root: &Path, path: &Path, table: &ReportTable) -> Result<(), String> {
    // KGW_EXPORT_PHASE_B_CSV_TEMPLATE_PARITY_V13
    //
    // Python parity intent:
    // - keep UTF-8 BOM behavior equivalent to Python utf-8-sig
    // - write report metadata comment rows before the table
    // - keep existing csv_cell formula-injection protection
    // - keep this as the single CSV writer owner in export_commands.rs

    let mut output = String::new();

    output.push('\u{feff}');

    kgw_export_csv_write_comment_v13(
        &mut output,
        Some("Kaspa Gateway Version"),
        env!("CARGO_PKG_VERSION"),
    );

    kgw_export_csv_write_comment_v13(&mut output, None, table.title.as_str());

    if !table.subtitle.trim().is_empty() {
        kgw_export_csv_write_comment_v13(&mut output, Some("Details"), table.subtitle.as_str());
    }

    kgw_export_csv_write_comment_v13(
        &mut output,
        Some("Exported On"),
        kgw_export_csv_generated_on_v13().as_str(),
    );

    output.push('\n');

    let header_line = table
        .headers
        .iter()
        .map(|header| csv_cell(header))
        .collect::<Vec<_>>()
        .join(",");

    output.push_str(&header_line);
    output.push('\n');

    for row in &table.rows {
        let row_line = row
            .iter()
            .map(|cell| csv_cell(cell))
            .collect::<Vec<_>>()
            .join(",");

        output.push_str(&row_line);
        output.push('\n');
    }

    write_selected(root, path, output.as_bytes())
}

fn kgw_export_html_generated_on_v16() -> String {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(duration) => format!("Unix Time: {}", duration.as_secs()),
        Err(_) => "Unix Time: unavailable".to_string(),
    }
}

fn kgw_export_html_metadata_row_v16(label: &str, value: &str) -> String {
    if value.trim().is_empty() {
        return String::new();
    }

    format!(
        "<div class=\"kgw-report-meta-row\"><span>{}</span><strong>{}</strong></div>",
        html_escape(label),
        html_escape(value)
    )
}

// KGW_EXPORT_TEMPLATE_PARITY_URL_LINKS_V1B
fn is_export_url_v1b(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();

    (lower.starts_with("https://") || lower.starts_with("http://"))
        && !value.chars().any(char::is_whitespace)
}

// KGW_EXPORT_HTML_PDF_READABLE_LONG_CELLS_V5
fn kgw_middle_ellipsis_v5(value: &str, head: usize, tail: usize) -> String {
    let clean = value
        .replace(['\r', '\n', '\t'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    let chars = clean.chars().collect::<Vec<_>>();

    if chars.len() <= head + tail + 3 {
        return clean;
    }

    let prefix = chars.iter().take(head).collect::<String>();
    let suffix = chars
        .iter()
        .rev()
        .take(tail)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<String>();

    format!("{prefix}...{suffix}")
}

fn kgw_compact_url_v5(value: &str) -> String {
    let clean = value.trim();

    if clean.contains(" | ") {
        return clean
            .split(" | ")
            .map(|part| kgw_compact_url_v5(part.trim()))
            .filter(|part| !part.trim().is_empty())
            .collect::<Vec<_>>()
            .join(" | ");
    }

    let lower = clean.to_ascii_lowercase();

    if lower.contains("/txs/")
        && let Some(txid) = clean.rsplit('/').next()
    {
        return format!(
            "explorer.kaspa.org/txs/{}",
            kgw_middle_ellipsis_v5(txid, 10, 8)
        );
    }

    if lower.contains("/addresses/")
        && let Some(address) = clean.rsplit('/').next()
    {
        return format!(
            "explorer.kaspa.org/addresses/{}",
            kgw_middle_ellipsis_v5(address, 14, 8)
        );
    }

    kgw_middle_ellipsis_v5(clean, 26, 14)
}

fn kgw_compact_address_v5(value: &str) -> String {
    let clean = value.trim();

    if clean.contains(" | ") {
        return clean
            .split(" | ")
            .map(|part| kgw_compact_address_v5(part.trim()))
            .filter(|part| !part.trim().is_empty())
            .collect::<Vec<_>>()
            .join(" | ");
    }

    if clean.starts_with("kaspa:") {
        return kgw_middle_ellipsis_v5(clean, 14, 8);
    }

    if clean.len() >= 48 && clean.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return kgw_middle_ellipsis_v5(clean, 10, 8);
    }

    clean.to_string()
}

fn kgw_display_cell_v5(header: &str, value: &str) -> String {
    let clean = value.trim();
    let lower = header.to_ascii_lowercase();

    if clean.is_empty() {
        return String::new();
    }

    if lower.contains("url") {
        return kgw_compact_url_v5(clean);
    }

    // Full identifier appendices are lossless. Keep abbreviated values only
    // in the compact overview, never in the searchable reference pages.
    if lower == "full transaction id" || lower == "full kaspa address" {
        return clean.to_owned();
    }
    if lower.contains("transaction id") || lower == "txid" || lower.contains("tx id") {
        return kgw_middle_ellipsis_v5(clean, 10, 8);
    }

    if lower.contains("address") {
        return kgw_compact_address_v5(clean);
    }

    if lower.contains("timestamp") && clean.len() > 12 {
        return kgw_middle_ellipsis_v5(clean, 8, 4);
    }

    clean.to_string()
}

fn kgw_html_attr_escape_v5(value: &str) -> String {
    html_escape(value).replace('"', "&quot;")
}

fn html_cell_with_header_v5(header: &str, value: &str) -> String {
    let display = kgw_display_cell_v5(header, value);
    let title = kgw_html_attr_escape_v5(value);

    if is_export_url_v1b(value.trim()) {
        let href = kgw_html_attr_escape_v5(value.trim());
        return format!(
            "<a href=\"{href}\" target=\"_blank\" rel=\"noopener noreferrer\" title=\"{title}\">{}</a>",
            html_escape(&display)
        );
    }

    if value.contains(" | ") {
        let parts = value
            .split(" | ")
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>();

        if !parts.is_empty() && parts.iter().all(|part| is_export_url_v1b(part)) {
            return parts
                .iter()
                .map(|part| {
                    let display_part = kgw_compact_url_v5(part);
                    let href = kgw_html_attr_escape_v5(part);
                    let title = kgw_html_attr_escape_v5(part);

                    format!(
                        "<a href=\"{href}\" target=\"_blank\" rel=\"noopener noreferrer\" title=\"{title}\">{}</a>",
                        html_escape(&display_part)
                    )
                })
                .collect::<Vec<_>>()
                .join(" | ");
        }
    }

    if display == value {
        html_escape(value)
    } else {
        format!(
            "<span title=\"{title}\" class=\"kgw-export-compact-cell\">{}</span>",
            html_escape(&display)
        )
    }
}

// KGW_EXPORT_COMPACT_REPORT_LAYOUT_V6
fn kgw_header_index_v6(headers: &[String], candidates: &[&str]) -> Option<usize> {
    headers.iter().position(|header| {
        let lower = header.to_ascii_lowercase();

        candidates.iter().any(|candidate| {
            let candidate_lower = candidate.to_ascii_lowercase();
            lower == candidate_lower || lower.contains(&candidate_lower)
        })
    })
}

fn kgw_row_cell_v6(row: &[String], index: Option<usize>) -> String {
    index
        .and_then(|idx| row.get(idx))
        .map(|value| value.trim().to_string())
        .unwrap_or_default()
}

fn kgw_short_date_time_v6(value: &str) -> String {
    let clean = value.trim();

    if clean.len() >= 16 {
        return clean[..16].to_string();
    }

    clean.to_string()
}

fn kgw_pdf_compact_table_v6(table: &ReportTable) -> ReportTable {
    let headers = &table.headers;
    // KCV reports are intended for human review, not a 7-column raw JSON
    // dump rendered at 5pt. CSV and HTML retain every loaded source field.
    if headers.len()==7 && headers.first().map(String::as_str)==Some("Section")
        && headers.last().map(String::as_str)==Some("Full source record (JSON)")
    {
        let rows=table.rows.iter().map(|r| {
            let get=|index:usize| r.get(index).map(String::as_str).unwrap_or("");
            let section=get(0).to_owned();
            let item=get(1).to_owned();
            let reference=get(2).to_owned();
            let status=get(3);
            let amount=get(4);
            let time=get(5);
            let details=if item=="Warning" && section=="Evidence" {
                "Loaded source only; NOT full history or independent consensus proof.".to_owned()
            } else if section=="Events" || section=="Outputs" || section=="Transactions" {
                let amount_text = if amount.is_empty() { String::new() } else { format!("{amount} sompi") };
                [status, amount_text.as_str(), time]
                    .into_iter()
                    .filter(|x| !x.is_empty())
                    .collect::<Vec<_>>()
                    .join("; ")
            } else {
                status.to_owned()
            };
            vec![section,item,reference,details]
        }).collect::<Vec<_>>();
        return ReportTable {
            title:table.title.clone(),
            subtitle:"LOADED RESULT ONLY - not full history, not independent consensus proof; saved snapshots are not live. Raw source records remain in CSV/HTML.".to_owned(),
            headers:vec!["Section".into(),"Item".into(),"Reference".into(),"Details".into()],
            rows
        };
    }

    let txid_idx = kgw_header_index_v6(headers, &["transaction id", "txid", "tx id"]);
    let datetime_idx = kgw_header_index_v6(headers, &["date/time", "datetime", "time"]);
    let direction_idx = kgw_header_index_v6(headers, &["direction"]);
    let from_idx = kgw_header_index_v6(headers, &["from address"]);
    let to_idx = kgw_header_index_v6(headers, &["to address"]);
    let amount_idx = kgw_header_index_v6(headers, &["amount"]);
    let value_idx = kgw_header_index_v6(headers, &["value"]);
    let block_idx = kgw_header_index_v6(headers, &["block score", "block"]);
    let type_idx = kgw_header_index_v6(headers, &["type"]);

    let looks_like_explorer =
        txid_idx.is_some() && datetime_idx.is_some() && amount_idx.is_some() && headers.len() >= 10;

    if !looks_like_explorer {
        return table.clone();
    }

    let rows = table
        .rows
        .iter()
        .map(|row| {
            let txid = kgw_row_cell_v6(row, txid_idx);
            let from = kgw_row_cell_v6(row, from_idx);
            let to = kgw_row_cell_v6(row, to_idx);

            let reference = if !txid.is_empty() {
                kgw_middle_ellipsis_v5(&txid, 8, 6)
            } else {
                String::new()
            };

            let parties = match (from.trim().is_empty(), to.trim().is_empty()) {
                (true, true) => String::new(),
                (false, true) => kgw_compact_address_v5(&from),
                (true, false) => kgw_compact_address_v5(&to),
                (false, false) => format!(
                    "{} -> {}",
                    kgw_compact_address_v5(&from),
                    kgw_compact_address_v5(&to)
                ),
            };

            vec![
                kgw_short_date_time_v6(&kgw_row_cell_v6(row, datetime_idx)),
                kgw_row_cell_v6(row, direction_idx),
                kgw_row_cell_v6(row, amount_idx),
                kgw_row_cell_v6(row, value_idx),
                kgw_row_cell_v6(row, type_idx),
                kgw_row_cell_v6(row, block_idx),
                reference,
                parties,
            ]
        })
        .collect::<Vec<_>>();

    ReportTable {
        title: table.title.clone(),
        subtitle: format!(
            "{} | PDF compact layout; CSV/HTML keep full raw export values.",
            table.subtitle
        ),
        headers: vec![
            "Date/Time".to_string(),
            "Dir".to_string(),
            "Amount".to_string(),
            "Value".to_string(),
            "Type".to_string(),
            "Block".to_string(),
            "Tx".to_string(),
            "Parties".to_string(),
        ],
        rows,
    }
}

fn kgw_pdf_is_kcv_layout_v32(headers: &[String]) -> bool {
    headers == ["Section", "Item", "Reference", "Details"]
        || headers == ["Section", "Item", "Full identifier"]
}

fn kgw_pdf_compact_font_size_v6(headers: &[String]) -> f32 {
    if kgw_pdf_is_kcv_layout_v32(headers) {
        8.0
    } else if headers.len() <= 8 { 5.05 } else { 4.75 }
}

fn kgw_pdf_compact_header_font_size_v6(headers: &[String]) -> f32 {
    if kgw_pdf_is_kcv_layout_v32(headers) {
        8.5
    } else if headers.len() <= 8 { 5.65 } else { 5.25 }
}

fn write_html(root: &Path, path: &Path, table: &ReportTable, locale: Option<&str>) -> Result<(), String> {
    // KGW_EXPORT_PHASE_C_HTML_TEMPLATE_PARITY_V16C
    //
    // Python parity intent:
    // - keep one canonical HTML writer owner in export_commands.rs
    // - keep the existing call contract: locale: Option<&str>
    // - render a complete full HTML document
    // - preserve lang/dir for RTL Arabic
    // - include report metadata, CSS, escaped table values, and footer
    // - keep frontend Native Save As and CSV behavior unchanged

    let locale = locale.unwrap_or("en").trim();
    let lang = if locale.is_empty() { "en" } else { locale };
    let is_rtl = lang.to_ascii_lowercase().starts_with("ar");
    let dir = if is_rtl { "rtl" } else { "ltr" };
    let align = if is_rtl { "right" } else { "left" };
    let opposite_align = if is_rtl { "left" } else { "right" };

    let mut metadata = String::new();

    metadata.push_str(&kgw_export_html_metadata_row_v16(
        "Kaspa Gateway Version",
        env!("CARGO_PKG_VERSION"),
    ));

    metadata.push_str(&kgw_export_html_metadata_row_v16("Report", &table.title));

    if !table.subtitle.trim().is_empty() {
        metadata.push_str(&kgw_export_html_metadata_row_v16(
            "Details",
            &table.subtitle,
        ));
    }

    let generated_on = kgw_export_html_generated_on_v16();
    metadata.push_str(&kgw_export_html_metadata_row_v16(
        "Exported On",
        &generated_on,
    ));

    let row_count = table.rows.len().to_string();
    metadata.push_str(&kgw_export_html_metadata_row_v16("Rows", &row_count));

    let headers = table
        .headers
        .iter()
        .map(|header| format!("<th>{}</th>", html_escape(header)))
        .collect::<Vec<_>>()
        .join("");

    let rows = table
        .rows
        .iter()
        .map(|row| {
            let cells = row
                .iter()
                .enumerate()
                .map(|(index, cell)| {
                    let header = table.headers.get(index).map(String::as_str).unwrap_or("");
                    format!("<td>{}</td>", html_cell_with_header_v5(header, cell))
                })
                .collect::<Vec<_>>()
                .join("");

            format!("<tr>{cells}</tr>")
        })
        .collect::<Vec<_>>()
        .join("\n");

    let html = format!(
        r#"<!doctype html>
<html lang="{lang}" dir="{dir}">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>{title}</title>
  <style>
    :root {{
      color-scheme: light dark;
      --kgw-bg: #f5f7fb;
      --kgw-card: #ffffff;
      --kgw-text: #172033;
      --kgw-muted: #64748b;
      --kgw-border: #dbe3ef;
      --kgw-header: #10233f;
      --kgw-header-text: #ffffff;
      --kgw-row: #f8fbff;
      --kgw-link: #1d5fd1;
    }}

    * {{
      box-sizing: border-box;
    }}

    body {{
      margin: 0;
      padding: 28px;
      background: var(--kgw-bg);
      color: var(--kgw-text);
      font-family: "Segoe UI", Tahoma, Arial, sans-serif;
      line-height: 1.55;
      text-align: {align};
    }}

    .kgw-report {{
      max-width: 1180px;
      margin: 0 auto;
      background: var(--kgw-card);
      border: 1px solid var(--kgw-border);
      border-radius: 14px;
      box-shadow: 0 18px 50px rgba(15, 23, 42, 0.10);
      overflow: hidden;
    }}

    .kgw-report-header {{
      padding: 28px 30px 22px;
      background: linear-gradient(135deg, #10233f, #214b82);
      color: var(--kgw-header-text);
    }}

    .kgw-report-title {{
      margin: 0;
      font-size: 26px;
      font-weight: 800;
      letter-spacing: 0.01em;
    }}

    .kgw-report-subtitle {{
      margin: 8px 0 0;
      color: rgba(255,255,255,0.84);
      font-size: 14px;
    }}

    .kgw-report-meta {{
      display: grid;
      grid-template-columns: repeat(auto-fit, minmax(230px, 1fr));
      gap: 10px;
      padding: 20px 30px;
      border-bottom: 1px solid var(--kgw-border);
      background: #f8fbff;
    }}

    .kgw-report-meta-row {{
      min-height: 46px;
      padding: 10px 12px;
      border: 1px solid var(--kgw-border);
      border-radius: 10px;
      background: #ffffff;
    }}

    .kgw-report-meta-row span {{
      display: block;
      margin-bottom: 3px;
      color: var(--kgw-muted);
      font-size: 12px;
      font-weight: 700;
      text-transform: uppercase;
      letter-spacing: 0.04em;
    }}

    .kgw-report-meta-row strong {{
      display: block;
      color: var(--kgw-text);
      font-size: 14px;
      overflow-wrap: anywhere;
    }}

    .kgw-table-wrap {{
      width: 100%;
      overflow-x: auto;
      padding: 22px 30px 30px;
    }}

    table {{
      width: 100%;
      border-collapse: collapse;
      border: 1px solid var(--kgw-border);
      background: #ffffff;
      font-size: 13px;
    }}

    thead th {{
      background: var(--kgw-header);
      color: var(--kgw-header-text);
      text-align: {align};
      padding: 11px 12px;
      border: 1px solid rgba(255,255,255,0.12);
      white-space: nowrap;
    }}

    tbody td {{
      padding: 10px 12px;
      border: 1px solid var(--kgw-border);
      vertical-align: top;
      overflow-wrap: anywhere;
    }}

    tbody tr:nth-child(even) {{
      background: var(--kgw-row);
    }}

    a {{
      color: var(--kgw-link);
      text-decoration: none;
    }}

    a:hover {{
      text-decoration: underline;
    }}

    .kgw-report-footer {{
      display: flex;
      justify-content: space-between;
      gap: 12px;
      padding: 16px 30px 20px;
      border-top: 1px solid var(--kgw-border);
      color: var(--kgw-muted);
      font-size: 12px;
      text-align: {align};
    }}

    .kgw-report-footer .kgw-footer-side {{
      text-align: {opposite_align};
    }}

    @media print {{
      body {{
        padding: 0;
        background: #ffffff;
      }}

      .kgw-report {{
        box-shadow: none;
        border: 0;
        border-radius: 0;
      }}
    }}
  </style>
</head>
<body>
  <main class="kgw-report">
    <header class="kgw-report-header">
      <h1 class="kgw-report-title">{title}</h1>
      <p class="kgw-report-subtitle">{subtitle}</p>
    </header>

    <section class="kgw-report-meta" aria-label="Report metadata">
      {metadata}
    </section>

    <section class="kgw-table-wrap">
      <table>
        <thead>
          <tr>{headers}</tr>
        </thead>
        <tbody>
          {rows}
        </tbody>
      </table>
    </section>

    <footer class="kgw-report-footer">
      <span>Generated by Kaspa Gateway</span>
      <span class="kgw-footer-side">Rows: {row_count}</span>
    </footer>
  </main>
</body>
</html>
"#,
        lang = html_escape(lang),
        dir = dir,
        align = align,
        opposite_align = opposite_align,
        title = html_escape(&table.title),
        subtitle = html_escape(&table.subtitle),
        metadata = metadata,
        headers = headers,
        rows = rows,
        row_count = table.rows.len(),
    );

    write_selected(root, path, html.as_bytes())
}

fn kgw_pdf_color_v29(r: f32, g: f32, b: f32) -> printpdf::Color {
    printpdf::Color::Rgb(printpdf::Rgb::new(r, g, b, None))
}

fn kgw_pdf_point_v29(x: f32, y: f32) -> printpdf::Point {
    printpdf::Point::new(printpdf::Mm(x), printpdf::Mm(y))
}

fn kgw_pdf_draw_line_v29(ops: &mut Vec<printpdf::Op>, x1: f32, y1: f32, x2: f32, y2: f32) {
    ops.push(printpdf::Op::SetOutlineColor {
        col: kgw_pdf_color_v29(0.70, 0.70, 0.70),
    });
    ops.push(printpdf::Op::SetOutlineThickness {
        pt: printpdf::Pt(0.35),
    });
    ops.push(printpdf::Op::DrawLine {
        line: printpdf::Line {
            points: vec![
                printpdf::LinePoint {
                    p: kgw_pdf_point_v29(x1, y1),
                    bezier: false,
                },
                printpdf::LinePoint {
                    p: kgw_pdf_point_v29(x2, y2),
                    bezier: false,
                },
            ],
            is_closed: false,
        },
    });
}

fn kgw_pdf_draw_rect_border_v29(ops: &mut Vec<printpdf::Op>, x: f32, y: f32, w: f32, h: f32) {
    kgw_pdf_draw_line_v29(ops, x, y, x + w, y);
    kgw_pdf_draw_line_v29(ops, x + w, y, x + w, y - h);
    kgw_pdf_draw_line_v29(ops, x + w, y - h, x, y - h);
    kgw_pdf_draw_line_v29(ops, x, y - h, x, y);
}

fn kgw_pdf_text_v29(
    ops: &mut Vec<printpdf::Op>,
    font: &printpdf::PdfFontHandle,
    text: &str,
    x: f32,
    y: f32,
    size: f32,
) {
    ops.push(printpdf::Op::StartTextSection);
    ops.push(printpdf::Op::SetTextCursor {
        pos: kgw_pdf_point_v29(x, y),
    });
    ops.push(printpdf::Op::SetFont {
        font: font.clone(),
        size: printpdf::Pt(size),
    });
    ops.push(printpdf::Op::SetLineHeight {
        lh: printpdf::Pt(size + 2.0),
    });
    ops.push(printpdf::Op::ShowText {
        items: vec![printpdf::TextItem::Text(text.to_string())],
    });
    ops.push(printpdf::Op::EndTextSection);
}

fn kgw_pdf_clean_text_v29(value: &str) -> String {
    value
        .replace(['\r', '\n', '\t'], " ")
        .replace(['—', '–', '•'], "-")
        .replace('…', "...")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn kgw_pdf_column_weight_v30(header: &str) -> f32 {
    let lower = header.to_ascii_lowercase();

    if lower == "parties" {
        2.35
    } else if lower == "tx" {
        1.30
    } else if lower == "date/time" {
        1.05
    } else if lower == "dir" {
        0.55
    } else if lower == "amount" || lower == "value" {
        0.80
    } else if lower == "type" {
        0.65
    } else if lower == "block" {
        0.75
    } else if lower.contains("url") {
        2.20
    } else if lower.contains("address") {
        1.85
    } else if lower.contains("transaction") || lower.contains("txid") || lower == "txid" {
        1.65
    } else if lower.contains("date") || lower.contains("time") {
        1.05
    } else if lower.contains("amount") || lower.contains("balance") || lower.contains("value") {
        0.95
    } else if lower.contains("rank") {
        0.45
    } else if lower.contains("direction") || lower.contains("type") {
        0.65
    } else {
        1.00
    }
}

fn kgw_pdf_column_widths_v29(headers: &[String]) -> Vec<f32> {
    const TABLE_WIDTH_MM: f32 = 269.0;

    // KCV has two intentionally different tables. Give the evidence/details
    // and lossless appendix identifier columns the width they actually need.
    if headers == ["Section", "Item", "Reference", "Details"] {
        return vec![34.0, 54.0, 71.0, 110.0];
    }
    if headers == ["Section", "Item", "Full identifier"] {
        return vec![42.0, 57.0, 170.0];
    }

    if headers.is_empty() {
        return vec![TABLE_WIDTH_MM];
    }

    let weights = headers
        .iter()
        .map(|header| kgw_pdf_column_weight_v30(header))
        .collect::<Vec<_>>();

    let total_weight = weights.iter().sum::<f32>().max(1.0);
    let min_width = if headers.len() >= 10 { 8.0 } else { 12.0 };

    let mut widths = weights
        .iter()
        .map(|weight| ((weight / total_weight) * TABLE_WIDTH_MM).max(min_width))
        .collect::<Vec<_>>();

    let sum = widths.iter().sum::<f32>();

    if sum > TABLE_WIDTH_MM {
        let scale = TABLE_WIDTH_MM / sum;
        for width in &mut widths {
            *width = (*width * scale).max(6.0);
        }
    }

    widths
}

fn kgw_pdf_chars_for_width_v30(width: f32, font_size: f32) -> usize {
    ((width / (font_size * 0.36)).floor() as usize).max(4)
}

fn kgw_pdf_chunk_word_v30(word: &str, max_chars: usize) -> Vec<String> {
    let chars = word.chars().collect::<Vec<_>>();

    if chars.len() <= max_chars {
        return vec![word.to_string()];
    }

    chars
        .chunks(max_chars.max(1))
        .map(|chunk| chunk.iter().collect::<String>())
        .collect::<Vec<_>>()
}

fn kgw_pdf_wrap_segment_v30(segment: &str, max_chars: usize) -> Vec<String> {
    let clean = kgw_pdf_clean_text_v29(segment);

    if clean.is_empty() {
        return vec![String::new()];
    }

    if !clean.contains(' ') {
        return kgw_pdf_chunk_word_v30(&clean, max_chars);
    }

    let mut lines = Vec::new();
    let mut current = String::new();

    for word in clean.split_whitespace() {
        let word_len = word.chars().count();

        if word_len > max_chars {
            if !current.is_empty() {
                lines.push(current);
                current = String::new();
            }

            lines.extend(kgw_pdf_chunk_word_v30(word, max_chars));
            continue;
        }

        let next_len = if current.is_empty() {
            word_len
        } else {
            current.chars().count() + 1 + word_len
        };

        if next_len > max_chars && !current.is_empty() {
            lines.push(current);
            current = word.to_string();
        } else {
            if !current.is_empty() {
                current.push(' ');
            }

            current.push_str(word);
        }
    }

    if !current.is_empty() {
        lines.push(current);
    }

    if lines.is_empty() {
        lines.push(String::new());
    }

    lines
}

fn kgw_pdf_wrap_text_v30(value: &str, width: f32, font_size: f32) -> Vec<String> {
    let max_chars = kgw_pdf_chars_for_width_v30(width, font_size);
    let clean = kgw_pdf_clean_text_v29(value);

    if clean.is_empty() {
        return vec![String::new()];
    }

    let mut lines = Vec::new();

    for segment in clean.split(" | ") {
        let segment_lines = kgw_pdf_wrap_segment_v30(segment.trim(), max_chars);

        if !lines.is_empty() && !segment.trim().is_empty() {
            lines.push("|".to_string());
        }

        lines.extend(segment_lines);
    }

    if lines.is_empty() {
        lines.push(String::new());
    }

    lines
}

fn kgw_pdf_row_height_v30(row: &[String], widths: &[f32], font_size: f32) -> f32 {
    let mut max_lines = 1usize;

    for (index, width) in widths.iter().enumerate() {
        let cell = row.get(index).map(String::as_str).unwrap_or("");
        let lines = kgw_pdf_wrap_text_v30(cell, *width - 3.0, font_size);
        max_lines = max_lines.max(lines.len().min(2));
    }

    let line_gap = font_size * 0.42 + 1.05;
    ((max_lines as f32) * line_gap + 3.0).max(6.2)
}

const KGW_KCV_ROW_TOP_MM: f32 = 4.2;
const KGW_KCV_ROW_LINE_GAP_MM: f32 = 3.8;
const KGW_KCV_ROW_BOTTOM_MM: f32 = 2.2;
const KGW_KCV_MAX_CELL_LINES: usize = 12;

// The same displayed text, wrapping and line budget drive both row sizing
// and rendering. Long untrusted fields remain bounded, with an explicit
// indication that CSV/HTML contain the full source.
fn kgw_pdf_kcv_cell_lines_v32(
    header: &str,
    value: &str,
    width: f32,
    font_size: f32,
) -> Vec<String> {
    let display = if header == "Reference" && value.chars().count() > 38 {
        kgw_middle_ellipsis_v5(value, 14, 10)
    } else {
        kgw_display_cell_v5(header, value)
    };
    let max_chars = kgw_pdf_chars_for_width_v30(width - 3.0, font_size);
    let mut lines = kgw_pdf_wrap_segment_v30(&display, max_chars);
    if lines.len() > KGW_KCV_MAX_CELL_LINES {
        let notice = kgw_pdf_wrap_segment_v30("[Full value in CSV/HTML]", max_chars);
        let keep = KGW_KCV_MAX_CELL_LINES.saturating_sub(notice.len());
        lines.truncate(keep);
        lines.extend(notice.into_iter().take(KGW_KCV_MAX_CELL_LINES - keep));
    }
    lines
}

fn kgw_pdf_render_row_height_v32(
    headers: &[String],
    row: &[String],
    widths: &[f32],
    font_size: f32,
) -> f32 {
    if !kgw_pdf_is_kcv_layout_v32(headers) {
        return kgw_pdf_row_height_v30(row, widths, font_size);
    }
    let max_lines = widths.iter().enumerate().map(|(index, width)| {
        kgw_pdf_kcv_cell_lines_v32(
            headers.get(index).map(String::as_str).unwrap_or(""),
            row.get(index).map(String::as_str).unwrap_or(""),
            *width, font_size,
        ).len()
    }).max().unwrap_or(1).max(1);
    (KGW_KCV_ROW_TOP_MM + (max_lines - 1) as f32 * KGW_KCV_ROW_LINE_GAP_MM
        + KGW_KCV_ROW_BOTTOM_MM).max(8.0)
}

fn kgw_pdf_draw_table_header_v29(
    ops: &mut Vec<printpdf::Op>,
    font: &printpdf::PdfFontHandle,
    headers: &[String],
    widths: &[f32],
    x0: f32,
    y: f32,
    row_h: f32,
) {
    let mut x = x0;
    let font_size = kgw_pdf_compact_header_font_size_v6(headers);

    for (index, width) in widths.iter().enumerate() {
        let header = headers.get(index).cloned().unwrap_or_default();
        let mut lines = kgw_pdf_wrap_text_v30(&header, *width - 3.0, font_size);

        if lines.len() > 2 {
            lines.truncate(2);
        }

        kgw_pdf_draw_rect_border_v29(ops, x, y, *width, row_h);

        for (line_index, line) in lines.iter().enumerate() {
            let text_y = y - 4.0 - (line_index as f32 * 3.1);

            if text_y > y - row_h + 1.5 {
                kgw_pdf_text_v29(ops, font, line, x + 1.3, text_y, font_size);
            }
        }

        x += *width;
    }
}

#[allow(clippy::too_many_arguments)] // Explicit PDF layout inputs keep row rendering call sites auditable.
fn kgw_pdf_draw_table_row_v29(
    ops: &mut Vec<printpdf::Op>,
    font: &printpdf::PdfFontHandle,
    headers: &[String],
    row: &[String],
    widths: &[f32],
    x0: f32,
    y: f32,
    row_h: f32,
) {
    let mut x = x0;
    let font_size = kgw_pdf_compact_font_size_v6(headers);

    for (index, width) in widths.iter().enumerate() {
        let header = headers.get(index).map(String::as_str).unwrap_or("");
        let cell = row.get(index).cloned().unwrap_or_default();
        let kcv_layout = kgw_pdf_is_kcv_layout_v32(headers);
        let mut lines = if kcv_layout {
            kgw_pdf_kcv_cell_lines_v32(header, &cell, *width, font_size)
        } else {
            let display_cell = kgw_display_cell_v5(header, &cell);
            kgw_pdf_wrap_text_v30(&display_cell, *width - 3.0, font_size)
        };

        if !kcv_layout && lines.len() > 2 {
            lines.truncate(2);
            if let Some(last) = lines.last_mut() {
                *last = kgw_middle_ellipsis_v5(last, 14, 5);
            }
        }

        kgw_pdf_draw_rect_border_v29(ops, x, y, *width, row_h);

        for (line_index, line) in lines.iter().enumerate() {
            let text_y = if kcv_layout {
                y - KGW_KCV_ROW_TOP_MM - line_index as f32 * KGW_KCV_ROW_LINE_GAP_MM
            } else {
                y - 3.8 - line_index as f32 * 3.0
            };

            if text_y > y - row_h + 1.3 {
                kgw_pdf_text_v29(ops, font, line, x + 1.2, text_y, font_size);
            }
        }

        x += *width;
    }
}

fn kgw_pdf_draw_metadata_line_v30(
    ops: &mut Vec<printpdf::Op>,
    font: &printpdf::PdfFontHandle,
    label: &str,
    value: &str,
    x: f32,
    y: f32,
) {
    let text = if value.trim().is_empty() {
        label.to_string()
    } else {
        format!("{label}: {value}")
    };

    kgw_pdf_text_v29(ops, font, &kgw_pdf_clean_text_v29(&text), x, y, 7.4);
}

fn kgw_pdf_draw_page_header_v29(
    ops: &mut Vec<printpdf::Op>,
    font: &printpdf::PdfFontHandle,
    table: &ReportTable,
    page_no: usize,
) {
    kgw_pdf_text_v29(
        ops,
        font,
        &kgw_pdf_clean_text_v29(&table.title),
        14.0,
        195.0,
        15.0,
    );

    if page_no == 1 {
        if !table.subtitle.trim().is_empty() {
            let subtitle_lines = kgw_pdf_wrap_text_v30(&table.subtitle, 250.0, 7.6);

            for (index, line) in subtitle_lines.iter().take(3).enumerate() {
                kgw_pdf_text_v29(ops, font, line, 14.0, 186.0 - (index as f32 * 4.8), 7.6);
            }
        }

        kgw_pdf_draw_metadata_line_v30(
            ops,
            font,
            "Kaspa Gateway Version",
            env!("CARGO_PKG_VERSION"),
            14.0,
            169.0,
        );

        kgw_pdf_draw_metadata_line_v30(ops, font, "Report", &table.title, 14.0, 164.2);

        kgw_pdf_draw_metadata_line_v30(
            ops,
            font,
            "Exported On",
            &kgw_export_html_generated_on_v16(),
            14.0,
            159.4,
        );

        kgw_pdf_draw_metadata_line_v30(
            ops,
            font,
            "Rows",
            &table.rows.len().to_string(),
            150.0,
            169.0,
        );

        kgw_pdf_draw_metadata_line_v30(
            ops,
            font,
            "Columns",
            &table.headers.len().to_string(),
            150.0,
            164.2,
        );
    }
}

fn kgw_pdf_draw_page_footer_v29(
    ops: &mut Vec<printpdf::Op>,
    font: &printpdf::PdfFontHandle,
    page_no: usize,
    total_pages: usize,
) {
    kgw_pdf_text_v29(
        ops,
        font,
        &format!("Generated by Kaspa Gateway    Page {page_no} / {total_pages}"),
        14.0,
        10.0,
        7.8,
    );
}

fn kgw_pdf_paginate_rows_v30(
    rows: &[Vec<String>],
    headers: &[String],
    widths: &[f32],
    first_page_table_y: f32,
    next_page_table_y: f32,
    bottom_y: f32,
    header_h: f32,
) -> Vec<Vec<(usize, f32)>> {
    if rows.is_empty() {
        return vec![Vec::new()];
    }

    let mut pages = Vec::new();
    let mut index = 0usize;
    let mut first = true;

    while index < rows.len() {
        let table_y = if first {
            first_page_table_y
        } else {
            next_page_table_y
        };

        let available = (table_y - bottom_y - header_h).max(12.0);
        let mut used = 0.0f32;
        let mut page_rows = Vec::new();

        while index < rows.len() {
            let row_h = if kgw_pdf_is_kcv_layout_v32(headers) {
                kgw_pdf_render_row_height_v32(headers, &rows[index], widths,
                    kgw_pdf_compact_font_size_v6(headers))
            } else {
                kgw_pdf_row_height_v30(&rows[index], widths, 5.55).max(8.0)
            };
            let safe_h = row_h.min(available.max(8.0));

            if !page_rows.is_empty() && used + safe_h > available {
                break;
            }

            page_rows.push((index, safe_h));
            used += safe_h;
            index += 1;
        }

        if page_rows.is_empty() {
            page_rows.push((index, available.max(8.0)));
            index += 1;
        }

        pages.push(page_rows);
        first = false;
    }

    pages
}

// In addition to the compact printed table, preserve the full transaction
// IDs in a searchable PDF reference appendix. CSV/HTML remain lossless raw data.
fn kgw_pdf_full_txid_appendix_v31(table: &ReportTable) -> Option<ReportTable> {
    // KCV PDFs carry the full loaded contract/event/output reference set in
    // separate readable pages; summary/table remain compact and non-verifying.
    if table.headers.len() == 7
        && table.headers.first().map(String::as_str) == Some("Section")
        && table.headers.last().map(String::as_str) == Some("Full source record (JSON)")
    {
        let references=table.rows.iter().filter_map(|row| {
            let mut id = row.get(2)?.trim();
            let section = row.first()?.as_str();
            let item = row.get(1)?.as_str();
            // The queried covenant/transaction/address is an identifier too,
            // even though the client stores it in the Evidence details cell.
            if id.is_empty() && section == "Evidence" && item == "Query" {
                id = row.get(3)?.trim();
            }
            if id.is_empty() { return None; }
            Some(vec![section.to_owned(), item.to_owned(), id.to_owned()])
        }).collect::<Vec<_>>();
        if references.is_empty() {return None;}
        return Some(ReportTable {
            title:"Kaspa Gateway - Full Loaded KCV References".into(),
            subtitle:"Full loaded identifiers only. Not full history or independent consensus proof.".into(),
            headers:vec!["Section".into(),"Item".into(),"Full identifier".into()],
            rows:references
        });
    }
    if table.headers.len() < 10 {return None;}
    let txid_index=kgw_header_index_v6(&table.headers,&["transaction id","txid"]);
    let datetime_index=kgw_header_index_v6(&table.headers,&["date/time","datetime"]);
    let (Some(txid_index),Some(datetime_index))=(txid_index,datetime_index) else {return None;};
    let rows=table.rows.iter().enumerate().map(|(i,row)| {
        vec![
            (i+1).to_string(),
            row.get(datetime_index).cloned().unwrap_or_default(),
            row.get(txid_index).cloned().unwrap_or_default()
        ]
    }).collect::<Vec<_>>();
    Some(ReportTable {
        title:"Kaspa Gateway - Full Transaction Reference Appendix".to_string(),
        subtitle:"Full transaction identifiers. Match row numbers to the compact report; use CSV/HTML for every source field.".to_string(),
        headers:vec!["No.".to_string(),"Date/Time (UTC)".to_string(),
            "Full Transaction ID".to_string()],
        rows,
    })
}

// OP610: Compact, clickable index of unique Kaspa addresses.
// Never repeat an address for every transaction. Always construct URLs from
// validated Kaspa addresses and the fixed explorer host; do not trust raw URLs.
fn kgw_pdf_unique_address_appendix_v62(table: &ReportTable) -> Option<ReportTable> {
    let url_index = kgw_header_index_v6(&table.headers, &["address url"])?;
    let has_txid = kgw_header_index_v6(&table.headers, &["transaction id", "txid"]).is_some();
    let is_top_addresses = table.headers.len() == 6
        && table.headers[..5].iter().map(String::as_str).eq([
            "Rank", "Known Name", "Address", "Address URL", "Balance (KAS)",
        ])
        && table.headers[5]
            .strip_prefix("Value (")
            .and_then(|value| value.strip_suffix(')'))
            .is_some_and(|currency| currency.len() == 3
                && currency.bytes().all(|byte| byte.is_ascii_uppercase()));
    if !has_txid && !is_top_addresses {
        return None;
    }
    let prefix = "https://explorer.kaspa.org/addresses/";
    let valid_address = |address: &str| {
        address.starts_with("kaspa:")
            && KaspaAddress::parse(address).is_ok()
            && !address.contains(|c: char| c.is_whitespace())
    };
    let mut unique = BTreeSet::new();
    for row in &table.rows {
        if is_top_addresses {
            let (Some(address), Some(url)) = (row.get(2), row.get(url_index)) else {
                continue;
            };
            // A reference must describe this row's address, never a different raw URL.
            if valid_address(address) && url.trim() == format!("{prefix}{address}") {
                unique.insert(address.clone());
            }
        } else {
            let Some(urls) = row.get(url_index) else { continue; };
            for url in urls.split(" | ") {
                let Some(address) = url.trim().strip_prefix(prefix) else { continue; };
                if valid_address(address) {
                    unique.insert(address.to_string());
                }
            }
        }
    }
    if unique.is_empty() { return None; }
    let rows = unique.into_iter().enumerate().map(|(i, address)| {
        vec![(i + 1).to_string(), address]
    }).collect();
    Some(ReportTable {
        title: "Kaspa Gateway - Unique Clickable Address References".into(),
        subtitle: "Each distinct Kaspa address is listed once. Click an address to inspect it in Kaspa Explorer.".into(),
        headers: vec!["No.".into(), "Full Kaspa Address".into()],
        rows,
    })
}

fn kgw_pdf_build_pages_unnumbered_v29(table: &ReportTable) -> Vec<printpdf::PdfPage> {
    // KGW_EXPORT_COMPACT_REPORT_LAYOUT_BUILD_PAGES_V6
    //
    // PDF is a compact, print-oriented report. CSV remains the raw data export,
    // and HTML remains the full interactive report. This prevents hundreds of
    // unreadable PDF pages when rows contain long txids, addresses, and URLs.

    let full_reference_appendix = kgw_pdf_full_txid_appendix_v31(table);
    let unique_address_appendix = kgw_pdf_unique_address_appendix_v62(table);
    let table = kgw_pdf_compact_table_v6(table);
    let font = printpdf::PdfFontHandle::Builtin(printpdf::BuiltinFont::Helvetica);
    let widths = kgw_pdf_column_widths_v29(&table.headers);

    let x0: f32 = 14.0;
    let first_page_table_y: f32 = 151.0;
    let next_page_table_y: f32 = 184.0;
    let bottom_y: f32 = 18.0;
    let header_font = kgw_pdf_compact_header_font_size_v6(&table.headers);
    let row_font = kgw_pdf_compact_font_size_v6(&table.headers);
    let header_h = kgw_pdf_row_height_v30(&table.headers, &widths, header_font).max(7.2);

    let paged_rows = kgw_pdf_paginate_rows_v30(
        &table.rows,
        &table.headers,
        &widths,
        first_page_table_y,
        next_page_table_y,
        bottom_y,
        header_h,
    );

    let mut pages = Vec::new();

    for (page_index, rows) in paged_rows.iter().enumerate() {
        let page_no = page_index + 1;
        let mut ops = Vec::new();

        kgw_pdf_draw_page_header_v29(&mut ops, &font, &table, page_no);

        let table_y = if page_no == 1 {
            first_page_table_y
        } else {
            next_page_table_y
        };

        kgw_pdf_draw_table_header_v29(
            &mut ops,
            &font,
            &table.headers,
            &widths,
            x0,
            table_y,
            header_h,
        );

        let mut y = table_y - header_h;

        if table.rows.is_empty() {
            let row = vec!["No rows available".to_string()];
            kgw_pdf_draw_table_row_v29(&mut ops, &font, &table.headers, &row, &widths, x0, y, 8.0);
        } else {
            for (row_index, row_h) in rows {
                if let Some(row) = table.rows.get(*row_index) {
                    let compact_h = kgw_pdf_render_row_height_v32(
                        &table.headers, row, &widths, row_font)
                        .min(*row_h)
                        .max(6.2);
                    kgw_pdf_draw_table_row_v29(
                        &mut ops,
                        &font,
                        &table.headers,
                        row,
                        &widths,
                        x0,
                        y,
                        compact_h,
                    );
                    // Full transaction identifiers in the reference appendix
                    // are real, clickable links. Fixed Kaspa Explorer host,
                    // strictly 64 hexadecimal characters (never raw URLs).
                    if let Some(index) = table.headers.iter()
                        .position(|header| header == "Full Transaction ID")
                    {
                        if let (Some(txid), Some(width)) = (row.get(index), widths.get(index)) {
                            let clean = txid.trim();
                            if clean.len() == 64 && clean.bytes().all(|b| b.is_ascii_hexdigit()) {
                                let left_mm = x0 + widths.iter().take(index).sum::<f32>();
                                ops.push(printpdf::Op::LinkAnnotation {
                                    link: printpdf::LinkAnnotation::new(
                                        printpdf::Rect::from_xywh(
                                            printpdf::Mm(left_mm).into(),
                                            printpdf::Mm(y - compact_h).into(),
                                            printpdf::Mm(*width).into(),
                                            printpdf::Mm(compact_h).into(),
                                        ),
                                        printpdf::Actions::Uri(format!(
                                            "https://explorer.kaspa.org/txs/{clean}"
                                        )),
                                        None, None, None,
                                    ),
                                });
                            }
                        }
                    }
                    // Each unique address gets one clickable hotspot in its
                    // own appendix row. Validate the address again at emission.
                    if let Some(index) = table.headers.iter()
                        .position(|header| header == "Full Kaspa Address")
                    {
                        if let (Some(address), Some(width)) = (row.get(index), widths.get(index)) {
                            let clean = address.trim();
                            if clean.starts_with("kaspa:") && KaspaAddress::parse(clean).is_ok() {
                                let left_mm = x0 + widths.iter().take(index).sum::<f32>();
                                ops.push(printpdf::Op::LinkAnnotation {
                                    link: printpdf::LinkAnnotation::new(
                                        printpdf::Rect::from_xywh(
                                            printpdf::Mm(left_mm).into(),
                                            printpdf::Mm(y - compact_h).into(),
                                            printpdf::Mm(*width).into(),
                                            printpdf::Mm(compact_h).into(),
                                        ),
                                        printpdf::Actions::Uri(format!(
                                            "https://explorer.kaspa.org/addresses/{clean}"
                                        )),
                                        None, None, None,
                                    ),
                                });
                            }
                        }
                    }
                    y -= compact_h;
                }
            }
        }

        // Footer is written after the main report and appendix are combined,
        // so the printed page number matches the real PDF page count.
        pages.push(printpdf::PdfPage::new(
            printpdf::Mm(297.0),
            printpdf::Mm(210.0),
            ops,
        ));
    }

    if let Some(appendix) = full_reference_appendix {
        pages.extend(kgw_pdf_build_pages_unnumbered_v29(&appendix));
    }
    if let Some(appendix) = unique_address_appendix {
        pages.extend(kgw_pdf_build_pages_unnumbered_v29(&appendix));
    }
    pages
}

// Add the footer only after appending full IDs to avoid 1/5 appearing twice
// in a physically 10-page PDF. No new pages or visible report clutter.
fn kgw_pdf_build_pages_v29(table: &ReportTable) -> Vec<printpdf::PdfPage> {
    let mut pages = kgw_pdf_build_pages_unnumbered_v29(table);
    let total = pages.len();
    let font = printpdf::PdfFontHandle::Builtin(printpdf::BuiltinFont::Helvetica);
    for (index, page) in pages.iter_mut().enumerate() {
        kgw_pdf_draw_page_footer_v29(&mut page.ops, &font, index + 1, total);
    }
    pages
}

fn write_pdf(root: &Path, path: &Path, table: &ReportTable) -> Result<(), String> {
    // KGW_EXPORT_PDF_HTML_PARITY_WRITE_PDF_V2
    //
    // PDF output intentionally mirrors the HTML report model:
    // same ReportTable, same headers/rows order, visible URL values,
    // metadata header, repeated table headers, and page footer.
    //
    // No alternate export route is introduced.

    let mut doc = printpdf::PdfDocument::new(&table.title);
    let pages = kgw_pdf_build_pages_v29(table);

    let mut warnings = Vec::new();
    let pdf_bytes = doc
        .with_pages(pages)
        .save(&printpdf::PdfSaveOptions::default(), &mut warnings);

    write_selected(root, path, &pdf_bytes)
}

// Preserve the existing native CSV/HTML/PDF rendering, but never open a
// frontend-controlled destination with std::fs::write (create+truncate).
// The shared writer pins the parent folder and CREATE_NEW's the target.
fn write_selected(root: &Path, path: &Path, data: &[u8]) -> Result<(),String> {
    crate::export_secure_write::write_new_export(path, root, data)
        .map_err(crate::export_secure_write::export_error)
}

#[cfg(test)]
fn test_export(request: ExportParityRequest) -> Result<ExportParityResult,String> {
    let request=normalize_request(request)?;
    let path=ensure_extension(PathBuf::from(&request.output_path), &request.format);
    validate_output_path(&path.to_string_lossy())?;
    render_selected(request,path,&default_user_data_dir().map_err(|e|e.to_string())?.join("exports"))
}

pub(crate) fn secure_export_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let root = default_user_data_dir()
        .map_err(|error| error.to_string())?
        .join("exports");
    crate::export_secure_write::write_new_export(path, &root, bytes)
        .map_err(crate::export_secure_write::export_error)
}

fn ensure_extension(mut path: PathBuf, format: &str) -> PathBuf {
    let needs_extension = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| !value.eq_ignore_ascii_case(format))
        .unwrap_or(true);

    if needs_extension {
        path.set_extension(format);
    }

    path
}

pub(crate) fn validate_output_path(path: &str) -> Result<(), String> {
    let root = default_user_data_dir()
        .map_err(|error| error.to_string())?
        .join("exports");
    fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    validate_output_path_under_root(path, &root)
}

// Pure sandbox validation; it must not create any directory from an untrusted
// path before confirming that it belongs to the canonical exports root.
fn validate_output_path_under_root(path: &str, root: &Path) -> Result<(), String> {
    if path.trim().is_empty()
        || path.contains('\0')
        || path.contains('"')
        || path.contains('\n')
        || path.contains('\r')
        || path.contains("&&")
        || path.contains("||")
        || path.contains('|')
        || path.contains(';')
    {
        return Err("Output path contains unsafe characters.".to_string());
    }

    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let candidate = PathBuf::from(path);

    crate::export_secure_write::validate_local_export_path(&candidate)?;

    let Some(parent) = candidate.parent() else {
        return Err("Output path must include a parent directory.".to_string());
    };

    // No create_dir_all(parent): an invalid external path must not create
    // directories as a side effect. Existing nested export subfolders are OK.
    let parent = parent.canonicalize()
        .map_err(|_| "Export target parent directory must exist.".to_string())?;
    if !parent.starts_with(&root) {
        return Err(
            "Output path must stay inside the Kaspa Gateway exports directory.".to_string(),
        );
    }

    let filename = candidate.file_name().and_then(|s| s.to_str())
        .ok_or_else(|| "Export target filename must be valid Unicode.".to_string())?;
    if filename.is_empty()
        || filename.contains(':')
        || filename.ends_with('.')
        || filename.ends_with(' ')
        || filename.len() > 255
    {
        return Err("Export target filename is unsafe.".to_string());
    }
    let stem = filename.split('.').next().unwrap_or_default().to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL"
        | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
        | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9") {
        return Err("Windows reserved device filename is forbidden.".to_string());
    }

    // Deny symbolic-link targets (including a link outside the exports root)
    // instead of following them during a later write.
    match fs::symlink_metadata(&candidate) {
        Ok(meta) if !meta.is_file() || meta.file_type().is_symlink() =>
            Err("Export target must be a regular non-symlink file.".to_string()),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

fn normalize_report_type(value: &str) -> Result<String, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "addresses" | "address" => Ok("Addresses".to_string()),
        "transactions" | "transaction" | "tx" => Ok("Transactions".to_string()),
        "analysis" => Ok("Analysis".to_string()),
        "full" | "summary" | "fullsummary" | "full_summary" => Ok("Full".to_string()),
        "explorertransactions" | "explorer_transactions" | "explorer" => {
            Ok("ExplorerTransactions".to_string())
        }
        "topaddresses" | "top_addresses" | "top" => Ok("TopAddresses".to_string()),
        "covenants" | "kcv" | "contractsexplorer" => Ok("Covenants".to_string()),
        _ => Err("Unsupported report type.".to_string()),
    }
}

fn normalize_format(value: &str) -> Result<String, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "csv" => Ok("csv".to_string()),
        "html" | "htm" => Ok("html".to_string()),
        "pdf" => Ok("pdf".to_string()),
        _ => Err("Unsupported export format.".to_string()),
    }
}

fn normalize_time_range(value: &str) -> Result<String, String> {
    match value.trim() {
        "" | "all" | "All" => Ok("all".to_string()),
        "last_3_days" | "Last3Days" => Ok("last_3_days".to_string()),
        "last_week" | "LastWeek" => Ok("last_week".to_string()),
        "last_month" | "LastMonth" => Ok("last_month".to_string()),
        "last_3_months" | "Last3Months" => Ok("last_3_months".to_string()),
        "last_6_months" | "Last6Months" => Ok("last_6_months".to_string()),
        "last_year" | "LastYear" => Ok("last_year".to_string()),
        _ => Err("Unsupported time range.".to_string()),
    }
}

pub(crate) fn csv_cell(value: &str) -> String {
    let mut value = value.replace('\0', "");
    value = value.replace(['\r', '\n'], " ");

    let first = value.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if first.starts_with(['=', '+', '-', '@']) {
        value.insert(0, '\'');
    }

    format!("\"{}\"", value.replace('"', "\"\""))
}

fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn sompi_to_kas(value: i64) -> String {
    format!("{:.8}", value as f64 / 100_000_000.0)
}

fn average_kas(total_sompi: i64, count: usize) -> String {
    if count == 0 {
        "0.00000000".to_string()
    } else {
        format!("{:.8}", total_sompi as f64 / count as f64 / 100_000_000.0)
    }
}

fn now_ms() -> i64 {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();

    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

fn now_file_stamp() -> String {
    now_ms().to_string()
}

fn database_manager() -> Result<DatabaseManager, String> {
    let root = default_user_data_dir()
        .map_err(|error| error.to_string())?
        .join("databases");

    let paths = DatabasePaths::new(root).map_err(|error| error.to_string())?;
    let manager = DatabaseManager::new(paths);

    manager
        .initialize_all()
        .map_err(|error| error.to_string())?;

    Ok(manager)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn security_client_export_bounds_reject_untrusted_tables() {
        let base = ExportClientTable {
            title: "Synthetic".into(),
            subtitle: "Isolated unit test".into(),
            headers: vec!["Address".into(), "Value".into()],
            rows: vec![vec!["kaspa:synthetic".into(), "1.0".into()]],
        };
        assert!(validate_client_table_limits(&base, "csv").is_ok());
        assert!(validate_client_table_limits(&base, "html").is_ok());
        assert!(validate_client_table_limits(&base, "pdf").is_ok());

        let mut too_many_columns = base.clone();
        too_many_columns.headers = vec!["h".into(); 33];
        assert_eq!(
            validate_client_table_limits(&too_many_columns, "csv").unwrap_err(),
            "EXPORT_CLIENT_COLUMN_LIMIT"
        );
        let mut bad_row = base.clone();
        bad_row.rows[0].push("extra".into());
        assert_eq!(
            validate_client_table_limits(&bad_row, "csv").unwrap_err(),
            "EXPORT_CLIENT_ROW_SHAPE_MISMATCH"
        );

        let mut too_many_rows = base.clone();
        too_many_rows.rows = vec![vec!["x".into()]; 100_001];
        assert_eq!(
            validate_client_table_limits(&too_many_rows, "csv").unwrap_err(),
            "EXPORT_CLIENT_ROW_LIMIT"
        );
        let mut large_pdf = base.clone();
        large_pdf.rows = vec![vec!["x".into()]; 10_000];
        assert!(validate_client_table_limits(&large_pdf, "pdf").is_ok());
        large_pdf.rows.push(vec!["x".into()]);
        assert_eq!(
            validate_client_table_limits(&large_pdf, "pdf").unwrap_err(),
            "EXPORT_CLIENT_PDF_ROW_LIMIT_USE_CSV_OR_HTML"
        );
        assert!(validate_client_table_limits(&large_pdf, "csv").is_ok());
        assert!(validate_client_table_limits(&large_pdf, "html").is_ok());

        let mut huge_cell = base.clone();
        huge_cell.rows[0][0] = "X".repeat(16_385);
        assert_eq!(
            validate_client_table_limits(&huge_cell, "html").unwrap_err(),
            "EXPORT_CLIENT_CELL_LIMIT"
        );
        let mut huge_total = base.clone();
        huge_total.rows = vec![vec!["X".repeat(16_384)]; 2_000];
        assert_eq!(
            validate_client_table_limits(&huge_total, "csv").unwrap_err(),
            "EXPORT_CLIENT_TOTAL_BYTES_LIMIT"
        );
    }

    #[test]
    fn security_large_valid_exports_stay_supported() {
        let mut table = ExportClientTable {
            title: "Stress test".into(),
            subtitle: "".into(),
            headers: vec!["Address".into(), "Value".into()],
            rows: vec![vec!["synthetic".into(), "3".into()]; 5_000],
        };
        assert!(validate_client_table_limits(&table, "csv").is_ok());
        assert!(validate_client_table_limits(&table, "html").is_ok());
        table.rows.truncate(200);
        assert!(validate_client_table_limits(&table, "pdf").is_ok());
    }

    #[test]
    fn security_invalid_export_path_creates_no_untrusted_directories() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let base = std::env::temp_dir().join(format!(
            "kgw_op612r49_export_isolation_{}_{}", std::process::id(), stamp
        ));
        let root = base.join("exports");
        std::fs::create_dir_all(&root).unwrap();
        let missing_outside = base.join("outside_new_dir");
        let escaped = missing_outside.join("report.csv");
        assert!(validate_output_path_under_root(&escaped.to_string_lossy(), &root).is_err());
        assert!(!missing_outside.exists(), "invalid path must not create external directory");

        let nested = root.join("not_created");
        assert!(validate_output_path_under_root(
            &nested.join("report.csv").to_string_lossy(), &root
        ).is_err());
        assert!(!nested.exists(), "validation must not create target subdirectories");

        let safe = root.join("safe.csv");
        assert!(validate_output_path_under_root(&safe.to_string_lossy(), &root).is_ok());
        let reserved = root.join("CON.csv");
        assert!(validate_output_path_under_root(&reserved.to_string_lossy(), &root).is_err());
        let alternate_stream = root.join("safe.csv:evil");
        assert!(validate_output_path_under_root(
            &alternate_stream.to_string_lossy(), &root
        ).is_err());

        std::fs::write(&safe, b"synthetic").unwrap();
        assert!(validate_output_path_under_root(&safe.to_string_lossy(), &root).is_ok());
        #[cfg(windows)]
        {
            let outside = base.join("outside_file.csv");
            std::fs::write(&outside, b"protected").unwrap();
            let link = root.join("linked.csv");
            if std::os::windows::fs::symlink_file(&outside, &link).is_ok() {
                assert!(validate_output_path_under_root(
                    &link.to_string_lossy(), &root
                ).is_err());
                assert_eq!(std::fs::read(&outside).unwrap(), b"protected");
            }
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn normalizes_report_type_and_format() {
        assert_eq!(normalize_report_type("tx").unwrap(), "Transactions");
        assert_eq!(normalize_report_type("kcv").unwrap(), "Covenants");
        assert_eq!(normalize_report_type("summary").unwrap(), "Full");
        assert_eq!(normalize_format("HTML").unwrap(), "html");
    }

    #[test]
    fn rejects_unsafe_output_path() {
        let valid_path = default_user_data_dir()
            .expect("user data directory")
            .join("exports")
            .join("report.csv");

        assert!(validate_output_path(valid_path.to_string_lossy().as_ref()).is_ok());
        assert!(validate_output_path("C:\\temp\\report.csv").is_err());
        assert!(validate_output_path("bad && whoami").is_err());
    }

    #[test]
    fn kcv_export_requires_coverage_disclaimer_and_preserves_complete_rows() {
        let mut table=ExportClientTable {
            title:"Kaspa Gateway | Contracts Explorer".into(),
            subtitle:"Loaded source response only".into(),
            headers:vec!["Section","Row","Identifier","Status / Action","Value (sompi)",
                "Time (UTC)","Full source record (JSON)"].into_iter().map(str::to_owned).collect(),
            rows:vec![vec!["Evidence","Warning","","Not complete lineage or independent consensus proof.",
                "","",""].into_iter().map(str::to_owned).collect()],
        };
        assert!(validate_kcv_report_table(&table,"csv").is_ok());
        assert!(validate_kcv_report_table(&table,"html").is_ok());
        assert!(validate_kcv_report_table(&table,"pdf").is_ok());
        table.rows[0][3]="Fully verified!".to_string();
        assert!(validate_kcv_report_table(&table,"csv").is_err());
        table.rows[0][3]="Not complete lineage or independent consensus proof.".to_string();
        table.rows[0].push("accidentally extra".into());
        assert!(validate_kcv_report_table(&table,"csv").is_err());
    }

    #[test]
    fn explorer_pdf_appendix_keeps_full_transaction_ids() {
        let full="a".repeat(64);
        let t=ReportTable {
            title:"Explorer".into(),subtitle:"UTC".into(),
            headers:vec!["Date/Time","Transaction ID","Direction","From Address(es)",
                "To Address(es)","Amount (KAS)","Block Score","timestamp","Type:",
                "Value (USD)","date","Transaction URL","Address URL"]
                .into_iter().map(str::to_owned).collect(),
            rows:vec![vec!["2026-11-07 23:59:59".into(),full.clone(),
                "incoming".into(),"".into(),"".into(),"1.0".into(),
                "1".into(),"1794095999000".into(),"transfer".into(),"0.03".into(),
                "2026-11-07".into(),"".into(),String::new()]],
        };
        let appendix=kgw_pdf_full_txid_appendix_v31(&t).expect("appendix");
        assert_eq!(appendix.rows[0][2],full);
        assert_eq!(appendix.headers.len(),3);
        let pages = kgw_pdf_build_pages_v29(&t);
        assert!(pages.len() >= 2);
        assert!(pages.iter().any(|page| page.ops.iter().any(|op| {
            matches!(op, printpdf::Op::LinkAnnotation { link }
                if link.actions == printpdf::Actions::Uri(format!(
                    "https://explorer.kaspa.org/txs/{full}"
                )))
        })));
        for (index, page) in pages.iter().enumerate() {
            let expected = format!("Page {} / {}", index + 1, pages.len());
            assert!(page.ops.iter().any(|op| match op {
                printpdf::Op::ShowText { items } => items.iter().any(|item| {
                    matches!(item, printpdf::TextItem::Text(s) if s.contains(&expected))
                }),
                _ => false,
            }), "PDF footer page index should be globally consecutive");
        }
    }

    #[test]
    fn op610_pdf_unique_kaspa_address_links_do_not_repeat() {
        let first = "kaspa:qq2avyvncscg5dtsk8u4uwjhlr3799dhaqj8k9y6q5y9hpwfxjy6u00pep7vg";
        let second = "kaspa:qpamkvhgh0kzx50gwvvp5xs8ktmqutcy3dfs9dc3w7lm9rq0zs76vf959mmrp";
        assert!(KaspaAddress::parse(first).is_ok());
        assert!(KaspaAddress::parse(second).is_ok());
        let headers = vec!["Date/Time", "Transaction ID", "Direction", "From Address(es)",
            "To Address(es)", "Amount (KAS)", "Block Score", "timestamp", "Type:",
            "Value (USD)", "date", "Transaction URL", "Address URL"]
            .into_iter().map(str::to_string).collect();
        let make_row = |tx: &str, links: String| {
            vec!["2026-11-07 10:00:00".into(), tx.into(), "incoming".into(),
                "".into(), first.into(), "1".into(), "1".into(), "1794009600000".into(),
                "coinbase".into(), "0.03".into(), "2026-11-07".into(),
                format!("https://explorer.kaspa.org/txs/{tx}"), links]
        };
        let u1=format!("https://explorer.kaspa.org/addresses/{first}");
        let u2=format!("https://explorer.kaspa.org/addresses/{second}");
        let table = ReportTable {
            title:"Explorer".into(), subtitle:"UTC".into(), headers,
            rows:vec![make_row(&"a".repeat(64), format!("{u1} | {u2}")),
                make_row(&"b".repeat(64), format!("{u2} | {u1}"))],
        };
        let appendix=kgw_pdf_unique_address_appendix_v62(&table).expect("address appendix");
        assert_eq!(appendix.rows.len(),2);
        assert_eq!(appendix.headers, vec!["No.", "Full Kaspa Address"]);
        assert_eq!(appendix.rows.iter().map(|r|r[1].as_str()).collect::<BTreeSet<_>>(),
            BTreeSet::from([first,second]));
        let pages=kgw_pdf_build_pages_v29(&table);
        let urls=pages.iter().flat_map(|pg|pg.ops.iter()).filter_map(|op|match op {
            printpdf::Op::LinkAnnotation {link}=>match &link.actions {
                printpdf::Actions::Uri(uri)=>Some(uri.clone()),
                _=>None,
            },_=>None,
        }).collect::<Vec<_>>();
        assert_eq!(urls.iter().filter(|u|u.starts_with("https://explorer.kaspa.org/addresses/")).count(),2);
        assert_eq!(urls.iter().filter(|u|u.starts_with("https://explorer.kaspa.org/txs/")).count(),2);
        assert!(urls.contains(&u1));
        assert!(urls.contains(&u2));
        for address in [first, second] {
            assert!(pages.iter().flat_map(|pg| pg.ops.iter()).any(|op| match op {
                printpdf::Op::ShowText { items } => items.iter().any(|item|
                    matches!(item, printpdf::TextItem::Text(s) if s == address)),
                _ => false,
            }), "Full Kaspa address must be visible, not ellipsized");
        }
        for (i,pg) in pages.iter().enumerate() {
            let footer=format!("Page {} / {}",i+1,pages.len());
            assert!(pg.ops.iter().any(|op|match op {
                printpdf::Op::ShowText{items}=>items.iter().any(|i|
                    matches!(i,printpdf::TextItem::Text(s) if s.contains(&footer))),
                _=>false,
            }));
        }
    }

    #[test]
    fn top_addresses_pdf_preserves_matching_full_references_and_global_pagination() {
        let first = "kaspa:qq2avyvncscg5dtsk8u4uwjhlr3799dhaqj8k9y6q5y9hpwfxjy6u00pep7vg";
        let second = "kaspa:qpamkvhgh0kzx50gwvvp5xs8ktmqutcy3dfs9dc3w7lm9rq0zs76vf959mmrp";
        let prefix = "https://explorer.kaspa.org/addresses/";
        let mut table = ReportTable {
            title: "Top Addresses".into(),
            subtitle: "Isolated pagination and reference regression".into(),
            headers: ["Rank", "Known Name", "Address", "Address URL", "Balance (KAS)", "Value (SAR)"]
                .into_iter().map(str::to_owned).collect(),
            rows: (1..=40).map(|index| {
                let address = if index % 2 == 0 { second } else { first };
                vec![index.to_string(), format!("ROW{index:04}"), address.into(),
                    format!("{prefix}{address}"), "1".into(), "0.1".into()]
            }).collect(),
        };
        let appendix = kgw_pdf_unique_address_appendix_v62(&table).expect("Top Addresses appendix");
        assert_eq!(appendix.headers, vec!["No.", "Full Kaspa Address"]);
        assert_eq!(appendix.rows.len(), 2, "duplicate source addresses have one reference");
        assert_eq!(appendix.rows.iter().map(|row| row[1].as_str()).collect::<BTreeSet<_>>(),
            BTreeSet::from([first, second]));
        let pages = kgw_pdf_build_pages_v29(&table);
        assert!(pages.len() >= 3, "multiple report pages plus reference appendix");
        let urls = pages.iter().flat_map(|page| &page.ops).filter_map(|op| match op {
            printpdf::Op::LinkAnnotation { link } => match &link.actions {
                printpdf::Actions::Uri(uri) => Some(uri.clone()),
                _ => None,
            },
            _ => None,
        }).collect::<Vec<_>>();
        assert_eq!(urls.len(), 2, "exactly the two canonical address links, no tx links");
        for address in [first, second] {
            assert!(urls.contains(&format!("{prefix}{address}")));
            assert!(pages.iter().flat_map(|page| &page.ops).any(|op| match op {
                printpdf::Op::ShowText { items } => items.iter().any(|item|
                    matches!(item, printpdf::TextItem::Text(text) if text == address)),
                _ => false,
            }), "full searchable address text must not be abbreviated");
        }
        for index in 1..=40 {
            let marker = format!("ROW{index:04}");
            let occurrences = pages.iter().flat_map(|page| &page.ops).map(|op| match op {
                printpdf::Op::ShowText { items } => items.iter().filter(|item|
                    matches!(item, printpdf::TextItem::Text(text) if text == &marker)).count(),
                _ => 0,
            }).sum::<usize>();
            assert_eq!(occurrences, 1, "each source row must survive pagination exactly once");
        }
        for (index, page) in pages.iter().enumerate() {
            let footer = format!("Page {} / {}", index + 1, pages.len());
            assert!(page.ops.iter().any(|op| match op {
                printpdf::Op::ShowText { items } => items.iter().any(|item|
                    matches!(item, printpdf::TextItem::Text(text) if text.contains(&footer))),
                _ => false,
            }));
        }
        table.rows = vec![
            vec!["1".into(), "".into(), first.into(), format!("{prefix}{second}"), "1".into(), "1".into()],
            vec!["2".into(), "".into(), first.into(),
                format!("https://explorer.kaspa.org.evil.invalid/addresses/{first}"), "1".into(), "1".into()],
            vec!["3".into(), "".into(), "kaspa:invalid".into(),
                format!("{prefix}kaspa:invalid"), "1".into(), "1".into()],
        ];
        assert!(kgw_pdf_unique_address_appendix_v62(&table).is_none(),
            "mismatched destinations, lookalike hosts and invalid addresses are excluded");
        table.rows.truncate(1);
        table.rows[0][3] = format!("{prefix}{first}");
        table.headers.swap(0, 1);
        assert!(kgw_pdf_unique_address_appendix_v62(&table).is_none(),
            "unrelated or reordered six-column schemas must not opt in");
    }

    #[test]
    fn kcv_pdf_appendix_keeps_full_64_hex_and_outpoint() {
        let id="a".repeat(64);
        let table=ReportTable {
            title:"KCV".into(),subtitle:"Source not proof".into(),
            headers:vec!["Section","Row","Identifier","Status / Action",
                "Value (sompi)","Time (UTC)","Full source record (JSON)"]
                .into_iter().map(str::to_owned).collect(),
            rows:vec![
                vec!["Evidence".into(),"Warning".into(),"".into(),"Not full history".into(),
                    "".into(),"".into(),"".into()],
                vec!["Outputs".into(),"1".into(),format!("{id}:3"),"active".into(),
                    "100000000".into(),"".into(),"{}".into()],
            ],
        };
        let appendix=kgw_pdf_full_txid_appendix_v31(&table).expect("KCV ref appendix");
        assert_eq!(appendix.rows.len(),1);
        assert_eq!(appendix.rows[0][2],format!("{id}:3"));
        assert!(kgw_pdf_build_pages_v29(&table).len()>=2);
    }

    #[test]
    fn kcv_export_real_loaded_fixture_three_native_formats() {
        let Ok(client_json)=std::env::var("KGW_KCV_FIXTURE_CLIENT_TABLE") else {return;};
        let Ok(directory)=std::env::var("KGW_KCV_FIXTURE_EXPORT_DIR") else {return;};
        let root=default_user_data_dir().expect("private data root").join("exports");
        let dest=std::path::PathBuf::from(&directory);
        // Do not permit the fixture gate to be pointed at any live transaction
        // database, production executable or arbitrary output directory.
        assert!(matches!(dest.file_name().and_then(|x|x.to_str()),
            Some("OP527_ISOLATED_KCV_FORMAT_FIXTURES")
                | Some("OP530_ISOLATED_KCV_FORMAT_FIXTURES")));
        assert_eq!(dest.parent(),Some(root.as_path()));
        assert!(!dest.exists(),"never overwrite an existing fixture");
        let bytes=std::fs::read(client_json).expect("fixture from independent WASM");
        let table:ExportClientTable=serde_json::from_slice(&bytes).expect("strict client model");
        std::fs::create_dir_all(&dest).expect("create isolated fixture folder");
        for format in ["csv","html","pdf"] {
            validate_kcv_report_table(&table,format).expect("safe KCV report");
            let path=dest.join(format!("loaded_saved_covenant.{format}"));
            assert!(!path.exists(),"never overwrite a fixture");
            let request=ExportParityRequest {
                report_type:"Covenants".into(),format:format.into(),
                output_path:path.display().to_string(),
                address_filter:None,time_range:"all".into(),limit:10_000,
                locale:Some("en".into()),client_table:Some(table.clone()),
            };
            let result=test_export(request).expect("native export_report");
            assert_eq!(result.rows_exported,table.rows.len());
            assert_eq!(result.output_path,path.display().to_string());
            assert!(result.bytes_written>200);
            let data=std::fs::read(&path).expect("read saved fixture");
            if format=="pdf" {assert!(data.starts_with(b"%PDF-"));}
            if format=="html" {
                let html=String::from_utf8(data.clone()).expect("HTML UTF-8");
                assert!(html.contains("Not complete lineage or independent consensus proof"));
                assert!(html.contains("Full source record (JSON)"));
            }
            if format=="csv" {
                let csv=String::from_utf8(data).expect("CSV UTF-8");
                assert!(csv.contains("Full source record (JSON)"));
            }
        }
    }

    #[test]
    fn kcv_pdf_prints_critical_fields_and_full_query_reference() {
        let query = "a".repeat(64);
        let outpoint = format!("{}:0", "b".repeat(64));
        let make = |section: &str, item: &str, reference: &str, status: &str, amount: &str|
            vec![section.into(), item.into(), reference.into(), status.into(), amount.into(), String::new(), String::new()];
        let table = ReportTable {
            title: "KCV synthetic audit".into(),
            subtitle: "Loaded only".into(),
            headers: ["Section", "Row", "Identifier", "Status / Action", "Value (sompi)", "Time (UTC)", "Full source record (JSON)"].into_iter().map(str::to_owned).collect(),
            rows: vec![
                make("Evidence", "Warning", "", "Not complete lineage or independent consensus proof.", ""),
                make("Evidence", "Query", "", &query, ""),
                make("Evidence", "Verification", "", "NOT_INDEPENDENTLY_VERIFIED", ""),
                make("Source metadata", "snapshot_last_activity_daa", "", "42", ""),
                make("Outputs", "1", &outpoint, "spent", "10"),
                make("Outputs", "2", &format!("{}:0", "c".repeat(64)), "active", "20"),
                make("Evidence", "Source", "", "A saved local source is not live. Its coverage is limited to the verified snapshot. This long synthetic source description must be printed across multiple rows of text without dropping its ending.", ""),
            ],
        };
        let compact = kgw_pdf_compact_table_v6(&table);
        assert_eq!(compact.rows[4][3], "spent; 10 sompi");
        assert_eq!(compact.rows[5][3], "active; 20 sompi");
        let appendix = kgw_pdf_full_txid_appendix_v31(&table).expect("appendix");
        assert_eq!(appendix.rows.len(), 3);
        assert_eq!(appendix.rows[0][2], query);
        assert_eq!(appendix.rows[1][2], outpoint);
        let widths = kgw_pdf_column_widths_v29(&compact.headers);
        let font = kgw_pdf_compact_font_size_v6(&compact.headers);
        let warning_lines = kgw_pdf_kcv_cell_lines_v32("Details", &compact.rows[0][3], widths[3], font);
        assert!(warning_lines.len() >= 2);
        let source_lines = kgw_pdf_kcv_cell_lines_v32("Details", &compact.rows[6][3], widths[3], font);
        assert!(source_lines.len() > 2);
        let pages = kgw_pdf_build_pages_v29(&table);
        let mut shown = Vec::<String>::new();
        for page in &pages {
            for op in &page.ops {
                if let printpdf::Op::ShowText { items } = op {
                    for item in items {
                        if let printpdf::TextItem::Text(text) = item {
                            shown.push(text.clone());
                        }
                    }
                }
            }
        }
        assert!(shown.iter().any(|s| s == "spent; 10 sompi"));
        assert!(shown.iter().any(|s| s == "active; 20 sompi"));
        assert!(shown.iter().any(|s| s == "NOT_INDEPENDENTLY_VERIFIED"));
        for line in warning_lines.iter().chain(source_lines.iter()) {
            assert!(shown.contains(line), "required detail line not rendered: {line}");
        }
        let appendix_widths = kgw_pdf_column_widths_v29(&appendix.headers);
        let query_lines = kgw_pdf_kcv_cell_lines_v32("Full identifier", &query, appendix_widths[2], 8.0);
        assert_eq!(query_lines.join(""), query);
        for line in query_lines {
            assert!(shown.contains(&line), "query line not rendered");
        }
    }

    #[test]
    fn kcv_pdf_long_field_explicitly_marks_bounded_output() {
        let lines = kgw_pdf_kcv_cell_lines_v32("Details", &"word ".repeat(1000), 110.0, 8.0);
        assert!(lines.len() <= KGW_KCV_MAX_CELL_LINES);
        assert!(lines.join(" ").contains("[Full value in CSV/HTML]"));
    }

    #[test]
    fn kcv_pdf_is_readable_and_explicitly_bounded() {
        let t=ReportTable {
            title:"KCV source".into(),subtitle:"raw response".into(),
            headers:vec!["Section","Row","Identifier","Status / Action",
                "Value (sompi)","Time (UTC)","Full source record (JSON)"]
                .into_iter().map(str::to_owned).collect(),
            rows:vec![
                vec!["Evidence".into(),"Warning".into(),"".into(),
                    "Not complete lineage or independent consensus proof.".into(),
                    "".into(),"".into(),"".into()],
                vec!["Outputs".into(),"1".into(),"f".repeat(64),
                    "active".into(),"1000".into(),"".into(),"{}".into()],
            ],
        };
        let compact=kgw_pdf_compact_table_v6(&t);
        assert_eq!(compact.headers,vec!["Section","Item","Reference","Details"]);
        assert_eq!(compact.rows.len(),2);
        assert!(compact.subtitle.contains("not independent consensus proof"));
        assert!(compact.rows[0][3].contains("NOT full history"));
        assert!(kgw_pdf_compact_font_size_v6(&compact.headers)>=7.0);
        assert_eq!(compact.rows[1][2],"f".repeat(64));
    }

    #[test]
    fn explorer_real_67_rows_native_three_formats_isolated() {
        let Ok(client_json)=std::env::var("KGW_EXPLORER_FIXTURE_CLIENT_TABLE") else {return;};
        let Ok(directory)=std::env::var("KGW_EXPLORER_FIXTURE_EXPORT_DIR") else {return;};
        let root=default_user_data_dir().expect("private data root").join("exports");
        let dest=std::path::PathBuf::from(directory);
        assert_eq!(dest.file_name().and_then(|x|x.to_str()),
            Some("OP535_ISOLATED_EXPLORER_REPORTS"));
        assert_eq!(dest.parent(),Some(root.as_path()));
        assert!(!dest.exists(),"do not overwrite existing explorer fixture");
        let bytes=std::fs::read(client_json).expect("read semantic fixture");
        let table:ExportClientTable=serde_json::from_slice(&bytes).expect("schema");
        assert_eq!(table.headers.len(),13);
        assert_eq!(table.rows.len(),67);
        std::fs::create_dir_all(&dest).expect("create isolated dir");
        for format in ["csv","html","pdf"] {
            let file=dest.join(format!("explorer_2026_11_07_utc.{format}"));
            assert!(!file.exists());
            let request=ExportParityRequest{
                report_type:"ExplorerTransactions".into(),format:format.into(),
                output_path:file.display().to_string(),
                address_filter:None,time_range:"all".into(),limit:100_000,
                locale:Some("en".into()),client_table:Some(table.clone()),
            };
            let output=test_export(request).expect("native explorer file");
            assert_eq!(output.rows_exported,67);
            let body=std::fs::read(&file).expect("read generated file");
            if format=="pdf"{assert!(body.starts_with(b"%PDF-"));}
            if format=="html"{assert!(String::from_utf8_lossy(&body).contains("Transaction ID"));}
            if format=="csv"{assert!(String::from_utf8_lossy(&body).contains("Transaction URL"));}
        }
    }

    #[test]
    fn full_transaction_id_pdf_appendix_never_abbreviates_ids() {
        let id="a".repeat(64);
        assert_eq!(kgw_display_cell_v5("Full Transaction ID",&id),id);
        assert_ne!(kgw_display_cell_v5("Transaction ID",&id),id);
        let entry=vec!["1".to_string(),"2026-11-07 23:59:59".into(),id.clone()];
        let headers=vec!["No.".into(),"Date/Time (UTC)".into(),
            "Full Transaction ID".into()];
        let widths=kgw_pdf_column_widths_v29(&headers);
        let value=kgw_display_cell_v5(&headers[2],&entry[2]);
        let lines=kgw_pdf_wrap_text_v30(&value,widths[2]-3.0,5.05);
        assert!(lines.len()<=2,"64-hex TXID must fit without ellipsis");
        assert_eq!(lines.join(""),id);
    }

    #[test]
    fn csv_metadata_stays_in_one_cell_and_controls_are_literal() {
        let mut output = String::new();
        kgw_export_csv_write_comment_v13(&mut output, None, "Report,=1+2");
        assert_eq!(output, "\"# Report,=1+2\"\n");
        assert_eq!(csv_cell(" \t=1+2"), "\"' \t=1+2\"");
        assert_eq!(csv_cell("ordinary name"), "\"ordinary name\"");
    }

    #[test]
    fn csv_cell_blocks_formula_injection() {
        assert_eq!(csv_cell("=cmd"), "\"'=cmd\"");
    }
}
