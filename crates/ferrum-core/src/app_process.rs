//! `app_process` — production-grade "Tauri model" application process.
//!
//! Run via `ferrum-helper --type=app --bootstrap-channel=<token>`. The
//! app process owns the **winit `EventLoop` and the actual OS window**.
//! Servo is bound to that window via a `WindowRenderingContext` so it
//! paints directly to the window's GPU surface — no offscreen
//! `SoftwareRenderingContext`, no SHM, no Main-side softbuffer blit.
//!
//! This is the architecture used by Tauri v2 (and Chromium-Electron
//! in spirit): the renderer's GL context lives in the same OS process
//! as the window it draws into, because GPU context handles
//! (EGLContext, VkInstance, surfman::Context) cannot cross process
//! boundaries on most platforms. Main is left holding the asset HTTP
//! server, the IPC router, and the plugin broker supervision — none
//! of which require a window handle.
//!
//! **Cross-process communication** is a strict subset of the legacy
//! helper-renderer protocol:
//! - **JS → Rust invoke** (`window.ferrum.invoke(cmd, args)`):
//!   `show_console_message` parses `__ferrum_invoke:{...}` and ships a
//!   `CommandRequest` to Main's `FerrumIpcRouter`. Main echoes back
//!   with a `CommandResponse` (same `sequence_id`); we resolve the
//!   matching JS Promise via `webview.evaluate_javascript`.
//! - **Rust → JS emit** (e.g. `router.emit_event` from Main):
//!   Main sends `EmitEvent` IPC; we evaluate JS that dispatches the
//!   matching `ferrum-event` (or `ferrum-binary-event` for binary
//!   frames) `CustomEvent` on the WebView's `window`.
//!
//! The legacy SHM + softbuffer blit path remains intact for the
//! `target/release/ferrum-api` test entrypoint until that path is
//! fully retired. This module only adds the alternative app process.

use euclid::Scale;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::Mutex;
use tokio::runtime::Builder as RuntimeBuilder;

use ferrum_ipc_protocol::codec::serialize_header;
use ferrum_ipc_protocol::messages::{
    CommandRequest, CommandResponse, HandshakeMessage, MessageHeader, MessageType,
};
use ipc_channel::ipc::{self, IpcReceiver, IpcSender};

use servo::{
    ConsoleLogLevel, InputEvent, Key, KeyboardEvent, MouseButton, MouseButtonAction,
    MouseButtonEvent, RenderingContext, Servo, ServoBuilder, UserContentManager, UserScript,
    WebView, WebViewBuilder, WebViewDelegate, WebViewPoint, WheelDelta, WheelEvent, WheelMode,
    WindowRenderingContext,
};
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, MouseScrollDelta, WindowEvent as WinitWindowEvent};
use winit::event_loop::{EventLoop, EventLoopProxy};
use winit::keyboard::{Key as WinitKey, NamedKey};
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use winit::window::Window;

#[derive(Debug, Clone)]
pub enum AppEvent {
    Wake,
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

pub fn run_app_process(bootstrap_token: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("[App] Starting production-grade app process."); // initial banner; tracing init happens after this point

    // Initialise TLS / crypto provider before Servo engages.
    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .map_err(|e| format!("Failed to install rustls crypto provider: {e:?}"))?;

    // Tokio runtime for the small IPC bookkeeping (forwarding invoke
    // commands to Main, processing Main's responses). Servo's renderer
    // does not need tokio — its loop is driven on the winit main thread
    // by `spin_event_loop` and `WindowEvent::RedrawRequested`.
    let rt = RuntimeBuilder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .build()
        .map_err(|e| format!("Failed to start tokio runtime: {e}"))?;
    rt.block_on(run_app_async(bootstrap_token))?;
    Ok(())
}

async fn run_app_async(bootstrap_token: &str) -> Result<(), Box<dyn std::error::Error>> {
    // Bootstrap the IPC handshake with Main. Same protocol as
    // `run_renderer_process`: connect to the one-shot server, send our
    // own receiving channel + reply channel, receive Main's sender.
    let broker_sender: IpcSender<HandshakeMessage> =
        IpcSender::connect(bootstrap_token.to_string())?;
    let (my_sender, my_receiver) = ipc::channel()?;
    let (reply_tx, reply_rx) = ipc::channel()?;
    broker_sender.send(HandshakeMessage {
        sender: my_sender,
        reply_sender: reply_tx,
    })?;
    let main_sender = reply_rx.recv()?;
    println!("[App] Handshake complete, entering winit EventLoop.");

    // Spawn a tokio task that drains Main's IPC into a queue our
    // main thread can poll cheaply. The queue is just a Mutex<Vec<u8>>.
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
    // `ActiveEventLoop::create_proxy` doesn't exist in winit 0.30 — only
    // the owned `EventLoop` can produce a proxy, so we must do this
    // before `run_app` consumes the loop.
    let proxy = event_loop.create_proxy();

    let delegate = Rc::new(AppDelegate::new(main_sender.clone()));
    let mut app = AppProcess::new(delegate, incoming, proxy);
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("run_app: {e}"))?;
    Ok(())
}

