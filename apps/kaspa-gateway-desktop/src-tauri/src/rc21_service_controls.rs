//! Manual, explicitly requested controls for the four isolated QA services.
//! No creation, elevation, boot registration, arbitrary names or production services.
#![cfg(windows)]
use crate::{rc21_service_contract as contract,rc21_service_owner as owner,rc21_service_evidence as evidence,rc21_service_ui_policy as policy,windows_service_binding as binding,windows_service_inventory as inventory};
use contract::Slot;
use serde::Serialize;
use std::{path::Path,sync::Mutex};
static ACTION_LOCK:Mutex<()>=Mutex::new(());
const SLOTS:[Slot;4]=[Slot::Mainnet,Slot::Testnet10,Slot::MainnetBridge,Slot::Testnet10Bridge];
fn err<T:std::fmt::Display>(e:T)->String{e.to_string()}
fn dependent_stopped(slot:Slot)->Result<bool,String>{
    if slot.bridge(){return Ok(true);}
    let bridge=if slot==Slot::Mainnet{Slot::MainnetBridge}else{Slot::Testnet10Bridge};
    let b=inventory::inspect(bridge.name()).map_err(err)?;
    Ok(matches!(b.state,inventory::State::NotInstalled|inventory::State::Stopped))
}
#[derive(Serialize)]
pub struct SlotStatus{
    slot:String,name:String,state:String,parent_pid:Option<u32>,worker_pid:Option<u32>,
    exact_binding:bool,can_start:bool,can_stop:bool,detail:String,
}
fn base(slot:Slot)->SlotStatus{
    SlotStatus{slot:slot.arg().into(),name:slot.name().into(),state:"UNKNOWN".into(),parent_pid:None,worker_pid:None,
        exact_binding:false,can_start:false,can_stop:false,detail:"Not verified".into()}
}
fn inspect_slot(slot:Slot)->SlotStatus{
    let mut out=base(slot);
    let svc=match inventory::inspect(slot.name()){
        Ok(v)=>v,
        Err(e)=>{
            out.detail=err(e);
            return apply_access(out,policy::State::Unknown,false,false,false);
        }
    };
    out.state=svc.state.label().into();out.parent_pid=svc.pid;
    if svc.state==inventory::State::NotInstalled {
        out.detail="Isolated QA service is not installed; no action available".into();
        return apply_access(out,policy::State::Missing,false,false,false);
    }
    let config=match owner::verify_gui_binding(slot){Ok(v)=>v,Err(e)=>{out.detail=e;return out;}};
    out.exact_binding=true;
    let dep=dependent_stopped(slot).unwrap_or(false);
    let (state,start_ok,stop_ok)=match svc.state{
        inventory::State::Stopped=>{
            let ready=owner::gui_start_preflight(slot).and_then(|()|{
                if !dep{return Err("Dependent bridge is not stopped".into());}
                binding::qa_control_permission(slot.name(),&config,true).map_err(err)
            });
            out.detail=match &ready{Ok(())=>"Qualified manual QA start available".into(),Err(e)=>e.clone()};
            (policy::State::Stopped,ready.is_ok(),false)
        }
        inventory::State::Running=>{
            let verify=svc.pid.ok_or_else(||"SCM parent PID unavailable".to_string()).and_then(|pid|evidence::verify_service_worker(Path::new(contract::DATA_ROOT),slot,pid,&owner::installed_exe()));
            if let Ok(pid)=&verify{out.worker_pid=Some(*pid);}
            let stop=verify.and_then(|_|{
                if !dep{return Err("Stop the verified dependent bridge first".into());}
                binding::qa_control_permission(slot.name(),&config,false).map_err(err)
            });
            out.detail=match &stop{Ok(())=>"Verified QA owner; graceful stop available".into(),Err(e)=>e.clone()};
            (policy::State::Running,false,stop.is_ok())
        }
        inventory::State::Unknown(_)=>{
            out.detail="Transition or unverified service state; controls held".into();
            (policy::State::Unknown,false,false)
        }
        _=>{out.detail="Transition or unverified service state; controls held".into();(policy::State::Transition,false,false)}
    };
    apply_access(out,state,start_ok,stop_ok,dep)
}
fn apply_access(mut out:SlotStatus,state:policy::State,start_ok:bool,stop_ok:bool,dep:bool)->SlotStatus {
    let access=policy::access(state,out.exact_binding,start_ok,stop_ok,dep);
    out.can_start=access.start;
    out.can_stop=access.stop;
    out
}
#[derive(Serialize)]
pub struct Snapshot{scope:&'static str,production_activation_available:bool,services:Vec<SlotStatus>}
/// Native RPC identity checks create their own bounded Tokio runtime.
/// Run the entire synchronous observation outside Tauri's async executor.
#[tauri::command]
pub async fn kgw_qa_services_status_v1()->Result<Snapshot,String>{
    tokio::task::spawn_blocking(status_sync).await
        .map_err(|e|format!("QA service observation worker failed: {e}"))?
}
fn status_sync()->Result<Snapshot,String>{
    let _guard=ACTION_LOCK.lock().map_err(|_|"Service control lock unavailable")?;
    Ok(Snapshot{scope:"Manual isolated QA services only; production activation remains on hold",production_activation_available:false,
        services:SLOTS.into_iter().map(inspect_slot).collect()})
}
#[derive(Serialize)]
pub struct ActionReceipt{slot:String,request:&'static str,state_after:SlotStatus}
#[tauri::command]
pub async fn kgw_qa_service_action_v1(slot:String,action:String)->Result<ActionReceipt,String>{
    tokio::task::spawn_blocking(move||action_sync(slot,action)).await
        .map_err(|e|format!("QA service action worker failed: {e}"))?
}
fn action_sync(slot:String,action:String)->Result<ActionReceipt,String>{
    let _guard=ACTION_LOCK.lock().map_err(|_|"Service control lock unavailable")?;
    let slot=Slot::parse(&slot)?;
    let start=match action.as_str(){"start"=>true,"stop"=>false,_=>return Err("Only explicit start/stop requests are accepted".into())};
    let observed=inspect_slot(slot);
    if (start&&!observed.can_start)||(!start&&!observed.can_stop){return Err(format!("QA control refused: {}",observed.detail));}
    // Revalidate the exact installed config and fresh action evidence immediately before SCM dispatch.
    let config=owner::verify_gui_binding(slot)?;
    if start{
        owner::gui_start_preflight(slot)?;
        if !dependent_stopped(slot)?{return Err("Dependent bridge is not stopped".into());}
    }else{
        let fresh=inventory::inspect(slot.name()).map_err(err)?;
        if fresh.state!=inventory::State::Running||fresh.pid!=observed.parent_pid{return Err("SCM owner changed".into());}
        evidence::verify_service_worker(Path::new(contract::DATA_ROOT),slot,fresh.pid.ok_or("Missing SCM PID")?,&owner::installed_exe())?;
        if !dependent_stopped(slot)?{return Err("Dependent bridge is not stopped".into());}
    }
    binding::qa_request_control(slot.name(),&config,start,observed.parent_pid).map_err(err)?;
    // A successful request is not a successful startup/stop. UI reads actual state.
    Ok(ActionReceipt{slot:slot.arg().into(),request:if start{"START_REQUESTED"}else{"STOP_REQUESTED"},state_after:inspect_slot(slot)})
}
