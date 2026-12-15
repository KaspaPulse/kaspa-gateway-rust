//! Explicit, host/network-bound existing-node storage selection.
//! Read-only preflight. Never creates, copies, migrates or resets a database.
#![cfg(windows)]
use crate::rc21_db_preservation as preservation;
use std::{fs::{self,File},io::Read,net::Ipv4Addr,os::windows::fs::MetadataExt,path::{Component,Path,PathBuf,Prefix}};
const REQUIRED:&str="existing-nodes-required-v49";
const MAX:u64=1024;
#[derive(Debug,Clone,PartialEq,Eq)]
pub(crate) struct Selection{pub(crate) appdir:PathBuf,pub(crate) rpc_host:Ipv4Addr,pub(crate) meta:String,pub(crate) utxo:String}
fn err(e:impl std::fmt::Display)->String{e.to_string()}
fn plain_dir(p:&Path)->Result<(),String>{
 let mut c=p.components();
 if !matches!(c.next(),Some(Component::Prefix(x)) if matches!(x.kind(),Prefix::Disk(_)))||!matches!(c.next(),Some(Component::RootDir))||c.any(|p|!matches!(p,Component::Normal(_))){return Err("Existing database requires a plain local drive path".into());}
 for a in p.ancestors(){if a.as_os_str().is_empty(){continue;}let m=fs::symlink_metadata(a).map_err(err)?;if !m.is_dir()||m.file_attributes()&0x400!=0{return Err("Existing database path contains a non-directory or reparse point".into());}}
 Ok(())
}
fn small(p:&Path)->Result<String,String>{
 let m=fs::symlink_metadata(p).map_err(err)?;
 if !m.is_file()||m.file_attributes()&0x400!=0||m.len()==0||m.len()>MAX{return Err("Existing database approval must be a bounded regular file".into());}
 let mut text=String::new();File::open(p).map_err(err)?.take(MAX+1).read_to_string(&mut text).map_err(err)?;
 if text.len() as u64>MAX{return Err("Oversize existing database approval".into());}Ok(text)
}
fn present(p:&Path)->Result<bool,String>{match fs::symlink_metadata(p){Ok(m) if m.is_file()&&m.file_attributes()&0x400==0=>Ok(true),Ok(_)=>Err("Unsafe existing database approval path".into()),Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(false),Err(e)=>Err(err(e))}}
fn parse(text:&str,host:&str,network:&str)->Result<Selection,String>{
 let f:Vec<_>=text.lines().collect();
 if f.len()!=7||f[0]!="KGW_EXISTING_NODE_SELECTION_V49"||host.is_empty()||!f[1].eq_ignore_ascii_case(host)||f[2]!=network{return Err("Existing database approval host/network mismatch".into());}
 let ids=preservation::parse_record(&format!("KGW_EXISTING_DB_V1\n{host}\n{network}\n{}\n{}\n",f[5],f[6]),host,network)?;
 let appdir=PathBuf::from(f[3]);
 let mut c=appdir.components();
 if !matches!(c.next(),Some(Component::Prefix(x)) if matches!(x.kind(),Prefix::Disk(_)))||!matches!(c.next(),Some(Component::RootDir))||c.any(|p|!matches!(p,Component::Normal(_)))||f[3].contains(['\0','\r','\n']){return Err("Existing database requires a plain local drive path".into());}
 let rpc_host=f[4].parse::<Ipv4Addr>().map_err(|_|"Approved RPC address must be numeric IPv4")?;
 if !(rpc_host.is_private()||rpc_host.is_loopback()) {return Err("Approved RPC address must be private or loopback".into());}
 Ok(Selection{appdir,rpc_host,meta:ids.meta,utxo:ids.utxo})
}
/// If the host is provisioned for existing-only storage, a missing, malformed or
/// mismatched approval is a hard error, not permission to initialize a new store.
pub(crate) fn load(profile:&Path,host:&str,network:&str)->Result<Option<Selection>,String>{
 let required=present(&profile.join(REQUIRED))?;
 if !matches!(network,"mainnet"|"testnet10"){return if required{Err("No approved existing database for this network".into())}else{Ok(None)};}
 let approval=profile.join(format!("approved-existing-{network}-v49.txt"));
 if !present(&approval)?{return if required{Err(format!("Existing database approval missing for {network}; new database refused"))}else{Ok(None)};}
 plain_dir(profile)?;
 let s=parse(&small(&approval)?,host,network)?;
 plain_dir(&s.appdir)?;
 preservation::verify(&s.appdir,network,&preservation::Record{meta:s.meta.clone(),utxo:s.utxo.clone()})?;
 Ok(Some(s))
}
#[cfg(test)]
mod tests{
 use super::*;
 const A:&str="01234567-89ab-cdef-0123-456789abcdef";
 const B:&str="abcdef01-2345-6789-abcd-ef0123456789";
 fn record(host:&str,network:&str,path:&str,ip:&str)->String{format!("KGW_EXISTING_NODE_SELECTION_V49\n{host}\n{network}\n{path}\n{ip}\n{A}\n{B}\n")}
 struct Fixture(PathBuf);
 impl Drop for Fixture{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
 fn fixture()->Fixture{let p=std::env::temp_dir().join(format!("kgw-selection-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));fs::create_dir(&p).unwrap();Fixture(p)}
 #[test]fn strict_binding_and_endpoint(){let s=record("C","mainnet",r"C:\KGW-Nodes\mainnet","192.168.8.23");assert_eq!(parse(&s,"c","mainnet").unwrap().meta,A);assert!(parse(&s,"other","mainnet").is_err());assert!(parse(&s,"C","testnet10").is_err());assert!(parse(&record("C","mainnet",r"C:\KGW-Nodes\mainnet","0.0.0.0"),"C","mainnet").is_err());assert!(parse(&record("C","mainnet",r"C:\KGW-Nodes\mainnet","8.8.8.8"),"C","mainnet").is_err());}
 #[test]fn rejects_remote_or_relative_paths(){for p in [r"\\host\share\mainnet",r"C:mainnet",r"C:\a\..\b",r"\\?\C:\a","relative"]{assert!(parse(&record("C","mainnet",p,"127.0.0.1"),"C","mainnet").is_err(),"{p}");}}
 #[test]fn required_missing_is_not_default(){let f=fixture();assert!(load(&f.0,"C","mainnet").unwrap().is_none());fs::write(f.0.join(REQUIRED),b"existing-only\n").unwrap();assert!(load(&f.0,"C","mainnet").is_err());assert!(load(&f.0,"C","testnet13").is_err());}
 #[test]fn malformed_approval_fails_closed_without_creating_db(){let f=fixture();let approval=f.0.join("approved-existing-mainnet-v49.txt");fs::write(&approval,"bad").unwrap();assert!(load(&f.0,"C","mainnet").is_err());let missing=f.0.join("never-create");fs::write(&approval,record("C","mainnet",missing.to_str().unwrap(),"127.0.0.1")).unwrap();assert!(load(&f.0,"C","mainnet").is_err());assert!(!missing.exists());}
}
