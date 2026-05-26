pub mod constellation;


use dpi::PhysicalSize;
use euclid::Scale;
use servo::{
    DeviceIntPoint, DeviceIntRect, DevicePoint, EventLoopWaker, InputEvent,
    Key, KeyState, KeyboardEvent, MouseButton, MouseButtonAction, MouseButtonEvent,
    MouseMoveEvent, RenderingContext, Servo, ServoBuilder, WebView, WebViewBuilder,
    WebViewDelegate, WebViewPoint, WheelDelta, WheelEvent, WheelMode,
    SoftwareRenderingContext, Preferences,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::rc::Rc;
use url::Url;
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};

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
    size: PhysicalSize<u32>,
    cursor_pos: (u32, u32),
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
            cursor_pos: (0, 0),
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
        self.webview.notify_input_event(InputEvent::MouseButton(
            MouseButtonEvent::new(MouseButtonAction::Down, MouseButton::Left, device_point),
        ));
        self.webview.notify_input_event(InputEvent::MouseButton(
            MouseButtonEvent::new(MouseButtonAction::Up, MouseButton::Left, device_point),
        ));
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
        self.webview.notify_input_event(InputEvent::Keyboard(key_up));
    }

    pub fn handle_response(&mut self, data: String) {
        println!("[Servo] Received Command Response: {}", data);
    }

    pub fn handle_emit_event(&mut self, data: String) {
        println!("[Servo] Received Emitted Event: {}", data);
    }

    /// Renders a frame using Servo's output into the provided RGBA buffer.
    pub fn render_frame(&mut self, buffer: &mut [u8], width: u32, height: u32) {
        self.servo.spin_event_loop();

        let is_resized = width != self.size.width || height != self.size.height;
        if is_resized {
            self.resize(width, height);
        }

        let should_render =
            is_resized || self.delegate.take_frame_ready() || self.webview.clone().animating();
        if !should_render {
            return;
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
        }

        self.rendering_context.present();
    }
}

pub async fn run_renderer_loop() -> Result<(), Box<dyn std::error::Error>> {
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
