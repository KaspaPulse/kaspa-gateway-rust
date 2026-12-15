//! Explicit native mTLS client credentials. No plaintext fallback and no key logging.
use std::{fmt, net::SocketAddrV4};
use tonic::transport::{Certificate, ClientTlsConfig, Endpoint, Identity};

const MAX_PEM_BYTES: usize = 128 * 1024;

#[derive(Clone)]
pub struct ScopedRpcClientTls {
    endpoint: SocketAddrV4,
    tls: ClientTlsConfig,
}
impl fmt::Debug for ScopedRpcClientTls {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScopedRpcClientTls").field("endpoint", &self.endpoint).finish_non_exhaustive()
    }
}
impl ScopedRpcClientTls {
    pub fn new(
        endpoint: SocketAddrV4,
        server_dns_name: String,
        server_ca_pem: Vec<u8>,
        client_chain_pem: Vec<u8>,
        client_key_pem: Vec<u8>,
    ) -> Result<Self, String> {
        let [a,b,_,_] = endpoint.ip().octets();
        if a != 100 || !(64..=127).contains(&b) || endpoint.port() < 1024 {
            return Err("scoped RPC requires an exact private tailnet endpoint".into());
        }
        if server_dns_name.len() > 253 || server_dns_name.trim() != server_dns_name ||
            !matches!(rustls::pki_types::ServerName::try_from(server_dns_name.clone()),
                Ok(rustls::pki_types::ServerName::DnsName(_))) {
            return Err("invalid scoped RPC server certificate name".into());
        }
        for b in [&server_ca_pem,&client_chain_pem,&client_key_pem] {
            if b.is_empty() || b.len() > MAX_PEM_BYTES {
                return Err("invalid scoped RPC client credential size".into());
            }
        }
        let tls=ClientTlsConfig::new()
            .domain_name(server_dns_name)
            .ca_certificate(Certificate::from_pem(server_ca_pem))
            .identity(Identity::from_pem(client_chain_pem,client_key_pem));
        Ok(Self{endpoint,tls})
    }
    pub fn url(&self) -> String {format!("https://{}",self.endpoint)}
    pub(crate) fn apply(&self, url:&str, endpoint:Endpoint) -> Result<Endpoint,String> {
        let authority = self.endpoint.to_string();
        if url != self.url() || endpoint.uri().scheme_str() != Some("https") ||
            endpoint.uri().authority().map(|a|a.as_str()) != Some(authority.as_str()) ||
            !matches!(endpoint.uri().path(), "" | "/") || endpoint.uri().query().is_some() {
            return Err("scoped RPC endpoint mismatch".into());
        }
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let _=rustls::crypto::ring::default_provider().install_default();
        }
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            return Err("scoped RPC TLS provider unavailable".into());
        }
        endpoint.tls_config(self.tls.clone()).map_err(|_|"scoped RPC TLS configuration refused".into())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn make(endpoint:&str,name:&str)->Result<ScopedRpcClientTls,String>{
        ScopedRpcClientTls::new(endpoint.parse().unwrap(),name.into(),
            b"qa-ca".to_vec(),b"qa-client".to_vec(),b"qa-key".to_vec())
    }
    #[test] fn exact_private_https_endpoint(){
        let c=make("100.64.1.1:36110","kgw-test.local").unwrap();
        assert_eq!(c.url(),"https://100.64.1.1:36110");
        assert!(!format!("{c:?}").contains("qa-key"));
    }
    #[test] fn public_and_wildcard_and_privileged_endpoints_denied(){
        for a in ["0.0.0.0:36110","8.8.8.8:36110","192.168.1.1:36110","100.64.1.1:22"] {
            assert!(make(a,"kgw-test.local").is_err());
        }
    }
    #[test] fn certificate_name_required(){
        for n in [""," bad ","https://example.com","100.64.1.1"]{
            assert!(make("100.64.1.1:36110",n).is_err());
        }
    }
    #[test] fn no_endpoint_substitution_or_plaintext(){
        let c=make("100.64.1.1:36110","kgw-test.local").unwrap();
        let ep=Endpoint::from_static("http://127.0.0.1:16110");
        assert!(c.apply("grpc://127.0.0.1:16110",ep.clone()).is_err());
        assert!(c.apply(&c.url(),ep).is_err());
    }
}