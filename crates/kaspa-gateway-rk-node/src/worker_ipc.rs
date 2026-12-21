//! Qualification-only authenticated private-pipe control channel.
//! A control handshake is NOT engine readiness. Production requires a trusted
//! immutable artifact manifest, independently verified RPC and a real engine host.
use crate::worker_supervisor::{Network,Role,Slot,WorkerSupervisor};
use serde::{Deserialize,Serialize};
use sha2::{Digest,Sha256};
use std::{collections::HashMap,fs::File,io::{self,BufRead,BufReader,Read,Write},net::SocketAddr,path::{Path,PathBuf},process::{ChildStdin,Command},sync::mpsc::{self,Receiver},thread,time::{Duration,Instant}};
const MAX_FRAME:usize=4095;
const VERSION:u8=1;
fn invalid(s:&str)->io::Error{io::Error::new(io::ErrorKind::InvalidData,s)}
fn denied(s:&str)->io::Error{io::Error::new(io::ErrorKind::PermissionDenied,s)}
pub fn sha256_file(path:&Path)->io::Result<String>{
 let mut f=File::open(path)?;let mut h=Sha256::new();let mut buf=[0u8;65536];
 loop{let n=f.read(&mut buf)?;if n==0{break}h.update(&buf[..n]);}
 Ok(format!("{:x}",h.finalize()))
}
fn route(n:Network)->(&'static str,&'static str,&'static str){match n{
 Network::Mainnet=>("mainnet","mainline","2607c4629fe3eddad4e957247c6955358fc96e04"),
 Network::Tn10=>("testnet10","mainline","2607c4629fe3eddad4e957247c6955358fc96e04"),
 Network::Tn13=>("testnet13","dagknight","da829d7c80c097b36560ccebadfb4cc00c5f1eb3"),
 Network::Tn14=>("testnet14","pq","db206130e91064a22b4ddcee994f0c58d2b8a481")}}
