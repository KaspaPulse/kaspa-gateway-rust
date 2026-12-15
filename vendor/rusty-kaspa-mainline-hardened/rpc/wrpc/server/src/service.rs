use crate::{connection::*, router::*, server::*};
use async_trait::async_trait;
use kaspa_core::{
    info,
    task::service::{AsyncService, AsyncServiceError, AsyncServiceFuture},
    trace,
};
use kaspa_rpc_core::api::ops::RpcApiOps;
use kaspa_rpc_service::service::RpcCoreService;
use kaspa_utils::triggers::SingleTrigger;
use std::sync::Arc;
use tokio::sync::oneshot::{Sender as OneshotSender, channel as oneshot_channel};
use workflow_rpc::server::prelude::*;
pub use workflow_rpc::server::{Encoding as WrpcEncoding, WebSocketConfig, WebSocketCounters};

static MAX_WRPC_MESSAGE_SIZE: usize = 1024 * 1024 * 128; // 128MB

/// Options for configuring the wRPC server
pub struct Options {
    pub listen_address: String,
    pub grpc_proxy_address: Option<String>,
    pub verbose: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { listen_address: "127.0.0.1:17110".to_owned(), verbose: false, grpc_proxy_address: None }
    }
}

/// ### KaspaRpcHandler
///
/// [`KaspaRpcHandler`] is a handler struct that implements the [`RpcHandler`] trait
/// allowing it to receive [`connect()`](RpcHandler::connect),
/// [`disconnect()`](RpcHandler::disconnect) and [`handshake()`](RpcHandler::handshake)
/// calls invoked by the [`RpcServer`].
///
/// [`RpcHandler::handshake`] is called by the [`RpcServer`] supplying the [`Messenger`]
/// and expecting user to return a `ServerContext` struct (or an `Arc` of) where
/// this struct will be supplied to each RPC method call.  Each RPC method call receives
/// 3 arguments - `ServerContext`, `ConnectionContext` and `Request`. Upon completion
/// the method should return a `Result`.
///
/// RPC method handling is implemented in the [`Router`].
///
pub struct KaspaRpcHandler {
    pub server: Server,
    pub options: Arc<Options>,
}

impl KaspaRpcHandler {
    pub fn new(
        tasks: usize,
        encoding: WrpcEncoding,
        core_service: Option<Arc<RpcCoreService>>,
        options: Arc<Options>,
    ) -> KaspaRpcHandler {
        KaspaRpcHandler { server: Server::new(tasks, encoding, core_service, options.clone()), options }
    }
}

#[async_trait]
impl RpcHandler for KaspaRpcHandler {
    type Context = Connection;

    async fn handshake(
        self: Arc<Self>,
        peer: &SocketAddr,
        _sender: &mut WebSocketSender,
        _receiver: &mut WebSocketReceiver,
        messenger: Arc<Messenger>,
    ) -> WebSocketResult<Connection> {
        // TODO - discuss and implement handshake
        // handshake::greeting(
        //     std::time::Duration::from_millis(3000),
        //     sender,
        //     receiver,
        //     Box::pin(|msg| if msg != "kaspa" { Err(WebSocketError::NegotiationFailure) } else { Ok(()) }),
        // )
        // .await

        let connection = self.server.connect(peer, messenger).await.map_err(|err| err.to_string())?;
        Ok(connection)
    }

    /// Disconnect the websocket. Receives `Connection` (a.k.a `Self::Context`)
    /// before dropping it. This is the last chance to cleanup and resources owned by
    /// this connection. Delegate to Server.
    async fn disconnect(self: Arc<Self>, ctx: Self::Context, _result: WebSocketResult<()>) {
        self.server.disconnect(ctx).await;
    }
}

///
///  wRPC Server - A wrapper around and an initializer of the RpcServer
///
pub struct WrpcService {
    // TODO: see if tha Adapter/ConnectionHandler design of P2P and gRPC can be applied here too
    options: Arc<Options>,
    server: RpcServer,
    rpc_handler: Arc<KaspaRpcHandler>,
    shutdown: SingleTrigger,
}

impl WrpcService {
    /// Create and initialize RpcServer
    pub fn new(
        tasks: usize,
        core_service: Option<Arc<RpcCoreService>>,
        encoding: &Encoding,
        counters: Arc<WebSocketCounters>,
        options: Options,
    ) -> Self {
        let options = Arc::new(options);
        // Create handle to manage connections
        let rpc_handler = Arc::new(KaspaRpcHandler::new(tasks, *encoding, core_service, options.clone()));

        // Create router (initializes Interface registering RPC method and notification handlers)
        let router = Arc::new(Router::new(rpc_handler.server.clone()));
        // Create a server
        let server = RpcServer::new_with_encoding::<Server, Connection, RpcApiOps, Id64>(
            *encoding,
            rpc_handler.clone(),
            router.interface.clone(),
            Some(counters),
            false,
        );

        WrpcService { options, server, rpc_handler, shutdown: SingleTrigger::default() }
    }

    /// Start listening on the configured address. Preserve the public
    /// termination-sender interface for callers outside the core service.
    pub fn serve(self: Arc<Self>) -> OneshotSender<()> {
        self.serve_supervised().0
    }

