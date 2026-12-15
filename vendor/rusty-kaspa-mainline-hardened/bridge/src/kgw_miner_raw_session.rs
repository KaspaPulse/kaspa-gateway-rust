//! Bounded native miner message buffers. The producer belongs to one local
//! owner/session and one engine generation. Readers cannot inject messages.
use std::{collections::VecDeque,fmt::{self,Write as _},sync::{Arc,Mutex}};

const MAX_EVENT:usize=16*1024;
const MAX_BYTES:usize=128*1024;
const MAX_EVENTS:usize=512;

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum RawEngineKind { Cpu, Gpu }

#[derive(Default)]
struct EngineBuffer{
    generation:u64,
    active:bool,
    events:VecDeque<String>,
    bytes:usize,
    discarded:u64,
}
impl EngineBuffer{
    fn discard(&mut self){self.discarded=self.discarded.saturating_add(1);}
    fn push(&mut self,text:String){
        while self.bytes+text.len()>MAX_BYTES||self.events.len()>=MAX_EVENTS{
            if let Some(old)=self.events.pop_front(){self.bytes-=old.len();self.discard();}else{break;}
        }
        self.bytes+=text.len();self.events.push_back(text);
    }
    fn snapshot(&self)->EngineRawSnapshot{
        EngineRawSnapshot{generation:self.generation,active:self.active,
            text:self.events.iter().map(String::as_str).collect(),discarded:self.discarded}
    }
}
struct State{pid:u32,epoch:u64,open:bool,cpu:EngineBuffer,gpu:EngineBuffer}
impl State{
    fn engine_mut(&mut self,kind:RawEngineKind)->&mut EngineBuffer{
        match kind{RawEngineKind::Cpu=>&mut self.cpu,RawEngineKind::Gpu=>&mut self.gpu}
    }
}

#[derive(Clone,Debug,Eq,PartialEq)]
pub struct EngineRawSnapshot{pub generation:u64,pub active:bool,pub text:String,pub discarded:u64}
#[derive(Clone,Debug,Eq,PartialEq)]
pub struct MinerRawSnapshot{
    pub worker_pid:u32,pub bridge_epoch:u64,pub session_open:bool,
    pub cpu:EngineRawSnapshot,pub gpu:EngineRawSnapshot,
}
#[derive(Clone)]
pub struct RawMinerReader{state:Arc<Mutex<State>>}
impl RawMinerReader{
    pub fn snapshot(&self)->Option<MinerRawSnapshot>{
        let s=self.state.lock().ok()?;
        Some(MinerRawSnapshot{worker_pid:s.pid,bridge_epoch:s.epoch,session_open:s.open,
            cpu:s.cpu.snapshot(),gpu:s.gpu.snapshot()})
    }
}