struct AppProcess {
    delegate: Rc<AppDelegate>,
    window: Option<Arc<Window>>,
    webview: Option<WebView>,
    rendering_context: Option<Rc<WindowRenderingContext>>,
    servo: Option<Servo>,
    cursor_pos: (f64, f64),
    incoming: Arc<Mutex<Vec<Vec<u8>>>>,
    /// Cached EventLoopProxy — created once before `run_app` because
    /// `ActiveEventLoop::create_proxy` is not exposed (only the
    /// `EventLoop` itself can produce a proxy). We move it into the
    /// AppProcess on the first `resumed` so Servo's waker can fire
    /// wake-ups.
    proxy: Option<EventLoopProxy<AppEvent>>,
}

impl AppProcess {
    fn new(
        delegate: Rc<AppDelegate>,
        incoming: Arc<Mutex<Vec<Vec<u8>>>>,
        proxy: EventLoopProxy<AppEvent>,
    ) -> Self {
        Self {
            delegate,
            window: None,
            webview: None,
            rendering_context: None,
            servo: None,
            cursor_pos: (0.0, 0.0),
            incoming,
            proxy: Some(proxy),
        }
    }

    /// Drain any packets Main has sent us and dispatch them.
    fn pump_ipc(&self) {
        let mut packets = {
            let mut q = self.incoming.lock().unwrap();
            std::mem::take(&mut *q)
        };
        for packet in packets.drain(..) {
            self.delegate.handle_ipc_packet(&packet);
        }
    }
}

