//! Local, explicitly attached node stdout/stderr. No remote fetch or runtime control.
use std::{fs::File, io::{Read,Seek,SeekFrom}, path::{Path,PathBuf}};
const MAX_BYTES:u64=128*1024;
use std::sync::atomic::{AtomicBool, Ordering};

// Acquire before scheduling any blocking task. Keep the permit in the task
// itself, even when the frontend request is abandoned or times out.
static READ_BUSY: AtomicBool = AtomicBool::new(false);
pub(crate) struct RawReadPermit<'a>(&'a AtomicBool);
impl<'a> RawReadPermit<'a> {
    fn try_acquire(busy: &'a AtomicBool) -> Option<Self> {
        busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok()
            .map(|_| Self(busy))
    }
}
impl Drop for RawReadPermit<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
pub(crate) fn try_read_permit() -> Option<RawReadPermit<'static>> {
    RawReadPermit::try_acquire(&READ_BUSY)
}


#[derive(Debug,PartialEq,Eq)]
pub struct RawSnapshot {pub pid:u32,pub text:String}
fn source_prefix(network:&str,stream:&str)->Result<&'static str,String>{
    if !matches!(stream,"stdout"|"stderr"){return Err("Unknown raw stream".into())}
    match network {
        "mainnet"=>Ok("KGW_LOCAL_NODE_MAINNET"),
        "testnet10"=>Ok("KGW_LOCAL_NODE_TESTNET10"),
        _=>Err("Unsupported local node source".into()),
    }
}
fn tail(mut f:File)->Result<String,String>{
    let len=f.metadata().map_err(|_|"Raw log metadata unavailable")?.len();
    let start=len.saturating_sub(MAX_BYTES);
    let boundary = if start==0 { true } else {
        f.seek(SeekFrom::Start(start-1)).map_err(|_|"Raw log seek failed")?;
        let mut byte=[0u8;1];f.read_exact(&mut byte).map_err(|_|"Raw log boundary unavailable")?;
        byte[0]==b'\n'
    };
    f.seek(SeekFrom::Start(start)).map_err(|_|"Raw log seek failed")?;
    let mut bytes=Vec::with_capacity(MAX_BYTES as usize);
    f.take(len-start).read_to_end(&mut bytes).map_err(|_|"Raw log read failed")?;
    // If the bounded tail starts inside a record, discard only the first
    // partial line. Preserve remaining bytes, including whitespace and CRLF.
    if !boundary {
        let Some(i)=bytes.iter().position(|b|*b==b'\n') else{return Ok(String::new())};
        bytes.drain(..=i);
    }
    String::from_utf8(bytes).map_err(|_|"Invalid UTF-8; no substituted log text".into())
}
#[cfg(windows)]
mod windows {
    use super::*;
    use std::{ffi::{c_void,OsString},os::windows::{ffi::{OsStrExt,OsStringExt},fs::{MetadataExt,OpenOptionsExt}},path::{Component,Prefix}};
    type Handle=*mut c_void;
    #[repr(C)]
    #[derive(Default)]
    struct FileTime{low:u32,high:u32}
    impl FileTime{fn ticks(&self)->u64{(u64::from(self.high)<<32)|u64::from(self.low)}}
    #[link(name="kernel32")]
    unsafe extern "system"{
        fn GetDriveTypeW(root:*const u16)->u32;
        fn OpenProcess(access:u32,inherit:i32,pid:u32)->Handle;
        fn CloseHandle(h:Handle)->i32;
        fn GetProcessTimes(h:Handle,creation:*mut FileTime,exit:*mut FileTime,kernel:*mut FileTime,user:*mut FileTime)->i32;
        fn QueryFullProcessImageNameW(h:Handle,flags:u32,buf:*mut u16,len:*mut u32)->i32;
        fn WaitForSingleObject(h:Handle,ms:u32)->u32;
    }
    struct Owner(Handle);
    impl Drop for Owner{fn drop(&mut self){unsafe{CloseHandle(self.0);}}}
    impl Owner {
        fn alive(&self)->bool{unsafe{WaitForSingleObject(self.0,0)==258}}
        fn open(pid:u32,created:u64,exe:&Path)->Result<Self,String>{
            // Read-only process identity and wait access. No privilege changes.
            if pid==0||created==0{return Err("Invalid local process identity".into())}
            let h=unsafe{OpenProcess(0x1000|0x0010_0000,0,pid)};
            if h.is_null(){return Err("Local node process unavailable".into())}
            let owner=Self(h);
            let(mut c,mut e,mut k,mut u)=(FileTime::default(),FileTime::default(),FileTime::default(),FileTime::default());
            if !owner.alive()||unsafe{GetProcessTimes(h,&mut c,&mut e,&mut k,&mut u)}==0||c.ticks()!=created{
                return Err("Local node process identity changed".into())
            }
            let mut buf=vec![0u16;32768];let mut n=buf.len() as u32;
            if unsafe{QueryFullProcessImageNameW(h,0,buf.as_mut_ptr(),&mut n)}==0{return Err("Local executable identity unavailable".into())}
            let actual=PathBuf::from(OsString::from_wide(&buf[..n as usize]));
            let observed=actual.canonicalize().map_err(|_|"Local executable unavailable")?;
            let expected=exe.canonicalize().map_err(|_|"Configured executable unavailable")?;
            if !observed.to_string_lossy().eq_ignore_ascii_case(&expected.to_string_lossy())||!owner.alive(){return Err("Local executable identity mismatch".into())}
            Ok(owner)
        }
    }
    fn local_plain(path:&Path)->Result<(),String>{
        let mut parts=path.components();
        let Some(Component::Prefix(prefix))=parts.next()else{return Err("Local absolute path required".into())};
        let Prefix::Disk(drive)=prefix.kind()else{return Err("Network and device paths are not permitted".into())};
        if !matches!(parts.next(),Some(Component::RootDir)){return Err("Local absolute path required".into())}
        let root=format!("{}:\\",drive as char);
        let wide:Vec<u16>=root.encode_utf16().chain(Some(0)).collect();
        if unsafe{GetDriveTypeW(wide.as_ptr())}!=3{return Err("Only a fixed local disk is supported".into())}
        let mut current=PathBuf::from(root);
        for part in parts{
            let Component::Normal(name)=part else{return Err("Unexpected log path component".into())};
            if name.encode_wide().any(|u|u==0||u==u16::from(b':')){return Err("Alternate streams are not permitted".into())}
            current.push(name);
            let md=std::fs::symlink_metadata(&current).map_err(|_|"Configured local path unavailable")?;
            if md.file_attributes()&0x400!=0{return Err("Reparse-point path not permitted".into())}
        }
        Ok(())
    }
    fn open_log(dir:&Path,stream:&str)->Result<File,String>{
        local_plain(dir)?;
        if !dir.is_dir(){return Err("Configured log directory unavailable".into())}
        let file=dir.join(if stream=="stdout"{"stdout.log"}else{"stderr.log"});
        local_plain(&file)?;
        let f=std::fs::OpenOptions::new().read(true).share_mode(1|2|4)
            .custom_flags(0x0020_0000).open(&file).map_err(|_|"Local raw log could not be opened")?;
        let md=f.metadata().map_err(|_|"Local raw log metadata unavailable")?;
        if !md.is_file()||md.file_attributes()&0x400!=0{return Err("Local raw log must be a regular file".into())}
        Ok(f)
    }
    pub(super) fn read(prefix:&str,stream:&str)->Result<Option<RawSnapshot>,String>{
        let get=|suffix:&str|std::env::var_os(format!("{prefix}_{suffix}"));
        let (pid,created,exe,dir)=(get("PID"),get("CREATED_FILETIME"),get("EXE"),get("LOG_DIR"));
        if pid.is_none()&&created.is_none()&&exe.is_none()&&dir.is_none(){return Ok(None)}
        let pid=pid.and_then(|v|v.into_string().ok()).and_then(|v|v.parse::<u32>().ok()).ok_or("Missing local PID")?;
        let created=created.and_then(|v|v.into_string().ok()).and_then(|v|v.parse::<u64>().ok()).ok_or("Missing local creation identity")?;
        let exe=PathBuf::from(exe.ok_or("Missing configured node executable")?);
        let dir=PathBuf::from(dir.ok_or("Missing configured local log directory")?);
        local_plain(&exe)?;
        if !exe.file_name().and_then(|n|n.to_str()).is_some_and(|n|n.eq_ignore_ascii_case("kaspad.exe")){return Err("Expected the local node executable kaspad.exe".into())}
        let owner=Owner::open(pid,created,&exe)?;
        let text=tail(open_log(&dir,stream)?)?;
        if !owner.alive(){return Err("Local node exited during reading".into())}
        Ok(Some(RawSnapshot{pid,text}))
    }
    #[cfg(test)]
    mod tests{
        use super::*;
        #[test]fn rejects_remote_or_nonabsolute_paths(){
            for p in [r"\\server\share",r"\\?\C:\Windows",r"C:relative",r"relative"]{
                assert!(local_plain(Path::new(p)).is_err(),"{p}");
            }
        }
        #[test]fn invalid_owner_identity_denied(){
            assert!(Owner::open(0,0,Path::new("kaspad.exe")).is_err());
            assert!(Owner::open(std::process::id(),1,&std::env::current_exe().unwrap()).is_err());
        }
    }
}
pub fn read_configured(network:&str,stream:&str)->Result<Option<RawSnapshot>,String>{
    let prefix=source_prefix(network,stream)?;
    #[cfg(windows)] { windows::read(prefix,stream) }
    #[cfg(not(windows))] { let _=prefix;Ok(None) }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn fixture(name:&str)->PathBuf{
        std::env::temp_dir().join(format!("kgw-v43-{}-{}-{}.log",std::process::id(),name,std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()))
    }
    fn fixture_read(name:&str,bytes:&[u8])->Result<String,String>{
        let p=fixture(name);std::fs::write(&p,bytes).unwrap();let result=tail(File::open(&p).unwrap());std::fs::remove_file(p).unwrap();result
    }
    #[test]fn exact_bytes_preserve_crlf_spacing_and_blank_lines(){
        let bytes=b"2026-11-30 [INFO ]  accepted\r\n\r\n  leading and trailing  \n<raw>&\n";
        assert_eq!(fixture_read("exact",bytes).unwrap().as_bytes(),bytes);
    }
    #[test]fn bounded_tail_preserves_complete_lines(){
        let mut data=vec![b'x';MAX_BYTES as usize+4096];
        data.extend_from_slice(b"\nraw line\r\nnext line\n");
        assert_eq!(fixture_read("tail",&data).unwrap(),"raw line\r\nnext line\n");
    }
    #[test]fn empty_file_is_empty_not_synthetic_status(){assert_eq!(fixture_read("empty",b"").unwrap(),"")}
    #[test]fn invalid_utf8_not_replaced(){assert!(fixture_read("invalid",&[0xff,0xfe]).is_err())}
    #[test]
    fn read_permit_rejects_concurrent_requests_and_recovers() {
        let busy = AtomicBool::new(false);
        let first = RawReadPermit::try_acquire(&busy).unwrap();
        std::thread::scope(|scope| {
            for _ in 0..32 {
                scope.spawn(|| assert!(RawReadPermit::try_acquire(&busy).is_none()));
            }
        });
        drop(first);
        let next = RawReadPermit::try_acquire(&busy).unwrap();
        assert!(RawReadPermit::try_acquire(&busy).is_none());
        drop(next);
        assert!(RawReadPermit::try_acquire(&busy).is_some());
    }

    #[test]
    fn read_permit_releases_on_worker_unwind() {
        let busy = AtomicBool::new(false);
        let result = std::panic::catch_unwind(|| {
            let _permit = RawReadPermit::try_acquire(&busy).unwrap();
            panic!("simulated worker failure");
        });
        assert!(result.is_err());
        assert!(RawReadPermit::try_acquire(&busy).is_some());
    }

    #[test]fn only_explicit_local_node_stream_keys(){
        assert_eq!(source_prefix("mainnet","stderr").unwrap(),"KGW_LOCAL_NODE_MAINNET");
        assert_eq!(source_prefix("testnet10","stdout").unwrap(),"KGW_LOCAL_NODE_TESTNET10");
        for (n,s) in [("remote","stdout"),("testnet13","stdout"),("mainnet","miner"),("mainnet","../../x"),("bridge","stdout")]{assert!(source_prefix(n,s).is_err())}
    }
}