/// Unique owner. Dropping it invalidates every outstanding writer immediately.
pub struct RawMinerSession{state:Arc<Mutex<State>>}
impl RawMinerSession{
    pub fn new(worker_pid:u32,bridge_epoch:u64)->Result<Self,&'static str>{
        if worker_pid!=std::process::id()||bridge_epoch==0{return Err("invalid local raw miner scope");}
        Ok(Self{state:Arc::new(Mutex::new(State{pid:worker_pid,epoch:bridge_epoch,open:true,
            cpu:EngineBuffer::default(),gpu:EngineBuffer::default()}))})
    }
    pub fn reader(&self)->RawMinerReader{RawMinerReader{state:Arc::clone(&self.state)}}
    pub fn begin(&mut self,kind:RawEngineKind)->Result<RawEngineWriter,&'static str>{
        let mut s=self.state.lock().map_err(|_|"raw miner state poisoned")?;
        if !s.open{return Err("raw miner session ended");}
        let b=s.engine_mut(kind);
        if b.active{return Err("previous engine writer still active");}
        let generation=b.generation.checked_add(1).ok_or("raw miner generation exhausted")?;
        *b=EngineBuffer{generation,active:true,..Default::default()};
        Ok(RawEngineWriter{lease:Arc::new(WriterLease{state:Arc::clone(&self.state),kind,generation})})
    }
}
impl Drop for RawMinerSession{
    fn drop(&mut self){
        if let Ok(mut s)=self.state.lock(){s.open=false;s.cpu.active=false;s.gpu.active=false;}
    }
}
struct WriterLease{state:Arc<Mutex<State>>,kind:RawEngineKind,generation:u64}
impl Drop for WriterLease{
    fn drop(&mut self){
        if let Ok(mut s)=self.state.lock(){
            let b=s.engine_mut(self.kind);
            if b.generation==self.generation{b.active=false;}
        }
    }
}
#[derive(Clone)]
pub struct RawEngineWriter{lease:Arc<WriterLease>}
impl RawEngineWriter{
    pub fn kind(&self)->RawEngineKind{self.lease.kind}
    /// Format at most one bounded complete original message. No synthetic lines.
    pub(crate) fn emit(&self,message:fmt::Arguments<'_>){
        struct Bounded(String);
        impl fmt::Write for Bounded{
            fn write_str(&mut self,text:&str)->fmt::Result{
                if self.0.len().saturating_add(text.len())>MAX_EVENT{return Err(fmt::Error);}
                self.0.push_str(text);Ok(())
            }
        }
        let mut text=Bounded(String::new());
        let valid=write!(&mut text,"{message}\n").is_ok();
        if let Ok(mut s)=self.lease.state.lock(){
            if !s.open{return;}
            let b=s.engine_mut(self.lease.kind);
            if !b.active||b.generation!=self.lease.generation{return;}
            if valid{b.push(text.0);}else{b.discard();}
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn session()->RawMinerSession{RawMinerSession::new(std::process::id(),99).unwrap()}
    #[test]fn scope_must_be_local_and_nonzero(){
        assert!(RawMinerSession::new(0,1).is_err());
        assert!(RawMinerSession::new(std::process::id(),0).is_err());
    }
    #[test]fn raw_messages_exact_and_engine_isolated(){
        let mut s=session();let r=s.reader();
        let cpu=s.begin(RawEngineKind::Cpu).unwrap();let gpu=s.begin(RawEngineKind::Gpu).unwrap();
        cpu.emit(format_args!("CPU first\nsecond العربية"));gpu.emit(format_args!("GPU {}",7));
        let x=r.snapshot().unwrap();assert_eq!(x.cpu.text,"CPU first\nsecond العربية\n");
        assert_eq!(x.gpu.text,"GPU 7\n");assert_eq!(x.worker_pid,std::process::id());assert_eq!(x.bridge_epoch,99);
    }
    #[test]fn duplicate_engine_writer_rejected(){
        let mut s=session();let _cpu=s.begin(RawEngineKind::Cpu).unwrap();
        assert!(s.begin(RawEngineKind::Cpu).is_err());assert!(s.begin(RawEngineKind::Gpu).is_ok());
    }
    #[test]fn restart_resets_only_selected_engine(){
        let mut s=session();let r=s.reader();let cpu=s.begin(RawEngineKind::Cpu).unwrap();
        let gpu=s.begin(RawEngineKind::Gpu).unwrap();cpu.emit(format_args!("old"));gpu.emit(format_args!("retain"));drop(cpu);
        assert!(!r.snapshot().unwrap().cpu.active);
        let cpu=s.begin(RawEngineKind::Cpu).unwrap();cpu.emit(format_args!("new"));
        let x=r.snapshot().unwrap();assert_eq!(x.cpu.generation,2);assert_eq!(x.cpu.text,"new\n");
        assert_eq!(x.gpu.generation,1);assert_eq!(x.gpu.text,"retain\n");
    }
    #[test]fn ended_owner_rejects_late_writer(){
        let mut s=session();let r=s.reader();let c=s.begin(RawEngineKind::Cpu).unwrap();
        c.emit(format_args!("before"));drop(s);c.emit(format_args!("late"));
        let x=r.snapshot().unwrap();assert!(!x.session_open&&!x.cpu.active);assert_eq!(x.cpu.text,"before\n");
    }
    #[test]fn oversized_message_dropped_not_truncated(){
        let mut s=session();let r=s.reader();let w=s.begin(RawEngineKind::Gpu).unwrap();
        w.emit(format_args!("{}", "x".repeat(MAX_EVENT)));w.emit(format_args!("valid"));
        let x=r.snapshot().unwrap();assert_eq!(x.gpu.text,"valid\n");assert_eq!(x.gpu.discarded,1);
    }
    #[test]fn bounded_tail_preserves_complete_events(){
        let mut s=session();let r=s.reader();let w=s.begin(RawEngineKind::Cpu).unwrap();
        for i in 0..600{w.emit(format_args!("event-{i:03}"));}
        let x=r.snapshot().unwrap();assert_eq!(x.cpu.text.lines().count(),MAX_EVENTS);
        assert!(x.cpu.text.starts_with("event-088\n"));assert!(x.cpu.text.ends_with("event-599\n"));
        assert_eq!(x.cpu.discarded,88);
    }
    #[test]fn native_concurrent_engine_sinks_never_mix(){
        let mut s=session();let r=s.reader();let c=s.begin(RawEngineKind::Cpu).unwrap();
        let g=s.begin(RawEngineKind::Gpu).unwrap();
        let a=std::thread::spawn(move||for i in 0..100{c.emit(format_args!("cpu-{i}"));});
        let b=std::thread::spawn(move||for i in 0..100{g.emit(format_args!("gpu-{i}"));});
        a.join().unwrap();b.join().unwrap();let x=r.snapshot().unwrap();
        assert_eq!(x.cpu.text.lines().count(),100);assert_eq!(x.gpu.text.lines().count(),100);
        assert!(x.cpu.text.lines().all(|l|l.starts_with("cpu-")));
        assert!(x.gpu.text.lines().all(|l|l.starts_with("gpu-")));assert!(!x.cpu.active&&!x.gpu.active);
    }
    #[test]fn last_clone_controls_generation_lifetime(){
        let mut s=session();let r=s.reader();let w=s.begin(RawEngineKind::Cpu).unwrap();let w2=w.clone();drop(w);
        assert!(r.snapshot().unwrap().cpu.active);assert!(s.begin(RawEngineKind::Cpu).is_err());
        drop(w2);assert!(!r.snapshot().unwrap().cpu.active);assert!(s.begin(RawEngineKind::Cpu).is_ok());
    }
}