//! Windows qualification host, offline nodes only. NOT desktop production entry.
#[cfg(not(windows))] fn main(){eprintln!("Windows qualification only");std::process::exit(2)}
#[cfg(windows)]#[path="windows_worker_job.rs"]mod windows_worker_job;
#[cfg(windows)]#[path="windows_private_console.rs"]mod windows_private_console;
#[cfg(windows)]mod native{use super::{windows_worker_job,windows_private_console};
use kgw_native_rpc_witness_four_network::worker_ipc::*;
use std::{ffi::c_void,fs::{File,OpenOptions},io::{self,BufReader,Write},net::TcpListener,os::windows::fs::OpenOptionsExt,path::Path,process::{Child,Command,Stdio},time::{Duration,Instant}};
type Handle=*mut c_void;
#[repr(C)]struct Entry{size:u32,usage:u32,pid:u32,heap:usize,module:u32,threads:u32,parent:u32,priority:i32,flags:u32,exe:[u16;260]}
#[link(name="kernel32")]unsafe extern "system"{
 fn CreateToolhelp32Snapshot(flags:u32,pid:u32)->Handle;
 fn Process32FirstW(snapshot:Handle,entry:*mut Entry)->i32;
 fn Process32NextW(snapshot:Handle,entry:*mut Entry)->i32;
 fn OpenProcess(access:u32,inherit:i32,pid:u32)->Handle;
 fn WaitForSingleObject(handle:Handle,ms:u32)->u32;
 fn CloseHandle(handle:Handle)->i32;
 fn GetStdHandle(kind:u32)->Handle;
 fn GetFileType(handle:Handle)->u32;
}
struct HandleGuard(Handle);impl Drop for HandleGuard{fn drop(&mut self){unsafe{CloseHandle(self.0);}}}
struct Owned(Child);impl Drop for Owned{fn drop(&mut self){if self.0.try_wait().ok().flatten().is_none(){let _=self.0.kill();let _=self.0.wait();}}}
fn denied(msg:&str)->io::Error{io::Error::other(msg)}
fn parent_witness(expected:u32)->io::Result<HandleGuard>{
 if expected==0||expected==std::process::id(){return Err(denied("invalid parent identity"))}
 let s=unsafe{CreateToolhelp32Snapshot(2,0)};if s as isize == -1{return Err(io::Error::last_os_error())}let _s=HandleGuard(s);
 let mut e=Entry{size:std::mem::size_of::<Entry>() as u32,usage:0,pid:0,heap:0,module:0,threads:0,parent:0,priority:0,flags:0,exe:[0;260]};
 if unsafe{Process32FirstW(s,&mut e)}==0{return Err(io::Error::last_os_error())}
 loop{if e.pid==std::process::id(){if e.parent!=expected{return Err(denied("parent PID mismatch"))}break}if unsafe{Process32NextW(s,&mut e)}==0{return Err(denied("worker parent not found"))}}
 let p=unsafe{OpenProcess(0x00101000,0,expected)};if p.is_null(){return Err(io::Error::last_os_error())}let p=HandleGuard(p);ensure_parent(&p)?;Ok(p)
}
fn ensure_parent(p:&HandleGuard)->io::Result<()>{if unsafe{WaitForSingleObject(p.0,0)}!=258{return Err(denied("worker parent exited"))}Ok(())}
fn require_pipes()->io::Result<()>{
 for kind in [(-10i32) as u32,(-11i32) as u32]{let h=unsafe{GetStdHandle(kind)};if unsafe{GetFileType(h)}!=3{return Err(denied("control requires inherited pipes"))}}Ok(())
}
fn pin(path:&Path,expected:&str)->io::Result<File>{
 if expected.len()!=64||!expected.bytes().all(|v|v.is_ascii_digit()||(b'a'..=b'f').contains(&v))||!path.is_absolute(){return Err(denied("invalid artifact pin"))}
 let f=OpenOptions::new().read(true).share_mode(1).open(path)?;if sha256_file(path)?!=expected{return Err(denied("artifact SHA256 mismatch"))}Ok(f)
}
fn run()->Result<(),Box<dyn std::error::Error>>{
 if std::env::args().nth(1).as_deref()!=Some("--kgw-attested-worker-v1"){return Err("private worker invocation required".into())}require_pipes()?;
 let mut input=BufReader::new(io::stdin().lock());let mut output=io::stdout().lock();
 let Frame::Bootstrap{request:r}=read_frame(&mut input)? else{return Err("missing bootstrap".into())};
 let (family,revision,suffix)=match r.network.as_str(){"mainnet"=>("mainline","2607c4629fe3eddad4e957247c6955358fc96e04",None),"testnet10"=>("mainline","2607c4629fe3eddad4e957247c6955358fc96e04",Some("10")),"testnet13"=>("dagknight","da829d7c80c097b36560ccebadfb4cc00c5f1eb3",Some("13")),"testnet14"=>("pq","db206130e91064a22b4ddcee994f0c58d2b8a481",Some("14")),_=>return Err("unknown network".into())};
 if r.version!=1||r.nonce.len()!=32||!r.nonce.bytes().all(|v|v.is_ascii_digit()||(b'a'..=b'f').contains(&v))||r.family!=family||r.revision!=revision||r.role!="node"||r.platform!="windows"||r.listener!=Some(r.rpc)||!r.rpc.is_ipv4()||!r.rpc.ip().is_loopback()||r.rpc.port()==0||!r.data_path.is_absolute()||!r.data_path.is_dir(){return Err("bootstrap identity rejected".into())}
 let parent=parent_witness(r.parent_pid)?;
 let data=r.data_path.canonicalize()?;let engine=r.engine_path.canonicalize()?;let wrapper=std::env::current_exe()?.canonicalize()?;
 if engine==wrapper||engine.starts_with(&data){return Err("separate artifact root required".into())}
 let session=if data.join("windows-host.bootstrap.log").exists(){let path=data.join(format!("session-{}",r.nonce));std::fs::create_dir(&path)?;path}else{data.clone()};
 let mut trace=OpenOptions::new().create_new(true).write(true).open(session.join("windows-host.bootstrap.log"))?;
 writeln!(trace,"bootstrap_verified;hashing")?;trace.flush()?;
 let _wrapper_pin=pin(&wrapper,&r.wrapper_sha256)?;let _engine_pin=pin(&engine,&r.engine_sha256)?;
 writeln!(trace,"hash_verified;allocating_console")?;trace.flush()?;ensure_parent(&parent)?;let mut console=windows_private_console::PrivateConsole::allocate_for_worker().map_err(|e|{let _=writeln!(trace,"console_error={e}");let _=trace.flush();e})?;require_pipes().map_err(|e|{let _=writeln!(trace,"pipe_error={e}");let _=trace.flush();e})?;writeln!(trace,"console_and_pipes_verified")?;trace.flush()?;
 let job=windows_worker_job::enter_private_worker_job_tracked().map_err(|e|{let _=writeln!(trace,"job_error={e}");let _=trace.flush();e})?;
 writeln!(trace,"artifact_pins_and_private_job_verified")?;trace.flush()?;
 let p2p=TcpListener::bind("127.0.0.1:0")?.local_addr()?;
 let mut cmd=Command::new(&engine);let system_root=std::env::var_os("SystemRoot").ok_or("SystemRoot unavailable")?;
 let stderr=OpenOptions::new().create_new(true).write(true).open(session.join("node.stderr.log"))?;
 let stdout=OpenOptions::new().create_new(true).write(true).open(session.join("node.stdout.log"))?;
 let raw=data.to_str().ok_or("non Unicode data path")?;
 let ordinary=std::path::Path::new(raw.strip_prefix(r"\\?\").unwrap_or(raw));
 if !matches!(ordinary.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_))) || !ordinary.is_absolute() || ordinary.canonicalize()?!=data{return Err("non-equivalent local data path".into())}
 let local=ordinary.join("AppData").join("Local");let roaming=ordinary.join("AppData").join("Roaming");
 for dir in [ordinary.join("AppData"),local.clone(),roaming.clone()] { if !dir.exists(){std::fs::create_dir(&dir)?;} if !dir.is_dir() || dir.canonicalize()? != data.join(dir.strip_prefix(ordinary)?) {return Err("invalid private profile".into())} }
 cmd.env_clear().env("LOCALAPPDATA",&local).env("APPDATA",&roaming).env("SystemRoot",system_root).env("TEMP",ordinary).env("TMP",ordinary).env("USERPROFILE",ordinary).current_dir(ordinary)
  .arg("--appdir").arg(ordinary).arg(format!("--rpclisten={}",r.rpc)).arg(format!("--listen={p2p}"))
  .args(["--disable-upnp","--nodnsseed","--outpeers=0","--maxinpeers=0"]).stdin(Stdio::null()).stdout(stdout).stderr(stderr);
 if let Some(s)=suffix{cmd.arg("--testnet").arg(format!("--netsuffix={s}"));}
 ensure_parent(&parent)?;
 writeln!(trace,"spawning_engine")?;trace.flush()?;let mut child=Owned(cmd.spawn().map_err(|e|{let _=writeln!(trace,"spawn_error={e}");let _=trace.flush();e})?);writeln!(trace,"engine_spawned_unverified={}",child.0.id())?;trace.flush()?;
 console.await_engine(&mut child.0,Duration::from_secs(3)).map_err(|e|{let _=writeln!(trace,"engine_console_error={e}");let _=trace.flush();e})?;if job.active_processes()?!=2{return Err("unexpected active job members".into())}
 let pid=child.0.id();writeln!(trace,"engine_spawned={pid}")?;trace.flush()?;
 write_frame(&mut output,&Frame::ControlHello{request:r.clone(),worker_pid:std::process::id(),engine_pid:Some(pid)})?;
 let Frame::Shutdown{nonce}=read_frame(&mut input)? else{return Err("invalid shutdown frame".into())};if nonce!=r.nonce{return Err("shutdown nonce mismatch".into())}
 ensure_parent(&parent)?;console.shutdown(&mut child.0,Duration::from_secs(40))?;
 let until=Instant::now()+Duration::from_secs(2);loop{if job.active_processes()?==1{break}if Instant::now()>=until{return Err("remaining private job descendants".into())}std::thread::sleep(Duration::from_millis(25));}
 writeln!(trace,"graceful_exit_confirmed;active_job_processes=1")?;trace.flush()?;
 write_frame(&mut output,&Frame::ShutdownAck{nonce,worker_pid:std::process::id()})?;Ok(())
}
pub fn entry(){if let Err(e)=run(){eprintln!("Windows node qualification host: {e}");std::process::exit(1)}}

}
#[cfg(windows)] fn main(){native::entry()}