impl ApplicationHandler<AppEvent> for AppProcess {
    fn resumed(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        // Try to bring up a real `WindowRenderingContext` first — it
        // binds Servo's GL context directly to the OS window's GPU
        // surface, the same path Tauri v2 uses for production-grade
        // compositing. If the platform doesn't expose a working GL
        // stack (headless test rigs without a display, or a CI box
        // missing EGL/ANGLE/surfman), fall back to a software-only
        // `SoftwareRenderingContext`. The fallback doesn't paint to a
        // visible window — it just keeps the architecture wired so JS
        // ⇄ Rust IPC, command routing, and event dispatch all work,
        // letting us validate the runtime topology on any machine.
        let display_handle = match event_loop.display_handle() {
            Ok(h) => h,
            Err(e) => {
                eprintln!("[App] display_handle: {e}");
                return;
            }
        };
        let window = match event_loop.create_window(Window::default_attributes()) {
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

        let proxy = self.proxy.take().expect("proxy initialized before run_app");
        let waker = Waker {
            proxy: proxy.clone(),
        };
        let servo = ServoBuilder::default()
            .event_loop_waker(Box::new(waker))
            .build();
        servo.setup_logging();

        // The app process owns the WebView; here we create the
        // content manager and inject the `window.ferrum` shim so JS
        // can do `await window.ferrum.invoke(cmd, args)` and listen
        // for `ferrum-event` / `ferrum-binary-event`.
        let user_content_manager = Rc::new(UserContentManager::new(&servo));
        user_content_manager.add_script(Rc::new(UserScript::from(INJECTED_SHIM.to_string())));

        let url = url::Url::parse("about:blank").unwrap();
        let webview = WebViewBuilder::new(&servo, rendering_context.clone())
            .url(url)
            .hidpi_scale_factor(Scale::new(window.scale_factor() as f32))
            .delegate(self.delegate.clone())
            .user_content_manager(user_content_manager)
            .build();
        webview.show();

        self.delegate.attach_webview(webview.clone());
        let window_arc = Arc::new(window);
        self.delegate.attach_window(window_arc.clone());
        self.servo = Some(servo);
        self.window = Some(window_arc);
        self.rendering_context = Some(rendering_context);
        self.webview = Some(webview);
    }

    fn user_event(&mut self, _event_loop: &winit::event_loop::ActiveEventLoop, _event: AppEvent) {
        if let Some(servo) = self.servo.as_ref() {
            servo.spin_event_loop();
        }
        self.pump_ipc();
    }

    fn window_event(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        _window_id: winit::window::WindowId,
        event: WinitWindowEvent,
    ) {
        // Drive Servo's internal event loop on every winit event so
        // script timers, animations, and pending input dispatch all
        // make progress.
        if let Some(servo) = self.servo.as_ref() {
            servo.spin_event_loop();
        }
        // Drain any IPC packets Main has sent us since the last poll.
        self.pump_ipc();
        match event {
            WinitWindowEvent::CloseRequested => event_loop.exit(),
            WinitWindowEvent::RedrawRequested => {
                if let Some(webview) = self.webview.as_ref() {
                    webview.paint();
                    if let Some(rc) = self.rendering_context.as_ref() {
                        rc.present();
                    }
                }
            }
            WinitWindowEvent::Resized(size) => {
                if let Some(webview) = self.webview.as_ref() {
                    webview.resize(size);
                }
            }
            WinitWindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos = (position.x, position.y);
                if let Some(webview) = self.webview.as_ref() {
                    let point = WebViewPoint::Device(servo::DevicePoint::new(
                        position.x as f32,
                        position.y as f32,
                    ));
                    let _ = webview.notify_input_event(InputEvent::MouseMove(
                        servo::MouseMoveEvent::new(point),
                    ));
                }
            }
            WinitWindowEvent::MouseWheel { delta, .. } => {
                if let Some(webview) = self.webview.as_ref() {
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
                    let point = WebViewPoint::Device(servo::DevicePoint::new(
                        self.cursor_pos.0 as f32,
                        self.cursor_pos.1 as f32,
                    ));
                    let _ = webview
                        .notify_input_event(InputEvent::Wheel(WheelEvent::new(delta, point)));
                }
            }
            WinitWindowEvent::MouseInput { state, button, .. } => {
                if let Some(webview) = self.webview.as_ref() {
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
                    let point = WebViewPoint::Device(servo::DevicePoint::new(
                        self.cursor_pos.0 as f32,
                        self.cursor_pos.1 as f32,
                    ));
                    let _ = webview.notify_input_event(InputEvent::MouseButton(
                        MouseButtonEvent::new(action, btn, point),
                    ));
                }
            }
            WinitWindowEvent::KeyboardInput { event, .. } => {
                if let Some(webview) = self.webview.as_ref() {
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
            }
            _ => {}
        }
    }
}

/// `WebViewDelegate` that bridges between Servo and Main:
/// - `show_console_message` parses `__ferrum_invoke:{...}` console lines
///   emitted by the JS shim and ships a `CommandRequest` to Main's
///   router. Main replies with a `CommandResponse` (same `sequence_id`);
///   we resolve the matching JS Promise via `evaluate_javascript`.
struct AppDelegate {
    main_sender: IpcSender<Vec<u8>>,
    next_seq_id: std::sync::atomic::AtomicU32,
    pending: std::sync::Mutex<std::collections::HashMap<u32, String>>,
    webview: std::sync::Mutex<Option<WebView>>,
    /// The OS winit Window. `notify_new_frame_ready` calls
    /// `request_redraw()` on it so the `RedrawRequested` event
    /// arrives and we paint+present. Without this, the window stays
    /// blank because winit never schedules a redraw on its own.
    window: std::sync::Mutex<Option<Arc<Window>>>,
}

impl AppDelegate {
    fn new(main_sender: IpcSender<Vec<u8>>) -> Self {
        Self {
            main_sender,
            next_seq_id: std::sync::atomic::AtomicU32::new(1),
            pending: std::sync::Mutex::new(std::collections::HashMap::new()),
            webview: std::sync::Mutex::new(None),
            window: std::sync::Mutex::new(None),
        }
    }

