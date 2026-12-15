//! Verification is scoped to a single observation. No path-based or global digest cache.
use sha2::{Digest, Sha256};
use std::{
    cell::OnceCell,
    fs::{File, OpenOptions},
    io::{self, Read, Seek},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
};

const MAX_RECEIPT: u64 = 4096;

fn plain_reader(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(super::invalid("Unsafe login file"));
    }
    Ok(file)
}

pub(super) struct Image {
    file: File,
    digest: OnceCell<String>,
}

impl Image {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        Ok(Self {
            file: plain_reader(path)?,
            digest: OnceCell::new(),
        })
    }

    pub(super) fn sha256(&self) -> io::Result<&str> {
        if let Some(value) = self.digest.get() {
            return Ok(value);
        }
        let mut file = &self.file;
        file.rewind()?;
        let expected = file.metadata()?.len();
        if expected == 0 {
            return Err(super::invalid("Empty installed executable"));
        }
        let mut hasher = Sha256::new();
        let mut count = 0u64;
        let mut buf = [0u8; 65536];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            count += n as u64;
            hasher.update(&buf[..n]);
        }
        if count != expected {
            return Err(super::invalid("Incomplete installed executable"));
        }
        let hash = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>();
        Ok(self.digest.get_or_init(|| hash))
    }
}

pub(super) fn document(path: &Path) -> io::Result<(File, Vec<u8>)> {
    let file = plain_reader(path)?;
    let len = file.metadata()?.len();
    if !(1..=MAX_RECEIPT).contains(&len) {
        return Err(super::invalid("Invalid receipt size"));
    }
    let mut bytes = Vec::with_capacity(len as usize);
    (&file).take(MAX_RECEIPT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != len {
        return Err(super::invalid("Incomplete receipt"));
    }
    Ok((file, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    fn fixture(label: &str, run: impl FnOnce(&Path)) {
        let base = std::env::temp_dir().join(format!("kgw-login-check-{}-{label}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let path = base.join("test.dat");
        run(&path);
        fs::remove_file(path).unwrap();
        fs::remove_dir(base).unwrap();
    }
    #[test]
    fn digest_is_scoped_to_an_open_image() {
        fixture("pin", |p| {
            fs::write(p, b"abc").unwrap();
            let a = Image::open(p).unwrap();
            assert!(a.digest.get().is_none());
            assert!(fs::write(p, b"def").is_err());
            assert!(fs::remove_file(p).is_err());
            let first = a.sha256().unwrap().to_owned();
            assert_eq!(
                first,
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
            );
            assert_eq!(a.sha256().unwrap(), first);
            drop(a);
            fs::write(p, b"def").unwrap();
            assert_ne!(Image::open(p).unwrap().sha256().unwrap(), first);
        });
    }
    #[test]
    fn bounded_receipt_stays_open_until_decision() {
        fixture("receipt", |p| {
            assert_eq!(document(p).unwrap_err().kind(), io::ErrorKind::NotFound);
            for size in [0, 1, 4095, 4096, 4097] {
                fs::write(p, vec![7; size]).unwrap();
                if !(1..=4096).contains(&size) {
                    assert!(document(p).is_err());
                    continue;
                }
                let (guard, raw) = document(p).unwrap();
                assert_eq!(raw.len(), size);
                assert!(fs::remove_file(p).is_err());
                assert!(fs::write(p, b"changed").is_err());
                drop(guard);
            }
        });
    }
    #[test]
    fn invalid_image_or_busy_file_never_yields_a_digest() {
        fixture("busy", |p| {
            fs::write(p, []).unwrap();
            let empty = Image::open(p).unwrap();
            assert!(empty.sha256().is_err() && empty.digest.get().is_none());
            drop(empty);
            let writer = OpenOptions::new().write(true).open(p).unwrap();
            assert!(Image::open(p).is_err() && document(p).is_err());
            drop(writer);
        });
    }
}