    /// Own the listener task and its stop acknowledgement. If binding fails,
    /// return the real error instead of waiting for an acknowledgement that
    /// will never be sent.
    fn serve_supervised(self: Arc<Self>) -> (OneshotSender<()>, tokio::task::JoinHandle<std::result::Result<(), String>>) {
        let (termination_sender, termination_receiver) = oneshot_channel::<()>();
        let listen_address = self.options.listen_address.clone();
        self.rpc_handler.server.start();
        let service = self.clone();
        info!("WRPC Server starting on: {}", listen_address);
        let mut listener_task = tokio::spawn(async move {
            let config = WebSocketConfig { max_message_size: Some(MAX_WRPC_MESSAGE_SIZE), ..Default::default() };
            let listener = self.server.bind(&listen_address).await
                .map_err(|err| format!("WRPC Server bind error on {listen_address}: {err:?}"))?;
            self.server.listen(listener, Some(config)).await
                .map_err(|err| format!("WRPC Server {listen_address} stopped with error: {err:?}"))?;
            info!("WRPC Server stopped on: {}", listen_address);
            Ok::<(), String>(())
        });
        let completion = tokio::spawn(async move {
            tokio::select! {
                biased;
                _ = termination_receiver => {
                    let signal = service.server.stop().map_err(|err| format!("wRPC unable to signal shutdown: {err}"));
                    listener_task.await.map_err(|err| format!("wRPC listener task: {err}"))??;
                    signal?;
                    service.server.join().await.map_err(|err| format!("wRPC shutdown acknowledgement: {err}"))?;
                    Ok(())
                }
                result = &mut listener_task => {
                    result.map_err(|err| format!("wRPC listener task: {err}"))??;
                    Err("wRPC listener exited before its termination request".to_string())
                }
            }
        });
        (termination_sender, completion)
    }
}

const WRPC_SERVER: &str = "wrpc-service";

impl AsyncService for WrpcService {
    fn ident(self: Arc<Self>) -> &'static str {
        WRPC_SERVER
    }

    fn start(self: Arc<Self>) -> AsyncServiceFuture {
        trace!("{} starting", WRPC_SERVER);

        // Prepare a shutdown signal receiver
        let shutdown_signal = self.shutdown.listener.clone();

        // Run the server
        trace!("{} running the wRPC server", WRPC_SERVER);
        let (terminate_server, mut completion) = self.clone().serve_supervised();

        Box::pin(async move {
            tokio::select! {
                _ = shutdown_signal => {},
                result = &mut completion => {
                    return match result {
                        Ok(Err(err)) => Err(AsyncServiceError::Service(err)),
                        Err(err) => Err(AsyncServiceError::Service(format!("wRPC supervisor: {err}"))),
                        Ok(Ok(())) => Err(AsyncServiceError::Service("wRPC transport stopped before shutdown".to_string())),
                    };
                }
            }
            // Close RPC ingress now, independently of the upstream drain.
            // Keep consensus and UTXO notification drainage intact.
            drop(terminate_server);
            let (transport, notifications) = tokio::join!(completion, self.rpc_handler.server.join());
            transport.map_err(|err| AsyncServiceError::Service(format!("wRPC supervisor: {err}")))?
                .map_err(AsyncServiceError::Service)?;
            notifications.map_err(|err| AsyncServiceError::Service(format!("Notification system error: {err}")))?;
            Ok(())
        })
    }

    fn signal_exit(self: Arc<Self>) {
        trace!("sending an exit signal to {}", WRPC_SERVER);
        self.shutdown.trigger.trigger();
    }

    fn stop(self: Arc<Self>) -> AsyncServiceFuture {
        Box::pin(async move {
            trace!("{} stopped", WRPC_SERVER);
            Ok(())
        })
    }
}

#[cfg(test)]
mod shutdown_order_tests {
    use super::*;
    use std::time::Duration;
    fn fixture() -> (Arc<WrpcService>, String) {
        let reservation=std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=reservation.local_addr().unwrap().to_string();
        drop(reservation);
        (Arc::new(WrpcService::new(1,None,&Encoding::SerdeJson,Arc::new(WebSocketCounters::default()),
            Options{listen_address:addr.clone(),grpc_proxy_address:Some("127.0.0.1:1".into()),verbose:false})),addr)
    }
    #[tokio::test]
    async fn actual_wrpc_listener_stops_and_joins(){
        let(service,addr)=fixture();
        let task=tokio::spawn(service.clone().start());
        tokio::time::timeout(Duration::from_secs(5),async{
            loop{
                if let Ok(stream)=tokio::net::TcpStream::connect(&addr).await{drop(stream);break;}
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.expect("listener ready");
        service.clone().signal_exit();
        tokio::time::timeout(Duration::from_secs(5),task).await.expect("shutdown joined")
            .expect("service task").expect("transport and notifier shutdown");
        assert!(tokio::net::TcpStream::connect(&addr).await.is_err());
    }
    #[tokio::test]
    async fn immediate_shutdown_before_listener_ready_joins(){
        let(service,addr)=fixture();let future=service.clone().start();
        service.clone().signal_exit();
        tokio::time::timeout(Duration::from_secs(5),future).await.expect("shutdown joined").expect("service stopped");
        assert!(tokio::net::TcpStream::connect(&addr).await.is_err());
    }
    #[tokio::test]
    async fn bind_failure_does_not_wait_for_missing_ack(){
        let occupied=std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr=occupied.local_addr().unwrap().to_string();
        let service=Arc::new(WrpcService::new(1,None,&Encoding::SerdeJson,Arc::new(WebSocketCounters::default()),
            Options{listen_address:addr,grpc_proxy_address:Some("127.0.0.1:1".into()),verbose:false}));
        let result=tokio::time::timeout(Duration::from_secs(5),service.start()).await.expect("bind error propagated");
        assert!(result.is_err());
    }
}
