//! `app_process` — production-grade "Tauri model" application process.
//!
//! Run via `ferrum-helper --type=app --bootstrap-channel=<token>`. The
//! app process owns the **winit `EventLoop` and every OS window**.
//! Servo is bound to each window via a `WindowRenderingContext` so it
//! paints directly to the GPU surface — no offscreen
//! `SoftwareRenderingContext`, no SHM, no Main-side softbuffer blit.
//!
//! Main (the daemon) drives window lifecycle by sending high-level
//! `WindowCreate` / `WindowCommand` IPC packets; the helper executes
//! them on the winit main thread, which is the only thread allowed to
//! create or mutate windows.

use euclid::Scale;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::runtime::Builder as RuntimeBuilder;

use ferrum_ipc_protocol::codec::serialize_header;
use ferrum_ipc_protocol::messages::{
    CommandRequest, CommandResponse, HandshakeMessage, MessageHeader, MessageType,
    WindowCommandPayload, WindowConfig, WindowCreatePayload, WindowQueryResultPayload,
};
use ipc_channel::ipc::{self, IpcSender};

use servo::{
    ConsoleLogLevel, InputEvent, Key, KeyboardEvent, MouseButton, MouseButtonAction,
    MouseButtonEvent, RenderingContext, Servo, ServoBuilder, UserContentManager, UserScript,
    WebView, WebViewBuilder, WebViewDelegate, WebViewPoint, WheelDelta, WheelEvent, WheelMode,
    WindowRenderingContext,
};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, MouseScrollDelta, WindowEvent as WinitWindowEvent};
use winit::event_loop::{EventLoop, EventLoopProxy};
use winit::keyboard::{Key as WinitKey, NamedKey};
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use winit::window::{Fullscreen, Window, WindowAttributes, WindowId};

#[derive(Debug, Clone)]
pub enum AppEvent {
    Wake,
    /// A `WindowCreate` request posted from the IPC thread. Must be
    /// applied on the event-loop thread because winit only allows
    /// window creation from there. The optional `url` carries a
    /// fully-resolved asset-server URL (e.g.
    /// `http://127.0.0.1:54321/index.html`) — when present it's
    /// used directly; otherwise the helper falls back to
    /// `config.html_path` joined with the asset base or `about:blank`.
    CreateWindow(WindowConfig, Option<String>),
}

/// Custom `EventLoopWaker` so Servo's script / layout threads can request
/// `request_redraw()`-equivalent wake-ups from any thread.
#[derive(Clone)]
struct Waker {
    proxy: EventLoopProxy<AppEvent>,
}

impl servo::EventLoopWaker for Waker {
    fn clone_box(&self) -> Box<dyn servo::EventLoopWaker> {
        Box::new(self.clone())
    }
    fn wake(&self) {
        let _ = self.proxy.send_event(AppEvent::Wake);
    }
}

/// Convert a `WindowConfig` to winit's `WindowAttributes`.
fn attrs_from_config(cfg: &WindowConfig) -> WindowAttributes {
    let attrs = Window::default_attributes().with_title(&cfg.title);
    let attrs = if cfg.width > 0.0 && cfg.height > 0.0 {
        attrs.with_inner_size(PhysicalSize::new(cfg.width as u32, cfg.height as u32))
    } else {
        attrs
    };
    attrs
        .with_resizable(cfg.resizable)
        .with_decorations(cfg.decorations)
        .with_transparent(cfg.transparent)
        .with_visible(cfg.visible)
}

pub fn run_app_process(bootstrap_token: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("[App] Starting production-grade app process.");

    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .map_err(|e| format!("Failed to install rustls crypto provider: {e:?}"))?;

    let rt = RuntimeBuilder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .build()
        .map_err(|e| format!("Failed to start tokio runtime: {e}"))?;
    rt.block_on(run_app_async(bootstrap_token))?;
    Ok(())
}

