//! Actual current-user GUI-only sign-in registration for verified internal installations.
//! Registry and host/executable-bound active receipt are both required. No node/bridge dispatch.
#![cfg(windows)]
use crate::{startup_gui_entry,windows_login_registration as reg};
use serde::{Deserialize,Serialize};
mod verified;
use std::{ffi::OsString,fs::{self,File,OpenOptions},io::{self,Write},os::windows::fs::MetadataExt,path::{Path,PathBuf},sync::{Mutex,atomic::{AtomicU64,Ordering}}};
const ROOT:&str="KaspaGateway-RC21-LoginQA";
const OPERATOR_ROOT:&str="KaspaGateway-Operator-Internal";
const DEPLOYMENT:&str="verified-gui-deployment-v1.json";
const EXE:&str="KaspaGatewayRC21.exe";
const RECEIPT:&str="active-login-v1.json";
static LOCK:Mutex<()>=Mutex::new(());
static SEQ:AtomicU64=AtomicU64::new(0);
fn invalid(s:&str)->io::Error{io::Error::new(io::ErrorKind::InvalidData,s)}
fn desktop_root()->io::Result<PathBuf>{
    Ok(startup_gui_entry::local_app_data()?.join("Programs").join("KaspaGateway").join("Current"))
}
pub(crate) fn is_desktop()->bool {
    desktop_root().and_then(|r|Ok(same_path(&std::env::current_exe()?,&r.join("KaspaGateway.exe")))).unwrap_or(false)
}
fn supported_root(current:&Path)->io::Result<Option<PathBuf>>{
    let base=startup_gui_entry::local_app_data()?;
    if is_desktop() && same_path(current,&desktop_root()?.join("KaspaGateway.exe")) { return Ok(Some(desktop_root()?)); }
    for name in [ROOT,OPERATOR_ROOT]{
        let root=base.join(name);
        if same_path(current,&root.join("bin").join(EXE)){return Ok(Some(root));}
    }
    Ok(None)
}
fn same_path(a:&Path,b:&Path)->bool{a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())}
fn plain_file(p:&Path)->io::Result<fs::Metadata>{
    let m=fs::symlink_metadata(p)?;
    if !m.is_file()||m.file_attributes()&0x400!=0{return Err(invalid("Unsafe login file"));}
    Ok(m)
}
fn host()->io::Result<String>{
    let h=std::env::var("COMPUTERNAME").map_err(|_|invalid("Host identity unavailable"))?;
    if h.trim().is_empty(){return Err(invalid("Host identity empty"));}Ok(h)
}
struct Installation {
    root: PathBuf,
    exe: PathBuf,
    host: String,
    image: verified::Image,
    // Keep the checked approval stable until this observation ends.
    _deployment: Option<File>,
}
fn installation()->io::Result<Installation>{
    let current=std::env::current_exe()?;
    let root=supported_root(&current)?.ok_or_else(||invalid("Login activation requires a verified installed GUI"))?;
    let desktop=is_desktop();
    let exe=if desktop{root.join("KaspaGateway.exe")}else{root.join("bin").join(EXE)};
    if desktop{startup_gui_entry::verify_plain_ancestry(&root)?;}else{
    for p in [&root, &root.join("bin"), &root.join("data"), &root.join("webview")]{
        startup_gui_entry::verify_plain_ancestry(p)?;
    }
    }
    let image=verified::Image::open(&exe)?;
    if exe.canonicalize()?!=current.canonicalize()?{return Err(invalid("Installed executable differs"));}
    let mut i=Installation{root,exe,host:host()?,image,_deployment:None};
    if desktop {
        // The per-user installer pins the payload and host at the stable product path.
        // Separate user consent is required before any sign-in dispatch.
        let (approval,raw)=verified::document(&i.root.join("installed-image.v1"))?;
        let text=std::str::from_utf8(&raw).map_err(|_|invalid("Invalid deployment encoding"))?;
        let mut fields=text.lines();
        if fields.next()!=Some("KaspaGateway/1") || fields.next()!=Some(i.host.as_str())
           || fields.next()!=Some(i.image.sha256()?) || fields.next().is_some(){
            return Err(invalid("Installed application identity mismatch"));
        }
        i._deployment=Some(approval);
    }else if i.root.file_name().is_some_and(|n|n==OPERATOR_ROOT){
        // Unlike a development checkout, the internal operator installation is
        // admitted only by an independent exact-binary, host-bound deployment
        // receipt. The active login consent is still separate and UI-controlled.
        let p=i.root.join(DEPLOYMENT);
        let (approval,raw)=verified::document(&p)?;
        let approved:ActiveLogin=serde_json::from_slice(&raw).map_err(|_|invalid("Malformed GUI deployment receipt"))?;
        if approved!=expected(&i)?{return Err(invalid("GUI deployment identity mismatch"));}
        i._deployment=Some(approval);
    }
    Ok(i)
}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
struct ActiveLogin{schema:u32,host:String,executable:String,sha256:String,gui_only:bool}
fn expected(i:&Installation)->io::Result<ActiveLogin>{
    Ok(ActiveLogin{schema:1,host:i.host.clone(),executable:i.exe.to_string_lossy().into_owned(),sha256:i.image.sha256()?.to_owned(),gui_only:true})
}
fn read_receipt(i: &Installation) -> io::Result<Option<(File, ActiveLogin)>> {
    let (guard, raw) = match verified::document(&i.root.join(RECEIPT)) {
        Ok(record) => record,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let receipt = serde_json::from_slice(&raw).map_err(|_| invalid("Malformed login receipt"))?;
    Ok(Some((guard, receipt)))
}
fn save_receipt(i:&Installation,receipt:&ActiveLogin)->io::Result<()>{
    let p=i.root.join(RECEIPT);
    if p.exists(){plain_file(&p)?;}
    let tmp=i.root.join(format!("active-login.{}.{}.tmp",std::process::id(),SEQ.fetch_add(1,Ordering::Relaxed)));
    let bytes=serde_json::to_vec_pretty(receipt).map_err(io::Error::other)?;
    let mut f=OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let result=(||{f.write_all(&bytes)?;f.sync_all()?;drop(f);fs::rename(&tmp,&p)})();
    if result.is_err(){let _=fs::remove_file(&tmp);}result
}
fn observe(i: &Installation) -> io::Result<(reg::Registration, bool)> {
    let registration = reg::inspect(&i.exe)?;
    if registration != reg::Registration::Enabled {
        return Ok((registration, false));
    }
    let held = read_receipt(i)?;
    let live = match &held {
        Some((_, consent)) => consent == &expected(i)?,
        None => false,
    };
    if reg::inspect(&i.exe)? != registration {
        return Err(invalid("Login registration changed during verification"));
    }
    Ok((registration, live))
}
fn active(i: &Installation) -> io::Result<bool> {
    observe(i).map(|(_, live)| live)
}
#[derive(Serialize)]
pub struct LoginStatus{pub(crate) eligible:bool,pub(crate) registration:String,pub(crate) active:bool,detail:String}
fn state(i:&Installation)->io::Result<LoginStatus>{
    let (registration,live)=observe(i)?;
    Ok(LoginStatus{eligible:true,registration:match registration{reg::Registration::Enabled=>"ENABLED",reg::Registration::Disabled=>"DISABLED",reg::Registration::Conflict=>"CONFLICT"}.into(),active:live,detail:if live{"Registered and active for GUI only".into()}else if registration==reg::Registration::Conflict{"Different registration; preserved".into()}else if registration==reg::Registration::Enabled{"Registration/receipt mismatch; launch held".into()}else{"GUI sign-in disabled".into()}})
}
#[tauri::command]
pub fn kgw_login_activation_status_v1()->Result<LoginStatus,String>{
    let _guard=LOCK.lock().map_err(|_|"Login activation lock unavailable")?;
    match installation(){
        Ok(i)=>state(&i).map_err(|e|e.to_string()),
        Err(e)=>Ok(LoginStatus{eligible:false,registration:"UNAVAILABLE".into(),active:false,detail:e.to_string()})
    }
}
#[tauri::command(async)]
pub fn kgw_login_activation_set_v1(enable:bool)->Result<LoginStatus,String>{
    let _guard=LOCK.lock().map_err(|_|"Login activation lock unavailable")?;
    let i=installation().map_err(|e|e.to_string())?;
    let change=||->io::Result<LoginStatus>{
        let existing=reg::inspect(&i.exe)?;
        if existing==reg::Registration::Conflict{return Err(invalid("Conflicting Windows startup entry preserved"));}
        if enable{
            if existing==reg::Registration::Enabled&&!active(&i)?{return Err(invalid("Disable mismatched registration before enabling"));}
            if !active(&i)?{
                save_receipt(&i,&expected(&i)?)?;
                reg::set_for_current_user(&i.exe,true)?;
            }
            if !active(&i)?{return Err(invalid("Activation readback failed"));}
        }else{
            reg::set_for_current_user(&i.exe,false)?;
            let p=i.root.join(RECEIPT);
            match plain_file(&p){Ok(_)=>fs::remove_file(&p)?,Err(e) if e.kind()==io::ErrorKind::NotFound=>(),Err(e)=>return Err(e)}
            if reg::inspect(&i.exe)?!=reg::Registration::Disabled{return Err(invalid("Disable readback failed"));}
        }
        state(&i)
    };
    change().map_err(|e|e.to_string())
}
/// Called only at single-threaded process entry, before Tauri/runtime initialization.
/// Ordinary installed QA GUI and registered GUI use the same isolated data root.
pub fn prepare_entry(args:&[OsString])->io::Result<()>{
    use startup_gui_entry::EntryKind;
    let login = match startup_gui_entry::classify_entry(args)? {
        EntryKind::OrdinaryGui => false,
        EntryKind::RegisteredGui => true,
        EntryKind::NonGui => return Ok(()),
    };
    if is_desktop() && !login { return Ok(()); }
    if supported_root(&std::env::current_exe()?)?.is_none(){
        return if login{Err(invalid("Unapproved login installation"))}else{Ok(())};
    }
    let i=installation()?;
    if login&&!active(&i)?{return Err(invalid("Login registration/active receipt not verified"));}
    if is_desktop(){return Ok(())}
    // Windows environment updates occur before any application-owned thread starts.
    unsafe{
        std::env::set_var("KASPA_GATEWAY_DATA_DIR",i.root.join("data"));
        std::env::set_var("WEBVIEW2_USER_DATA_FOLDER",i.root.join("webview"));
        std::env::set_var("KGW_E2E_REQUIRE_LOOPBACK_BRIDGE","1");
    }
    Ok(())
}
pub fn installed_qa_root()->Option<PathBuf>{if is_desktop(){return None} installation().ok().map(|i|i.root)}

pub(crate) struct OperatorContext{pub root:PathBuf,pub host:String,pub sha256:String,pub login_active:bool}
/// Return both views of the same verified installation without rehashing or
/// re-reading registration independently for the settings panel.
pub(crate) fn operator_snapshot() -> Result<Option<(OperatorContext, LoginStatus)>, String> {
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    let base = startup_gui_entry::local_app_data().map_err(|e| e.to_string())?.join(OPERATOR_ROOT);
    if !is_desktop() && !same_path(&current, &base.join("bin").join(EXE)) {
        return Ok(None);
    }
    let _guard = LOCK.lock().map_err(|_| "Login activation lock unavailable")?;
    let i = installation().map_err(|e| e.to_string())?;
    let status = state(&i).map_err(|e| e.to_string())?;
    let sha256 = i.image.sha256().map_err(|e| e.to_string())?.to_owned();
    let ctx = OperatorContext { root: i.root, host: i.host, sha256, login_active: status.active };
    Ok(Some((ctx, status)))
}

pub(crate) fn operator_context() -> Result<Option<OperatorContext>, String> {
    operator_snapshot().map(|pair| pair.map(|(ctx, _)| ctx))
}
