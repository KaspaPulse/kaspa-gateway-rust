//! Pure admission rules for visible operator-session restoration, not Windows services.
pub const KEYS:[&str;4]=["node:mainnet","node:testnet10","bridge:mainnet","bridge:testnet10"];
pub fn parts(key:&str)->Option<(&str,&str)>{if !KEYS.contains(&key){return None;}key.split_once(':')}
pub fn loopback(endpoint:&str)->bool{endpoint.parse::<std::net::SocketAddr>().is_ok_and(|a|a.ip().is_loopback()&&a.port()>=1024)}
pub fn rpc(net:&str)->Option<&'static str>{match net{"mainnet"=>Some("127.0.0.1:16110"),"testnet10"=>Some("127.0.0.1:16210"),_=>None}}
pub fn admit_binding(key:&str,host:&str,digest:&str,actual_key:&str,actual_host:&str,actual_digest:&str)->bool{
 parts(key).is_some()&&!host.is_empty()&&key==actual_key&&host.eq_ignore_ascii_case(actual_host)&&digest.len()==64&&digest.bytes().all(|b|b.is_ascii_hexdigit())&&digest.eq_ignore_ascii_case(actual_digest)
}
pub fn admit_bridge(role:&str,net:&str,endpoint:&str,internal:bool,independent:bool,external:bool)->bool{
 role=="bridge"&&rpc(net)==Some(endpoint)&&!internal&&!independent&&external
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn only_supported_components(){assert!(parts("node:mainnet").is_some());assert!(parts("bridge:testnet10").is_some());for k in ["node:testnet13","miner:testnet10","gui","node:../mainnet"]{assert!(parts(k).is_none());}}
 #[test]fn loopback_and_network_exact(){assert!(loopback("127.0.0.1:5555"));assert!(loopback("[::1]:5555"));for s in ["0.0.0.0:5555","192.168.8.23:5555","127.0.0.1:0","localhost:5555"]{assert!(!loopback(s));}assert_eq!(rpc("testnet10"),Some("127.0.0.1:16210"));}
 #[test]fn rejects_miner_and_wrong_endpoint(){assert!(admit_bridge("bridge","testnet10","127.0.0.1:16210",false,false,true));assert!(!admit_bridge("bridge","testnet10","127.0.0.1:16210",true,false,true));assert!(!admit_bridge("bridge","testnet10","127.0.0.1:16210",false,true,true));assert!(!admit_bridge("bridge","testnet10","127.0.0.1:16110",false,false,true));assert!(!admit_bridge("bridge","testnet10","192.168.8.23:16210",false,false,true));assert!(!admit_bridge("bridge","testnet10","127.0.0.1:16210",false,false,false));}
 #[test]fn binding_rejects_drift(){let h="a".repeat(64);assert!(admit_binding("node:mainnet","C",&h,"node:mainnet","c",&h));assert!(!admit_binding("node:mainnet","C",&h,"node:testnet10","C",&h));assert!(!admit_binding("node:mainnet","C",&h,"node:mainnet","other",&h));assert!(!admit_binding("node:mainnet","C",&h,"node:mainnet","C",&"b".repeat(64)));}
}
