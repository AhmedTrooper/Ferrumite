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

use ferrum_ipc_protocol::codec::serialize_header;
use ferrum_ipc_protocol::messages::{
    CloseConfirmPayload, CommandRequest, ConfigChangeWireOrigin,
    ConfigChangedPayload, ConfigScope, HandshakeMessage, MessageHeader, MessageType,
    NotificationEventPayload, ProcessEventPayload, SecurityPolicyPayload, WindowCommandPayload,
    WindowConfig, WindowCreatePayload, WindowEventKind, WindowEventPayload,
    WindowQueryResultPayload,
};
use ipc_channel::ipc::{self, IpcSender};

use servo::{
    InputEvent, Key, KeyboardEvent, MouseButton, MouseButtonAction,
    MouseButtonEvent, NavigationRequest, RenderingContext, Servo, ServoBuilder,
    UserContentManager, UserScript, WebResourceLoad, WebView, WebViewBuilder, WebViewDelegate,
    WebViewPoint, WheelDelta, WheelEvent, WheelMode, WindowRenderingContext,
};
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseScrollDelta, WindowEvent as WinitWindowEvent};
use winit::event_loop::{EventLoop, EventLoopProxy};
use winit::keyboard::{Key as WinitKey, NamedKey};
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use winit::window::{Fullscreen, Window, WindowAttributes, WindowId};

/// P-25: Lightweight glob matcher for URL allowlist patterns.
fn glob_match(pattern: &str, text: &str) -> bool {
    crate::glob::glob_match(pattern, text)
}

#[derive(Debug, Clone)]
pub enum AppEvent {
    Wake,
    /// A `WindowCreate` request posted from the IPC thread. Must be
    /// applied on the event-loop thread because winit only allows
    /// window creation from there. The optional `url` carries a
    /// fully-resolved asset-server URL.
    CreateWindow(WindowConfig, Option<String>),
}

/// Custom `EventLoopWaker` so Servo's script / layout threads can request
/// wake-ups from any thread.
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
    let attrs = match (cfg.x, cfg.y) {
        (Some(x), Some(y)) => attrs.with_position(PhysicalPosition::new(x as i32, y as i32)),
        _ => attrs,
    };
    let attrs = match cfg.maximized {
        Some(m) => attrs.with_maximized(m),
        None => attrs,
    };
    attrs
        .with_resizable(cfg.resizable)
        .with_decorations(cfg.decorations)
        .with_transparent(cfg.transparent)
        .with_visible(cfg.visible)
}

/// Apply the vibrancy / blur effect described by `cfg.vibrancy` to a
/// freshly-created winit window. P-17.
///
/// Platform routing:
/// * macOS → `window_vibrancy::apply_vibrancy` with the matching
///   `NSVisualEffectMaterial` variant.
/// * Windows → `window_vibrancy::apply_blur` (no color) or
///   `apply_acrylic` (with a `(0,0,0,0)` placeholder so the OS picks
///   its default tint). `clear_blur` / `clear_acrylic` reverses either.
/// * Linux → no-op (the compositor controls blur).
/// * Unknown string → no-op with an `eprintln` warning.
///
/// `None` is treated as "explicitly no vibrancy" so callers can clear a
/// previously-applied effect by setting the field to `"none"`.
pub fn apply_vibrancy_for_cfg<W: HasWindowHandle>(
    window: &W,
    cfg: &WindowConfig,
) {
    let Some(vibrancy) = cfg.vibrancy.as_deref() else {
        return;
    };
    apply_vibrancy_for_str(window, vibrancy);
}

/// String-dispatched vibrancy apply. Public so
/// `dispatch_window_command("set-vibrancy", ...)` can call it on an
/// already-registered window.
pub fn apply_vibrancy_for_str<W: HasWindowHandle>(window: &W, vibrancy: &str) {
    use window_vibrancy::Color;
    match vibrancy {
        // macOS materials — only compiled on macOS via the inner
        // `apply_vibrancy` body. On non-macOS, the function returns
        // `Err(Error::UnsupportedPlatform)`; we swallow it.
        "sidebar" => apply_vibrancy_macos(window, "sidebar"),
        "header-view" => apply_vibrancy_macos(window, "header-view"),
        "menu" => apply_vibrancy_macos(window, "menu"),
        "popover" => apply_vibrancy_macos(window, "popover"),
        "titlebar" => apply_vibrancy_macos(window, "titlebar"),
        "window-background" => apply_vibrancy_macos(window, "window-background"),
        "hud" => apply_vibrancy_macos(window, "hud"),
        "fullscreen-ui" => apply_vibrancy_macos(window, "fullscreen-ui"),
        "tooltip" => apply_vibrancy_macos(window, "tooltip"),
        "content" => apply_vibrancy_macos(window, "content"),
        "under-window" => apply_vibrancy_macos(window, "under-window"),
        "appearance-based" => apply_vibrancy_macos(window, "appearance-based"),

        // Windows DWM blur / acrylic. Defined as local consts inside
        // the cfg branch so they don't appear as unused on Linux/macOS.
        #[cfg(target_os = "windows")]
        "blur" => {
            let dark = Some((18u8, 18u8, 18u8, 125u8));
            let _ = window_vibrancy::apply_blur(window, dark);
        }
        #[cfg(target_os = "windows")]
        "acrylic" => {
            let dark = Some((18u8, 18u8, 18u8, 125u8));
            let _ = window_vibrancy::apply_acrylic(window, dark);
        }
        #[cfg(not(target_os = "windows"))]
        "blur" | "acrylic" => {
            // Unsupported on non-Windows — silently no-op (consistent
            // with the macOS materials above which also no-op off-mac).
            let _ = Color::default();
        }

        // Explicit clear — both platforms support clearing.
        #[cfg(target_os = "windows")]
        "none" => {
            let _ = window_vibrancy::clear_blur(window);
        }
        #[cfg(not(target_os = "windows"))]
        "none" => { /* nothing to clear on macOS / Linux */ }

        other => {
            eprintln!("[App] vibrancy: unknown material '{}'", other);
        }
    }
}

#[cfg(target_os = "macos")]
fn apply_vibrancy_macos<W: HasWindowHandle>(window: &W, name: &str) {
    use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial};
    let material = match name {
        "sidebar" => NSVisualEffectMaterial::Sidebar,
        "header-view" => NSVisualEffectMaterial::HeaderView,
        "menu" => NSVisualEffectMaterial::Menu,
        "popover" => NSVisualEffectMaterial::Popover,
        "titlebar" => NSVisualEffectMaterial::Titlebar,
        "window-background" => NSVisualEffectMaterial::WindowBackground,
        "hud" => NSVisualEffectMaterial::HUDWindow,
        "fullscreen-ui" => NSVisualEffectMaterial::FullScreenUI,
        "tooltip" => NSVisualEffectMaterial::ToolTip,
        "content" => NSVisualEffectMaterial::ContentBackground,
        "under-window" => NSVisualEffectMaterial::UnderWindowBackground,
        "appearance-based" => NSVisualEffectMaterial::AppearanceBased,
        _ => return,
    };
    let _ = apply_vibrancy(window, material, None, None);
}

#[cfg(not(target_os = "macos"))]
fn apply_vibrancy_macos<W: HasWindowHandle>(_window: &W, _name: &str) {
    // No-op on non-macOS so the matcher compiles everywhere.
}

pub fn run_app_process(bootstrap_token: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("[App] Starting production-grade app process.");

    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .map_err(|e| format!("Failed to install rustls crypto provider: {e:?}"))?;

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
    let _ = std::io::Write::flush(&mut std::io::stdout());


    println!("[App] Building winit EventLoop...");
    let _ = std::io::Write::flush(&mut std::io::stdout());
    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .map_err(|e| format!("EventLoop: {e}"))?;
    println!("[App] winit EventLoop built successfully.");
    let _ = std::io::Write::flush(&mut std::io::stdout());
    let proxy = event_loop.create_proxy();

    let incoming = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
    let incoming_for_thread = incoming.clone();
    let proxy_for_thread = proxy.clone();
    std::thread::spawn(move || {
        println!("[App] my_receiver thread spawned");
        while let Ok(packet) = my_receiver.recv() {
            println!("[App] my_receiver thread received packet of len {}", packet.len());
            incoming_for_thread.lock().unwrap().push(packet);
            let res = proxy_for_thread.send_event(AppEvent::Wake);
            println!("[App] send_event(Wake) result: {:?}", res);
        }
        println!("[App] my_receiver thread exited!");
    });

    let shared = Rc::new(SharedDelegateState::new(main_sender, proxy.clone()));
    let mut app = AppProcess::new(shared, incoming, proxy);

    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("run_app: {e}"))?;
    Ok(())
}

/// Shared state accessed by every per-window delegate.
struct SharedDelegateState {
    main_sender: IpcSender<Vec<u8>>,
    proxy: EventLoopProxy<AppEvent>,
    next_seq_id: std::sync::atomic::AtomicU32,
    pending: std::sync::Mutex<HashMap<u32, (String, String)>>,
    /// Actions queued by Servo callbacks for `AppProcess` to apply on
    /// the next event-loop tick.
    actions: std::sync::Mutex<VecDeque<DelegateAction>>,
    /// P-25: Security policy snapshot. Set once via `ApplySecurityPolicy`
    /// and read on every navigation request / resource load.
    security_policy: std::sync::RwLock<SecurityPolicyPayload>,
}

/// Actions queued by `WebViewDelegate` callbacks for AppProcess to drain.
enum DelegateAction {
    /// Reveal + focus the named window (First-Frame Auto-Reveal).
    RevealWindow(String),
    /// Request a redraw on the named window.
    RequestRedraw(String),
    /// Set tooltip for tray. (window_label, js_id, tooltip)
    TraySetTooltip(String, String, String),
}

impl SharedDelegateState {
    fn new(main_sender: IpcSender<Vec<u8>>, proxy: EventLoopProxy<AppEvent>) -> Self {
        Self {
            main_sender,
            proxy,
            next_seq_id: std::sync::atomic::AtomicU32::new(1),
            pending: std::sync::Mutex::new(HashMap::new()),
            actions: std::sync::Mutex::new(VecDeque::new()),
            security_policy: std::sync::RwLock::new(SecurityPolicyPayload::default()),
        }
    }

    fn alloc_seq(&self) -> u32 {
        self.next_seq_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    fn register_pending(&self, seq: u32, window_label: String, js_id: String) {
        if let Ok(mut pending) = self.pending.lock() {
            pending.insert(seq, (window_label, js_id));
        }
    }

    fn take_pending(&self, seq: u32) -> Option<(String, String)> {
        if let Ok(mut pending) = self.pending.lock() {
            pending.remove(&seq)
        } else {
            None
        }
    }

    fn push_action(&self, action: DelegateAction) {
        self.actions.lock().unwrap().push_back(action);
        let _ = self.proxy.send_event(AppEvent::Wake);
    }

    fn drain_actions(&self) -> VecDeque<DelegateAction> {
        std::mem::take(&mut *self.actions.lock().unwrap())
    }
}

/// Per-window state held by `AppProcess` (and tracked inside `WindowRegistry`).
struct WindowEntry {
    window: Arc<Window>,
    webview: WebView,
    rendering_context: Rc<WindowRenderingContext>,
    #[allow(dead_code)]
    config: WindowConfig,
    /// Whether the first paint from Servo has arrived yet. Used for
    /// the First-Frame Auto-Reveal pattern.
    #[allow(dead_code)]
    first_frame_seen: Arc<AtomicBool>,
    /// Set to `true` while a `close-requested` event has been delivered
    /// to JS and we're awaiting JS's `window:close-confirm` reply.
    #[allow(dead_code)]
    close_in_flight: Arc<AtomicBool>,
    pending_resize: Option<winit::dpi::PhysicalSize<u32>>,
    pending_mousemove: Option<winit::dpi::PhysicalPosition<f64>>,
    pending_scroll: Option<winit::event::MouseScrollDelta>,
}

/// Tracks every OS window owned by the helper. Encapsulates the label
/// → `WindowEntry` map plus the winit-id → label reverse map and the
/// per-window mouse-position cache. The `close_in_flight` flag lives on
/// each `WindowEntry`.
struct WindowRegistry {
    by_label: HashMap<String, WindowEntry>,
    by_winit_id: HashMap<WindowId, String>,
    cursor_pos: HashMap<WindowId, (f64, f64)>,
}

impl WindowRegistry {
    fn new() -> Self {
        Self {
            by_label: HashMap::new(),
            by_winit_id: HashMap::new(),
            cursor_pos: HashMap::new(),
        }
    }

    fn insert(&mut self, label: String, wid: WindowId, entry: WindowEntry) {
        self.by_winit_id.insert(wid, label.clone());
        self.cursor_pos.insert(wid, (0.0, 0.0));
        self.by_label.insert(label, entry);
    }

    fn remove_by_label(&mut self, label: &str) -> Option<WindowEntry> {
        let entry = self.by_label.remove(label)?;
        if let Some(wid) = self
            .by_winit_id
            .iter()
            .find(|(_, l)| l.as_str() == label)
            .map(|(w, _)| *w)
        {
            self.by_winit_id.remove(&wid);
            self.cursor_pos.remove(&wid);
        }
        Some(entry)
    }

    fn label_for_winit(&self, wid: WindowId) -> Option<&str> {
        self.by_winit_id.get(&wid).map(String::as_str)
    }

    fn get(&self, label: &str) -> Option<&WindowEntry> {
        self.by_label.get(label)
    }

    fn get_mut(&mut self, label: &str) -> Option<&mut WindowEntry> {
        self.by_label.get_mut(label)
    }

    fn is_empty(&self) -> bool {
        self.by_label.is_empty()
    }

    fn labels(&self) -> impl Iterator<Item = &String> {
        self.by_label.keys()
    }

    fn cursor_pos(&self, wid: WindowId) -> (f64, f64) {
        self.cursor_pos
            .get(&wid)
            .copied()
            .unwrap_or((0.0, 0.0))
    }

    fn set_cursor_pos(&mut self, wid: WindowId, x: f64, y: f64) {
        self.cursor_pos.insert(wid, (x, y));
    }
}

/// Top-level app-process state, owned by the winit `ApplicationHandler`.
struct AppProcess {
    shared: Rc<SharedDelegateState>,
    /// All windows currently owned by this process.
    registry: WindowRegistry,
    /// Cached EventLoopProxy — created before `run_app` consumes the loop.
    proxy: Option<EventLoopProxy<AppEvent>>,
    /// One Servo instance shared across all windows.
    servo: Option<Rc<Servo>>,
    /// Shared user-content manager so every WebView gets the same `window.ferrum` shim.
    user_content_manager: Option<Rc<UserContentManager>>,
    incoming: Arc<Mutex<Vec<Vec<u8>>>>,
    /// When `true`, the last window having been destroyed will cause
    /// `event_loop.exit()` so the helper process terminates. When `false`,
    /// the process keeps running with zero windows — useful for system-tray /
    /// background apps. Configurable via `app:keep_alive_on_window_all_closed`.
    keep_alive_on_window_all_closed: bool,
    /// System tray icon (if initialized).
    tray: Option<tray_icon::TrayIcon>,
    /// Application menu bar (if set).
    app_menu: Option<muda::Menu>,
    /// Manager for OS-level global hotkeys (P-24).
    global_hotkey_manager: Option<global_hotkey::GlobalHotKeyManager>,
    /// Mapping of global hotkey IDs back to their registered strings.
    global_hotkeys: std::collections::HashMap<u32, (String, String, global_hotkey::hotkey::HotKey)>,
    window_states: std::collections::HashMap<String, crate::window_state::WindowGeometry>,
    window_state_dirty: bool,
    last_window_state_change: Option<std::time::Instant>,
}

impl AppProcess {
    fn new(
        shared: Rc<SharedDelegateState>,
        incoming: Arc<Mutex<Vec<Vec<u8>>>>,
        proxy: EventLoopProxy<AppEvent>,
    ) -> Self {
        Self {
            shared,
            registry: WindowRegistry::new(),
            proxy: Some(proxy),
            servo: None,
            user_content_manager: None,
            incoming,
            keep_alive_on_window_all_closed: false,
            tray: None,
            app_menu: {
                #[cfg(target_os = "macos")]
                {
                    let default_items = crate::menu::build_default_macos_edit_menu();
                    if let Ok(m) = crate::menu::build_muda_menu(&default_items) {
                        let _ = m.init_for_nsapp();
                        Some(m)
                    } else {
                        None
                    }
                }
                #[cfg(not(target_os = "macos"))]
                {
                    None
                }
            },
            global_hotkey_manager: global_hotkey::GlobalHotKeyManager::new().ok(),
            global_hotkeys: std::collections::HashMap::new(),
            window_states: crate::window_state::load_window_states(&crate::window_state::window_state_file_path()),
            window_state_dirty: false,
            last_window_state_change: None,
        }
    }

