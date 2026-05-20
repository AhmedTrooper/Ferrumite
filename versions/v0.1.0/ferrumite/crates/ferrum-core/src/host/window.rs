// Inside /crates/ferrum-core/src/host/window.rs

use crate::ipc::{FerrumIpcRouter, ProcessIdentity};
use ferrum_ipc_protocol::messages::MessageHeader;
use std::sync::Arc;
use winit::window::Window;

/// Coordinates viewport operations and state mapping from native OS windows directly to our child processes.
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
        // Construct standard pre-aligned packet header layouts matching your precise struct fields
        let header = MessageHeader {
            magic: *b"FERR",
            msg_type: 101, // Use this for our Viewport Resize Command indicator
            _reserved: 0,
            sequence_id: 0,
            plugin_id: 0,
            token: 0,
            payload_len: 8,
        };

        let mut payload = Vec::with_capacity(8);
        payload.extend_from_slice(&width.to_ne_bytes());
        payload.extend_from_slice(&height.to_ne_bytes());

        self.router
            .dispatch_packet(ProcessIdentity::Renderer, &header, &payload)
            .await
    }
}
