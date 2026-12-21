use std::{net::SocketAddr,path::Path};
#[derive(Debug,Clone,Copy,PartialEq,Eq)] pub enum Net { Mainnet,Tn10,Tn13,Tn14 }
#[derive(Debug,Clone,Copy,PartialEq,Eq)] pub enum Family { Mainline,DagKnight,Pq }
pub fn family(n:Net)->Family {match n {Net::Mainnet|Net::Tn10=>Family::Mainline,Net::Tn13=>Family::DagKnight,Net::Tn14=>Family::Pq}}
pub fn revision(f:Family)->&'static str {match f {Family::Mainline=>"2607c4629fe3eddad4e957247c6955358fc96e04",Family::DagKnight=>"da829d7c80c097b36560ccebadfb4cc00c5f1eb3",Family::Pq=>"db206130e91064a22b4ddcee994f0c58d2b8a481"}}
#[derive(Clone)] pub struct Launch<'a> {net:Net, family:Family,pid:u32,parent:u32,nonce:&'a str,artifact:&'a str,data:&'a Path,rpc:SocketAddr,opt_in:bool}
#[derive(Clone)] pub struct Attestation<'a>{net:Net,family:Family,pid:u32,nonce:&'a str,artifact:&'a str,data:&'a Path,rpc:SocketAddr,revision:&'a str}
pub fn validate(h:&Launch,a:&Attestation)->bool {
 h.family==family(h.net) && (h.net!=Net::Tn14||h.opt_in) && h.pid!=0 && h.parent!=0 && h.pid!=h.parent
 && h.nonce.len()>=32 && h.artifact.len()==64 && h.artifact.bytes().all(|b|b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
 && h.data.is_absolute() && h.rpc.ip().is_loopback() && h.rpc.port()!=0
 && a.net==h.net && a.family==h.family && a.pid==h.pid && a.nonce==h.nonce && a.artifact==h.artifact
 && a.data==h.data && a.rpc==h.rpc && a.revision==revision(h.family)
}
// Paths and artifact digests here are host-verified inputs; this proof does not canonicalize or authenticate IPC.
fn paths_overlap(a:&Path,b:&Path)->bool {
 #[cfg(windows)] { let a=std::path::PathBuf::from(a.to_string_lossy().to_lowercase()); let b=std::path::PathBuf::from(b.to_string_lossy().to_lowercase()); a.starts_with(&b)||b.starts_with(&a) }
 #[cfg(not(windows))] { a.starts_with(b)||b.starts_with(a) }
}
pub fn reserve(h:&Launch,active:&[Launch])->bool {active.iter().all(|x|x.net!=h.net && x.pid!=h.pid && x.rpc!=h.rpc && !paths_overlap(x.data,h.data))}
#[derive(Debug,PartialEq,Eq)] pub enum Mining {Denied,CpuOnly,LocalStratum}
pub fn mining(n:Net,rpc:bool,synced:bool,manual:bool,experimental:bool)->Mining{
 if !rpc||!synced||!manual||(n==Net::Tn14&&!experimental){return Mining::Denied}
 match n {Net::Tn10|Net::Tn13=>Mining::CpuOnly,Net::Mainnet|Net::Tn14=>Mining::LocalStratum}
}
#[cfg(test)] mod tests {
 use super::*;
 #[cfg(windows)] const MAIN:&str=r"C:\isolated\main";
 #[cfg(not(windows))] const MAIN:&str="/isolated/main";
 #[cfg(windows)] const CHILD:&str=r"C:\isolated\main\child";
 #[cfg(not(windows))] const CHILD:&str="/isolated/main/child";
 #[cfg(windows)] const OTHER:&str=r"C:\isolated\tn10";
 #[cfg(not(windows))] const OTHER:&str="/isolated/tn10";
 fn host()->Launch<'static>{Launch{net:Net::Mainnet,family:Family::Mainline,pid:20,parent:10,nonce:"01234567890123456789012345678901",artifact:"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",data:Path::new(MAIN),rpc:"127.0.0.1:39330".parse().unwrap(),opt_in:false}}
 fn evidence<'a>(h:&Launch<'a>)->Attestation<'a>{Attestation{net:h.net,family:h.family,pid:h.pid,nonce:h.nonce,artifact:h.artifact,data:h.data,rpc:h.rpc,revision:revision(h.family)}}
 #[test] fn routes(){assert_eq!(family(Net::Mainnet),Family::Mainline);assert_eq!(family(Net::Tn10),Family::Mainline);assert_eq!(family(Net::Tn13),Family::DagKnight);assert_eq!(family(Net::Tn14),Family::Pq)}
 #[test] fn correct(){let h=host();assert!(validate(&h,&evidence(&h)))}
 #[test] fn wrong_family(){let h=host();let mut a=evidence(&h);a.family=Family::Pq;assert!(!validate(&h,&a))}
 #[test] fn wrong_network(){let h=host();let mut a=evidence(&h);a.net=Net::Tn10;assert!(!validate(&h,&a))}
 #[test] fn wrong_pid(){let h=host();let mut a=evidence(&h);a.pid=h.parent;assert!(!validate(&h,&a))}
 #[test] fn wrong_nonce(){let h=host();let mut a=evidence(&h);a.nonce="different";assert!(!validate(&h,&a))}
 #[test] fn wrong_artifact(){let h=host();let mut a=evidence(&h);a.artifact="bad";assert!(!validate(&h,&a))}
 #[test] fn wrong_revision(){let h=host();let mut a=evidence(&h);a.revision=revision(Family::Pq);assert!(!validate(&h,&a))}
 #[test] fn wrong_path(){let h=host();let mut a=evidence(&h);a.data=Path::new("/other");assert!(!validate(&h,&a))}
 #[test] fn nonlocal_rpc(){let mut h=host();h.rpc="0.0.0.0:39330".parse().unwrap();assert!(!validate(&h,&evidence(&h)))}
 #[test] fn pq_requires_opt_in(){let mut h=host();h.net=Net::Tn14;h.family=Family::Pq;assert!(!validate(&h,&evidence(&h)));h.opt_in=true;assert!(validate(&h,&evidence(&h)))}
 #[test] fn ownership(){let h=host();let mut b=h.clone();b.net=Net::Tn10;b.pid=21;b.rpc="127.0.0.1:39331".parse().unwrap();assert!(!reserve(&b,&[h.clone()]));b.data=Path::new(CHILD);assert!(!reserve(&b,&[h.clone()]));b.data=Path::new(OTHER);assert!(reserve(&b,&[h]))}
 #[test] fn unsynced_denied(){for n in [Net::Mainnet,Net::Tn10,Net::Tn13,Net::Tn14]{assert_eq!(mining(n,true,false,true,true),Mining::Denied);assert_eq!(mining(n,false,true,true,true),Mining::Denied);assert_eq!(mining(n,true,true,false,true),Mining::Denied)}}
 #[test] fn cpu_only(){for n in [Net::Tn10,Net::Tn13]{assert_eq!(mining(n,true,true,true,true),Mining::CpuOnly)}}
 #[test] fn stratum_policy(){assert_eq!(mining(Net::Mainnet,true,true,true,false),Mining::LocalStratum);assert_eq!(mining(Net::Tn14,true,true,true,false),Mining::Denied);assert_eq!(mining(Net::Tn14,true,true,true,true),Mining::LocalStratum)}
}

/// Only Mainline may use the Mainline-linked owner. Other families require their own process.
pub fn permits_mainline_owner(n:Net)->bool { family(n)==Family::Mainline }

#[cfg(test)] #[test] fn mainline_boundary(){ assert!(permits_mainline_owner(Net::Mainnet)); assert!(permits_mainline_owner(Net::Tn10)); assert!(!permits_mainline_owner(Net::Tn13)); assert!(!permits_mainline_owner(Net::Tn14)); }

#[cfg(all(test,windows))] #[test] fn case_alias_is_same_data(){ assert!(paths_overlap(Path::new(r"C:\isolated\Main"),Path::new(r"c:\ISOLATED\main"))); }
