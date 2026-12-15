//! RC21: Windows per-user sign-in registration. Not a machine-boot service.
//! Explicit operator opt-in only. No node, bridge, miner, elevation or firewall action.
#![cfg(windows)]
use std::{ffi::{c_void, OsStr}, io, os::windows::ffi::OsStrExt, path::Path, ptr};
type Hkey = *mut c_void;
const HKCU: Hkey = 0x80000001u32 as i32 as isize as Hkey;
const QUERY: u32 = 0x1;
const SET: u32 = 0x2;
const REG_SZ: u32 = 1;
const NOT_FOUND: i32 = 2;
const MAX_VALUE_BYTES: u32 = 4096;
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "KaspaGateway.WindowsStartup";
pub const LOGIN_ARG: &str = "--kgw-login-startup-v1";

#[link(name="advapi32")]
unsafe extern "system" {
    fn RegOpenKeyExW(key:Hkey, sub:*const u16, options:u32, access:u32, result:*mut Hkey)->i32;
    fn RegCloseKey(key:Hkey)->i32;
    fn RegQueryValueExW(key:Hkey, name:*const u16, reserved:*mut u32, ty:*mut u32, data:*mut u8, size:*mut u32)->i32;
    fn RegSetValueExW(key:Hkey, name:*const u16, reserved:u32, ty:u32, data:*const u8, size:u32)->i32;
    fn RegDeleteValueW(key:Hkey, name:*const u16)->i32;
    #[cfg(test)]
    fn RegCreateKeyExW(key:Hkey, sub:*const u16, reserved:u32, class:*mut u16, options:u32, access:u32, security:*const c_void, result:*mut Hkey, disposition:*mut u32)->i32;
    #[cfg(test)]
    fn RegDeleteKeyW(key:Hkey, sub:*const u16)->i32;
}
fn win(code:i32)->io::Result<()> {
    if code == 0 {Ok(())} else {Err(io::Error::from_raw_os_error(code))}
}
fn invalid(s:&str)->io::Error {io::Error::new(io::ErrorKind::InvalidData,s)}
fn wide(s:&OsStr)->Vec<u16> {s.encode_wide().chain(Some(0)).collect()}
struct Key(Hkey);
impl Drop for Key {fn drop(&mut self){unsafe {RegCloseKey(self.0);}}}
impl Key {
    fn open(path:&str, writable:bool)->io::Result<Self>{
        let mut key=ptr::null_mut();
        win(unsafe{RegOpenKeyExW(HKCU,wide(OsStr::new(path)).as_ptr(),0,QUERY | if writable {SET} else {0},&mut key)})?;
        Ok(Self(key))
    }
    fn get(&self)->io::Result<Option<String>>{
        let name=wide(OsStr::new(VALUE));
        let mut ty=0;let mut size=0;
        let code=unsafe{RegQueryValueExW(self.0,name.as_ptr(),ptr::null_mut(),&mut ty,ptr::null_mut(),&mut size)};
        if code==NOT_FOUND{return Ok(None);}
        win(code)?;
        if ty!=REG_SZ||size<2||size>MAX_VALUE_BYTES||size%2!=0{return Err(invalid("Startup entry type/size mismatch"));}
        let mut data=vec![0u16;size as usize/2];
        let mut used=size;
        win(unsafe{RegQueryValueExW(self.0,name.as_ptr(),ptr::null_mut(),&mut ty,data.as_mut_ptr().cast(),&mut used)})?;
        if ty!=REG_SZ||used!=size||data.pop()!=Some(0)||data.contains(&0){return Err(invalid("Startup entry changed or malformed"));}
        String::from_utf16(&data).map(Some).map_err(|_|invalid("Startup entry is not valid UTF-16"))
    }
    fn set(&self,value:&str)->io::Result<()>{
        let value=wide(OsStr::new(value));
        win(unsafe{RegSetValueExW(self.0,wide(OsStr::new(VALUE)).as_ptr(),0,REG_SZ,value.as_ptr().cast(),(value.len()*2) as u32)})
    }
    fn remove(&self)->io::Result<()>{
        let code=unsafe{RegDeleteValueW(self.0,wide(OsStr::new(VALUE)).as_ptr())};
        if code==NOT_FOUND{Ok(())}else{win(code)}
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Registration { Disabled, Enabled, Conflict }
pub fn command_for(exe:&Path)->io::Result<String>{
    if !exe.is_absolute() || !exe.is_file(){return Err(invalid("Expected an installed executable file"));}
    if exe.extension().and_then(OsStr::to_str).is_none_or(|v|!v.eq_ignore_ascii_case("exe")){return Err(invalid("Expected .exe"));}
    let path=exe.to_str().ok_or_else(||invalid("Executable path encoding"))?;
    if path.contains(['"','\0','\r','\n']) || path.starts_with(r"\\") {return Err(invalid("Unsupported executable path"));}
    let command=format!("\"{path}\" {LOGIN_ARG}");
    if command.encode_utf16().count()>260{return Err(invalid("Windows Run command too long"));}
    Ok(command)
}
fn state(key:&Key, expected:&str)->io::Result<Registration>{
    Ok(match key.get()? {None=>Registration::Disabled,Some(v) if v==expected=>Registration::Enabled,_=>Registration::Conflict})
}
fn reconcile(key:&Key, expected:&str, enable:bool)->io::Result<Registration>{
    match (state(key,expected)?,enable) {
        (Registration::Conflict,_)=>return Err(invalid("Existing startup entry belongs to another path/version; review required")),
        (Registration::Disabled,true)=>key.set(expected)?,
        (Registration::Enabled,false)=>key.remove()?,
        _=>()
    }
    let after=state(key,expected)?;
    if after!=if enable{Registration::Enabled}else{Registration::Disabled}{return Err(invalid("Startup entry readback mismatch"));}
    Ok(after)
}
/// Read-only. Existing other-version registration is never overwritten.
pub fn inspect(exe:&Path)->io::Result<Registration>{
    let expected=command_for(exe)?;
    match Key::open(RUN_KEY,false) {
        Ok(key)=>state(&key,&expected),
        Err(e) if e.raw_os_error()==Some(NOT_FOUND)=>Ok(Registration::Disabled),
        Err(e)=>Err(e)
    }
}
/// Only call after explicit UI consent and native release acceptance.
pub fn set_for_current_user(exe:&Path,enable:bool)->io::Result<Registration>{
    let expected=command_for(exe)?;
    match Key::open(RUN_KEY,true) {
        Ok(key)=>reconcile(&key,&expected,enable),
        Err(e) if !enable&&e.raw_os_error()==Some(NOT_FOUND)=>Ok(Registration::Disabled),
        Err(e)=>Err(e)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Sandbox {key:Option<Key>,path:Vec<u16>}
    impl Sandbox {
        fn new()->Self{
            let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let path=wide(OsStr::new(&format!(r"Software\KaspaGateway_RC21_Test_{}_{}",std::process::id(),stamp)));
            let mut key=ptr::null_mut();let mut disposition=0;
            win(unsafe{RegCreateKeyExW(HKCU,path.as_ptr(),0,ptr::null_mut(),0,QUERY|SET,ptr::null(),&mut key,&mut disposition)}).unwrap();
            assert_eq!(disposition,1,"Refuse an existing test key");
            Self{key:Some(Key(key)),path}
        }
        fn key(&self)->&Key{self.key.as_ref().unwrap()}
    }
    impl Drop for Sandbox {
        fn drop(&mut self){
            if let Some(key)=self.key.take(){let _=key.remove();drop(key);}
            assert_eq!(unsafe{RegDeleteKeyW(HKCU,self.path.as_ptr())},0,"Sandbox cleanup failed");
        }
    }
    #[test] fn actual_registry_enable_readback_idempotent_disable(){
        let sandbox=Sandbox::new();let key=sandbox.key();
        let expected=command_for(&std::env::current_exe().unwrap()).unwrap();
        assert_eq!(state(key,&expected).unwrap(),Registration::Disabled);
        assert_eq!(reconcile(key,&expected,true).unwrap(),Registration::Enabled);
        assert_eq!(key.get().unwrap().as_deref(),Some(expected.as_str()));
        assert_eq!(reconcile(key,&expected,true).unwrap(),Registration::Enabled);
        assert_eq!(reconcile(key,&expected,false).unwrap(),Registration::Disabled);
        assert_eq!(reconcile(key,&expected,false).unwrap(),Registration::Disabled);
    }
    #[test] fn actual_registry_conflicting_value_preserved(){
        let sandbox=Sandbox::new();let key=sandbox.key();
        let expected=command_for(&std::env::current_exe().unwrap()).unwrap();
        key.set("OTHER_VERSION_DO_NOT_TOUCH").unwrap();
        assert_eq!(state(key,&expected).unwrap(),Registration::Conflict);
        assert!(reconcile(key,&expected,true).is_err());
        assert!(reconcile(key,&expected,false).is_err());
        assert_eq!(key.get().unwrap().as_deref(),Some("OTHER_VERSION_DO_NOT_TOUCH"));
    }
    #[test] fn rejects_relative_or_missing_executable(){
        assert!(command_for(Path::new("relative.exe")).is_err());
        let missing=std::env::current_exe().unwrap().with_file_name("missing-rc21-acceptance-file.exe");
        assert!(command_for(&missing).is_err());
    }
}
