//! Read-only cross-process proof linking SCM parent, native RC20 lease, worker and TCP listener.
#![cfg(windows)]
use crate::{rc21_process_identity as identity,rc21_service_contract::Slot,rc21_tcp_owner,rc21_node_attestation as attestation};
use serde::Deserialize;
use std::{fs::{self,File},io::Read,os::windows::fs::MetadataExt,path::Path};
#[derive(Deserialize)]
#[serde(rename_all="camelCase")]
struct Lease{version:u8,runtime_role:String,network:String,appdir:String,node_mode:String,parent_pid:u32,parent_start_time:u64,parent_executable:String}
#[derive(Deserialize)]
#[serde(rename_all="camelCase")]
struct Worker{version:u8,runtime_role:String,network:String,parent_pid:u32,parent_start_time:u64,parent_executable:String,worker_pid:u32,worker_start_time:u64,worker_executable:String}
fn bounded<T:serde::de::DeserializeOwned>(p:&Path)->Result<T,String>{
    let m=fs::symlink_metadata(p).map_err(|e|e.to_string())?;
    if !m.is_file()||m.file_attributes()&0x400!=0||m.len()>8192{return Err("Invalid native lease file".into());}
    let mut b=Vec::new();
    File::open(p).map_err(|e|e.to_string())?.take(8193).read_to_end(&mut b).map_err(|e|e.to_string())?;
    if b.len()>8192{return Err("Oversize native lease".into());}
    serde_json::from_slice(&b).map_err(|e|e.to_string())
}
pub fn listener_is_worker(endpoint:&str,pid:u32)->Result<(),String>{
    let addr=endpoint.parse::<std::net::SocketAddrV4>().map_err(|e|e.to_string())?;
    let owner=rc21_tcp_owner::unique_listener_pid(addr).map_err(|e|e.to_string())?;
    if owner!=pid{return Err("Listener belongs to another process".into());}
    Ok(())
}
fn read_exact_lease(root:&Path,slot:Slot,scm_parent:u32,installed_exe:&Path)->Result<(Lease,Worker),String>{
    let role=slot.role();
    let dir=root.join("runtime-ownership");
    crate::startup_gui_entry::verify_plain_ancestry(&dir).map_err(|e|e.to_string())?;
    let stem=format!("{}-{}",role,slot.network());
    let lease:Lease=bounded(&dir.join(format!("{stem}.json")))?;
    let app=root.join("nodes").join(slot.network());
    let exe=installed_exe.canonicalize().map_err(|e|e.to_string())?;
    let exe=exe.to_string_lossy();
    if lease.version!=1||lease.runtime_role!=role||lease.network!=slot.network()
        ||lease.appdir!=app.to_string_lossy()||lease.node_mode!=if slot.bridge(){"external"}else{"same-exe-self-worker"}
        ||lease.parent_pid!=scm_parent||lease.parent_pid==0||lease.parent_executable!=exe{
        return Err("Node lease does not match exact SCM parent or QA data root".into());
    }
    let worker:Worker=bounded(&dir.join(format!("{stem}.{}-{}.worker.json",lease.parent_pid,lease.parent_start_time)))?;
    if worker.version!=1||worker.runtime_role!=role||worker.network!=lease.network
        ||worker.parent_pid!=lease.parent_pid||worker.parent_start_time!=lease.parent_start_time
        ||worker.parent_executable!=lease.parent_executable||worker.worker_pid==0||worker.worker_pid==lease.parent_pid
        ||worker.worker_executable!=exe{return Err("Node worker publication mismatch".into());}
    Ok((lease,worker))
}
fn verified_local_identity(root:&Path,slot:Slot,scm_parent:u32,installed_exe:&Path)->Result<attestation::Proof,String>{
    let (lease,worker)=read_exact_lease(root,slot,scm_parent,installed_exe)?;
    let parent=identity::inspect(lease.parent_pid)?;
    if parent.start_time!=lease.parent_start_time||parent.executable!=lease.parent_executable{return Err("Node parent identity changed".into());}
    let child=identity::inspect(worker.worker_pid)?;
    if child.start_time!=worker.worker_start_time||child.executable!=worker.worker_executable{return Err("Node worker identity changed".into());}
    // A stopped-network RPC session must not make its verified worker
    // impossible to stop. SCM RUNNING, exact lease/process and absence of
    // forbidden listeners are checked here; the service parent separately
    // checks live RPC attachment during start and health.
    if slot.rpc_only_bridge(){rc21_tcp_owner::no_tcp_listeners(worker.worker_pid).map_err(|e|e.to_string())?;}
    else{listener_is_worker(if slot.bridge(){slot.stratum()}else{slot.rpc()},worker.worker_pid)?;}
    parent.ensure_live()?;
    child.ensure_live()?;
    Ok(attestation::Proof{network:slot.readiness_network(),parent:lease.parent_pid,worker:worker.worker_pid,parent_start:lease.parent_start_time,worker_start:worker.worker_start_time})
}
pub fn verify_service_worker(root:&Path,slot:Slot,scm_parent:u32,installed_exe:&Path)->Result<u32,String>{
    Ok(verified_local_identity(root,slot,scm_parent,installed_exe)?.worker)
}
/// Only the node parent itself can produce a publication from its verified own worker.
pub fn own_node_proof(root:&Path,slot:Slot,installed_exe:&Path)->Result<attestation::Proof,String>{
    if slot.bridge(){return Err("Only a node can publish readiness".into());}
    verified_local_identity(root,slot,std::process::id(),installed_exe)
}
/// Bridge consumes the node's own authenticated status protocol; it does not open
/// a foreign process object. The existing direct identity check is NOT weakened
/// and is still used for all other call sites. No fallback on denied access.
pub fn attested_node_dependency(root:&Path,slot:Slot,scm_parent:u32,installed_exe:&Path)->Result<attestation::Proof,String>{
    let node=slot.node();
    let (l,w)=read_exact_lease(root,node,scm_parent,installed_exe)?;
    let expected=attestation::Proof{network:node.readiness_network(),parent:l.parent_pid,worker:w.worker_pid,parent_start:l.parent_start_time,worker_start:w.worker_start_time};
    let proof=attestation::query(node.readiness().parse().map_err(|e:std::net::AddrParseError|e.to_string())?,scm_parent,node.readiness_network())?;
    if proof!=expected{return Err("Authenticated node readiness differs from exact native lease".into());}
    listener_is_worker(node.rpc(),proof.worker)?;
    let (l2,w2)=read_exact_lease(root,node,scm_parent,installed_exe)?;
    if l2.parent_start_time!=proof.parent_start||w2.worker_start_time!=proof.worker_start||w2.worker_pid!=proof.worker{return Err("Native lease changed during readiness proof".into());}
    Ok(proof)
}
