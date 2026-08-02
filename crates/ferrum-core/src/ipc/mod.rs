use ferrum_ipc_protocol::messages::{MessageHeader, MessageType};
use ipc_channel::ipc::{IpcOneShotServer, IpcSender};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{Mutex, mpsc};

/// Error variants indicating connectivity or transmission drops inside the multi-process IPC mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpcRouterError {
    ChannelCreationConnectionFailed,
    NodeNotRegistered,
    TransmissionDropped,
    PacketDeserializationFailed,
    InvalidEvent,
}

/// System-wide endpoint identities participating inside our 4-process framework architecture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[repr(u8)]
pub enum ProcessIdentity {
    Main = 0,
    Renderer = 1,
    Gpu = 2,
    PluginBroker = 3,
    /// The "Tauri model" app process — owns the winit `EventLoop` and
    /// the actual OS window; Servo paints straight to the window's GPU
    /// surface via `WindowRenderingContext`. The legacy `Renderer` is
    /// the offscreen + SHM path; new code should prefer `App`.
    App = 4,
}

pub type CommandHandler =
    Arc<dyn Fn(serde_json::Value) -> Result<serde_json::Value, serde_json::Value> + Send + Sync>;
type IncomingReceiver = mpsc::Receiver<(ProcessIdentity, Vec<u8>)>;

/// Production-ready Inter-Process Communication coordinator sitting directly inside the Main Process loop.
pub struct FerrumIpcRouter {
    senders: Arc<Mutex<HashMap<ProcessIdentity, IpcSender<Vec<u8>>>>>,
    pub(crate) handlers: Arc<parking_lot::Mutex<HashMap<String, CommandHandler>>>,
    incoming_tx: mpsc::Sender<(ProcessIdentity, Vec<u8>)>,
    incoming_rx: Arc<Mutex<IncomingReceiver>>,
}

