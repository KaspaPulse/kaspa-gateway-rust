//! Qualification-only Stratum subscribe witness: no authorize/submit, no credentials.
//! Only an already approved, pinned, privately owned bridge can be inspected.
use crate::windows_rpc_owner::ProcessWitness;
use serde_json::{json,Value};
use std::{io::{self,Read,Write},net::{SocketAddrV4,TcpStream},time::{Duration,Instant}};
fn bad(s:&str)->io::Error{io::Error::other(s)}
const LIMIT:usize=4096;
fn check_endpoint(ep:SocketAddrV4)->io::Result<()>{
 if !ep.ip().is_loopback()||ep.port()==0{return Err(bad("private loopback Stratum endpoint required"))}Ok(())
}
fn validate(line:&[u8],id:&str)->io::Result<()>{
 if line.len()>LIMIT{return Err(bad("Stratum frame exceeds bound"))}
 let v:Value=serde_json::from_slice(line).map_err(|_|bad("malformed Stratum reply"))?;
 if v.get("id").and_then(Value::as_str)!=Some(id)||v.get("method").is_some()||v.get("error").is_some_and(|e|!e.is_null())||v.get("result")!=Some(&json!([true,"EthereumStratum/1.0.0"])){return Err(bad("unexpected subscribe reply"))}
 Ok(())
}
fn remaining(deadline:Instant)->io::Result<Duration>{let d=deadline.saturating_duration_since(Instant::now());if d.is_zero(){Err(bad("Stratum absolute deadline"))}else{Ok(d)}}
fn read_frame(s:&mut TcpStream,deadline:Instant)->io::Result<Vec<u8>>{
 let mut frame=Vec::with_capacity(256);let mut b=[0u8;1];
 loop{ s.set_read_timeout(Some(remaining(deadline)?))?;s.read_exact(&mut b)?;if b[0]==b'\n'{return Ok(frame)}if frame.len()==LIMIT{return Err(bad("Stratum frame exceeds bound"))}frame.push(b[0]); }
}
fn witness(ep:SocketAddrV4,owner:&ProcessWitness)->io::Result<()>{
 check_endpoint(ep)?;owner.ensure_live()?;
 let deadline=Instant::now()+Duration::from_secs(5);
 let mut s=TcpStream::connect_timeout(&ep.into(),remaining(deadline)?)?;
 // Do not send a protocol byte until both established TCP tuples and the
 // exclusive loopback listener have been attributed to the pinned process.
 let pair=loop{match owner.pair(ep){Ok(p)=>break p,Err(_)=>{remaining(deadline)?;std::thread::sleep(Duration::from_millis(20));}}};
 let id=uuid::Uuid::new_v4().to_string();
 let query=json!({"jsonrpc":"2.0","id":id,"method":"mining.subscribe","params":["KGW-qualification-readonly"]});
 s.set_write_timeout(Some(remaining(deadline)?))?;
 let mut bytes=serde_json::to_vec(&query).map_err(io::Error::other)?;bytes.push(b'\n');s.write_all(&bytes)?;
 let frame=read_frame(&mut s,deadline)?;validate(&frame,&id)?;
 if owner.pair(ep)?!=pair{return Err(bad("Stratum ownership changed during request"))}Ok(())
}
#[cfg(test)]mod tests{
 use super::*;use std::{fs,io::{BufRead,BufReader},net::TcpListener,process::{Command,Stdio},thread};
 #[test]fn exact_reply_contract(){assert!(validate(br#"{"id":"q","result":[true,"EthereumStratum/1.0.0"]}"#,"q").is_ok());assert!(validate(br#"{"id":"q","error":null,"result":[true,"EthereumStratum/1.0.0"]}"#,"q").is_ok());}
 #[test]fn rejects_wrong_id_error_notification_shape(){for bad_reply in [r#"{"id":"x","result":[true,"EthereumStratum/1.0.0"]}"#,r#"{"id":"q","result":[true,"EthereumStratum/1.0.0"],"error":[1,"failure"]}"#,r#"{"id":"q","method":"mining.notify","result":[true,"EthereumStratum/1.0.0"]}"#,r#"{"id":"q","result":true}"#,"garbage"]{assert!(validate(bad_reply.as_bytes(),"q").is_err())}}
 #[test]fn rejects_nonprivate_and_zero(){for ep in ["0.0.0.0:1234","192.0.2.1:1234","127.0.0.1:0"]{assert!(check_endpoint(ep.parse().unwrap()).is_err())}}
 #[test]fn rejects_oversize_and_expired(){assert!(validate(&vec![b' ';LIMIT+1],"q").is_err());assert!(remaining(Instant::now()-Duration::from_secs(1)).is_err());}
 #[test]#[ignore="internal child fixture only"]fn stratum_fixture_child(){
  let marker=std::env::var_os("KGW_STRATUM_FIXTURE_MARKER").unwrap();
  let l=TcpListener::bind("127.0.0.1:0").unwrap();fs::write(marker,l.local_addr().unwrap().to_string()).unwrap();
  let(mut s,_)=l.accept().unwrap();s.set_read_timeout(Some(Duration::from_secs(7))).unwrap();
  let mut line=String::new();BufReader::new(&mut s).read_line(&mut line).unwrap();
  let v:Value=serde_json::from_str(&line).unwrap();assert_eq!(v["method"],"mining.subscribe");assert_eq!(v["params"],json!(["KGW-qualification-readonly"]));
  let mut reply=serde_json::to_vec(&json!({"id":v["id"],"result":[true,"EthereumStratum/1.0.0"]})).unwrap();reply.push(b'\n');s.write_all(&reply).unwrap();
  // Wait for the caller to close after performing its post-response ownership check.
  let mut one=[0u8;1];assert_eq!(s.read(&mut one).unwrap(),0);
 }
 #[test]fn actual_owned_loopback_subscription_only(){
  let marker=std::env::temp_dir().join(format!("kgw-stratum-{}.marker",uuid::Uuid::new_v4()));
  let exe=std::env::current_exe().unwrap();
  let mut child=Command::new(&exe).args(["--ignored","--exact","stratum_witness::tests::stratum_fixture_child"]).env("KGW_STRATUM_FIXTURE_MARKER",&marker).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
  let result=(||->io::Result<()>{let end=Instant::now()+Duration::from_secs(5);let ep=loop{if let Ok(v)=fs::read_to_string(&marker){if let Ok(ep)=v.parse(){break ep}}remaining(end)?;thread::sleep(Duration::from_millis(20))};let owner=ProcessWitness::attach(child.id(),&exe)?;witness(ep,&owner)})();
  if result.is_err(){let _=child.kill();}
  let status=child.wait().unwrap();let _=fs::remove_file(marker);result.unwrap();assert!(status.success());
 }
}