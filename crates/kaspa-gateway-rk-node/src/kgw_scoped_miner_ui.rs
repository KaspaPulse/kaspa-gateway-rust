//! Native-only adapter for one explicitly started local controlled owner.
//! Admission is not hardware execution. No credential enrollment or IPC listener.
use kaspa_gateway_rk_bridge::{
    NativeObservation,read_native_observation_v1,read_native_miner_raw_v1,
    device_status_wire::{ReceivedView,StatusReceiver},
    independent_miner_ingress::{decode,MAX_FRAME},
    independent_miner_mailbox::{OperatorMailbox,REQUEST_MAX_AGE},
    independent_miner_session::{OwnerScope,Network},
};
use serde::Serialize;
use std::time::{Duration,Instant};

#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct EngineLog{
    pub generation:String,pub active:bool,pub text:String,pub discarded:u64,
}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct LocalMinerView{
    pub network:&'static str,pub worker_pid:u32,pub bridge_epoch:String,
    pub session_open:bool,pub cpu:EngineLog,pub gpu:EngineLog,
    pub devices:Option<ReceivedView>,
}
#[derive(Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct RequestReceipt{
    pub admitted:bool,pub sequence:String,pub next_sequence:Option<String>,
    pub execution_verified:bool,pub error:Option<String>,
    pub error_code:Option<&'static str>,
}
struct RequestPort{
    mailbox:OperatorMailbox,
    next:u64,
    closed:bool,
}
impl RequestPort{
    fn new(mailbox:OperatorMailbox)->Result<Self,String>{
        let scope=mailbox.scope();
        if scope.network!=Network::Testnet10||scope.worker_pid!=std::process::id()||scope.bridge_epoch==0{
            mailbox.close();return Err("invalid native desktop owner scope".into());
        }
        Ok(Self{mailbox,next:1,closed:false})
    }
    fn close(&mut self){self.closed=true;self.mailbox.close();}
    fn request(&mut self,scope:OwnerScope,operation:&str)->Result<RequestReceipt,String>{
        if self.closed{return Err("native operator closed; explicit new owner required".into());}
        if scope!=self.mailbox.scope(){return Err("stale native owner identity".into());}
        if operation.is_empty()||operation.len()>MAX_FRAME/2||!operation.bytes().all(|b|b==b' '||b.is_ascii_graphic()){
            return Err("invalid bounded engine operation".into());
        }
        let seq=self.next;
        let frame=format!("KGW1 testnet10 {} {} {} {}\n",scope.worker_pid,scope.bridge_epoch,seq,operation);
        let req=decode(frame.as_bytes(),scope).map_err(|_|"invalid engine operation")?;
        let start=Instant::now();
        let receipt=self.mailbox.submit(req,start).map_err(|e|format!("native admission refused: {e:?}"))?;
        let deadline=start+REQUEST_MAX_AGE+Duration::from_millis(300);
        loop{
            match receipt.try_receive(){
                Ok(Some(a)) if a.sequence==seq=>{
                    let Some(next)=a.next_sequence else{
                        self.close();return Err("native sequence exhausted; owner disarmed".into());
                    };
                    if next!=seq&&seq.checked_add(1)!=Some(next){
                        self.close();return Err("native sequence mismatch; owner disarmed".into());
                    }
                    self.next=next;
                    return Ok(RequestReceipt{admitted:a.result.is_ok(),sequence:seq.to_string(),
                        next_sequence:Some(next.to_string()),execution_verified:false,
                        error:a.result.err().map(|e|format!("{e:?}")),
                        error_code:a.result.err().map(|e|e.public_code())});
                }
                Ok(None) if Instant::now()<deadline=>std::thread::sleep(Duration::from_millis(10)),
                _=>{self.close();return Err("native admission uncertain; owner disarmed; no automatic retry".into());}
            }
        }
    }
}

