//! Independent Windows bridge ownership for TN10 and TN14, held until the native
//! owner thread and its Tokio runtime have terminated. No wait, no ACL
//! modification, no alternate namespace, no forced stop of another process.
#![cfg(windows)]
use std::{ffi::c_void,ptr};

const NAME:&str=r"Global\KaspaGateway.Testnet10.NativeBridgeOwner.v1";
const ERROR_ALREADY_EXISTS:u32=183;

#[link(name="kernel32")]
unsafe extern "system"{
    fn CreateMutexW(attributes:*const c_void,initial_owner:i32,name:*const u16)->*mut c_void;
    fn GetLastError()->u32;
    fn SetLastError(error:u32);
    fn CloseHandle(handle:*mut c_void)->i32;
}

/// The object name, not Windows mutex thread ownership, is the reservation.
/// A successful creator retains its handle throughout the native runtime.
/// Opening an existing object (including from the same thread) never grants
/// ownership. Default OS ACL: access denied means start denied.
#[must_use="retain the reservation throughout the native bridge owner lifetime"]
pub(crate) struct BridgeReservation(*mut c_void);
impl Drop for BridgeReservation{
    fn drop(&mut self){unsafe{CloseHandle(self.0);}}
}
fn acquire_named(name:&str)->Result<BridgeReservation,String>{
    if name.is_empty()||name.contains('\0')||!name.starts_with(r"Global\"){
        return Err("invalid native bridge ownership name".into());
    }
    let wide:Vec<u16>=name.encode_utf16().chain(Some(0)).collect();
    let (h,last)=unsafe{
        SetLastError(0);
        let h=CreateMutexW(ptr::null(),0,wide.as_ptr());
        (h,GetLastError())
    };
    if h.is_null(){return Err(format!("native bridge reservation unavailable; Windows error {last}"));}
    let guard=BridgeReservation(h);
    if last==ERROR_ALREADY_EXISTS{
        return Err(if name==NAME {
            "another cooperating Testnet10 bridge owner holds the machine reservation"
        } else {
            "another bridge owner holds this network's machine reservation"
        }.into());
    }
    if last!=0{return Err(format!("native bridge reservation outcome unverified; Windows error {last}"));}
    Ok(guard)
}
pub(crate) fn acquire_testnet10()->Result<BridgeReservation,String>{acquire_named(NAME)}

#[cfg(test)]
mod tests{
    use super::*;
    use std::{sync::{Arc,Barrier},process::Command,time::{SystemTime,UNIX_EPOCH}};
    fn fixture(label:&str)->String{
        format!(r"Global\KaspaGateway.QA.NativeBridgeOwner.{}.{}.{}",
            std::process::id(),SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos(),label)
    }
    fn child(name:&str,mode:&str){
        let module=module_path!().split_once("::").unwrap().1;
        let test=format!("{module}::child_fixture");
        let output=Command::new(std::env::current_exe().unwrap()).args(["--exact",&test,"--nocapture","--test-threads=1"])
            .env("KGW_QA_BRIDGE_RESERVATION_NAME",name).env("KGW_QA_BRIDGE_RESERVATION_MODE",mode)
            .output().unwrap();
        assert!(output.status.success(),"child failed: {}",String::from_utf8_lossy(&output.stdout));
        let s=String::from_utf8_lossy(&output.stdout);
        assert!(s.contains("QA_CHILD_RESERVATION_CHECKED"),"child did not run fixture");
    }
    #[test]fn child_fixture(){
        let Ok(name)=std::env::var("KGW_QA_BRIDGE_RESERVATION_NAME")else{return;};
        assert!(name.starts_with(r"Global\KaspaGateway.QA.NativeBridgeOwner."));
        let mode=std::env::var("KGW_QA_BRIDGE_RESERVATION_MODE").unwrap();
        match mode.as_str(){
            "busy"=>assert!(acquire_named(&name).is_err()),
            "free"=>{let _g=acquire_named(&name).unwrap();},
            "process-exit"=>{
                let _g=acquire_named(&name).unwrap();
                println!("QA_CHILD_RESERVATION_CHECKED");std::process::exit(0);
            },
            _=>panic!("invalid fixture mode"),
        }
        println!("QA_CHILD_RESERVATION_CHECKED");
    }
    #[test]fn same_thread_cannot_reenter(){
        let n=fixture("same");let g=acquire_named(&n).unwrap();
        assert!(acquire_named(&n).is_err());drop(g);assert!(acquire_named(&n).is_ok());
    }
    #[test]fn independent_process_refused_until_release(){
        let n=fixture("process");let g=acquire_named(&n).unwrap();
        child(&n,"busy");drop(g);child(&n,"free");
    }
    #[test]fn os_releases_object_when_process_exits(){
        let n=fixture("exit");child(&n,"process-exit");assert!(acquire_named(&n).is_ok());
    }
    #[test]fn concurrent_threads_exactly_one_reservation(){
        let n=fixture("race");let gate=Arc::new(Barrier::new(8));
        let threads:Vec<_>=(0..8).map(|_|{
            let n=n.clone();let gate=gate.clone();
            std::thread::spawn(move||{
                gate.wait();let g=acquire_named(&n);let won=g.is_ok();gate.wait();drop(g);won
            })
        }).collect();
        let winners=threads.into_iter().map(|t|t.join().unwrap()).filter(|x|*x).count();
        assert_eq!(winners,1);assert!(acquire_named(&n).is_ok());
    }
    #[test]fn early_return_releases_only_own_reservation(){
        fn failed(n:&str)->Result<(),String>{let _g=acquire_named(n)?;Err("fixture start failed".into())}
        let n=fixture("early");assert!(failed(&n).is_err());assert!(acquire_named(&n).is_ok());
    }
    #[test]fn invalid_name_never_opens_fallback(){
        assert!(acquire_named("").is_err());
        assert!(acquire_named(r"Local\KaspaGateway.QA.NativeBridgeOwner").is_err());
        assert!(acquire_named("Global\\invalid\0name").is_err());
    }
    #[test]fn unrelated_qa_names_are_independent(){
        let a=fixture("a");let b=fixture("b");
        let _a=acquire_named(&a).unwrap();let _b=acquire_named(&b).unwrap();
    }
}
pub(crate) fn acquire_testnet14()->Result<BridgeReservation,String>{acquire_named(r"Global\KaspaGateway.Testnet14.NativeBridgeOwner.v1")}
