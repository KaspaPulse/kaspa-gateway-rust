//! OP612R13: test-build-only transaction HTTP endpoint isolation.
//! Not part of default/production builds. No DNS, proxy or global API substitution.
use std::path::{Path, PathBuf};

const ARM: &str = "OP612R13_ISOLATED_LOOPBACK_HTTP_ONLY";
const MARKER: &str = "OP612R13_FIXTURE_DO_NOT_USE_WITH_PRODUCTION_DATA\n";
const FIXTURE_NAME: &str = "OP612R13_ISOLATED_DATA_ROOT";

pub fn validate_loopback_url(raw: &str) -> Result<String, String> {
    let digits = raw
        .strip_prefix("http://127.0.0.1:")
        .ok_or("OP612R13 fail-closed: ONLY literal http://127.0.0.1:<port>")?;
    if digits.is_empty() || digits.len() > 5 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err("OP612R13 fail-closed: invalid numeric loopback port".into());
    }
    let port = digits
        .parse::<u16>()
        .map_err(|_| "OP612R13 fail-closed: invalid loopback port")?;
    if port == 0 {
        return Err("OP612R13 fail-closed: port zero is not permitted".into());
    }
    Ok(raw.to_owned())
}

pub fn validate_data_root(actual: &Path, expected: &Path) -> Result<(), String> {
    if expected.file_name().and_then(|s| s.to_str()) != Some(FIXTURE_NAME) {
        return Err("OP612R13 fail-closed: wrong fixture root name".into());
    }
    let original_parent = expected
        .parent()
        .ok_or("OP612R13 fail-closed: fixture root has no parent")?
        .canonicalize()
        .map_err(|_| "OP612R13 fail-closed: fixture parent missing")?;
    let expected = expected
        .canonicalize()
        .map_err(|_| "OP612R13 fail-closed: expected isolated root missing")?;
    let actual = actual
        .canonicalize()
        .map_err(|_| "OP612R13 fail-closed: actual isolated root missing")?;
    if actual != expected {
        return Err("OP612R13 fail-closed: active data root is not isolated fixture root".into());
    }
    // Deny symlink/junction redirects from the fixture directory into real data.
    if expected.parent() != Some(original_parent.as_path()) {
        return Err("OP612R13 fail-closed: fixture data root redirection denied".into());
    }
    let marker = expected.join("OP612R13_TEST_ONLY.guard");
    let value = std::fs::read_to_string(marker)
        .map_err(|_| "OP612R13 fail-closed: fixture guard marker missing")?;
    if value != MARKER {
        return Err("OP612R13 fail-closed: fixture guard marker mismatch".into());
    }
    Ok(())
}

