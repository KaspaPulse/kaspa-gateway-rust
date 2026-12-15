//! R58 shell-free exported-document opening for all KGW desktop releases.
//! This is production source, directly compilable with `rustc --test`
//! without linking Tauri/DuckDB in a memory-limited CI or desktop machine.
use std::path::{Path, PathBuf};

pub(crate) fn validate_target(requested: &Path, export_root: &Path) -> Result<PathBuf, String> {
    use std::fs;
    if !requested.is_absolute() {
        return Err("export path must be absolute".to_string());
    }
    let root =
        fs::canonicalize(export_root).map_err(|e| format!("exports root unavailable: {e}"))?;
    let metadata =
        fs::symlink_metadata(requested).map_err(|e| format!("export file is unavailable: {e}"))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err("only real regular exported files may be opened".to_string());
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT: deny all Windows reparse targets.
        if metadata.file_attributes() & 0x400 != 0 {
            return Err("Windows reparse-point export is forbidden".to_string());
        }
    }
    let canonical = fs::canonicalize(requested)
        .map_err(|e| format!("export target cannot be canonicalized: {e}"))?;
    if !canonical.starts_with(&root) {
        return Err("refusing to open file outside exports directory".to_string());
    }
    let extension = canonical
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    if !matches!(extension.as_str(), "csv" | "html" | "pdf") {
        return Err("only CSV, HTML and PDF export files may be opened".to_string());
    }
    Ok(canonical)
}

// Native Windows ShellExecuteW uses OS file associations directly, bypassing
// cmd.exe, PowerShell and every command string interpreter.
#[cfg(target_os = "windows")]
pub(crate) fn open_checked_windows(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut std::ffi::c_void,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show_cmd: i32,
        ) -> *mut std::ffi::c_void;
    }
    let op: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
    let file: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: All pointers are null or to live NUL-terminated u16 buffers.
    // No untrusted text is parsed or executed as a command.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        )
    } as isize;
    if result <= 32 {
        return Err(format!(
            "Windows failed to open exported file, code {result}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Fixture {
        base: PathBuf,
        exports: PathBuf,
    }
    impl Fixture {
        fn new() -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let base = std::env::temp_dir().join(format!(
                "kgw_op612r58_export_security_{}_{}",
                std::process::id(),
                nanos
            ));
            let exports = base.join("exports");
            fs::create_dir_all(&exports).unwrap();
            Self { base, exports }
        }
        fn create(&self, name: &str) -> PathBuf {
            let file = self.exports.join(name);
            fs::write(&file, b"synthetic security test only").unwrap();
            file
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.base);
        }
    }

    #[test]
    fn valid_generated_document_types_are_allowed() {
        let f = Fixture::new();
        for name in ["tx.csv", "report.HTML", "summary.pdf"] {
            let p = f.create(name);
            assert_eq!(
                validate_target(&p, &f.exports).unwrap(),
                p.canonicalize().unwrap()
            );
        }
    }
    #[test]
    fn missing_relative_directory_and_unapproved_extensions_are_denied() {
        let f = Fixture::new();
        assert!(validate_target(Path::new("tx.csv"), &f.exports).is_err());
        assert!(validate_target(&f.exports.join("missing.csv"), &f.exports).is_err());
        assert!(validate_target(&f.exports, &f.exports).is_err());
        for name in [
            "malicious.exe",
            "shortcut.lnk",
            "script.ps1",
            "untyped",
            "html.txt",
        ] {
            let p = f.create(name);
            assert!(validate_target(&p, &f.exports).is_err(), "{name}");
        }
    }
    #[test]
    fn canonical_component_boundary_rejects_outside_and_prefix_siblings() {
        let f = Fixture::new();
        let outside = f.base.join("outside.csv");
        fs::write(&outside, b"no").unwrap();
        assert!(validate_target(&outside, &f.exports).is_err());
        let sibling = f.base.join("exports-malicious");
        fs::create_dir_all(&sibling).unwrap();
        let p = sibling.join("report.csv");
        fs::write(&p, b"no").unwrap();
        assert!(validate_target(&p, &f.exports).is_err());
    }
    #[test]
    fn special_characters_are_data_not_shell_commands() {
        let f = Fixture::new();
        // No call to ShellExecuteW in unit tests. Only the file association
        // receives this path; no cmd.exe command-line exists to interpret it.
        let p = f.create("sample & echo INJECTION_MARKER.csv");
        assert!(validate_target(&p, &f.exports).is_ok());
        assert_eq!(fs::read(&p).unwrap(), b"synthetic security test only");
    }
    #[test]
    fn file_symlinks_and_windows_reparse_points_are_denied_when_creatable() {
        let f = Fixture::new();
        let outside = f.base.join("outside.csv");
        fs::write(&outside, b"protected").unwrap();
        let link = f.exports.join("redirect.csv");
        #[cfg(target_os = "windows")]
        let result = std::os::windows::fs::symlink_file(&outside, &link);
        #[cfg(unix)]
        let result = std::os::unix::fs::symlink(&outside, &link);
        if result.is_ok() {
            assert!(validate_target(&link, &f.exports).is_err());
            assert_eq!(fs::read(&outside).unwrap(), b"protected");
        }
    }
}