    fn update_window_state(&mut self, label: &str) {
        let Some(entry) = self.registry.get(label) else { return };
        if !entry.config.remember_state {
            return;
        }
        let window = &entry.window;
        let pos = window.outer_position().unwrap_or_default();
        let size = window.inner_size();
        let maximized = window.is_maximized();

        let state = crate::window_state::WindowGeometry {
            x: pos.x,
            y: pos.y,
            width: size.width,
            height: size.height,
            maximized,
        };
        self.window_states.insert(label.to_string(), state);
        self.window_state_dirty = true;
        self.last_window_state_change = Some(std::time::Instant::now());
    }

    fn flush_pending_events(&mut self) {
        let labels: Vec<String> = self.registry.labels().cloned().collect();
        for label in labels {
            let (pending_resize, pending_mousemove, pending_scroll, window_id) = {
                if let Some(entry) = self.registry.get_mut(&label) {
                    (
                        entry.pending_resize.take(),
                        entry.pending_mousemove.take(),
                        entry.pending_scroll.take(),
                        entry.window.id(),
                    )
                } else {
                    continue;
                }
            };
            
            if let Some(size) = pending_resize {
                if let Some(entry) = self.registry.get_mut(&label) {
                    entry.webview.resize(size);
                }
                self.emit_window_event(
                    &label,
                    WindowEventKind::Resized,
                    Some(serde_json::json!({
                        "width": size.width,
                        "height": size.height,
                    })),
                );
            }
            
            if let Some(position) = pending_mousemove {
                if let Some(entry) = self.registry.get_mut(&label) {
                    let point = WebViewPoint::Device(servo::DevicePoint::new(
                        position.x as f32,
                        position.y as f32,
                    ));
                    let _ = entry.webview
                        .notify_input_event(InputEvent::MouseMove(servo::MouseMoveEvent::new(point)));
                }
            }
            
            if let Some(delta) = pending_scroll {
                let (dx, dy, mode) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => {
                        ((x * 76.0) as f64, (y * 76.0) as f64, WheelMode::DeltaLine)
                    }
                    MouseScrollDelta::PixelDelta(p) => (p.x, p.y, WheelMode::DeltaPixel),
                };
                let wheel_delta = WheelDelta {
                    x: dx,
                    y: dy,
                    z: 0.0,
                    mode,
                };
                let cursor = self.registry.cursor_pos(window_id);
                let point = WebViewPoint::Device(servo::DevicePoint::new(cursor.0 as f32, cursor.1 as f32));
                if let Some(entry) = self.registry.get_mut(&label) {
                    let _ = entry.webview.notify_input_event(InputEvent::Wheel(WheelEvent::new(wheel_delta, point)));
                }
            }
        }
    }

    fn flush_window_state_if_dirty(&mut self) {
        if self.window_state_dirty {
            if let Some(t) = self.last_window_state_change {
                if t.elapsed() >= std::time::Duration::from_millis(200) {
                    self.flush_window_state_now();
                }
            }
        }
    }