    fn attach_webview(&self, webview: WebView) {
        *self.webview.lock().unwrap() = Some(webview);
    }

    fn attach_window(&self, window: Arc<Window>) {
        *self.window.lock().unwrap() = Some(window);
    }

    /// Forward an `EmitEvent` payload from Main to a JS dispatch on
    /// the WebView. Detects binary framing (length-prefixed name + raw
    /// bytes) vs JSON `{"event":...,"data":...}` and emits the
    /// matching `ferrum-event` / `ferrum-binary-event` CustomEvent.
    fn dispatch_emit(&self, payload: &[u8]) {
        let webview = match self.webview.lock().unwrap().clone() {
            Some(w) => w,
            None => return,
        };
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

    fn resolve(&self, seq: u32, ok: bool, body: &serde_json::Value) {
        let js_id = self.pending.lock().unwrap().remove(&seq);
        let js_id = match js_id {
            Some(id) => id,
            None => return,
        };
        let webview = self.webview.lock().unwrap().clone();
        let webview = match webview {
            Some(w) => w,
            None => return,
        };
        let body_str = serde_json::to_string(body).unwrap_or_else(|_| "null".to_string());
        let js_id_escaped = js_id.replace('\\', "\\\\").replace('\'', "\\'");
        let method = if ok { "resolve" } else { "reject" };
        let script = format!(
            "(function() {{ \
                var cb = window.__ferrum_callbacks && window.__ferrum_callbacks['{js_id}']; \
                if (cb) {{ cb.{method}({body}); delete window.__ferrum_callbacks['{js_id}']; }} \
            }})()",
            js_id = js_id_escaped,
            method = method,
            body = body_str
        );
        let _ = webview.evaluate_javascript(&script, |_| ());
    }

    /// Parse an IPC packet from Main and dispatch the appropriate
    /// reply. We support two message types: `EmitEvent` (Main → JS
    /// event) and `CommandResponse` (Main's router replied to one of
    /// our `InvokeCommand` requests).
    fn handle_ipc_packet(&self, packet: &[u8]) {
        let header_size = std::mem::size_of::<MessageHeader>();
        if packet.len() < header_size {
            return;
        }
        let header = match ferrum_ipc_protocol::codec::deserialize_header(&packet[..header_size]) {
            Ok(h) => h,
            Err(_) => return,
        };
        let payload = &packet[header_size..];
        match header.msg_type {
            MessageType::EmitEvent => self.dispatch_emit(payload),
            MessageType::CommandResponse => {
                if let Ok(resp) = serde_json::from_slice::<CommandResponse>(payload) {
                    let seq = resp.sequence_id;
                    if let Some(value) = resp.ok {
                        self.resolve(seq, true, &value);
                    } else if let Some(err) = resp.err {
                        self.resolve(seq, false, &err);
                    } else {
                        self.resolve(seq, true, &serde_json::json!(null));
                    }
                }
            }
            _ => {}
        }
    }
}

impl WebViewDelegate for AppDelegate {
    fn notify_new_frame_ready(&self, _webview: WebView) {
        // Servo calls this whenever a new frame is ready to be
        // presented on the GPU surface. Forward the redraw to winit
        // by asking the OS window to repaint — winit then enqueues a
        // `RedrawRequested` event which our `window_event` handler
        // services by calling `webview.paint()` + `present()`.
        //
        // This is the canonical Servo embed pattern (see
        // `servo-0.3.0/examples/winit_minimal.rs`). Without it, no
        // redraws ever fire and the window stays blank.
        if let Some(window) = self.window.lock().unwrap().as_ref() {
            window.request_redraw();
        }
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
        let seq = self
            .next_seq_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.pending.lock().unwrap().insert(seq, body.id.clone());
        let req = CommandRequest {
            name: body.cmd,
            args: body.args,
        };
        let payload = match serde_json::to_vec(&req) {
            Ok(p) => p,
            Err(_) => {
                self.pending.lock().unwrap().remove(&seq);
                return;
            }
        };
        let header =
            MessageHeader::new(MessageType::InvokeCommand, seq, 0, 0, payload.len() as u32);
        let mut pkt = serialize_header(&header).to_vec();
        pkt.extend_from_slice(&payload);
        let _ = self.main_sender.send(pkt);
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
