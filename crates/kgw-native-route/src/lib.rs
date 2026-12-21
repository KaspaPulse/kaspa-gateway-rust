//! Qualification only: no production node is launched.
#[path="../../kaspa-gateway-rk-node/src/worker_supervisor.rs"]
pub mod worker_supervisor;
#[path="../../kaspa-gateway-rk-node/src/worker_ipc.rs"]
pub mod worker_ipc;
#[path="worker_admission.rs"]
mod worker_admission;
#[path="windows_rpc_owner.rs"]
mod windows_rpc_owner;
#[path="windows_rpc_witness_adapter.rs"]
mod windows_rpc_witness_adapter;
#[cfg(all(test,windows))]
mod tests {
 use super::{worker_ipc::sha256_file,windows_rpc_witness_adapter::PinnedEngine};
 #[test]
 fn immutable_pin_rejects_wrong_digest_and_write() {
   let root=std::env::temp_dir().join(format!("kgw-rpc-pin-{}",uuid::Uuid::new_v4()));
   std::fs::create_dir(&root).unwrap();
   let target=root.join("engine.bin");
   std::fs::write(&target,b"qualification fixture").unwrap();
   let digest=sha256_file(&target).unwrap();
   assert!(PinnedEngine::open(&target,&"0".repeat(64)).is_err());
   let pin=PinnedEngine::open(&target,&digest).unwrap();
   assert_eq!(pin.digest(),digest);
   assert_eq!(pin.path(),target.canonicalize().unwrap());
   assert!(std::fs::OpenOptions::new().write(true).open(&target).is_err());
   assert!(std::fs::remove_file(&target).is_err());
   drop(pin);
   std::fs::remove_dir_all(root).unwrap();
 }
}

#[path="managed_worker.rs"]
mod managed_worker;
#[path="runtime_lease.rs"]
mod runtime_lease;
#[path="trusted_node_runtime.rs"]
mod trusted_node_runtime;

#[cfg(test)] mod real_native_engine;

#[cfg(windows)] mod runtime_actor;

#[cfg(windows)] pub mod desktop_runtime_adapter;

#[cfg(all(windows,test))] mod remote_attachment;

#[cfg(windows)] mod secure_remote_worker;

#[cfg(all(windows,test))] mod stratum_witness;
