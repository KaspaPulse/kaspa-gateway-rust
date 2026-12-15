//! Local Windows duplex pipe for an explicitly opted-in bridge worker.
//! The kernel identifies the connected process; a mismatched peer closes
//! the session. No network socket, remote pipe client, or log multiplexing.
use std::{fs::{File,OpenOptions},io::{self,Read,BufReader},
    os::windows::{fs::OpenOptionsExt,io::{AsRawHandle,FromRawHandle}},
    sync::{Mutex,atomic::{AtomicBool,AtomicU64,Ordering}},
    time::{Duration,Instant,SystemTime,UNIX_EPOCH}};
use crate::independent_miner_pipe::{exchange,PipeAdmission};
use crate::independent_miner_session::{Network,OwnerScope};

type Handle=*mut std::ffi::c_void;
#[link(name="kernel32")]
unsafe extern "system"{
 fn CreateNamedPipeW(name:*const u16,access:u32,mode:u32,max_instances:u32,out_size:u32,in_size:u32,timeout:u32,security:*mut std::ffi::c_void)->Handle;
 fn ConnectNamedPipe(pipe:Handle,overlapped:*mut std::ffi::c_void)->i32;
 fn GetNamedPipeClientProcessId(pipe:Handle,pid:*mut u32)->i32;
 fn GetNamedPipeServerProcessId(pipe:Handle,pid:*mut u32)->i32;
 fn PeekNamedPipe(pipe:Handle,buffer:*mut std::ffi::c_void,size:u32,read:*mut u32,available:*mut u32,left:*mut u32)->i32;
}
fn name(parent:u32,epoch:u64)->String {format!(r"\\.\pipe\KaspaGateway.Control.V1.{parent}.{epoch}")}
fn wide(s:&str)->Vec<u16>{s.encode_utf16().chain(Some(0)).collect()}
fn now_epoch()->u64{
 static SEQ:AtomicU64=AtomicU64::new(1);
 let t=SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as u64;
 (t^SEQ.fetch_add(1,Ordering::Relaxed)).max(1)
}
fn attest(file:&File,expected:u32,client:bool)->io::Result<()>{
 let mut actual=0;
 let ok=unsafe{if client{GetNamedPipeClientProcessId(file.as_raw_handle(),&mut actual)}
 else{GetNamedPipeServerProcessId(file.as_raw_handle(),&mut actual)}};
 if ok==0{return Err(io::Error::last_os_error());}
 if expected==0||expected!=actual{return Err(io::Error::new(io::ErrorKind::PermissionDenied,"pipe peer process mismatch"));}
 Ok(())
}
pub struct PipeServer{file:File,epoch:u64}
impl PipeServer{
 pub fn new()->io::Result<Self>{
  let epoch=now_epoch();let path=wide(&name(std::process::id(),epoch));
  // DUPLEX | FIRST_PIPE_INSTANCE; BYTE | NOWAIT | REJECT_REMOTE_CLIENTS.
  // The OS default DACL is retained. Peer PID is verified before any I/O.
  let h=unsafe{CreateNamedPipeW(path.as_ptr(),0x00080003,0x00000009,1,4096,4096,0,std::ptr::null_mut())};
  if h as isize == -1{return Err(io::Error::last_os_error());}
  let file=unsafe{File::from_raw_handle(h)};
  Ok(Self{file,epoch})
 }
 pub fn epoch(&self)->u64{self.epoch}
 pub fn accept(self,worker_pid:u32,timeout:Duration)->io::Result<ParentPipe>{
  let deadline=Instant::now()+timeout;
  loop{
   let ok=unsafe{ConnectNamedPipe(self.file.as_raw_handle(),std::ptr::null_mut())};
   if ok!=0{break;}
   let e=io::Error::last_os_error();
   match e.raw_os_error(){Some(535)=>break,Some(536) if Instant::now()<deadline=>std::thread::sleep(Duration::from_millis(10)),_=>return Err(e)}
  }
  attest(&self.file,worker_pid,true)?;
  let writer=self.file.try_clone()?;
  let scope=OwnerScope{network:Network::Testnet10,worker_pid,bridge_epoch:self.epoch};
  Ok(ParentPipe{scope,closed:AtomicBool::new(false),session:Mutex::new(Some(Session{
   reader:BufReader::new(BoundedReader{file:self.file,deadline:Instant::now()}),writer,sequence:1,status_sequence:1}))})
 }
}
/// Child verifies the kernel's server PID before returning the dedicated file.
pub fn connect_child(parent:u32,epoch:u64,timeout:Duration)->io::Result<File>{
 if parent==0||epoch==0{return Err(io::Error::new(io::ErrorKind::InvalidInput,"invalid pipe scope"));}
 let deadline=Instant::now()+timeout;
 loop{
  match OpenOptions::new().read(true).write(true)
   .security_qos_flags(0x00010000).open(name(parent,epoch)){
    Ok(file)=>{attest(&file,parent,false)?;return Ok(file);}
    Err(e) if matches!(e.raw_os_error(),Some(2|231)) && Instant::now()<deadline=>std::thread::sleep(Duration::from_millis(10)),
    Err(e)=>return Err(e),
  }
 }
}
struct BoundedReader{file:File,deadline:Instant}
impl Read for BoundedReader{
 fn read(&mut self,buf:&mut [u8])->io::Result<usize>{
  loop{
   if Instant::now()>=self.deadline{return Err(io::Error::new(io::ErrorKind::TimedOut,"pipe response deadline"));}
   if buf.is_empty(){return Ok(0);}
   let mut available=0u32;
   let ok=unsafe{PeekNamedPipe(self.file.as_raw_handle(),std::ptr::null_mut(),0,std::ptr::null_mut(),&mut available,std::ptr::null_mut())};
   if ok==0{return Err(io::Error::last_os_error());}
   if available==0{std::thread::sleep(Duration::from_millis(10));continue;}
   let count=buf.len().min(available as usize);
   return self.file.read(&mut buf[..count]);
  }
 }
}
struct Session{reader:BufReader<BoundedReader>,writer:File,sequence:u64,status_sequence:u64}
pub struct ParentPipe{scope:OwnerScope,closed:AtomicBool,session:Mutex<Option<Session>>}
impl std::fmt::Debug for ParentPipe{
 fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
  f.debug_struct("ParentPipe").field("scope",&self.scope).field("channel_open",&self.is_open()).finish_non_exhaustive()
 }
}
impl ParentPipe{
 pub fn scope(&self)->OwnerScope{self.scope}
 pub fn is_open(&self)->bool{!self.closed.load(Ordering::Acquire)}
 pub fn close(&self){
  self.closed.store(true,Ordering::Release);
  if let Ok(mut guard)=self.session.try_lock(){guard.take();}
 }
 /// A read-only request uses its own sequence and never admits mining work.
 pub fn status(&self)->Result<Option<(u64,Vec<u8>)>,String>{
  if !self.is_open(){return Err("independent control closed".into());}
  let mut guard=self.session.try_lock().map_err(|_|"independent control busy or unavailable".to_string())?;
  if !self.is_open(){guard.take();return Err("independent control closed".into());}
  let s=guard.as_mut().ok_or("independent control closed")?;
  let seq=s.status_sequence;
  s.reader.get_mut().deadline=Instant::now()+Duration::from_secs(2);
  let result=crate::independent_miner_status_pipe::exchange_status(self.scope,seq,&mut s.reader,&mut s.writer);
  match result{
   Ok(payload) if self.is_open() && seq<u64::MAX=>{s.status_sequence=seq+1;Ok(payload.map(|bytes|(seq,bytes)))}
   _=>{self.closed.store(true,Ordering::Release);guard.take();Err("owner status exchange failed; session closed".into())}
  }
 }
 /// Exactly one operation in flight. No hidden retry or queued start.
 /// Caller supplies an operation token; existing strict decoder validates it.
 pub fn request(&self,operation:&str)->Result<PipeAdmission,String>{
  let result=self.request_admission(operation)?;
  if result.accepted {Ok(result)} else {Err("owner rejected request or session closed; no execution claimed".into())}
 }
 /// Returns a verified negative receipt to the diagnostic UI, while closing
 /// the capability exactly as before. This never enables a second request.
 pub fn request_admission(&self,operation:&str)->Result<PipeAdmission,String>{
  if !self.is_open(){return Err("independent control closed".into());}
  let mut guard=self.session.try_lock().map_err(|_|"independent control busy or unavailable".to_string())?;
  if !self.is_open(){guard.take();return Err("independent control closed".into());}
  let s=guard.as_mut().ok_or("independent control closed")?;
  let seq=s.sequence;
  let frame=format!("KGW1 testnet10 {} {} {} {}\n",self.scope.worker_pid,self.scope.bridge_epoch,seq,operation);
  s.reader.get_mut().deadline=Instant::now()+Duration::from_secs(5);
  let result=exchange(self.scope,seq,frame.as_bytes(),&mut s.reader,&mut s.writer);
  match result{
   Ok(a) if a.accepted && self.is_open()=>{s.sequence=a.next_sequence;Ok(a)}
   Ok(a) if !a.accepted=>{self.closed.store(true,Ordering::Release);guard.take();Ok(a)}
   Ok(_)=>{self.closed.store(true,Ordering::Release);guard.take();Err("owner rejected request or session closed; no execution claimed".into())}
   Err(e)=>{self.closed.store(true,Ordering::Release);guard.take();Err(format!("pipe exchange failed; session closed: {e:?}"))}
  }
 }
}
impl Drop for ParentPipe{fn drop(&mut self){self.close();}}

