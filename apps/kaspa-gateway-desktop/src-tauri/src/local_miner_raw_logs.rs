//! Separate bounded, process-local buffers for actual native miner output.
//! A session is created only for a controlled local Testnet10 bridge.
use std::{collections::VecDeque,sync::{Arc,Mutex,OnceLock}};
const PREFIX:&str="KGW_MINER_RAW_V1 ";
const MAX_EVENT:usize=16*1024;
const MAX_BYTES:usize=128*1024;
const MAX_EVENTS:usize=512;
#[derive(Default)]
struct Buffer{events:VecDeque<String>,bytes:usize,discarded:u64}
impl Buffer{
 fn push(&mut self,text:String){
  while self.bytes+text.len()>MAX_BYTES||self.events.len()>=MAX_EVENTS {
   if let Some(s)=self.events.pop_front(){self.bytes-=s.len();self.discarded=self.discarded.saturating_add(1);}else{break;}
  }
  self.bytes+=text.len();self.events.push_back(text);
 }
 fn text(&self)->String{self.events.iter().map(String::as_str).collect()}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum ReaderState{Waiting,Open,Ended}
impl ReaderState{fn label(self)->&'static str{match self{Self::Waiting=>"waiting",Self::Open=>"open",Self::Ended=>"ended"}}}
pub(crate) struct Session{pid:u32,epoch:String,cpu:Buffer,gpu:Buffer,invalid:u64,reader:ReaderState}
pub(crate) type Handle=Arc<Mutex<Session>>;
/// One reader owns one session. EOF, read failure or unwind closes only that session.
pub(crate) struct ReaderLease{session:Handle}
impl std::ops::Deref for ReaderLease{type Target=Handle;fn deref(&self)->&Handle{&self.session}}
impl Drop for ReaderLease{fn drop(&mut self){lock(&self.session).reader=ReaderState::Ended;}}
fn registry()->&'static Mutex<Option<Handle>>{static REG:OnceLock<Mutex<Option<Handle>>>=OnceLock::new();REG.get_or_init(||Mutex::new(None))}
fn lock<T>(m:&Mutex<T>)->std::sync::MutexGuard<'_,T>{m.lock().unwrap_or_else(|e|e.into_inner())}
pub(crate) fn reset(network:&str,pid:u32,epoch:Option<&str>){
 if network!="testnet10"{return;}
 *lock(registry())=epoch.filter(|v|pid>0&&v.parse::<u64>().is_ok_and(|n|n>0&&n.to_string()==*v)).map(|v|Arc::new(Mutex::new(Session{pid,epoch:v.to_owned(),cpu:Buffer::default(),gpu:Buffer::default(),invalid:0,reader:ReaderState::Waiting})));
}
pub(crate) fn attach(role:&str,network:&str,stream:&str,pid:u32)->Option<ReaderLease>{
 if role!="bridge"||network!="testnet10"||stream!="stderr"{return None;}
 let current=lock(registry());let s=current.as_ref()?.clone();
 {let mut guard=lock(&s);if guard.pid!=pid||guard.reader!=ReaderState::Waiting{return None;}guard.reader=ReaderState::Open;}
 Some(ReaderLease{session:s})
}
fn unhex(s:&str)->Option<String>{
 if s.len()%2!=0||s.len()>MAX_EVENT*2{return None;}
 fn nibble(b:u8)->Option<u8>{match b{b'0'..=b'9'=>Some(b-b'0'),b'a'..=b'f'=>Some(b-b'a'+10),_=>None}}
 let bytes=s.as_bytes().chunks_exact(2).map(|p|Some(nibble(p[0])?*16+nibble(p[1])?)).collect::<Option<Vec<u8>>>()?;
 let text=String::from_utf8(bytes).ok()?;text.ends_with('\n').then_some(text)
}
/// Consume only the private source protocol on the matching local stderr reader.
/// Ordinary bridge output is never classified from its wording.
pub(crate) fn capture(handle:&Handle,line:&str)->bool{
 let Some(rest)=line.strip_prefix(PREFIX) else{return false;};
 let mut s=lock(handle);
 if s.reader!=ReaderState::Open{return true;}
 let mut fields=rest.splitn(4,' ');
 let epoch=fields.next();let engine=fields.next();let level=fields.next();let payload=fields.next();
 if epoch!=Some(s.epoch.as_str())||!matches!(engine,Some("cpu"|"gpu")){s.invalid=s.invalid.saturating_add(1);return true;}
 if level==Some("dropped")&&payload==Some("-"){let b=if engine==Some("cpu"){&mut s.cpu}else{&mut s.gpu};b.discarded=b.discarded.saturating_add(1);return true;}
 if !matches!(level,Some("stderr"|"info"|"warn"|"error")){s.invalid=s.invalid.saturating_add(1);return true;}
 let Some(text)=payload.and_then(unhex) else{s.invalid=s.invalid.saturating_add(1);return true;};
 let b=if engine==Some("cpu"){&mut s.cpu}else{&mut s.gpu};b.push(text);true
}
pub(crate) struct Snapshot{pub pid:u32,pub epoch:String,pub text:String,pub discarded:u64,pub invalid:u64}
pub(crate) fn snapshot(network:&str,engine:&str)->Option<Snapshot>{
 if network!="testnet10"||!matches!(engine,"cpu"|"gpu"){return None;}
 let current=lock(registry());let s=lock(current.as_ref()?);
 let b=if engine=="cpu"{&s.cpu}else{&s.gpu};
 Some(Snapshot{pid:s.pid,epoch:s.epoch.clone(),text:b.text(),discarded:b.discarded,invalid:s.invalid})
}
pub(crate) struct PairSnapshot{
 pub pid:u32,pub epoch:String,pub reader_state:&'static str,pub cpu_text:String,pub gpu_text:String,
 pub cpu_discarded:u64,pub gpu_discarded:u64,pub invalid:u64
}
/// Both engines and their source identity are copied under one session lock.
/// The registry lock also prevents a concurrent reset from interleaving the pair.
pub(crate) fn snapshot_pair(network:&str)->Option<PairSnapshot>{
 if network!="testnet10"{return None;}
 let current=lock(registry());let s=lock(current.as_ref()?);
 Some(PairSnapshot{pid:s.pid,epoch:s.epoch.clone(),reader_state:s.reader.label(),
 cpu_text:s.cpu.text(),gpu_text:s.gpu.text(),cpu_discarded:s.cpu.discarded,gpu_discarded:s.gpu.discarded,invalid:s.invalid})
}
#[cfg(test)]
mod tests{
 use super::*;
 fn isolated()->Handle{Arc::new(Mutex::new(Session{pid:42,epoch:"123".into(),cpu:Buffer::default(),gpu:Buffer::default(),invalid:0,reader:ReaderState::Open}))}
 #[test]fn raw_text_and_engine_scope_are_exact(){
  let s=isolated();assert!(!capture(&s,"CPU miner work: words alone are not attribution"));
  assert!(capture(&s,"KGW_MINER_RAW_V1 123 cpu info 202020410d0a0a"));
  assert!(capture(&s,"KGW_MINER_RAW_V1 123 gpu stderr 470a"));
  let r=lock(&s);assert_eq!(r.cpu.events[0],"   A\r\n\n");assert_eq!(r.gpu.events[0],"G\n");assert_eq!(r.invalid,0);
 }
 #[test]fn wrong_epoch_bad_encoding_and_unknown_engine_never_display(){
  let s=isolated();for x in ["KGW_MINER_RAW_V1 124 cpu info 410a","KGW_MINER_RAW_V1 123 node info 410a","KGW_MINER_RAW_V1 123 gpu info ff0a","KGW_MINER_RAW_V1 123 gpu info 41","KGW_MINER_RAW_V1 123 gpu other 410a"]{assert!(capture(&s,x));}
  let r=lock(&s);assert!(r.cpu.events.is_empty()&&r.gpu.events.is_empty());assert_eq!(r.invalid,5);
 }
 #[test]fn bounded_tail_keeps_complete_original_events(){
  let mut b=Buffer::default();for _ in 0..600{b.push(" x\n".into())}assert_eq!(b.events.len(),512);assert_eq!(b.discarded,88);assert_eq!(b.bytes,1536);
  for _ in 0..12{b.push("x".repeat(MAX_EVENT-1)+"\n")}assert!(b.bytes<=MAX_BYTES);assert!(b.events.iter().all(|e|e.ends_with('\n')));
 }
 #[test]fn drop_record_is_metadata_not_text(){let s=isolated();assert!(capture(&s,"KGW_MINER_RAW_V1 123 gpu dropped -"));let r=lock(&s);assert_eq!(r.gpu.discarded,1);assert!(r.gpu.events.is_empty());}
 // Registry tests share a mutex so the normal cargo test runner may run in parallel.
 static REG_TEST:Mutex<()>=Mutex::new(());
 #[test]fn session_replacement_and_reader_identity(){
  let _test=lock(&REG_TEST);
  reset("testnet10",42,Some("123"));let old=attach("bridge","testnet10","stderr",42).unwrap();
  assert!(attach("bridge","testnet10","stderr",42).is_none());
  assert!(attach("node","testnet10","stderr",42).is_none());assert!(attach("bridge","mainnet","stderr",42).is_none());assert!(attach("bridge","testnet10","stdout",42).is_none());assert!(attach("bridge","testnet10","stderr",43).is_none());
  assert!(capture(&old,"KGW_MINER_RAW_V1 123 cpu info 410a"));assert_eq!(snapshot("testnet10","cpu").unwrap().text,"A\n");
  reset("testnet10",43,Some("456"));assert!(capture(&old,"KGW_MINER_RAW_V1 123 cpu info 420a"));assert_eq!(snapshot("testnet10","cpu").unwrap().text,"");
  let fresh=attach("bridge","testnet10","stderr",43).unwrap();drop(old);
  assert_eq!(snapshot_pair("testnet10").unwrap().reader_state,"open");
  assert!(snapshot("mainnet","cpu").is_none());assert!(snapshot("testnet10","node").is_none());drop(fresh);
  reset("testnet10",44,None);assert!(snapshot("testnet10","gpu").is_none());
 }
 #[test]fn retained_text_is_not_live_and_pair_identity_is_single(){
  let _test=lock(&REG_TEST);
  reset("testnet10",81,Some("555"));assert_eq!(snapshot_pair("testnet10").unwrap().reader_state,"waiting");
  let r=attach("bridge","testnet10","stderr",81).unwrap();
  assert!(capture(&r,"KGW_MINER_RAW_V1 555 cpu stderr 2020430a"));assert!(capture(&r,"KGW_MINER_RAW_V1 555 gpu info 470a"));
  let p=snapshot_pair("testnet10").unwrap();assert_eq!((p.pid,p.epoch.as_str(),p.reader_state),(81,"555","open"));assert_eq!((p.cpu_text.as_str(),p.gpu_text.as_str()),("  C\n","G\n"));
  let handle=Arc::clone(&r);drop(r);assert_eq!(snapshot_pair("testnet10").unwrap().reader_state,"ended");
  assert!(capture(&handle,"KGW_MINER_RAW_V1 555 gpu info 580a"));
  let p=snapshot_pair("testnet10").unwrap();assert_eq!(p.gpu_text,"G\n");assert_eq!(p.cpu_text,"  C\n");
  assert!(attach("bridge","testnet10","stderr",81).is_none());reset("testnet10",0,Some("555"));assert!(snapshot_pair("testnet10").is_none());
 }
 #[test]fn pair_does_not_mix_concurrent_registry_replacements(){
  let _test=lock(&REG_TEST);
  reset("testnet10",71,Some("71"));let r=attach("bridge","testnet10","stderr",71).unwrap();
  capture(&r,"KGW_MINER_RAW_V1 71 cpu info 410a");capture(&r,"KGW_MINER_RAW_V1 71 gpu info 420a");
  let t=std::thread::spawn(move||{for i in 72..200{let epoch=i.to_string();reset("testnet10",i,Some(&epoch));let q=attach("bridge","testnet10","stderr",i).unwrap();capture(&q,&format!("KGW_MINER_RAW_V1 {epoch} cpu info 430a"));capture(&q,&format!("KGW_MINER_RAW_V1 {epoch} gpu info 440a"));}});
  while !t.is_finished(){let p=snapshot_pair("testnet10").unwrap();assert_eq!(p.pid.to_string(),p.epoch);if p.pid==71{assert_eq!(p.cpu_text,"A\n");assert_eq!(p.gpu_text,"B\n");}else{assert!(p.cpu_text.is_empty()||p.cpu_text=="C\n");assert!(p.gpu_text.is_empty()||p.gpu_text=="D\n");}}
  t.join().unwrap();drop(r);reset("testnet10",200,None);
 }
}
