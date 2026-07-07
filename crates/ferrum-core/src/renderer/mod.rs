pub mod constellation;

use dpi::PhysicalSize;
use euclid::Scale;
use servo::{
    ConsoleLogLevel, DeviceIntPoint, DeviceIntRect, DevicePoint, EventLoopWaker, InputEvent, Key,
    KeyState, KeyboardEvent, MouseButton, MouseButtonAction, MouseButtonEvent, MouseMoveEvent,
    Preferences, RenderingContext, Servo, ServoBuilder, SoftwareRenderingContext, WebView,
    WebViewBuilder, WebViewDelegate, WebViewPoint, WheelDelta, WheelEvent, WheelMode,
};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use url::Url;

pub struct InteractiveRegion {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub command: String,
}

/// A high-performance HTML/CSS renderer powered by the Servo engine.
/// Unlike a WebView, this is a bundled engine providing Electron-like consistency and power.
pub struct ServoRenderer {
    servo: Servo,
    rendering_context: Rc<dyn RenderingContext>,
    webview: WebView,
    delegate: Rc<FrameDelegate>,
    /// Internal Servo/GL framebuffer size. Updated by `resize()`. The
    /// underlying swap chain is recreated on change which clears the
    /// framebuffer to zero.
    size: PhysicalSize<u32>,
    /// HiDPI scale ratio reported by the host OS window (1.0 for
    /// standard-density displays, 2.0 for typical retina/HiDPI). Mouse
    /// coordinates we receive from winit arrive in **device** pixels;
    /// Servo's hit-tester expects them in the same coordinate space
    /// the `hidpi_scale_factor` was set with — i.e. CSS pixels when
    /// `scale > 1`. We divide device-pixel coords by this ratio before
    /// forwarding so a click on the visual midpoint of a button
    /// actually lands on the CSS-pixel midpoint of that button.
    scale_factor: f32,
    cursor_pos: (u32, u32),
    /// Counts frames actually painted. Used by `render_frame` to force a
    /// warm-up of the first one or two frames so the user always sees
    /// something quickly after `InitializeRenderer`.
    frame_count: u32,
}

impl ServoRenderer {
    pub fn new(
        width: u32,
        height: u32,
        html_content: String,
        main_sender: IpcSender<Vec<u8>>,
        scale_factor: f32,
    ) -> Result<Self, String> {
        println!("[Ferrumite] Bootstrapping Servo engine (offscreen rendering)...");

        rustls::crypto::aws_lc_rs::default_provider()
            .install_default()
            .map_err(|e| format!("Failed to install rustls crypto provider: {e:?}"))?;

        let size = PhysicalSize { width, height };
        let rendering_context = Rc::new(
            SoftwareRenderingContext::new(size)
                .map_err(|e| format!("Failed to create SoftwareRenderingContext: {e:?}"))?,
        );
        rendering_context
            .make_current()
            .map_err(|e| format!("Failed to make rendering context current: {e:?}"))?;

        let mut preferences = Preferences::default();
        preferences.layout_grid_enabled = true;
        preferences.layout_columns_enabled = true;
        preferences.layout_writing_mode_enabled = true;
        preferences.layout_container_queries_enabled = true;
        preferences.layout_css_attr_enabled = true;
        preferences.dom_visual_viewport_enabled = true;
        preferences.dom_adoptedstylesheet_enabled = true;
        // Servo defaults to honoring system proxy env vars which can break
        // localhost fetches from the embedded asset server. Match the
        // pattern used in servo-0.3.0 tests/common/mod.rs.
        preferences.network_http_proxy_uri = String::new();
        preferences.network_https_proxy_uri = String::new();

        let waker = RenderWaker::default();
        let servo = ServoBuilder::default()
            .event_loop_waker(Box::new(waker.clone()))
            .preferences(preferences)
            .build();
        servo.setup_logging();

        let delegate = Rc::new(FrameDelegate::new(main_sender.clone()));
        // `html_content` is the resolved URL string from the embedded axum
        // asset server (e.g. http://127.0.0.1:34821/index.html). Servo can
        // fetch and parse it directly. We must NOT wrap it in a `data:`
        // scheme — that would percent-encode the URL into the page body,
        // which is why the rendered output looked like dotted garbage.
        let url = Url::parse(&html_content)
            .map_err(|e| format!("Failed to parse window URL '{}': {e}", html_content))?;

        let webview = WebViewBuilder::new(&servo, rendering_context.clone())
            .url(url)
            .hidpi_scale_factor(Scale::new(scale_factor))
            .delegate(delegate.clone())
            .build();

        // Hand the WebView to the delegate so `show_console_message` can
        // later evaluate JS to resolve JS Promises when Main replies.
        delegate.set_webview(webview.clone());

        webview.show();

        Ok(Self {
            servo,
            rendering_context,
            webview,
            delegate,
            size,
            scale_factor: scale_factor.max(1.0),
            cursor_pos: (0, 0),
            frame_count: 0,
        })
    }

