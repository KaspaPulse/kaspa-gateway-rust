//! Optional native scoped gRPC transport, never enabled by default.
//! Credentials are supplied explicitly by a trusted caller and never logged.
use crate::kgw_scoped_rpc_policy::{PeerGrant, ScopedRpcAdmission};
use crate::kgw_scoped_rpc_lifecycle::{ScopedRpcListenerFailure, ScopedRpcObservation};
use crate::kgw_scoped_rpc_method_policy::{ScopedRpcAccess,mining_network_allowed};
use sha2::{Digest, Sha256};
use std::{fmt, io, net::{SocketAddr, SocketAddrV4}, pin::Pin, sync::Arc, task::{Context, Poll}, time::Duration};
use tokio::{io::{AsyncRead, AsyncWrite, ReadBuf}, net::{TcpListener, TcpStream}, sync::{OwnedSemaphorePermit, Semaphore, oneshot}, task::JoinHandle};
use tonic::{Request, transport::{Certificate, Identity, ServerTlsConfig, Server, server::{Connected, TcpConnectInfo}}};

const MAX_TRANSPORT_CONNECTIONS: usize = 16;
const MAX_PEM_BYTES: usize = 128 * 1024;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct ScopedRpcServerConfig {
    primary: SocketAddr,
    pub(crate) admission: Arc<ScopedRpcAdmission>,
    tls: ServerTlsConfig,
    observation: ScopedRpcObservation,
}
impl fmt::Debug for ScopedRpcServerConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScopedRpcServerConfig")
            .field("primary", &self.primary)
            .field("private_listener", &self.admission.private_listener())
            .finish_non_exhaustive()
    }
}
impl ScopedRpcServerConfig {
    pub fn new(
        primary: SocketAddr,
        private_listener: SocketAddrV4,
        grants: Vec<PeerGrant>,
        server_chain_pem: Vec<u8>,
        server_key_pem: Vec<u8>,
        client_ca_pem: Vec<u8>,
    ) -> Result<Self, String> {
        let admission = ScopedRpcAdmission::new(primary, private_listener, grants)
            .map_err(|e| format!("invalid scoped RPC policy: {e:?}"))?;
        for b in [&server_chain_pem, &server_key_pem, &client_ca_pem] {
            if b.is_empty() || b.len() > MAX_PEM_BYTES {
                return Err("invalid scoped RPC credential size".into());
            }
        }
        let tls = ServerTlsConfig::new()
            .identity(Identity::from_pem(server_chain_pem, server_key_pem))
            .client_ca_root(Certificate::from_pem(client_ca_pem))
            .client_auth_optional(false)
            .timeout(HANDSHAKE_TIMEOUT);
        Ok(Self {primary, admission: Arc::new(admission), tls,
            observation: ScopedRpcObservation::new(primary, private_listener)})
    }

    /// Explicit native mining grants are separate from default observer grants.
    /// This constructor alone does not start mining or bind a listener.
    pub fn new_testnet10_mining(
        primary:SocketAddr, private_listener:SocketAddrV4,
        observer_grants:Vec<PeerGrant>, mining_grants:Vec<PeerGrant>,
        server_chain_pem:Vec<u8>,server_key_pem:Vec<u8>,client_ca_pem:Vec<u8>,
    )->Result<Self,String>{
        let mut all=observer_grants;
        all.extend(mining_grants.iter().copied());
        let mut config=Self::new(primary,private_listener,all,server_chain_pem,server_key_pem,client_ca_pem)?;
        Arc::get_mut(&mut config.admission).ok_or("scoped admission not exclusive")?
            .authorize_testnet10_mining(mining_grants)
            .map_err(|_|"invalid explicit Testnet10 mining grant")?;
        Ok(config)
    }

    /// The observation contains public endpoints and lifecycle only; no TLS material.
    pub fn observation(&self) -> ScopedRpcObservation { self.observation.clone() }

    pub fn has_testnet10_mining_grants(&self) -> bool { self.admission.has_mining_grants() }

    pub(crate) fn network_allowed(&self,network:&str,unsafe_rpc:bool,unsynced_mining:bool)->bool{
        !self.admission.has_mining_grants()||mining_network_allowed(network,unsafe_rpc,unsynced_mining)
    }

    pub(crate) fn primary_matches(&self, actual: SocketAddr) -> bool {
        self.primary == actual && actual.ip().is_loopback()
    }