impl FerrumIpcRouter {
    /// Spawns a brand-new centralized IPC connection controller.
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel(1024);
        Self {
            senders: Arc::new(Mutex::new(HashMap::new())),
            handlers: Arc::new(parking_lot::Mutex::new(HashMap::new())),
            incoming_tx: tx,
            incoming_rx: Arc::new(Mutex::new(rx)),
        }
    }

    /// Registers a command handler for JS-to-Rust calls.
    pub fn register_command<F>(&self, name: String, handler: F)
    where
        F: Fn(serde_json::Value) -> Result<serde_json::Value, serde_json::Value>
            + Send
            + Sync
            + 'static,
    {
        let mut handlers = self.handlers.lock();
        handlers.insert(name, Arc::new(handler));
    }

    /// Checks if a command with the specified name is registered.
    pub fn has_command(&self, name: &str) -> bool {
        let handlers = self.handlers.lock();
        handlers.contains_key(name)
    }

    /// Invokes a registered command handler.
    pub fn invoke_command(
        &self,
        name: &str,
        args: serde_json::Value,
    ) -> Option<Result<serde_json::Value, serde_json::Value>> {
        let handlers = self.handlers.lock();
        handlers.get(name).map(|handler| handler(args))
    }

    /// Safely logs a newly initialized child process connection into our synchronous communication matrix map.
    pub async fn register_node(&self, identity: ProcessIdentity, sender: IpcSender<Vec<u8>>) {
        let mut senders = self.senders.lock().await;
        senders.insert(identity, sender);
    }

    /// Asynchronously removes a dead or crashed process node boundary to prevent socket leakage.
    pub async fn unregister_node(&self, identity: ProcessIdentity) {
        let mut senders = self.senders.lock().await;
        senders.remove(&identity);
    }

    /// High-performance packet streaming bridge.
    pub async fn dispatch_packet(
        &self,
        target: ProcessIdentity,
        header: &MessageHeader,
        payload: &[u8],
    ) -> Result<(), IpcRouterError> {
        let senders = self.senders.lock().await;

        let sender = senders
            .get(&target)
            .ok_or(IpcRouterError::NodeNotRegistered)?;

        let header_bytes = ferrum_ipc_protocol::codec::serialize_header(header);

        let mut serialized_packet = Vec::with_capacity(header_bytes.len() + payload.len());
        serialized_packet.extend_from_slice(header_bytes);
        serialized_packet.extend_from_slice(payload);

        sender
            .send(serialized_packet)
            .map_err(|_| IpcRouterError::TransmissionDropped)?;

        Ok(())
    }

    /// Internal hook to pipe data from child receivers into the main MPSC loop.
    pub fn get_incoming_tx(&self) -> mpsc::Sender<(ProcessIdentity, Vec<u8>)> {
        self.incoming_tx.clone()
    }

    /// Broadcasts an asynchronous event to the UI (App process).
    ///
    /// Wire format: `[u32 BE name_len][name bytes][json_body]`. The App process's
    /// `dispatch_packet_to_webview` parses this exact frame and emits the
    /// `ferrum-event` CustomEvent in the WebView.
    pub async fn emit_event(
        &self,
        name: String,
        payload: serde_json::Value,
    ) -> Result<(), IpcRouterError> {
        validate_event_name(&name)?;
        let name_bytes = name.as_bytes();
        let name_len = name_bytes.len() as u32;

        let json_body = serde_json::to_vec(&payload)
            .map_err(|_| IpcRouterError::PacketDeserializationFailed)?;
        if json_body.len() > MAX_EVENT_PAYLOAD_BYTES {
            return Err(IpcRouterError::InvalidEvent);
        }

        let mut payload_bytes = Vec::with_capacity(4 + name_bytes.len() + json_body.len());
        payload_bytes.extend_from_slice(&name_len.to_be_bytes());
        payload_bytes.extend_from_slice(name_bytes);
        payload_bytes.extend_from_slice(&json_body);

        let header =
            MessageHeader::new(MessageType::EmitEvent, 0, 0, 0, payload_bytes.len() as u32);

        // Target the App process, not the legacy offscreen Renderer (which is
        // unimplemented — `ferrum-helper --type=renderer` prints "unsupported").
        // The App process's `dispatch_packet_to_webview` is the parser for this
        // exact frame and emits the `ferrum-event` CustomEvent in JS.
        // P-04 in architecture.md.
        self.dispatch_packet(ProcessIdentity::App, &header, &payload_bytes)
            .await
    }

    /// Broadcasts an asynchronous binary event to the UI (App process) with zero-copy binary optimizations.
    ///
    /// Wire format: `[u32 BE name_len][name bytes][raw bytes]`. The App process's
    /// `dispatch_packet_to_webview` distinguishes binary from JSON by inspecting
    /// `body[0] != b'{'` and emits a `ferrum-binary-event` CustomEvent carrying
    /// an `ArrayBuffer` to JS.
    pub async fn emit_binary_event(
        &self,
        name: String,
        payload: Vec<u8>,
    ) -> Result<(), IpcRouterError> {
        validate_event_name(&name)?;
        if payload.len() > MAX_EVENT_PAYLOAD_BYTES {
            return Err(IpcRouterError::InvalidEvent);
        }
        let name_bytes = name.as_bytes();
        let name_len = name_bytes.len() as u32;

        let mut payload_bytes = Vec::with_capacity(4 + name_bytes.len() + payload.len());
        payload_bytes.extend_from_slice(&name_len.to_be_bytes());
        payload_bytes.extend_from_slice(name_bytes);
        payload_bytes.extend_from_slice(&payload);

        let header =
            MessageHeader::new(MessageType::EmitEvent, 0, 0, 0, payload_bytes.len() as u32);

        // See note in `emit_event` — App process, not the legacy Renderer.
        self.dispatch_packet(ProcessIdentity::App, &header, &payload_bytes)
            .await
    }

    /// Targeted variant of `emit_event`. Delivers the event to a single window
    /// (the one whose `WindowConfig::label` matches `target_label`) instead of
    /// broadcasting to every WebView. P-13.
    ///
    /// The window's WebView receives the same `ferrum-event` CustomEvent shape
    /// that `emit_event` produces (so JS handlers written for the broadcast
    /// version work unchanged); only the *fan-out* differs.
    pub async fn emit_to(
        &self,
        target_label: String,
        name: String,
        payload: serde_json::Value,
    ) -> Result<(), IpcRouterError> {
        validate_event_name(&name)?;
        if target_label.is_empty() || target_label.len() > 128 {
            return Err(IpcRouterError::InvalidEvent);
        }
        let wire = ferrum_ipc_protocol::messages::EmitEventToPayload {
            target_label,
            name,
            data: payload,
        };
        let payload_bytes =
            serde_json::to_vec(&wire).map_err(|_| IpcRouterError::PacketDeserializationFailed)?;
        let header = MessageHeader::new(
            MessageType::EmitEventTo,
            0,
            0,
            0,
            payload_bytes.len() as u32,
        );
        // App process is the only process that runs WebViews.
        self.dispatch_packet(ProcessIdentity::App, &header, &payload_bytes)
            .await
    }

    /// Processes incoming messages from the router's queue.
    pub async fn next_message(&self) -> Option<(ProcessIdentity, Vec<u8>)> {
        let mut rx = self.incoming_rx.lock().await;
        rx.recv().await
    }

    /// Bootstraps a temporary, secure one-shot OS server token.
    pub fn create_bootstrap_link() -> Result<
        (
            String,
            IpcOneShotServer<ferrum_ipc_protocol::messages::HandshakeMessage>,
        ),
        IpcRouterError,
    > {
        let (server, server_name) =
            IpcOneShotServer::<ferrum_ipc_protocol::messages::HandshakeMessage>::new()
                .map_err(|_| IpcRouterError::ChannelCreationConnectionFailed)?;

        Ok((server_name, server))
    }
}