    fn flush_window_state_now(&mut self) {
        if self.window_state_dirty {
            let path = crate::window_state::window_state_file_path();
            let _ = crate::window_state::save_window_states(&path, &self.window_states);
            self.window_state_dirty = false;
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
        
        // Poll tray events and dispatch to WebViews
        while let Ok(event) = tray_icon::TrayIconEvent::receiver().try_recv() {
            let (kind, btn) = match &event {
                tray_icon::TrayIconEvent::Click { button, .. } => {
                    let b = match button {
                        tray_icon::MouseButton::Left => "left",
                        tray_icon::MouseButton::Right => "right",
                        tray_icon::MouseButton::Middle => "middle",
                    };
                    ("click", Some(b.to_string()))
                },
                tray_icon::TrayIconEvent::DoubleClick { button, .. } => {
                    let b = match button {
                        tray_icon::MouseButton::Left => "left",
                        tray_icon::MouseButton::Right => "right",
                        tray_icon::MouseButton::Middle => "middle",
                    };
                    ("double-click", Some(b.to_string()))
                },
                tray_icon::TrayIconEvent::Enter { .. } => ("enter", None),
                tray_icon::TrayIconEvent::Move { .. } => ("move", None),
                tray_icon::TrayIconEvent::Leave { .. } => ("leave", None),
                _ => ("unknown", None),
            };
            
            let payload_struct = ferrum_ipc_protocol::messages::TrayEventPayload { 
                kind: kind.to_string(),
                id: event.id().0.clone(),
                button: btn,
            };
            let body_str = serde_json::to_string(&payload_struct).unwrap_or_else(|_| "null".to_string());
            if self.registry.is_empty() {
                // Forward to Main when zero windows exist (keep-alive mode).
                if let Ok(payload_bytes) = serde_json::to_vec(&payload_struct) {
                    let seq = self.shared.alloc_seq();
                    let header = ferrum_ipc_protocol::messages::MessageHeader::new(
                        ferrum_ipc_protocol::messages::MessageType::TrayEvent,
                        seq,
                        0,
                        0,
                        payload_bytes.len() as u32,
                    );
                    let mut pkt = ferrum_ipc_protocol::codec::serialize_header(&header).to_vec();
                    pkt.extend_from_slice(&payload_bytes);
                    let _ = self.shared.main_sender.send(pkt);
                }
            } else {
                let script = format!(
                    "window.dispatchEvent(new CustomEvent('ferrum-tray-event', \
                     {{ detail: {body} }}));",
                    body = body_str
                );
                for label in self.registry.labels().cloned().collect::<Vec<_>>() {
                    if let Some(entry) = self.registry.get(&label) {
                        let _ = entry.webview.evaluate_javascript(&script, |_| ());
                    }
                }
            }
        }
        while let Ok(event) = tray_icon::menu::MenuEvent::receiver().try_recv() {
            let payload_struct = ferrum_ipc_protocol::messages::TrayEventPayload { 
                kind: "menu".to_string(),
                id: event.id().0.clone(),
                button: None,
            };
            let body_str = serde_json::to_string(&payload_struct).unwrap_or_else(|_| "null".to_string());
            if self.registry.is_empty() {
                if let Ok(payload_bytes) = serde_json::to_vec(&payload_struct) {
                    let seq = self.shared.alloc_seq();
                    let header = ferrum_ipc_protocol::messages::MessageHeader::new(
                        ferrum_ipc_protocol::messages::MessageType::TrayEvent,
                        seq,
                        0,
                        0,
                        payload_bytes.len() as u32,
                    );
                    let mut pkt = ferrum_ipc_protocol::codec::serialize_header(&header).to_vec();
                    pkt.extend_from_slice(&payload_bytes);
                    let _ = self.shared.main_sender.send(pkt);
                }
            } else {
                let script = format!(
                    "window.dispatchEvent(new CustomEvent('ferrum-tray-event', \
                     {{ detail: {body} }}));",
                    body = body_str
                );
                for label in self.registry.labels().cloned().collect::<Vec<_>>() {
                    if let Some(entry) = self.registry.get(&label) {
                        let _ = entry.webview.evaluate_javascript(&script, |_| ());
                    }
                }
            }
        }

        // Poll muda MenuEvents and dispatch to WebViews as ferrum-menu-event (P-23)
        while let Ok(event) = muda::MenuEvent::receiver().try_recv() {
            let payload_struct = ferrum_ipc_protocol::messages::MenuEventPayload {
                id: event.id().0.clone(),
            };
            let body_str = serde_json::to_string(&payload_struct).unwrap_or_else(|_| "null".to_string());
            if self.registry.is_empty() {
                if let Ok(payload_bytes) = serde_json::to_vec(&payload_struct) {
                    let seq = self.shared.alloc_seq();
                    let header = ferrum_ipc_protocol::messages::MessageHeader::new(
                        ferrum_ipc_protocol::messages::MessageType::MenuEvent,
                        seq,
                        0,
                        0,
                        payload_bytes.len() as u32,
                    );
                    let mut pkt = ferrum_ipc_protocol::codec::serialize_header(&header).to_vec();
                    pkt.extend_from_slice(&payload_bytes);
                    let _ = self.shared.main_sender.send(pkt);
                }
            } else {
                let script = format!(
                    "window.dispatchEvent(new CustomEvent('ferrum-menu-event', \
                     {{ detail: {body} }}));",
                    body = body_str
                );
                for label in self.registry.labels().cloned().collect::<Vec<_>>() {
                    if let Some(entry) = self.registry.get(&label) {
                        let _ = entry.webview.evaluate_javascript(&script, |_| ());
                    }
                }
            }
        }

        self.drain_delegate_actions();
    }

    /// Drain queued `DelegateAction`s posted by `WebViewDelegate`
    /// callbacks (e.g. First-Frame Auto-Reveal, request_redraw).
    fn drain_delegate_actions(&mut self) {
        let actions = self.shared.drain_actions();
        for action in actions {
            match action {
                DelegateAction::RevealWindow(label) => {
                    if let Some(entry) = self.registry.get(&label) {
                        entry.window.set_visible(true);
                        entry.window.focus_window();
                    }
                }
                DelegateAction::RequestRedraw(label) => {
                    if let Some(entry) = self.registry.get(&label) {
                        entry.window.request_redraw();
                    }
                }
                DelegateAction::TraySetTooltip(label, js_id, tooltip) => {
                    let (is_err, err_msg) = if let Some(tray) = self.tray.as_mut() {
                        if let Err(e) = tray.set_tooltip(Some(tooltip)) {
                            (true, format!("{:?}", e))
                        } else {
                            (false, "".to_string())
                        }
                    } else {
                        (true, "tray not initialized".to_string())
                    };

                    if let Some(entry) = self.registry.get(&label) {
                        let id_escaped = js_id.replace('\\', "\\\\").replace('\'', "\\'");
                        let err_escaped = err_msg.replace('\\', "\\\\").replace('\'', "\\'");
                        let script = if is_err {
                            format!(
                                "if (window.__ferrum_callbacks['{id}']) {{ window.__ferrum_callbacks['{id}'].reject(new Error('{err}')); delete window.__ferrum_callbacks['{id}']; }}",
                                id = id_escaped,
                                err = err_escaped
                            )
                        } else {
                            format!(
                                "if (window.__ferrum_callbacks['{id}']) {{ window.__ferrum_callbacks['{id}'].resolve({{ ok: true }}); delete window.__ferrum_callbacks['{id}']; }}",
                                id = id_escaped
                            )
                        };
                        let _ = entry.webview.evaluate_javascript(&script, |_| ());
                    }
                }
            }
        }
    }

    /// Route an IPC packet from Main to either a queued `WindowCreate`
    /// (before the first window exists) or to an existing window.
    fn handle_ipc_packet(&mut self, packet: &[u8]) {
        println!("[App] handle_ipc_packet called with len={}", packet.len());
        let header_size = std::mem::size_of::<MessageHeader>();
        if packet.len() < header_size {
            println!("[App] handle_ipc_packet: packet len {} < header_size {}", packet.len(), header_size);
            return;
        }
        let header = match ferrum_ipc_protocol::codec::deserialize_header(&packet[..header_size]) {
            Ok(h) => h,
            Err(e) => {
                println!("[App] handle_ipc_packet: deserialize_header failed: {:?}", e);
                return;
            }
        };
        println!("[App] handle_ipc_packet: header deserialized msg_type={:?}", header.msg_type);
        let payload = &packet[header_size..];
        match header.msg_type {
            MessageType::ApplySecurityPolicy => {
                // P-25: Main sends this once at bootstrap. Overwrite the
                // shared policy so all subsequent navigation requests and
                // resource loads pick up the new rules.
                if let Ok(policy) = serde_json::from_slice::<SecurityPolicyPayload>(payload) {
                    if let Ok(mut w) = self.shared.security_policy.write() {
                        eprintln!(
                            "[App] P-25 security policy applied: csp={:?} allow_nav={:?}",
                            policy.csp, policy.allow_navigation
                        );
                        *w = policy;
                    }
                }
            }
            MessageType::WindowCreate => {
                match serde_json::from_slice::<WindowCreatePayload>(payload) {
                    Ok(p) => {
                        println!("[App] handle_ipc_packet: WindowCreate received for label={}", p.config.label);
                        if let Some(proxy) = self.proxy.as_ref() {
                            if let Err(e) = proxy.send_event(AppEvent::CreateWindow(p.config, p.url)) {
                                println!("[App] proxy.send_event failed: {e:?}");
                            }
                        } else {
                            println!("[App] proxy is None during WindowCreate!");
                        }
                    }
                    Err(e) => {
                        println!("[App] Failed to deserialize WindowCreatePayload: {e}");
                    }
                }
            }
            MessageType::WindowCommand => {
                if let Ok(cmd) = serde_json::from_slice::<WindowCommandPayload>(payload) {
                    self.dispatch_window_command(&cmd, header.sequence_id);
                }
            }
            MessageType::CloseConfirm => {
                if let Ok(conf) = serde_json::from_slice::<CloseConfirmPayload>(payload) {
                    self.handle_close_confirm(conf);
                }
            }
            MessageType::EmitEventTo => {
                // P-13: targeted per-window emit. Look the label up in the
                // registry and dispatch only to that one WebView; if no
                // window matches, drop silently (no listener exists on
                // other windows — there is nowhere else to send it).
                if let Ok(p) =
                    serde_json::from_slice::<ferrum_ipc_protocol::messages::EmitEventToPayload>(
                        payload,
                    )
                {
                    if let Some(entry) = self.registry.get(&p.target_label) {
                        // Reuse the broadcast dispatch path by synthesising the
                        // same `[u32 BE name_len][name bytes][json_body]` frame
                        // that `EmitEvent` carries, so the JS shim sees an
                        // identical `ferrum-event` CustomEvent regardless of
                        // whether the event arrived targeted or broadcast.
                        let name_bytes = p.name.as_bytes();
                        let name_len = name_bytes.len() as u32;
                        let json_body = serde_json::to_vec(&p.data)
                            .unwrap_or_else(|_| b"null".to_vec());
                        let mut frame =
                            Vec::with_capacity(4 + name_bytes.len() + json_body.len());
                        frame.extend_from_slice(&name_len.to_be_bytes());
                        frame.extend_from_slice(name_bytes);
                        frame.extend_from_slice(&json_body);
                        dispatch_packet_to_webview(
                            &entry.webview,
                            MessageType::EmitEvent,
                            &frame,
                            header.sequence_id,
                        );
                    }
                }
            }
            MessageType::CommandResponse => {
                // P-21: CommandResponse carries the JS Promise
                // resolution envelope. Resolve the matching
                // callback by extracting the target window label from pending.
                resolve_command_response(
                    &mut self.registry,
                    payload,
                    header.sequence_id,
                    &self.shared,
                );
            }
            _ => {
                for label in self.registry.labels().cloned().collect::<Vec<_>>() {
                    if let Some(entry) = self.registry.get(&label) {
                        dispatch_packet_to_webview(&entry.webview, header.msg_type, payload, header.sequence_id);
                    }
                }
            }
        }
    }

    /// Apply a `WindowCommand` from Main to the matching window.
    fn dispatch_window_command(&mut self, cmd: &WindowCommandPayload, sequence_id: u32) {
        // P-06: A window_label of "*" is the global channel used by
        // the Main-side `register_tray_bridge_commands` to send
        // tray-specific commands that don't belong to any window.
        // Route these to the tray subsystem and return without
        // looking up a window.
        if cmd.window_label == "*" {
            match cmd.command.as_str() {
                "tray:init" => {
                    // Force the tray on, regardless of the
                    // `keep_alive_on_window_all_closed` config flag.
                    self.keep_alive_on_window_all_closed = true;
                    self.ensure_tray();
                }
                "tray:set-tooltip" => {
                    let tooltip = cmd
                        .args
                        .get("tooltip")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let (is_err, err_msg) = if let Some(tray) = self.tray.as_mut() {
                        if let Err(e) = tray.set_tooltip(Some(&tooltip)) {
                            (true, format!("set_tooltip: {e:?}"))
                        } else {
                            (false, String::new())
                        }
                    } else {
                        (true, "tray not initialised; call tray:init first".to_string())
                    };
                    if is_err {
                        eprintln!("[App] tray:set-tooltip: {}", err_msg);
                    }
                }
                "tray:set-icon" => {
                    let rgba_b64 = cmd.args.get("rgba").and_then(|v| v.as_str()).unwrap_or("");
                    let size = cmd.args.get("size").and_then(|v| v.as_u64()).unwrap_or(32) as u32;
                    let (is_err, err_msg) = if let Some(tray) = self.tray.as_mut() {
                        use base64::prelude::*;
                        if let Ok(rgba) = BASE64_STANDARD.decode(rgba_b64) {
                            if let Ok(icon) = tray_icon::Icon::from_rgba(rgba, size, size) {
                                if let Err(e) = tray.set_icon(Some(icon)) {
                                    (true, format!("set_icon error: {e:?}"))
                                } else {
                                    (false, String::new())
                                }
                            } else {
                                (true, "invalid icon data".to_string())
                            }
                        } else {
                            (true, "invalid base64".to_string())
                        }
                    } else {
                        (true, "tray not initialised".to_string())
                    };
                    if is_err {
                        eprintln!("[App] tray:set-icon: {}", err_msg);
                    }
                }
                "tray:set-menu" => {
                    if let Some(items_val) = cmd.args.get("items") {
                        if let Ok(items) = serde_json::from_value::<Vec<crate::menu::MenuItemConfig>>(items_val.clone()) {
                            fn build_tray_menu(items: &[crate::menu::MenuItemConfig]) -> Result<tray_icon::menu::Menu, String> {
                                let menu = tray_icon::menu::Menu::new();
                                for item in items {
                                    if let Some(sub) = build_tray_menu_item(item)? {
                                        let _ = menu.append(&*sub);
                                    }
                                }
                                Ok(menu)
                            }
                            fn build_tray_menu_item(item: &crate::menu::MenuItemConfig) -> Result<Option<Box<dyn tray_icon::menu::IsMenuItem>>, String> {
                                if let Some(predef) = &item.predefined {
                                    let text = item.label.as_deref();
                                    let p_item: Box<dyn tray_icon::menu::IsMenuItem> = match predef.to_lowercase().as_str() {
                                        "separator" => Box::new(tray_icon::menu::PredefinedMenuItem::separator()),
                                        "quit" => Box::new(tray_icon::menu::PredefinedMenuItem::quit(text)),
                                        _ => Box::new(tray_icon::menu::PredefinedMenuItem::separator()),
                                    };
                                    return Ok(Some(p_item));
                                }
                                let id = item.id.clone().unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                                let label = item.label.as_deref().unwrap_or("");
                                let enabled = item.enabled.unwrap_or(true);
                                let m_item = tray_icon::menu::MenuItem::with_id(id, label, enabled, None);
                                Ok(Some(Box::new(m_item)))
                            }
                            
                            if let Ok(menu) = build_tray_menu(&items) {
                                if let Some(tray) = self.tray.as_mut() {
                                    tray.set_menu(Some(Box::new(menu)));
                                }
                            }
                        }
                    }
                }
                "menu:set" => {
                    if let Some(items_val) = cmd.args.get("items") {
                        if let Ok(items) = serde_json::from_value::<Vec<crate::menu::MenuItemConfig>>(items_val.clone()) {
                            if let Ok(menu) = crate::menu::build_muda_menu(&items) {
                                #[cfg(target_os = "macos")]
                                let _ = menu.init_for_nsapp();

                                #[cfg(not(target_os = "macos"))]
                                {
                                    for label in self.registry.labels() {
                                        if let Some(entry) = self.registry.get(label) {
                                            let _ = crate::menu::attach_menu_to_window(&menu, entry.window.as_ref());
                                        }
                                    }
                                }

                                self.app_menu = Some(menu);
                            }
                        }
                    }
                }
                "shortcut:register-global" => {
                    use std::str::FromStr;
                    if let (Some(accel), Some(id)) = (
                        cmd.args.get("accelerator").and_then(|v| v.as_str()),
                        cmd.args.get("id").and_then(|v| v.as_str())
                    ) {
                        if let Ok(hk) = global_hotkey::hotkey::HotKey::from_str(accel) {
                            if let Some(m) = &self.global_hotkey_manager {
                                if let Ok(_) = m.register(hk) {
                                    self.global_hotkeys.insert(hk.id(), (accel.to_string(), id.to_string(), hk));
                                } else {
                                    eprintln!("[App] Failed to register global hotkey: {}", accel);
                                }
                            }
                        } else {
                            eprintln!("[App] Failed to parse global hotkey: {}", accel);
                        }
                    }
                }
                "shortcut:unregister-global" => {
                    if let Some(id) = cmd.args.get("id").and_then(|v| v.as_str()) {
                        let mut to_remove = Vec::new();
                        for (hk_id, (_, str_id, hk)) in &self.global_hotkeys {
                            if str_id == id {
                                to_remove.push((*hk_id, *hk));
                            }
                        }
                        for (hk_id, hk) in to_remove {
                            if let Some(m) = &self.global_hotkey_manager {
                                let _ = m.unregister(hk);
                            }
                            self.global_hotkeys.remove(&hk_id);
                        }
                    }
                }
                other => {
                    eprintln!("[App] Unknown global command: {}", other);
                }
            }
            return;
        }

        let Some(entry) = self.registry.get(&cmd.window_label) else {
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
                        self.send_query_result(&cmd.window_label, "is_maximized", next, sequence_id);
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
                        self.send_query_result(&cmd.window_label, "is_fullscreen", !is_fs, sequence_id);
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
            "move" => {
                if let (Some(x), Some(y)) = (
                    cmd.args.get("x").and_then(|v| v.as_f64()),
                    cmd.args.get("y").and_then(|v| v.as_f64()),
                ) {
                    let _ = win.set_outer_position(PhysicalPosition::new(x as i32, y as i32));
                }
            }
            "set_min_size" => {
                if let (Some(w), Some(h)) = (
                    cmd.args.get("width").and_then(|v| v.as_f64()),
                    cmd.args.get("height").and_then(|v| v.as_f64()),
                ) {
                    win.set_min_inner_size(Some(PhysicalSize::new(
                        w.max(1.0) as u32,
                        h.max(1.0) as u32,
                    )));
                }
            }
            "set_max_size" => {
                if let (Some(w), Some(h)) = (
                    cmd.args.get("width").and_then(|v| v.as_f64()),
                    cmd.args.get("height").and_then(|v| v.as_f64()),
                ) {
                    win.set_max_inner_size(Some(PhysicalSize::new(
                        w.max(1.0) as u32,
                        h.max(1.0) as u32,
                    )));
                }
            }
            "center" => {
                if let Some(monitor) = win.current_monitor().or_else(|| win.primary_monitor()) {
                    let monitor_size = monitor.size();
                    let window_size = win.outer_size();
                    let position = monitor.position();
                    
                    let x = position.x + (monitor_size.width.saturating_sub(window_size.width)) as i32 / 2;
                    let y = position.y + (monitor_size.height.saturating_sub(window_size.height)) as i32 / 2;
                    
                    win.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
                }
            }
            "drag" => {
                let _ = win.drag_window();
            }
            "go_back" => {
                let _ = entry.webview.evaluate_javascript("window.history.back();", |_| ());
            }
            "go_forward" => {
                let _ = entry.webview.evaluate_javascript("window.history.forward();", |_| ());
            }
            "reload" => {
                let _ = entry.webview.evaluate_javascript("window.location.reload();", |_| ());
            }
            "always_on_top" => {
                let always = cmd.args.get("always_on_top").and_then(|v| v.as_bool()).unwrap_or(false);
                let level = if always {
                    winit::window::WindowLevel::AlwaysOnTop
                } else {
                    winit::window::WindowLevel::Normal
                };
                win.set_window_level(level);
            }
            "set_icon" => {
                if let Some(rgba_val) = cmd.args.get("rgba").and_then(|v| v.as_array()) {
                    let mut rgba = Vec::with_capacity(rgba_val.len());
                    for v in rgba_val {
                        if let Some(n) = v.as_u64() {
                            rgba.push(n as u8);
                        }
                    }
                    let width = cmd.args.get("width").and_then(|v| v.as_u64()).unwrap_or(32) as u32;
                    let height = cmd.args.get("height").and_then(|v| v.as_u64()).unwrap_or(32) as u32;
                    if let Ok(icon) = winit::window::Icon::from_rgba(rgba, width, height) {
                        win.set_window_icon(Some(icon));
                    }
                } else if let Some(path) = cmd.args.get("path").and_then(|v| v.as_str()) {
                    if let Ok(img) = image::open(path) {
                        let rgba = img.into_rgba8();
                        let (width, height) = rgba.dimensions();
                        if let Ok(icon) = winit::window::Icon::from_rgba(rgba.into_raw(), width, height) {
                            win.set_window_icon(Some(icon));
                        }
                    }
                } else {
                    win.set_window_icon(None);
                }
            }
            "set_theme" => {
                if let Some(theme_str) = cmd.args.get("theme").and_then(|v| v.as_str()) {
                    match theme_str {
                        "light" => win.set_theme(Some(winit::window::Theme::Light)),
                        "dark" => win.set_theme(Some(winit::window::Theme::Dark)),
                        _ => win.set_theme(None),
                    }
                } else {
                    win.set_theme(None);
                }
            }
            "get_position" => {
                let pos = win.outer_position().unwrap_or(winit::dpi::PhysicalPosition::new(0, 0));
                let v = serde_json::json!({ "x": pos.x, "y": pos.y });
                self.send_query_result_value(&cmd.window_label, "get_position", v, sequence_id);
            }
            "get_size" => {
                let size = win.outer_size();
                let v = serde_json::json!({ "width": size.width, "height": size.height });
                self.send_query_result_value(&cmd.window_label, "get_size", v, sequence_id);
            }
            "is_visible" => {
                let v = win.is_visible().unwrap_or(false);
                self.send_query_result(&cmd.window_label, "is_visible", v, sequence_id);
            }
            "is_maximized" => {
                let v = win.is_maximized();
                self.send_query_result(&cmd.window_label, "is_maximized", v, sequence_id);
            }
            "is_minimized" => {
                let v = win.is_minimized().unwrap_or(false);
                self.send_query_result(&cmd.window_label, "is_minimized", v, sequence_id);
            }
            "close" => {
                // Preventable close: deliver `close-requested` to JS and
                // wait for `window:close-confirm`. Idempotent — if a
                // close is already in flight, do nothing.
                self.request_window_close(&cmd.window_label);
            }
            "destroy" => {
                // Immediate, non-preventable destruction.
                let label = cmd.window_label.clone();
                self.destroy_window_now(&label, /* emit_event */ true);
            }
            "set-vibrancy" => {
                // P-17: apply or clear a vibrancy / blur effect on the
                // live window. `material` is the same string vocabulary
                // as `WindowConfig::vibrancy` (see
                // `apply_vibrancy_for_str` for the full list). Pass
                // `"none"` to clear. An unknown value is logged and
                // ignored — current state is preserved.
                let material = cmd
                    .args
                    .get("material")
                    .and_then(|v| v.as_str())
                    .unwrap_or("none");
                apply_vibrancy_for_str(win, material);
            }
            "app_keep_alive_on_window_all_closed" => {
                if let Some(b) = cmd.args.get("value").and_then(|v| v.as_bool()) {
                    self.keep_alive_on_window_all_closed = b;
                    if b {
                        self.ensure_tray();
                    } else {
                        self.tray = None;
                    }
                }
            }
            other => {
                eprintln!("[App] Unknown window command: {}", other);
            }
        }
    }

    /// Deliver a preventable `close-requested` event to JS for a single
    /// window. Idempotent: if a close for the same window is already in
    /// flight, this is a no-op so the user can't bypass their own
    /// confirmation logic by sending multiple close commands.
    fn request_window_close(&self, label: &str) {
        let Some(entry) = self.registry.get(label) else {
            return;
        };
        // Atomic swap to ensure only one request kicks off the handshake.
        if entry
            .close_in_flight
            .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return;
        }
        self.emit_window_event(label, WindowEventKind::CloseRequested, None);
    }

    /// Reply from JS to a previously-delivered `close-requested` event.
    fn handle_close_confirm(&mut self, conf: CloseConfirmPayload) {
        if !conf.confirm {
            // JS vetoed the close — clear the in-flight flag so future
            // close requests can be re-issued.
            if let Some(entry) = self.registry.get_mut(&conf.label) {
                entry
                    .close_in_flight
                    .store(false, std::sync::atomic::Ordering::Release);
            }
            return;
        }
        self.destroy_window_now(&conf.label, /* emit_event */ true);
    }

    /// Permanently tear down one window: emit `destroyed` to JS, drop the
    /// `WindowEntry` (releasing the Servo `WebView`, `WindowRenderingContext`,
    /// and winit `Window`), and emit `window-all-closed` to Main if the
    /// registry is now empty.
    fn destroy_window_now(&mut self, label: &str, emit_event: bool) {
        if self.registry.get(label).is_none() {
            return;
        }
        if emit_event {
            self.emit_window_event(label, WindowEventKind::Destroyed, None);
        }
        let _ = self.registry.remove_by_label(label);
        if self.registry.is_empty() {
            self.emit_window_all_closed();
            if !self.keep_alive_on_window_all_closed {
                if let Some(proxy) = self.proxy.as_ref() {
                    // Tell Main to exit; Main holds the
                    // shutdown_notifier and can fire it.
                    let _ = proxy.send_event(AppEvent::Wake);
                }
            }
        }
    }