    pub(crate) fn tls_builder(&self) -> Result<Server, String> {
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let _ = rustls::crypto::ring::default_provider().install_default();
        }
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            return Err("scoped RPC TLS provider unavailable".into());
        }
        Server::builder().tls_config(self.tls.clone())
            .map(|server| server.max_concurrent_streams(Some(4)).concurrency_limit_per_connection(4))
            .map_err(|_| "scoped RPC TLS credentials rejected".into())
    }

    pub(crate) fn incoming(&self) -> Result<impl futures::Stream<Item = io::Result<ScopedTcpStream>> + Send + 'static, String> {
        let listener = std::net::TcpListener::bind(self.admission.private_listener())
            .map_err(|_| "scoped RPC exact private bind failed".to_string())?;
        listener.set_nonblocking(true).map_err(|_| "scoped RPC listener setup failed".to_string())?;
        let listener = TcpListener::from_std(listener).map_err(|_| "scoped RPC runtime listener setup failed".to_string())?;
        let admission = self.admission.clone();
        let limit = Arc::new(Semaphore::new(MAX_TRANSPORT_CONNECTIONS));
        Ok(async_stream::try_stream! {
            loop {
                let (stream, remote) = listener.accept().await?;
                if !admission.allows_socket(stream.local_addr().ok(), Some(remote)) {
                    drop(stream);
                    tokio::task::yield_now().await;
                    continue;
                }
                let Ok(permit) = limit.clone().try_acquire_owned() else {
                    drop(stream);
                    tokio::task::yield_now().await;
                    continue;
                };
                let _ = stream.set_nodelay(true);
                yield ScopedTcpStream {inner: stream, _permit: permit};
            }
        })
    }
}

/// Only used on the mandatory-mTLS server clone. Never trusts a header.
pub(crate) fn scoped_request_access<T>(admission:&ScopedRpcAdmission,request:&Request<T>)->Option<ScopedRpcAccess>{
    let fingerprint=request.peer_certs().and_then(|certs|{
        certs.first().map(|leaf| <[u8;32]>::from(Sha256::digest(leaf.as_ref())))
    });
    admission.access_for_mtls_peer(request.local_addr(),request.remote_addr(),fingerprint)
}
#[cfg(test)]
pub(crate) fn authorize_request<T>(admission:&ScopedRpcAdmission,request:&Request<T>)->bool{
    scoped_request_access(admission,request).is_some()
}

