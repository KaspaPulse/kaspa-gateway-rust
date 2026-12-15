//! Export destination protection (OP612R74).
//! Caller must render content before calling, and must not overwrite a prior
//! export: CREATE_NEW is the security boundary, not an earlier metadata check.
//! Windows: hold a directory handle without FILE_SHARE_DELETE to prevent
//! renaming/replacing the parent while opening and writing the new file.
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

pub(crate) fn validate_local_export_path(path: &Path) -> Result<(), String> {
    use std::path::Component;
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("Choose an absolute export path without parent traversal.".into());
    }
    #[cfg(windows)]
    if !matches!(path.components().next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
    {
        return Err("Choose a local folder for this export.".into());
    }
    Ok(())
}

pub(crate) fn export_error(error: String) -> String {
    if error == "EXPORT_WRITE_TARGET_ALREADY_EXISTS" {
        "A file with this name already exists. Choose a new file name. Nothing was overwritten.".into()
    } else {
        error
    }
}

// Address Book uses the native Save As picker. Keep the exact selected folder;
// never create a missing directory or replace an existing file.
pub(crate) fn write_address_export(path: &Path, data: &[u8]) -> Result<(), String> {
    validate_local_export_path(path)?;
    if !matches!(extension(path).as_str(), "csv" | "json") {
        return Err("Choose a CSV or JSON file for the address book.".into());
    }
    let parent = path.parent().ok_or("Choose a folder for the address book.")?;
    write_new_data_export(path, parent, data).map_err(export_error)
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|x| x.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// Never follows an existing target. Parent must be a real directory under
/// the canonical exports root. Caller receives an error for an existing file,
/// including one created concurrently by an attacker or another export.
pub(crate) fn write_new_export(path: &Path, root: &Path, data: &[u8]) -> Result<(), String> {
    if !matches!(extension(path).as_str(), "csv" | "html" | "pdf") {
        return Err("EXPORT_WRITE_EXTENSION_UNSUPPORTED".into());
    }
    write_new_data_export(path, root, data)
}

// JSON and TXT are data-only formats. The report writer and shell-open
// allowlists remain restricted to CSV, HTML and PDF.
pub(crate) fn write_new_data_export(path: &Path, root: &Path, data: &[u8]) -> Result<(), String> {
    validate_local_export_path(path)?;
    let parent = path
        .parent()
        .ok_or_else(|| "EXPORT_WRITE_PARENT_MISSING".to_string())?;
    let filename = path
        .file_name()
        .and_then(|x| x.to_str())
        .ok_or_else(|| "EXPORT_WRITE_FILENAME_INVALID".to_string())?;
    if filename.is_empty()
        || filename.len() > 255
        || filename.contains(':')
        || filename.ends_with('.')
        || filename.ends_with(' ')
        || filename.contains('\0')
        || filename.contains('\r')
        || filename.contains('\n')
        || is_windows_reserved_name(filename)
    {
        return Err("EXPORT_WRITE_FILENAME_UNSAFE".into());
    }
    if !matches!(extension(path).as_str(), "csv" | "html" | "pdf" | "json" | "txt") {
        return Err("EXPORT_WRITE_EXTENSION_UNSUPPORTED".into());
    }

    let root_meta = fs::symlink_metadata(root)
        .map_err(|error| format!("EXPORT_WRITE_ROOT_UNAVAILABLE: {error}"))?;
    let parent_meta = fs::symlink_metadata(parent)
        .map_err(|error| format!("EXPORT_WRITE_PARENT_UNAVAILABLE: {error}"))?;
    if !root_meta.is_dir()
        || !parent_meta.is_dir()
        || root_meta.file_type().is_symlink()
        || parent_meta.file_type().is_symlink()
    {
        return Err("EXPORT_WRITE_DIRECTORY_REPARSE_FORBIDDEN".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE: u32 = 0x400;
        if root_meta.file_attributes() & REPARSE != 0
            || parent_meta.file_attributes() & REPARSE != 0
        {
            return Err("EXPORT_WRITE_DIRECTORY_REPARSE_FORBIDDEN".into());
        }
    }

    // Capture and lock the directory BEFORE canonicalizing it.
    #[cfg(windows)]
    let directory_guard = {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        const FILE_SHARE_WRITE: u32 = 2;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        OpenOptions::new()
            .read(true)
            // Deliberately excludes FILE_SHARE_DELETE: blocks folder rename
            // while the handle is held, not merely symlink pre-validation.
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(parent)
            .map_err(|error| format!("EXPORT_WRITE_DIRECTORY_LOCK_FAILED: {error}"))?
    };
    #[cfg(not(windows))]
    let directory_guard = fs::File::open(parent)
        .map_err(|error| format!("EXPORT_WRITE_DIRECTORY_LOCK_FAILED: {error}"))?;

    // Verify again with the pinned directory handle alive; no user path may
    // refer outside root or traverse through a junction to another tree.
    let canonical_root = fs::canonicalize(root)
        .map_err(|error| format!("EXPORT_WRITE_ROOT_CANONICAL_FAILED: {error}"))?;
    let canonical_parent = fs::canonicalize(parent)
        .map_err(|error| format!("EXPORT_WRITE_PARENT_CANONICAL_FAILED: {error}"))?;
    if !canonical_parent.starts_with(&canonical_root) {
        return Err("EXPORT_WRITE_OUTSIDE_SANDBOX".into());
    }

    let final_path = canonical_parent.join(filename);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        // Deny external writers and deletion while our handle is open.
        options.share_mode(FILE_SHARE_READ);
    }
    let mut file = options
        .open(&final_path)
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::AlreadyExists => "EXPORT_WRITE_TARGET_ALREADY_EXISTS".to_string(),
            _ => format!("EXPORT_WRITE_CREATE_NEW_FAILED: {error}"),
        })?;
    file.write_all(data)
        .map_err(|error| format!("EXPORT_WRITE_DATA_FAILED: {error}"))?;
    file.sync_all()
        .map_err(|error| format!("EXPORT_WRITE_SYNC_FAILED: {error}"))?;
    // Keep both target and parent handles alive through sync.
    drop(file);
    drop(directory_guard);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Fixture {
        base: PathBuf,
        root: PathBuf,
    }
    impl Fixture {
        fn new() -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let base = std::env::temp_dir().join(format!(
                "kgw_r74_secure_writer_{}_{}",
                std::process::id(),
                nanos
            ));
            let root = base.join("exports");
            fs::create_dir_all(&root).unwrap();
            Self { base, root }
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.base);
        }
    }

    #[test]
    fn created_new_export_is_byte_exact() {
        let x = Fixture::new();
        for ext in ["csv", "html", "pdf"] {
            let file = x.root.join(format!("tested.{ext}"));
            write_new_export(&file, &x.root, b"isolated native test").unwrap();
            assert_eq!(fs::read(file).unwrap(), b"isolated native test");
        }
    }
    #[test]
    fn data_formats_stay_separate_from_report_and_open_formats() {
        let x = Fixture::new();
        for ext in ["txt", "json"] {
            let file = x.root.join(format!("data.{ext}"));
            assert!(write_new_export(&file, &x.root, b"wrong writer").is_err());
            write_new_data_export(&file, &x.root, b"data").unwrap();
            assert!(write_new_data_export(&file, &x.root, b"second").is_err());
            assert_eq!(fs::read(file).unwrap(), b"data");
        }
        let outside = x.base.join("outside.json");
        assert!(write_new_data_export(&outside, &x.root, b"data").is_err());
        assert!(!outside.exists());
    }

    #[test]
    fn save_as_preserves_selected_folder_and_refuses_conflicts() {
        let x = Fixture::new();
        let selected = x.base.join("Selected folder");
        fs::create_dir(&selected).unwrap();
        for ext in ["CSV", "json"] {
            let file = selected.join(format!("My addresses.{ext}"));
            write_address_export(&file, b"original").unwrap();
            let error = write_address_export(&file, b"replacement").unwrap_err();
            assert!(error.contains("Choose a new file name"));
            assert_eq!(fs::read(&file).unwrap(), b"original");
        }
        assert!(write_address_export(&selected.join("data.pdf"), b"wrong").is_err());
        assert!(write_address_export(&selected.join("../data.json"), b"wrong").is_err());
        let absent = selected.join("missing");
        assert!(write_address_export(&absent.join("data.json"), b"wrong").is_err());
        assert!(!absent.exists());
    }

    #[cfg(windows)]
    #[test]
    fn unc_paths_are_rejected_before_filesystem_access() {
        assert!(validate_local_export_path(Path::new(r"\\server\share\export.csv")).is_err());
        assert!(validate_local_export_path(Path::new(r"\\?\UNC\server\share\export.csv")).is_err());
        assert!(validate_local_export_path(Path::new(r"C:\folder\export.csv")).is_ok());
    }

    #[test]
    fn never_overwrites_existing_file_even_regular() {
        let x = Fixture::new();
        let file = x.root.join("older.csv");
        fs::write(&file, b"important trusted bytes").unwrap();
        assert_eq!(
            write_new_export(&file, &x.root, b"ATTACK").unwrap_err(),
            "EXPORT_WRITE_TARGET_ALREADY_EXISTS"
        );
        assert_eq!(fs::read(&file).unwrap(), b"important trusted bytes");
    }
    #[test]
    fn outside_and_prefix_sibling_are_denied_without_writing() {
        let x = Fixture::new();
        let outer = x.base.join("outside.csv");
        assert_eq!(
            write_new_export(&outer, &x.root, b"x").unwrap_err(),
            "EXPORT_WRITE_OUTSIDE_SANDBOX"
        );
        assert!(!outer.exists());
        let sibling = x.base.join("exports_lookalike");
        fs::create_dir_all(&sibling).unwrap();
        let path = sibling.join("outside.csv");
        assert_eq!(
            write_new_export(&path, &x.root, b"x").unwrap_err(),
            "EXPORT_WRITE_OUTSIDE_SANDBOX"
        );
        assert!(!path.exists());
    }
    #[test]
    fn unsupported_types_reserved_names_and_relative_paths_are_denied() {
        let x = Fixture::new();
        for name in [
            "malware.exe",
            "payload.lnk",
            "bad:name.csv",
            "CON.csv",
            "PRN.txt.csv",
            "filename.",
            "file.txt",
        ] {
            let f = x.root.join(name);
            assert!(write_new_export(&f, &x.root, b"x").is_err(), "{name}");
            assert!(!f.exists());
        }
        assert!(write_new_export(Path::new("relative.csv"), &x.root, b"x").is_err());
    }
    #[test]
    fn absent_subfolder_not_created_as_side_effect() {
        let x = Fixture::new();
        let folder = x.root.join("not_created");
        assert!(write_new_export(&folder.join("bad.csv"), &x.root, b"x").is_err());
        assert!(!folder.exists());
    }
    #[test]
    fn existing_file_symlink_target_is_not_overwritten_if_supported() {
        let x = Fixture::new();
        let outside = x.base.join("outside.csv");
        fs::write(&outside, b"protected").unwrap();
        let alias = x.root.join("alias.csv");
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(&outside, &alias);
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&outside, &alias);
        if made.is_ok() {
            assert!(write_new_export(&alias, &x.root, b"attack").is_err());
            assert_eq!(fs::read(outside).unwrap(), b"protected");
        }
    }
    #[test]
    fn existing_folder_symlink_is_forbidden_if_supported() {
        let x = Fixture::new();
        let outside = x.base.join("elsewhere");
        fs::create_dir_all(&outside).unwrap();
        let alias = x.root.join("linked");
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_dir(&outside, &alias);
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&outside, &alias);
        if made.is_ok() {
            assert!(write_new_export(&alias.join("x.csv"), &x.root, b"attack").is_err());
            assert!(!outside.join("x.csv").exists());
        }
    }
}