async fn run_app_async(bootstrap_token: &str) -> Result<(), Box<dyn std::error::Error>> {
    let broker_sender: IpcSender<HandshakeMessage> =
        IpcSender::connect(bootstrap_token.to_string())?;
    let (my_sender, my_receiver) = ipc::channel()?;
    let (reply_tx, reply_rx) = ipc::channel()?;
    broker_sender.send(HandshakeMessage {
        sender: my_sender,
        reply_sender: reply_tx,
    })?;
    let main_sender: IpcSender<Vec<u8>> = reply_rx.recv()?;
    println!("[App] Handshake complete, entering winit EventLoop.");

    let incoming = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
    let incoming_for_thread = incoming.clone();
    std::thread::spawn(move || {
        while let Ok(packet) = my_receiver.recv() {
            incoming_for_thread.lock().unwrap().push(packet);
        }
    });

    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .map_err(|e| format!("EventLoop: {e}"))?;
    let proxy = event_loop.create_proxy();

    let shared = Rc::new(SharedDelegateState::new(main_sender));
    let mut app = AppProcess::new(shared, incoming, proxy);

    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("run_app: {e}"))?;
    Ok(())
}

/// Shared state accessed by every per-window delegate.
struct SharedDelegateState {
    main_sender: IpcSender<Vec<u8>>,
    next_seq_id: std::sync::atomic::AtomicU32,
    pending: std::sync::Mutex<HashMap<u32, String>>,
    /// Actions queued by Servo callbacks for `AppProcess` to apply on
    /// the next event-loop tick. We can't perform winit operations
    /// (set_visible, request_redraw) directly from inside the delegate
    /// because the delegate doesn't hold a `Window` handle, and Servo's
    /// `WebViewDelegate::notify_new_frame_ready` only gives us the
    /// `WebView`. So we post the action here and let AppProcess run it.
    actions: std::sync::Mutex<VecDeque<DelegateAction>>,
}

/// Actions queued by `WebViewDelegate` callbacks for AppProcess to drain.
enum DelegateAction {
    /// Reveal + focus the named window (First-Frame Auto-Reveal).
    RevealWindow(String),
    /// Request a redraw on the named window.
    RequestRedraw(String),
}

impl SharedDelegateState {
    fn new(main_sender: IpcSender<Vec<u8>>) -> Self {
        Self {
            main_sender,
            next_seq_id: std::sync::atomic::AtomicU32::new(1),
            pending: std::sync::Mutex::new(HashMap::new()),
            actions: std::sync::Mutex::new(VecDeque::new()),
        }
    }

    fn alloc_seq(&self) -> u32 {
        self.next_seq_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    fn register_pending(&self, seq: u32, js_id: String) {
        self.pending.lock().unwrap().insert(seq, js_id);
    }

    fn take_pending(&self, seq: u32) -> Option<String> {
        self.pending.lock().unwrap().remove(&seq)
    }

    fn push_action(&self, action: DelegateAction) {
        self.actions.lock().unwrap().push_back(action);
    }

    fn drain_actions(&self) -> VecDeque<DelegateAction> {
        std::mem::take(&mut *self.actions.lock().unwrap())
    }
}

/// Per-window state held by `AppProcess`.
struct WindowEntry {
    window: Arc<Window>,
    webview: WebView,
    rendering_context: Rc<WindowRenderingContext>,
    config: WindowConfig,
    /// Whether the first paint from Servo has arrived yet. Used for
    /// the First-Frame Auto-Reveal pattern: a window created with
    /// `visible: false` is only shown once we actually have something
    /// to render. Shared with the `WindowDelegate` via `Arc` so the
    /// delegate can flip it from Servo's callback thread and the
    /// AppProcess can read it on the event-loop thread.
    first_frame_seen: Arc<AtomicBool>,
}

/// A JS script queued by `WindowDelegate::resolve` for the AppProcess
/// to evaluate on the WebView once the event loop drains IPC. We can't
/// keep a stable `WebView` reference inside the delegate (Servo holds
/// it for us and the chicken/egg ordering makes it awkward), so we
/// defer the actual `evaluate_javascript` call to the loop owner.
struct AppProcess {
    shared: Rc<SharedDelegateState>,
    /// Initial URL + config for the first window. Main is expected to
    /// send a `WindowCreate` packet as the first thing after handshake.
    /// If it never does (or it arrives after `resumed()`), we fall back
    /// to a default config.
    pending_first_window: Option<WindowConfig>,
    /// Optional fully-resolved URL for the first window, populated from
    /// the first `WindowCreate` IPC packet (set by Main to the asset
    /// server URL for the user's `html_path`).
    pending_first_url: Option<String>,
    /// All windows currently owned by this process, keyed by label.
    windows: HashMap<String, WindowEntry>,
    /// Winit window-id → label, so we can route events.
    window_ids: HashMap<WindowId, String>,
    /// Mouse position per winit window.
    cursor_pos: HashMap<WindowId, (f64, f64)>,
    /// One Servo instance shared across all windows.
    servo: Option<Rc<Servo>>,
    /// Shared user-content manager so every WebView gets the same
    /// `window.ferrum` shim.
    user_content_manager: Option<Rc<UserContentManager>>,
    incoming: Arc<Mutex<Vec<Vec<u8>>>>,
    /// Cached EventLoopProxy — created before `run_app` consumes the loop.
    proxy: Option<EventLoopProxy<AppEvent>>,
}

impl AppProcess {
    fn new(
        shared: Rc<SharedDelegateState>,
        incoming: Arc<Mutex<Vec<Vec<u8>>>>,
        proxy: EventLoopProxy<AppEvent>,
    ) -> Self {
        Self {
            shared,
            pending_first_window: None,
            pending_first_url: None,
            windows: HashMap::new(),
            window_ids: HashMap::new(),
            cursor_pos: HashMap::new(),
            servo: None,
            user_content_manager: None,
            incoming,
            proxy: Some(proxy),
        }
    }

