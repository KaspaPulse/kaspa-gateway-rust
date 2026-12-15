//! Read-only diagnostics for Cargo native build-script cache prerequisites.
//! The report is not a substitute for Cargo's own fingerprint decision, and
//! never authorizes linking an archive or edits build artifacts/timestamps.
use serde::Serialize;
use serde_json::Value;
use std::{
    fs,
    path::{Component, Path, PathBuf},
    time::SystemTime,
};

const MARKER: &str = "run-build-script-build-script-build";
const MAX_METADATA_BYTES: u64 = 4 * 1024 * 1024;
const MAX_INPUTS: usize = 200_000;

#[derive(Debug, Serialize)]
pub(crate) struct Report {
    unit: String,
    archive_bytes: u64,
    fingerprint_present: bool,
    tracked_files: usize,
    newer_inputs: usize,
    examples: Vec<String>,
    reasons: Vec<&'static str>,
    outcome: &'static str,
}

fn archive_name(unit: &str) -> Option<&'static str> {
    let (name, suffix) = unit.rsplit_once('-')?;
    if suffix.len() != 16 || !suffix.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    match name {
        "libduckdb-sys" => Some("duckdb.lib"),
        "librocksdb-sys" => Some("rocksdb.lib"),
        _ => None,
    }
}

fn ordinary_metadata(path: &Path) -> Result<fs::Metadata, String> {
    let md = fs::symlink_metadata(path)
        .map_err(|e| format!("cannot inspect {}: {e}", path.display()))?;
    if md.file_type().is_symlink() {
        return Err(format!("refusing symlink {}", path.display()));
    }
    Ok(md)
}

fn regular(path: &Path) -> Result<fs::Metadata, String> {
    let md = ordinary_metadata(path)?;
    if !md.is_file() {
        return Err(format!("expected regular file {}", path.display()));
    }
    Ok(md)
}

fn relative(raw: &str) -> Result<PathBuf, String> {
    // Windows Cargo output is also inspected from WSL. Only relative paths
    // below the explicitly supplied package root are permitted.
    let normal = raw.replace('\\', "/");
    if normal.is_empty() || normal.starts_with('/') || normal.contains(':') {
        return Err("invalid Cargo metadata relative path".into());
    }
    let p = PathBuf::from(normal);
    if p.components()
        .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err("unsafe Cargo metadata path component".into());
    }
    Ok(p)
}

fn marker_valid(bytes: &[u8]) -> bool {
    bytes.len() == 16 && bytes.iter().all(u8::is_ascii_hexdigit)
}

#[derive(Default)]
struct Inputs {
    files: usize,
    newer: usize,
    examples: Vec<String>,
}

fn inspect_inputs(
    package: &Path,
    rel: &Path,
    cutoff: SystemTime,
    inputs: &mut Inputs,
) -> Result<(), String> {
    let path = package.join(rel);
    let md = ordinary_metadata(&path)?;
    let canonical = path.canonicalize().map_err(|e| e.to_string())?;
    if !canonical.starts_with(package) {
        return Err("Cargo input resolves outside package root".into());
    }
    if md.is_dir() {
        for item in fs::read_dir(&path).map_err(|e| e.to_string())? {
            let item = item.map_err(|e| e.to_string())?;
            inspect_inputs(package, &rel.join(item.file_name()), cutoff, inputs)?;
        }
    } else if md.is_file() {
        inputs.files += 1;
        if inputs.files > MAX_INPUTS {
            return Err("native input scan limit exceeded".into());
        }
        let time = md.modified().map_err(|e| e.to_string())?;
        if time > cutoff {
            inputs.newer += 1;
            if inputs.examples.len() < 8 {
                inputs.examples.push(rel.to_string_lossy().into_owned());
            }
        }
    } else {
        return Err("native input is not a regular file or directory".into());
    }
    Ok(())
}

