//! Windows per-user, cross-session GUI exclusivity. Keep the handle for the GUI lifetime.
//! No process enumeration, termination, service or node actions.
#![cfg(windows)]
use std::{fs::{self,File,OpenOptions},io,os::windows::fs::{MetadataExt,OpenOptionsExt},path::Path};
const FILE_ATTRIBUTE_REPARSE_POINT:u32=0x400;
const FILE_FLAG_OPEN_REPARSE_POINT:u32=0x00200000;
const ERROR_SHARING_VIOLATION:i32=32;
const ERROR_LOCK_VIOLATION:i32=33;
const LOCK_NAME:&str="gui-instance-v1.lock";
fn invalid(msg:&str)->io::Error{io::Error::new(io::ErrorKind::InvalidData,msg)}
fn plain_dir(path:&Path)->io::Result<()>{
    if !path.is_absolute(){return Err(invalid("GUI lock directory must be absolute"));}
    let m=fs::symlink_metadata(path)?;
    if !m.is_dir()||m.file_attributes()&FILE_ATTRIBUTE_REPARSE_POINT!=0{return Err(invalid("GUI lock directory is not a plain directory"));}
    Ok(())
}
pub struct GuiGuard{_file:File}
/// The directory must already exist and be private to the current Windows user.
/// A persistent empty lock file is harmless; do not remove it while another GUI might run.
pub fn try_acquire(dir:&Path)->io::Result<Option<GuiGuard>>{
    plain_dir(dir)?;
    let path=dir.join(LOCK_NAME);
    let file=match OpenOptions::new().read(true).write(true).create(true).truncate(false)
        .share_mode(0).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path){
        Ok(file)=>file,
        Err(e) if matches!(e.raw_os_error(),Some(ERROR_SHARING_VIOLATION|ERROR_LOCK_VIOLATION))=>return Ok(None),
        Err(e)=>return Err(e)
    };
    let m=file.metadata()?;
    if !m.is_file()||m.file_attributes()&FILE_ATTRIBUTE_REPARSE_POINT!=0||m.len()!=0{
        return Err(invalid("Invalid GUI lock file"));
    }
    Ok(Some(GuiGuard{_file:file}))
}
#[cfg(test)]
mod tests{
    use super::*;
    struct Fixture(std::path::PathBuf);
    impl Fixture{
        fn new()->Self{
            let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let p=std::env::temp_dir().join(format!("kgw-rc21-gui-lock-{}-{}",std::process::id(),stamp));
            fs::create_dir(&p).unwrap();Self(p)
        }
    }
    impl Drop for Fixture{
        fn drop(&mut self){
            let f=self.0.join(LOCK_NAME);
            if f.exists(){fs::remove_file(f).unwrap();}
            fs::remove_dir(&self.0).unwrap();
        }
    }
    #[test]fn same_process_duplicate_is_blocked_and_released(){
        let f=Fixture::new();
        let first=try_acquire(&f.0).unwrap().unwrap();
        assert!(try_acquire(&f.0).unwrap().is_none());
        drop(first);
        assert!(try_acquire(&f.0).unwrap().is_some());
    }
    #[test]fn subprocess_lock_probe(){
        let Some(path)=std::env::var_os("KGW_RC21_GUI_LOCK_TEST_DIR")else{return};
        let expected=std::env::var("KGW_RC21_GUI_LOCK_TEST_EXPECT").unwrap();
        let actual=try_acquire(Path::new(&path)).unwrap().is_some();
        assert_eq!(actual,expected=="available");
    }
    #[test]fn cross_process_duplicate_is_blocked_without_killing_owner(){
        let f=Fixture::new();
        let parent=try_acquire(&f.0).unwrap().unwrap();
        let check=|expect:&str|{
            let out=std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact","tests::subprocess_lock_probe"])
                .env("KGW_RC21_GUI_LOCK_TEST_DIR",&f.0)
                .env("KGW_RC21_GUI_LOCK_TEST_EXPECT",expect)
                .output().unwrap();
            assert!(out.status.success(),"child: {}",String::from_utf8_lossy(&out.stdout));
        };
        check("blocked");
        drop(parent);
        check("available");
    }
    #[test]fn invalid_nonempty_lock_or_missing_directory_is_rejected(){
        let f=Fixture::new();
        fs::write(f.0.join(LOCK_NAME),b"not a lock").unwrap();
        assert!(try_acquire(&f.0).is_err());
        assert!(try_acquire(&f.0.join("missing")).is_err());
    }
}