/// Constructed only by the native owner creation path, never from WebView data.
pub(crate) struct ScopedMinerUi{
    port:RequestPort,observation:NativeObservation,read_seq:u64,
}
impl ScopedMinerUi{
    pub(crate) fn new(operator:OperatorMailbox,observation:NativeObservation)->Result<Self,String>{
        Ok(Self{port:RequestPort::new(operator)?,observation,read_seq:0})
    }
    pub(crate) fn close(&mut self){self.port.close();}
    pub(crate) fn closed(&self)->bool{self.port.closed}
    pub(crate) fn scope(&self)->OwnerScope{self.port.mailbox.scope()}
    pub(crate) fn request(&mut self,pid:u32,epoch:u64,operation:&str)->Result<RequestReceipt,String>{
        self.port.request(OwnerScope{network:Network::Testnet10,worker_pid:pid,bridge_epoch:epoch},operation)
    }
    pub(crate) fn view(&mut self)->Result<LocalMinerView,String>{
        let scope=self.port.mailbox.scope();
        let raw=read_native_miner_raw_v1(&self.observation).ok_or("native raw source unavailable")?;
        if raw.worker_pid!=scope.worker_pid||raw.bridge_epoch!=scope.bridge_epoch{
            return Err("native raw owner identity mismatch".into());
        }
        let devices=if raw.session_open&&!self.port.closed{
            self.read_seq=self.read_seq.checked_add(1).ok_or("native read sequence exhausted")?;
            read_native_observation_v1(&self.observation,self.read_seq).and_then(|bytes|{
                let mut receiver=StatusReceiver::new(scope).ok()?;
                let now=Instant::now();receiver.receive(&bytes,now).ok()?;receiver.view(Instant::now())
            })
        }else{None};
        Ok(LocalMinerView{network:"testnet10",worker_pid:scope.worker_pid,
            bridge_epoch:scope.bridge_epoch.to_string(),session_open:raw.session_open&&!self.port.closed,
            cpu:EngineLog{generation:raw.cpu.generation.to_string(),active:raw.session_open&&raw.cpu.active,text:raw.cpu.text,discarded:raw.cpu.discarded},
            gpu:EngineLog{generation:raw.gpu.generation.to_string(),active:raw.session_open&&raw.gpu.active,text:raw.gpu.text,discarded:raw.gpu.discarded},devices})
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use kaspa_gateway_rk_bridge::{
      independent_miner_control::{Capability,EngineId,Limits,SafetyGate},
      independent_miner_mailbox::{channel,GateSample,OwnerMailbox},
      independent_miner_session::OwnerSession
    };
    fn pair()->(RequestPort,OwnerMailbox,OwnerScope){
        let scope=OwnerScope{network:Network::Testnet10,worker_pid:std::process::id(),bridge_epoch:73};
        let mut session=OwnerSession::new(scope).unwrap();
        session.register(EngineId::Cpu,Capability::Cpu{max_threads:4},Limits::Cpu{threads:1}).unwrap();
        let (operator,owner)=channel(session);(RequestPort::new(operator).unwrap(),owner,scope)
    }
    fn gate(open:bool)->GateSample{GateSample{observed_at:Instant::now(),gate:SafetyGate{
        network_allowed:open,identity_verified:open,synchronized:open,observation_fresh:open,
        bridge_ready:open,operator_session:true}}}
    #[test]fn foreign_scope_never_queued(){
        let(mut port,mut owner,scope)=pair();let mut other=scope;other.bridge_epoch+=1;
        assert!(port.request(other,"enable cpu").is_err());
        assert!(owner.poll(Instant::now(),gate(true)).unwrap().is_empty());assert_eq!(port.next,1);
    }
    #[test]fn invalid_operations_do_not_consume_sequence(){
        let(mut port,mut owner,scope)=pair();
        for op in ["start-all","enable cpu\nstop-all","cpu-threads 0","select cpu cpu",""]{
            assert!(port.request(scope,op).is_err());
        }
        assert_eq!(port.next,1);assert!(owner.poll(Instant::now(),gate(true)).unwrap().is_empty());
    }
    #[test]fn closed_port_never_queues(){
        let(mut port,mut owner,scope)=pair();port.close();
        assert!(port.request(scope,"enable cpu").is_err());
        assert!(owner.poll(Instant::now(),gate(true)).unwrap().is_empty());
    }
    #[test]fn real_mailbox_receipt_does_not_claim_engine_execution(){
        let(mut port,mut owner,scope)=pair();
        let t=std::thread::spawn(move||{
            let end=Instant::now()+Duration::from_secs(2);
            while Instant::now()<end{
                let commands=owner.poll(Instant::now(),gate(true)).unwrap();
                if !commands.is_empty(){return commands.len();}
                std::thread::sleep(Duration::from_millis(10));
            }0
        });
        let r=port.request(scope,"enable cpu").unwrap();
        assert!(r.admitted&&!r.execution_verified);assert_eq!(r.sequence,"1");
        assert_eq!(r.next_sequence.as_deref(),Some("2"));assert_eq!(t.join().unwrap(),1);
    }
    #[test]fn unsynced_gate_refuses_without_delayed_start(){
        let(mut port,mut owner,scope)=pair();
        let t=std::thread::spawn(move||{
            for _ in 0..40{
                assert!(owner.poll(Instant::now(),gate(false)).unwrap().is_empty());
                std::thread::sleep(Duration::from_millis(10));
            }
            owner
        });
        let r=port.request(scope,"enable cpu").unwrap();
        assert!(!r.admitted&&!r.execution_verified);
        assert!(r.error.as_deref().unwrap().contains("SafetyClosed"));
        assert_eq!(r.error_code,Some("safety_closed"));
        let mut owner=t.join().unwrap();assert!(owner.poll(Instant::now(),gate(true)).unwrap().is_empty());
    }
}