    /// Reload the WebView with a different URL (e.g. a new asset-server
    /// URL after configuration changes).
    pub fn set_content(&mut self, content: String) {
        if let Ok(url) = Url::parse(&content) {
            self.webview.load(url);
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let size = PhysicalSize { width, height };
        self.size = size;
        // Do NOT call `self.rendering_context.resize(size)` here. Webview::resize
        // below delegates to `Painter::resize_rendering_context`, which checks
        // `self.rendering_context.size() == new_size` and short-circuits if
        // they match. If we resize the rendering context first, the
        // short-circuit fires and Servo skips the layout reflow
        // (`send_transaction` + `set_needs_repaint(Resize)`), so the HTML
        // stays frozen at the previous viewport. Let Webview::resize handle
        // the rendering-context resize internally as part of the same call.
        self.webview.resize(size);
    }

    pub fn handle_scroll(&mut self, _dx: i32, dy: i32) {
        let point = DevicePoint::new(self.cursor_pos.0 as f32, self.cursor_pos.1 as f32);
        let delta = WheelDelta {
            x: 0.0,
            y: dy as f64,
            z: 0.0,
            mode: WheelMode::DeltaPixel,
        };
        self.webview
            .notify_input_event(InputEvent::Wheel(WheelEvent::new(delta, point.into())));
    }

    pub fn handle_hover(&mut self, _x: u32, _y: u32) {
        self.cursor_pos = (_x, _y);
        let point = DevicePoint::new(_x as f32, _y as f32);
        self.webview
            .notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(point.into())));
    }

    pub fn handle_mouse_click(&mut self, _x: u32, _y: u32) -> Option<(String, u32)> {
        let point = DevicePoint::new(_x as f32, _y as f32);
        let device_point: WebViewPoint = point.into();
        self.webview
            .notify_input_event(InputEvent::MouseButton(MouseButtonEvent::new(
                MouseButtonAction::Down,
                MouseButton::Left,
                device_point,
            )));
        self.webview
            .notify_input_event(InputEvent::MouseButton(MouseButtonEvent::new(
                MouseButtonAction::Up,
                MouseButton::Left,
                device_point,
            )));
        None
    }

    pub fn handle_keyboard_event(&mut self, _is_backspace: bool, _text: String) {
        let key = if _is_backspace {
            Key::Named(servo::NamedKey::Backspace)
        } else if !_text.is_empty() {
            Key::Character(_text)
        } else {
            return;
        };

        let key_down = KeyboardEvent::from_state_and_key(KeyState::Down, key.clone());
        let key_up = KeyboardEvent::from_state_and_key(KeyState::Up, key);

        self.webview
            .notify_input_event(InputEvent::Keyboard(key_down));
        self.webview
            .notify_input_event(InputEvent::Keyboard(key_up));
    }

    pub fn handle_response(&mut self, data: String) {
        println!("[Servo] Received Command Response: {}", data);
    }

    pub fn handle_emit_event(&mut self, data: String) {
        println!("[Servo] Received Emitted Event: {}", data);
    }

    /// Renders a frame using Servo's output into the provided RGBA buffer.
    pub fn render_frame(&mut self, buffer: &mut [u8], width: u32, height: u32) -> bool {
        self.servo.spin_event_loop();

        let is_resized = width != self.size.width || height != self.size.height;
        if is_resized {
            self.resize(width, height);
        }

        // Paint only when Servo signals a new frame is ready, when something
        // is animating, when the WebView was just resized, or on the first two
        // calls (warmup so the user always sees something immediately). This
        // matches the Servo-idiomatic pattern in `examples/winit_minimal.rs`
        // and avoids burning CPU re-rendering a settled scene.
        let frame_warmup = self.frame_count < 2;
        let should_render = is_resized
            || self.delegate.take_frame_ready()
            || self.webview.clone().animating()
            || frame_warmup;
        if !should_render {
            return false;
        }
        self.frame_count = self.frame_count.saturating_add(1);

        // The SoftwareRenderingContext must be current on this thread before
        // each paint cycle; otherwise prepare_for_rendering / read_to_image
        // silently return None. Re-make-current defensively.
        if let Err(e) = self.rendering_context.make_current() {
            eprintln!("[ServoRenderer] make_current() failed: {e:?}");
            return false;
        }
        self.rendering_context.prepare_for_rendering();
        self.webview.paint();

        let rect = DeviceIntRect::new(
            DeviceIntPoint::new(0, 0),
            DeviceIntPoint::new(width as i32, height as i32),
        );

        if let Some(image) = self.rendering_context.read_to_image(rect) {
            let raw = image.as_raw();
            // Paint into the top-left (width × height) sub-region of the
            // fixed-size shared buffer. The SHM is allocated ONCE at boot by
            // Main at MAX_FRAME_W * MAX_FRAME_H, so it is always large enough
            // — we never recreate it on resize.
            let row_bytes = (width as usize) * 4;
            let rows = raw.len() / row_bytes;
            if rows > 0 {
                for row in 0..rows {
                    let src_off = row * row_bytes;
                    let dst_off = row * row_bytes; // SHM stride within painted region == row_bytes
                    if dst_off + row_bytes <= buffer.len() {
                        buffer[dst_off..dst_off + row_bytes]
                            .copy_from_slice(&raw[src_off..src_off + row_bytes]);
                    }
                }
            }
        } else {
            eprintln!(
                "[ServoRenderer] read_to_image returned None for rect {:?} (size {}x{})",
                rect, width, height
            );
        }

        self.rendering_context.present();
        true
    }
}