const MAX_EVENT_NAME_BYTES: usize = 128;
const MAX_EVENT_PAYLOAD_BYTES: usize = 1024 * 1024;

fn validate_event_name(name: &str) -> Result<(), IpcRouterError> {
    if name.is_empty()
        || name.len() > MAX_EVENT_NAME_BYTES
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b':' | b'.'))
    {
        return Err(IpcRouterError::InvalidEvent);
    }
    Ok(())
}

impl Default for FerrumIpcRouter {
    fn default() -> Self {
        Self::new()
    }
}

static JS_QUEUE: std::sync::OnceLock<std::sync::Mutex<std::collections::VecDeque<String>>> =
    std::sync::OnceLock::new();
static WAKE_CALLBACK: std::sync::Mutex<Option<Box<dyn Fn() + Send + Sync + 'static>>> =
    std::sync::Mutex::new(None);

pub fn push_js_script(script: String) {
    JS_QUEUE
        .get_or_init(|| std::sync::Mutex::new(std::collections::VecDeque::new()))
        .lock()
        .unwrap()
        .push_back(script);
    wake_event_loop();
}

pub fn pop_js_script() -> Option<String> {
    JS_QUEUE
        .get_or_init(|| std::sync::Mutex::new(std::collections::VecDeque::new()))
        .lock()
        .unwrap()
        .pop_front()
}

pub fn register_wake_callback<F>(callback: F)
where
    F: Fn() + Send + Sync + 'static,
{
    *WAKE_CALLBACK.lock().unwrap() = Some(Box::new(callback));
}

pub fn wake_event_loop() {
    if let Some(ref cb) = *WAKE_CALLBACK.lock().unwrap() {
        cb();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_names_are_bounded_and_script_safe() {
        assert!(validate_event_name("settings:changed.v2").is_ok());
        assert_eq!(validate_event_name(""), Err(IpcRouterError::InvalidEvent));
        assert_eq!(
            validate_event_name("event');alert(1);//"),
            Err(IpcRouterError::InvalidEvent)
        );
        assert_eq!(
            validate_event_name(&"a".repeat(MAX_EVENT_NAME_BYTES + 1)),
            Err(IpcRouterError::InvalidEvent)
        );
    }
}
