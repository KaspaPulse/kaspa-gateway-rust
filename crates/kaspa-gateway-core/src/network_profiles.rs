//! Runtime identity is independent of the shared kaspatest address prefix.
//! The TN14 consensus delta is backported onto the pinned, hardened mainline.
pub struct NetworkProfile {
    pub key: &'static str,
    pub id: &'static str,
    pub rpc: &'static str,
    pub p2p: u16,
    pub experimental: bool,
}
pub const NETWORKS: [NetworkProfile; 4] = [
    NetworkProfile {
        key: "mainnet",
        id: "mainnet",
        rpc: "127.0.0.1:16110",
        p2p: 16111,
        experimental: false,
    },
    NetworkProfile {
        key: "testnet10",
        id: "testnet-10",
        rpc: "127.0.0.1:16210",
        p2p: 16211,
        experimental: false,
    },
    NetworkProfile {
        key: "testnet13",
        id: "testnet-13",
        rpc: "127.0.0.1:16310",
        p2p: 16711,
        experimental: true,
    },
    NetworkProfile {
        key: "testnet14",
        id: "testnet-14",
        rpc: "127.0.0.1:16810",
        p2p: 16811,
        experimental: true,
    },
];
pub const PQ_REV: &str = "36f93d7f53e274b65d21875d006dab3c3010265f";
pub const TN14_GENESIS: &str = "c3633cf1f03578ac0a097a2f89c4b7fefd6ced24828586f950815e8f6162e068";

pub fn by_key(key: &str) -> Option<&'static NetworkProfile> {
    NETWORKS.iter().find(|p| p.key == key)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn four_isolated_network_profiles() {
        let mut ports = std::collections::HashSet::new();
        for p in &NETWORKS {
            let rpc = p.rpc.parse::<std::net::SocketAddr>().unwrap();
            assert!(rpc.ip().is_loopback());
            for port in [p.p2p, rpc.port(), rpc.port() + 1000, rpc.port() + 2000] {
                assert!(ports.insert(port));
            }
            assert_eq!(by_key(p.key).unwrap().id, p.id);
        }
        assert!(by_key("testnet").is_none());
        assert!(by_key("testnet14").unwrap().experimental);
    }
}
