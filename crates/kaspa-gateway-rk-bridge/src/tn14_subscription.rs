//! TN14 is subscription-only until independent mining qualification.
//! No template source, share handler or authorization state is provided to this listener.
use kaspa_stratum_bridge_mainline::{
    JsonRpcResponse, StratumListener, StratumListenerConfig, default_handlers,
    stratum_listener::EventHandler,
};
use std::sync::Arc;
use tokio::sync::watch;

pub(super) async fn listen(
    port: String,
    shutdown: watch::Receiver<bool>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let endpoint = super::loopback_rpc_socket_v1(&port)?;
    if endpoint.port() < 1024 {
        return Err("TN14 requires an unprivileged local listener".into());
    }
    let mut handlers = default_handlers();
    handlers.retain(|method, _| method == "mining.subscribe");
    let deny: EventHandler = Arc::new(|ctx, event| {
        Box::pin(async move {
            let response = JsonRpcResponse::error(
                event.id, 24, "TN14 mining disabled: subscription only", None,
            );
            ctx.reply(response).await.map_err(|_| "Stratum session ended".into())
        })
    });
    for method in ["mining.authorize", "mining.submit", "mining.extranonce.subscribe"] {
        handlers.insert(method.into(), Arc::clone(&deny));
    }
    StratumListener::new(StratumListenerConfig {
        port: endpoint.to_string(),
        handler_map: Arc::new(handlers),
        on_connect: Arc::new(|_| {}),
        on_disconnect: Arc::new(|_| {}),
    })
    .listen_with_shutdown(shutdown)
    .await
}
