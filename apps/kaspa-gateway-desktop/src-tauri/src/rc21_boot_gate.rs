//! V24: operator-provisioned, digest-bound boot QA for the four existing slots.
#![cfg(windows)]
use crate::{rc21_boot_policy as policy,rc21_service_contract as contract,startup_gui_entry};
use serde::{Deserialize,Serialize};
use std::{fs::{self,File,OpenOptions},io::{Read,Write},os::windows::fs::{MetadataExt,OpenOptionsExt},path::{Path,PathBuf},sync::atomic::{AtomicU64,Ordering}};
static SEQ:AtomicU64=AtomicU64::new(0);
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
pub struct Grant{schema:u32,host:String,slot:String,sha256:String,nonce:String,qa_only:bool}
#[derive(Debug,Clone,Copy,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="snake_case")]
pub(crate) enum Phase{Ready,Claimed,Suppressed}
impl Phase{
    fn policy(self)->policy::Phase{match self{Self::Ready=>policy::Phase::Ready,Self::Claimed=>policy::Phase::Claimed,Self::Suppressed=>policy::Phase::Suppressed}}
    fn from_policy(p:policy::Phase)->Self{match p{policy::Phase::Ready=>Self::Ready,policy::Phase::Claimed=>Self::Claimed,policy::Phase::Suppressed=>Self::Suppressed}}
}
#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields)]
struct State{grant:Grant,phase:Phase}
fn err(e:impl std::fmt::Display)->String{e.to_string()}
fn bounded<T:serde::de::DeserializeOwned>(p:&Path)->Result<T,String>{
    let m=fs::symlink_metadata(p).map_err(err)?;
    if !m.is_file()||m.file_attributes()&0x400!=0||m.len()>4096{return Err("Unsafe QA boot record".into());}
    let mut bytes=Vec::new();File::open(p).map_err(err)?.take(4097).read_to_end(&mut bytes).map_err(err)?;
    if bytes.len()>4096{return Err("Oversized QA boot record".into());}
    serde_json::from_slice(&bytes).map_err(err)
}
pub fn load_grant(slot:contract::Slot,hash:&str)->Result<Grant,String>{
    let install=Path::new(contract::INSTALL_ROOT);
    startup_gui_entry::verify_plain_ancestry(install).map_err(err)?;
    let g:Grant=bounded(&install.join(format!("boot-{}-v1.json",slot.arg())))?;
    let host=std::env::var("COMPUTERNAME").map_err(err)?;
    if g.schema!=1||!g.qa_only||host.is_empty()||!g.host.eq_ignore_ascii_case(&host)||g.slot!=slot.arg()||!g.sha256.eq_ignore_ascii_case(hash)||!policy::valid_nonce(&g.nonce){return Err("Boot QA grant does not match host, slot, digest or nonce".into());}
    Ok(g)
}
fn path(g:&Grant)->Result<PathBuf,String>{
    if !policy::valid_nonce(&g.nonce){return Err("Invalid QA boot nonce".into());}
    let dir=Path::new(contract::DATA_ROOT).join("boot-state");
    startup_gui_entry::verify_plain_ancestry(&dir).map_err(err)?;
    let slot=contract::Slot::parse(&g.slot)?;
    Ok(dir.join(format!("{}-{}.json",slot.arg(),g.nonce)))
}
fn lock(g:&Grant)->Result<File,String>{
    let p=path(g)?.with_extension("lock");
    match fs::symlink_metadata(&p){
      Ok(m) if !m.is_file()||m.file_attributes()&0x400!=0=>return Err("Unsafe boot lock file".into()),
      Ok(_)=>(),
      Err(e) if e.kind()==std::io::ErrorKind::NotFound=>(),
      Err(e)=>return Err(err(e)),
    }
    OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(0).open(&p).map_err(err)
}
fn state(g:&Grant)->Result<State,String>{
    let s:State=bounded(&path(g)?)?;
    if s.grant!=*g{return Err("Boot state grant mismatch".into());}Ok(s)
}
fn replace(g:&Grant,expected:Phase,next:Phase)->Result<(),String>{
    let p=path(g)?;let old=state(g)?;
    if old.phase!=expected{return Err("Boot QA phase changed".into());}
    let data=State{grant:g.clone(),phase:next};
    let bytes=serde_json::to_vec_pretty(&data).map_err(err)?;
    let tmp=p.with_extension(format!("{}.{}.tmp",std::process::id(),SEQ.fetch_add(1,Ordering::Relaxed)));
    let mut f=OpenOptions::new().create_new(true).write(true).open(&tmp).map_err(err)?;
    let result=(||->std::io::Result<()>{f.write_all(&bytes)?;f.sync_all()?;drop(f);fs::rename(&tmp,&p)})();
    if result.is_err(){let _=fs::remove_file(&tmp);}result.map_err(err)?;
    if state(g)?!=data{return Err("Boot QA state readback differs".into());}Ok(())
}
/// Called only after entering SCM's service worker, before native node creation.
/// A missing state never implies consent. A crash leaves Claimed, hence held.
pub fn claim(g:&Grant)->Result<(),String>{
    let _guard=lock(g)?;
    let s=state(g)?;
    let next=policy::claim(s.phase.policy()).ok_or("Boot QA start held: state is claimed or manually suppressed")?;
    replace(g,s.phase,Phase::from_policy(next))
}
pub fn before_stop(g:&Grant,reason:policy::StopReason)->Result<(),String>{
    let _guard=lock(g)?;
    let s=state(g)?;let next=Phase::from_policy(policy::before_stop(s.phase.policy(),reason));
    if next!=s.phase{replace(g,s.phase,next)?;}Ok(())
}
pub fn after_stop(g:&Grant,reason:policy::StopReason,graceful:bool)->Result<(),String>{
    let _guard=lock(g)?;
    let s=state(g)?;let next=Phase::from_policy(policy::after_stop(s.phase.policy(),reason,graceful));
    if next!=s.phase{replace(g,s.phase,next)?;}Ok(())
}

// Explicit preference changes are allowed only by the qualified idle-service
// controller. An unclean Claimed record must never be automatically reset.
pub(crate) fn current_phase(g:&Grant)->Result<Phase,String>{Ok(state(g)?.phase)}
pub(crate) fn set_idle_consent(g:&Grant,enable:bool)->Result<(),String>{
    let _guard=lock(g)?;
    let s=state(g)?;
    if s.phase==Phase::Claimed{return Err("Prior boot claim not released".into());}
    let next=if enable{Phase::Ready}else{Phase::Suppressed};
    if s.phase!=next{replace(g,s.phase,next)?;}Ok(())
}
