//! KGW private RPC admission policy. It does not bind any socket.
//! A remote native gRPC listener must supply the leaf certificate SHA-256
//! ONLY after mandatory mutual TLS verification and use actual socket metadata.
//! Neither an IP address nor a caller-supplied header is authentication.
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use crate::kgw_scoped_rpc_method_policy::ScopedRpcAccess;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ScopeError {
    InvalidLocalListener,
    InvalidPrivateListener,
    InvalidPeerCount,
    InvalidPeer,
    DuplicatePeer,
    DuplicateCertificate,
    InvalidMiningGrant,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PeerGrant {
    pub ip: Ipv4Addr,
    pub certificate_sha256: [u8; 32],
}

#[derive(Clone, Debug)]
pub(crate) struct ScopedRpcAdmission {
    private_listener: SocketAddrV4,
    peers: Vec<PeerGrant>,
    mining_peers: Vec<PeerGrant>,
}

fn tailnet_ipv4(ip: Ipv4Addr) -> bool {
    let [a,b,_,_] = ip.octets();
    a == 100 && (64..=127).contains(&b)
}

impl ScopedRpcAdmission {
    pub(crate) fn new(
        local_listener: SocketAddr,
        private_listener: SocketAddrV4,
        peers: Vec<PeerGrant>,
    ) -> Result<Self, ScopeError> {
        if !local_listener.ip().is_loopback() || local_listener.port() < 1024 {
            return Err(ScopeError::InvalidLocalListener);
        }
        if !tailnet_ipv4(*private_listener.ip()) || private_listener.port() < 1024 {
            return Err(ScopeError::InvalidPrivateListener);
        }
        if peers.is_empty() || peers.len() > 16 {
            return Err(ScopeError::InvalidPeerCount);
        }
        for (i, p) in peers.iter().enumerate() {
            if !tailnet_ipv4(p.ip) || p.ip == *private_listener.ip()
                || p.certificate_sha256 == [0; 32] {
                return Err(ScopeError::InvalidPeer);
            }
            if peers[..i].iter().any(|q| q.ip == p.ip) {
                return Err(ScopeError::DuplicatePeer);
            }
            if peers[..i].iter().any(|q| q.certificate_sha256 == p.certificate_sha256) {
                return Err(ScopeError::DuplicateCertificate);
            }
        }
        Ok(Self {private_listener, peers, mining_peers: Vec::new()})
    }

    /// Native explicit authorization, never derived from a request header.
    pub(crate) fn authorize_testnet10_mining(&mut self, mining_peers:Vec<PeerGrant>)->Result<(),ScopeError>{
        if mining_peers.is_empty()||!self.mining_peers.is_empty()
            || mining_peers.len()>self.peers.len(){return Err(ScopeError::InvalidMiningGrant);}
        for (i,peer) in mining_peers.iter().enumerate(){
            if !self.peers.contains(peer)||mining_peers[..i].contains(peer){
                return Err(ScopeError::InvalidMiningGrant);
            }
        }
        self.mining_peers=mining_peers;Ok(())
    }
    pub(crate) fn has_mining_grants(&self)->bool{!self.mining_peers.is_empty()}
    pub(crate) fn access_for_mtls_peer(
        &self,local:Option<SocketAddr>,remote:Option<SocketAddr>,fingerprint:Option<[u8;32]>
    )->Option<ScopedRpcAccess>{
        let (Some(local),Some(SocketAddr::V4(remote)),Some(fingerprint))=(local,remote,fingerprint)else{return None;};
        if local!=SocketAddr::V4(self.private_listener){return None;}
        let peer=PeerGrant{ip:*remote.ip(),certificate_sha256:fingerprint};
        if !self.peers.contains(&peer){return None;}
        Some(if self.mining_peers.contains(&peer){ScopedRpcAccess::Testnet10Mining}else{ScopedRpcAccess::Observer})
    }

    pub(crate) fn private_listener(&self) -> SocketAddrV4 {
        self.private_listener
    }

    pub(crate) fn allows_socket(&self, local: Option<SocketAddr>, remote: Option<SocketAddr>) -> bool {
        let (Some(local), Some(SocketAddr::V4(remote))) = (local, remote) else { return false; };
        local == SocketAddr::V4(self.private_listener)
            && self.peers.iter().any(|p| p.ip == *remote.ip())
    }
    /// Fail closed unless socket destination, socket source and the
    /// TLS-verified client leaf certificate fingerprint all match.
    #[cfg(test)]
    pub(crate) fn authorize_mtls_peer(
        &self,
        local: Option<SocketAddr>,
        remote: Option<SocketAddr>,
        tls_verified_leaf_sha256: Option<[u8; 32]>,
    ) -> bool {
        self.access_for_mtls_peer(local,remote,tls_verified_leaf_sha256).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn grant(ip: &str, n: u8) -> PeerGrant {
        PeerGrant {ip: ip.parse().unwrap(),certificate_sha256:[n;32]}
    }
    fn local() -> SocketAddr {"127.0.0.1:16110".parse().unwrap()}
    fn bind() -> SocketAddrV4 {"100.64.1.1:36110".parse().unwrap()}
    fn policy() -> ScopedRpcAdmission {
        ScopedRpcAdmission::new(local(),bind(),vec![grant("100.64.1.2",1),grant("100.64.1.3",2)]).unwrap()
    }
    #[test] fn default_grants_are_observers(){
        let p=policy();assert!(!p.has_mining_grants());
        assert_eq!(p.access_for_mtls_peer(Some(bind().into()),Some("100.64.1.2:40000".parse().unwrap()),Some([1;32])),Some(ScopedRpcAccess::Observer));
    }
    #[test] fn mining_grant_is_bound_to_exact_ip_and_leaf(){
        let mut p=policy();p.authorize_testnet10_mining(vec![grant("100.64.1.2",1)]).unwrap();assert!(p.has_mining_grants());
        assert_eq!(p.access_for_mtls_peer(Some(bind().into()),Some("100.64.1.2:40000".parse().unwrap()),Some([1;32])),Some(ScopedRpcAccess::Testnet10Mining));
        assert_eq!(p.access_for_mtls_peer(Some(bind().into()),Some("100.64.1.3:40000".parse().unwrap()),Some([2;32])),Some(ScopedRpcAccess::Observer));
        assert_eq!(p.access_for_mtls_peer(Some(bind().into()),Some("100.64.1.3:40000".parse().unwrap()),Some([1;32])),None);
    }
    #[test] fn mining_grants_must_be_explicit_unique_admitted_peers(){
        let mut p=policy();
        for grants in [vec![],vec![grant("100.64.1.4",4)],vec![grant("100.64.1.2",1),grant("100.64.1.2",1)],vec![grant("100.64.1.2",2)]]{
            assert_eq!(p.authorize_testnet10_mining(grants),Err(ScopeError::InvalidMiningGrant));
            assert!(!p.has_mining_grants());
        }
        p.authorize_testnet10_mining(vec![grant("100.64.1.2",1)]).unwrap();
        assert!(p.authorize_testnet10_mining(vec![grant("100.64.1.3",2)]).is_err());
    }
    #[test] fn socket_prefilter_never_substitutes_for_certificate_admission() {
        let p=policy();
        let approved:SocketAddr="100.64.1.2:40000".parse().unwrap();
        let foreign:SocketAddr="100.64.1.4:40000".parse().unwrap();
        assert!(p.allows_socket(Some(bind().into()),Some(approved)));
        assert!(!p.allows_socket(Some(bind().into()),Some(foreign)));
        assert!(!p.allows_socket(Some(local()),Some(approved)));
        assert!(!p.allows_socket(None,Some(approved)));
        assert!(!p.allows_socket(Some(bind().into()),None));
        assert_eq!(p.access_for_mtls_peer(Some(bind().into()),Some(approved),None),None);
        assert_eq!(p.access_for_mtls_peer(Some(bind().into()),Some(approved),Some([2;32])),None);
        assert_eq!(p.access_for_mtls_peer(Some(bind().into()),Some(approved),Some([1;32])),Some(ScopedRpcAccess::Observer));
    }
    #[test] fn exact_mtls_peer() {
        let p=policy(); assert_eq!(p.private_listener(),bind());
        assert!(p.authorize_mtls_peer(Some(bind().into()),Some("100.64.1.2:40000".parse().unwrap()),Some([1;32])));
    }
    #[test] fn missing_certificate_denied() {
        assert!(!policy().authorize_mtls_peer(Some(bind().into()),Some("100.64.1.2:40000".parse().unwrap()),None));
    }
    #[test] fn mismatched_certificate_denied() {
        assert!(!policy().authorize_mtls_peer(Some(bind().into()),Some("100.64.1.2:40000".parse().unwrap()),Some([2;32])));
    }
    #[test] fn unapproved_source_denied() {
        assert!(!policy().authorize_mtls_peer(Some(bind().into()),Some("100.64.1.4:40000".parse().unwrap()),Some([1;32])));
    }
    #[test] fn wrong_destination_denied() {
        assert!(!policy().authorize_mtls_peer(Some(local()),Some("100.64.1.2:40000".parse().unwrap()),Some([1;32])));
    }
    #[test] fn missing_socket_metadata_denied() {
        assert!(!policy().authorize_mtls_peer(None,Some("100.64.1.2:40000".parse().unwrap()),Some([1;32])));
        assert!(!policy().authorize_mtls_peer(Some(bind().into()),None,Some([1;32])));
    }
    #[test] fn no_public_or_wildcard_or_lan_bind() {
        for x in ["0.0.0.0:36110","8.8.8.8:36110","192.168.1.1:36110","100.63.1.1:36110","100.128.1.1:36110","100.64.1.1:22"] {
            assert_eq!(ScopedRpcAdmission::new(local(),x.parse().unwrap(),vec![grant("100.64.1.2",1)]).unwrap_err(),ScopeError::InvalidPrivateListener);
        }
    }
    #[test] fn primary_must_stay_loopback() {
        assert_eq!(ScopedRpcAdmission::new("0.0.0.0:16110".parse().unwrap(),bind(),vec![grant("100.64.1.2",1)]).unwrap_err(),ScopeError::InvalidLocalListener);
    }
    #[test] fn empty_or_excessive_grants_denied() {
        assert_eq!(ScopedRpcAdmission::new(local(),bind(),vec![]).unwrap_err(),ScopeError::InvalidPeerCount);
        let many=(2..=18).map(|i| grant(&format!("100.64.1.{i}"),i)).collect();
        assert_eq!(ScopedRpcAdmission::new(local(),bind(),many).unwrap_err(),ScopeError::InvalidPeerCount);
    }
    #[test] fn invalid_grants_denied() {
        for p in [grant("192.168.1.2",1),grant("100.64.1.1",1),grant("100.64.1.2",0)] {
            assert_eq!(ScopedRpcAdmission::new(local(),bind(),vec![p]).unwrap_err(),ScopeError::InvalidPeer);
        }
    }
    #[test] fn duplicate_ip_or_certificate_denied() {
        assert_eq!(ScopedRpcAdmission::new(local(),bind(),vec![grant("100.64.1.2",1),grant("100.64.1.2",2)]).unwrap_err(),ScopeError::DuplicatePeer);
        assert_eq!(ScopedRpcAdmission::new(local(),bind(),vec![grant("100.64.1.2",1),grant("100.64.1.3",1)]).unwrap_err(),ScopeError::DuplicateCertificate);
    }
    #[test] fn ipv6_and_plain_loopback_remote_denied() {
        for remote in ["[::1]:40000","127.0.0.1:40000"] {
            assert!(!policy().authorize_mtls_peer(Some(bind().into()),Some(remote.parse().unwrap()),Some([1;32])));
        }
    }
}