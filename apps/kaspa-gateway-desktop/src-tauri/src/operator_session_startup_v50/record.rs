//! Bounded Windows consent files. Publication must not overwrite a competing writer.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::{
    ffi::OsStrExt,
    fs::{MetadataExt, OpenOptionsExt},
    io::AsRawHandle,
};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
    FILE_SHARE_READ, FileDispositionInfo, MOVEFILE_WRITE_THROUGH, MoveFileExW, SetFileInformationByHandle,
};

const LIMIT: u64 = 64 * 1024;
static NEXT: AtomicU64 = AtomicU64::new(0);

pub(super) fn open(path: &Path, for_removal: bool) -> io::Result<Option<(File, Vec<u8>)>> {
    let mut options = OpenOptions::new();
    options
        .access_mode(FILE_GENERIC_READ | if for_removal { DELETE } else { 0 })
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    let file = match options.open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    // Inspect and read the same handle, keeping replacement and writes excluded.
    let m = file.metadata()?;
    if !m.is_file() || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !(1..=LIMIT).contains(&m.len()) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid consent record"));
    }
    let mut bytes = Vec::with_capacity(m.len() as usize);
    (&file).take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != m.len() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Incomplete consent record"));
    }
    Ok(Some((file, bytes)))
}

pub(super) fn remove_verified(file: File) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: file owns a valid Windows handle and the sized input remains valid for this synchronous call.
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            std::ptr::from_ref(&disposition).cast(),
            std::mem::size_of_val(&disposition) as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    drop(file);
    Ok(())
}

fn wide(path: &Path) -> io::Result<Vec<u16>> {
    let mut wide = path.as_os_str().encode_wide().collect::<Vec<_>>();
    if wide.contains(&0) {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    wide.push(0);
    Ok(wide)
}

pub(super) fn publish(path: &Path, bytes: &[u8]) -> io::Result<()> {
    publish_with(path, bytes, || {})
}

pub(super) fn publish_with(path: &Path, bytes: &[u8], before_commit: impl FnOnce()) -> io::Result<()> {
    if bytes.is_empty() || bytes.len() as u64 > LIMIT {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    let dst = wide(path)?;
    for _ in 0..32 {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = path.with_extension(format!("{}-{id}.tmp", std::process::id()));
        let src = wide(&temp)?;
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(&temp)
        {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let result = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            before_commit();
            // SAFETY: both path buffers are live, NUL terminated and in the same directory.
            // Do not request MOVEFILE_REPLACE_EXISTING. The OS decides who published first.
            if unsafe { MoveFileExW(src.as_ptr(), dst.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        return result;
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "No staging name available",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};
    fn fixture(name: &str, run: impl FnOnce(&Path)) {
        let dir = std::env::temp_dir().join(format!("kgw-record-{}-{name}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let p = dir.join("choice.json");
        run(&p);
        for entry in fs::read_dir(&dir).unwrap() {
            assert_eq!(entry.unwrap().path(), p);
        }
        if p.exists() {
            fs::remove_file(p).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn simultaneous_publish_has_one_winner() {
        fixture("race", |p| {
            let barrier = Arc::new(Barrier::new(8));
            let results = std::thread::scope(|scope| {
                let mut jobs = Vec::new();
                for i in 0..8u8 {
                    let ready = barrier.clone();
                    jobs.push(scope.spawn(move || {
                        ready.wait();
                        publish(p, &[i; 32]).map(|_| i)
                    }));
                }
                jobs.into_iter()
                    .filter_map(|j| j.join().unwrap().ok())
                    .collect::<Vec<_>>()
            });
            assert_eq!(results.len(), 1);
            assert_eq!(fs::read(p).unwrap(), [results[0]; 32]);
        });
    }
    #[test]
    fn checked_handle_blocks_conflicting_mutations() {
        fixture("guard", |p| {
            publish(p, b"good").unwrap();
            let (guard, bytes) = open(p, false).unwrap().unwrap();
            assert_eq!(bytes, b"good");
            assert!(fs::write(p, b"other").is_err());
            assert!(fs::remove_file(p).is_err());
            assert!(open(p, true).is_err());
            assert_eq!(open(p, false).unwrap().unwrap().1, b"good");
            drop(guard);
            let (file, bytes) = open(p, true).unwrap().unwrap();
            assert_eq!(bytes, b"good");
            remove_verified(file).unwrap();
            assert!(open(p, false).unwrap().is_none());
        });
    }
    #[test]
    fn invalid_sizes_are_never_published_or_loaded() {
        fixture("limit", |p| {
            for bytes in [Vec::new(), vec![1; LIMIT as usize + 1]] {
                assert!(publish(p, &bytes).is_err());
                assert!(!p.exists());
                fs::write(p, bytes).unwrap();
                assert!(open(p, false).is_err());
                fs::remove_file(p).unwrap();
            }
            publish(p, &vec![1; LIMIT as usize]).unwrap();
            assert_eq!(open(p, false).unwrap().unwrap().1.len(), LIMIT as usize);
        });
    }
    #[test]
    fn late_competing_consent_is_preserved() {
        fixture("late", |p| {
            assert!(publish_with(p, b"mine", || fs::write(p, b"winner").unwrap()).is_err());
            assert_eq!(fs::read(p).unwrap(), b"winner");
        });
    }
}
