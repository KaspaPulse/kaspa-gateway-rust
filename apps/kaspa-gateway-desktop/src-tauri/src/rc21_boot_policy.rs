//! V16: exact opt-in QA boot policy. No registration or process creation.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Phase{Ready,Claimed,Suppressed}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum StopReason{Manual,Shutdown,Internal}
pub fn allowed_binding(slot:&str,start_type:u32,qualified:bool)->bool{
    matches!(slot,"mainnet"|"testnet10"|"mainnet-bridge"|"testnet10-bridge")&&(start_type==3||(start_type==2&&qualified))
}
pub fn valid_nonce(n:&str)->bool{n.len()==32&&n.bytes().all(|c|c.is_ascii_digit()||(b'a'..=b'f').contains(&c))}
pub fn claim(phase:Phase)->Option<Phase>{if phase==Phase::Ready{Some(Phase::Claimed)}else{None}}
pub fn before_stop(phase:Phase,reason:StopReason)->Phase{
    if phase==Phase::Claimed&&reason==StopReason::Manual{Phase::Suppressed}else{phase}
}
pub fn after_stop(phase:Phase,reason:StopReason,graceful:bool)->Phase{
    if phase==Phase::Claimed&&reason==StopReason::Shutdown&&graceful{Phase::Ready}else{phase}
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn only_exact_qualified_slots(){for s in ["mainnet","testnet10","mainnet-bridge","testnet10-bridge"]{assert!(allowed_binding(s,2,true));assert!(!allowed_binding(s,2,false));assert!(allowed_binding(s,3,false));assert!(!allowed_binding(s,4,true));}for s in ["other","testnet13","../mainnet"]{assert!(!allowed_binding(s,2,true));assert!(!allowed_binding(s,3,true));}}
    #[test]fn strict_nonce(){assert!(valid_nonce("0123456789abcdef0123456789abcdef"));assert!(!valid_nonce("../bad"));assert!(!valid_nonce("0123456789ABCDEF0123456789ABCDEF"));}
    #[test]fn exclusive_claim(){assert_eq!(claim(Phase::Ready),Some(Phase::Claimed));assert_eq!(claim(Phase::Claimed),None);assert_eq!(claim(Phase::Suppressed),None);}
    #[test]fn manual_stop_suppresses_before_shutdown(){let p=before_stop(Phase::Claimed,StopReason::Manual);assert_eq!(p,Phase::Suppressed);assert_eq!(after_stop(p,StopReason::Shutdown,true),Phase::Suppressed);assert_eq!(claim(p),None);}
    #[test]fn graceful_system_shutdown_rearms(){let p=after_stop(Phase::Claimed,StopReason::Shutdown,true);assert_eq!(p,Phase::Ready);assert_eq!(claim(p),Some(Phase::Claimed));}
    #[test]fn crash_failed_stop_or_internal_error_fail_closed(){for reason in [StopReason::Manual,StopReason::Internal,StopReason::Shutdown]{assert_ne!(after_stop(Phase::Claimed,reason,false),Phase::Ready);}assert_eq!(after_stop(Phase::Claimed,StopReason::Internal,true),Phase::Claimed);}
}