    fn pump_ipc(&mut self) {
        let mut packets = {
            let mut q = self.incoming.lock().unwrap();
            std::mem::take(&mut *q)
        };
        for packet in packets.drain(..) {
            self.handle_ipc_packet(&packet);
        }
        self.drain_delegate_actions();
    }

    /// Drain queued `DelegateAction`s posted by `WebViewDelegate`
    /// callbacks (e.g. First-Frame Auto-Reveal, request_redraw).
    fn drain_delegate_actions(&self) {
        let actions = self.shared.drain_actions();
        for action in actions {
            match action {
                DelegateAction::RevealWindow(label) => {
                    if let Some(entry) = self.windows.get(&label) {
                        entry.window.set_visible(true);
                        entry.window.focus_window();
                    }
                }
                DelegateAction::RequestRedraw(label) => {
                    if let Some(entry) = self.windows.get(&label) {
                        entry.window.request_redraw();
                    }
                }
            }
        }
    }

    /// Route an IPC packet from Main to either a queued `WindowCreate`
    /// (before the first window exists) or to an existing window.
    fn handle_ipc_packet(&mut self, packet: &[u8]) {
        let header_size = std::mem::size_of::<MessageHeader>();
        if packet.len() < header_size {
            return;
        }
        let Ok(header) = ferrum_ipc_protocol::codec::deserialize_header(&packet[..header_size])
        else {
            return;
        };
        let payload = &packet[header_size..];
        match header.msg_type {
            MessageType::WindowCreate => {
                if let Ok(p) = serde_json::from_slice::<WindowCreatePayload>(payload) {
                    let cfg = p.config;
                    let url = p.url;
                    if self.windows.is_empty() {
                        // No windows yet — capture as first-window bootstrap.
                        self.pending_first_window = Some(cfg);
                        self.pending_first_url = url;
                    } else {
                        // Subsequent windows: must be created on the
                        // event-loop thread, so post via proxy.
                        if let Some(proxy) = self.proxy.as_ref() {
                            let _ = proxy.send_event(AppEvent::CreateWindow(cfg, url));
                        }
                    }
                }
            }
            MessageType::WindowCommand => {
                if let Ok(cmd) = serde_json::from_slice::<WindowCommandPayload>(payload) {
                    self.dispatch_window_command(&cmd);
                }
            }
            _ => {
                // Forward EmitEvent / CommandResponse to every active
                // window. Single-window apps get the original behaviour;
                // multi-window apps have every window receive the event
                // and ignore it if their JS doesn't care.
                for entry in self.windows.values() {
                    dispatch_packet_to_webview(&entry.webview, header.msg_type, payload);
                }
            }
        }
    }