pub(crate) fn audit(target: &Path, unit: &str, package: &Path) -> Result<Report, String> {
    let archive = archive_name(unit).ok_or("unsupported native cache unit")?;
    let package = package.canonicalize().map_err(|e| e.to_string())?;
    if !ordinary_metadata(&package)?.is_dir() {
        return Err("package root must be a directory".into());
    }
    let fp = target.join("debug").join(".fingerprint").join(unit);
    let build = target.join("debug").join("build").join(unit);
    let archive_path = build.join("out").join(archive);
    let marker_path = fp.join(MARKER);
    let metadata_path = fp.join(format!("{MARKER}.json"));
    let output_path = build.join("output");
    let invocation_path = build.join("invoked.timestamp");

    let archive_bytes = match fs::symlink_metadata(&archive_path) {
        Ok(_) => regular(&archive_path)?.len(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
        Err(e) => return Err(e.to_string()),
    };
    let fingerprint_present = match fs::symlink_metadata(&marker_path) {
        Ok(_) if regular(&marker_path)?.len() == 16 => {
            marker_valid(&fs::read(&marker_path).map_err(|e| e.to_string())?)
        }
        Ok(_) => false,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.to_string()),
    };
    let mut reasons = Vec::new();
    if archive_bytes == 0 {
        reasons.push("archive_missing_or_empty");
    }
    if !fingerprint_present {
        reasons.push("fingerprint_missing_or_incomplete");
    }

    let mut inputs = Inputs::default();
    // Missing metadata means there is no evidence from which to judge a
    // prior cache. It does not imply source integrity or build failure.
    if !metadata_path.exists() || !output_path.exists() {
        reasons.push("prior_build_metadata_missing");
    } else {
        if regular(&metadata_path)?.len() > MAX_METADATA_BYTES {
            return Err("native fingerprint JSON exceeds limit".into());
        }
        let data: Value =
            serde_json::from_slice(&fs::read(&metadata_path).map_err(|e| e.to_string())?)
                .map_err(|e| format!("invalid native fingerprint JSON: {e}"))?;
        let cutoff = regular(&output_path)?
            .modified()
            .map_err(|e| e.to_string())?;
        if invocation_path.exists()
            && regular(&invocation_path)?
                .modified()
                .map_err(|e| e.to_string())?
                > cutoff
            && !fingerprint_present
        {
            reasons.push("later_invocation_without_completed_fingerprint");
        }
        let expected = PathBuf::from("debug")
            .join("build")
            .join(unit)
            .join("output");
        let local = data
            .get("local")
            .and_then(Value::as_array)
            .ok_or("missing Cargo local fingerprint array")?;
        let mut paths = std::collections::BTreeSet::new();
        for rule in local {
            if let Some(rule) = rule.get("RerunIfChanged") {
                let recorded = rule
                    .get("output")
                    .and_then(Value::as_str)
                    .ok_or("missing Cargo output path")?;
                if relative(recorded)? != expected {
                    return Err("Cargo output path does not match requested unit".into());
                }
                let list = rule
                    .get("paths")
                    .and_then(Value::as_array)
                    .ok_or("missing Cargo rerun paths")?;
                for entry in list {
                    paths.insert(relative(entry.as_str().ok_or("invalid Cargo rerun path")?)?);
                }
            }
        }
        if paths.is_empty() {
            return Err("no explicit Cargo source dependencies recorded".into());
        }
        for path in paths {
            inspect_inputs(&package, &path, cutoff, &mut inputs)?;
        }
        if inputs.files == 0 {
            return Err("no regular native source inputs were found".into());
        }
        if inputs.newer > 0 {
            reasons.push("tracked_source_newer_than_prior_build");
        }
    }
    let outcome = if reasons.is_empty() {
        "prerequisites_present_cargo_decides"
    } else {
        "cold_build_required_or_cache_unverified"
    };
    Ok(Report {
        unit: unit.to_owned(),
        archive_bytes,
        fingerprint_present,
        tracked_files: inputs.files,
        newer_inputs: inputs.newer,
        examples: inputs.examples,
        reasons,
        outcome,
    })
}

pub(crate) fn run(target: &Path, unit: &str, package: &Path) -> Result<bool, String> {
    let report = audit(target, unit, package)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    Ok(report.reasons.is_empty())
}

