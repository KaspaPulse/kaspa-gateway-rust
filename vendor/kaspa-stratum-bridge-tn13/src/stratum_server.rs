use crate::{
    client_handler::ClientHandler,
    default_client::{default_handlers, handle_authorize, handle_subscribe},
    jsonrpc_event::JsonRpcEvent,
    kaspaapi::KaspaApi,
    share_handler::{KaspaApiTrait, ShareHandler},
    stratum_context::StratumContext,
    stratum_listener::{StratumListener, StratumListenerConfig},
};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tracing::{info, warn};

pub struct BridgeConfig {
    pub instance_id: String, // Instance identifier for logging (e.g., "Instance 1", "Instance 2")
    pub stratum_port: String,
    pub kaspad_address: String,
    pub prom_port: String,
    pub print_stats: bool,
    pub log_to_file: bool,
    pub health_check_port: String,
    pub block_wait_time: Duration,
    pub min_share_diff: u32,
    pub var_diff: bool,
    pub shares_per_min: u32,
    pub var_diff_stats: bool,
    pub extranonce_size: u8,
    pub pow2_clamp: bool,
    pub coinbase_tag_suffix: Option<String>,
}

/// Start block template listener with concrete KaspaApi
/// This should be called from main.rs where we have concrete type
pub async fn start_block_template_listener_with_api(
    kaspa_api: Arc<KaspaApi>,
    block_wait_time: Duration,
    client_handler: Arc<ClientHandler>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let client_handler_cb = Arc::clone(&client_handler);
    let kaspa_api_cb = Arc::clone(&kaspa_api);

    let block_cb = move || {
        let client_handler = Arc::clone(&client_handler_cb);
        let kaspa_api = Arc::clone(&kaspa_api_cb);
        tokio::spawn(async move {
            client_handler.new_block_available(kaspa_api).await;
        });
    };

    kaspa_api
        .start_block_template_listener(block_wait_time, block_cb)
        .await
        .map_err(|e| Box::new(std::io::Error::other(e.to_string())) as Box<dyn std::error::Error + Send + Sync>)
}

pub async fn listen_and_serve<T: KaspaApiTrait + Send + Sync + 'static>(
    config: BridgeConfig,
    kaspa_api: Arc<T>,
    // Optional: if concrete KaspaApi is provided, use notification-based listener
    concrete_kaspa_api: Option<Arc<KaspaApi>>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    listen_and_serve_impl(config, kaspa_api, concrete_kaspa_api, None).await
}

pub async fn listen_and_serve_with_shutdown<T: KaspaApiTrait + Send + Sync + 'static>(
    config: BridgeConfig,
    kaspa_api: Arc<T>,
    concrete_kaspa_api: Option<Arc<KaspaApi>>,
    shutdown_rx: watch::Receiver<bool>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    listen_and_serve_impl(config, kaspa_api, concrete_kaspa_api, Some(shutdown_rx)).await
}