fn role_name(r:Role)->&'static str{match r{Role::Node=>"node",Role::Bridge=>"bridge"}}
fn verify(root:&Path,path:&Path,expected:&str)->io::Result<PathBuf>{
 if !path.is_absolute()||expected.len()!=64||!expected.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)){return Err(denied("invalid absolute artifact path or digest"))}
 let p=path.canonicalize()?;if !p.starts_with(root)||!p.is_file()||sha256_file(&p)?!=expected{return Err(denied("artifact out of root or SHA-256 mismatch"))}Ok(p)
}
#[derive(Clone,Debug)]
pub struct ArtifactPin{pub path:PathBuf,pub sha256:String}
#[derive(Clone,Debug)]
pub struct WorkerManifest{pub family:String,pub revision:String,pub role:String,pub platform:String,pub wrapper:ArtifactPin,pub engine:ArtifactPin}
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bootstrap{pub version:u8,pub nonce:String,pub parent_pid:u32,pub network:String,pub family:String,pub revision:String,pub role:String,pub platform:String,pub wrapper_sha256:String,pub engine_sha256:String,pub engine_path:PathBuf,pub data_path:PathBuf,pub rpc:SocketAddr,pub listener:Option<SocketAddr>}
#[derive(Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(tag="kind",deny_unknown_fields)]
pub enum Frame{
 Bootstrap{request:Bootstrap},
 ControlHello{request:Bootstrap,worker_pid:u32,engine_pid:Option<u32>},
 Shutdown{nonce:String},
 ShutdownAck{nonce:String,worker_pid:u32}
}
pub fn write_frame(mut w:impl Write,f:&Frame)->io::Result<()>{
 let bytes=serde_json::to_vec(f).map_err(io::Error::other)?;
 if bytes.len()>MAX_FRAME{return Err(invalid("IPC frame over limit"))}
 w.write_all(&bytes)?;w.write_all(b"\n")?;w.flush()
}
pub fn read_frame(r:&mut impl BufRead)->io::Result<Frame>{
 let mut bytes=Vec::new();
 loop{let b=r.fill_buf()?;if b.is_empty(){return Err(io::Error::new(io::ErrorKind::UnexpectedEof,"IPC closed"))}
 let len=b.iter().position(|v|*v==b'\n').map(|n|n+1).unwrap_or(b.len());
 if bytes.len()+len>MAX_FRAME+1{return Err(invalid("IPC frame over limit"))}
 let done=b[len-1]==b'\n';bytes.extend_from_slice(&b[..len]);r.consume(len);if done{break}
 }
 serde_json::from_slice(&bytes).map_err(io::Error::other)
}
fn receive(rx:&Receiver<io::Result<Frame>>,deadline:Instant)->io::Result<Frame>{
 rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).map_err(|_|io::Error::new(io::ErrorKind::TimedOut,"IPC deadline or channel closed"))?
}
struct Session{pid:u32,nonce:String,stdin:ChildStdin,rx:Receiver<io::Result<Frame>>}
#[derive(Debug,PartialEq,Eq)]
pub enum StopOutcome{Graceful,ForcedOrUnconfirmed}
#[derive(Debug)]
pub struct ControlSession{pub pid:u32,pub engine_pid:Option<u32>,pub rpc_verified:bool,pub mining_authorized:bool}
pub struct AttestedSupervisor{owner:WorkerSupervisor,sessions:HashMap<Slot,Session>,artifact_root:PathBuf,data_root:PathBuf}
impl AttestedSupervisor{
 pub fn new(artifact_root:&Path,data_root:&Path)->io::Result<Self>{
 let artifact_root=artifact_root.canonicalize()?;let data_root=data_root.canonicalize()?;
 if !artifact_root.is_dir()||!data_root.is_dir()||artifact_root.starts_with(&data_root)||data_root.starts_with(&artifact_root){return Err(denied("separate artifact and data roots required"))}
 Ok(Self{owner:WorkerSupervisor::new(),sessions:HashMap::new(),artifact_root,data_root})
 }
 /// The pin is supplied by a trusted host, not by the executable or UI.
 /// A verified digest + nonce binds the control wrapper; RPC is still UNVERIFIED.
 pub fn start(&mut self,slot:Slot,pin:&WorkerManifest,data:&Path,rpc:SocketAddr,experimental:bool,timeout:Duration)->io::Result<ControlSession>{
 let listener=if slot.role==Role::Node{Some(rpc)}else{None};
 self.start_with_listener(slot,pin,data,rpc,listener,experimental,timeout)
 }
 /// A bridge connects to the node's RPC but owns only its own independent listener.
 pub fn start_with_listener(&mut self,slot:Slot,pin:&WorkerManifest,data:&Path,rpc:SocketAddr,listener:Option<SocketAddr>,experimental:bool,timeout:Duration)->io::Result<ControlSession>{
 let (network,family,revision)=route(slot.network);
 let valid_listener=match (slot.role,slot.network){
 (Role::Node,_)=>listener==Some(rpc),
 (Role::Bridge,Network::Tn10|Network::Tn13)=>listener.is_none(),
 (Role::Bridge,Network::Mainnet|Network::Tn14)=>listener.is_some_and(|a|a.ip().is_loopback()&&a.port()!=0&&a!=rpc)};
 if !valid_listener||timeout.is_zero(){return Err(denied("listener policy or deadline mismatch"))}
 if pin.family!=family||pin.revision!=revision||pin.role!=role_name(slot.role)||pin.platform!=std::env::consts::OS||slot.network==Network::Tn14&&!experimental||!rpc.ip().is_loopback()||rpc.port()==0{return Err(denied("family/revision/role/platform/consent/listener mismatch"))}
 if self.sessions.contains_key(&slot){return Err(denied("already owned session"))}
 let data=data.canonicalize()?;if !data.starts_with(&self.data_root)||data==self.data_root||!data.is_dir(){return Err(denied("data outside dedicated root"))}
 let wrapper=verify(&self.artifact_root,&pin.wrapper.path,&pin.wrapper.sha256)?;
 let engine=verify(&self.artifact_root,&pin.engine.path,&pin.engine.sha256)?;
 if wrapper==engine{return Err(denied("wrapper and engine must be distinct artifacts"))}
 let request=Bootstrap{version:VERSION,nonce:uuid::Uuid::new_v4().simple().to_string(),parent_pid:std::process::id(),network:network.into(),family:family.into(),revision:revision.into(),role:role_name(slot.role).into(),platform:pin.platform.clone(),wrapper_sha256:pin.wrapper.sha256.clone(),engine_sha256:pin.engine.sha256.clone(),engine_path:engine,data_path:data.clone(),rpc,listener};
 let mut command=Command::new(wrapper);command.arg("--kgw-attested-worker-v1");
 let (pid,mut stdin,stdout)=self.owner.spawn_piped(slot,&data,listener,&mut command)?;
 let (tx,rx)=mpsc::sync_channel(2);
 // Bounded frame and queue; dropping the receiver unblocks a stalled reader.
 if let Err(e)=thread::Builder::new().name("kgw-private-worker-ipc".into()).spawn(move||{let mut r=BufReader::new(stdout);loop{let f=read_frame(&mut r);let ok=f.is_ok();if tx.send(f).is_err()||!ok{break}}}){
 let _=self.owner.stop(slot);return Err(e)
 }
 let result=(||{let deadline=Instant::now()+timeout.min(Duration::from_secs(30));write_frame(&mut stdin,&Frame::Bootstrap{request:request.clone()})?;
 match receive(&rx,deadline)?{Frame::ControlHello{request:r,worker_pid,engine_pid} if r==request&&worker_pid==pid&&engine_pid.is_none_or(|x|x!=0&&x!=pid&&x!=request.parent_pid)=>Ok(engine_pid),_=>Err(denied("control attestation mismatch"))}})();
 let engine_pid=match result{Ok(x)=>x,Err(e)=>{drop(rx);drop(stdin);self.owner.stop(slot)?;return Err(e)}};
 self.sessions.insert(slot,Session{pid,nonce:request.nonce,stdin,rx});
 Ok(ControlSession{pid,engine_pid,rpc_verified:false,mining_authorized:false})
 }
 pub fn stop(&mut self,slot:Slot,timeout:Duration)->io::Result<StopOutcome>{
 let Some(mut s)=self.sessions.remove(&slot)else{return Err(io::Error::new(io::ErrorKind::NotFound,"not an attested session"))};
 let deadline=Instant::now()+timeout.min(Duration::from_secs(60));
 let ack=write_frame(&mut s.stdin,&Frame::Shutdown{nonce:s.nonce.clone()}).and_then(|_|receive(&s.rx,deadline));
 let acknowledged=matches!(ack,Ok(Frame::ShutdownAck{nonce,worker_pid}) if nonce==s.nonce&&worker_pid==s.pid);
 drop(s.stdin);drop(s.rx);
 if acknowledged{loop{if let Some(status)=self.owner.poll(slot)?{return Ok(if status.success(){StopOutcome::Graceful}else{StopOutcome::ForcedOrUnconfirmed})}if Instant::now()>=deadline{break}thread::sleep(Duration::from_millis(10));}}
 self.owner.stop(slot)?;Ok(StopOutcome::ForcedOrUnconfirmed)
 }
}
impl Drop for AttestedSupervisor{fn drop(&mut self){let slots:Vec<_>=self.sessions.keys().copied().collect();for s in slots{let _=self.stop(s,Duration::from_millis(250));}}}
