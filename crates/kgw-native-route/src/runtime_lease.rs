//! Persistent exclusive lease. Creation is atomic and a crash leaves a fence.
//! Only a fully confirmed shutdown may release it. Never auto-remove on Drop.
use std::{fs::{self,OpenOptions},io::{self,Write},path::{Path,PathBuf}};
pub(crate) struct RuntimeLease{path:PathBuf,token:String}
fn sync_parent(p:&Path)->io::Result<()>{
 #[cfg(unix)] {std::fs::File::open(p)?.sync_all()?;}
 #[cfg(not(unix))] {let _=p;}
 Ok(())
}
impl RuntimeLease{
 pub(crate) fn acquire(root:&Path)->io::Result<Self>{
  let root=root.canonicalize()?;if !root.is_dir(){return Err(io::Error::other("runtime lease root must exist"))}
  let path=root.join("kgw-runtime-ownership.v1.lease");
  // create_new never overwrites an existing lease, directory or symlink.
  let mut f=OpenOptions::new().write(true).create_new(true).open(&path)?;
  let token=format!("KGW_RUNTIME_LEASE_V1\npid={}\nnonce={}\n",std::process::id(),uuid::Uuid::new_v4());
  // On any persistence failure the path remains a fence for manual recovery.
  f.write_all(token.as_bytes())?;f.sync_all()?;sync_parent(&root)?;
  Ok(Self{path,token})
 }
 pub(crate) fn release(self)->io::Result<()>{
  let meta=fs::symlink_metadata(&self.path)?;
  if !meta.file_type().is_file()||meta.len()!=self.token.len() as u64||fs::read_to_string(&self.path)?!=self.token{return Err(io::Error::other("lease identity changed; manual recovery required"))}
  fs::remove_file(&self.path)?;sync_parent(self.path.parent().ok_or_else(||io::Error::other("lease parent missing"))?)
 }
}
#[cfg(test)]mod tests{
 use super::*;
 struct Temp(PathBuf);impl Temp{fn new()->Self{let p=std::env::temp_dir().join(format!("kgw-lease-{}",uuid::Uuid::new_v4()));fs::create_dir(&p).unwrap();Self(p)}}impl Drop for Temp{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
 #[test]fn concurrent_acquire_denied(){let t=Temp::new();let a=RuntimeLease::acquire(&t.0).unwrap();assert!(RuntimeLease::acquire(&t.0).is_err());a.release().unwrap();RuntimeLease::acquire(&t.0).unwrap().release().unwrap();}
 #[test]fn drop_never_resets_lease(){let t=Temp::new();drop(RuntimeLease::acquire(&t.0).unwrap());assert!(RuntimeLease::acquire(&t.0).is_err());}
 #[test]fn altered_token_not_deleted(){let t=Temp::new();let a=RuntimeLease::acquire(&t.0).unwrap();fs::write(&a.path,"changed").unwrap();assert!(a.release().is_err());assert!(t.0.join("kgw-runtime-ownership.v1.lease").exists())}
 #[test]fn existing_directory_rejected(){let t=Temp::new();fs::create_dir(t.0.join("kgw-runtime-ownership.v1.lease")).unwrap();assert!(RuntimeLease::acquire(&t.0).is_err())}
}