#[derive(Debug, Serialize)]
struct ModeReport {
    #[serde(flatten)]
    cache: Report,
    mode: String,
    mode_verified: bool,
    matching_library_units: Vec<String>,
}

// Cargo check and build can have different build-script units even with
// identical feature sets. Correlate the actual dependency fingerprint to
// the prior library artifact; a file name or an archive alone is insufficient.
fn matching_mode_units(target: &Path, unit: &str, mode: &str) -> Result<Vec<String>, String> {
    let package = unit.rsplit_once('-').ok_or("invalid unit")?.0;
    archive_name(unit).ok_or("unsupported native cache unit")?;
    if !matches!(mode, "check" | "build") {
        return Err("native cache mode must be check or build".into());
    }
    let crate_name = package.replace('-', "_");
    let debug = target.join("debug");
    let fp = debug.join(".fingerprint");
    let marker = fp.join(unit).join(MARKER);
    if !marker.exists() || regular(&marker)?.len() != 16 {
        return Ok(Vec::new());
    }
    let marker = fs::read(&marker).map_err(|e| e.to_string())?;
    if !marker_valid(&marker) {
        return Ok(Vec::new());
    }
    let mut matched = Vec::new();
    let mut candidates = 0;
    for entry in fs::read_dir(&fp).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "non-UTF8 cache unit")?;
        if archive_name(&name).is_none() || name.rsplit_once('-').map(|p| p.0) != Some(package) {
            continue;
        }
        candidates += 1;
        if candidates > 256 {
            return Err("too many native cache candidates".into());
        }
        let dir = entry.path();
        if !ordinary_metadata(&dir)?.is_dir() {
            return Err("invalid cache unit directory".into());
        }
        let lib_marker = dir.join(format!("lib-{crate_name}"));
        let metadata = dir.join(format!("lib-{crate_name}.json"));
        if !lib_marker.exists() || !metadata.exists() {
            continue;
        }
        if regular(&lib_marker)?.len() != 16
            || !marker_valid(&fs::read(&lib_marker).map_err(|e| e.to_string())?)
        {
            continue;
        }
        if regular(&metadata)?.len() > MAX_METADATA_BYTES {
            return Err("library metadata exceeds limit".into());
        }
        let suffix = name.rsplit_once('-').unwrap().1;
        let rmeta = debug
            .join("deps")
            .join(format!("lib{crate_name}-{suffix}.rmeta"));
        let rlib = debug
            .join("deps")
            .join(format!("lib{crate_name}-{suffix}.rlib"));
        if !rmeta.exists() || regular(&rmeta)?.len() == 0 {
            continue;
        }
        let has_rlib = rlib.exists() && regular(&rlib)?.len() > 0;
        if (mode == "build" && !has_rlib) || (mode == "check" && rlib.exists()) {
            continue;
        }
        let data: Value = serde_json::from_slice(&fs::read(&metadata).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        let dependencies = data
            .get("deps")
            .and_then(Value::as_array)
            .ok_or("library fingerprint missing deps")?;
        let references: Vec<_> = dependencies
            .iter()
            .filter(|dep| dep.get(1).and_then(Value::as_str) == Some("build_script_build"))
            .collect();
        if references.len() != 1 {
            return Err("ambiguous build-script dependency fingerprint".into());
        }
        let hash = references[0]
            .get(3)
            .and_then(Value::as_u64)
            .ok_or("invalid build-script fingerprint number")?;
        let hex = hash
            .to_le_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        if marker == hex.as_bytes() {
            matched.push(name);
        }
    }
    matched.sort();
    Ok(matched)
}

fn audit_mode(target: &Path, unit: &str, package: &Path, mode: &str) -> Result<ModeReport, String> {
    let mut cache = audit(target, unit, package)?;
    let matching_library_units = matching_mode_units(target, unit, mode)?;
    let mode_verified = matching_library_units.len() == 1;
    if !mode_verified {
        cache
            .reasons
            .push("requested_mode_library_fingerprint_unverified");
        cache.outcome = "cold_build_required_or_cache_unverified";
    }
    Ok(ModeReport {
        cache,
        mode: mode.to_owned(),
        mode_verified,
        matching_library_units,
    })
}

