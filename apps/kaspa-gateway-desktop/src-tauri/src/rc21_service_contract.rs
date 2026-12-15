//! RC21 V8 service QA contract. No production database or arbitrary endpoint is accepted.
pub const SERVICE_FLAG:&str="--kgw-rc21-service-qa-v1";
pub const RPC_FLAG:&str="--kgw-rc21-rpc-observe-v1";
pub const INSTALL_ROOT:&str=r"C:\Program Files\KaspaGateway-RC21-ServiceQA";
pub const DATA_ROOT:&str=r"C:\ProgramData\KaspaGateway-RC21-ServiceQA";
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Slot{Mainnet,Testnet10,MainnetBridge,Testnet10Bridge}
impl Slot{
    pub fn parse(s:&str)->Result<Self,String>{
        match s{"mainnet"=>Ok(Self::Mainnet),"testnet10"=>Ok(Self::Testnet10),"mainnet-bridge"=>Ok(Self::MainnetBridge),"testnet10-bridge"=>Ok(Self::Testnet10Bridge),_=>Err("Unknown QA slot".into())}
    }
    pub fn arg(self)->&'static str{match self{Self::Mainnet=>"mainnet",Self::Testnet10=>"testnet10",Self::MainnetBridge=>"mainnet-bridge",Self::Testnet10Bridge=>"testnet10-bridge"}}
    pub fn network(self)->&'static str{match self{Self::Mainnet|Self::MainnetBridge=>"mainnet",_=>"testnet10"}}
    pub fn bridge(self)->bool{matches!(self,Self::MainnetBridge|Self::Testnet10Bridge)}
    pub fn role(self)->&'static str{if self.bridge(){"bridge"}else{"node"}}
    pub fn name(self)->&'static str{match self{
        Self::Mainnet=>"KaspaGatewayRC21.QA.Mainnet",Self::Testnet10=>"KaspaGatewayRC21.QA.Testnet10",
        Self::MainnetBridge=>"KaspaGatewayRC21.QA.MainnetBridge",Self::Testnet10Bridge=>"KaspaGatewayRC21.QA.Testnet10Bridge"
    }}
    pub fn node(self)->Self{if self.network()=="mainnet"{Self::Mainnet}else{Self::Testnet10}}
    pub fn dependent_bridge(self)->Self{if self.network()=="mainnet"{Self::MainnetBridge}else{Self::Testnet10Bridge}}
    pub fn rpc(self)->&'static str{if self.network()=="mainnet"{"127.0.0.1:36110"}else{"127.0.0.1:36210"}}
    pub fn p2p(self)->&'static str{if self.network()=="mainnet"{"127.0.0.1:36111"}else{"127.0.0.1:36211"}}
    pub fn readiness(self)->&'static str{if self.network()=="mainnet"{"127.0.0.1:36112"}else{"127.0.0.1:36212"}}
    pub fn readiness_network(self)->u8{if self.network()=="mainnet"{1}else{10}}
    /// Testnet bridge owners attach to RPC only; an ASIC listener is forbidden.
    pub fn rpc_only_bridge(self)->bool{self==Self::Testnet10Bridge}
    pub fn stratum(self)->&'static str{if self.network()=="mainnet"{"127.0.0.1:36555"}else{"127.0.0.1:36556"}}
}
/// Exact key/value matching: never match e.g. "running=true" inside an error message.
pub fn field<'a>(line:&'a str,key:&str)->Option<&'a str>{
    if line.contains(['\n','\r']){return None;}
    let mut matches=line.split(';').filter_map(|f|f.split_once('=')).filter(|(k,_)|*k==key);
    let (_,value)=matches.next()?;
    if matches.next().is_some(){None}else{Some(value)}
}
pub fn owner_ready(line:&str,slot:Slot,parent:u32,appdir:&str)->bool{
    line.starts_with("parallel-owned-self-worker status;")
        &&field(line,"role")==Some(slot.role())&&field(line,"network")==Some(slot.network())
        &&field(line,"running")==Some("true")&&field(line,"readiness")==Some("READY")
        &&field(line,"parent_pid").and_then(|s|s.parse::<u32>().ok())==Some(parent)
        &&field(line,"worker_pid").and_then(|s|s.parse::<u32>().ok()).is_some_and(|p|p>0&&p!=parent)
        &&field(line,"appdir")==Some(appdir)&&field(line,"rpc")==Some(slot.rpc())
}
/// Native RC20 stop replies contain a semicolon-delimited diagnostic payload
/// after evidence=. Parse only the fixed, authoritative envelope. Nested
/// evidence may repeat network/role-like labels and must not override it.
pub fn graceful_stop(line:&str,slot:Slot)->bool{
    if line.contains(['\n','\r']){return false;}
    let Some((header,evidence))=line.split_once(";evidence=") else{return false;};
    if evidence.is_empty(){return false;}
    let fields:Vec<_>=header.split(';').collect();
    let [kind,role,network,pid,running,graceful,forced,outcome,exit]=fields.as_slice() else{return false;};
    *kind=="parallel-owned-self-worker stopped"
        &&role.strip_prefix("role=")==Some(slot.role())
        &&network.strip_prefix("network=")==Some(slot.network())
        &&pid.strip_prefix("pid=").and_then(|s|s.parse::<u32>().ok()).is_some_and(|p|p>0)
        &&*running=="running=false"&&*graceful=="graceful=true"
        &&*forced=="forced=false"&&*outcome=="stop_outcome=STOPPED"
        &&*exit=="exit_status=exit code: 0"
}
/// Exact readiness envelope for a single RPC-only Testnet10 bridge.
pub fn rpc_only_bridge_ready(line:&str,slot:Slot)->bool{
    if !slot.rpc_only_bridge() || field(line,"runtime_error")!=Some("none"){return false;}
    let Some((_,tail))=line.split_once(";readiness_evidence=")else{return false;};
    let Some((evidence,rest))=tail.split_once(";runtime_error=")else{return false;};
    if rest.contains(";readiness_evidence="){return false;}
    let expected=format!("node_attachment=ready;listener_count=0;listeners_ready=0;rpc_method=get_server_info;rpc_network=testnet-10;rpc_endpoint={};listener=;prometheus_listener=;listeners_ready=0;mining_readiness=not_attested",slot.rpc());
    evidence==expected
}
pub fn bridge_ready(actual:&str,expected:&str,synced:bool,score:u64)->bool{actual==expected&&synced&&score>0}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn four_slots_unique_and_separate_from_production(){
        let all=[Slot::Mainnet,Slot::Testnet10,Slot::MainnetBridge,Slot::Testnet10Bridge];
        for s in all{assert_eq!(Slot::parse(s.arg()).unwrap(),s);assert!(s.name().contains(".QA."));assert!(s.rpc().starts_with("127.0.0.1:36"));}
        assert_ne!(Slot::Mainnet.rpc(),Slot::Testnet10.rpc());
        assert_ne!(Slot::MainnetBridge.stratum(),Slot::Testnet10Bridge.stratum());
        assert!(Slot::parse("testnet13").is_err());assert!(Slot::parse("../mainnet").is_err());
    }
    #[test]fn status_fields_reject_ambiguous_or_foreign_owners(){
        let p=r"C:\ProgramData\KaspaGateway-RC21-ServiceQA\nodes\mainnet";
        let s=format!("parallel-owned-self-worker status;role=node;network=mainnet;running=true;readiness=READY;parent_pid=10;worker_pid=11;appdir={p};rpc=127.0.0.1:36110");
        assert!(owner_ready(&s,Slot::Mainnet,10,p));
        assert!(!owner_ready(&s,Slot::Mainnet,12,p));
        assert!(!owner_ready(&s,Slot::Testnet10,10,p));
        assert!(!owner_ready(&(s.clone()+";running=false"),Slot::Mainnet,10,p));
        assert!(!owner_ready(&s.replace("running=true","runtime_error=running=true"),Slot::Mainnet,10,p));
    }
    #[test]fn graceful_only_no_forced_or_ambiguous_stop(){
        let line="parallel-owned-self-worker stopped;role=bridge;network=testnet10;pid=51;running=false;graceful=true;forced=false;stop_outcome=STOPPED;exit_status=exit code: 0;evidence=joined";
        assert!(graceful_stop(line,Slot::Testnet10Bridge));
        assert!(!graceful_stop(&line.replace("forced=false","forced=true"),Slot::Testnet10Bridge));
        assert!(!graceful_stop(line,Slot::MainnetBridge));
    }
    #[test]fn actual_windows_stop_receipt_with_nested_network_evidence(){
        let line="parallel-owned-self-worker stopped;role=node;network=testnet10;pid=14600;running=false;graceful=true;forced=false;stop_outcome=STOPPED;exit_status=exit code: 0;evidence=official runtime shutdown joined;network=testnet10;already_stopped=false;bridge_joined=false;rpc_core_service_released_before_core_shutdown=true;core_shutdown=true;core_join=true;terminal_outcome=official Rusty Kaspa core shutdown and workers joined;network=testnet10;appdir=C:\\ProgramData\\KaspaGateway-RC21-ServiceQA\\nodes\\testnet10;node_mode=same-exe-self-worker";
        assert!(graceful_stop(line,Slot::Testnet10));
        assert!(!graceful_stop(line,Slot::Mainnet));
        assert!(!graceful_stop(&line.replacen("forced=false","forced=true",1),Slot::Testnet10));
        assert!(!graceful_stop(&line.replacen("exit_status=exit code: 0","exit_status=exit code: 1",1),Slot::Testnet10));
    }
    #[test]fn malformed_envelope_cannot_be_repaired_by_evidence(){
        let header="parallel-owned-self-worker stopped;role=node;network=testnet10;pid=51;running=false;graceful=true;forced=false;stop_outcome=STOPPED;exit_status=exit code: 0";
        assert!(!graceful_stop(header,Slot::Testnet10));
        assert!(!graceful_stop(&(header.to_string()+";network=testnet10;evidence=joined"),Slot::Testnet10));
        assert!(!graceful_stop(&(header.replace("graceful=true","graceful=false")+";evidence=graceful=true;stop_outcome=STOPPED"),Slot::Testnet10));
        assert!(!graceful_stop(&(header.replace("pid=51","pid=0")+";evidence=joined"),Slot::Testnet10));
    }
    #[test]fn only_testnet10_bridge_is_rpc_only(){
        assert!(Slot::Testnet10Bridge.rpc_only_bridge());
        for s in [Slot::Mainnet,Slot::Testnet10,Slot::MainnetBridge]{assert!(!s.rpc_only_bridge());}
        assert!(Slot::parse("testnet13").is_err());
    }
    #[test]fn rpc_only_readiness_must_be_exact_and_non_mining(){
        let s="parallel-owned-self-worker status;readiness_evidence=node_attachment=ready;listener_count=0;listeners_ready=0;rpc_method=get_server_info;rpc_network=testnet-10;rpc_endpoint=127.0.0.1:36210;listener=;prometheus_listener=;listeners_ready=0;mining_readiness=not_attested;runtime_error=none";
        assert!(rpc_only_bridge_ready(s,Slot::Testnet10Bridge));
        assert!(!rpc_only_bridge_ready(s,Slot::MainnetBridge));
        for (old,new) in [("listener_count=0","listener_count=1"),("rpc_network=testnet-10","rpc_network=mainnet"),("36210","36110"),("listener=;","listener=0.0.0.0:5555;"),("mining_readiness=not_attested","mining_readiness=ready"),("runtime_error=none","runtime_error=failed")]{
            assert!(!rpc_only_bridge_ready(&s.replace(old,new),Slot::Testnet10Bridge));
        }
        assert!(!rpc_only_bridge_ready(&format!("{s};readiness_evidence=duplicate"),Slot::Testnet10Bridge));
    }
    #[test]fn bridge_needs_same_network_and_verified_sync(){
        assert!(bridge_ready("mainnet","mainnet",true,1));
        assert!(!bridge_ready("mainnet","testnet-10",true,1));
        assert!(!bridge_ready("testnet-10","testnet-10",false,100));
        assert!(!bridge_ready("testnet-10","testnet-10",true,0));
    }
}