async fn listen_and_serve_impl<T: KaspaApiTrait + Send + Sync + 'static>(
    config: BridgeConfig,
    kaspa_api: Arc<T>,
    concrete_kaspa_api: Option<Arc<KaspaApi>>,
    shutdown_rx: Option<watch::Receiver<bool>>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if shutdown_rx.as_ref().is_some_and(|rx| *rx.borrow() || rx.has_changed().is_err()) {
        return Ok(());
    }
    if config.block_wait_time.is_zero() {
        return Err("block_wait_time must be positive".into());
    }
    // Calculate min diff with pow2 clamp if needed
    let mut min_diff = config.min_share_diff as f64;
    if config.pow2_clamp && min_diff > 0.0 {
        min_diff = 2_f64.powi((min_diff.log2().floor()) as i32);
    }
    if min_diff == 0.0 {
        min_diff = 4.0;
    }

    // Extranonce size is now auto-detected per client based on miner type
    // We still need to pass a value to ClientHandler::new() for backward compatibility,
    // but it will be ignored as extranonce is assigned per-client in handle_subscribe
    // Default to 2 (for IceRiver/BzMiner/Goldshell) as that's the most common case
    let extranonce_size = if config.extranonce_size > 0 {
        config.extranonce_size.min(3) as i8
    } else {
        2 // Default to 2, will be auto-detected per client anyway
    };

    // Create share handler with instance identifier
    let instance_id = config.instance_id.clone();
    let share_handler = Arc::new(ShareHandler::new(instance_id.clone()));

    // Create client handler
    // Note: extranonce_size parameter is now only used for backward compatibility
    // Actual extranonce assignment happens per-client in handle_subscribe based on detected miner type
    let client_handler = Arc::new(ClientHandler::new(Arc::clone(&share_handler), min_diff, extranonce_size, instance_id.clone()));

    // Setup default handlers
    let mut handlers = default_handlers();

    // Override subscribe handler to enable automatic extranonce detection
    let subscribe_handler = {
        let client_handler = Arc::clone(&client_handler);
        Arc::new(move |ctx: Arc<StratumContext>, event: JsonRpcEvent| {
            let client_handler = Arc::clone(&client_handler);
            let ctx_clone = Arc::clone(&ctx);
            let event_clone = event.clone();
            Box::pin(async move {
                handle_subscribe(ctx_clone, event_clone, Some(client_handler))
                    .await
                    .map_err(|e| Box::new(std::io::Error::other(e.to_string())) as Box<dyn std::error::Error + Send + Sync>)
            })
                as std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Box<dyn std::error::Error + Send + Sync>>> + Send>>
        }) as crate::stratum_listener::EventHandler
    };
    handlers.insert("mining.subscribe".to_string(), subscribe_handler);

    // Override authorize handler to send immediate job (critical for IceRiver KS2L)
    let authorize_handler = {
        let client_handler = Arc::clone(&client_handler);
        let kaspa_api = Arc::clone(&kaspa_api);
        Arc::new(move |ctx: Arc<StratumContext>, event: JsonRpcEvent| {
            let client_handler = Arc::clone(&client_handler);
            let kaspa_api = Arc::clone(&kaspa_api);
            let ctx_clone = Arc::clone(&ctx);
            let event_clone = event.clone();
            Box::pin(async move {
                handle_authorize(ctx_clone, event_clone, Some(client_handler), Some(kaspa_api))
                    .await
                    .map_err(|e| Box::new(std::io::Error::other(e.to_string())) as Box<dyn std::error::Error + Send + Sync>)
            })
                as std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Box<dyn std::error::Error + Send + Sync>>> + Send>>
        }) as crate::stratum_listener::EventHandler
    };
    handlers.insert("mining.authorize".to_string(), authorize_handler);

    // Override submit handler
    let submit_handler = {
        let share_handler = Arc::clone(&share_handler);
        let kaspa_api = Arc::clone(&kaspa_api);
        Arc::new(move |ctx: Arc<StratumContext>, event: JsonRpcEvent| {
            let share_handler = Arc::clone(&share_handler);
            let kaspa_api = Arc::clone(&kaspa_api);
            let ctx_clone = Arc::clone(&ctx);
            Box::pin(async move {
                share_handler
                    .handle_submit(ctx_clone, event, kaspa_api)
                    .await
                    .map_err(|e| Box::new(std::io::Error::other(e.to_string())) as Box<dyn std::error::Error + Send + Sync>)
            })
                as std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Box<dyn std::error::Error + Send + Sync>>> + Send>>
        }) as crate::stratum_listener::EventHandler
    };
    handlers.insert("mining.submit".to_string(), submit_handler);

    // Setup listener config
    // Each client will get its own MiningState (created in stratum_listener)
    // Each client gets its own isolated state
    let listener_config = StratumListenerConfig {
        port: config.stratum_port.clone(),
        handler_map: Arc::new(handlers),
        on_connect: Arc::new({
            let client_handler = Arc::clone(&client_handler);
            move |ctx: Arc<StratumContext>| {
                client_handler.on_connect(ctx);
            }
        }),
        on_disconnect: Arc::new({
            let client_handler = Arc::clone(&client_handler);
            move |ctx: Arc<StratumContext>| {
                client_handler.on_disconnect(&ctx);
            }
        }),
    };

    // Closing this channel also stops tasks on bind failure or cancellation.
    let (owner, bg) = watch::channel(false);
    let shares_per_min = if config.shares_per_min > 0 { config.shares_per_min } else { 20 };
    if config.var_diff {
        share_handler.start_vardiff_thread_with_shutdown(shares_per_min, config.var_diff_stats, config.pow2_clamp, bg.clone());
    }
    if config.print_stats {
        share_handler.start_print_stats_thread_with_shutdown(shares_per_min, bg.clone());
    }
    share_handler.start_prune_stats_thread_with_shutdown(bg.clone());

    // A pending refresh requests the latest template. Coalesce duplicate
    // triggers instead of spawning a detached dispatch per notification.
    let (tx, mut triggers) = tokio::sync::mpsc::channel(1);
    if let Some(api) = concrete_kaspa_api {
        let notify = move || {
            let _ = tx.try_send(());
        };
        if api.start_block_template_listener_with_shutdown(config.block_wait_time, bg, notify).await.is_err() {
            warn!("Template notifications unavailable, using polling");
        }
    } else {
        drop(tx);
        drop(bg);
    }

    let refresh = async {
        while triggers.recv().await.is_some() {
            client_handler.new_block_available(Arc::clone(&kaspa_api)).await;
        }
        // Poll when there was no concrete API, registration failed, or the
        // notification task exited. The listener owns both modes.
        let mut ticker = tokio::time::interval(config.block_wait_time);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            client_handler.new_block_available(Arc::clone(&kaspa_api)).await;
        }
    };
    let listener = StratumListener::new(listener_config);
    info!("{} Starting stratum listener on {}", instance_id, config.stratum_port);
    let serve = async {
        match shutdown_rx {
            Some(rx) => listener.listen_with_shutdown(rx).await,
            None => listener.listen().await,
        }
    };
    let result = tokio::select! {
        biased;
        result = serve => result,
        _ = refresh => Err("template refresh stopped unexpectedly".into()),
    };
    owner.send_replace(true);
    client_handler.shutdown().await;
    // Wait for the statistics and notification observers as well. Preserve
    // the original bind error if a second error occurs during shutdown.
    if tokio::time::timeout(Duration::from_secs(3), owner.closed()).await.is_err() {
        warn!("Timed out waiting for background observers");
        return result.and(Err("background shutdown timed out".into()));
    }
    result
}

