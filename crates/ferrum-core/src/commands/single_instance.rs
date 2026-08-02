//! Single-instance event forwarders — `spawn_single_instance_forwarder`
//! drains the [`ferrum_single_instance::Primary`] receiver and
//! republishes each [`SingleInstanceEvent`] as an IPC packet to the
//! App process; `forward_cold_start_deep_links` does the same once for
//! the primary's own argv so the JS shim sees the URLs on initial page
//! load.

use super::*;

/// Drains the primary-side [`ferrum_single_instance::Primary`]
/// receiver and republishes each [`SingleInstanceEvent`] as an IPC
/// packet to the App process. The App process's
/// `dispatch_packet_to_webview` translates them into
/// `ferrum-deeplink` / `ferrum-secondary-instance` CustomEvents on
/// every WebView.
///
/// Spawns a dedicated OS thread because the receiver is a
/// `crossbeam_channel` (sync); the router is async. We do the
/// router hop on a Tokio task and yield back to the recv loop so
/// no single event can stall the pump.
pub fn spawn_single_instance_forwarder(
    router: Arc<FerrumIpcRouter>,
    primary: ferrum_single_instance::Primary,
) {
    use ferrum_ipc_protocol::messages::{
        DeepLinkEventPayload, DeepLinkOrigin, MessageHeader, MessageType, SecondaryInstancePayload,
    };

    std::thread::Builder::new()
        .name("ferrum-single-instance-forwarder".into())
        .spawn(move || {
            while let Ok(event) = primary.recv() {
                match event {
                    ferrum_single_instance::SingleInstanceEvent::SecondaryLaunched {
                        from_pid,
                        argv,
                        deep_links,
                    } => {
                        // Two packets: one "secondary-instance"
                        // event (always fires) and one
                        // "deep-link" event (only when URLs were
                        // actually forwarded). The JS shim listens
                        // to both.
                        if !deep_links.is_empty() {
                            let dl_payload = DeepLinkEventPayload {
                                urls: deep_links.clone(),
                                origin: DeepLinkOrigin::SecondaryInstance,
                                argv: argv.clone(),
                            };
                            if let Ok(body) = serde_json::to_vec(&dl_payload) {
                                let header = MessageHeader::new(
                                    MessageType::DeepLinkEvent,
                                    0,
                                    0,
                                    0,
                                    body.len() as u32,
                                );
                                let r = Arc::clone(&router);
                                tokio::spawn(async move {
                                    use crate::ipc::ProcessIdentity;
                                    let _ = r
                                        .dispatch_packet(ProcessIdentity::App, &header, &body)
                                        .await;
                                });
                            }
                        }
                        let si_payload = SecondaryInstancePayload {
                            from_pid,
                            argv: argv.clone(),
                            launched_at_ms: super::os::now_ms(),
                        };
                        if let Ok(body) = serde_json::to_vec(&si_payload) {
                            let header = MessageHeader::new(
                                MessageType::SecondaryInstance,
                                0,
                                0,
                                0,
                                body.len() as u32,
                            );
                            let r = Arc::clone(&router);
                            tokio::spawn(async move {
                                use crate::ipc::ProcessIdentity;
                                let _ = r
                                    .dispatch_packet(ProcessIdentity::App, &header, &body)
                                    .await;
                            });
                        }
                    }
                }
            }
        })
        .expect("spawn single-instance forwarder");
}

/// Forward the cold-start deep links (i.e. URLs that appeared in the
/// primary's own `argv`) as `DeepLinkEvent` packets. Called once
/// during `App::run` so the JS shim sees them on initial page load.
pub fn forward_cold_start_deep_links(
    router: Arc<FerrumIpcRouter>,
    urls: Vec<String>,
    argv: Vec<String>,
) {
    use ferrum_ipc_protocol::messages::{
        DeepLinkEventPayload, DeepLinkOrigin, MessageHeader, MessageType,
    };
    if urls.is_empty() {
        return;
    }
    let payload = DeepLinkEventPayload {
        urls,
        origin: DeepLinkOrigin::ColdStart,
        argv,
    };
    let Ok(body) = serde_json::to_vec(&payload) else {
        return;
    };
    let header = MessageHeader::new(MessageType::DeepLinkEvent, 0, 0, 0, body.len() as u32);
    let r = Arc::clone(&router);
    tokio::spawn(async move {
        use crate::ipc::ProcessIdentity;
        let _ = r
            .dispatch_packet(ProcessIdentity::App, &header, &body)
            .await;
    });
}