use ferrum_ipc_protocol::messages::{
    CommandRequest, GpuCompositeFramePayload, HandshakeMessage, HoverEventPayload,
    InitializeRendererPayload, KeyboardEventPayload, MessageHeader, MessageType, MouseEventPayload,
    ResizeRendererPayload, ScrollEventPayload,
};
use ferrum_shm::{ShmChannel, ShmSegmentType};
use ipc_channel::ipc::{self, IpcReceiver, IpcSender};

pub fn run_renderer_process(bootstrap_token: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("[Renderer Node] Starting isolated Servo Renderer process.");

    // 1. Connect to main via IpcSender::connect(bootstrap_token)
    let broker_sender: IpcSender<HandshakeMessage> =
        IpcSender::connect(bootstrap_token.to_string())?;

    // Create our receiving channel
    let (my_sender, my_receiver) = ipc::channel()?;
    let (reply_tx, reply_rx) = ipc::channel()?;

    broker_sender.send(HandshakeMessage {
        sender: my_sender,
        reply_sender: reply_tx,
    })?;

    // Get the sender back from Main
    let main_sender = reply_rx.recv()?;
    println!("[Renderer Node] Handshake complete.");

    let mut renderer: Option<ServoRenderer> = None;
    let mut shm: Option<ShmChannel> = None;
    let mut width: u32 = 800;
    let mut height: u32 = 600;
    let mut frame_id: u64 = 0;

    // 5. Enter event loop
    loop {
        // Poll the IPC receiver without blocking forever, allowing Servo to render
        let packet_res = my_receiver.try_recv();

        if let Ok(packet) = packet_res {
            let header_size = std::mem::size_of::<MessageHeader>();
            if packet.len() >= header_size {
                if let Ok(header) =
                    ferrum_ipc_protocol::codec::deserialize_header(&packet[..header_size])
                {
                    let payload = &packet[header_size..];
                    match header.msg_type {
                        MessageType::InitializeRenderer => {
                            if let Ok(init) =
                                serde_json::from_slice::<InitializeRendererPayload>(payload)
                            {
                                println!(
                                    "[Renderer Node] Received InitializeRenderer. OS ID: {}",
                                    init.shm_info.os_id
                                );
                                width = init.shm_info.width;
                                height = init.shm_info.height;

                                // Create ShmChannel
                                match ShmChannel::create(
                                    &init.shm_info.os_id,
                                    ShmSegmentType::FrameBuffer {
                                        width,
                                        height,
                                        stride: width * 4,
                                    },
                                    init.shm_info.size,
                                ) {
                                    Ok(s) => {
                                        shm = Some(s);
                                    }
                                    Err(e) => eprintln!(
                                        "[Renderer Node] Failed to create ShmChannel: {:?}",
                                        e
                                    ),
                                }

                                // Create ServoRenderer
                                match ServoRenderer::new(
                                    width,
                                    height,
                                    init.shm_info.html_content,
                                    main_sender.clone(),
                                    init.shm_info.scale_factor.max(1.0),
                                ) {
                                    Ok(r) => renderer = Some(r),
                                    Err(e) => eprintln!(
                                        "[Renderer Node] Failed to create ServoRenderer: {:?}",
                                        e
                                    ),
                                }
                            }
                        }
                        MessageType::ResizeRenderer => {
                            if let Ok(resize) =
                                serde_json::from_slice::<ResizeRendererPayload>(payload)
                            {
                                println!(
                                    "[Renderer Node] Received ResizeRenderer: {}x{}",
                                    resize.width, resize.height
                                );
                                width = resize.width;
                                height = resize.height;
                                if let Some(r) = renderer.as_mut() {
                                    r.resize(width, height);
                                }
                                // SHM is allocated ONCE at boot at MAX size by
                                // Main; we never recreate it on resize. The
                                // renderer simply paints the next frame into
                                // the resized Servo framebuffer, into the
                                // top-left (width × height) sub-region of the
                                // fixed SHM. Main blits the visible sub-region.
                            }
                        }
                        MessageType::MouseEvent => {
                            if let Ok(mouse) = serde_json::from_slice::<MouseEventPayload>(payload)
                            {
                                if let Some(r) = renderer.as_mut() {
                                    // simple mapping: if state == 1 (Down), else Up (handled via click for now)
                                    r.handle_mouse_click(mouse.x, mouse.y);
                                }
                            }
                        }
                        MessageType::KeyboardEvent => {
                            if let Ok(kb) = serde_json::from_slice::<KeyboardEventPayload>(payload)
                            {
                                if let Some(r) = renderer.as_mut() {
                                    r.handle_keyboard_event(kb.is_backspace, kb.text);
                                }
                            }
                        }
                        MessageType::HoverEvent => {
                            if let Ok(hover) = serde_json::from_slice::<HoverEventPayload>(payload)
                            {
                                if let Some(r) = renderer.as_mut() {
                                    r.handle_hover(hover.x, hover.y);
                                }
                            }
                        }
                        MessageType::ScrollEvent => {
                            if let Ok(scroll) =
                                serde_json::from_slice::<ScrollEventPayload>(payload)
                            {
                                if let Some(r) = renderer.as_mut() {
                                    r.handle_scroll(scroll.dx, scroll.dy);
                                }
                            }
                        }
                        MessageType::Shutdown => {
                            println!("[Renderer Node] Shutting down.");
                            break;
                        }
                        // `event:emit` from Main → WebView. Main's
                        // `FerrumIpcRouter::emit_event` dispatches this
                        // with payload shaped `{ "event": "...", "data":
                        // <anything> }`. We synthesize a JS dispatch
                        // that matches the listener installed by the
                        // `window.ferrum` shim in `get_injected_js`:
                        //
                        //     window.dispatchEvent(
                        //       new CustomEvent('ferrum-event', {
                        //         detail: { event: '...', data: ... }
                        //       }));
                        //
                        // Then we also drain the legacy `JS_QUEUE` if
                        // anything was queued (so any pre-existing
                        // JS-script pushes from Main run too). Note that
                        // the JS shim also subscribes to a separate
                        // `ferrum-binary-event` for binary events; we
                        // map `EmitEvent` with non-object payload to
                        // `ferrum-event` so the existing shim catches
                        // it. Real EventEmitters would warrant a
                        // dedicated `MessageType`, but for the demo
                        // index.html this works.
                        MessageType::EmitEvent => {
                            if let Some(r) = renderer.as_ref() {
                                // Detect binary vs JSON framing. Binary
                                // packets from `emit_binary_event` are
                                // `[name_len: u32 BE][name bytes][body bytes]`.
                                // JSON packets from `emit_event` are a
                                // single `{"event":"...","data":...}`
                                // serde-encoded object. We disambiguate
                                // by checking that the first 4 bytes parse
                                // as a name length that fits the remaining
                                // payload AND the name bytes are
                                // printable ASCII (the JSON sender never
                                // produces a length-prefixed frame).
                                let parsed_binary = {
                                    if payload.len() >= 4 {
                                        let name_len = u32::from_be_bytes([
                                            payload[0], payload[1], payload[2], payload[3],
                                        ])
                                            as usize;
                                        let name_end = 4usize.saturating_add(name_len);
                                        if name_end <= payload.len() {
                                            let name_bytes = &payload[4..name_end];
                                            if !name_bytes.is_empty()
                                                && name_bytes.iter().all(|&b| {
                                                    b.is_ascii_graphic() || b == b'_' || b == b'-'
                                                })
                                            {
                                                Some((name_bytes, name_end))
                                            } else {
                                                None
                                            }
                                        } else {
                                            None
                                        }
                                    } else {
                                        None
                                    }
                                };

                                if let Some((name_bytes, name_end)) = parsed_binary {
                                    // Binary path: decode the name + body
                                    // and emit a `ferrum-binary-event` with
                                    // the body bytes as a JS `ArrayBuffer`.
                                    let name_str = String::from_utf8_lossy(name_bytes).to_string();
                                    let body_bytes = &payload[name_end..];
                                    // Escape name for safe JS string
                                    // interpolation inside a single-quoted
                                    // template literal.
                                    let name_escaped =
                                        name_str.replace('\\', "\\\\").replace('\'', "\\'");
                                    let hex: String =
                                        body_bytes.iter().map(|b| format!("{:02x}", b)).collect();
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
                                    let _ = r.webview.evaluate_javascript(&script, |_| ());
                                } else {
                                    // JSON path: dispatch `ferrum-event`
                                    // with the whole payload as `detail`.
                                    let body_str = match serde_json::from_slice::<serde_json::Value>(
                                        payload,
                                    ) {
                                        Ok(v) => serde_json::to_string(&v)
                                            .unwrap_or_else(|_| "null".to_string()),
                                        Err(_) => "null".to_string(),
                                    };
                                    let script = format!(
                                        "window.dispatchEvent(new CustomEvent('ferrum-event', \
                                         {{ detail: {body} }}));",
                                        body = body_str
                                    );
                                    let _ = r.webview.evaluate_javascript(&script, |_| ());
                                }

                                // Drain legacy JS script queue for
                                // any pre-existing `push_js_script` calls.
                                while let Some(script) = crate::ipc::pop_js_script() {
                                    if let Some(r2) = renderer.as_ref() {
                                        let _ = r2.webview.evaluate_javascript(&script, |_| ());
                                    }
                                }
                            }
                        }
                        // Main's router echoes a `CommandResponse` for
                        // every `InvokeCommand` we forward. Decode the
                        // `Ok | Err` wrapper that Main emits from
                        // `run_loop()`, look up the JS callback id from
                        // the sequence_id, and evaluate JS that
                        // resolves (or rejects) the originating Promise.
                        MessageType::CommandResponse => {
                            if let Ok(resp) = serde_json::from_slice::<serde_json::Value>(payload) {
                                // Main emits either `{ "ok": <value> }` or
                                // `{ "err": <value> }`. Pick the right
                                // branch and surface the inner payload
                                // to JS as-is (object / array / string
                                // / number).
                                if let Some(delegate) =
                                    renderer.as_ref().map(|r| r.delegate.clone())
                                {
                                    if let Some(ok_val) = resp.get("ok") {
                                        delegate.resolve_invoke(header.sequence_id, true, ok_val);
                                    } else if let Some(err_val) = resp.get("err") {
                                        delegate.resolve_invoke(header.sequence_id, false, err_val);
                                    } else {
                                        // Unexpected shape — treat as
                                        // resolved with the body itself.
                                        delegate.resolve_invoke(header.sequence_id, true, &resp);
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        } else if let Err(ipc_channel::ipc::TryRecvError::IpcError(
            ipc_channel::ipc::IpcError::Disconnected,
        )) = packet_res
        {
            break;
        }

        // After processing IPC (or if none), render the frame
        let mut rendered_this_iteration = false;
        if let (Some(r), Some(s)) = (renderer.as_mut(), shm.as_mut()) {
            let buffer = unsafe { s.segment.as_mut_slice() };
            if r.render_frame(buffer, width, height) {
                rendered_this_iteration = true;
                frame_id += 1;
                // Notify GPU via Main
                let composite = GpuCompositeFramePayload {
                    shm_segment_id: s.segment.get_os_id().to_string(),
                    frame_id,
                };
                let payload_bytes = serde_json::to_vec(&composite).unwrap_or_default();
                let out_header = MessageHeader::new(
                    MessageType::GpuCompositeFrame,
                    0,
                    0,
                    0,
                    payload_bytes.len() as u32,
                );
                let mut out_packet =
                    ferrum_ipc_protocol::codec::serialize_header(&out_header).to_vec();
                out_packet.extend_from_slice(&payload_bytes);
                let _ = main_sender.send(out_packet);
            }
        } else {
            // Sleep briefly if we haven't initialized yet to avoid 100% CPU
            std::thread::sleep(std::time::Duration::from_millis(5));
            continue;
        }

        // When no frame was painted this iteration, give the scheduler a
        // short break instead of busy-looping the IPC receiver. Servo's
        // event-loop waker will fire `notify_new_frame_ready` whenever a
        // new frame is needed; we just poll slower on idle so we don't
        // burn a whole core.
        if !rendered_this_iteration {
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    }

    Ok(())
}

#[derive(Default, Clone)]
struct RenderWaker {
    pending: Arc<AtomicBool>,
}

impl EventLoopWaker for RenderWaker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }

    fn wake(&self) {
        self.pending.store(true, Ordering::Release);
    }
}

/// Tracks paint readiness and forwards JS console messages — specifically
/// the `__ferrum_invoke:{"id":...,"cmd":...,"args":...}` JSON emitted by
/// the `window.ferrum` shim — to Main as `InvokeCommand` packets. Maps the
/// resulting `sequence_id` back to the JS-side callback id so the
/// `CommandResponse` from Main can resolve the exact JS Promise.
struct FrameDelegate {
    frame_ready: AtomicBool,
    next_seq_id: AtomicU32,
    main_sender: IpcSender<Vec<u8>>,
    // For each in-flight InvokeCommand, remember the JS callback id keyed
    // by the numeric sequence_id Main will echo back in CommandResponse.
    // Guarded by a Mutex so `show_console_message` (Servo's paint thread
    // or script thread) and the renderer's IPC loop can both access it.
    pending: std::sync::Mutex<std::collections::HashMap<u32, String>>,
    // WebView is required to evaluate JS and resolve the matching promise;
    // set after ServoRenderer::new completes, before any user-invoked
    // command can fire.
    webview: std::sync::Mutex<Option<WebView>>,
}

impl FrameDelegate {
    fn new(main_sender: IpcSender<Vec<u8>>) -> Self {
        Self {
            frame_ready: AtomicBool::new(false),
            next_seq_id: AtomicU32::new(1),
            main_sender,
            pending: std::sync::Mutex::new(std::collections::HashMap::new()),
            webview: std::sync::Mutex::new(None),
        }
    }

    /// Called by ServoRenderer after the WebView is built and ready. Until
    /// this is set, command responses cannot resolve their JS Promises.
    fn set_webview(&self, webview: WebView) {
        *self.webview.lock().unwrap() = Some(webview);
    }

    /// Resolve (or reject) an outstanding JS Promise for the given
    /// `sequence_id`. Looks up the JS callback id in the pending map,
    /// evaluates `window.__ferrum_callbacks[id].{resolve,reject}(...)`,
    /// then drops the entry.
    fn resolve_invoke(&self, sequence_id: u32, ok: bool, body: &serde_json::Value) {
        let js_id = self.pending.lock().unwrap().remove(&sequence_id);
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
        // Escape the JS callback id for safe injection inside a single
        // single-quoted JS string. The id comes from user-supplied JS
        // (the `Math.random()`-based value emitted by the shim), so it
        // could theoretically contain a quote character that would break
        // out of the string. We defensively escape both single-quote
        // and backslash; other characters are safe inside a JS string.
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
        // Use a fire-and-forget closure-shaped evaluation. Servo's
        // `evaluate_javascript` takes a callback; we pass a no-op.
        let _ = webview.evaluate_javascript(&script, |_| ());
    }

    fn take_frame_ready(&self) -> bool {
        self.frame_ready.swap(false, Ordering::AcqRel)
    }
}

// The renderer-side FrameDelegate is a plain flag — we don't need IPC
// round-trips just to tell Main "I have a new frame"; the renderer's
// loop emits `GpuCompositeFrame` to Main after every successful paint,
// and Main's `Wake` handler already calls `request_redraw()` for every
// window. So the existing wake-based Main loop drives the blit.
//
// In addition to paint notifications, FrameDelegate is the JS ⇄ Rust
// bridge. It intercepts `__ferrum_invoke:...` console messages emitted
// by the injected `window.ferrum` shim and forwards each one to Main as
// an `InvokeCommand` IPC, which Main's router already routes to the
// user-registered handler. Main replies via `CommandResponse`; in this
// stage we forward only — promise-resolution from the response will be
// wired in a follow-up commit.
impl WebViewDelegate for FrameDelegate {
    fn notify_new_frame_ready(&self, _webview: WebView) {
        self.frame_ready.store(true, Ordering::Release);
    }

    fn show_console_message(&self, _webview: WebView, _level: ConsoleLogLevel, message: String) {
        const PREFIX: &str = "__ferrum_invoke:";
        let Some(json_str) = message.strip_prefix(PREFIX) else {
            return;
        };

        #[derive(serde::Deserialize)]
        struct InvokeBody {
            // The JS shim generates an id like `cb_a8f3b2c` via
            // Math.random().toString(36). We stash it keyed by our
            // numeric `seq_id` so the `CommandResponse` from Main
            // can resolve the exact JS Promise.
            id: String,
            cmd: String,
            #[serde(default)]
            args: serde_json::Value,
        }

        let Ok(body) = serde_json::from_str::<InvokeBody>(json_str) else {
            return;
        };

        let seq_id = self.next_seq_id.fetch_add(1, Ordering::Relaxed);
        // Remember the JS callback id so a later `CommandResponse`
        // carrying this `seq_id` can resolve (or reject) the JS Promise.
        self.pending.lock().unwrap().insert(seq_id, body.id.clone());

        let req = CommandRequest {
            name: body.cmd,
            args: body.args,
        };
        let payload = match serde_json::to_vec(&req) {
            Ok(p) => p,
            Err(_) => {
                self.pending.lock().unwrap().remove(&seq_id);
                return;
            }
        };
        let header = MessageHeader::new(
            MessageType::InvokeCommand,
            seq_id,
            0, // plugin_id field is unused for routed invoke frames today
            0,
            payload.len() as u32,
        );
        let mut packet = ferrum_ipc_protocol::codec::serialize_header(&header).to_vec();
        packet.extend_from_slice(&payload);
        if self.main_sender.send(packet).is_err() {
            // The send failed (Main disconnected). Reject the JS Promise
            // so the caller doesn't hang forever.
            self.resolve_invoke(
                seq_id,
                false,
                &serde_json::json!("Ferrumite IPC bridge disconnected"),
            );
        }
    }
}
