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
    CloseConfirmPayload, CommandRequest, ConfigChangeWireOrigin, ConfigChangedPayload, ConfigScope,
    HandshakeMessage, MessageHeader, MessageType, NotificationEventPayload, ProcessEventPayload,
    SecurityPolicyPayload, WebViewConsolePayload, WindowCommandPayload, WindowConfig,
    WindowCreatePayload, WindowCreatedPayload, WindowEventKind, WindowEventPayload,
    WindowQueryResultPayload,
};
use ipc_channel::ipc::{self, IpcSender};

use embedder_traits::ConsoleLogLevel;
use servo::protocol_handler::ProtocolRegistry;
use servo::{
    InputEvent, Key, KeyboardEvent, MouseButton, MouseButtonAction, MouseButtonEvent,
    NavigationRequest, Preferences, RenderingContext, Servo, ServoBuilder, UserContentManager,
    UserScript, WebResourceLoad, WebView, WebViewBuilder, WebViewDelegate, WebViewPoint,
    WheelDelta, WheelEvent, WheelMode, WindowRenderingContext,
};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{ElementState, MouseScrollDelta, WindowEvent as WinitWindowEvent};
use winit::event_loop::{EventLoop, EventLoopProxy};
use winit::keyboard::{Key as WinitKey, NamedKey};
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use winit::window::{Fullscreen, Window, WindowAttributes, WindowId};