#[cfg(test)]
mod server_lifecycle {
    use super::*;
    use kaspa_consensus_core::block::Block;
    use tokio::net::TcpListener;
    use tokio::time::timeout;
    type Error = Box<dyn std::error::Error + Send + Sync>;
    struct NoRpc;
    #[async_trait::async_trait]
    impl KaspaApiTrait for NoRpc {
        async fn get_block_template(&self, _: &str, _: &str, _: &str) -> Result<Block, Error> {
            panic!("unexpected template")
        }
        async fn submit_block(&self, _: Block) -> Result<kaspa_rpc_core::SubmitBlockResponse, Error> {
            panic!("unexpected submission")
        }
        async fn get_balances_by_addresses(&self, _: &[String]) -> Result<Vec<(String, u64)>, Error> {
            panic!("unexpected balances")
        }
        async fn get_current_block_color(&self, _: &str) -> Result<bool, Error> {
            panic!("unexpected color query")
        }
    }

    fn config(port: String) -> BridgeConfig {
        BridgeConfig {
            instance_id: "local-test".into(),
            stratum_port: port,
            kaspad_address: String::new(),
            prom_port: String::new(),
            print_stats: false,
            log_to_file: false,
            health_check_port: String::new(),
            block_wait_time: Duration::from_secs(5),
            min_share_diff: 8192,
            var_diff: true,
            shares_per_min: 20,
            var_diff_stats: false,
            extranonce_size: 2,
            pow2_clamp: false,
            coinbase_tag_suffix: None,
        }
    }

    #[tokio::test]
    async fn bind_failure_does_not_retain_polling_api() {
        let busy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = Arc::new(NoRpc);
        let w = Arc::downgrade(&api);
        let cfg = config(busy.local_addr().unwrap().to_string());
        assert!(listen_and_serve(cfg, api, None).await.is_err());
        tokio::task::yield_now().await;
        assert!(w.upgrade().is_none());
    }

    #[tokio::test]
    async fn stop_before_start_does_not_attempt_bind() {
        let busy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cfg = config(busy.local_addr().unwrap().to_string());
        let (_owner, rx) = watch::channel(true);
        timeout(Duration::from_secs(2), listen_and_serve_with_shutdown(cfg, Arc::new(NoRpc), None, rx)).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn statistics_tasks_drop_receivers_on_shutdown() {
        let handler = ShareHandler::new("local".into());
        let (owner, rx) = watch::channel(false);
        handler.start_prune_stats_thread_with_shutdown(rx.clone());
        handler.start_print_stats_thread_with_shutdown(20, rx.clone());
        handler.start_vardiff_thread_with_shutdown(20, false, false, rx);
        assert_eq!(owner.receiver_count(), 3);
        owner.send(true).unwrap();
        timeout(Duration::from_secs(2), owner.closed()).await.unwrap();
    }

    #[tokio::test]
    async fn zero_polling_period_is_rejected() {
        let mut cfg = config("127.0.0.1:0".into());
        cfg.block_wait_time = Duration::ZERO;
        assert!(timeout(Duration::from_secs(1), listen_and_serve(cfg, Arc::new(NoRpc), None)).await.unwrap().is_err());
    }
}
