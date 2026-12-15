//! Read-only binding of the hardened mainline path-patched tree.
//! A matching source inventory is not a signed provenance attestation or
//! a runtime/release qualification.
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub(crate) const ROOT: &str = "vendor/rusty-kaspa-mainline-hardened";
const PATCH_HEADER: &str = "[patch.\"https://github.com/kaspanet/rusty-kaspa.git\"]";
const MAX_FILES: usize = 20_000;
const MAX_FILE: u64 = 32 * 1024 * 1024;
const MAX_BYTES: u64 = 128 * 1024 * 1024;

fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing vendor field {key}"))
}
fn valid_hash(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn safe_relative(s: &str) -> bool {
    !s.is_empty()
        && !s.contains(['\\', ':', '\0'])
        && s.split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

const TN13_ROOT: &str = "vendor/kaspa-stratum-bridge-tn13";
const BRIDGE: &str = "kaspa-stratum-bridge";
const TN13_PATCH: &str = r#"kaspa-stratum-bridge-tn13 = { package = "kaspa-stratum-bridge", path = "vendor/kaspa-stratum-bridge-tn13" }"#;

fn tn13_header(manifest: &Value) -> Result<&Value, String> {
    let v = &manifest["tn13Bridge"];
    if text(v, "root")? != TN13_ROOT
        || text(v, "package")? != BRIDGE
        || text(v, "version")? != "2.0.1"
        || v["baseRev"] != manifest["networks"]["testnet13"]["rev"]
        || !valid_hash(text(v, "baseRev")?, 40)
        || !valid_hash(text(v, "sha256")?, 64)
        || !valid_hash(text(v, "upstreamPatchSha256")?, 64)
        || !v["files"]
            .as_u64()
            .is_some_and(|n| n > 0 && n <= MAX_FILES as u64)
    {
        return Err("invalid TN13 bridge inventory".into());
    }
    Ok(v)
}

pub(crate) fn verify_tn13_bridge(root: &Path, manifest: &Value) -> Result<Value, String> {
    let v = tn13_header(manifest)?;
    let parent = fs::symlink_metadata(root.join("vendor")).map_err(|e| e.to_string())?;
    if !parent.is_dir() || linked(&parent) {
        return Err("invalid vendor parent".into());
    }
    let dir = root.join(TN13_ROOT);
    let (files, digest) = snapshot(&dir)?;
    if v["files"].as_u64() != Some(files as u64) || v["sha256"].as_str() != Some(&digest) {
        return Err("TN13 bridge source digest mismatch".into());
    }
    let cargo = fs::read_to_string(dir.join("Cargo.toml")).map_err(|e| e.to_string())?;
    let package = cargo
        .split("[package]")
        .nth(1)
        .and_then(|s| s.split("\n[").next())
        .ok_or("missing TN13 package table")?;
    if !package
        .lines()
        .any(|s| s.trim() == r#"name = "kaspa-stratum-bridge""#)
        || !package.lines().any(|s| s.trim() == r#"version = "2.0.1""#)
    {
        return Err("TN13 bridge package mismatch".into());
    }
    let pin = format!("rev = \"{}\"", text(v, "baseRev")?);
    let mut count = 0;
    for dep in cargo
        .lines()
        .filter(|line| line.starts_with("kaspa-") || line.starts_with("kaspad ="))
    {
        if !dep.contains(&pin)
            || !dep.contains(r#"version = "=2.0.1""#)
            || !dep.contains(r#"git = "https://github.com/kaspanet/rusty-kaspa.git""#)
        {
            return Err("TN13 bridge dependency pin mismatch".into());
        }
        count += 1;
    }
    if count != 12 {
        return Err("TN13 bridge dependency count mismatch".into());
    }
    Ok(
        json!({"status":"source-inventory-match","files":files,"sha256":digest,"packages":1,"baseRev":v["baseRev"],"releaseQualified":false}),
    )
}

pub(crate) fn paths(manifest: &Value, workspace: &str) -> Result<BTreeMap<String, String>, String> {
    let v = manifest.get("vendor").ok_or("missing vendor inventory")?;
    if text(v, "root")? != ROOT
        || text(v, "version")? != "2.1.0"
        || text(v, "baseRev")?
            != manifest["networks"]["mainnet"]["rev"]
                .as_str()
                .unwrap_or("")
        || !valid_hash(text(v, "sha256")?, 64)
        || !valid_hash(text(v, "gitTree")?, 40)
        || !v
            .get("files")
            .and_then(Value::as_u64)
            .is_some_and(|n| n > 0 && n <= MAX_FILES as u64)
    {
        return Err("invalid vendor inventory header".into());
    }
    let entries = v
        .get("patchPaths")
        .and_then(Value::as_object)
        .ok_or("missing patchPaths")?;
    let mut expected = BTreeMap::new();
    for (name, value) in entries {
        let path = value.as_str().ok_or("invalid patch path")?;
        if !(name.starts_with("kaspa-") || name == "kaspad")
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || !safe_relative(path)
            || !path.starts_with(&format!("{ROOT}/"))
            || expected.values().any(|p| p == path)
        {
            return Err(format!("invalid or duplicated patch path: {name}"));
        }
        expected.insert(name.clone(), path.to_owned());
    }
    if expected.is_empty() {
        return Err("empty patch inventory".into());
    }
    // This is an intentionally strict reader for our canonical inline
    // path-only table. Reject unsupported syntax instead of guessing TOML.
    let row = Regex::new(r#"^([a-z0-9-]+)\s*=\s*\{\s*path\s*=\s*"([^"]+)"\s*\}$"#).unwrap();
    let mut actual = BTreeMap::new();
    tn13_header(manifest)?;
    let mut tn13_found = false;
    let mut inside = false;
    let mut found = false;
    for raw in workspace.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            inside = line == PATCH_HEADER;
            if inside {
                if found {
                    return Err("duplicate runtime patch table".into());
                }
                found = true;
            }
        } else if inside && !line.is_empty() && !line.starts_with('#') {
            if line == TN13_PATCH {
                if tn13_found {
                    return Err("duplicate TN13 bridge patch".into());
                }
                tn13_found = true;
                continue;
            }
            let cap = row
                .captures(line)
                .ok_or("unsupported runtime patch syntax")?;
            if actual
                .insert(cap[1].to_owned(), cap[2].to_owned())
                .is_some()
            {
                return Err("duplicate runtime patch package".into());
            }
        }
    }
    if !found || !tn13_found || actual != expected {
        return Err("workspace runtime patch table differs from inventory".into());
    }
    Ok(expected)
}

pub(crate) fn local_lock_packages(
    lock: &str,
    paths: &BTreeMap<String, String>,
    tn13: &str,
) -> Result<(), String> {
    let git = format!("git+https://github.com/kaspanet/rusty-kaspa.git?rev={tn13}#{tn13}");
    let mut local = BTreeMap::<String, usize>::new();
    let mut experimental = BTreeMap::<String, usize>::new();
    for block in lock.split("[[package]]").skip(1) {
        let field = |key: &str| -> Option<&str> {
            let prefix = format!("{key} = \"");
            block
                .lines()
                .map(str::trim)
                .find_map(|s| s.strip_prefix(&prefix)?.strip_suffix('"'))
        };
        let Some(name) = field("name") else {
            continue;
        };
        if !(name == "kaspad" || name.starts_with("kaspa-")) || name.starts_with("kaspa-gateway-") {
            continue;
        }
        // All the actual Rusty Kaspa packages in the lock belong to the
        // declared path/Git pair; reject other sources and duplicate rows.
        if !paths.contains_key(name) {
            return Err(format!("unexpected runtime lock package: {name}"));
        }
        match (field("version"), field("source")) {
            (Some("2.1.0"), None) => *local.entry(name.to_owned()).or_default() += 1,
            (Some("2.0.1"), None) if name == BRIDGE => {
                *experimental.entry(name.to_owned()).or_default() += 1
            }
            (Some("2.0.1"), Some(source)) if name != BRIDGE && source == git => {
                *experimental.entry(name.to_owned()).or_default() += 1
            }
            _ => return Err(format!("unapproved runtime lock source/version: {name}")),
        }
    }
    for name in paths.keys() {
        if local.get(name) != Some(&1) || experimental.get(name) != Some(&1) {
            return Err(format!("runtime lock pair missing or duplicate: {name}"));
        }
    }
    Ok(())
}

// Windows directory junctions and other reparse points are not ordinary
// source files/directories even if their FileType is not a symbolic link.
fn linked(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

fn collect(root: &Path, dir: &Path, files: &mut BTreeMap<String, PathBuf>) -> Result<(), String> {
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        let ty = meta.file_type();
        if linked(&meta) {
            return Err(format!("vendor symlink rejected: {}", path.display()));
        }
        if ty.is_dir() {
            collect(root, &path, files)?;
        } else if ty.is_file() {
            let relative = path
                .strip_prefix(root)
                .map_err(|e| e.to_string())?
                .to_str()
                .ok_or("non-UTF8 vendor path")?
                .replace('\\', "/");
            if !safe_relative(&relative)
                || files.insert(relative, path).is_some()
                || files.len() > MAX_FILES
            {
                return Err("invalid/duplicate/excess vendor files".into());
            }
        } else {
            return Err("nonregular vendor entry".into());
        }
    }
    Ok(())
}
fn snapshot(dir: &Path) -> Result<(usize, String), String> {
    let meta = fs::symlink_metadata(dir).map_err(|e| e.to_string())?;
    if !meta.is_dir() || linked(&meta) {
        return Err("vendor root is not an ordinary directory".into());
    }
    let mut files = BTreeMap::new();
    collect(dir, dir, &mut files)?;
    let count = files.len();
    let mut digest = Sha256::new();
    digest.update(b"kgw-runtime-vendor-v1\0");
    let mut total = 0u64;
    for (relative, path) in files {
        let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if !meta.is_file() || linked(&meta) || meta.len() > MAX_FILE {
            return Err("invalid vendor file".into());
        }
        total = total
            .checked_add(meta.len())
            .ok_or("vendor size overflow")?;
        if total > MAX_BYTES {
            return Err("vendor scan exceeds size limit".into());
        }
        let data = fs::read(&path).map_err(|e| e.to_string())?;
        if data.len() as u64 != meta.len() {
            return Err("vendor file changed during scan".into());
        }
        digest.update(relative.as_bytes());
        digest.update(b"\0");
        digest.update((data.len() as u64).to_be_bytes());
        digest.update(&data);
    }
    Ok((count, format!("{:x}", digest.finalize())))
}
pub(crate) fn verify(
    root: &Path,
    manifest: &Value,
    paths: &BTreeMap<String, String>,
) -> Result<(usize, String), String> {
    let v = &manifest["vendor"];
    let base = root.canonicalize().map_err(|e| e.to_string())?;
    let vendor_parent = fs::symlink_metadata(base.join("vendor")).map_err(|e| e.to_string())?;
    if !vendor_parent.is_dir() || linked(&vendor_parent) {
        return Err("vendor parent is not an ordinary directory".into());
    }
    let dir = base.join(ROOT);
    let canonical = dir.canonicalize().map_err(|e| e.to_string())?;
    if !canonical.starts_with(&base) {
        return Err("vendor directory escapes repository".into());
    }
    let (count, hash) = snapshot(&dir)?;
    if v["files"].as_u64() != Some(count as u64) || v["sha256"].as_str() != Some(hash.as_str()) {
        return Err(format!(
            "vendor source digest mismatch: files={count}, sha256={hash}"
        ));
    }
    let name_pattern = Regex::new(r#"(?m)^\s*name\s*=\s*"([^"]+)"\s*$"#).unwrap();
    for (name, relative) in paths {
        let p = base.join(relative).join("Cargo.toml");
        let text = fs::read_to_string(&p)
            .map_err(|e| format!("missing package manifest {relative}: {e}"))?;
        let package = text
            .split("[package]")
            .nth(1)
            .and_then(|s| s.split("\n[").next())
            .ok_or("missing package table")?;
        if name_pattern
            .captures(package)
            .map(|c| c[1].to_owned())
            .as_deref()
            != Some(name.as_str())
        {
            return Err(format!("vendor manifest package name mismatch: {name}"));
        }
    }
    Ok((count, hash))
}

/// Registry path patches are local source, not immutable registry archives.
/// Keep the byte inventory independent of the Cargo.lock version selection.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RegistryInventory {
    reference_commit: String,
    packages: BTreeMap<String, RegistryPatch>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistryPatch {
    root: String,
    version: String,
    files: usize,
    sha256: String,
}

fn registry_inventory(
    manifest: &Value,
    workspace: &str,
    lock: &str,
) -> Result<RegistryInventory, String> {
    let inventory: RegistryInventory = serde_json::from_value(
        manifest
            .get("registryPatches")
            .ok_or("missing registry patch inventory")?
            .clone(),
    )
    .map_err(|e| format!("invalid registry patch inventory: {e}"))?;
    if !valid_hash(&inventory.reference_commit, 40) || inventory.packages.is_empty() {
        return Err("invalid registry patch inventory header".into());
    }
    let mut roots = std::collections::BTreeSet::new();
    for (name, p) in &inventory.packages {
        let valid_name = !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !valid_name
            || !safe_relative(&p.root)
            || !p
                .root
                .strip_prefix("vendor/")
                .is_some_and(|s| !s.contains('/'))
            || p.root == ROOT
            || !roots.insert(p.root.as_str())
            || !valid_hash(&p.sha256, 64)
            || p.files == 0
            || p.files > MAX_FILES
            || p.version.is_empty()
            || !p.version.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        {
            return Err(format!("invalid registry patch entry: {name}"));
        }
    }
    // Only the two canonical path-only patch tables are admitted by this
    // repository format. Alternate table forms require a reviewed parser change.
    let row = Regex::new(r#"^([a-z0-9-]+)\s*=\s*\{\s*path\s*=\s*"([^"]+)"\s*\}$"#).unwrap();
    let mut actual = BTreeMap::new();
    let mut found = false;
    let mut inside = false;
    for raw in workspace.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            inside = line == "[patch.crates-io]";
            if inside {
                if found {
                    return Err("duplicate registry patch table".into());
                }
                found = true;
            } else if line.starts_with("[patch") && line != PATCH_HEADER {
                return Err("unsupported patch table syntax".into());
            }
        } else if inside && !line.is_empty() && !line.starts_with('#') {
            let c = row
                .captures(line)
                .ok_or("unsupported registry patch syntax")?;
            if actual.insert(c[1].to_owned(), c[2].to_owned()).is_some() {
                return Err("duplicate registry patch package".into());
            }
        }
    }
    let expected: BTreeMap<_, _> = inventory
        .packages
        .iter()
        .map(|(name, p)| (name.clone(), p.root.clone()))
        .collect();
    if !found || actual != expected {
        return Err("registry patch table differs from source inventory".into());
    }
    // Cargo.lock does not record a registry checksum for a local path package.
    // Other registered versions of the same package name may coexist.
    for (name, p) in &inventory.packages {
        let mut local_count = 0;
        for block in lock.split("[[package]]").skip(1) {
            let field = |key: &str| -> Option<&str> {
                let prefix = format!("{key} = \"");
                block
                    .lines()
                    .map(str::trim)
                    .find_map(|s| s.strip_prefix(&prefix)?.strip_suffix('"'))
            };
            if field("name") != Some(name.as_str()) {
                continue;
            }
            if field("source").is_none() {
                if field("version") != Some(p.version.as_str()) || field("checksum").is_some() {
                    return Err(format!("unexpected local registry patch lock row: {name}"));
                }
                local_count += 1;
            } else if field("version") == Some(p.version.as_str()) {
                return Err(format!(
                    "registry patch lock row has an external source: {name}"
                ));
            }
        }
        if local_count != 1 {
            return Err(format!(
                "missing or duplicate local registry patch lock row: {name}"
            ));
        }
    }
    Ok(inventory)
}

pub(crate) fn verify_registry(
    root: &Path,
    manifest: &Value,
    workspace: &str,
    lock: &str,
) -> Result<Value, String> {
    let inventory = registry_inventory(manifest, workspace, lock)?;
    let base = root.canonicalize().map_err(|e| e.to_string())?;
    let vendor = fs::symlink_metadata(base.join("vendor")).map_err(|e| e.to_string())?;
    if !vendor.is_dir() || linked(&vendor) {
        return Err("vendor parent is not an ordinary directory".into());
    }
    let mut results = BTreeMap::new();
    for (name, p) in inventory.packages {
        let dir = base.join(&p.root);
        if !dir
            .canonicalize()
            .map_err(|e| e.to_string())?
            .starts_with(&base)
        {
            return Err(format!("registry patch escapes repository: {name}"));
        }
        let (files, sha256) = snapshot(&dir)?;
        if files != p.files || sha256 != p.sha256 {
            return Err(format!(
                "registry patch source digest mismatch: {name}; files={files}; sha256={sha256}"
            ));
        }
        let package = fs::read_to_string(dir.join("Cargo.toml")).map_err(|e| e.to_string())?;
        let package = package
            .split("[package]")
            .nth(1)
            .and_then(|s| s.split("\n[").next())
            .ok_or("missing patched package table")?;
        let field = |key: &str| -> Option<&str> {
            let prefix = format!("{key} = \"");
            package
                .lines()
                .map(str::trim)
                .find_map(|s| s.strip_prefix(&prefix)?.strip_suffix('"'))
        };
        if field("name") != Some(name.as_str()) || field("version") != Some(p.version.as_str()) {
            return Err(format!("registry patch manifest identity mismatch: {name}"));
        }
        results.insert(
            name,
            json!({"root":p.root,"version":p.version,"files":files,"sha256":sha256}),
        );
    }
    Ok(
        json!({"status":"source-inventory-match","referenceCommit":inventory.reference_commit,
        "packages":results,"releaseQualified":false}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn digest_covers_content_paths_and_extra_files() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("a");
        fs::write(&a, b"old").unwrap();
        let first = snapshot(root.path()).unwrap();
        fs::write(&a, b"new").unwrap();
        assert_ne!(snapshot(root.path()).unwrap(), first);
        fs::write(&a, b"old").unwrap();
        fs::rename(&a, root.path().join("b")).unwrap();
        assert_ne!(snapshot(root.path()).unwrap(), first);
        fs::rename(root.path().join("b"), &a).unwrap();
        assert_eq!(snapshot(root.path()).unwrap(), first);
        fs::write(root.path().join("extra"), b"").unwrap();
        assert_ne!(snapshot(root.path()).unwrap(), first);
    }
    fn registry_fixture() -> (tempfile::TempDir, Value, String, String) {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("vendor/example-1.0.0");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"example\"\nversion = \"1.0.0\"\n",
        )
        .unwrap();
        fs::write(dir.join("lib.rs"), "pub fn value() -> u8 { 1 }").unwrap();
        let (files, sha256) = snapshot(&dir).unwrap();
        let manifest = json!({"registryPatches":{"referenceCommit":"a".repeat(40),"packages":{
            "example":{"root":"vendor/example-1.0.0","version":"1.0.0","files":files,"sha256":sha256}}}});
        let workspace =
            "[patch.crates-io]\nexample = { path = \"vendor/example-1.0.0\" }\n".to_owned();
        let lock = "[[package]]\nname = \"example\"\nversion = \"1.0.0\"\n".to_owned();
        (temp, manifest, workspace, lock)
    }

    #[test]
    fn registry_inventory_checks_bytes_and_extra_files() {
        let (temp, manifest, workspace, lock) = registry_fixture();
        let verify = || verify_registry(temp.path(), &manifest, &workspace, &lock);
        assert!(verify().is_ok());
        let dir = temp.path().join("vendor/example-1.0.0");
        fs::write(dir.join("lib.rs"), "pub fn value() -> u8 { 2 }").unwrap();
        assert!(verify().unwrap_err().contains("digest mismatch"));
        fs::write(dir.join("lib.rs"), "pub fn value() -> u8 { 1 }").unwrap();
        assert!(verify().is_ok());
        fs::write(dir.join("extra.rs"), "").unwrap();
        assert!(verify().is_err());
    }

    #[test]
    fn registry_inventory_rejects_path_and_lock_drift() {
        let (_temp, mut manifest, workspace, lock) = registry_fixture();
        assert!(registry_inventory(&manifest, &workspace, &lock).is_ok());
        for w in [
            workspace.replace("example-1.0.0", "other"),
            format!("{workspace}other = {{ path = \"vendor/other\" }}\n"),
            format!("{workspace}{workspace}"),
            format!("{workspace}[patch.crates-io.other]\npath = \"vendor/other\"\n"),
        ] {
            assert!(registry_inventory(&manifest, &w, &lock).is_err());
        }
        for l in [
            String::new(),
            format!("{lock}{lock}"),
            lock.replace("1.0.0", "1.0.1"),
            format!("{lock}source = \"registry+https://example.invalid\"\n"),
        ] {
            assert!(registry_inventory(&manifest, &workspace, &l).is_err());
        }
        manifest["registryPatches"]["packages"]["example"]["root"] = json!("vendor/../example");
        assert!(registry_inventory(&manifest, &workspace, &lock).is_err());
    }

    #[test]
    fn registry_inventory_rejects_wrong_package_identity_even_with_matching_digest() {
        let (temp, mut manifest, workspace, lock) = registry_fixture();
        let dir = temp.path().join("vendor/example-1.0.0");
        fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"different\"\nversion = \"1.0.0\"\n",
        )
        .unwrap();
        let (_, sha) = snapshot(&dir).unwrap();
        manifest["registryPatches"]["packages"]["example"]["sha256"] = json!(sha);
        assert!(
            verify_registry(temp.path(), &manifest, &workspace, &lock)
                .unwrap_err()
                .contains("identity mismatch")
        );
    }

    #[cfg(unix)]
    #[test]
    fn registry_inventory_denies_vendor_parent_symlink() {
        let (temp, manifest, workspace, lock) = registry_fixture();
        fs::rename(temp.path().join("vendor"), temp.path().join("real-vendor")).unwrap();
        std::os::unix::fs::symlink(temp.path().join("real-vendor"), temp.path().join("vendor"))
            .unwrap();
        assert!(verify_registry(temp.path(), &manifest, &workspace, &lock).is_err());
    }

    #[test]
    fn only_the_tn13_bridge_is_local_at_version_2_0_1() {
        let paths = BTreeMap::from([(BRIDGE.to_owned(), "vendor/bridge".to_owned())]);
        let rev = "b".repeat(40);
        let block = |v: &str| format!("[[package]]\nname = \"{BRIDGE}\"\nversion = \"{v}\"\n");
        let pair = block("2.1.0") + &block("2.0.1");
        assert!(local_lock_packages(&pair, &paths, &rev).is_ok());
        let remote = format!(
            "{pair}source = \"git+https://github.com/kaspanet/rusty-kaspa.git?rev={rev}#{rev}\"\n"
        );
        assert!(local_lock_packages(&remote, &paths, &rev).is_err());
        assert!(local_lock_packages(&(pair + &block("2.0.1")), &paths, &rev).is_err());
    }

    #[test]
    fn lock_pairs_reject_missing_duplicate_and_unapproved_sources() {
        let paths = BTreeMap::from([("kaspa-core".to_owned(), "vendor/core".to_owned())]);
        let rev = "a".repeat(40);
        let local = "[[package]]\nname = \"kaspa-core\"\nversion = \"2.1.0\"\n";
        let remote = format!(
            "[[package]]\nname = \"kaspa-core\"\nversion = \"2.0.1\"\nsource = \"git+https://github.com/kaspanet/rusty-kaspa.git?rev={rev}#{rev}\"\n"
        );
        assert!(local_lock_packages(&format!("{local}{remote}"), &paths, &rev).is_ok());
        assert!(local_lock_packages(local, &paths, &rev).is_err());
        assert!(local_lock_packages(&format!("{local}{local}{remote}"), &paths, &rev).is_err());
        assert!(
            local_lock_packages(
                &format!("{local}{remote}").replace("kaspanet", "other"),
                &paths,
                &rev
            )
            .is_err()
        );
    }
}