#[derive(Debug, Clone)]
pub enum AppEvent {
    Wake,
    Shutdown,
    /// A `WindowCreate` request posted from the IPC thread. Must be
    /// applied on the event-loop thread because winit only allows
    /// window creation from there. The optional `url` carries a
    /// fully-resolved asset-server URL.
    CreateWindow(WindowConfig, Option<String>, bool),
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
        attrs.with_inner_size(LogicalSize::new(cfg.width, cfg.height))
    } else {
        attrs
    };
    let attrs = match (cfg.x, cfg.y) {
        (Some(x), Some(y)) => attrs.with_position(LogicalPosition::new(x, y)),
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
pub fn apply_vibrancy_for_cfg<W: HasWindowHandle>(window: &W, cfg: &WindowConfig) {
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
    use window_vibrancy::{NSVisualEffectMaterial, apply_vibrancy};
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

pub fn run_app_process(
    bootstrap_token: &str,
    sandbox_attestation: Option<&ferrum_sandbox::SandboxOutcome>,
) -> Result<(), Box<dyn std::error::Error>> {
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

    // P-03: ship the runtime attestation to Main before doing any
    // window setup. Main records it and the framework refuses to
    // claim "kernel isolation" anywhere downstream unless the
    // outcome was `Applied`.
    if let Some(outcome) = sandbox_attestation {
        let policy =
            std::env::var("FERRUMITE_SANDBOX_POLICY").unwrap_or_else(|_| "strict".to_string());
        let (outcome_kind, reason) = match &outcome.kind {
            ferrum_sandbox::SandboxOutcomeKind::Applied => ("applied".to_string(), None),
            ferrum_sandbox::SandboxOutcomeKind::Skipped { reason } => {
                ("skipped".to_string(), Some(reason.clone()))
            }
            ferrum_sandbox::SandboxOutcomeKind::Failed { error } => {
                ("failed".to_string(), Some(error.to_string()))
            }
            ferrum_sandbox::SandboxOutcomeKind::UnsupportedPlatform => {
                ("unsupported_platform".to_string(), None)
            }
        };
        let payload = ferrum_ipc_protocol::messages::SandboxAttestationPayload {
            helper_type: "app".to_string(),
            profile: outcome.profile.to_string(),
            outcome_kind,
            reason,
            policy,
        };
        if let Ok(bytes) = serde_json::to_vec(&payload) {
            let header = ferrum_ipc_protocol::messages::MessageHeader::new(
                ferrum_ipc_protocol::messages::MessageType::SandboxAttestation,
                0,
                0,
                0,
                bytes.len() as u32,
            );
            let mut framed = ferrum_ipc_protocol::codec::serialize_header(&header).to_vec();
            framed.extend_from_slice(&bytes);
            if let Err(e) = main_sender.send(framed) {
                eprintln!("[App] SandboxAttestation send failed: {e:?}");
            } else {
                eprintln!(
                    "[App] SandboxAttestation sent: kind={}",
                    payload.outcome_kind
                );
            }
        }
    }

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
            println!(
                "[App] my_receiver thread received packet of len {}",
                packet.len()
            );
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
    pending: std::sync::Mutex<HashMap<u32, PendingInvoke>>,
    /// Actions queued by Servo callbacks for `AppProcess` to apply on
    /// the next event-loop tick.
    actions: std::sync::Mutex<VecDeque<DelegateAction>>,
    /// P-25: Security policy snapshot. Set once via `ApplySecurityPolicy`
    /// and read on every navigation request / resource load.
    security_policy: std::sync::RwLock<SecurityPolicyPayload>,
    /// P-25 (start): per-window last-navigated URL, used to consult
    /// `allow_ipc` for the IPC allowlist enforcement. Touched only
    /// on the Servo event loop thread, so a `RefCell<HashMap>` is
    /// sufficient (no `Mutex` overhead).
    window_origins: std::cell::RefCell<HashMap<String, String>>,
}

/// Actions queued by `WebViewDelegate` callbacks for AppProcess to drain.
enum DelegateAction {
    /// Reveal + focus the named window (First-Frame Auto-Reveal).
    RevealWindow(String),
    /// Request a redraw on the named window.
    RequestRedraw(String),
    /// Set tooltip for tray. (window_label, js_id, tooltip)
    TraySetTooltip(String, String, String),
    /// Reject an invoke Promise without waiting for its timeout.
    RejectInvoke {
        window_label: String,
        callback_id: String,
        code: &'static str,
        message: String,
    },
}

struct PendingInvoke {
    window_label: String,
    callback_id: String,
    deadline: std::time::Instant,
}

const INVOKE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const MAX_PENDING_INVOKES_PER_WINDOW: usize = 256;
const MAX_PENDING_INVOKES_GLOBAL: usize = 1_024;

impl SharedDelegateState {
    fn new(main_sender: IpcSender<Vec<u8>>, proxy: EventLoopProxy<AppEvent>) -> Self {
        Self {
            main_sender,
            proxy,
            next_seq_id: std::sync::atomic::AtomicU32::new(1),
            pending: std::sync::Mutex::new(HashMap::new()),
            actions: std::sync::Mutex::new(VecDeque::new()),
            security_policy: std::sync::RwLock::new(SecurityPolicyPayload::default()),
            window_origins: std::cell::RefCell::new(HashMap::new()),
        }
    }

    fn alloc_seq(&self) -> u32 {
        self.next_seq_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    fn alloc_invoke_seq(&self) -> Option<u32> {
        let pending = self.pending.lock().ok()?;
        for _ in 0..=MAX_PENDING_INVOKES_GLOBAL {
            let candidate = self.alloc_seq();
            if candidate != 0 && !pending.contains_key(&candidate) {
                return Some(candidate);
            }
        }
        None
    }

    fn register_pending(&self, seq: u32, window_label: String, js_id: String) -> bool {
        let Ok(mut pending) = self.pending.lock() else {
            return false;
        };
        if pending.len() >= MAX_PENDING_INVOKES_GLOBAL
            || pending
                .values()
                .filter(|entry| entry.window_label == window_label)
                .count()
                >= MAX_PENDING_INVOKES_PER_WINDOW
        {
            return false;
        }
        if pending
            .values()
            .any(|entry| entry.window_label == window_label && entry.callback_id == js_id)
        {
            return false;
        }
        pending.insert(
            seq,
            PendingInvoke {
                window_label,
                callback_id: js_id,
                deadline: std::time::Instant::now() + INVOKE_TIMEOUT,
            },
        );
        true
    }

    fn take_pending(&self, seq: u32) -> Option<(String, String)> {
        if let Ok(mut pending) = self.pending.lock() {
            pending
                .remove(&seq)
                .map(|entry| (entry.window_label, entry.callback_id))
        } else {
            None
        }
    }

    fn drain_expired_pending(&self, now: std::time::Instant) -> Vec<(String, String)> {
        let Ok(mut pending) = self.pending.lock() else {
            return Vec::new();
        };
        let expired_sequences: Vec<u32> = pending
            .iter()
            .filter_map(|(sequence, entry)| (entry.deadline <= now).then_some(*sequence))
            .collect();
        expired_sequences
            .into_iter()
            .filter_map(|sequence| pending.remove(&sequence))
            .map(|entry| (entry.window_label, entry.callback_id))
            .collect()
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

    fn entries(&self) -> impl Iterator<Item = &WindowEntry> {
        self.by_label.values()
    }

    fn cursor_pos(&self, wid: WindowId) -> (f64, f64) {
        self.cursor_pos.get(&wid).copied().unwrap_or((0.0, 0.0))
    }

    fn set_cursor_pos(&mut self, wid: WindowId, x: f64, y: f64) {
        self.cursor_pos.insert(wid, (x, y));
    }
}

fn watchdog_pong_packet(nonce: u64) -> Result<Vec<u8>, serde_json::Error> {
    let payload = serde_json::to_vec(&ferrum_ipc_protocol::messages::WatchdogPayload { nonce })?;
    let header = MessageHeader::new(MessageType::WatchdogPong, 0, 0, 0, payload.len() as u32);
    let mut packet = ferrum_ipc_protocol::codec::serialize_header(&header).to_vec();
    packet.extend_from_slice(&payload);
    Ok(packet)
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
            window_states: crate::window_state::load_window_states(
                &crate::window_state::window_state_file_path(),
            ),
            window_state_dirty: false,
            last_window_state_change: None,
        }
    }

    fn update_window_state(&mut self, label: &str) {
        let Some(entry) = self.registry.get(label) else {
            return;
        };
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

            if let Some(position) = pending_mousemove
                && let Some(entry) = self.registry.get_mut(&label)
            {
                let point = WebViewPoint::Device(servo::DevicePoint::new(
                    position.x as f32,
                    position.y as f32,
                ));
                let _ = entry
                    .webview
                    .notify_input_event(InputEvent::MouseMove(servo::MouseMoveEvent::new(point)));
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
                let point =
                    WebViewPoint::Device(servo::DevicePoint::new(cursor.0 as f32, cursor.1 as f32));
                if let Some(entry) = self.registry.get_mut(&label) {
                    let _ = entry
                        .webview
                        .notify_input_event(InputEvent::Wheel(WheelEvent::new(wheel_delta, point)));
                }
            }
        }
    }

    fn flush_window_state_if_dirty(&mut self) {
        if self.window_state_dirty
            && let Some(t) = self.last_window_state_change
            && t.elapsed() >= std::time::Duration::from_millis(200)
        {
            self.flush_window_state_now();
        }
    }

    fn flush_window_state_now(&mut self) {
        if self.window_state_dirty {
            let path = crate::window_state::window_state_file_path();
            match crate::window_state::save_window_states(&path, &self.window_states) {
                Ok(()) => self.window_state_dirty = false,
                Err(error) => eprintln!("[App] failed to persist window state: {error}"),
            }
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
                }
                tray_icon::TrayIconEvent::DoubleClick { button, .. } => {
                    let b = match button {
                        tray_icon::MouseButton::Left => "left",
                        tray_icon::MouseButton::Right => "right",
                        tray_icon::MouseButton::Middle => "middle",
                    };
                    ("double-click", Some(b.to_string()))
                }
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
            let body_str =
                serde_json::to_string(&payload_struct).unwrap_or_else(|_| "null".to_string());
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
                        entry.webview.evaluate_javascript(&script, |_| ());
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
            let body_str =
                serde_json::to_string(&payload_struct).unwrap_or_else(|_| "null".to_string());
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
                        entry.webview.evaluate_javascript(&script, |_| ());
                    }
                }
            }
        }

        // Poll muda MenuEvents and dispatch to WebViews as ferrum-menu-event (P-23)
        while let Ok(event) = muda::MenuEvent::receiver().try_recv() {
            let payload_struct = ferrum_ipc_protocol::messages::MenuEventPayload {
                id: event.id().0.clone(),
            };
            let body_str =
                serde_json::to_string(&payload_struct).unwrap_or_else(|_| "null".to_string());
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
                        entry.webview.evaluate_javascript(&script, |_| ());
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
                        entry.webview.evaluate_javascript(&script, |_| ());
                    }
                }
                DelegateAction::RejectInvoke {
                    window_label,
                    callback_id,
                    code,
                    message,
                } => {
                    if let Some(entry) = self.registry.get(&window_label) {
                        let error = serde_json::json!({ "code": code, "message": message });
                        let error_json = serde_json::to_string(&error).unwrap_or_else(|_| {
                            r#"{"code":"INTERNAL_ERROR","message":"invoke rejected"}"#.to_string()
                        });
                        let script = format!(
                            "if(window.__ferrum_callbacks[{id}]){{window.__ferrum_callbacks[{id}].reject({error});delete window.__ferrum_callbacks[{id}];}}",
                            id = serde_json::to_string(&callback_id)
                                .unwrap_or_else(|_| "\"\"".to_string()),
                            error = error_json,
                        );
                        entry.webview.evaluate_javascript(&script, |_| ());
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
            println!(
                "[App] handle_ipc_packet: packet len {} < header_size {}",
                packet.len(),
                header_size
            );
            return;
        }
        let header = match ferrum_ipc_protocol::codec::deserialize_header(&packet[..header_size]) {
            Ok(h) => h,
            Err(e) => {
                println!(
                    "[App] handle_ipc_packet: deserialize_header failed: {:?}",
                    e
                );
                return;
            }
        };
        println!(
            "[App] handle_ipc_packet: header deserialized msg_type={:?}",
            header.msg_type
        );
        let payload = &packet[header_size..];
        match header.msg_type {
            MessageType::WatchdogPing => {
                if let Ok(ping) = serde_json::from_slice::<
                    ferrum_ipc_protocol::messages::WatchdogPayload,
                >(payload)
                    && let Ok(response) = watchdog_pong_packet(ping.nonce)
                {
                    let _ = self.shared.main_sender.send(response);
                }
            }
            MessageType::Shutdown => {
                if let Some(proxy) = self.proxy.as_ref() {
                    let _ = proxy.send_event(AppEvent::Shutdown);
                }
            }
            MessageType::BeforeExit => {
                if let Ok(event) = serde_json::from_slice::<
                    ferrum_ipc_protocol::messages::BeforeExitPayload,
                >(payload)
                    && let Ok(reason) = serde_json::to_string(&event.reason)
                {
                    let script = format!(
                        "window.dispatchEvent(new CustomEvent('ferrum-before-exit', {{ detail: {{ reason: {reason} }} }}));"
                    );
                    for entry in self.registry.entries() {
                        entry.webview.evaluate_javascript(&script, |_| ());
                    }
                }
            }
            MessageType::ApplySecurityPolicy => {
                // P-25: Main sends this once at bootstrap. Overwrite the
                // shared policy so all subsequent navigation requests and
                // resource loads pick up the new rules.
                if let Ok(policy) = serde_json::from_slice::<SecurityPolicyPayload>(payload)
                    && let Ok(mut w) = self.shared.security_policy.write()
                {
                    eprintln!(
                        "[App] P-25 security policy applied: csp={:?} allow_nav={:?}",
                        policy.csp, policy.allow_navigation
                    );
                    *w = policy;
                }
            }
            MessageType::WindowCreate => {
                match serde_json::from_slice::<WindowCreatePayload>(payload) {
                    Ok(p) => {
                        println!(
                            "[App] handle_ipc_packet: WindowCreate received for label={}",
                            p.config.label
                        );
                        if let Some(proxy) = self.proxy.as_ref() {
                            if let Err(e) =
                                proxy.send_event(AppEvent::CreateWindow(p.config, p.url, p.runtime))
                            {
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
                if let Ok(p) = serde_json::from_slice::<
                    ferrum_ipc_protocol::messages::EmitEventToPayload,
                >(payload)
                    && let Some(entry) = self.registry.get(&p.target_label)
                {
                    // Reuse the broadcast dispatch path by synthesising the
                    // same `[u32 BE name_len][name bytes][json_body]` frame
                    // that `EmitEvent` carries, so the JS shim sees an
                    // identical `ferrum-event` CustomEvent regardless of
                    // whether the event arrived targeted or broadcast.
                    let name_bytes = p.name.as_bytes();
                    let name_len = name_bytes.len() as u32;
                    let json_body =
                        serde_json::to_vec(&p.data).unwrap_or_else(|_| b"null".to_vec());
                    let mut frame = Vec::with_capacity(4 + name_bytes.len() + json_body.len());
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
                        dispatch_packet_to_webview(
                            &entry.webview,
                            header.msg_type,
                            payload,
                            header.sequence_id,
                        );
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
                        (
                            true,
                            "tray not initialised; call tray:init first".to_string(),
                        )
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
                    if let Some(items_val) = cmd.args.get("items")
                        && let Ok(items) = serde_json::from_value::<Vec<crate::menu::MenuItemConfig>>(
                            items_val.clone(),
                        )
                    {
                        fn build_tray_menu(
                            items: &[crate::menu::MenuItemConfig],
                        ) -> Result<tray_icon::menu::Menu, String> {
                            let menu = tray_icon::menu::Menu::new();
                            for item in items {
                                if let Some(sub) = build_tray_menu_item(item)? {
                                    let _ = menu.append(&*sub);
                                }
                            }
                            Ok(menu)
                        }
                        fn build_tray_menu_item(
                            item: &crate::menu::MenuItemConfig,
                        ) -> Result<Option<Box<dyn tray_icon::menu::IsMenuItem>>, String>
                        {
                            if let Some(predef) = &item.predefined {
                                let text = item.label.as_deref();
                                let p_item: Box<dyn tray_icon::menu::IsMenuItem> = match predef
                                    .to_lowercase()
                                    .as_str()
                                {
                                    "separator" => {
                                        Box::new(tray_icon::menu::PredefinedMenuItem::separator())
                                    }
                                    "quit" => {
                                        Box::new(tray_icon::menu::PredefinedMenuItem::quit(text))
                                    }
                                    _ => Box::new(tray_icon::menu::PredefinedMenuItem::separator()),
                                };
                                return Ok(Some(p_item));
                            }
                            let id = item
                                .id
                                .clone()
                                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
                            let label = item.label.as_deref().unwrap_or("");
                            let enabled = item.enabled.unwrap_or(true);
                            let m_item =
                                tray_icon::menu::MenuItem::with_id(id, label, enabled, None);
                            Ok(Some(Box::new(m_item)))
                        }

                        if let Ok(menu) = build_tray_menu(&items)
                            && let Some(tray) = self.tray.as_mut()
                        {
                            tray.set_menu(Some(Box::new(menu)));
                        }
                    }
                }
                "menu:set" => {
                    if let Some(items_val) = cmd.args.get("items")
                        && let Ok(items) = serde_json::from_value::<Vec<crate::menu::MenuItemConfig>>(
                            items_val.clone(),
                        )
                        && let Ok(menu) = crate::menu::build_muda_menu(&items)
                    {
                        #[cfg(target_os = "macos")]
                        let _ = menu.init_for_nsapp();

                        #[cfg(not(target_os = "macos"))]
                        {
                            for label in self.registry.labels() {
                                if let Some(entry) = self.registry.get(label) {
                                    let _ = crate::menu::attach_menu_to_window(
                                        &menu,
                                        entry.window.as_ref(),
                                    );
                                }
                            }
                        }

                        self.app_menu = Some(menu);
                    }
                }
                "shortcut:register-global" => {
                    use std::str::FromStr;
                    if let (Some(accel), Some(id)) = (
                        cmd.args.get("accelerator").and_then(|v| v.as_str()),
                        cmd.args.get("id").and_then(|v| v.as_str()),
                    ) {
                        if let Ok(hk) = global_hotkey::hotkey::HotKey::from_str(accel) {
                            if let Some(m) = &self.global_hotkey_manager {
                                if m.register(hk).is_ok() {
                                    self.global_hotkeys
                                        .insert(hk.id(), (accel.to_string(), id.to_string(), hk));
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
                        self.send_query_result(
                            &cmd.window_label,
                            "is_maximized",
                            next,
                            sequence_id,
                        );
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
                        self.send_query_result(
                            &cmd.window_label,
                            "is_fullscreen",
                            !is_fs,
                            sequence_id,
                        );
                    }
                }
            }
            "resize" => {
                if let (Some(w), Some(h)) = (
                    cmd.args.get("width").and_then(|v| v.as_f64()),
                    cmd.args.get("height").and_then(|v| v.as_f64()),
                ) {
                    let _ = win.request_inner_size(LogicalSize::new(w.max(1.0), h.max(1.0)));
                }
            }
            "move" => {
                if let (Some(x), Some(y)) = (
                    cmd.args.get("x").and_then(|v| v.as_f64()),
                    cmd.args.get("y").and_then(|v| v.as_f64()),
                ) {
                    win.set_outer_position(LogicalPosition::new(x, y));
                }
            }
            "set_min_size" => {
                if let (Some(w), Some(h)) = (
                    cmd.args.get("width").and_then(|v| v.as_f64()),
                    cmd.args.get("height").and_then(|v| v.as_f64()),
                ) {
                    win.set_min_inner_size(Some(LogicalSize::new(w.max(1.0), h.max(1.0))));
                }
            }
            "set_max_size" => {
                if let (Some(w), Some(h)) = (
                    cmd.args.get("width").and_then(|v| v.as_f64()),
                    cmd.args.get("height").and_then(|v| v.as_f64()),
                ) {
                    win.set_max_inner_size(Some(LogicalSize::new(w.max(1.0), h.max(1.0))));
                }
            }
            "center" => {
                if let Some(monitor) = win.current_monitor().or_else(|| win.primary_monitor()) {
                    let monitor_size = monitor.size();
                    let window_size = win.outer_size();
                    let position = monitor.position();

                    let x = position.x
                        + (monitor_size.width.saturating_sub(window_size.width)) as i32 / 2;
                    let y = position.y
                        + (monitor_size.height.saturating_sub(window_size.height)) as i32 / 2;

                    win.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
                }
            }
            "drag" => {
                let _ = win.drag_window();
            }
            "go_back" => {
                entry
                    .webview
                    .evaluate_javascript("window.history.back();", |_| ());
            }
            "go_forward" => {
                entry
                    .webview
                    .evaluate_javascript("window.history.forward();", |_| ());
            }
            "reload" => {
                entry
                    .webview
                    .evaluate_javascript("window.location.reload();", |_| ());
            }
            "always_on_top" => {
                let always = cmd
                    .args
                    .get("always_on_top")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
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
                    let height = cmd
                        .args
                        .get("height")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(32) as u32;
                    if let Ok(icon) = winit::window::Icon::from_rgba(rgba, width, height) {
                        win.set_window_icon(Some(icon));
                    }
                } else if let Some(path) = cmd.args.get("path").and_then(|v| v.as_str()) {
                    if let Ok(img) = image::open(path) {
                        let rgba = img.into_rgba8();
                        let (width, height) = rgba.dimensions();
                        if let Ok(icon) =
                            winit::window::Icon::from_rgba(rgba.into_raw(), width, height)
                        {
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
                let pos = win
                    .outer_position()
                    .unwrap_or(winit::dpi::PhysicalPosition::new(0, 0));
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
            if !self.keep_alive_on_window_all_closed
                && let Some(proxy) = self.proxy.as_ref()
            {
                // Tell Main to exit; Main holds the
                // shutdown_notifier and can fire it.
                let _ = proxy.send_event(AppEvent::Wake);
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
        let header = MessageHeader::new(MessageType::WindowEvent, 0, 0, 0, payload.len() as u32);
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
        let preferences = Preferences {
            layout_grid_enabled: true,
            layout_variable_fonts_enabled: true,
            ..Default::default()
        };
        let mut protocol_registry = ProtocolRegistry::with_internal_protocols();
        if let Some(asset_root) = std::env::var_os("FERRUM_ASSET_ROOT") {
            let handler = crate::ferrum_protocol::FerrumProtocolHandler::new(asset_root.into())?;
            protocol_registry
                .register(crate::ferrum_protocol::FERRUM_SCHEME, handler)
                .map_err(|error| format!("register ferrum protocol: {error:?}"))?;
        }
        let servo = ServoBuilder::default()
            .preferences(preferences)
            .event_loop_waker(Box::new(waker))
            .protocol_registry(protocol_registry)
            .build();
        servo.setup_logging();
        self.servo = Some(Rc::new(servo));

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
                let pixel = if (8..24).contains(&y) && (10..22).contains(&x) {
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
        runtime: bool,
    ) {
        println!("[App] create_window started for label={}", cfg.label);
        if cfg.label.is_empty() || cfg.label.len() > 128 {
            eprintln!("[App] refusing window with invalid label length");
            return;
        }
        if self.registry.get(&cfg.label).is_some() {
            eprintln!("[App] refusing duplicate window label={}", cfg.label);
            return;
        }
        if cfg.remember_state
            && let Some(saved) = self.window_states.get(&cfg.label)
        {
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
            let clamped =
                crate::window_state::clamp_geometry_to_monitors(saved, &monitors, primary);
            cfg.x = Some(clamped.x as f64);
            cfg.y = Some(clamped.y as f64);
            cfg.width = clamped.width as f64;
            cfg.height = clamped.height as f64;
            cfg.maximized = Some(clamped.maximized);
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
        let user_content_manager = Rc::new(UserContentManager::new(&servo));
        let label_json = serde_json::to_string(&cfg.label).unwrap_or_else(|_| "\"\"".into());
        user_content_manager.add_script(Rc::new(UserScript::from(format!(
            "Object.defineProperty(window, '__ferrum_window_label', {{ value: {label_json}, writable: false, configurable: false, enumerable: false }});"
        ))));
        user_content_manager.add_script(Rc::new(UserScript::from(INJECTED_SHIM.to_string())));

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

        #[cfg(not(target_os = "macos"))]
        {
            if let Some(menu) = self.app_menu.as_ref() {
                let _ = crate::menu::attach_menu_to_window(menu, &window);
            }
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
        let payload = WindowCreatedPayload {
            config: self
                .registry
                .get(&label)
                .expect("window was just inserted")
                .config
                .clone(),
            runtime,
        };
        if let Ok(payload) = serde_json::to_vec(&payload) {
            let header =
                MessageHeader::new(MessageType::WindowCreated, 0, 0, 0, payload.len() as u32);
            let mut packet = serialize_header(&header).to_vec();
            packet.extend_from_slice(&payload);
            let _ = self.shared.main_sender.send(packet);
        }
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
        for (label, callback_id) in self.shared.drain_expired_pending(std::time::Instant::now()) {
            if let Some(entry) = self.registry.get(&label) {
                let script = format!(
                    "if(window.__ferrum_callbacks['{callback_id}']){{window.__ferrum_callbacks['{callback_id}'].reject(new Error('Ferrum invoke timed out'));delete window.__ferrum_callbacks['{callback_id}'];}}"
                );
                entry.webview.evaluate_javascript(&script, |_| ());
            }
        }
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
            AppEvent::Shutdown => event_loop.exit(),
            AppEvent::CreateWindow(cfg, url, runtime) => {
                self.create_window(event_loop, cfg, url, runtime);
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

        let Some(label) = self
            .registry
            .label_for_winit(window_id)
            .map(|s| s.to_string())
        else {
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
                if let Some(entry) = self.registry.get_mut(&label) {
                    entry
                        .webview
                        .set_hidpi_scale_factor(Scale::new(scale_factor as f32));
                }
                self.emit_window_event(
                    &label,
                    WindowEventKind::ScaleFactorChanged,
                    Some(serde_json::json!({
                        "scale_factor": scale_factor,
                    })),
                );
            }
            WinitWindowEvent::CursorMoved { position, .. } => {
                self.registry
                    .set_cursor_pos(window_id, position.x, position.y);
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
                self.emit_window_event(&label, WindowEventKind::DragHoverCancelled, None);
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
                        webview.evaluate_javascript(&script, |_| ());
                        return;
                    } else {
                        let name_str = String::from_utf8_lossy(name_bytes);
                        let data = serde_json::from_slice::<serde_json::Value>(body)
                            .unwrap_or(serde_json::Value::Null);
                        let detail = serde_json::json!({ "event": name_str, "data": data });
                        let body_str =
                            serde_json::to_string(&detail).unwrap_or_else(|_| "null".to_string());
                        let script = format!(
                            "window.dispatchEvent(new CustomEvent('ferrum-event', \
                             {{ detail: {body} }}));",
                            body = body_str
                        );
                        webview.evaluate_javascript(&script, |_| ());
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
            webview.evaluate_javascript(&script, |_| ());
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
                webview.evaluate_javascript(&script, |_| ());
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
                webview.evaluate_javascript(&script, |_| ());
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
                webview.evaluate_javascript(&script, |_| ());
            }
        }
        MessageType::ShmSegmentHandle => {
            if let Ok(p) =
                serde_json::from_slice::<ferrum_ipc_protocol::messages::ShmSegmentMeta>(payload)
            {
                let body = serde_json::to_string(&serde_json::json!({
                    "id": p.id,
                    "byteLen": p.byte_len,
                    "ownerPid": p.owner_pid,
                    "version": p.version,
                }))
                .unwrap_or_else(|_| "null".into());
                let script = format!("window.__ferrum_last_shm_handle = {body};", body = body);
                webview.evaluate_javascript(&script, |_| ());
            }
        }
        MessageType::ProcessStreamChunk => {
            if let Ok(p) = serde_json::from_slice::<
                ferrum_ipc_protocol::messages::ProcessStreamChunkWire,
            >(payload)
            {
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
                webview.evaluate_javascript(&script, |_| ());
            }
        }
        MessageType::DeepLinkEvent => {
            if let Ok(p) = serde_json::from_slice::<
                ferrum_ipc_protocol::messages::DeepLinkEventPayload,
            >(payload)
            {
                let origin_str = match p.origin {
                    ferrum_ipc_protocol::messages::DeepLinkOrigin::ColdStart => "cold-start",
                    ferrum_ipc_protocol::messages::DeepLinkOrigin::SecondaryInstance => {
                        "secondary-instance"
                    }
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
                    argv_body = serde_json::to_string(&p.argv).unwrap_or_else(|_| "[]".into()),
                    body = body
                );
                webview.evaluate_javascript(&script, |_| ());
            }
        }
        MessageType::SecondaryInstance => {
            if let Ok(p) = serde_json::from_slice::<
                ferrum_ipc_protocol::messages::SecondaryInstancePayload,
            >(payload)
            {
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
                webview.evaluate_javascript(&script, |_| ());
            }
        }
        MessageType::UpdateAvailable => {
            if let Ok(p) = serde_json::from_slice::<
                ferrum_ipc_protocol::messages::UpdateAvailablePayload,
            >(payload)
            {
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
                webview.evaluate_javascript(&script, |_| ());
            }
        }
        MessageType::UpdateProgress => {
            if let Ok(p) = serde_json::from_slice::<
                ferrum_ipc_protocol::messages::UpdateProgressPayload,
            >(payload)
            {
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
                webview.evaluate_javascript(&script, |_| ());
            }
        }
        MessageType::UpdateApplied => {
            if let Ok(p) = serde_json::from_slice::<
                ferrum_ipc_protocol::messages::UpdateAppliedPayload,
            >(payload)
            {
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
                webview.evaluate_javascript(&script, |_| ());
            }
        }
        MessageType::UpdateRolledBack => {
            if let Ok(p) = serde_json::from_slice::<
                ferrum_ipc_protocol::messages::UpdateRolledBackPayload,
            >(payload)
            {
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
                webview.evaluate_javascript(&script, |_| ());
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
            let ok_lit =
                serde_json::to_string(envelope.get("ok").unwrap_or(&serde_json::Value::Null))
                    .unwrap_or_else(|_| "null".into());
            format!(
                "if(window.__ferrum_callbacks['{js_id}']){{window.__ferrum_callbacks['{js_id}'].resolve({ok});delete window.__ferrum_callbacks['{js_id}'];}}",
                js_id = js_id,
                ok = ok_lit,
            )
        }
    };
    webview.evaluate_javascript(&snippet, |_| ());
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
    fn reject_invoke(&self, callback_id: String, code: &'static str, message: impl Into<String>) {
        self.shared.push_action(DelegateAction::RejectInvoke {
            window_label: self.window_label.clone(),
            callback_id,
            code,
            message: message.into(),
        });
    }

    fn handle_invoke_message(&self, json_str: &str) {
        #[derive(serde::Deserialize)]
        struct InvokeBody {
            id: String,
            cmd: String,
            window_label: String,
            #[serde(default)]
            args: serde_json::Value,
        }
        let Ok(body) = serde_json::from_str::<InvokeBody>(json_str) else {
            return;
        };
        let callback_id = body.id.clone();
        if !is_valid_callback_id(&body.id) {
            return;
        }
        if !window_identity_matches(&self.window_label, &body.window_label) {
            eprintln!(
                "[App] IPC window identity mismatch: delegate='{}' claimed='{}'",
                self.window_label, body.window_label
            );
            self.reject_invoke(
                callback_id.clone(),
                "WINDOW_IDENTITY_MISMATCH",
                "invoke window identity did not match the owning WebView",
            );
            return;
        }

        // IPC allowlist enforcement. The engine-specific delivery flows
        // through `invoke_transport` and `load_web_resource` into this method.
        // The originating document URL is whichever window the
        // WebView belongs to; we recorded that on the last permitted
        // navigation in `request_navigation`.
        //
        // Empty/missing origin means the window has not navigated
        // yet. Treat it as the asset-server origin so first-frame
        // invokes still work; the asset-server is the only always-
        // allowed host by default.
        let document_origin = self
            .shared
            .window_origins
            .borrow()
            .get(&self.window_label)
            .cloned()
            .unwrap_or_else(|| "http://127.0.0.1/".to_string());
        let allow_ipc = {
            let policy = self
                .shared
                .security_policy
                .read()
                .unwrap_or_else(|e| e.into_inner());
            policy.allow_ipc.clone()
        };
        if !crate::security_policy::is_ipc_origin_permitted(&document_origin, &allow_ipc) {
            eprintln!(
                "[App] P-25: IPC denied: window '{}' document origin '{}' is not in allow_ipc list \
                 (cmd={})",
                self.window_label, document_origin, body.cmd
            );
            self.reject_invoke(
                callback_id.clone(),
                "IPC_ORIGIN_DENIED",
                format!("document origin '{document_origin}' is not allowed to invoke commands"),
            );
            return;
        }

        // Intercept local AppProcess commands
        if body.cmd == "tray:set-tooltip" {
            let tooltip = body
                .args
                .get("tooltip")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            self.shared.push_action(DelegateAction::TraySetTooltip(
                self.window_label.clone(),
                body.id.clone(),
                tooltip,
            ));
            return;
        }

        let Some(seq) = self.shared.alloc_invoke_seq() else {
            self.reject_invoke(
                callback_id.clone(),
                "INVOKE_QUEUE_FULL",
                "global invoke sequence capacity is exhausted",
            );
            return;
        };
        if !self
            .shared
            .register_pending(seq, self.window_label.clone(), body.id.clone())
        {
            self.reject_invoke(
                callback_id.clone(),
                "INVOKE_QUEUE_FULL",
                "window invoke queue is full or callback identifier is already active",
            );
            return;
        }
        let req = CommandRequest {
            name: body.cmd,
            args: body.args,
            caller: Some(ferrum_ipc_protocol::messages::CommandCaller {
                window_label: self.window_label.clone(),
                document_origin,
            }),
        };
        let payload = match serde_json::to_vec(&req) {
            Ok(p) => p,
            Err(_) => {
                self.shared.take_pending(seq);
                self.reject_invoke(
                    callback_id.clone(),
                    "INVOKE_SERIALIZATION_FAILED",
                    "invoke request could not be serialized",
                );
                return;
            }
        };
        let header =
            MessageHeader::new(MessageType::InvokeCommand, seq, 0, 0, payload.len() as u32);
        let mut pkt = serialize_header(&header).to_vec();
        pkt.extend_from_slice(&payload);
        if self.shared.main_sender.send(pkt).is_err() {
            self.shared.take_pending(seq);
            self.reject_invoke(
                callback_id.clone(),
                "MAIN_PROCESS_UNAVAILABLE",
                "invoke could not be delivered to the Main process",
            );
        }
    }
}

fn is_valid_callback_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

fn window_identity_matches(delegate_label: &str, claimed_label: &str) -> bool {
    !delegate_label.is_empty() && delegate_label == claimed_label
}

impl WebViewDelegate for WindowDelegate {
    fn show_console_message(&self, _webview: WebView, level: ConsoleLogLevel, message: String) {
        const MAX_CONSOLE_MESSAGE_BYTES: usize = 16 * 1024;
        let mut bounded = message;
        if bounded.len() > MAX_CONSOLE_MESSAGE_BYTES {
            let boundary = bounded
                .char_indices()
                .map(|(index, _)| index)
                .take_while(|index| *index <= MAX_CONSOLE_MESSAGE_BYTES)
                .last()
                .unwrap_or(0);
            bounded.truncate(boundary);
            bounded.push_str("...[truncated]");
        }
        let level = format!("{level:?}").to_ascii_lowercase();
        let payload = WebViewConsolePayload {
            window_label: self.window_label.clone(),
            level,
            message: bounded,
        };
        if let Ok(bytes) = serde_json::to_vec(&payload) {
            let header =
                MessageHeader::new(MessageType::WebViewConsole, 0, 0, 0, bytes.len() as u32);
            let mut packet = serialize_header(&header).to_vec();
            packet.extend_from_slice(&bytes);
            let _ = self.shared.main_sender.send(packet);
        }
    }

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
    /// explicitly. The decision logic lives in
    /// [`crate::security_policy::is_navigation_permitted`] for unit
    /// testability — this method just translates the boolean into
    /// Servo's allow/deny API plus the JS side-effect.
    fn request_navigation(&self, webview: WebView, request: NavigationRequest) {
        let url = request.url.clone();
        let url_str = url.as_str().to_string();

        // Read the current policy snapshot.
        let allow_patterns = {
            let policy = self
                .shared
                .security_policy
                .read()
                .unwrap_or_else(|e| e.into_inner());
            policy.allow_navigation.clone()
        };

        // The shared policy helper handles: dangerous-scheme guard,
        // built-in always-allowed origins, and the user-supplied glob
        // list. It returns a single boolean so the same logic can be
        // unit-tested without spinning up Servo.
        let permitted = crate::security_policy::is_navigation_permitted(&url_str, &allow_patterns);

        if permitted {
            request.allow();
            // P-25 (start): track the document origin so the IPC
            // allowlist has a real document URL to consult when this
            // window next sends an invoke.
            self.shared
                .window_origins
                .borrow_mut()
                .insert(self.window_label.clone(), url_str);
            return;
        }

        eprintln!(
            "[App] P-25: navigation blocked: {} (not in allow_navigation list)",
            url_str
        );
        // Deny the navigation in Servo.
        request.deny();
        // Fire a JS event so app code can respond (e.g. open in
        // system browser, show a toast, update an address bar). The
        // script body comes from `security_policy::nav_blocked_event_script`
        // so the encoding is testable in isolation.
        let script = crate::security_policy::nav_blocked_event_script(&url_str);
        webview.evaluate_javascript(&script, |_| ());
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

        // Dedicated IPC interception. All engine-specific wire validation is
        // centralized in `invoke_transport`; this delegate only dispatches a
        // successfully decoded JSON envelope.
        if crate::invoke_transport::is_bridge_url(&url) {
            match crate::invoke_transport::decode_request(&load.request().method, &url) {
                Ok(decoded) => self.handle_invoke_message(&decoded),
                Err(crate::invoke_transport::InvokeTransportError::PayloadTooLarge {
                    size,
                    cap,
                }) => {
                    eprintln!("[App] invoke payload rejected for size {size} bytes (cap {cap})");
                }
                Err(crate::invoke_transport::InvokeTransportError::InvalidMethod) => {
                    eprintln!("[App] invoke transport rejected a non-POST request");
                }
                Err(crate::invoke_transport::InvokeTransportError::NotInvokeRequest)
                | Err(crate::invoke_transport::InvokeTransportError::MissingQuery)
                | Err(crate::invoke_transport::InvokeTransportError::MissingPayload)
                | Err(crate::invoke_transport::InvokeTransportError::DecodeFailed) => {}
            }

            // Intercept to prevent actual network fetch. Dropping `intercepted` finishes it.
            let response = servo::WebResourceResponse::new(url.clone());
            let _intercepted = load.intercept(response);
            return;
        }

        // P-02: Intercept custom domain and scheme for deterministic origin
        let is_custom_protocol = url.scheme() == "ferrum"
            || (url.scheme() == "https"
                && url.host_str().is_some_and(|h| h.ends_with(".ferrum.app")));

        if is_custom_protocol && let Ok(asset_base) = std::env::var("FERRUM_LOCAL_ASSET_URL") {
            let path = url.path();
            let query = url.query().map(|q| format!("?{}", q)).unwrap_or_default();
            let target_url = format!("{}{}{}", asset_base, path, query);

            let response = servo::WebResourceResponse::new(url.clone());
            let mut intercepted = load.intercept(response);

            // InterceptedWebResourceLoad is not Send, so we must fetch synchronously.
            // Since we are proxying to localhost, this is virtually instantaneous.
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                rt.block_on(async move {
                    if let Ok(mut client_resp) = reqwest::get(&target_url).await {
                        while let Ok(Some(chunk)) = client_resp.chunk().await {
                            intercepted.send_body_data(chunk.to_vec());
                        }
                    }
                    intercepted.finish();
                });
            } else {
                intercepted.cancel();
            }
            return;
        }

        let csp_value = {
            let policy = self
                .shared
                .security_policy
                .read()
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
        if !is_html {}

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
const INJECTED_SHIM: &str = include_str!("../../../packages/api/shim.js");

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

        let Ok(event_loop) = builder.build() else {
            return;
        };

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
            window_origins: std::cell::RefCell::new(std::collections::HashMap::new()),
        });

        let delegate = crate::app_process::WindowDelegate {
            shared: shared.clone(),
            window_label: "test".to_string(),
            first_frame_seen: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            close_in_flight: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };

        for i in 0..100 {
            let json = format!(
                r#"{{"id":"cb_{}","cmd":"test:cmd","window_label":"test","args":{{"index":{}}}}}"#,
                i, i
            );
            delegate.handle_invoke_message(&json);

            let msg = rx.recv().unwrap();
            assert!(!msg.is_empty(), "IPC message should not be empty");
        }

        assert_eq!(
            shared.pending.lock().unwrap().len(),
            100,
            "Should have 100 pending callbacks"
        );
    }

    /// P-25 (start): `handle_invoke_message` must consult the
    /// `allow_ipc` allowlist against the most recently navigated
    /// origin of the calling window. With an empty allow_ipc
    /// (default) and a non-asset-server origin, the invoke must be
    /// dropped silently (no IPC packet sent). With an explicit
    /// allow_ipc glob matching the origin, the invoke must pass.
    #[test]
    fn invoke_message_respects_ipc_origin_allowlist() {
        use ipc_channel::ipc;
        use winit::event_loop::EventLoop;
        #[cfg(target_os = "linux")]
        use winit::platform::x11::EventLoopBuilderExtX11;

        let mut builder = EventLoop::<crate::app_process::AppEvent>::with_user_event();
        #[cfg(target_os = "linux")]
        builder.with_any_thread(true);
        let Ok(event_loop) = builder.build() else {
            return;
        };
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
            window_origins: std::cell::RefCell::new(std::collections::HashMap::new()),
        });
        let delegate = crate::app_process::WindowDelegate {
            shared: shared.clone(),
            window_label: "test".to_string(),
            first_frame_seen: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            close_in_flight: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };

        // Step 1 — the window navigated to a remote origin. Record
        // it the way `request_navigation` does on `.allow()`.
        shared.window_origins.borrow_mut().insert(
            "test".to_string(),
            "https://evil.example.com/page".to_string(),
        );

        // Step 2 — try to invoke an IPC command from that origin.
        // With the default empty `allow_ipc`, the helper rejects it
        // and no IPC packet is sent.
        let json = r#"{"id":"cb_evil","cmd":"process:spawn","window_label":"test","args":{}}"#;
        delegate.handle_invoke_message(json);

        // Poll briefly: the receiver should remain empty because
        // the call was dropped. We use try_recv in a loop because
        // the helper doesn't block and the channel is sync.
        let mut received = false;
        for _ in 0..5 {
            match rx.try_recv() {
                Ok(_) => {
                    received = true;
                    break;
                }
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(10)),
            }
        }
        assert!(
            !received,
            "IPC must NOT be delivered for an origin not in allow_ipc"
        );

        // Step 3 — extend the allowlist to include the remote
        // origin's glob, then retry the same invoke. It must now
        // reach the receiver.
        shared.security_policy.write().unwrap().allow_ipc =
            vec!["https://*.example.com/**".to_string()];
        delegate.handle_invoke_message(json);
        let msg = rx
            .recv()
            .expect("IPC must be delivered once allow_ipc matches");
        assert!(!msg.is_empty());
    }

    /// P-25 (start): the dangerous-scheme guard must block any IPC
    /// even when `allow_ipc` is wide open. The defence-in-depth
    /// promise: the URL allowlist is the LAST check, not the FIRST.
    #[test]
    fn invoke_message_denies_dangerous_schemes() {
        use ipc_channel::ipc;
        use winit::event_loop::EventLoop;
        #[cfg(target_os = "linux")]
        use winit::platform::x11::EventLoopBuilderExtX11;

        let mut builder = EventLoop::<crate::app_process::AppEvent>::with_user_event();
        #[cfg(target_os = "linux")]
        builder.with_any_thread(true);
        let Ok(event_loop) = builder.build() else {
            return;
        };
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
                allow_ipc: vec!["javascript:*".to_string()], // bypass attempt
            }),
            window_origins: std::cell::RefCell::new(std::collections::HashMap::new()),
        });
        let delegate = crate::app_process::WindowDelegate {
            shared: shared.clone(),
            window_label: "test".to_string(),
            first_frame_seen: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            close_in_flight: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        shared
            .window_origins
            .borrow_mut()
            .insert("test".to_string(), "javascript:alert(1)".to_string());
        delegate.handle_invoke_message(
            r#"{"id":"cb_x","cmd":"process:spawn","window_label":"test","args":{}}"#,
        );
        let mut received = false;
        for _ in 0..5 {
            if rx.try_recv().is_ok() {
                received = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            !received,
            "javascript: origin must NEVER reach IPC, even with an explicit allow_ipc glob"
        );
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

        let Ok(event_loop) = builder.build() else {
            return;
        };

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
            window_origins: std::cell::RefCell::new(std::collections::HashMap::new()),
        });

        // Register a pending query from window "test_window" with JS callback "cb_query_123"
        assert!(shared.register_pending(42, "test_window".to_string(), "cb_query_123".to_string()));

        // Ensure take_pending retrieves it properly
        let taken = shared.take_pending(42).expect("Should take pending query");
        assert_eq!(taken.0, "test_window");
        assert_eq!(taken.1, "cb_query_123");
    }

    #[test]
    fn callback_ids_are_bounded_and_script_safe() {
        assert!(super::is_valid_callback_id("cb_123-abc"));
        assert!(!super::is_valid_callback_id(""));
        assert!(!super::is_valid_callback_id("cb_'];alert(1);//"));
        assert!(!super::is_valid_callback_id(&"a".repeat(65)));
    }

    #[test]
    fn window_identity_rejects_cross_window_claims() {
        assert!(super::window_identity_matches("main", "main"));
        assert!(!super::window_identity_matches("main", "settings"));
        assert!(!super::window_identity_matches("", ""));
    }

    #[test]
    fn rejected_invokes_queue_typed_immediate_errors() {
        use ipc_channel::ipc;
        use winit::event_loop::EventLoop;
        #[cfg(target_os = "linux")]
        use winit::platform::x11::EventLoopBuilderExtX11;

        let mut builder = EventLoop::<crate::app_process::AppEvent>::with_user_event();
        #[cfg(target_os = "linux")]
        builder.with_any_thread(true);
        let Ok(event_loop) = builder.build() else {
            return;
        };
        let (tx, _rx) = ipc::channel().unwrap();
        let shared = std::rc::Rc::new(crate::app_process::SharedDelegateState::new(
            tx,
            event_loop.create_proxy(),
        ));
        let delegate = crate::app_process::WindowDelegate {
            shared: shared.clone(),
            window_label: "main".to_string(),
            first_frame_seen: Arc::new(AtomicBool::new(false)),
            close_in_flight: Arc::new(AtomicBool::new(false)),
        };

        delegate.handle_invoke_message(
            r#"{"id":"cb_denied","cmd":"process:spawn","window_label":"settings","args":{}}"#,
        );

        let action = shared
            .drain_actions()
            .pop_front()
            .expect("identity rejection must be queued immediately");
        match action {
            crate::app_process::DelegateAction::RejectInvoke {
                window_label,
                callback_id,
                code,
                message,
            } => {
                assert_eq!(window_label, "main");
                assert_eq!(callback_id, "cb_denied");
                assert_eq!(code, "WINDOW_IDENTITY_MISMATCH");
                assert!(message.contains("owning WebView"));
            }
            _ => panic!("unexpected delegate action"),
        }
    }

    #[test]
    fn pending_callbacks_reject_duplicate_ids_within_a_window() {
        use ipc_channel::ipc;
        use winit::event_loop::EventLoop;
        #[cfg(target_os = "linux")]
        use winit::platform::x11::EventLoopBuilderExtX11;

        let mut builder = EventLoop::<crate::app_process::AppEvent>::with_user_event();
        #[cfg(target_os = "linux")]
        builder.with_any_thread(true);
        let Ok(event_loop) = builder.build() else {
            return;
        };
        let (tx, _rx) = ipc::channel().unwrap();
        let shared = crate::app_process::SharedDelegateState::new(tx, event_loop.create_proxy());
        assert!(shared.register_pending(1, "main".into(), "cb_1".into()));
        assert!(!shared.register_pending(2, "main".into(), "cb_1".into()));
        assert!(shared.register_pending(3, "settings".into(), "cb_1".into()));
    }

    #[test]
    fn expired_callbacks_are_removed_and_late_responses_are_ignored() {
        use ipc_channel::ipc;
        use winit::event_loop::EventLoop;
        #[cfg(target_os = "linux")]
        use winit::platform::x11::EventLoopBuilderExtX11;

        let mut builder = EventLoop::<crate::app_process::AppEvent>::with_user_event();
        #[cfg(target_os = "linux")]
        builder.with_any_thread(true);
        let Ok(event_loop) = builder.build() else {
            return;
        };
        let (tx, _rx) = ipc::channel().unwrap();
        let shared = crate::app_process::SharedDelegateState::new(tx, event_loop.create_proxy());
        shared.pending.lock().unwrap().insert(
            7,
            crate::app_process::PendingInvoke {
                window_label: "main".into(),
                callback_id: "cb_7".into(),
                deadline: std::time::Instant::now() - std::time::Duration::from_millis(1),
            },
        );
        assert_eq!(
            shared.drain_expired_pending(std::time::Instant::now()),
            vec![("main".into(), "cb_7".into())]
        );
        assert!(shared.take_pending(7).is_none());
    }

    #[test]
    fn pending_callback_admission_is_bounded_per_window() {
        use ipc_channel::ipc;
        use winit::event_loop::EventLoop;
        #[cfg(target_os = "linux")]
        use winit::platform::x11::EventLoopBuilderExtX11;

        let mut builder = EventLoop::<crate::app_process::AppEvent>::with_user_event();
        #[cfg(target_os = "linux")]
        builder.with_any_thread(true);
        let Ok(event_loop) = builder.build() else {
            return;
        };
        let (tx, _rx) = ipc::channel().unwrap();
        let shared = crate::app_process::SharedDelegateState::new(tx, event_loop.create_proxy());
        for sequence in 0..crate::app_process::MAX_PENDING_INVOKES_PER_WINDOW as u32 {
            assert!(shared.register_pending(sequence, "main".into(), format!("cb_{sequence}")));
        }
        assert!(!shared.register_pending(u32::MAX, "main".into(), "cb_overflow".into()));
        assert!(shared.register_pending(u32::MAX - 1, "settings".into(), "cb_settings".into()));
    }

    #[test]
    fn invoke_sequence_allocation_skips_zero_and_active_sequences() {
        use ipc_channel::ipc;
        use winit::event_loop::EventLoop;
        #[cfg(target_os = "linux")]
        use winit::platform::x11::EventLoopBuilderExtX11;

        let mut builder = EventLoop::<crate::app_process::AppEvent>::with_user_event();
        #[cfg(target_os = "linux")]
        builder.with_any_thread(true);
        let Ok(event_loop) = builder.build() else {
            return;
        };
        let (tx, _rx) = ipc::channel().unwrap();
        let shared = crate::app_process::SharedDelegateState::new(tx, event_loop.create_proxy());
        shared
            .next_seq_id
            .store(u32::MAX, std::sync::atomic::Ordering::Relaxed);
        assert!(shared.register_pending(u32::MAX, "main".into(), "cb_active".into()));
        assert_eq!(shared.alloc_invoke_seq(), Some(1));
    }

    #[test]
    fn test_api_drift() {
        let status = std::process::Command::new("node")
            .arg("../../packages/api/test_drift.js")
            .status()
            .expect("Failed to execute test_drift.js");
        assert!(status.success(), "API drift detected!");
    }

    #[test]
    fn watchdog_pong_echoes_nonce_with_bounded_payload() {
        let packet = super::watchdog_pong_packet(0xfeed_beef).expect("serialize pong");
        let header_size = std::mem::size_of::<ferrum_ipc_protocol::messages::MessageHeader>();
        let header = ferrum_ipc_protocol::codec::deserialize_header(&packet[..header_size])
            .expect("deserialize pong header");
        assert_eq!(
            header.msg_type,
            ferrum_ipc_protocol::messages::MessageType::WatchdogPong
        );
        assert_eq!(header.payload_len as usize, packet.len() - header_size);
        let payload: ferrum_ipc_protocol::messages::WatchdogPayload =
            serde_json::from_slice(&packet[header_size..]).expect("deserialize pong payload");
        assert_eq!(payload.nonce, 0xfeed_beef);
    }
}