/// A TCP permit follows the accepted stream through TLS and HTTP/2.
pub(crate) struct ScopedTcpStream {
    inner: TcpStream,
    _permit: OwnedSemaphorePermit,
}
impl Connected for ScopedTcpStream {
    type ConnectInfo = TcpConnectInfo;
    fn connect_info(&self) -> Self::ConnectInfo { self.inner.connect_info() }
}
impl AsyncRead for ScopedTcpStream {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_read(cx, buf)
    }
}
impl AsyncWrite for ScopedTcpStream {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

pub struct ScopedRpcListener {
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<Result<(), String>>>,
    observation: ScopedRpcObservation,
}
impl ScopedRpcListener {
    pub(crate) fn new(stop: oneshot::Sender<()>, task: JoinHandle<Result<(), String>>, observation: ScopedRpcObservation) -> Self {
        Self {stop: Some(stop), task: Some(task), observation}
    }
    pub fn request_stop(&mut self) {
        self.observation.stopping();
        if let Some(stop) = self.stop.take() {let _ = stop.send(());}
    }
    /// Call after stopping the adaptor's active RPC sessions.
    pub async fn stop_and_join(mut self) -> Result<(), String> {
        self.request_stop();
        let task = self.task.as_mut().ok_or_else(|| "scoped RPC join owner missing".to_string())?;
        match tokio::time::timeout(Duration::from_secs(5), &mut *task).await {
            Ok(Ok(result)) => {
                self.task.take();
                match result {
                    Ok(()) => self.observation.stopped_after_join(),
                    Err(error) => {
                        self.observation.failed(ScopedRpcListenerFailure::TaskExited);
                        Err(error)
                    }
                }
            }
            Ok(Err(_)) => {
                self.task.take();
                self.observation.failed(ScopedRpcListenerFailure::TaskJoinFailed);
                Err("scoped RPC listener task failed".into())
            }
            Err(_) => {
                self.observation.failed(ScopedRpcListenerFailure::ShutdownDeadline);
                task.abort();
                let _ = (&mut *task).await;
                self.task.take();
                Err("scoped RPC graceful listener shutdown exceeded deadline".into())
            }
        }
    }
}
impl Drop for ScopedRpcListener {
    fn drop(&mut self) {
        if self.task.is_some() {
            // A dropped owner cannot claim a joined shutdown.
            self.observation.failed(ScopedRpcListenerFailure::OwnerDropped);
            self.request_stop();
            if let Some(task) = self.task.take() {task.abort();}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> ScopedRpcServerConfig {
        ScopedRpcServerConfig::new(
            "127.0.0.1:16110".parse().unwrap(), "100.64.1.1:36110".parse().unwrap(),
            vec![PeerGrant{ip:"100.64.1.2".parse().unwrap(),certificate_sha256:[1;32]}],
            b"invalid-test-chain".to_vec(), b"invalid-test-key".to_vec(), b"invalid-test-ca".to_vec(),
        ).unwrap()
    }
    #[test] fn invalid_tls_cannot_build_listener() {
        assert!(config().tls_builder().is_err());
    }
    #[test] fn exact_primary_required() {
        let c=config();
        assert!(c.primary_matches("127.0.0.1:16110".parse().unwrap()));
        assert!(!c.primary_matches("127.0.0.1:16210".parse().unwrap()));
        assert!(!c.primary_matches("0.0.0.0:16110".parse().unwrap()));
    }
    #[test] fn unverified_request_even_with_headers_denied() {
        let c=config();
        let mut req=Request::new(());
        req.metadata_mut().insert("x-client-fingerprint","fake".parse().unwrap());
        assert!(!authorize_request(&c.admission,&req));
    }
    #[test] fn debug_never_exposes_pem() {
        let s=format!("{:?}",config());
        assert!(!s.contains("invalid-test"));
    }
    #[tokio::test] async fn owner_drop_before_first_poll_never_claims_joined_stop() {
        let state=config().observation();
        state.starting().unwrap();
        state.bound().unwrap();
        let (tx,rx)=oneshot::channel();
        let guard=crate::kgw_scoped_rpc_lifecycle::ScopedRpcTaskGuard::new(state.clone());
        let task=tokio::spawn(async move {let _=rx.await;guard.complete(Ok(()))});
        let cancellation=task.abort_handle();
        drop(ScopedRpcListener::new(tx,task,state.clone()));
        assert_eq!(state.snapshot().phase,crate::ScopedRpcListenerPhase::Failed);
        assert_eq!(state.snapshot().failure,Some(ScopedRpcListenerFailure::OwnerDropped));
        tokio::time::timeout(Duration::from_secs(1),async {
            while !cancellation.is_finished() { tokio::task::yield_now().await; }
        }).await.unwrap();
        assert_eq!(state.snapshot().failure,Some(ScopedRpcListenerFailure::OwnerDropped));
    }
    #[tokio::test] async fn late_task_cancellation_is_observed_before_owner_join() {
        let state=config().observation();
        state.starting().unwrap();
        state.bound().unwrap();
        let (tx,rx)=oneshot::channel();
        let (started_tx,started_rx)=oneshot::channel();
        let guard=crate::kgw_scoped_rpc_lifecycle::ScopedRpcTaskGuard::new(state.clone());
        let task=tokio::spawn(async move {
            let _guard=guard;
            let _stop=rx;
            let _=started_tx.send(());
            std::future::pending::<Result<(),String>>().await
        });
        let cancellation=task.abort_handle();
        let listener=ScopedRpcListener::new(tx,task,state.clone());
        started_rx.await.unwrap();
        cancellation.abort();
        tokio::time::timeout(Duration::from_secs(1),async {
            while !cancellation.is_finished() { tokio::task::yield_now().await; }
        }).await.unwrap();
        assert_eq!(state.snapshot().phase,crate::ScopedRpcListenerPhase::Failed);
        assert_eq!(state.snapshot().failure,Some(ScopedRpcListenerFailure::TaskLost));
        assert!(listener.stop_and_join().await.is_err());
        assert_eq!(state.snapshot().failure,Some(ScopedRpcListenerFailure::TaskLost));
    }
    #[tokio::test] async fn join_completes_without_detached_task() {
        let state=config().observation();
        state.starting().unwrap();
        state.bound().unwrap();
        let (tx,rx)=oneshot::channel();
        let guard=crate::kgw_scoped_rpc_lifecycle::ScopedRpcTaskGuard::new(state.clone());
        let task=tokio::spawn(async move {let _=rx.await;guard.complete(Ok(()))});
        assert!(ScopedRpcListener::new(tx,task,state.clone()).stop_and_join().await.is_ok());
        assert_eq!(state.snapshot().phase,crate::ScopedRpcListenerPhase::Stopped);
    }
}