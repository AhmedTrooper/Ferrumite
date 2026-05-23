// Inside /crates/ferrum-core/src/host/window.rs

use crate::ipc::{FerrumIpcRouter, ProcessIdentity};
use ferrum_ipc_protocol::messages::{MessageHeader, MessageType};
use std::sync::Arc;
use winit::window::Window;

/// Coordinates viewport operations and state mapping from native OS windows directly to our child processes.
#[derive(Clone)]
pub struct FerrumWindowBridge {
    router: Arc<FerrumIpcRouter>,
    _window: Arc<Window>,
}

impl FerrumWindowBridge {
    /// Creates a window binding context hooked directly into the central process routing fabric.
    pub fn new(router: Arc<FerrumIpcRouter>, window: Arc<Window>) -> Self {
        Self {
            router,
            _window: window,
        }
    }

    /// Dispatches a multi-process frame resize packet down to the isolated Servo renderer loop.
    pub async fn dispatch_resize_event(
        &self,
        width: u32,
        height: u32,
    ) -> Result<(), crate::ipc::IpcRouterError> {
        // Construct the authentic header seamlessly using your native, pre-built layout constructor
        let header = MessageHeader::new(
            MessageType::ResizeRenderer, // Specific resize tracker
            0,                          // Sequence identifier
            0,                          // Plugin identifier bound
            0,                          // Capability validation authorization bits
            8,                          // Exact footprint length of the u32 width + height payload
        );

        let mut payload = Vec::with_capacity(8);
        payload.extend_from_slice(&width.to_ne_bytes());
        payload.extend_from_slice(&height.to_ne_bytes());

        self.router
            .dispatch_packet(ProcessIdentity::Renderer, &header, &payload)
            .await
    }
}