#[cfg(test)]
mod tests {
 use super::*;
 use crate::independent_miner_control::{Capability,EngineId,Limits,SafetyGate};
 use crate::independent_miner_mailbox::{channel,GateSample};
 use crate::independent_miner_session::OwnerSession;
 use crate::independent_miner_pipe::{serve,PipeError};
 #[test]
 fn v67_real_local_pipe_rejection_closes_session_and_preserves_code() {
  let server=PipeServer::new().unwrap();
  let epoch=server.epoch();
  let pid=std::process::id();
  let scope=OwnerScope{network:Network::Testnet10,worker_pid:pid,bridge_epoch:epoch};
  let mut session=OwnerSession::new(scope).unwrap();
  session.register(EngineId::Cpu,Capability::Cpu{max_threads:2},Limits::Cpu{threads:1}).unwrap();
  let (operator,mut owner)=channel(session);
  let worker=std::thread::spawn(move||{
   let mut writer=connect_child(pid,epoch,Duration::from_secs(3)).unwrap();
   let mut reader=BufReader::new(writer.try_clone().unwrap());
   serve(operator,&mut reader,&mut writer)
  });
  let polling=std::thread::spawn(move||{
   let end=Instant::now()+Duration::from_secs(6);
   while Instant::now()<end&&!owner.is_closed(){
    let now=Instant::now();
    let gate=SafetyGate{network_allowed:true,identity_verified:true,synchronized:false,
      observation_fresh:true,bridge_ready:true,operator_session:true};
    assert!(owner.poll(now,GateSample{observed_at:now,gate}).unwrap().is_empty());
    std::thread::sleep(Duration::from_millis(10));
   }
   owner.is_closed()
  });
  let parent=server.accept(pid,Duration::from_secs(3)).unwrap();
  let receipt=parent.request_admission("enable cpu").unwrap();
  assert!(!receipt.accepted);
  assert_eq!(receipt.error_code,Some("safety_closed"));
  assert!(!parent.is_open());
  assert!(parent.request_admission("enable cpu").is_err());
  assert_eq!(worker.join().unwrap(),Err(PipeError::Rejected));
  assert!(polling.join().unwrap());
 }
}