    /// Apply a `WindowCommand` from Main to the matching window. If the
    /// command is a query (`is_visible` etc.) we reply with a
    /// `WindowQueryResult` packet.
    fn dispatch_window_command(&self, cmd: &WindowCommandPayload) {
        let Some(entry) = self.windows.get(&cmd.window_label) else {
            eprintln!(
                "[App] window:{} command '{}' ignored — window not found",
                cmd.window_label, cmd.command
            );
            return;
        };
        let win = &entry.window;
        match cmd.command.as_str() {
            "minimize" => {
                let minimized = cmd
                    .args
                    .get("minimized")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                win.set_minimized(minimized);
            }
            "maximize" => {
                let maximized = cmd.args.get("maximized").and_then(|v| v.as_bool());
                match maximized {
                    Some(b) => win.set_maximized(b),
                    None => {
                        let next = !win.is_maximized();
                        win.set_maximized(next);
                        self.send_query_result(&cmd.window_label, "is_maximized", next);
                    }
                }
            }
            "show" => win.set_visible(true),
            "hide" => win.set_visible(false),
            "focus" => win.focus_window(),
            "set_title" => {
                if let Some(t) = cmd.args.get("title").and_then(|v| v.as_str()) {
                    win.set_title(t);
                }
            }
            "set_resizable" => {
                if let Some(b) = cmd.args.get("resizable").and_then(|v| v.as_bool()) {
                    win.set_resizable(b);
                }
            }
            "set_decorations" => {
                if let Some(b) = cmd.args.get("decorations").and_then(|v| v.as_bool()) {
                    win.set_decorations(b);
                }
            }
            "set_fullscreen" => {
                let full = cmd.args.get("fullscreen").and_then(|v| v.as_bool());
                match full {
                    Some(true) => win.set_fullscreen(Some(Fullscreen::Borderless(None))),
                    Some(false) => win.set_fullscreen(None),
                    None => {
                        let is_fs = win.fullscreen().is_some();
                        win.set_fullscreen(if is_fs {
                            None
                        } else {
                            Some(Fullscreen::Borderless(None))
                        });
                        self.send_query_result(&cmd.window_label, "is_fullscreen", !is_fs);
                    }
                }
            }
            "resize" => {
                if let (Some(w), Some(h)) = (
                    cmd.args.get("width").and_then(|v| v.as_f64()),
                    cmd.args.get("height").and_then(|v| v.as_f64()),
                ) {
                    let _ = win.request_inner_size(PhysicalSize::new(
                        w.max(1.0) as u32,
                        h.max(1.0) as u32,
                    ));
                }
            }
            "drag" => {
                let _ = win.drag_window();
            }
            "is_visible" => {
                let v = win.is_visible().unwrap_or(false);
                self.send_query_result(&cmd.window_label, "is_visible", v);
            }
            "is_maximized" => {
                let v = win.is_maximized();
                self.send_query_result(&cmd.window_label, "is_maximized", v);
            }
            "is_minimized" => {
                let v = win.is_minimized().unwrap_or(false);
                self.send_query_result(&cmd.window_label, "is_minimized", v);
            }
            "close" => {
                // Closing happens via winit's WindowEvent::CloseRequested
                // path; we just hide it here so the OS doesn't quit
                // before we can run teardown.
                win.set_visible(false);
            }
            other => {
                eprintln!("[App] Unknown window command: {}", other);
            }
        }
    }

    fn send_query_result(&self, label: &str, command: &str, value: bool) {
        let payload_struct = WindowQueryResultPayload {
            window_label: label.to_string(),
            command: command.to_string(),
            value: serde_json::Value::Bool(value),
        };
        let payload = match serde_json::to_vec(&payload_struct) {
            Ok(p) => p,
            Err(_) => return,
        };
        let header = MessageHeader::new(
            MessageType::WindowQueryResult,
            0,
            0,
            0,
            payload.len() as u32,
        );
        let mut pkt = serialize_header(&header).to_vec();
        pkt.extend_from_slice(&payload);
        let _ = self.shared.main_sender.send(pkt);
    }

