//! RC21 entry-point guard for the normal desktop GUI, not for self-workers/services.
#![cfg(windows)]
use crate::windows_gui_guard::{self,GuiGuard};
use std::{ffi::{c_void,OsString},fs,io,os::windows::{ffi::OsStringExt,fs::MetadataExt},path::{Path,PathBuf},ptr};
#[repr(C)]
struct Guid{d1:u32,d2:u16,d3:u16,d4:[u8;8]}
const LOCAL_APP_DATA:Guid=Guid{d1:0xf1b32785,d2:0x6fba,d3:0x4fcf,d4:[0x9d,0x55,0x7b,0x8e,0x7f,0x15,0x70,0x91]};
const REPARSE:u32=0x400;
#[link(name="shell32")]
unsafe extern "system"{fn SHGetKnownFolderPath(id:*const Guid,flags:u32,token:*mut c_void,path:*mut *mut u16)->i32;}
#[link(name="ole32")]
unsafe extern "system"{fn CoTaskMemFree(p:*mut c_void);}
struct KnownPath(*mut u16);
impl Drop for KnownPath{fn drop(&mut self){unsafe{CoTaskMemFree(self.0.cast());}}}
fn invalid(s:&str)->io::Error{io::Error::new(io::ErrorKind::InvalidData,s)}
pub(crate) fn local_app_data()->io::Result<PathBuf>{
    let mut raw=ptr::null_mut();
    let rc=unsafe{SHGetKnownFolderPath(&LOCAL_APP_DATA,0,ptr::null_mut(),&mut raw)};
    let raw=KnownPath(raw);
    if rc<0||raw.0.is_null(){return Err(io::Error::other(format!("Known-folder lookup failed: {rc:#x}")));}
    let mut n=0usize;
    while n<32768&&unsafe{*raw.0.add(n)}!=0{n+=1;}
    if n==0||n==32768{return Err(invalid("Invalid LocalAppData known folder"));}
    let path=PathBuf::from(OsString::from_wide(unsafe{std::slice::from_raw_parts(raw.0,n)}));
    if !path.is_absolute(){return Err(invalid("Known folder is not absolute"));}
    Ok(path)
}
pub(crate) fn verify_plain_ancestry(path:&Path)->io::Result<()>{
    if !path.is_absolute(){return Err(invalid("GUI guard root is not absolute"));}
    for p in path.ancestors(){
        if p.as_os_str().is_empty(){continue;}
        let m=fs::symlink_metadata(p)?;
        if !m.is_dir()||m.file_attributes()&REPARSE!=0{return Err(invalid("GUI guard ancestry contains non-directory or reparse point"));}
    }
    Ok(())
}
pub fn acquire_current_user()->io::Result<Option<GuiGuard>>{
    let base=local_app_data()?;
    verify_plain_ancestry(&base)?;
    let root=base.join("KaspaGateway-RC21-GuiGuard");
    match fs::create_dir(&root){
        Ok(())=>(),
        Err(e) if e.kind()==io::ErrorKind::AlreadyExists=>(),
        Err(e)=>return Err(e)
    }
    verify_plain_ancestry(&root)?;
    windows_gui_guard::try_acquire(&root)
}
/// Argument classification is shared with the real entrypoint. Registered
/// GUI login still requires the installation and active receipt checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EntryKind {
    OrdinaryGui,
    RegisteredGui,
    NonGui,
}
pub(crate) fn classify_entry(args: &[OsString]) -> io::Result<EntryKind> {
    if args.is_empty() {
        return Err(invalid("Missing executable argument"));
    }
    let login = args.iter().skip(1).any(|a| a == crate::windows_login_registration::LOGIN_ARG);
    if login {
        if args.len() == 2 && args[1] == crate::windows_login_registration::LOGIN_ARG {
            Ok(EntryKind::RegisteredGui)
        } else {
            Err(invalid("Mixed login/worker arguments refused"))
        }
    } else if args.len() == 1 {
        Ok(EntryKind::OrdinaryGui)
    } else {
        Ok(EntryKind::NonGui)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn real_known_folder_is_plain_and_absolute(){
        let p=local_app_data().unwrap();assert!(p.is_absolute());verify_plain_ancestry(&p).unwrap();
    }
    #[test]
    fn entry_classifier_matches_real_login_dispatch() {
        let args = |s: &[&str]| s.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(classify_entry(&args(&["app.exe"])).unwrap(), EntryKind::OrdinaryGui);
        assert_eq!(classify_entry(&args(&["app.exe","--kgw-self-worker"])).unwrap(), EntryKind::NonGui);
        assert_eq!(classify_entry(&args(&["app.exe","--kgw-login-startup-v1"])).unwrap(), EntryKind::RegisteredGui);
        for invalid in [
            vec![],
            vec!["app.exe","--kgw-self-worker","--kgw-login-startup-v1"],
            vec!["app.exe","--kgw-login-startup-v1","--kgw-self-worker"],
            vec!["app.exe","--kgw-login-startup-v1","--kgw-login-startup-v1"],
            vec!["app.exe","--kgw-login-startup-v1",""],
        ] {
            assert!(classify_entry(&args(&invalid)).is_err(), "{invalid:?}");
        }
    }
}
