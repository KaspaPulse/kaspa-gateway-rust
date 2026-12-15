//! Scoped read-only status exchange. Independent of mining-command sequence.
//! The transport must already be authenticated. Unknown snapshots are empty,
//! never invented zeroes. The receiver validates the existing DeviceFrame.
use crate::independent_miner_ingress::read_frame;
use crate::independent_miner_session::{Network,OwnerScope};
use crate::independent_miner_pipe::PipeError;
use std::io::{BufRead,Write};
pub const MAX_STATUS_BYTES:usize=16_384;
fn number(s:&str)->Option<u64>{
 let n=s.parse::<u64>().ok()?;
 (n>0&&n.to_string()==s).then_some(n)
}
pub fn query(scope:OwnerScope,seq:u64)->Result<String,PipeError>{
 if scope.network!=Network::Testnet10||scope.worker_pid==0||scope.bridge_epoch==0||seq==0{return Err(PipeError::InvalidReply);}
 Ok(format!("KGWS1 testnet10 {} {} {}\n",scope.worker_pid,scope.bridge_epoch,seq))
}
pub fn parse_query(frame:&[u8],scope:OwnerScope,expected:u64)->Result<(),PipeError>{
 if query(scope,expected)?.as_bytes()!=frame{return Err(PipeError::InvalidReply);}
 Ok(())
}
pub fn write_status<W:Write>(writer:&mut W,scope:OwnerScope,seq:u64,payload:Option<Vec<u8>>)->Result<(),PipeError>{
 let _=query(scope,seq)?;
 let payload=payload.unwrap_or_default();
 if payload.len()>MAX_STATUS_BYTES{return Err(PipeError::InvalidReply);}
 let header=format!("KGWSA1 testnet10 {} {} {} {}\n",scope.worker_pid,scope.bridge_epoch,seq,payload.len());
 writer.write_all(header.as_bytes()).and_then(|_|writer.write_all(&payload)).and_then(|_|writer.flush()).map_err(|_|PipeError::Io)
}
pub fn exchange_status<R:BufRead,W:Write>(scope:OwnerScope,seq:u64,reader:&mut R,writer:&mut W)->Result<Option<Vec<u8>>,PipeError>{
 let req=query(scope,seq)?;
 writer.write_all(req.as_bytes()).and_then(|_|writer.flush()).map_err(|_|PipeError::Io)?;
 let raw=read_frame(reader).map_err(PipeError::Ingress)?.ok_or(PipeError::Closed)?;
 let text=std::str::from_utf8(&raw).map_err(|_|PipeError::InvalidReply)?;
 let p:Vec<_>=text.strip_suffix('\n').ok_or(PipeError::InvalidReply)?.split(' ').collect();
 if p.len()!=6||p[0]!="KGWSA1"||p[1]!="testnet10"||p[2]!=scope.worker_pid.to_string()||p[3]!=scope.bridge_epoch.to_string()||number(p[4])!=Some(seq){return Err(PipeError::InvalidReply);}
 let len=p[5].parse::<usize>().map_err(|_|PipeError::InvalidReply)?;
 if len.to_string()!=p[5]||len>MAX_STATUS_BYTES{return Err(PipeError::InvalidReply);}
 if len==0{return Ok(None);}
 let mut bytes=vec![0;len];reader.read_exact(&mut bytes).map_err(|_|PipeError::Io)?;
 Ok(Some(bytes))
}
#[cfg(test)]
mod tests{
 use super::*;
 fn s()->OwnerScope{OwnerScope{network:Network::Testnet10,worker_pid:42,bridge_epoch:19}}
 #[test]fn status_roundtrip(){let mut response=Vec::new();write_status(&mut response,s(),1,Some(b"example".to_vec())).unwrap();let mut out=Vec::new();assert_eq!(exchange_status(s(),1,&mut std::io::Cursor::new(response),&mut out).unwrap(),Some(b"example".to_vec()));assert_eq!(out,query(s(),1).unwrap().into_bytes());}
 #[test]fn unavailable_is_not_zero(){let mut response=Vec::new();write_status(&mut response,s(),1,None).unwrap();assert_eq!(exchange_status(s(),1,&mut std::io::Cursor::new(response),&mut Vec::new()).unwrap(),None);}
 #[test]fn rejects_wrong_query_scope_and_replay(){assert!(parse_query(b"KGWS1 testnet10 43 19 1\n",s(),1).is_err());assert!(parse_query(query(s(),1).unwrap().as_bytes(),s(),2).is_err());}
 #[test]fn rejects_wrong_reply_scope_sequence_and_size(){for raw in [b"KGWSA1 testnet10 43 19 1 0\n".as_slice(),b"KGWSA1 testnet10 42 19 2 0\n",b"KGWSA1 testnet10 42 19 1 16385\n",b"KGWSA1 testnet10 42 19 1 00\n"]{assert_eq!(exchange_status(s(),1,&mut std::io::Cursor::new(raw),&mut Vec::new()),Err(PipeError::InvalidReply));}}
 #[test]fn rejects_truncated_payload(){assert_eq!(exchange_status(s(),1,&mut std::io::Cursor::new(b"KGWSA1 testnet10 42 19 1 8\nshort"),&mut Vec::new()),Err(PipeError::Io));}
}
