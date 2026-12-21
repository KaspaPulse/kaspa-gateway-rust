//! Qualification-only outbound passive sync policy. No addresses or mining commands
//! from the UI; only official Mainline default seeders for Mainnet and TN10.
use std::{io,net::SocketAddr};
#[derive(Debug,Clone,Copy,PartialEq,Eq)] enum Net{Mainnet,Tn10,Tn13,Tn14}
fn parse(network:&str)->io::Result<Net>{match network{"mainnet"=>Ok(Net::Mainnet),"testnet10"=>Ok(Net::Tn10),"testnet13"=>Ok(Net::Tn13),"testnet14"=>Ok(Net::Tn14),_=>Err(io::Error::other("unknown network"))}}
pub(crate) fn args(network:&str,rpc:SocketAddr,p2p:SocketAddr)->io::Result<Vec<String>>{
 let n=parse(network)?;
 if matches!(n,Net::Tn13|Net::Tn14){return Err(io::Error::other("trusted peers unavailable; passive live sync deferred"))}
 if !rpc.is_ipv4()||!p2p.is_ipv4()||!rpc.ip().is_loopback()||!p2p.ip().is_loopback()||rpc.port()==0||p2p.port()==0||rpc==p2p{return Err(io::Error::other("passive worker requires separate loopback listeners"))}
 let mut a=vec![format!("--rpclisten={rpc}"),format!("--listen={p2p}"),"--disable-upnp".into(),"--outpeers=4".into(),"--maxinpeers=0".into()];
 if n==Net::Tn10{a.push("--testnet".into());a.push("--netsuffix=10".into())}
 Ok(a)
}
#[cfg(test)]mod tests{
 use super::*;
 fn rpc()->SocketAddr{"127.0.0.1:39101".parse().unwrap()}
 fn p2p()->SocketAddr{"127.0.0.1:39102".parse().unwrap()}
 #[test]fn only_authorized_networks(){for n in ["testnet13","testnet14","testnet","unknown"]{assert!(args(n,rpc(),p2p()).is_err())}assert!(args("mainnet",rpc(),p2p()).is_ok());assert!(args("testnet10",rpc(),p2p()).is_ok())}
 #[test]fn no_inbound_or_unsafe_mining(){for n in ["mainnet","testnet10"]{let a=args(n,rpc(),p2p()).unwrap();assert!(a.contains(&"--disable-upnp".into())&&a.contains(&"--maxinpeers=0".into())&&a.contains(&"--outpeers=4".into()));assert!(!a.iter().any(|x|x.contains("mining")||x.contains("unsafe")||x.contains("connect")||x.contains("addpeer")||x=="--nodnsseed"));}}
 #[test]fn exact_network_suffix(){let a=args("mainnet",rpc(),p2p()).unwrap();assert!(!a.iter().any(|v|v.starts_with("--testnet")||v.starts_with("--netsuffix")));let b=args("testnet10",rpc(),p2p()).unwrap();assert!(b.contains(&"--testnet".into())&&b.contains(&"--netsuffix=10".into()));}
 #[test]fn deny_wildcards_zero_ipv6_and_collision(){for a in ["0.0.0.0:39102","127.0.0.1:0","[::1]:39102","127.0.0.1:39101"]{assert!(args("mainnet",rpc(),a.parse().unwrap()).is_err());assert!(args("mainnet",a.parse().unwrap(),rpc()).is_err());}}
}