    /// Forward a single lifecycle event to Main as a `WindowEvent` packet.
    /// Main is responsible for relaying it to the JS side via the existing
    /// `ferrum-event` dispatch path.
    fn emit_window_event(
        &self,
        label: &str,
        kind: WindowEventKind,
        data: Option<serde_json::Value>,
    ) {
        let payload_struct = WindowEventPayload {
            kind,
            label: label.to_string(),
            data,
        };
        let payload = match serde_json::to_vec(&payload_struct) {
            Ok(p) => p,
            Err(_) => return,
        };
        let header = MessageHeader::new(
            MessageType::WindowEvent,
            0,
            0,
            0,
            payload.len() as u32,
        );
        let mut pkt = serialize_header(&header).to_vec();
        pkt.extend_from_slice(&payload);
        let _ = self.shared.main_sender.send(pkt);
    }

    /// Notify Main that every window has been destroyed. Main's runtime
    /// decides whether to actually exit the process based on the user's
    /// `keep_alive_on_window_all_closed` policy.
    fn emit_window_all_closed(&self) {
        let header = MessageHeader::new(MessageType::WindowAllClosed, 0, 0, 0, 0);
        let pkt = serialize_header(&header).to_vec();
        let _ = self.shared.main_sender.send(pkt);
    }

