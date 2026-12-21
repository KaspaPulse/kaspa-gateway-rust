//! RC21 QA database preservation preflight. Read only; never creates, repairs,
//! migrates or deletes a database. Stable meta/index identities are host-bound.
//! Consensus generations may legitimately rotate, so the generation number
//! is not pinned. Existing data is required; opening it is still RocksDB's job.
#![cfg(windows)]
use std::{fs::{self,File},io::Read,os::windows::fs::MetadataExt,path::{Path,PathBuf}};
const REPARSE:u32=0x400;
fn err(e:impl std::fmt::Display)->String{e.to_string()}
fn plain_dir(p:&Path)->Result<(),String>{
 if !p.is_absolute(){return Err("Database path must be absolute".into());}
 for a in p.ancestors(){if a.as_os_str().is_empty(){continue;}let m=fs::symlink_metadata(a).map_err(err)?;if !m.is_dir()||m.file_attributes()&REPARSE!=0{return Err("Database ancestry is not plain".into());}}
 Ok(())
}
fn plain_file(p:&Path)->Result<fs::Metadata,String>{
 let m=fs::symlink_metadata(p).map_err(err)?;
 if !m.is_file()||m.file_attributes()&REPARSE!=0{return Err("Database file is not plain".into());}Ok(m)
}
fn small(p:&Path,limit:usize)->Result<String,String>{
 let m=plain_file(p)?;
 if m.len()==0||m.len()>limit as u64{return Err("Invalid database metadata size".into());}
 let mut s=String::new();File::open(p).map_err(err)?.take(limit as u64+1).read_to_string(&mut s).map_err(err)?;
 if s.len()>limit{return Err("Database metadata exceeds limit".into());}Ok(s)
}
fn valid_identity(s:&str)->bool{
 s.len()==36&&s.bytes().enumerate().all(|(i,b)|if matches!(i,8|13|18|23){b==b'-'}else{b.is_ascii_hexdigit()})
}
fn valid_manifest(s:&str)->bool{s.strip_prefix("MANIFEST-").is_some_and(|v|!v.is_empty()&&v.len()<=20&&v.bytes().all(|b|b.is_ascii_digit()))}
fn network_folder(n:&str)->Result<&'static str,String>{match n{"mainnet"=>Ok("kaspa-mainnet"),"testnet10"=>Ok("kaspa-testnet-10"),_=>Err("Unqualified database network".into())}}
#[derive(Debug,PartialEq,Eq)]
pub struct Record{pub meta:String,pub utxo:String}
pub fn parse_record(record:&str,host:&str,net:&str)->Result<Record,String>{
 network_folder(net)?;
 let fields:Vec<_>=record.lines().collect();
 if host.is_empty()||fields.len()!=5||fields[0]!="KGW_EXISTING_DB_V1"||!fields[1].eq_ignore_ascii_case(host)||fields[2]!=net||!valid_identity(fields[3])||!valid_identity(fields[4]){return Err("Database approval does not match host/network/identities".into());}
 Ok(Record{meta:fields[3].into(),utxo:fields[4].into()})
}
fn check_rocks(dir:&Path,expected:Option<&str>)->Result<(),String>{
 plain_dir(dir)?;
 let id=small(&dir.join("IDENTITY"),64)?;
 if !valid_identity(id.trim())||expected.is_some_and(|x|x!=id.trim()){return Err(format!("Existing database identity mismatch: {}",dir.display()));}
 let current=small(&dir.join("CURRENT"),128)?;
 let name=current.trim_end_matches(['\r','\n']);
 if !valid_manifest(name)||plain_file(&dir.join(name))?.len()==0{return Err("Missing or invalid current RocksDB manifest".into());}
 Ok(())
}
fn has_sst_bytes(dir:&Path,minimum:u64)->Result<bool,String>{
 let mut total=0u64;
 for entry in fs::read_dir(dir).map_err(err)?{
  let e=entry.map_err(err)?;let name=e.file_name();let name=name.to_str().ok_or("Invalid database filename")?;
  if !name.ends_with(".sst"){continue;}
  total=total.saturating_add(plain_file(&e.path())?.len());
  if total>=minimum{return Ok(true);}
 }
 Ok(false)
}
/// This is a tripwire against an empty/replaced store, not a proof of validity
/// or sync. Native open and network identity/readiness tests remain required.
pub fn verify(root:&Path,net:&str,approved:&Record)->Result<(),String>{
 let data=root.join(network_folder(net)?).join("datadir");
 plain_dir(&data)?;
 check_rocks(&data.join("meta"),Some(&approved.meta))?;
 let utxo=data.join("utxoindex");
 check_rocks(&utxo,Some(&approved.utxo))?;
 if !has_sst_bytes(&utxo,1024*1024)?{return Err("Existing UTXO database is missing or unexpectedly empty".into());}
 let dir=data.join("consensus");plain_dir(&dir)?;
 let mut found=false;
 for entry in fs::read_dir(&dir).map_err(err)?{
  let e=entry.map_err(err)?;let name=e.file_name();let Some(name)=name.to_str()else{continue;};
  if !name.strip_prefix("consensus-").is_some_and(|v|!v.is_empty()&&v.bytes().all(|b|b.is_ascii_digit())){continue;}
  let path=e.path();plain_dir(&path)?;
  // A transient empty generation must not count as existing useful data.
  if check_rocks(&path,None).is_ok()&&has_sst_bytes(&path,1024*1024*1024)?{found=true;break;}
 }
 if !found{return Err("No existing nonempty consensus database; initialization refused".into());}
 Ok(())
}
pub fn verify_approved(install:&Path,root:&Path,net:&str,host:&str)->Result<(),String>{
 network_folder(net)?;plain_dir(install)?;
 let file:PathBuf=install.join(format!("existing-db-{net}-v1.txt"));
 let record=parse_record(&small(&file,512)?,host,net)?;
 verify(root,net,&record)
}
#[cfg(test)]
mod tests{
 use super::*;
 const A:&str="01234567-89ab-cdef-0123-456789abcdef";
 const B:&str="abcdef01-2345-6789-abcd-ef0123456789";
 struct Fixture(PathBuf);
 impl Drop for Fixture{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
 fn fixture()->Fixture{let p=std::env::temp_dir().join(format!("kgw-db-preservation-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));fs::create_dir(&p).unwrap();Fixture(p)}
 fn rocks(p:&Path,id:&str){fs::create_dir_all(p).unwrap();fs::write(p.join("IDENTITY"),id).unwrap();fs::write(p.join("CURRENT"),"MANIFEST-000001\n").unwrap();fs::write(p.join("MANIFEST-000001"),b"fixture").unwrap();}
 #[test]fn strict_host_network_and_fields(){let s=format!("KGW_EXISTING_DB_V1\nASUS\ntestnet10\n{A}\n{B}\n");assert_eq!(parse_record(&s,"asus","testnet10").unwrap(),Record{meta:A.into(),utxo:B.into()});assert!(parse_record(&s,"other","testnet10").is_err());assert!(parse_record(&s,"ASUS","mainnet").is_err());assert!(parse_record(&format!("{s}extra"),"ASUS","testnet10").is_err());assert!(parse_record(&s,"ASUS","../testnet10").is_err());}
 #[test]fn missing_database_no_creation(){let f=fixture();let path=f.0.join("missing");assert!(verify(&path,"mainnet",&Record{meta:A.into(),utxo:B.into()}).is_err());assert!(!path.exists());}
 #[test]fn changed_identity_and_traversal_refused(){let f=fixture();let p=f.0.join("meta");rocks(&p,A);assert!(check_rocks(&p,Some(A)).is_ok());assert!(check_rocks(&p,Some(B)).is_err());fs::write(p.join("CURRENT"),"..\\outside").unwrap();assert!(check_rocks(&p,None).is_err());}
 #[test]fn empty_consensus_and_utxo_refused(){let f=fixture();let p=f.0.join("kaspa-mainnet").join("datadir");rocks(&p.join("meta"),A);rocks(&p.join("utxoindex"),B);rocks(&p.join("consensus").join("consensus-002"),A);let r=Record{meta:A.into(),utxo:B.into()};assert!(verify(&f.0,"mainnet",&r).is_err());assert!(!has_sst_bytes(&p.join("utxoindex"),1).unwrap());fs::write(p.join("utxoindex").join("000001.sst"),[1u8]).unwrap();assert!(has_sst_bytes(&p.join("utxoindex"),1).unwrap());assert!(verify(&f.0,"mainnet",&r).is_err());}
}

pub(crate) fn desktop_ids(root:&Path,net:&str)->Result<Record,String>{
 let data=root.join(network_folder(net)?).join("datadir");
 plain_dir(&data)?;
 let id=|name:&str|->Result<String,String>{
    let dir=data.join(name);plain_dir(&dir)?;
    Ok(small(&dir.join("IDENTITY"),64)?.trim().to_owned())
 };
 let record=Record{meta:id("meta")?,utxo:id("utxoindex")?};
 verify(root,net,&record)?;
 Ok(record)
}