pub(crate) fn run_mode(
    target: &Path,
    unit: &str,
    package: &Path,
    mode: &str,
) -> Result<bool, String> {
    let report = audit_mode(target, unit, package, mode)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
    );
    Ok(report.cache.reasons.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs::FileTimes,
        time::{Duration, UNIX_EPOCH},
    };

    const UNIT: &str = "libduckdb-sys-0123456789abcdef";

    struct Fixture {
        _root: tempfile::TempDir,
        target: PathBuf,
        package: PathBuf,
        fp: PathBuf,
        build: PathBuf,
    }
    fn stamp(path: &Path, secs: u64) {
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(secs)))
            .unwrap();
    }
    impl Fixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let target = root.path().join("target");
            let package = root.path().join("package");
            let fp = target.join("debug/.fingerprint").join(UNIT);
            let build = target.join("debug/build").join(UNIT);
            fs::create_dir_all(&fp).unwrap();
            fs::create_dir_all(build.join("out")).unwrap();
            fs::create_dir_all(package.join("src")).unwrap();
            fs::write(package.join("src/input"), b"source").unwrap();
            stamp(&package.join("src/input"), 100);
            fs::write(build.join("output"), b"cargo output").unwrap();
            stamp(&build.join("output"), 200);
            fs::write(build.join("invoked.timestamp"), b"prior invocation").unwrap();
            stamp(&build.join("invoked.timestamp"), 200);
            fs::write(build.join("out/duckdb.lib"), b"archive fixture").unwrap();
            fs::write(fp.join(MARKER), b"0123456789abcdef").unwrap();
            let f = Self {
                _root: root,
                target,
                package,
                fp,
                build,
            };
            f.metadata("src/input");
            f
        }
        fn metadata(&self, path: &str) {
            fs::write(self.fp.join(format!("{MARKER}.json")), serde_json::json!({
                "local": [{"RerunIfChanged":{"output":format!("debug\\build\\{UNIT}\\output"),"paths":[path]}}]
            }).to_string()).unwrap();
        }
        fn audit(&self) -> Result<Report, String> {
            audit(&self.target, UNIT, &self.package)
        }
    }

    #[test]
    fn complete_marker_and_older_inputs_are_only_prerequisites() {
        let f = Fixture::new();
        let r = f.audit().unwrap();
        assert!(r.reasons.is_empty());
        assert_eq!(r.outcome, "prerequisites_present_cargo_decides");
        assert_eq!(r.tracked_files, 1);
    }

    #[test]
    fn existing_archive_does_not_make_interrupted_build_fresh() {
        let f = Fixture::new();
        fs::write(f.fp.join(MARKER), b"").unwrap();
        stamp(&f.build.join("invoked.timestamp"), 300);
        let r = f.audit().unwrap();
        assert!(r.archive_bytes > 0);
        assert!(r.reasons.contains(&"fingerprint_missing_or_incomplete"));
        assert!(
            r.reasons
                .contains(&"later_invocation_without_completed_fingerprint")
        );
    }

    #[test]
    fn newer_checkout_input_is_detected_without_modifying_it() {
        let f = Fixture::new();
        let path = f.package.join("src/input");
        stamp(&path, 300);
        let before = fs::metadata(&path).unwrap().modified().unwrap();
        let r = f.audit().unwrap();
        assert_eq!(r.newer_inputs, 1);
        assert!(r.reasons.contains(&"tracked_source_newer_than_prior_build"));
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn missing_metadata_and_missing_archive_are_not_success() {
        let f = Fixture::new();
        fs::remove_file(f.fp.join(format!("{MARKER}.json"))).unwrap();
        fs::remove_file(f.build.join("out/duckdb.lib")).unwrap();
        let r = f.audit().unwrap();
        assert!(r.reasons.contains(&"prior_build_metadata_missing"));
        assert!(r.reasons.contains(&"archive_missing_or_empty"));
    }

    #[test]
    fn rejects_path_escape_and_unsupported_unit() {
        let f = Fixture::new();
        f.metadata("../outside");
        assert!(f.audit().is_err());
        assert!(audit(&f.target, "../libduckdb-sys-0123456789abcdef", &f.package).is_err());
        assert!(relative("C:\\secret").is_err());
    }

    #[test]
    fn directory_dependencies_are_scanned() {
        let f = Fixture::new();
        f.metadata("src/");
        fs::write(f.package.join("src/new"), b"new").unwrap();
        stamp(&f.package.join("src/new"), 300);
        let r = f.audit().unwrap();
        assert_eq!(r.tracked_files, 2);
        assert_eq!(r.newer_inputs, 1);
    }

    fn mode_library(f: &Fixture, suffix: &str, build: bool, dep: u64) {
        let dir = f
            .target
            .join("debug/.fingerprint")
            .join(format!("libduckdb-sys-{suffix}"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("lib-libduckdb_sys"), b"0123456789abcdef").unwrap();
        fs::write(
            dir.join("lib-libduckdb_sys.json"),
            serde_json::json!({"deps":[[0,"build_script_build",false,dep]]}).to_string(),
        )
        .unwrap();
        let deps = f.target.join("debug/deps");
        fs::create_dir_all(&deps).unwrap();
        fs::write(
            deps.join(format!("liblibduckdb_sys-{suffix}.rmeta")),
            b"meta",
        )
        .unwrap();
        if build {
            fs::write(
                deps.join(format!("liblibduckdb_sys-{suffix}.rlib")),
                b"library",
            )
            .unwrap();
        }
    }

    #[test]
    fn cache_modes_require_matching_completed_library_artifact() {
        let f = Fixture::new();
        let dep = u64::from_le_bytes([1, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef]);
        mode_library(&f, "aaaaaaaaaaaaaaaa", false, dep);
        mode_library(&f, "bbbbbbbbbbbbbbbb", true, dep.wrapping_add(1));
        assert!(
            audit_mode(&f.target, UNIT, &f.package, "check")
                .unwrap()
                .mode_verified
        );
        let build = audit_mode(&f.target, UNIT, &f.package, "build").unwrap();
        assert!(!build.mode_verified);
        assert!(
            build
                .cache
                .reasons
                .contains(&"requested_mode_library_fingerprint_unverified")
        );
        mode_library(&f, "bbbbbbbbbbbbbbbb", true, dep);
        assert!(
            audit_mode(&f.target, UNIT, &f.package, "build")
                .unwrap()
                .mode_verified
        );
        fs::write(f.fp.join(MARKER), b"").unwrap();
        assert!(
            !audit_mode(&f.target, UNIT, &f.package, "build")
                .unwrap()
                .mode_verified
        );
    }

    #[test]
    fn duplicate_matching_library_units_fail_closed() {
        let f = Fixture::new();
        let dep = u64::from_le_bytes([1, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef]);
        mode_library(&f, "aaaaaaaaaaaaaaaa", true, dep);
        mode_library(&f, "bbbbbbbbbbbbbbbb", true, dep);
        let report = audit_mode(&f.target, UNIT, &f.package, "build").unwrap();
        assert_eq!(report.matching_library_units.len(), 2);
        assert!(!report.mode_verified);
    }

    #[test]
    fn malformed_fingerprint_is_not_a_valid_marker() {
        let f = Fixture::new();
        fs::write(f.fp.join(MARKER), b"xxxxxxxxxxxxxxxx").unwrap();
        assert!(!f.audit().unwrap().fingerprint_present);
    }

    #[test]
    fn rejects_wrong_output_and_empty_dependency_list() {
        let f = Fixture::new();
        let p = f.fp.join(format!("{MARKER}.json"));
        fs::write(&p, br#"{"local":[{"RerunIfChanged":{"output":"debug/build/other/output","paths":["src/input"]}}]}"#).unwrap();
        assert!(f.audit().is_err());
        fs::write(&p, br#"{"local":[]}"#).unwrap();
        assert!(f.audit().is_err());
    }
}