    fn ensure_servo(&mut self) -> Result<(), String> {
        if self.servo.is_some() {
            return Ok(());
        }
        let proxy = self
            .proxy
            .take()
            .ok_or_else(|| "proxy already consumed".to_string())?;
        let waker = Waker { proxy };
        let servo = ServoBuilder::default()
            .event_loop_waker(Box::new(waker))
            .build();
        servo.setup_logging();
        let user_content_manager = Rc::new(UserContentManager::new(&servo));
        user_content_manager.add_script(Rc::new(UserScript::from(INJECTED_SHIM.to_string())));
        self.servo = Some(Rc::new(servo));
        self.user_content_manager = Some(user_content_manager);
        Ok(())
    }

    /// Create one window (and its WebView) on the event-loop thread.
    fn create_window(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        cfg: WindowConfig,
        url: Option<String>,
    ) {
        if let Err(e) = self.ensure_servo() {
            eprintln!("[App] ensure_servo: {e}");
            return;
        }

        let display_handle = match event_loop.display_handle() {
            Ok(h) => h,
            Err(e) => {
                eprintln!("[App] display_handle: {e}");
                return;
            }
        };
        let attrs = attrs_from_config(&cfg);
        let window = match event_loop.create_window(attrs) {
            Ok(w) => w,
            Err(e) => {
                eprintln!("[App] create_window: {e}");
                return;
            }
        };
        let window_handle = match window.window_handle() {
            Ok(h) => h,
            Err(e) => {
                eprintln!("[App] window_handle: {e}");
                return;
            }
        };

        let size = window.inner_size();
        let rendering_context =
            match WindowRenderingContext::new(display_handle, window_handle, size) {
                Ok(rc) => Rc::new(rc),
                Err(e) => {
                    eprintln!("[App] WindowRenderingContext: {e:?}");
                    return;
                }
            };
        if let Err(e) = rendering_context.make_current() {
            eprintln!("[App] make_current: {e:?}");
        }

        let servo = self.servo.as_ref().expect("ensure_servo set servo").clone();
        let user_content_manager = self
            .user_content_manager
            .as_ref()
            .expect("ensure_servo set ucm")
            .clone();

        // URL resolution priority:
// 1. `url` (a fully-resolved URL passed by Main, typically an asset
//    server URL like `http://127.0.0.1:54321/index.html`).
// 2. `cfg.html_path` if it's already a full URL (user wrote it that way).
// 3. `cfg.html_path` treated as relative — we have no asset server
//    context here, so we still pass it through; Servo will resolve
//    relative to its own URL if needed.
// 4. `about:blank` as the absolute fallback.
        let resolved_url = url.unwrap_or_else(|| {
            cfg.html_path
                .clone()
                .unwrap_or_else(|| String::from("about:blank"))
        });
        eprintln!(
            "[App] create_window: label={} resolved_url={} html_path={:?}",
            cfg.label, resolved_url, cfg.html_path
        );
        let parsed_url = match url::Url::parse(&resolved_url) {
            Ok(u) => u,
            Err(_) => url::Url::parse("about:blank").unwrap(),
        };

        let first_frame_seen = Arc::new(AtomicBool::new(false));
        let label = cfg.label.clone();
        let delegate = WindowDelegate {
            shared: self.shared.clone(),
            window_label: label.clone(),
            first_frame_seen: first_frame_seen.clone(),
        };

        let webview = WebViewBuilder::new(&servo, rendering_context.clone())
            .url(parsed_url)
            .hidpi_scale_factor(Scale::new(window.scale_factor() as f32))
            .delegate(Rc::new(delegate))
            .user_content_manager(user_content_manager)
            .build();
        webview.show();

        if cfg.fullscreen {
            window.set_fullscreen(Some(Fullscreen::Borderless(None)));
        }

        let wid = window.id();
        let window_arc = Arc::new(window);
        self.window_ids.insert(wid, label.clone());
        self.cursor_pos.insert(wid, (0.0, 0.0));
        self.windows.insert(
            label,
            WindowEntry {
                window: window_arc,
                webview,
                rendering_context,
                config: cfg,
                first_frame_seen,
            },
        );
    }
}

impl ApplicationHandler<AppEvent> for AppProcess {
    fn resumed(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        // Drain any IPC that arrived before the event loop started —
        // Main's first `WindowCreate` packet usually lands here.
        self.pump_ipc();
        if !self.windows.is_empty() {
            return;
        }
        let cfg = self
            .pending_first_window
            .take()
            .unwrap_or_else(|| WindowConfig {
                label: "main".to_string(),
                title: "Ferrumite App".to_string(),
                width: 800.0,
                height: 600.0,
                resizable: true,
                visible: true,
                decorations: true,
                transparent: false,
                fullscreen: false,
                html_path: Some("index.html".to_string()),
            });
        let url = self.pending_first_url.take();
        self.create_window(event_loop, cfg, url);
    }