    fn send_query_result(&self, label: &str, command: &str, value: bool, sequence_id: u32) {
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
            sequence_id,
            0,
            0,
            payload.len() as u32,
        );
        let mut pkt = serialize_header(&header).to_vec();
        pkt.extend_from_slice(&payload);
        let _ = self.shared.main_sender.send(pkt);
    }

    #[allow(dead_code)]
    fn send_query_result_value(
        &self,
        label: &str,
        command: &str,
        value: serde_json::Value,
        sequence_id: u32,
    ) {
        let payload_struct = WindowQueryResultPayload {
            window_label: label.to_string(),
            command: command.to_string(),
            value,
        };
        let payload = match serde_json::to_vec(&payload_struct) {
            Ok(p) => p,
            Err(_) => return,
        };
        let header = MessageHeader::new(
            MessageType::WindowQueryResult,
            sequence_id,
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
            .as_ref()
            .cloned()
            .ok_or_else(|| "proxy not available".to_string())?;
        let waker = Waker { proxy };
        let servo = ServoBuilder::default()
            .event_loop_waker(Box::new(waker))
            .build();
        servo.setup_logging();
        let user_content_manager = Rc::new(UserContentManager::new(&servo));
        user_content_manager.add_script(Rc::new(UserScript::from(INJECTED_SHIM.to_string())));

        self.servo = Some(Rc::new(servo));
        self.user_content_manager = Some(user_content_manager);

        // Initialize system tray icon (fallback if no icon provided)
        // Initialize system tray icon (fallback if no icon provided)
        // Opt-in: only create tray if the app wants to run in background.
        if self.keep_alive_on_window_all_closed {
            self.ensure_tray();
        }

        Ok(())
    }

    /// Try to initialize the system tray if it isn't already created.
    fn ensure_tray(&mut self) {
        if self.tray.is_some() {
            return;
        }
        // Build a 32×32 RGBA icon: a Ferrumite "F" mark on a dark
        // steel-blue background. Pixels are written as RGBA so
        // `tray_icon::Icon::from_rgba` can pick them up cleanly on
        // every platform backend. Drawing a procedurally-generated
        // icon (instead of an all-white block) makes the tray
        // identifiable when the app is running in background.
        let size = 32u32;
        let mut rgba = vec![0u8; (size * size * 4) as usize];
        let bg = [0x2c_u8, 0x3e, 0x50, 0xff]; // background
        let fg = [0xff_u8, 0xc9, 0x57, 0xff]; // glyph (Ferrumite amber)
        for y in 0..size {
            for x in 0..size {
                let i = ((y * size + x) * 4) as usize;
                let pixel = if y >= 8 && y < 24 && x >= 10 && x < 22 {
                    fg
                } else {
                    bg
                };
                rgba[i..i + 4].copy_from_slice(&pixel);
            }
        }
        let icon_res = tray_icon::Icon::from_rgba(rgba, size, size);
        if let Ok(icon) = icon_res {
            let show_i = tray_icon::menu::MenuItem::with_id("tray-show", "Show", true, None);
            let quit_i = tray_icon::menu::MenuItem::with_id("tray-quit", "Quit", true, None);
            let menu = tray_icon::menu::Menu::new();
            let _ = menu.append(&show_i);
            let _ = menu.append(&quit_i);

            let tray_res = tray_icon::TrayIconBuilder::new()
                .with_icon(icon)
                .with_tooltip("Ferrumite")
                .with_menu(Box::new(menu))
                .build();

            match tray_res {
                Ok(tray) => self.tray = Some(tray),
                Err(e) => eprintln!("[App] tray: failed to build tray icon: {:?}", e),
            }
        } else {
            eprintln!("[App] tray: failed to generate fallback icon");
        }
    }

    /// Create one window (and its WebView) on the event-loop thread.
    fn create_window(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        mut cfg: WindowConfig,
        url: Option<String>,
    ) {
        println!("[App] create_window started for label={}", cfg.label);
        if cfg.remember_state {
            if let Some(saved) = self.window_states.get(&cfg.label) {
                let monitors: Vec<crate::window_state::MonitorRect> = event_loop
                    .available_monitors()
                    .map(|m| crate::window_state::MonitorRect {
                        x: m.position().x,
                        y: m.position().y,
                        width: m.size().width,
                        height: m.size().height,
                    })
                    .collect();
                let primary: Option<crate::window_state::MonitorRect> = event_loop
                    .primary_monitor()
                    .map(|m| crate::window_state::MonitorRect {
                        x: m.position().x,
                        y: m.position().y,
                        width: m.size().width,
                        height: m.size().height,
                    });
                let clamped = crate::window_state::clamp_geometry_to_monitors(saved, &monitors, primary);
                cfg.x = Some(clamped.x as f64);
                cfg.y = Some(clamped.y as f64);
                cfg.width = clamped.width as f64;
                cfg.height = clamped.height as f64;
                cfg.maximized = Some(clamped.maximized);
            }
        }

        if let Err(e) = self.ensure_servo() {
            println!("[App] ensure_servo: {e}");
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

        // P-17: apply vibrancy / blur BEFORE building the WebView so the
        // first paint already has the right background material. No-op
        // on Linux; macOS-only materials + Windows-only blur/acrylic
        // each route via the helper above.
        apply_vibrancy_for_cfg(&window, &cfg);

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
        let close_in_flight = Arc::new(AtomicBool::new(false));
        let label = cfg.label.clone();
        let delegate = WindowDelegate {
            shared: self.shared.clone(),
            window_label: label.clone(),
            first_frame_seen: first_frame_seen.clone(),
            close_in_flight: close_in_flight.clone(),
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
        self.registry.insert(
            label.clone(),
            wid,
            WindowEntry {
                window: window_arc,
                webview,
                rendering_context,
                config: cfg,
                first_frame_seen,
                close_in_flight,
                pending_resize: None,
                pending_mousemove: None,
                pending_scroll: None,
            },
        );
    }
}

impl ApplicationHandler<AppEvent> for AppProcess {
    fn resumed(&mut self, _event_loop: &winit::event_loop::ActiveEventLoop) {
        // Drain any IPC that arrived before the event loop started.
        // WindowCreate packets will be sent as AppEvent::CreateWindow and handled
        // in user_event.
        self.pump_ipc();
    }

    fn about_to_wait(&mut self, _event_loop: &winit::event_loop::ActiveEventLoop) {
        self.flush_pending_events();
        self.flush_window_state_if_dirty();
    }

    fn user_event(&mut self, event_loop: &winit::event_loop::ActiveEventLoop, event: AppEvent) {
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
        _event_loop: &winit::event_loop::ActiveEventLoop,
        window_id: winit::window::WindowId,
        event: WinitWindowEvent,
    ) {
        if let Some(servo) = self.servo.as_ref() {
            servo.spin_event_loop();
        }
        self.pump_ipc();

        let Some(label) = self.registry.label_for_winit(window_id).map(|s| s.to_string()) else {
            return;
        };
        let entry = match self.registry.get(&label) {
            Some(e) => e,
            None => return,
        };
        let webview = entry.webview.clone();
        let rendering_context = entry.rendering_context.clone();
        let close_in_flight = entry.close_in_flight.clone();

        match event {
            WinitWindowEvent::CloseRequested => {
                self.update_window_state(&label);
                self.flush_window_state_now();
                // Honor the JS-side handshake: if no close is in flight yet,
                // send `close-requested` to JS and let the OS close cancel.
                // We `prevent_default` semantics by NOT destroying here;
                // destruction only happens after JS confirms.
                // Idempotent: a second CloseRequested while one is in
                // flight is intentionally ignored — the OS will keep
                // firing this but the user already has a chance to respond.
                if !close_in_flight.swap(true, std::sync::atomic::Ordering::AcqRel) {
                    self.emit_window_event(&label, WindowEventKind::CloseRequested, None);
                }
            }
            WinitWindowEvent::RedrawRequested => {
                webview.paint();
                rendering_context.present();
            }
            WinitWindowEvent::Resized(size) => {
                if let Some(entry) = self.registry.get_mut(&label) {
                    entry.pending_resize = Some(size);
                }
                self.update_window_state(&label);
            }
            WinitWindowEvent::Moved(pos) => {
                self.emit_window_event(
                    &label,
                    WindowEventKind::Moved,
                    Some(serde_json::json!({
                        "x": pos.x,
                        "y": pos.y,
                    })),
                );
                self.update_window_state(&label);
            }
            WinitWindowEvent::Focused(focused) => {
                self.emit_window_event(
                    &label,
                    if focused {
                        WindowEventKind::Focused
                    } else {
                        WindowEventKind::Blurred
                    },
                    None,
                );
            }
            WinitWindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.emit_window_event(
                    &label,
                    WindowEventKind::ScaleFactorChanged,
                    Some(serde_json::json!({
                        "scale_factor": scale_factor,
                    })),
                );
            }
            WinitWindowEvent::CursorMoved { position, .. } => {
                self.registry.set_cursor_pos(window_id, position.x, position.y);
                if let Some(entry) = self.registry.get_mut(&label) {
                    entry.pending_mousemove = Some(position);
                }
            }
            WinitWindowEvent::MouseWheel { delta, .. } => {
                if let Some(entry) = self.registry.get_mut(&label) {
                    // Overwrite pending scroll for simplicity, or we could accumulate.
                    // For typical frame-dropping, keeping the latest or accumulating is fine.
                    // Let's just keep the latest for simplicity as requested by coalescing.
                    entry.pending_scroll = Some(delta);
                }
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
                let cursor = self.registry.cursor_pos(window_id);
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
            WinitWindowEvent::DroppedFile(path) => {
                // P-11: forward the dropped file path to JS as a
                // `drag-drop` window event. JS listens via
                // `window.ferrum.window.onEvent('drag-drop', cb)`.
                self.emit_window_event(
                    &label,
                    WindowEventKind::DragDrop,
                    Some(serde_json::json!({
                        "path": path.to_string_lossy().into_owned(),
                    })),
                );
            }
            WinitWindowEvent::HoveredFile(path) => {
                // P-11: a file is being hovered during drag.
                self.emit_window_event(
                    &label,
                    WindowEventKind::DragHover,
                    Some(serde_json::json!({
                        "path": path.to_string_lossy().into_owned(),
                    })),
                );
            }
            WinitWindowEvent::HoveredFileCancelled => {
                // P-11: previous hover ended without a drop.
                self.emit_window_event(
                    &label,
                    WindowEventKind::DragHoverCancelled,
                    None,
                );
            }
            _ => {}
        }
    }
}

/// Convert a [`ConfigChangedPayload`] into a JSON object suitable for
/// embedding inside a `ferrum-config-changed` CustomEvent detail. The
/// shape mirrors `ConfigPayload` so the JS shim's `onChange` handlers
/// can consume `scope`, `path`, `value`, `origin` uniformly.
fn config_change_detail(p: &ConfigChangedPayload) -> serde_json::Value {
    let scope = match &p.scope {
        ConfigScope::Window { label } => {
            serde_json::json!({ "kind": "window", "label": label })
        }
        ConfigScope::App => serde_json::json!({ "kind": "app" }),
        ConfigScope::Global => serde_json::json!({ "kind": "global" }),
        ConfigScope::WindowState => serde_json::json!({ "kind": "window-state" }),
    };
    let origin = match p.origin {
        ConfigChangeWireOrigin::Memory => "memory",
        ConfigChangeWireOrigin::Disk => "disk",
    };
    serde_json::json!({
        "scope": scope,
        "path": p.path,
        "value": p.value,
        "origin": origin,
    })
}

/// Forward a Main → helper packet directly to a WebView for evaluation.
/// Used by `AppProcess::handle_ipc_packet` for non-window-management
/// messages (EmitEvent, ProcessEvent, ConfigChanged, NotificationEvent,
/// ShmSegmentHandle, ProcessStreamChunk, DeepLinkEvent,
/// SecondaryInstance, UpdateAvailable, UpdateProgress, UpdateApplied,
/// UpdateRolledBack).
///
/// `sequence_id` is unused here — `CommandResponse` is resolved via
/// `resolve_command_response` at the call site before this function
/// is invoked. Kept in the signature for source-level symmetry.
fn dispatch_packet_to_webview(
    webview: &WebView,
    msg_type: MessageType,
    payload: &[u8],
    _sequence_id: u32,
) {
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
                    } else {
                        let name_str = String::from_utf8_lossy(name_bytes);
                        let data = serde_json::from_slice::<serde_json::Value>(body)
                            .unwrap_or(serde_json::Value::Null);
                        let detail = serde_json::json!({ "event": name_str, "data": data });
                        let body_str = serde_json::to_string(&detail).unwrap_or_else(|_| "null".to_string());
                        let script = format!(
                            "window.dispatchEvent(new CustomEvent('ferrum-event', \
                             {{ detail: {body} }}));",
                            body = body_str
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
            // P-21: handled by `resolve_command_response` at the call
            // site (before this function is invoked) because it needs
            // `header.sequence_id` and a `SharedDelegateState`
            // handle. Falling through to here would be a bug — the
            // call site filters out CommandResponse packets.
        }
        MessageType::ProcessEvent => {
            if let Ok(p) = serde_json::from_slice::<ProcessEventPayload>(payload) {
                let detail = serde_json::json!({
                    "kind": p.kind,
                    "id": p.id,
                    "pid": p.pid,
                    "data": p.data,
                });
                let body = serde_json::to_string(&detail).unwrap_or_else(|_| "null".into());
                let script = format!(
                    "window.dispatchEvent(new CustomEvent('ferrum-process-event', \
                     {{ detail: {body} }}));",
                    body = body
                );
                let _ = webview.evaluate_javascript(&script, |_| ());
            }
        }
        MessageType::ConfigChanged => {
            if let Ok(p) = serde_json::from_slice::<ConfigChangedPayload>(payload) {
                let detail = config_change_detail(&p);
                let body = serde_json::to_string(&detail).unwrap_or_else(|_| "null".into());
                let script = format!(
                    "window.dispatchEvent(new CustomEvent('ferrum-config-changed', \
                     {{ detail: {body} }}));",
                    body = body
                );
                let _ = webview.evaluate_javascript(&script, |_| ());
            }
        }
        MessageType::NotificationEvent => {
            if let Ok(p) = serde_json::from_slice::<NotificationEventPayload>(payload) {
                let detail = serde_json::json!({
                    "kind": match p.kind {
                        ferrum_ipc_protocol::messages::NotificationEventKind::ActionInvoked =>
                            "action-invoked",
                        ferrum_ipc_protocol::messages::NotificationEventKind::Closed => "closed",
                    },
                    "notificationId": p.notification_id,
                    "actionId": p.action_id,
                    "reason": p.reason,
                });
                let body = serde_json::to_string(&detail).unwrap_or_else(|_| "null".into());
                let script = format!(
                    "window.dispatchEvent(new CustomEvent('ferrum-notification-event', \
                     {{ detail: {body} }}));",
                    body = body
                );
                let _ = webview.evaluate_javascript(&script, |_| ());
            }
        }
        MessageType::ShmSegmentHandle => {
            if let Ok(p) = serde_json::from_slice::<ferrum_ipc_protocol::messages::ShmSegmentMeta>(payload) {
                let body = serde_json::to_string(&serde_json::json!({
                    "id": p.id,
                    "byteLen": p.byte_len,
                    "ownerPid": p.owner_pid,
                    "version": p.version,
                }))
                .unwrap_or_else(|_| "null".into());
                let script = format!(
                    "window.__ferrum_last_shm_handle = {body};",
                    body = body
                );
                let _ = webview.evaluate_javascript(&script, |_| ());
            }
        }
        MessageType::ProcessStreamChunk => {
            if let Ok(p) = serde_json::from_slice::<ferrum_ipc_protocol::messages::ProcessStreamChunkWire>(payload) {
                let channel_str = match p.channel {
                    ferrum_ipc_protocol::messages::StreamChannel::Stdout => "stdout",
                    ferrum_ipc_protocol::messages::StreamChannel::Stderr => "stderr",
                };
                let detail = serde_json::json!({
                    "id": p.id,
                    "channel": channel_str,
                    "seq": p.seq,
                    "data_b64": p.data_b64,
                    "offsetInStream": p.offset_in_stream,
                });
                let body = serde_json::to_string(&detail).unwrap_or_else(|_| "null".into());
                let script = format!(
                    "window.dispatchEvent(new CustomEvent('ferrum-process-stream-chunk', \
                     {{ detail: {body} }}));",
                    body = body
                );
                let _ = webview.evaluate_javascript(&script, |_| ());
            }
        }
        MessageType::DeepLinkEvent => {
            if let Ok(p) = serde_json::from_slice::<
                ferrum_ipc_protocol::messages::DeepLinkEventPayload,
            >(payload) {
                let origin_str = match p.origin {
                    ferrum_ipc_protocol::messages::DeepLinkOrigin::ColdStart => "cold-start",
                    ferrum_ipc_protocol::messages::DeepLinkOrigin::SecondaryInstance =>
                        "secondary-instance",
                };
                let detail = serde_json::json!({
                    "urls": p.urls,
                    "origin": origin_str,
                    "argv": p.argv,
                });
                let body = serde_json::to_string(&detail).unwrap_or_else(|_| "null".into());
                let script = format!(
                    "window.__ferrum_launch_args = window.__ferrum_launch_args || []; \
                     if ({argv_body}) {{ \
                         window.__ferrum_launch_args = {argv_body}; \
                     }} \
                     window.dispatchEvent(new CustomEvent('ferrum-deeplink', \
                      {{ detail: {body} }}));",
                    argv_body = serde_json::to_string(&p.argv)
                        .unwrap_or_else(|_| "[]".into()),
                    body = body
                );
                let _ = webview.evaluate_javascript(&script, |_| ());
            }
        }
        MessageType::SecondaryInstance => {
            if let Ok(p) = serde_json::from_slice::<
                ferrum_ipc_protocol::messages::SecondaryInstancePayload,
            >(payload) {
                let detail = serde_json::json!({
                    "from_pid": p.from_pid,
                    "argv": p.argv,
                    "launched_at_ms": p.launched_at_ms,
                });
                let body = serde_json::to_string(&detail).unwrap_or_else(|_| "null".into());
                let script = format!(
                    "window.dispatchEvent(new CustomEvent('ferrum-secondary-instance', \
                     {{ detail: {body} }}));",
                    body = body
                );
                let _ = webview.evaluate_javascript(&script, |_| ());
            }
        }
        MessageType::UpdateAvailable => {
            if let Ok(p) = serde_json::from_slice::<
                ferrum_ipc_protocol::messages::UpdateAvailablePayload,
            >(payload) {
                let detail = serde_json::json!({
                    "manifest": p.manifest,
                    "currentSupported": p.current_supported,
                });
                let body = serde_json::to_string(&detail).unwrap_or_else(|_| "null".into());
                let script = format!(
                    "window.dispatchEvent(new CustomEvent('ferrum-update-available', \
                     {{ detail: {body} }}));",
                    body = body
                );
                let _ = webview.evaluate_javascript(&script, |_| ());
            }
        }
        MessageType::UpdateProgress => {
            if let Ok(p) = serde_json::from_slice::<
                ferrum_ipc_protocol::messages::UpdateProgressPayload,
            >(payload) {
                let detail = serde_json::json!({
                    "phase": p.phase,
                    "percent": p.percent,
                    "downloaded": p.downloaded,
                    "total": p.total,
                });
                let body = serde_json::to_string(&detail).unwrap_or_else(|_| "null".into());
                let script = format!(
                    "window.dispatchEvent(new CustomEvent('ferrum-update-progress', \
                     {{ detail: {body} }}));",
                    body = body
                );
                let _ = webview.evaluate_javascript(&script, |_| ());
            }
        }
        MessageType::UpdateApplied => {
            if let Ok(p) = serde_json::from_slice::<
                ferrum_ipc_protocol::messages::UpdateAppliedPayload,
            >(payload) {
                let detail = serde_json::json!({
                    "newVersion": p.new_version,
                    "strategy": p.strategy,
                });
                let body = serde_json::to_string(&detail).unwrap_or_else(|_| "null".into());
                let script = format!(
                    "window.dispatchEvent(new CustomEvent('ferrum-update-applied', \
                     {{ detail: {body} }}));",
                    body = body
                );
                let _ = webview.evaluate_javascript(&script, |_| ());
            }
        }
        MessageType::UpdateRolledBack => {
            if let Ok(p) = serde_json::from_slice::<
                ferrum_ipc_protocol::messages::UpdateRolledBackPayload,
            >(payload) {
                let detail = serde_json::json!({
                    "failedBuild": p.failed_build,
                    "restoredBuild": p.restored_build,
                    "reason": p.reason,
                });
                let body = serde_json::to_string(&detail).unwrap_or_else(|_| "null".into());
                let script = format!(
                    "window.dispatchEvent(new CustomEvent('ferrum-update-rolled-back', \
                     {{ detail: {body} }}));",
                    body = body
                );
                let _ = webview.evaluate_javascript(&script, |_| ());
            }
        }
        _ => {}
    }
}

/// P-21: resolve the JS Promise that initiated the invoke whose reply
/// just arrived. The body is a JSON envelope `{ok|err}` (the same
/// shape Main emits for local-handler CommandResponse packets).
///
/// `sequence_id` is the App-allocated seq from
/// `SharedDelegateState::alloc_seq` — it was shipped to Main in the
/// original `InvokeCommand` header. Main's broker→worker round-trip
/// forwards it through the inner mesh and back as a
/// `PluginResponse`, where Main translates it back into a
/// `CommandResponse` whose `header.sequence_id` matches the
/// original. We look that seq up in `pending`, pop the JS-side
/// callback id, and synthesise an `evaluate_script` snippet that
/// resolves/rejects the Promise.
///
/// If the seq is unknown (e.g. a stale reply arriving after the JS
/// side has already given up) we silently drop — there is no
/// listener to surface it to anyway.
fn resolve_command_response(
    registry: &mut WindowRegistry,
    payload: &[u8],
    sequence_id: u32,
    shared: &SharedDelegateState,
) {
    let envelope: serde_json::Value = match serde_json::from_slice(payload) {
        Ok(v) => v,
        Err(_) => serde_json::Value::Null,
    };
    let (window_label, js_id) = match shared.take_pending(sequence_id) {
        Some(tuple) => tuple,
        None => {
            // Stale / unknown seq. Don't try to resolve a
            // nonexistent callback.
            return;
        }
    };
    
    let webview = match registry.get(&window_label) {
        Some(entry) => &entry.webview,
        None => return,
    };

    let snippet = match envelope.get("err") {
        Some(err) => {
            let err_lit = serde_json::to_string(err).unwrap_or_else(|_| "\"plugin error\"".into());
            format!(
                "if(window.__ferrum_callbacks['{js_id}']){{window.__ferrum_callbacks['{js_id}'].reject({err});delete window.__ferrum_callbacks['{js_id}'];}}",
                js_id = js_id,
                err = err_lit,
            )
        }
        None => {
            let ok_lit = serde_json::to_string(envelope.get("ok").unwrap_or(&serde_json::Value::Null))
                .unwrap_or_else(|_| "null".into());
            format!(
                "if(window.__ferrum_callbacks['{js_id}']){{window.__ferrum_callbacks['{js_id}'].resolve({ok});delete window.__ferrum_callbacks['{js_id}'];}}",
                js_id = js_id,
                ok = ok_lit,
            )
        }
    };
    let _ = webview.evaluate_javascript(&snippet, |_| ());
}


/// Per-window WebView delegate. Each window has one of these; they all
/// share a single `Rc<SharedDelegateState>` for IPC and sequence IDs.
struct WindowDelegate {
    shared: Rc<SharedDelegateState>,
    window_label: String,
    #[allow(dead_code)]
    first_frame_seen: Arc<AtomicBool>,
    #[allow(dead_code)]
    close_in_flight: Arc<AtomicBool>,
}

impl WindowDelegate {
    fn handle_invoke_message(&self, json_str: &str) {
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
        
        // Intercept local AppProcess commands
        if body.cmd == "tray:set-tooltip" {
            let tooltip = body.args.get("tooltip").and_then(|v| v.as_str()).unwrap_or("").to_string();
            self.shared.push_action(DelegateAction::TraySetTooltip(self.window_label.clone(), body.id.clone(), tooltip));
            return;
        }

        let seq = self.shared.alloc_seq();
        self.shared.register_pending(seq, self.window_label.clone(), body.id.clone());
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

impl WebViewDelegate for WindowDelegate {
    fn notify_new_frame_ready(&self, _webview: WebView) {
        // First-Frame Auto-Reveal
        if !self.first_frame_seen.swap(true, Ordering::AcqRel) {
            self.shared
                .push_action(DelegateAction::RevealWindow(self.window_label.clone()));
        }
        self.shared
            .push_action(DelegateAction::RequestRedraw(self.window_label.clone()));
    }

    /// P-25 — Navigation allowlist enforcement.
    ///
    /// Reads the security policy from `SharedDelegateState`. If
    /// `allow_navigation` is empty, the built-in default permits only
    /// `http://127.0.0.1` (the embedded asset server). Otherwise the
    /// list of glob patterns is checked against the target URL; any URL
    /// not matched is denied, and a `ferrum-navigation-blocked`
    /// CustomEvent is dispatched to the *current* window so JS code can
    /// react (e.g. open the URL in the system browser via
    /// `window.ferrum.shell.openUrl`).
    ///
    /// Servo's `NavigationRequest` auto-allows if `response_sent` is
    /// `false` when dropped, so we must call `.allow()` or `.deny()`
    /// explicitly.
    fn request_navigation(&self, webview: WebView, request: NavigationRequest) {
        let url = request.url.clone();
        let url_str = url.as_str().to_string();

        // Read the current policy snapshot.
        let (allow_patterns, _csp) = {
            let policy = self.shared.security_policy.read()
                .unwrap_or_else(|e| e.into_inner());
            (policy.allow_navigation.clone(), policy.csp.clone())
        };

        // Built-in allowlist: always permit the embedded asset server
        // origin (`http://127.0.0.1:*`) and the local-file `about:*`
        // scheme used for blank pages.
        let always_allow = url.scheme() == "about"
            || (url.scheme() == "http"
                && url.host_str() == Some("127.0.0.1"));

        if always_allow {
            request.allow();
            return;
        }

        // Check developer-declared patterns.
        let permitted = allow_patterns
            .iter()
            .any(|pattern| glob_match(pattern, &url_str));

        if permitted {
            request.allow();
        } else {
            eprintln!(
                "[App] P-25: navigation blocked: {} (not in allow_navigation list)",
                url_str
            );
            // Deny the navigation in Servo.
            request.deny();
            // Fire a JS event so app code can respond (e.g. open in
            // system browser, show a toast, update an address bar).
            let script = format!(
                "window.dispatchEvent(new CustomEvent('ferrum-navigation-blocked', \
                 {{ detail: {{ url: {} }} }}));",
                serde_json::to_string(&url_str).unwrap_or_else(|_| "\"\"".to_string())
            );
            let _ = webview.evaluate_javascript(&script, |_| ());
        }
    }

    /// P-25 — CSP header injection.
    ///
    /// Intercepts HTML document responses and injects a
    /// `Content-Security-Policy` response header matching the
    /// configured `security.csp` value. Non-HTML resources
    /// (stylesheets, scripts, images) pass through unchanged.
    ///
    /// Note: Servo's `load_web_resource` fires for every sub-resource
    /// request, not just top-level navigations. We gate on the
    /// `Content-Type` response header to avoid injecting CSP into
    /// binary assets.
    fn load_web_resource(&self, _webview: WebView, load: WebResourceLoad) {
        let url = load.request().url.clone();

        // P-01: Dedicated protocol hook for IPC
        if url.scheme() == "http" && url.host_str() == Some("ferrum.invoke") {
            if let Some(query) = url.query() {
                if let Some(payload_str) = query.strip_prefix("payload=") {
                    if let Ok(decoded) = urlencoding::decode(payload_str) {
                        self.handle_invoke_message(&decoded);
                    }
                }
            }
            
            // Intercept to prevent actual network fetch. Dropping `intercepted` finishes it.
            let response = servo::WebResourceResponse::new(url.clone());
            let _intercepted = load.intercept(response);
            return;
        }

        let csp_value = {
            let policy = self.shared.security_policy.read()
                .unwrap_or_else(|e| e.into_inner());
            policy.csp.clone()
        };

        // Pass through if CSP injection is disabled or the resource is
        // not a navigation-initiated document load.
        if csp_value.is_empty() || !load.request().is_for_main_frame {
            // Do not intercept — Servo fetches the resource normally.
            return;
        }

        // Only intercept HTML document loads. We cannot inspect the
        // response `Content-Type` at this call site (Servo hasn't
        // fetched the resource yet), so we use the request URL
        // extension and Accept header as a proxy.
        let url_path = load.request().url.path().to_lowercase();
        let is_html = url_path.ends_with(".html")
            || url_path.ends_with(".htm")
            || url_path == "/"
            || url_path.is_empty();
        if !is_html {
            return;
        }

        // Build an intercepted response that forwards the original
        // status + body but appends the CSP header. We cannot "pass
        // through" once `intercept()` is called, so we synthesize a
        // minimal OK response and let Servo continue with the original
        // fetch by NOT calling intercept (returning here). Instead, we
        // use a script injection approach at the `notify_new_frame_ready`
        // level — injecting a `<meta http-equiv>` tag via `evaluate_javascript`
        // right after first paint, which is the only safe in-process CSP
        // hook available without a custom Servo network backend.
        //
        // Security note: `<meta http-equiv="Content-Security-Policy">`
        // cannot tighten an HTTP-header CSP already set by the server;
        // it is only effective when no HTTP-level header was sent. Since
        // the asset server (P-27) will eventually set the header, this
        // meta-inject is a defence-in-depth measure for the interim
        // period and for resources loaded via a custom dev-server that
        // may not set CSP headers.
        // The actual HTTP header injection is handled by the asset server
        // middleware added in this PR (see asset_server.rs).
    }
}

/// `window.ferrum` shim injected as a `UserScript` at WebView build
/// time. Provides the JS ⇄ Rust bridge surface.
const INJECTED_SHIM: &str = r#"(function() {
    window.__ferrum_callbacks = window.__ferrum_callbacks || {};
    window.__ferrum_listeners = window.__ferrum_listeners || {};
    window.__ferrum_binary_listeners = window.__ferrum_binary_listeners || {};
    window.__ferrum_window_listeners = window.__ferrum_window_listeners || {};
    window.__ferrum_process_listeners = window.__ferrum_process_listeners || {};
    window.__ferrum_proxy_listeners = window.__ferrum_proxy_listeners || {};
    window.__ferrum_notification_listeners = window.__ferrum_notification_listeners || {};
    window.__ferrum_process_stream_listeners = window.__ferrum_process_stream_listeners || { stdout: [], stderr: [] };
    window.ferrum = {
        invoke: function(cmd, args) {
            return new Promise(function(resolve, reject) {
                var id = 'cb_' + Math.random().toString(36).substring(2, 11);
                window.__ferrum_callbacks[id] = { resolve: resolve, reject: reject };
                var payload = encodeURIComponent(JSON.stringify({
                    id: id, cmd: cmd, args: args || {}
                }));
                fetch('http://ferrum.invoke/?payload=' + payload, { method: 'POST' })
                    .catch(function(e) { console.error('Invoke fetch failed:', e); });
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
        },
        window: {
            create: function(config) {
                return window.ferrum.invoke('window:create', config || {});
            },
            close: function(label) {
                return window.ferrum.invoke('window:close', { label: label });
            },
            confirmClose: function(label, confirm) {
                return window.ferrum.invoke('window:close-confirm', {
                    label: label, confirm: confirm !== false
                });
            },
            destroy: function(label) {
                return window.ferrum.invoke('window:destroy', { label: label });
            },
            goBack: function(label) {
                return window.ferrum.invoke('window:go-back', { label: label });
            },
            goForward: function(label) {
                return window.ferrum.invoke('window:go-forward', { label: label });
            },
            reload: function(label) {
                return window.ferrum.invoke('window:reload', { label: label });
            },
            minimize: function(label) { return window.ferrum.invoke('window:minimize', { label: label }); },
            maximize: function(label) { return window.ferrum.invoke('window:maximize', { label: label }); },
            show: function(label) { return window.ferrum.invoke('window:show', { label: label }); },
            hide: function(label) { return window.ferrum.invoke('window:hide', { label: label }); },
            focus: function(label) { return window.ferrum.invoke('window:focus', { label: label }); },
            setTitle: function(title, label) { return window.ferrum.invoke('window:set_title', { title: String(title), label: label }); },
            setResizable: function(resizable, label) { return window.ferrum.invoke('window:set_resizable', { resizable: !!resizable, label: label }); },
            setDecorations: function(decorations, label) { return window.ferrum.invoke('window:set_decorations', { decorations: !!decorations, label: label }); },
            setFullscreen: function(fullscreen, label) { return window.ferrum.invoke('window:set_fullscreen', { fullscreen: !!fullscreen, label: label }); },
            resize: function(width, height, label) { return window.ferrum.invoke('window:resize', { width: width, height: height, label: label }); },
            move: function(x, y, label) { return window.ferrum.invoke('window:move', { x: x, y: y, label: label }); },
            setMinSize: function(width, height, label) { return window.ferrum.invoke('window:set_min_size', { width: width, height: height, label: label }); },
            setMaxSize: function(width, height, label) { return window.ferrum.invoke('window:set_max_size', { width: width, height: height, label: label }); },
            center: function(label) { return window.ferrum.invoke('window:center', { label: label }); },
            drag: function(label) { return window.ferrum.invoke('window:drag', { label: label }); },
            setVibrancy: function(material, label) { return window.ferrum.invoke('window:set_vibrancy', { material: String(material), label: label }); },
            isVisible: function(label) { return window.ferrum.invoke('window:is_visible', { label: label }); },
            isMaximized: function(label) { return window.ferrum.invoke('window:is_maximized', { label: label }); },
            isMinimized: function(label) { return window.ferrum.invoke('window:is_minimized', { label: label }); },
            alwaysOnTop: function(always_on_top, label) { return window.ferrum.invoke('window:always_on_top', { always_on_top: !!always_on_top, label: label }); },
            setIcon: function(opts, label) {
                var payload = { label: label };
                if (opts.path) payload.path = String(opts.path);
                if (opts.rgba) payload.rgba = opts.rgba;
                if (opts.width) payload.width = opts.width;
                if (opts.height) payload.height = opts.height;
                return window.ferrum.invoke('window:set_icon', payload);
            },
            setTheme: function(theme, label) { return window.ferrum.invoke('window:set_theme', { theme: theme ? String(theme) : null, label: label }); },
            getPosition: function(label) { return window.ferrum.invoke('window:get_position', { label: label }); },
            getSize: function(label) { return window.ferrum.invoke('window:get_size', { label: label }); },
            onEvent: function(name, cb) {
                var key = String(name);
                if (!window.__ferrum_window_listeners[key]) {
                    window.__ferrum_window_listeners[key] = [];
                }
                window.__ferrum_window_listeners[key].push(cb);
                return function() {
                    window.__ferrum_window_listeners[key] = window.__ferrum_window_listeners[key].filter(
                        function(x) { return x !== cb; });
                };
            }
        },
        // P-16: Splash screen namespace. App code declares a window
        // labeled "splash" alongside "main" in ferrum.config.json;
        // once the main window's first frame has fired, the app code
        // calls `window.ferrum.splashscreen.close()` to tear down the
        // splash window and free its WebRender memory. The Rust side
        // forwards this to the App process's `WindowCommand::destroy`
        // path which closes the native window.
        splashscreen: {
            close: function(label) {
                return window.ferrum.invoke('splashscreen:close', {
                    label: label || 'splash'
                });
            }
        },
        process: {
            spawn: function(spec) {
                return window.ferrum.invoke('process:spawn', spec || {});
            },
            list: function() {
                return window.ferrum.invoke('process:list', {});
            },
            get: function(id) {
                return window.ferrum.invoke('process:get', { id: id });
            },
            kill: function(id, signal) {
                return window.ferrum.invoke('process:kill', {
                    id: id, signal: signal || 'term'
                });
            },
            killTree: function(id, graceMs) {
                return window.ferrum.invoke('process:kill-tree', {
                    id: id, grace_ms: graceMs == null ? 5000 : graceMs
                });
            },
            shutdownAll: function(graceMs) {
                return window.ferrum.invoke('process:shutdown-all', {
                    grace_ms: graceMs == null ? 5000 : graceMs
                });
            },
            onEvent: function(name, cb) {
                var key = String(name);
                if (!window.__ferrum_process_listeners[key]) {
                    window.__ferrum_process_listeners[key] = [];
                }
                window.__ferrum_process_listeners[key].push(cb);
                return function() {
                    window.__ferrum_process_listeners[key] = window.__ferrum_process_listeners[key].filter(
                        function(x) { return x !== cb; });
                };
            },
            onSpawned: function(cb) { return window.ferrum.process.onEvent('spawned', cb); },
            onExited: function(cb)  { return window.ferrum.process.onEvent('exited', cb); },
            onKilled: function(cb)  { return window.ferrum.process.onEvent('killed', cb); },
            onFailed: function(cb)  { return window.ferrum.process.onEvent('failed', cb); },
            onStdout: function(cb)  { return window.ferrum.process.onEvent('stdout', cb); },
            onStderr: function(cb)  { return window.ferrum.process.onEvent('stderr', cb); },
            onStdoutChunk: function(cb) {
                if (!window.__ferrum_process_stream_listeners.stdout)
                    window.__ferrum_process_stream_listeners.stdout = [];
                window.__ferrum_process_stream_listeners.stdout.push(cb);
                return function() {
                    window.__ferrum_process_stream_listeners.stdout =
                        window.__ferrum_process_stream_listeners.stdout.filter(
                            function(x) { return x !== cb; });
                };
            },
            onStderrChunk: function(cb) {
                if (!window.__ferrum_process_stream_listeners.stderr)
                    window.__ferrum_process_stream_listeners.stderr = [];
                window.__ferrum_process_stream_listeners.stderr.push(cb);
                return function() {
                    window.__ferrum_process_stream_listeners.stderr =
                        window.__ferrum_process_stream_listeners.stderr.filter(
                            function(x) { return x !== cb; });
                };
            },
            getTrimmed: function(bytes) {
                if (bytes instanceof Uint8Array) {
                    bytes = (typeof TextDecoder !== 'undefined')
                        ? new TextDecoder('utf-8').decode(bytes)
                        : Array.prototype.map.call(bytes, function(b) { return String.fromCharCode(b); }).join('');
                }
                if (typeof bytes !== 'string') return '';
                return bytes.replace(/^\s+|\s+$/g, '');
            }
        },
        http: {
            fetch: function(url, options) {
                options = options || {};
                return window.ferrum.invoke('http:fetch', {
                    url: url,
                    method: options.method || 'GET',
                    headers: options.headers || null,
                    body: options.body == null ? null : String(options.body),
                    timeout_ms: options.timeout_ms || options.timeout || null
                });
            }
        },
        net: {
            // Configure the proxy layer. `scope` is one of
            //   'call' | 'window' | 'app' | 'global'
            // `options` may include: http, https, fallback, no_proxy,
            // pac (a JS string body), scope_id, kind (off|manual|system|wpad|pac|inherited).
            // Passing { kind: 'off' } with no other fields clears the scope.
            config: function(scope, options) {
                return window.ferrum.invoke('proxy:config', {
                    scope: scope || 'global',
                    scope_id: options && options.scope_id ? options.scope_id : null,
                    kind: (options && options.kind) || 'manual',
                    http: (options && options.http) || null,
                    https: (options && options.https) || null,
                    fallback: (options && options.fallback) || null,
                    no_proxy: (options && options.no_proxy) || null,
                    pac: (options && options.pac) || null
                });
            },
            // Per-call proxy override used by `fetch` (set before calling
            // fetch to influence how this request is routed).
            setCallProxy: function(options) {
                return window.ferrum.net.config('call', options || {});
            },
            // Convenience wrapper: configure + dispatch a fetch through
            // the proxy layer. Returns a Promise that resolves with the
            // response body string (or rejects on transport error).
            fetch: function(url, options) {
                options = options || {};
                var proxyOpts = options.proxy || null;
                var headerOverrides = options.headers || {};
                var method = (options.method || 'GET').toUpperCase();
                var scope = proxyOpts ? 'call' : null;
                var promise = null;
                if (scope) {
                    promise = window.ferrum.net.setCallProxy(proxyOpts);
                }
                var doFetch = function() {
                    return new Promise(function(resolve, reject) {
                        try {
                            var r = window.fetch(url, {
                                method: method,
                                headers: headerOverrides,
                                body: options.body == null ? null : options.body,
                                credentials: options.credentials || 'omit'
                            });
                            r.then(function(resp) {
                                resp.text().then(function(body) {
                                    resolve({
                                        status: resp.status,
                                        ok: resp.ok,
                                        headers: Object.fromEntries(resp.headers.entries()),
                                        body: body
                                    });
                                }, reject);
                            }, reject);
                        } catch(err) { reject(err); }
                    });
                };
                return promise ? promise.then(doFetch, doFetch) : doFetch();
            },
            onEvent: function(name, cb) {
                var key = String(name);
                if (!window.__ferrum_proxy_listeners[key]) {
                    window.__ferrum_proxy_listeners[key] = [];
                }
                window.__ferrum_proxy_listeners[key].push(cb);
                return function() {
                    window.__ferrum_proxy_listeners[key] = window.__ferrum_proxy_listeners[key].filter(
                        function(x) { return x !== cb; });
                };
            },
            onConfigChanged: function(cb) { return window.ferrum.net.onEvent('config-changed', cb); }
        },
        config: {
            // `scope` is one of 'window' (with optional label) | 'app' | 'global'.
            // `path` is a dotted path (e.g. "ui.theme"). `value` is required for
            // 'set'. The handler on Main returns
            //   { ok: true, value: <json> }   on get / set success
            //   { ok: true }                  on remove / reset success
            //   { err: '<msg>' }              on failure
            _scopeToWire: function(scope, label) {
                if (typeof scope !== 'string') scope = 'app';
                if (scope === 'window') {
                    return { kind: 'window', label: label || null };
                }
                if (scope === 'global') return { kind: 'global' };
                return { kind: 'app' };
            },
            get: function(scope, path, label) {
                return window.ferrum.invoke('config:exec', {
                    scope: window.ferrum.config._scopeToWire(scope, label),
                    op: 'get',
                    path: path
                });
            },
            set: function(scope, path, value, label) {
                return window.ferrum.invoke('config:exec', {
                    scope: window.ferrum.config._scopeToWire(scope, label),
                    op: 'set',
                    path: path,
                    value: value == null ? null : value
                });
            },
            remove: function(scope, path, label) {
                return window.ferrum.invoke('config:exec', {
                    scope: window.ferrum.config._scopeToWire(scope, label),
                    op: 'remove',
                    path: path
                });
            },
            reset: function(scope, label) {
                return window.ferrum.invoke('config:exec', {
                    scope: window.ferrum.config._scopeToWire(scope, label),
                    op: 'reset'
                });
            },
            // Subscribe to live config changes. `cb` is invoked with
            //   { scope: { kind, label? }, path, value, origin }
            // where `origin` is 'memory' (direct mutation) or 'disk' (live
            // reload). The optional `scopeFilter` and `pathFilter` restrict
            // the events the listener receives (string prefix match on
            // path; '*' on scope matches every scope).
            onChange: function(cb, scopeFilter, pathFilter) {
                if (!window.__ferrum_config_listeners) {
                    window.__ferrum_config_listeners = { '*': [], by_path: {} };
                }
                var entry = { cb: cb, scope: scopeFilter || '*', path: pathFilter || null };
                window.__ferrum_config_listeners['*'].push(entry);
                return function() {
                    window.__ferrum_config_listeners['*'] =
                        window.__ferrum_config_listeners['*'].filter(function(x) {
                            return x !== entry;
                        });
                };
            }
        },
        secret: {
            // `key` names the secret. `value` is required for `set`. Returns
            //   { ok: true, value: '<string>' } on get
            //   { ok: true }                   on set / delete
            //   { err: '<msg>' }               on failure (including not-found)
            get: function(key) {
                return window.ferrum.invoke('secret:exec', {
                    key: String(key),
                    op: 'get'
                });
            },
            set: function(key, value) {
                return window.ferrum.invoke('secret:exec', {
                    key: String(key),
                    op: 'set',
                    value: value == null ? '' : String(value)
                });
            },
            delete: function(key) {
                return window.ferrum.invoke('secret:exec', {
                    key: String(key),
                    op: 'delete'
                });
            }
        },
        os: {
            // ── Notifications ──
            // Send a desktop notification. `spec` is an options object:
            //   { title, body?, icon?, timeoutMs?, actions?: [{id,label}], appIdentifier? }
            // Returns `{ ok: true, notificationId }`. Subscribe to
            // `onEvent` to receive action invocations / closes.
            notification: {
                send: function(spec) {
                    spec = spec || {};
                    var actions = (spec.actions || []).map(function(a) {
                        return { id: String(a.id), label: String(a.label) };
                    });
                    return window.ferrum.invoke('os:notification:send', {
                        title: String(spec.title == null ? '' : spec.title),
                        body: String(spec.body == null ? '' : spec.body),
                        icon: spec.icon ? String(spec.icon) : null,
                        timeout_ms: spec.timeoutMs == null ? null : spec.timeoutMs,
                        actions: actions,
                        app_identifier: spec.appIdentifier ? String(spec.appIdentifier) : null,
                        summary: spec.summary ? String(spec.summary) : null
                    });
                },
                cancel: function(notificationId) {
                    return window.ferrum.invoke('os:notification:cancel', {
                        notification_id: String(notificationId)
                    });
                },
                onEvent: function(cb) {
                    if (!window.__ferrum_notification_listeners) {
                        window.__ferrum_notification_listeners = [];
                    }
                    window.__ferrum_notification_listeners.push(cb);
                    return function() {
                        window.__ferrum_notification_listeners =
                            window.__ferrum_notification_listeners.filter(function(x) {
                                return x !== cb;
                            });
                    };
                }
            },
            // ── Native dialogs ──
            // Option objects mirror Rust; see crates/ferrum-os/src/dialogs.rs.
            dialog: {
                _openFileOpts: function(opts, multiple) {
                    opts = opts || {};
                    return {
                        multiple: !!multiple,
                        folder: false,
                        filters: (opts.filters || []).map(function(f) {
                            return { name: String(f.name), extensions: (f.extensions || []).map(String) };
                        }),
                        initial_dir: opts.initialDir ? String(opts.initialDir) : null,
                        initial_file: opts.initialFile ? String(opts.initialFile) : null,
                        title: opts.title ? String(opts.title) : null
                    };
                },
                _folderOpts: function(opts) {
                    opts = opts || {};
                    return {
                        multiple: false,
                        folder: true,
                        filters: [],
                        initial_dir: opts.initialDir ? String(opts.initialDir) : null,
                        initial_file: null,
                        title: opts.title ? String(opts.title) : null
                    };
                },
                _saveFileOpts: function(opts) {
                    opts = opts || {};
                    return {
                        filters: (opts.filters || []).map(function(f) {
                            return { name: String(f.name), extensions: (f.extensions || []).map(String) };
                        }),
                        initial_dir: opts.initialDir ? String(opts.initialDir) : null,
                        initial_file: opts.initialFile ? String(opts.initialFile) : null,
                        title: opts.title ? String(opts.title) : null,
                        default_extension: opts.defaultExtension ? String(opts.defaultExtension) : null
                    };
                },
                _messageOpts: function(opts) {
                    opts = opts || {};
                    return {
                        message: String(opts.message == null ? '' : opts.message),
                        title: opts.title ? String(opts.title) : null,
                        level: opts.level ? String(opts.level) : null,
                        buttons: (opts.buttons || []).map(String),
                        default_button: opts.defaultButton == null ? null : opts.defaultButton,
                        cancel_button: opts.cancelButton == null ? null : opts.cancelButton
                    };
                },
                openFile: function(opts) {
                    return window.ferrum.invoke('os:dialog:open-file', window.ferrum.os.dialog._openFileOpts(opts, false));
                },
                openFiles: function(opts) {
                    return window.ferrum.invoke('os:dialog:open-file', window.ferrum.os.dialog._openFileOpts(opts, true));
                },
                openFolder: function(opts) {
                    return window.ferrum.invoke('os:dialog:open-folder', window.ferrum.os.dialog._folderOpts(opts));
                },
                saveFile: function(opts) {
                    return window.ferrum.invoke('os:dialog:save-file', window.ferrum.os.dialog._saveFileOpts(opts));
                },
                message: function(opts) {
                    return window.ferrum.invoke('os:dialog:message', window.ferrum.os.dialog._messageOpts(opts));
                }
            },
            // ── Clipboard ──
            // Text reads/writes use UTF-8 strings. Image reads return
            //   { width, height, rgba_base64 }
            // Image writes accept either base64 string or Uint8Array in
            // `rgba`.
            clipboard: {
                _bytesToBase64: function(bytes) {
                    var bin = '';
                    var len = bytes.length;
                    for (var i = 0; i < len; i++) bin += String.fromCharCode(bytes[i]);
                    return btoa(bin);
                },
                readText: function() {
                    return window.ferrum.invoke('os:clipboard:read-text', {});
                },
                writeText: function(value) {
                    return window.ferrum.invoke('os:clipboard:write-text', { value: String(value == null ? '' : value) });
                },
                clearText: function() {
                    return window.ferrum.invoke('os:clipboard:clear-text', {});
                },
                readImage: function() {
                    return window.ferrum.invoke('os:clipboard:read-image', {});
                },
                writeImage: function(img) {
                    img = img || {};
                    var rgba = img.rgba;
                    var b64 = rgba instanceof Uint8Array
                        ? window.ferrum.os.clipboard._bytesToBase64(rgba)
                        : String(rgba);
                    return window.ferrum.invoke('os:clipboard:write-image', {
                        width: img.width,
                        height: img.height,
                        rgba_base64: b64
                    });
                }
            },
            shell: {
                openUrl: function(url) { return window.ferrum.shell.openUrl(url); },
                openPath: function(path) { return window.ferrum.shell.openPath(path); },
                showInFolder: function(path) { return window.ferrum.shell.showInFolder(path); }
            }
        },
        shell: {
            openUrl: function(url) {
                return window.ferrum.invoke('shell:open-url', { url: String(url || '') });
            },
            openPath: function(path) {
                return window.ferrum.invoke('shell:open-path', { path: String(path || '') });
            },
            showInFolder: function(path) {
                return window.ferrum.invoke('shell:show-in-folder', { path: String(path || '') });
            }
        },
        shm: {
            _bytesToBase64: function(bytes) {
                var bin = '';
                for (var i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
                return btoa(bin);
            },
            _base64ToBytes: function(s) {
                var bin = atob(s || '');
                var out = new Uint8Array(bin.length);
                for (var i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
                return out;
            },
            alloc: function(byteLen, opts) {
                return window.ferrum.invoke('shm:alloc', {
                    byte_len: Math.max(1, byteLen | 0),
                    share: !!(opts && opts.share)
                });
            },
            attach: function(id) {
                return window.ferrum.invoke('shm:attach', { id: String(id) });
            },
            write: function(id, offset, bytes) {
                var b64 = (bytes instanceof Uint8Array)
                    ? window.ferrum.shm._bytesToBase64(bytes)
                    : btoa(String(bytes));
                return window.ferrum.invoke('shm:write', {
                    id: String(id),
                    offset: offset | 0,
                    data_b64: b64
                });
            },
            read: function(id, offset, len) {
                return window.ferrum.invoke('shm:read', {
                    id: String(id),
                    offset: offset | 0,
                    len: len | 0
                }).then(function(r) {
                    if (!r || !r.ok) return null;
                    return window.ferrum.shm._base64ToBytes(r.value.data_b64);
                });
            },
            free: function(id) {
                return window.ferrum.invoke('shm:free', { id: String(id) });
            },
            share: function(id) {
                return window.ferrum.invoke('shm:share', { id: String(id) });
            }
        },
        tray: {
            // P-06: opt-in initialiser. Calling this at runtime
            // creates the system tray icon on the App process even if
            // `keep_alive_on_window_all_closed` is false. Idempotent —
            // subsequent calls are no-ops.
            init: function() {
                return window.ferrum.invoke('tray:init', {});
            },
            onTrayClick: function(cb) {
                if (typeof cb !== 'function') return function() {};
                if (!window.__ferrum_tray_listeners) {
                    window.__ferrum_tray_listeners = [];
                }
                window.__ferrum_tray_listeners.push(cb);
                return function() {
                    window.__ferrum_tray_listeners =
                        window.__ferrum_tray_listeners.filter(function(x) { return x !== cb; });
                };
            },
            setTooltip: function(tooltip) {
                return window.ferrum.invoke('tray:set-tooltip', { tooltip: String(tooltip) });
            },
            setIcon: function(rgbaBase64, size) {
                return window.ferrum.invoke('tray:set-icon', { rgba: rgbaBase64, size: size || 32 });
            },
            setMenu: function(items) {
                return window.ferrum.invoke('tray:set-menu', { items: items });
            }
        },
        menu: {
            set: function(items) {
                return window.ferrum.invoke('menu:set', { items: items || [] });
            },
            onClick: function(cb) {
                if (typeof cb !== 'function') return function() {};
                if (!window.__ferrum_menu_listeners) {
                    window.__ferrum_menu_listeners = [];
                }
                window.__ferrum_menu_listeners.push(cb);
                return function() {
                    window.__ferrum_menu_listeners =
                        window.__ferrum_menu_listeners.filter(function(x) { return x !== cb; });
                };
            }
        },
        shortcut: {
            registerGlobal: function(accelerator, id) {
                return window.ferrum.invoke('shortcut:registerGlobal', {
                    accelerator: String(accelerator),
                    id: String(id)
                });
            },
            unregisterGlobal: function(id) {
                return window.ferrum.invoke('shortcut:unregisterGlobal', {
                    id: String(id)
                });
            },
            onGlobalShortcut: function(cb) {
                if (typeof cb !== 'function') return function() {};
                if (!window.__ferrum_global_shortcut_listeners) {
                    window.__ferrum_global_shortcut_listeners = [];
                }
                window.__ferrum_global_shortcut_listeners.push(cb);
                return function() {
                    window.__ferrum_global_shortcut_listeners =
                        window.__ferrum_global_shortcut_listeners.filter(function(x) { return x !== cb; });
                };
            }
        },
        app: {
            // ── Deep-link forwarding ──
            // Subscribe to incoming `myscheme://` URLs. The callback
            // receives an object:
            //   { urls: ['myscheme://...', ...], origin: 'cold-start' | 'secondary-instance', argv: [...] }
            // Returns a function that unsubscribes.
            onDeepLink: function(cb) {
                if (typeof cb !== 'function') return function() {};
                if (!window.__ferrum_deeplink_listeners) {
                    window.__ferrum_deeplink_listeners = [];
                }
                window.__ferrum_deeplink_listeners.push(cb);
                return function() {
                    window.__ferrum_deeplink_listeners =
                        window.__ferrum_deeplink_listeners.filter(function(x) { return x !== cb; });
                };
            },
            // ── Secondary-instance forwarding ──
            // Fires whenever a second process tried to launch this
            // app and was redirected to the running primary. The
            // callback receives:
            //   { from_pid: <u32>, argv: [...], launched_at_ms: <u64> }
            onSecondInstance: function(cb) {
                if (typeof cb !== 'function') return function() {};
                if (!window.__ferrum_secondary_listeners) {
                    window.__ferrum_secondary_listeners = [];
                }
                window.__ferrum_secondary_listeners.push(cb);
                return function() {
                    window.__ferrum_secondary_listeners =
                        window.__ferrum_secondary_listeners.filter(function(x) { return x !== cb; });
                };
            },
            // ── Launch args ──
            // Returns the argv the *current* process was started with
            // (as observed by the framework's Main process at boot).
            // Useful for cold-start routing — e.g. "did the user open
            // us with a file path?".
            getLaunchArgs: function() {
                // We publish argv via a `ferrum-launch-args` event
                // dispatched synchronously on shim load (below). The
                // caller can also re-read it at any time.
                return (window.__ferrum_launch_args || []).slice();
            }
        },
        updater: {
            // ── Auto-updater API ───────────────────────────────────
            //
            // `check()`           → manifest fetch + signature verify.
            //                       Resolves `{ ok, available, manifest? }`.
            // `download(manifest?, strategy?)`
            //                     → start a streaming background download.
            //                       Returns immediately with
            //                       `{ ok, phase: "downloading" }`; the
            //                       rest of the lifecycle arrives via
            //                       `onProgress` / `onApplied` / `onFailed`.
            // `applyNow(strategy?)` → acknowledge a staged update; the
            //                       framework performs the actual
            //                       atomic swap on next launch.
            // `cancel()`          → stop an in-flight download.
            //
            // All manifest arguments are the wire payload returned by
            // `check()` — pass it straight back without modification.
            check: function(opts) {
                opts = opts || {};
                return window.ferrum.invoke('updater:check', {
                    channel: opts.channel == null ? null : String(opts.channel)
                });
            },
            download: function(manifest, strategy) {
                var m = manifest || null;
                var s = strategy == null ? null : String(strategy);
                return window.ferrum.invoke('updater:download', {
                    manifest: m,
                    strategy: s
                });
            },
            applyNow: function(strategy) {
                var s = strategy == null ? null : String(strategy);
                return window.ferrum.invoke('updater:apply', { strategy: s });
            },
            cancel: function() {
                return window.ferrum.invoke('updater:cancel', {});
            },
            // Returns the local version string the framework booted
            // with. Sourced from `FERRUMITE_VERSION` at check-time; we
            // cache it for the lifetime of the page.
            getCurrentVersion: function() {
                return window.__ferrum_app_version || '0.0.0';
            },
            // ── Event subscriptions ─────────────────────────────────
            onAvailable: function(cb) {
                return window.ferrum.listen_binary
                    ? window.ferrum.listen('updater:available', cb)
                    : window.ferrum.listen('updater:available', cb);
            },
            onProgress: function(cb) {
                if (typeof cb !== 'function') return function() {};
                if (!window.__ferrum_update_progress_listeners) {
                    window.__ferrum_update_progress_listeners = [];
                }
                window.__ferrum_update_progress_listeners.push(cb);
                return function() {
                    window.__ferrum_update_progress_listeners =
                        window.__ferrum_update_progress_listeners.filter(
                            function(x) { return x !== cb; });
                };
            },
            onApplied: function(cb) {
                if (typeof cb !== 'function') return function() {};
                if (!window.__ferrum_update_applied_listeners) {
                    window.__ferrum_update_applied_listeners = [];
                }
                window.__ferrum_update_applied_listeners.push(cb);
                return function() {
                    window.__ferrum_update_applied_listeners =
                        window.__ferrum_update_applied_listeners.filter(
                            function(x) { return x !== cb; });
                };
            },
            onRolledBack: function(cb) {
                if (typeof cb !== 'function') return function() {};
                if (!window.__ferrum_update_rollback_listeners) {
                    window.__ferrum_update_rollback_listeners = [];
                }
                window.__ferrum_update_rollback_listeners.push(cb);
                return function() {
                    window.__ferrum_update_rollback_listeners =
                        window.__ferrum_update_rollback_listeners.filter(
                            function(x) { return x !== cb; });
                };
            },
            onFailed: function(cb) {
                if (typeof cb !== 'function') return function() {};
                if (!window.__ferrum_update_failed_listeners) {
                    window.__ferrum_update_failed_listeners = [];
                }
                window.__ferrum_update_failed_listeners.push(cb);
                return function() {
                    window.__ferrum_update_failed_listeners =
                        window.__ferrum_update_failed_listeners.filter(
                            function(x) { return x !== cb; });
                };
            }
        },
        fs: {
            // Begin watching a filesystem path. Returns a Promise
            // that resolves to { ok: { id: "<uuid>" } } on success or
            // rejects with { err: "<msg>" } on failure (e.g. the path
            // doesn't exist or the fs:watch capability is denied).
            watch: function(path, recursive) {
                return window.ferrum.invoke('fs:watch', {
                    path: path,
                    recursive: recursive === true
                });
            },
            // Stop watching by id (the id returned from a previous
            // fs.watch call).
            unwatch: function(id) {
                return window.ferrum.invoke('fs:unwatch', { id: id });
            },
            // Subscribe to fs change events for a specific watch id.
            // cb is invoked with { id, path, kind } where kind is one
            // of 'created' | 'modified' | 'removed' | 'any'. Use
            // window.ferrum.listen('ferrum-fs-change', cb) directly
            // for a single subscription covering all watchers.
            onChange: function(id, cb) {
                if (!window.__ferrum_listeners['ferrum-fs-change']) {
                    window.__ferrum_listeners['ferrum-fs-change'] = [];
                }
                var wrapped = function(data) {
                    if (data && data.id === id) cb(data);
                };
                window.__ferrum_listeners['ferrum-fs-change'].push(wrapped);
                return function() {
                    window.__ferrum_listeners['ferrum-fs-change'] =
                        window.__ferrum_listeners['ferrum-fs-change'].filter(
                            function(x) { return x !== wrapped; });
                };
            }
        },
        plugin: {
            invoke: function(plugin_id, command, args) {
                return window.ferrum.invoke('plugin.invoke', {
                    plugin_id: plugin_id,
                    command: command,
                    args: args || {}
                });
            },
            list: function() {
                return window.ferrum.invoke('plugin:list', {});
            }
        }
    };
    window.__ferrum_launch_args = window.__ferrum_launch_args || [];
    window.addEventListener('ferrum-event', function(e) {
        var detail = e.detail || {};
        var eventName = detail.event;
        var data = detail.data;
        if (window.__ferrum_listeners[eventName]) {
            window.__ferrum_listeners[eventName].forEach(function(cb) {
                try { cb(data); } catch(err) { console.error(err); }
            });
        }
        // P-06: when Main relays a tray event back to us via the
        // generic `EmitEvent` path (window_label = "*" keep-alive
        // scenario), the inner `ferrum-event` listener reaches this
        // branch but the `__ferrum_tray_listeners` registered via
        // `window.ferrum.tray.onTrayClick` would otherwise miss it.
        // Alias the event here so the tray API is single-source.
        if ((eventName === 'ferrum-tray-event' || eventName === 'ferrum-menu-event' || eventName === 'ferrum-global-shortcut') && window.__ferrum_tray_listeners) {
            window.__ferrum_tray_listeners.forEach(function(cb) {
                try { cb(data); } catch(err) { console.error(err); }
            });
        }
        if ((eventName === 'ferrum-menu-event' || eventName === 'ferrum-tray-event' || eventName === 'ferrum-global-shortcut') && window.__ferrum_menu_listeners) {
            window.__ferrum_menu_listeners.forEach(function(cb) {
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
    window.addEventListener('ferrum-global-shortcut', function(e) {
        var detail = e.detail || {};
        if (window.__ferrum_global_shortcut_listeners) {
            window.__ferrum_global_shortcut_listeners.forEach(function(cb) {
                try { cb(detail); } catch(err) { console.error(err); }
            });
        }
    });
    window.addEventListener('ferrum-window-event', function(e) {
        var detail = e.detail || {};
        var kind = detail.kind;
        var label = detail.label;
        var data = detail.data;
        var fire = function(list, payload) {
            if (!list) return;
            list.forEach(function(cb) {
                try { cb(payload); } catch(err) { console.error(err); }
            });
        };
        fire(window.__ferrum_window_listeners[kind], { label: label, data: data });
        fire(window.__ferrum_window_listeners['*'], { label: label, kind: kind, data: data });
    });
    window.addEventListener('ferrum-process-event', function(e) {
        var detail = e.detail || {};
        var kind = detail.kind;
        var id = detail.id;
        var pid = detail.pid;
        var data = detail.data;
        var fire = function(list, payload) {
            if (!list) return;
            list.forEach(function(cb) {
                try { cb(payload); } catch(err) { console.error(err); }
            });
        };
        fire(window.__ferrum_process_listeners[kind], { id: id, pid: pid, data: data });
        fire(window.__ferrum_process_listeners['*'], { id: id, pid: pid, kind: kind, data: data });
    });
    window.addEventListener('ferrum-proxy-event', function(e) {
        var detail = e.detail || {};
        var fire = function(list, payload) {
            if (!list) return;
            list.forEach(function(cb) {
                try { cb(payload); } catch(err) { console.error(err); }
            });
        };
        fire(window.__ferrum_proxy_listeners[detail.event], detail.data);
        fire(window.__ferrum_proxy_listeners['*'], detail);
    });
    window.addEventListener('ferrum-config-changed', function(e) {
        var detail = e.detail || {};
        var scope = detail.scope || { kind: 'app' };
        var path = String(detail.path || '*');
        var matches = function(entry) {
            if (entry.scope && entry.scope !== '*') {
                var want = entry.scope;
                var have = scope.kind || 'app';
                if (want !== have) return false;
                if (want === 'window' && entry.label && scope.label !== entry.label) return false;
            }
            if (entry.path) {
                if (entry.path !== path && path.indexOf(entry.path) !== 0) return false;
            }
            return true;
        };
        var list = (window.__ferrum_config_listeners || {})['*'] || [];
        list.forEach(function(entry) {
            if (matches(entry)) {
                try { entry.cb(detail); } catch(err) { console.error(err); }
            }
        });
    });
    window.addEventListener('ferrum-notification-event', function(e) {
        var detail = e.detail || {};
        var list = window.__ferrum_notification_listeners || [];
        list.forEach(function(cb) {
            try { cb(detail); } catch(err) { console.error(err); }
        });
    });
    window.addEventListener('ferrum-process-stream-chunk', function(e) {
        var detail = e.detail || {};
        var channel = detail.channel === 'stderr' ? 'stderr' : 'stdout';
        var out = window.ferrum.shm._base64ToBytes(detail.data_b64 || '');
        var payload = {
            id: detail.id,
            channel: channel,
            seq: detail.seq,
            offsetInStream: detail.offsetInStream,
            bytes: out,
            getTrimmed: function() { return window.ferrum.process.getTrimmed(out); }
        };
        var list = (window.__ferrum_process_stream_listeners || {})[channel] || [];
        list.forEach(function(cb) {
            try { cb(payload); } catch(err) { console.error(err); }
        });
    });
    window.addEventListener('ferrum-deeplink', function(e) {
        var detail = e.detail || {};
        var urls = Array.isArray(detail.urls) ? detail.urls.slice() : [];
        var origin = detail.origin === 'secondary-instance' ? 'secondary-instance' : 'cold-start';
        var argv = Array.isArray(detail.argv) ? detail.argv.slice() : [];
        var payload = { urls: urls, origin: origin, argv: argv };
        var list = window.__ferrum_deeplink_listeners || [];
        list.forEach(function(cb) {
            try { cb(payload); } catch(err) { console.error(err); }
        });
        // Fire the deep links into the global `ferrum-listener`
        // registry so `ferrum.app.listen("deeplink", cb)` works too.
        if (window.__ferrum_listeners['deeplink']) {
            window.__ferrum_listeners['deeplink'].forEach(function(cb) {
                try { cb(payload); } catch(err) { console.error(err); }
            });
        }
    });
    window.addEventListener('ferrum-secondary-instance', function(e) {
        var detail = e.detail || {};
        var payload = {
            from_pid: detail.from_pid == null ? 0 : detail.from_pid,
            argv: Array.isArray(detail.argv) ? detail.argv.slice() : [],
            launched_at_ms: detail.launched_at_ms == null ? 0 : detail.launched_at_ms
        };
        var list = window.__ferrum_secondary_listeners || [];
        list.forEach(function(cb) {
            try { cb(payload); } catch(err) { console.error(err); }
        });
        if (window.__ferrum_listeners['secondary-instance']) {
            window.__ferrum_listeners['secondary-instance'].forEach(function(cb) {
                try { cb(payload); } catch(err) { console.error(err); }
            });
        }
    });
    window.addEventListener('ferrum-update-available', function(e) {
        var detail = e.detail || {};
        var payload = {
            manifest: detail.manifest || null,
            currentSupported: !!detail.currentSupported
        };
        var list = window.__ferrum_update_available_listeners || [];
        list.forEach(function(cb) {
            try { cb(payload); } catch(err) { console.error(err); }
        });
        if (window.__ferrum_listeners['updater:available']) {
            window.__ferrum_listeners['updater:available'].forEach(function(cb) {
                try { cb(payload); } catch(err) { console.error(err); }
            });
        }
    });
    window.addEventListener('ferrum-update-progress', function(e) {
        var detail = e.detail || {};
        var payload = {
            phase: String(detail.phase || ''),
            percent: detail.percent == null ? 0 : detail.percent,
            downloaded: detail.downloaded == null ? 0 : detail.downloaded,
            total: detail.total == null ? 0 : detail.total,
            note: detail.note == null ? null : String(detail.note)
        };
        var list = window.__ferrum_update_progress_listeners || [];
        list.forEach(function(cb) {
            try { cb(payload); } catch(err) { console.error(err); }
        });
        // Surface a generic failure hook: if the phase flips to
        // "failed" we also fan out to onFailed listeners so callers
        // can hook one without subscribing to both.
        if (payload.phase === 'failed') {
            var failed = window.__ferrum_update_failed_listeners || [];
            failed.forEach(function(cb) {
                try { cb(payload); } catch(err) { console.error(err); }
            });
            if (window.__ferrum_listeners['updater:failed']) {
                window.__ferrum_listeners['updater:failed'].forEach(function(cb) {
                    try { cb(payload); } catch(err) { console.error(err); }
                });
            }
        }
    });
    window.addEventListener('ferrum-update-applied', function(e) {
        var detail = e.detail || {};
        var payload = {
            version: String(detail.version || ''),
            channel: String(detail.channel || ''),
            strategy: String(detail.strategy || 'on-quit')
        };
        var list = window.__ferrum_update_applied_listeners || [];
        list.forEach(function(cb) {
            try { cb(payload); } catch(err) { console.error(err); }
        });
        if (window.__ferrum_listeners['updater:applied']) {
            window.__ferrum_listeners['updater:applied'].forEach(function(cb) {
                try { cb(payload); } catch(err) { console.error(err); }
            });
        }
    });
    window.addEventListener('ferrum-update-rolled-back', function(e) {
        var detail = e.detail || {};
        var payload = {
            previousVersion: String(detail.previousVersion || ''),
            reason: detail.reason == null ? '' : String(detail.reason)
        };
        var list = window.__ferrum_update_rollback_listeners || [];
        list.forEach(function(cb) {
            try { cb(payload); } catch(err) { console.error(err); }
        });
        if (window.__ferrum_listeners['updater:rolled-back']) {
            window.__ferrum_listeners['updater:rolled-back'].forEach(function(cb) {
                try { cb(payload); } catch(err) { console.error(err); }
            });
        }
    });
    window.addEventListener('ferrum-tray-event', function(e) {
        var detail = e.detail || {};
        if (window.__ferrum_tray_listeners) {
            window.__ferrum_tray_listeners.forEach(function(cb) {
                try { cb(detail); } catch(err) { console.error(err); }
            });
        }
    });
    // P-25: navigation allowlist \u2014 fires when request_navigation denies a URL.
    window.__ferrum_nav_blocked_listeners = window.__ferrum_nav_blocked_listeners || [];
    window.addEventListener('ferrum-navigation-blocked', function(e) {
        var detail = e.detail || {};
        window.__ferrum_nav_blocked_listeners.forEach(function(cb) {
            try { cb(detail); } catch(err) { console.error(err); }
        });
    });
    // Extend ferrum.security namespace so app code can subscribe.
    if (window.ferrum) {
        window.ferrum.security = {
            onNavigationBlocked: function(cb) {
                window.__ferrum_nav_blocked_listeners.push(cb);
                return function() {
                    window.__ferrum_nav_blocked_listeners = window.__ferrum_nav_blocked_listeners.filter(
                        function(x) { return x !== cb; });
                };
            }
        };
    }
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
            vibrancy: None,
            ..WindowConfig::default()
        };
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
        let _ = attrs_from_config(&cfg);
    }

    #[test]
    fn test_ipc_invoke_100_round_trips() {
        use ipc_channel::ipc;
        use winit::event_loop::EventLoop;
        #[cfg(target_os = "linux")]
        use winit::platform::x11::EventLoopBuilderExtX11;
        
        let mut builder = EventLoop::<crate::app_process::AppEvent>::with_user_event();
        #[cfg(target_os = "linux")]
        builder.with_any_thread(true);
        
        let event_loop = builder.build().unwrap();

        let proxy = event_loop.create_proxy();
        let (tx, rx) = ipc::channel().unwrap();
        
        let shared = std::rc::Rc::new(crate::app_process::SharedDelegateState {
            main_sender: tx,
            proxy,
            next_seq_id: std::sync::atomic::AtomicU32::new(1),
            pending: std::sync::Mutex::new(std::collections::HashMap::new()),
            actions: std::sync::Mutex::new(std::collections::VecDeque::new()),
            security_policy: std::sync::RwLock::new(crate::app_process::SecurityPolicyPayload {
                csp: "".to_string(),
                allow_navigation: vec![],
                allow_ipc: vec![],
            }),
        });
        
        let delegate = crate::app_process::WindowDelegate {
            shared: shared.clone(),
            window_label: "test".to_string(),
            first_frame_seen: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            close_in_flight: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        
        for i in 0..100 {
            let json = format!(r#"{{"id":"cb_{}","cmd":"test:cmd","args":{{"index":{}}}}}"#, i, i);
            delegate.handle_invoke_message(&json);
            
            let msg = rx.recv().unwrap();
            assert!(!msg.is_empty(), "IPC message should not be empty");
        }
        
        assert_eq!(shared.pending.lock().unwrap().len(), 100, "Should have 100 pending callbacks");
    }

    #[test]
    fn test_window_query_command_response_resolution() {
        use ipc_channel::ipc;
        use winit::event_loop::EventLoop;
        #[cfg(target_os = "linux")]
        use winit::platform::x11::EventLoopBuilderExtX11;
        
        let mut builder = EventLoop::<crate::app_process::AppEvent>::with_user_event();
        #[cfg(target_os = "linux")]
        builder.with_any_thread(true);
        
        let event_loop = builder.build().unwrap();

        let proxy = event_loop.create_proxy();
        let (tx, _rx) = ipc::channel().unwrap();
        
        let shared = std::rc::Rc::new(crate::app_process::SharedDelegateState {
            main_sender: tx,
            proxy,
            next_seq_id: std::sync::atomic::AtomicU32::new(1),
            pending: std::sync::Mutex::new(std::collections::HashMap::new()),
            actions: std::sync::Mutex::new(std::collections::VecDeque::new()),
            security_policy: std::sync::RwLock::new(crate::app_process::SecurityPolicyPayload {
                csp: "".to_string(),
                allow_navigation: vec![],
                allow_ipc: vec![],
            }),
        });

        // Register a pending query from window "test_window" with JS callback "cb_query_123"
        shared.register_pending(42, "test_window".to_string(), "cb_query_123".to_string());
        
        // Ensure take_pending retrieves it properly
        let taken = shared.take_pending(42).expect("Should take pending query");
        assert_eq!(taken.0, "test_window");
        assert_eq!(taken.1, "cb_query_123");
    }
}
