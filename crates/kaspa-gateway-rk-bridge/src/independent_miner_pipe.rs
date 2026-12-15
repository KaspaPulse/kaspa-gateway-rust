//! V29 private inherited-stream protocol. The caller MUST attest the
//! parent/child identities and provide private streams, not public logs.
//! Replies report admission only, never hardware state.
use crate::independent_miner_ingress::{read_frame, decode, IngressError, WorkerIngress};
use crate::independent_miner_mailbox::{Admission, MailboxError, OperatorMailbox};
use crate::independent_miner_session::{Network, OwnerScope};
use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipeError { Ingress(IngressError), Io, Timeout, InvalidReply, Rejected, Closed }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PipeAdmission { pub sequence: u64, pub next_sequence: u64, pub accepted: bool, pub error_code: Option<&'static str> }

fn receipt_text(scope: OwnerScope, a: Admission) -> Result<String, PipeError> {
    let next = a.next_sequence.ok_or(PipeError::Closed)?;
    let outcome = match a.result {
        Ok(()) => "admitted".to_owned(),
        Err(error) => format!("rejected {}", error.public_code()),
    };
    Ok(format!("KGWA1 testnet10 {} {} {} {} {}\n", scope.worker_pid,
        scope.bridge_epoch, a.sequence, next, outcome))
}
pub fn parse_receipt(bytes: &[u8], scope: OwnerScope, sequence: u64) -> Result<PipeAdmission, PipeError> {
    if bytes.len() > 160 || scope.network != Network::Testnet10 { return Err(PipeError::InvalidReply); }
    let s=std::str::from_utf8(bytes).map_err(|_|PipeError::InvalidReply)?;
    let s=s.strip_suffix('\n').ok_or(PipeError::InvalidReply)?;
    let p:Vec<_>=s.split(' ').collect();
    if !matches!(p.len(),7|8) || p[0]!="KGWA1" || p[1]!="testnet10" ||
        p[2]!=scope.worker_pid.to_string() || p[3]!=scope.bridge_epoch.to_string() ||
        p[4]!=sequence.to_string() || sequence==0 {return Err(PipeError::InvalidReply);}
    let next=p[5].parse::<u64>().map_err(|_|PipeError::InvalidReply)?;
    if next.to_string()!=p[5] || (next!=sequence && Some(next)!=sequence.checked_add(1)) {return Err(PipeError::InvalidReply);}
    // Legacy seven-field rejection is accepted without a diagnostic. A
    // successful admission must never carry an error code.
    let (accepted,error_code)=match &p[6..] {
        ["admitted"] if Some(next)==sequence.checked_add(1)=>(true,None),
        ["rejected"]=>(false,None),
        ["rejected",code]=>(false,Some(MailboxError::parse_public_code(code).ok_or(PipeError::InvalidReply)?)),
        _=>return Err(PipeError::InvalidReply),
    };
    Ok(PipeAdmission{sequence,next_sequence:next,accepted,error_code})
}

/// Called on a dedicated blocking reader thread. The owner independently
/// polls the mailbox; no mining callback is performed on this thread.
/// EOF, malformed frame, a rejected request or response failure closes the
/// session. A timed-out admission is never retried automatically.
pub fn serve<R:BufRead,W:Write>(operator:OperatorMailbox, reader:&mut R, writer:&mut W) -> Result<(),PipeError> {
    serve_with_status(operator,reader,writer,|_|None)
}
/// Status requests are scoped separately and never enter the mining mailbox.
pub fn serve_with_status<R:BufRead,W:Write,F:FnMut(u64)->Option<Vec<u8>>>(operator:OperatorMailbox,reader:&mut R,writer:&mut W,mut observe:F)->Result<(),PipeError>{
    use crate::independent_miner_status_pipe::{parse_query,write_status};
    let scope=operator.scope();
    let mut ingress=WorkerIngress::new(operator).map_err(PipeError::Ingress)?;
    let mut status_sequence=1u64;
    loop {
        let Some(frame)=read_frame(reader).map_err(PipeError::Ingress)? else{return Ok(());};
        if frame.starts_with(b"KGWS1 "){
            parse_query(&frame,scope,status_sequence)?;
            write_status(writer,scope,status_sequence,observe(status_sequence))?;
            status_sequence=status_sequence.checked_add(1).ok_or(PipeError::Closed)?;
            continue;
        }
        let receipt=ingress.submit_frame(&frame).map_err(PipeError::Ingress)?;
        let deadline=Instant::now()+Duration::from_secs(3);
        let a=loop {
            if Instant::now()>=deadline {return Err(PipeError::Timeout);}
            match receipt.try_receive() {
                Ok(Some(a))=>break a,
                Ok(None)=>std::thread::sleep(Duration::from_millis(10)),
                Err(_)=>return Err(PipeError::Closed)
            }
        };
        let response=receipt_text(scope,a)?;
        writer.write_all(response.as_bytes()).and_then(|_|writer.flush()).map_err(|_|PipeError::Io)?;
        if a.result.is_err() {return Err(PipeError::Rejected);}
    }
}

/// A single outstanding request for a trusted private parent-side stream.
/// A failure is terminal for the caller: close its stream, never retry.
pub fn exchange<R:BufRead,W:Write>(scope:OwnerScope, sequence:u64, frame:&[u8], reader:&mut R, writer:&mut W)->Result<PipeAdmission,PipeError>{
    let request=decode(frame,scope).map_err(PipeError::Ingress)?;
    if request.sequence!=sequence {return Err(PipeError::InvalidReply);}
    writer.write_all(frame).and_then(|_|writer.flush()).map_err(|_|PipeError::Io)?;
    let reply=read_frame(reader).map_err(PipeError::Ingress)?.ok_or(PipeError::Closed)?;
    parse_receipt(&reply,scope,sequence)
}

#[cfg(test)]
mod tests {
 use super::*;
 fn scope()->OwnerScope{OwnerScope{network:Network::Testnet10,worker_pid:42,bridge_epoch:19}}
 #[test]fn valid_receipt_is_admission_only(){
  assert_eq!(parse_receipt(b"KGWA1 testnet10 42 19 1 2 admitted\n",scope(),1),
   Ok(PipeAdmission{sequence:1,next_sequence:2,accepted:true,error_code:None}));
  assert_eq!(parse_receipt(b"KGWA1 testnet10 42 19 1 1 rejected\n",scope(),1),
   Ok(PipeAdmission{sequence:1,next_sequence:1,accepted:false,error_code:None}));
 }
 #[test]fn v67_rejection_retains_allowlisted_reason(){
  let rejected=parse_receipt(b"KGWA1 testnet10 42 19 1 1 rejected safety_closed\n",scope(),1).unwrap();
  assert!(!rejected.accepted);
  assert_eq!(rejected.error_code,Some("safety_closed"));
  let a=Admission{sequence:1,next_sequence:Some(1),result:Err(MailboxError::SafetyClosed)};
  assert_eq!(receipt_text(scope(),a).unwrap(),"KGWA1 testnet10 42 19 1 1 rejected safety_closed\n");
  assert!(parse_receipt(b"KGWA1 testnet10 42 19 1 1 rejected raw_secret\n",scope(),1).is_err());
  assert!(parse_receipt(b"KGWA1 testnet10 42 19 1 2 admitted safety_closed\n",scope(),1).is_err());
 }
 #[test]fn rejects_stale_or_wrong_receipt(){
  for f in [b"KGWA1 testnet10 43 19 1 2 admitted\n".as_slice(),
   b"KGWA1 testnet10 42 20 1 2 admitted\n",b"KGWA1 testnet10 42 19 2 3 admitted\n",
   b"KGWA1 testnet10 42 19 1 1 admitted\n",b"KGWA1 testnet10 42 19 1 3 rejected\n",
   b"KGWA1 testnet10 42 19 1 2 running\n"] {
   assert_eq!(parse_receipt(f,scope(),1),Err(PipeError::InvalidReply));
  }
 }
 #[test]fn failure_does_not_write_command(){
  let mut output=Vec::new();
  let result=exchange(scope(),2,b"KGW1 testnet10 42 19 1 stop-all\n",&mut std::io::Cursor::new(b""),&mut output);
  assert_eq!(result,Err(PipeError::InvalidReply));assert!(output.is_empty());
 }
}