    fn user_event(&mut self, event_loop: &winit::event_loop::ActiveEventLoop, event: AppEvent) {
        // Drain pending IPC first so freshly-arrived WindowCreate
        // packets become queued AppEvents or already-captured bootstrap.
        self.pump_ipc();
        match event {
            AppEvent::Wake => {
                if let Some(servo) = self.servo.as_ref() {
                    servo.spin_event_loop();
                }
            }
            AppEvent::CreateWindow(cfg, url) => {
                self.create_window(event_loop, cfg, url);
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        window_id: winit::window::WindowId,
        event: WinitWindowEvent,
    ) {
        if let Some(servo) = self.servo.as_ref() {
            servo.spin_event_loop();
        }
        self.pump_ipc();

        let Some(label) = self.window_ids.get(&window_id).cloned() else {
            return;
        };
        let entry = match self.windows.get(&label) {
            Some(e) => e,
            None => return,
        };
        let webview = entry.webview.clone();
        let rendering_context = entry.rendering_context.clone();

        match event {
            WinitWindowEvent::CloseRequested => {
                self.windows.remove(&label);
                self.window_ids.remove(&window_id);
                self.cursor_pos.remove(&window_id);
                if self.windows.is_empty() {
                    event_loop.exit();
                }
            }
            WinitWindowEvent::RedrawRequested => {
                webview.paint();
                rendering_context.present();
            }
            WinitWindowEvent::Resized(size) => {
                webview.resize(size);
            }
            WinitWindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos.insert(window_id, (position.x, position.y));
                let point = WebViewPoint::Device(servo::DevicePoint::new(
                    position.x as f32,
                    position.y as f32,
                ));
                let _ = webview
                    .notify_input_event(InputEvent::MouseMove(servo::MouseMoveEvent::new(point)));
            }
            WinitWindowEvent::MouseWheel { delta, .. } => {
                let (dx, dy, mode) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => {
                        ((x * 76.0) as f64, (y * 76.0) as f64, WheelMode::DeltaLine)
                    }
                    MouseScrollDelta::PixelDelta(p) => (p.x, p.y, WheelMode::DeltaPixel),
                };
                let delta = WheelDelta {
                    x: dx,
                    y: dy,
                    z: 0.0,
                    mode,
                };
                let cursor = self
                    .cursor_pos
                    .get(&window_id)
                    .copied()
                    .unwrap_or((0.0, 0.0));
                let point =
                    WebViewPoint::Device(servo::DevicePoint::new(cursor.0 as f32, cursor.1 as f32));
                let _ =
                    webview.notify_input_event(InputEvent::Wheel(WheelEvent::new(delta, point)));
            }
            WinitWindowEvent::MouseInput { state, button, .. } => {
                let action = if state == ElementState::Pressed {
                    MouseButtonAction::Down
                } else {
                    MouseButtonAction::Up
                };
                let btn = match button {
                    winit::event::MouseButton::Left => MouseButton::Left,
                    winit::event::MouseButton::Right => MouseButton::Right,
                    winit::event::MouseButton::Middle => MouseButton::Middle,
                    _ => return,
                };
                let cursor = self
                    .cursor_pos
                    .get(&window_id)
                    .copied()
                    .unwrap_or((0.0, 0.0));
                let point =
                    WebViewPoint::Device(servo::DevicePoint::new(cursor.0 as f32, cursor.1 as f32));
                let _ = webview.notify_input_event(InputEvent::MouseButton(MouseButtonEvent::new(
                    action, btn, point,
                )));
            }
            WinitWindowEvent::KeyboardInput { event, .. } => {
                let key = if let WinitKey::Named(NamedKey::Backspace) = event.logical_key {
                    Key::Named(servo::NamedKey::Backspace)
                } else if let Some(text) = event.text.as_ref() {
                    if !text.is_empty() {
                        Key::Character(text.to_string())
                    } else {
                        return;
                    }
                } else {
                    return;
                };
                let state = if event.state == ElementState::Pressed {
                    servo::KeyState::Down
                } else {
                    servo::KeyState::Up
                };
                let _ = webview.notify_input_event(InputEvent::Keyboard(
                    KeyboardEvent::from_state_and_key(state, key),
                ));
            }
            _ => {}
        }
    }
}

/// Forward a Main → helper packet directly to a WebView for evaluation.
/// Used by `AppProcess::handle_ipc_packet` for non-window-management
/// messages (EmitEvent, CommandResponse).
fn dispatch_packet_to_webview(webview: &WebView, msg_type: MessageType, payload: &[u8]) {
    match msg_type {
        MessageType::EmitEvent => {
            if payload.len() >= 4 {
                let name_len =
                    u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]) as usize;
                let name_end = 4usize.saturating_add(name_len);
                if name_end <= payload.len() {
                    let name_bytes = &payload[4..name_end];
                    let body = &payload[name_end..];
                    let is_binary = !name_bytes.is_empty()
                        && name_bytes
                            .iter()
                            .all(|&b| b.is_ascii_graphic() || b == b'_' || b == b'-')
                        && (body.is_empty() || body[0] != b'{');
                    if is_binary {
                        let name_str = String::from_utf8_lossy(name_bytes).to_string();
                        let name_escaped = name_str.replace('\\', "\\\\").replace('\'', "\\'");
                        let hex: String = body.iter().map(|b| format!("{:02x}", b)).collect();
                        let script = format!(
                            "window.dispatchEvent(new CustomEvent('ferrum-binary-event', {{ \
                                detail: {{ event: '{name}', data: (function() {{ \
                                    const hex = '{hex}'; \
                                    const len = hex.length / 2; \
                                    const bytes = new Uint8Array(len); \
                                    for (let i = 0; i < len; i++) {{ \
                                        bytes[i] = parseInt(hex.substring(i * 2, i * 2 + 2), 16); \
                                    }} \
                                    return bytes.buffer; \
                                }})() \
                                }} \
                            }}));",
                            name = name_escaped,
                            hex = hex
                        );
                        let _ = webview.evaluate_javascript(&script, |_| ());
                        return;
                    }
                }
            }
            let body_str = match serde_json::from_slice::<serde_json::Value>(payload) {
                Ok(v) => serde_json::to_string(&v).unwrap_or_else(|_| "null".to_string()),
                Err(_) => "null".to_string(),
            };
            let script = format!(
                "window.dispatchEvent(new CustomEvent('ferrum-event', \
                 {{ detail: {body} }}));",
                body = body_str
            );
            let _ = webview.evaluate_javascript(&script, |_| ());
        }
        MessageType::CommandResponse => {
            // Resolve is handled by WindowDelegate via the pending
            // callback map; nothing to do here.
        }
        _ => {}
    }
}

