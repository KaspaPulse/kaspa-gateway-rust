pub mod app_config;
pub mod client_handler;
pub mod default_client;
pub mod errors;
pub mod hasher;
pub mod jsonrpc_event;
pub mod kaspaapi;
mod kgw_block_policy;
pub mod log_colors;
pub mod mining_state;
pub mod net_utils;
pub mod pow_diagnostic;
pub mod prom;
#[cfg(feature = "rkstratum_cpu_miner")]
mod kgw_template_lease;
#[cfg(feature = "rkstratum_cpu_miner")]
pub mod rkstratum_cpu_miner;
#[cfg(feature = "rkstratum_cpu_miner")]
mod kgw_cuda;
#[cfg(feature = "rkstratum_cpu_miner")]
mod kgw_miner_raw;
#[cfg(feature = "rkstratum_cpu_miner")]
pub mod kgw_miner_raw_session;
#[cfg(feature = "rkstratum_cpu_miner")]
pub mod rkstratum_cuda_miner;
#[cfg(feature = "rkstratum_cpu_miner")]
pub use rkstratum_cuda_miner::*;
pub mod share_handler;
pub mod stratum_context;
pub mod stratum_listener;
pub mod stratum_server;

pub use app_config::{BridgeConfig, InstanceConfig};
pub use client_handler::*;
pub use default_client::*;
pub use errors::*;
pub use hasher::*;
pub use jsonrpc_event::*;
pub use kaspaapi::*;
pub use mining_state::*;
pub use prom::{WorkerContext, *};
#[cfg(feature = "rkstratum_cpu_miner")]
pub use rkstratum_cpu_miner::*;
pub use share_handler::*;
pub use stratum_context::*;
pub use stratum_listener::*;
pub use stratum_server::BridgeConfig as StratumServerBridgeConfig;
pub use stratum_server::*;
 
#[cfg(all(windows,feature="rkstratum_cpu_miner"))]
mod kgw_opencl;
#[cfg(all(windows,feature="rkstratum_cpu_miner"))]
pub fn opencl_device_id()->Option<String>{kgw_opencl::Engine::first()}