pub fn vetted_fixture_url_from_environment() -> Result<String, String> {
    if std::env::var("KGW_OP612R13_ARM").ok().as_deref() != Some(ARM) {
        return Err("OP612R13 fail-closed: explicit isolated test arm absent".into());
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let stage = manifest
        .ancestors()
        .nth(4)
        .ok_or("OP612R13 fail-closed: build root is not valid")?;
    if stage.file_name().and_then(|s| s.to_str()) != Some("KGW-R26-Migration-Stage") {
        return Err("OP612R13 fail-closed: unexpected stage directory".into());
    }
    let expected = stage
        .join("R26_EXPORT_DEEP_AUDIT_OP520_20261108")
        .join(FIXTURE_NAME);
    let actual = std::env::var_os("KASPA_GATEWAY_DATA_DIR")
        .map(PathBuf::from)
        .ok_or("OP612R13 fail-closed: isolated KASPA_GATEWAY_DATA_DIR missing")?;
    validate_data_root(&actual, &expected)?;
    let raw = std::env::var("KGW_OP612R13_HTTP_URL")
        .map_err(|_| "OP612R13 fail-closed: explicit HTTP fixture URL missing")?;
    validate_loopback_url(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn literal_loopback_valid() {
        assert_eq!(
            validate_loopback_url("http://127.0.0.1:45455").unwrap(),
            "http://127.0.0.1:45455"
        );
    }
    #[test]
    fn valid_min_port() {
        assert!(validate_loopback_url("http://127.0.0.1:1").is_ok());
    }
    #[test]
    fn valid_max_port() {
        assert!(validate_loopback_url("http://127.0.0.1:65535").is_ok());
    }
    #[test]
    fn zero_denied() {
        assert!(validate_loopback_url("http://127.0.0.1:0").is_err());
    }
    #[test]
    fn overflow_denied() {
        assert!(validate_loopback_url("http://127.0.0.1:65536").is_err());
    }
    #[test]
    fn missing_port_denied() {
        assert!(validate_loopback_url("http://127.0.0.1:").is_err());
    }
    #[test]
    fn remote_ipv4_denied() {
        assert!(validate_loopback_url("http://192.168.8.1:45455").is_err());
    }
    #[test]
    fn public_api_denied() {
        assert!(validate_loopback_url("https://api.kaspa.org").is_err());
    }
    #[test]
    fn alternate_loopback_denied() {
        assert!(validate_loopback_url("http://localhost:45455").is_err());
    }
    #[test]
    fn tls_denied() {
        assert!(validate_loopback_url("https://127.0.0.1:45455").is_err());
    }
    #[test]
    fn suffix_path_denied() {
        assert!(validate_loopback_url("http://127.0.0.1:45455/api").is_err());
    }
    #[test]
    fn query_denied() {
        assert!(validate_loopback_url("http://127.0.0.1:45455/?x=1").is_err());
    }
    #[test]
    fn newlines_denied() {
        assert!(validate_loopback_url("http://127.0.0.1:45455\n").is_err());
    }
    fn test_fixture_area() -> PathBuf {
        use std::time::{SystemTime, UNIX_EPOCH};
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("op612r13-fixture-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(base.join(FIXTURE_NAME)).unwrap();
        base
    }
    #[test]
    fn exact_isolated_fixture_with_marker_accepted() {
        let base = test_fixture_area();
        let fixture = base.join(FIXTURE_NAME);
        std::fs::write(fixture.join("OP612R13_TEST_ONLY.guard"), MARKER).unwrap();
        let outcome = validate_data_root(&fixture, &fixture);
        std::fs::remove_dir_all(&base).unwrap();
        assert!(outcome.is_ok(), "{outcome:?}");
    }
    #[test]
    fn missing_guard_marker_denied() {
        let base = test_fixture_area();
        let fixture = base.join(FIXTURE_NAME);
        let outcome = validate_data_root(&fixture, &fixture);
        std::fs::remove_dir_all(&base).unwrap();
        assert!(outcome.is_err());
    }
    #[test]
    fn incorrect_guard_marker_denied() {
        let base = test_fixture_area();
        let fixture = base.join(FIXTURE_NAME);
        std::fs::write(fixture.join("OP612R13_TEST_ONLY.guard"), "invalid").unwrap();
        let outcome = validate_data_root(&fixture, &fixture);
        std::fs::remove_dir_all(&base).unwrap();
        assert!(outcome.is_err());
    }
    #[test]
    fn different_data_root_denied() {
        let base = test_fixture_area();
        let fixture = base.join(FIXTURE_NAME);
        std::fs::write(fixture.join("OP612R13_TEST_ONLY.guard"), MARKER).unwrap();
        let other = base.join("live-data");
        std::fs::create_dir_all(&other).unwrap();
        let outcome = validate_data_root(&other, &fixture);
        std::fs::remove_dir_all(&base).unwrap();
        assert!(outcome.is_err());
    }
    #[test]
    fn no_root_denied() {
        assert!(
            validate_data_root(
                Path::new("C:/definitely-nonexistent"),
                Path::new("C:/definitely-nonexistent/OP612R13_ISOLATED_DATA_ROOT")
            )
            .is_err()
        );
    }
}