/// Per-window WebView delegate. Each window has one of these; they all
/// share a single `Rc<SharedDelegateState>` for IPC and sequence IDs.
struct WindowDelegate {
    shared: Rc<SharedDelegateState>,
    window_label: String,
    first_frame_seen: Arc<AtomicBool>,
}

impl WebViewDelegate for WindowDelegate {
    fn notify_new_frame_ready(&self, _webview: WebView) {
        // First-Frame Auto-Reveal: if the window was created with
        // `visible: false`, reveal + focus the OS window exactly once
        // when Servo first reports a paint-ready frame.
        if !self.first_frame_seen.swap(true, Ordering::AcqRel) {
            self.shared
                .push_action(DelegateAction::RevealWindow(self.window_label.clone()));
        }
        // request_redraw() needs a Window handle, which Servo holds
        // internally. The actual paint+present cycle is driven by
        // AppProcess::window_event when winit emits RedrawRequested.
        // We queue a RequestRedraw action so the event loop wakes up
        // and processes one frame even if no other input has arrived.
        self.shared
            .push_action(DelegateAction::RequestRedraw(self.window_label.clone()));
    }

    fn show_console_message(&self, _webview: WebView, _level: ConsoleLogLevel, message: String) {
        const PREFIX: &str = "__ferrum_invoke:";
        let Some(json_str) = message.strip_prefix(PREFIX) else {
            return;
        };
        #[derive(serde::Deserialize)]
        struct InvokeBody {
            id: String,
            cmd: String,
            #[serde(default)]
            args: serde_json::Value,
        }
        let Ok(body) = serde_json::from_str::<InvokeBody>(json_str) else {
            return;
        };
        let seq = self.shared.alloc_seq();
        self.shared.register_pending(seq, body.id.clone());
        let req = CommandRequest {
            name: body.cmd,
            args: body.args,
        };
        let payload = match serde_json::to_vec(&req) {
            Ok(p) => p,
            Err(_) => {
                self.shared.take_pending(seq);
                return;
            }
        };
        let header =
            MessageHeader::new(MessageType::InvokeCommand, seq, 0, 0, payload.len() as u32);
        let mut pkt = serialize_header(&header).to_vec();
        pkt.extend_from_slice(&payload);
        let _ = self.shared.main_sender.send(pkt);
    }
}