#[cfg(test)]
mod cross_process_tests {
    use super::*;
    use crate::independent_miner_control::{Capability,EngineId,Limits,SafetyGate};
    use crate::independent_miner_mailbox::{channel,GateSample};
    use crate::independent_miner_session::OwnerSession;
    use crate::independent_miner_pipe::{serve_with_status,PipeError};
    use std::process::{Child,Command,Stdio};

    // These tests instantiate only the local control plane. They never create
    // a node, network listener, real miner, wallet or production data directory.
    const CHILD_MODE:&str="KGW_V68_PIPE_TEST_CHILD";
    struct OwnedChild(Child);
    impl OwnedChild {
        fn launch(server:&PipeServer,mode:&str)->Self {
            let child=Command::new(std::env::current_exe().unwrap())
                .args(["--exact","independent_miner_winpipe::cross_process_tests::child_entry","--nocapture","--test-threads=1"])
                .env(CHILD_MODE,mode)
                .env("KGW_V68_PIPE_TEST_PARENT",std::process::id().to_string())
                .env("KGW_V68_PIPE_TEST_EPOCH",server.epoch().to_string())
                .stdin(Stdio::null()).stdout(Stdio::inherit()).stderr(Stdio::inherit())
                .spawn().expect("owned QA child");
            assert_ne!(child.id(),std::process::id());
            Self(child)
        }
        fn id(&self)->u32{self.0.id()}
        fn join(&mut self) {
            let until=Instant::now()+Duration::from_secs(10);
            loop {
                if let Some(status)=self.0.try_wait().unwrap(){assert!(status.success(),"child {status}");return;}
                assert!(Instant::now()<until,"owned QA child deadline");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
    impl Drop for OwnedChild {
        fn drop(&mut self){
            if matches!(self.0.try_wait(),Ok(None)){let _=self.0.kill();let _=self.0.wait();}
        }
    }

    #[test]
    fn child_entry() {
        let Ok(mode)=std::env::var(CHILD_MODE) else{return;};
        let parent:u32=std::env::var("KGW_V68_PIPE_TEST_PARENT").unwrap().parse().unwrap();
        let epoch:u64=std::env::var("KGW_V68_PIPE_TEST_EPOCH").unwrap().parse().unwrap();
        assert_ne!(parent,std::process::id());
        let mut writer=connect_child(parent,epoch,Duration::from_secs(4)).unwrap();
        println!("QA_KERNEL_VERIFIED_PARENT pid={parent}");
        match mode.as_str(){
            "wrong_peer"=>{std::thread::sleep(Duration::from_millis(500));return;}
            "silent"=>{std::thread::sleep(Duration::from_secs(3));return;}
            "unsynced"=>{}
            _=>panic!("unknown QA mode"),
        }
        let scope=OwnerScope{network:Network::Testnet10,worker_pid:std::process::id(),bridge_epoch:epoch};
        let mut session=OwnerSession::new(scope).unwrap();
        session.register(EngineId::Cpu,Capability::Cpu{max_threads:2},Limits::Cpu{threads:1}).unwrap();
        let (operator,mut owner)=channel(session);
        let polling=std::thread::spawn(move||{
            let until=Instant::now()+Duration::from_secs(9);
            while Instant::now()<until&&!owner.is_closed(){
                let now=Instant::now();
                let gate=SafetyGate{network_allowed:true,identity_verified:true,synchronized:false,
                    observation_fresh:true,bridge_ready:true,operator_session:true};
                assert!(owner.poll(now,GateSample{observed_at:now,gate}).unwrap().is_empty(),
                    "no engine command may be dispatched in this test");
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(owner.is_closed(),"owner must disarm");
        });
        let mut reader=BufReader::new(writer.try_clone().unwrap());
        // A missing observation is unknown, not a zero-hash measurement.
        let result=serve_with_status(operator,&mut reader,&mut writer,|_|None);
        assert_eq!(result,Err(PipeError::Rejected));
        polling.join().unwrap();
        println!("QA_UNSYNCED_OWNER_DISARMED_NO_COMMANDS");
    }

    #[test]
    fn v68_cross_process_unsynced_rejection_and_status() {
        let server=PipeServer::new().unwrap();
        let mut child=OwnedChild::launch(&server,"unsynced");
        let pipe=server.accept(child.id(),Duration::from_secs(4)).unwrap();
        assert_eq!(pipe.scope().worker_pid,child.id());
        assert!(pipe.status().unwrap().is_none());
        let stop=pipe.request("stop-all").unwrap();
        assert!(stop.accepted);
        assert_eq!(stop.sequence,1);
        assert_eq!(stop.next_sequence,2);
        assert!(pipe.status().unwrap().is_none());
        let receipt=pipe.request_admission("enable cpu").unwrap();
        assert!(!receipt.accepted);
        assert_eq!(receipt.sequence,2);
        assert_eq!(receipt.error_code,Some("safety_closed"));
        assert!(!pipe.is_open());
        assert!(pipe.status().is_err());
        assert!(pipe.request("enable cpu").is_err());
        child.join();
    }

    #[test]
    fn v68_cross_process_wrong_client_identity_is_denied() {
        let server=PipeServer::new().unwrap();
        let mut child=OwnedChild::launch(&server,"wrong_peer");
        let error=server.accept(std::process::id(),Duration::from_secs(4)).unwrap_err();
        assert_eq!(error.kind(),io::ErrorKind::PermissionDenied);
        child.join();
    }

    #[test]
    fn v68_cross_process_silent_peer_closes_status_channel() {
        let server=PipeServer::new().unwrap();
        let mut child=OwnedChild::launch(&server,"silent");
        let pipe=server.accept(child.id(),Duration::from_secs(4)).unwrap();
        let started=Instant::now();
        assert!(pipe.status().is_err());
        assert!(started.elapsed()>=Duration::from_millis(1800));
        assert!(!pipe.is_open());
        assert!(pipe.request("enable cpu").is_err());
        child.join();
    }
}
