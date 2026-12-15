//! Actual startup choices for existing, explicitly qualified QA installations.
//! No new services, permission changes, arbitrary command lines or mining.
#![cfg(windows)]
use crate::{rc21_boot_gate as boot,rc21_service_contract::Slot,rc21_service_owner as owner,
 windows_service_binding as binding,windows_service_inventory as inventory,startup_login_activation as login};
use serde::Serialize;
use std::{collections::BTreeMap,fs,path::Path};
mod admission;
static REQUESTS:admission::Gate=admission::Gate::new();
const KEYS:[&str;7]=["gui","node:mainnet","node:testnet10","node:testnet13","bridge:mainnet","bridge:testnet10","bridge:testnet13"];
#[derive(Serialize,Debug)]
pub struct Choice{key:&'static str,enabled:bool,available:bool,reason:&'static str,held_reason:Option<String>}
#[derive(Serialize)]
pub struct Snapshot{
 choices:Vec<Choice>,
 production_activation_available:bool,
 bridge_rpc:BTreeMap<&'static str,&'static str>,
}

fn qualified_rpc(slot:Slot,operator:bool)->Option<&'static str>{
 if !slot.bridge(){return None;}
 if operator{crate::integrated_runtime_commands::operator_session_policy_v50::rpc(slot.network())}
 else{Some(slot.rpc())}
}
fn hold(key:&'static str,reason:impl Into<String>)->Choice{Choice{key,enabled:false,available:false,reason:"unavailable",held_reason:Some(reason.into())}}
fn slot_for(key:&str)->Option<Slot>{match key{
 "node:mainnet"=>Some(Slot::Mainnet),"node:testnet10"=>Some(Slot::Testnet10),
 "bridge:mainnet"=>Some(Slot::MainnetBridge),"bridge:testnet10"=>Some(Slot::Testnet10Bridge),_=>None
}}
fn gui()->Result<Choice,String>{
 gui_choice(&login::kgw_login_activation_status_v1()?)
}
fn gui_choice(s:&login::LoginStatus)->Result<Choice,String>{
 if !s.eligible{return Ok(hold("gui","Login activation requires the qualified installed GUI"));}
 if crate::operator_session_startup_v50::is_restoring(){return Ok(Choice{key:"gui",enabled:s.active,available:false,reason:"unavailable",held_reason:Some("Restoring selected components after sign-in".into())});}
 if s.registration=="CONFLICT"||(s.registration=="ENABLED"&&!s.active){return Ok(hold("gui","Existing startup registration or receipt requires review"));}
 Ok(Choice{key:"gui",enabled:s.active,available:true,reason:if s.active{"enabled"}else{"disabled"},held_reason:None})
}
fn context(slot:Slot)->Result<(binding::Config,boot::Grant,boot::Phase,inventory::ServiceEvidence),String>{
 // Avoid expensive executable hashing when no administrator-provisioned
 // qualification exists; a missing/invalid grant is never an activation.
 let grant_path=Path::new(crate::rc21_service_contract::INSTALL_ROOT).join(format!("boot-{}-v1.json",slot.arg()));
 if !grant_path.is_file(){return Err("Boot qualification unavailable".into());}
 let cfg=owner::verify_gui_binding(slot)?;
 let grant=boot::load_grant(slot,&owner::installed_digest()?)?;
 let phase=boot::current_phase(&grant)?;
 let svc=inventory::inspect(slot.name()).map_err(|e|e.to_string())?;
 Ok((cfg,grant,phase,svc))
}
fn armed(cfg:&binding::Config,phase:boot::Phase,svc:&inventory::ServiceEvidence)->bool{
 cfg.start_type==2&&((phase==boot::Phase::Ready&&svc.state==inventory::State::Stopped)||(phase==boot::Phase::Claimed&&svc.state==inventory::State::Running))
}
fn dependency_armed(slot:Slot)->Result<(),String>{
 let (cfg,_g,phase,svc)=context(slot.node())?;
 if !armed(&cfg,phase,&svc)||!matches!(svc.state,inventory::State::Stopped|inventory::State::Running){
  return Err("Enable the matching automatic node first".into());
 }
 Ok(())
}
fn idle(slot:Slot,cfg:&binding::Config,svc:&inventory::ServiceEvidence)->Result<(),String>{
 if svc.state!=inventory::State::Stopped||svc.pid.is_some(){return Err("Stop the isolated component before changing its boot setting".into());}
 if !slot.bridge(){
  let dependent=inventory::inspect(slot.dependent_bridge().name()).map_err(|e|e.to_string())?;
  let dep_cfg=owner::config_matches(slot.dependent_bridge(),&owner::installed_exe())?;
  if dependent.state!=inventory::State::Stopped||dep_cfg.start_type!=3{return Err("Disable and stop the dependent automatic bridge first".into());}
 }
 owner::gui_boot_preflight(slot)?;
 let root=Path::new(crate::rc21_service_contract::DATA_ROOT).join("runtime-ownership");
 crate::startup_gui_entry::verify_plain_ancestry(&root).map_err(|e|e.to_string())?;
 let roles:Vec<&str>=if slot.bridge(){vec!["bridge"]}else{vec!["node","bridge"]};
 for role in roles{
  let p=root.join(format!("{role}-{}.json",slot.network()));
  match fs::symlink_metadata(p){
   Err(e) if e.kind()==std::io::ErrorKind::NotFound=>(),_=>return Err("Existing runtime lease; preserve".into())
  }
 }
 binding::qa_boot_change_permission(slot.name(),cfg).map_err(|e|e.to_string())
}
fn qualification(slot:Slot,cfg:&binding::Config,phase:boot::Phase,svc:&inventory::ServiceEvidence,enabled:bool)->Result<(),String>{
 if phase==boot::Phase::Claimed{return Err("Existing boot claim; stop or review required".into());}
 if slot.bridge()&&!enabled{dependency_armed(slot).map_err(|e|format!("Node dependency: {e}"))?;}
 idle(slot,cfg,svc).map_err(|e|format!("Idle/configuration check: {e}"))
}
fn choice(key:&'static str,slot:Slot)->Result<Choice,String>{
 let (cfg,_grant,phase,svc)=context(slot)?;
 let enabled=armed(&cfg,phase,&svc);
 let unavailable=qualification(slot,&cfg,phase,&svc,enabled).err();
 let available=unavailable.is_none();
 if let Some(ref reason)=unavailable {
   tracing::debug!(slot=slot.arg(),reason=admission::reason_code(reason),"QA startup choice held");
 }
 Ok(Choice{key,enabled,available,reason:if available{if enabled{"enabled"}else{"disabled"}}else{"unavailable"},held_reason:unavailable})
}
fn snapshot()->Snapshot{
 let operator=login::operator_snapshot();
 let mut bridge_rpc=BTreeMap::new();
 if let Ok(ctx)=&operator{
  for slot in [Slot::MainnetBridge,Slot::Testnet10Bridge]{
   if let Some(rpc)=qualified_rpc(slot,ctx.is_some()){bridge_rpc.insert(slot.network(),rpc);}
  }
 }
 Snapshot{bridge_rpc,choices:KEYS.into_iter().map(|k|{
  if k=="gui"{
   let status=match &operator{
    Ok(Some((_,status)))=>gui_choice(status),
    Ok(None)=>gui(),
    Err(e)=>Err(e.clone()),
   };
   return status.unwrap_or_else(|e|hold(k,e));
  }
  if slot_for(k).is_none(){return hold(k,"Testnet 13 requires separate runtime qualification");}
  match &operator{
   Ok(Some((ctx,_)))=>match crate::operator_session_startup_v50::status(ctx,k){
    Ok(s)=>Choice{key:k,enabled:s.enabled,available:s.available,reason:if s.detail.is_some(){"unavailable"}else if s.enabled{"enabled"}else{"disabled"},held_reason:s.detail},
    Err(e)=>hold(k,e)
   },
   Ok(None)=>choice(k,slot_for(k).unwrap()).unwrap_or_else(|e|hold(k,e)),
   Err(e)=>hold(k,e.clone())
  }
 }).map(|mut choice|{
  choice.held_reason=choice.held_reason.as_deref().map(|s|admission::reason_code(s).to_owned());
  choice
 }).collect(),production_activation_available:false}
}
#[tauri::command]
pub async fn kgw_startup_actual_status_v1()->Result<Snapshot,String>{
 REQUESTS.run(||Ok(snapshot())).await
}
fn set_slot(key:&'static str,slot:Slot,expected:bool,enable:bool)->Result<(),String>{
 let current=choice(key,slot)?;
 if !current.available||current.enabled!=expected{return Err("Boot setting not available or changed".into());}
 if expected==enable{return Ok(());}
 let (cfg,grant,phase,svc)=context(slot)?;
 idle(slot,&cfg,&svc)?;
 if phase==boot::Phase::Claimed{return Err("Unclean prior boot state; review required".into());}
 if enable&&slot.bridge(){dependency_armed(slot)?;}
 if enable{
  // Suppress before exposing an Automatic SCM start type. An externally
  // initiated start during the transaction therefore cannot acquire a worker.
  boot::set_idle_consent(&grant,false)?;
  if cfg.start_type!=2{binding::qa_change_boot_start_type(slot.name(),&cfg,2).map_err(|e|e.to_string())?;}
  let mut armed_cfg=cfg.clone();armed_cfg.start_type=2;
  let commit=(||->Result<(),String>{
   binding::qa_boot_change_permission(slot.name(),&armed_cfg).map_err(|e|e.to_string())?;
   if slot.bridge(){dependency_armed(slot)?;}
   boot::set_idle_consent(&grant,true)
  })();
  if let Err(e)=commit{
   if cfg.start_type==3{let _=binding::qa_change_boot_start_type(slot.name(),&armed_cfg,3);}
   return Err(e);
  }
 }else{
  // Suppress first; even a failed SCM write cannot leave active consent.
  boot::set_idle_consent(&grant,false)?;
  if cfg.start_type!=3{binding::qa_change_boot_start_type(slot.name(),&cfg,3).map_err(|e|e.to_string())?;}
 }
 if choice(key,slot)?.enabled!=enable{return Err("Actual boot setting readback mismatch".into());}
 Ok(())
}
#[tauri::command]
pub async fn kgw_startup_actual_set_v1(key:String,expected:bool,enable:bool,bridge_rpc:Option<String>)->Result<Snapshot,String>{
 REQUESTS.run(move||{
  if key=="gui"{
   admission::check_rpc(false,bridge_rpc.as_deref(),None)?;
   let current=gui()?;
   if !current.available||current.enabled!=expected{return Err("Login setting not available or changed".into());}
   if expected!=enable{let result=login::kgw_login_activation_set_v1(enable)?;if result.active!=enable{return Err("Actual sign-in readback mismatch".into());}}
  }else{
   let k=KEYS.into_iter().find(|k|*k==key).ok_or("Unsupported startup component")?;
   let slot=slot_for(k).ok_or("Automatic startup not yet qualified for this component")?;
   let operator=login::operator_context()?;
   admission::check_rpc(enable&&slot.bridge(),bridge_rpc.as_deref(),qualified_rpc(slot,operator.is_some()))?;
   if let Some(ctx)=operator{crate::operator_session_startup_v50::set(&ctx,k,expected,enable)?;}else{set_slot(k,slot,expected,enable)?;}
  }
  Ok(snapshot())
 }).await
}

pub(crate) fn try_run_observation()->bool{
 let args:Vec<_>=std::env::args_os().collect();
 const FLAG:&str="--kgw-rc21-startup-observe-v1";
 if !args.iter().skip(1).any(|a|a==FLAG){return false;}
 let run=||->Result<(),String>{
  if args.len()!=3||args[1]!=FLAG{return Err("Malformed startup observation".into());}
  let key=args[2].to_str().ok_or("Invalid component encoding")?;
  let key=KEYS.into_iter().find(|k|*k==key).ok_or("Unknown component")?;
  if matches!(key,"node:testnet13"|"bridge:testnet13"){
   // Explain the hold without adding a service slot or granting activation.
   let compiled=cfg!(feature="official-kaspa-runtime-tn13");
   let reason=if compiled{"Testnet13 QA service and experimental RPC qualification required"}else{"Testnet13 runtime feature not compiled; separate experimental RPC and QA service qualification required"};
   println!("{}",serde_json::json!({"key":key,"enabled":false,"available":false,"held_reason":reason,"runtime_feature_compiled":compiled,"read_only":true,"production_activation_available":false}));
   return Ok(());
  }
  let slot=slot_for(key).ok_or("Only exact QA service components may be observed")?;
  let data=match context(slot){
   Ok((cfg,_grant,phase,svc))=>{
     let enabled=armed(&cfg,phase,&svc);
     let held=qualification(slot,&cfg,phase,&svc,enabled).err();
     serde_json::json!({"key":key,"enabled":enabled,"available":held.is_none(),
       "start_type":cfg.start_type,"phase":format!("{phase:?}"),"state":svc.state.label(),
       "held_reason":held,"read_only":true,"production_activation_available":false})
   }
   Err(e)=>serde_json::json!({"key":key,"enabled":false,"available":false,"held_reason":format!("Binding/consent check: {e}"),"read_only":true,"production_activation_available":false})
  };
  println!("{}",serde_json::to_string(&data).map_err(|e|e.to_string())?);
  Ok(())
 };
 if let Err(e)=run(){eprintln!("QA startup observation rejected: {e}");std::process::exit(2);}
 true
}