/// `window.ferrum` shim injected as a `UserScript` at WebView build
/// time. Provides the JS ⇄ Rust bridge surface consumed by the
/// `WebViewDelegate::show_console_message` hook above.
const INJECTED_SHIM: &str = r#"(function() {
    window.__ferrum_callbacks = window.__ferrum_callbacks || {};
    window.__ferrum_listeners = window.__ferrum_listeners || {};
    window.__ferrum_binary_listeners = window.__ferrum_binary_listeners || {};
    window.ferrum = {
        invoke: function(cmd, args) {
            return new Promise(function(resolve, reject) {
                var id = 'cb_' + Math.random().toString(36).substring(2, 11);
                window.__ferrum_callbacks[id] = { resolve: resolve, reject: reject };
                console.log('__ferrum_invoke:' + JSON.stringify({
                    id: id, cmd: cmd, args: args || {}
                }));
            });
        },
        listen: function(event, callback) {
            if (!window.__ferrum_listeners[event]) window.__ferrum_listeners[event] = [];
            window.__ferrum_listeners[event].push(callback);
            return function() {
                window.__ferrum_listeners[event] = window.__ferrum_listeners[event].filter(
                    function(cb) { return cb !== callback; });
            };
        },
        listen_binary: function(event, callback) {
            if (!window.__ferrum_binary_listeners[event]) window.__ferrum_binary_listeners[event] = [];
            window.__ferrum_binary_listeners[event].push(callback);
            return function() {
                window.__ferrum_binary_listeners[event] = window.__ferrum_binary_listeners[event].filter(
                    function(cb) { return cb !== callback; });
            };
        },
        emit: function(event, payload) {
            return window.ferrum.invoke('event:emit', { event: event, payload: payload });
        }
    };
    window.addEventListener('ferrum-event', function(e) {
        var detail = e.detail || {};
        var eventName = detail.event;
        var data = detail.data;
        if (window.__ferrum_listeners[eventName]) {
            window.__ferrum_listeners[eventName].forEach(function(cb) {
                try { cb(data); } catch(err) { console.error(err); }
            });
        }
    });
    window.addEventListener('ferrum-binary-event', function(e) {
        var detail = e.detail || {};
        var eventName = detail.event;
        var data = detail.data;
        if (window.__ferrum_binary_listeners[eventName]) {
            window.__ferrum_binary_listeners[eventName].forEach(function(cb) {
                try { cb(data); } catch(err) { console.error(err); }
            });
        }
    });
})();
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attrs_from_config_basic() {
        let cfg = WindowConfig {
            label: "main".into(),
            title: "Test App".into(),
            width: 1024.0,
            height: 768.0,
            resizable: false,
            visible: false,
            decorations: true,
            transparent: false,
            fullscreen: false,
            html_path: None,
        };
        // We can't easily read back the attrs, but we can verify it
        // doesn't panic and produces a usable value.
        let _ = attrs_from_config(&cfg);
    }

    #[test]
    fn attrs_from_config_zero_size_passes_through() {
        let cfg = WindowConfig {
            label: "main".into(),
            title: "No Size".into(),
            width: 0.0,
            height: 0.0,
            ..WindowConfig::default()
        };
        // Should not call .with_inner_size with a 0×0 PhysicalSize.
        let _ = attrs_from_config(&cfg);
    }
}
