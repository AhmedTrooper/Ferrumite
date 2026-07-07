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

    pub async fn dispatch_gpu_init(
        &self,
        window_handle_raw: u64,
        width: u32,
        height: u32,
    ) -> Result<(), crate::ipc::IpcRouterError> {
        let payload_struct = ferrum_ipc_protocol::messages::GpuInitPayload {
            window_handle_raw,
            width,
            height,
        };
        let payload = serde_json::to_vec(&payload_struct).unwrap_or_default();
        let header = MessageHeader::new(MessageType::GpuInit, 0, 0, 0, payload.len() as u32);
        self.router
            .dispatch_packet(ProcessIdentity::Gpu, &header, &payload)
            .await
    }

    pub async fn dispatch_renderer_init(
        &self,
        shm_info: ferrum_ipc_protocol::messages::ShmInfo,
    ) -> Result<(), crate::ipc::IpcRouterError> {
        let payload_struct = ferrum_ipc_protocol::messages::InitializeRendererPayload { shm_info };
        let payload = serde_json::to_vec(&payload_struct).unwrap_or_default();
        let header = MessageHeader::new(
            MessageType::InitializeRenderer,
            0,
            0,
            0,
            payload.len() as u32,
        );
        self.router
            .dispatch_packet(ProcessIdentity::Renderer, &header, &payload)
            .await
    }

    pub async fn dispatch_resize_event(
        &self,
        width: u32,
        height: u32,
    ) -> Result<(), crate::ipc::IpcRouterError> {
        let payload_struct = ferrum_ipc_protocol::messages::ResizeRendererPayload { width, height };
        let payload = serde_json::to_vec(&payload_struct).unwrap_or_default();
        let header = MessageHeader::new(MessageType::ResizeRenderer, 0, 0, 0, payload.len() as u32);
        self.router
            .dispatch_packet(ProcessIdentity::Renderer, &header, &payload)
            .await
    }

    pub async fn dispatch_mouse_event(
        &self,
        x: u32,
        y: u32,
        state: u8,
        button: u8,
    ) -> Result<(), crate::ipc::IpcRouterError> {
        let payload_struct = ferrum_ipc_protocol::messages::MouseEventPayload {
            x,
            y,
            state,
            button,
        };
        let payload = serde_json::to_vec(&payload_struct).unwrap_or_default();
        let header = MessageHeader::new(MessageType::MouseEvent, 0, 0, 0, payload.len() as u32);
        self.router
            .dispatch_packet(ProcessIdentity::Renderer, &header, &payload)
            .await
    }

    pub async fn dispatch_hover_event(
        &self,
        x: u32,
        y: u32,
    ) -> Result<(), crate::ipc::IpcRouterError> {
        let payload_struct = ferrum_ipc_protocol::messages::HoverEventPayload { x, y };
        let payload = serde_json::to_vec(&payload_struct).unwrap_or_default();
        let header = MessageHeader::new(MessageType::HoverEvent, 0, 0, 0, payload.len() as u32);
        self.router
            .dispatch_packet(ProcessIdentity::Renderer, &header, &payload)
            .await
    }

    pub async fn dispatch_scroll_event(
        &self,
        dx: i32,
        dy: i32,
    ) -> Result<(), crate::ipc::IpcRouterError> {
        let payload_struct = ferrum_ipc_protocol::messages::ScrollEventPayload { dx, dy };
        let payload = serde_json::to_vec(&payload_struct).unwrap_or_default();
        let header = MessageHeader::new(MessageType::ScrollEvent, 0, 0, 0, payload.len() as u32);
        self.router
            .dispatch_packet(ProcessIdentity::Renderer, &header, &payload)
            .await
    }

    pub async fn dispatch_keyboard_event(
        &self,
        is_backspace: bool,
        text: String,
    ) -> Result<(), crate::ipc::IpcRouterError> {
        let payload_struct =
            ferrum_ipc_protocol::messages::KeyboardEventPayload { is_backspace, text };
        let payload = serde_json::to_vec(&payload_struct).unwrap_or_default();
        let header = MessageHeader::new(MessageType::KeyboardEvent, 0, 0, 0, payload.len() as u32);
        self.router
            .dispatch_packet(ProcessIdentity::Renderer, &header, &payload)
            .await
    }
}
