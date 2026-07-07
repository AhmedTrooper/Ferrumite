pub mod constellation;

use dpi::PhysicalSize;
use euclid::Scale;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use servo::{
    DeviceIntPoint, DeviceIntRect, DevicePoint, EventLoopWaker, InputEvent, Key, KeyState,
    KeyboardEvent, MouseButton, MouseButtonAction, MouseButtonEvent, MouseMoveEvent, Preferences,
    RenderingContext, Servo, ServoBuilder, SoftwareRenderingContext, WebView, WebViewBuilder,
    WebViewDelegate, WebViewPoint, WheelDelta, WheelEvent, WheelMode,
};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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
    /// Size of the most recent successfully painted frame in SHM. Used by
    /// `render_frame` to detect "the caller wants a different size than the
    /// SHM still holds" so we trigger a repaint even when `is_resized` would
    /// compare equal (Servo's internal framebuffer already matches).
    last_painted_size: PhysicalSize<u32>,
    cursor_pos: (u32, u32),
    /// Counts frames actually painted. Used by `render_frame` to force a
    /// warm-up of the first one or two frames so the user always sees
    /// something quickly after `InitializeRenderer`.
    frame_count: u32,
}

impl ServoRenderer {
    pub fn new(width: u32, height: u32, html_content: String) -> Result<Self, String> {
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

        let waker = RenderWaker::default();
        let servo = ServoBuilder::default()
            .event_loop_waker(Box::new(waker.clone()))
            .preferences(preferences)
            .build();
        servo.setup_logging();

        let delegate = Rc::new(FrameDelegate::default());
        let url = html_to_data_url(&html_content)
            .map_err(|e| format!("Failed to build data URL: {e}"))?;

        let webview = WebViewBuilder::new(&servo, rendering_context.clone())
            .url(url)
            .hidpi_scale_factor(Scale::new(1.0))
            .delegate(delegate.clone())
            .build();

        webview.show();

        Ok(Self {
            servo,
            rendering_context,
            webview,
            delegate,
            size,
            last_painted_size: PhysicalSize::new(0, 0),
            cursor_pos: (0, 0),
            frame_count: 0,
        })
    }

    /// Loads and parses HTML content using Servo's Script and Layout threads.
    pub fn set_content(&mut self, content: String) {
        if let Ok(url) = html_to_data_url(&content) {
            self.webview.load(url);
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let size = PhysicalSize { width, height };
        self.size = size;
        self.rendering_context.resize(size);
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

        let is_servo_resize = width != self.size.width || height != self.size.height;
        if is_servo_resize {
            self.resize(width, height);
        }

        // The SHM backing this buffer may have been recreated by the Main
        // side at a new size; in that case the bytes are fresh (zeros). Track
        // what we most recently wrote into the SHM separately from Servo's
        // internal framebuffer size so we can detect "SHM was just recreated,
        // need to repaint" independently of "Servo framebuffer just resized".
        let is_buffer_resize =
            width != self.last_painted_size.width || height != self.last_painted_size.height;

        // Render on resize, when Servo has signaled a new frame, when an
        // animation is in flight, on the first two frames (warmup), or when
        // the SHM we are about to write into doesn't yet hold the size we
        // expect.
        let frame_warmup = self.frame_count < 2;
        let should_render = is_servo_resize
            || is_buffer_resize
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
            if raw.len() == buffer.len() {
                buffer.copy_from_slice(raw);
            } else {
                let copy_len = raw.len().min(buffer.len());
                buffer[..copy_len].copy_from_slice(&raw[..copy_len]);
            }
            self.last_painted_size = PhysicalSize::new(width, height);
        } else {
            // Surface this so future silent-failure cases are diagnosable.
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
    GpuCompositeFramePayload, HandshakeMessage, HoverEventPayload, InitializeRendererPayload,
    KeyboardEventPayload, MessageHeader, MessageType, MouseEventPayload, ResizeRendererPayload,
    ScrollEventPayload,
};
use ferrum_shm::{FerrumShm, ShmChannel, ShmSegmentType};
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
    let mut shm_os_id: Option<String> = None;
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
                                        shm_os_id = Some(init.shm_info.os_id.clone());
                                    }
                                    Err(e) => eprintln!(
                                        "[Renderer Node] Failed to create ShmChannel: {:?}",
                                        e
                                    ),
                                }

                                // Create ServoRenderer
                                match ServoRenderer::new(width, height, init.shm_info.html_content)
                                {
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
                                // Recreate the SHM segment at the new size so the
                                // Main-side softbuffer blit reads the correct byte
                                // count. We unlink the prior segment first because
                                // shm_open with an existing id fails on POSIX.
                                if let Some(ref os_id) = shm_os_id.clone() {
                                    let new_size = (width as usize) * (height as usize) * 4;
                                    let _ = FerrumShm::unlink_os_id(os_id);
                                    // Drop our own stale mapping before recreating so
                                    // the size does not collide with the old buffer.
                                    drop(shm.take());
                                    match ShmChannel::create(
                                        os_id,
                                        ShmSegmentType::FrameBuffer {
                                            width,
                                            height,
                                            stride: width * 4,
                                        },
                                        new_size,
                                    ) {
                                        Ok(s) => shm = Some(s),
                                        Err(e) => eprintln!(
                                            "[Renderer Node] Failed to recreate ShmChannel on resize: {:?}",
                                            e
                                        ),
                                    }
                                }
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
        if let (Some(r), Some(s)) = (renderer.as_mut(), shm.as_mut()) {
            let buffer = unsafe { s.segment.as_mut_slice() };
            if r.render_frame(buffer, width, height) {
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

#[derive(Default)]
struct FrameDelegate {
    frame_ready: AtomicBool,
}

impl FrameDelegate {
    fn take_frame_ready(&self) -> bool {
        self.frame_ready.swap(false, Ordering::AcqRel)
    }
}

impl WebViewDelegate for FrameDelegate {
    fn notify_new_frame_ready(&self, _webview: WebView) {
        self.frame_ready.store(true, Ordering::Release);
    }
}

fn html_to_data_url(html: &str) -> Result<Url, url::ParseError> {
    let encoded = utf8_percent_encode(html, NON_ALPHANUMERIC).to_string();
    Url::parse(&format!("data:text/html;charset=utf-8,{}", encoded))
}
