use crate::error::{FerrumError, Result};
use crate::window::WindowBuilder;
use ferrum_core::FerrumEngineCore;
use ferrum_core::host::window::FerrumWindowBridge;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::rc::Rc;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ControlFlow, EventLoop};
use winit::window::Window;

use servo::{
    DevicePoint, EventLoopWaker, InputEvent, Key, KeyState, KeyboardEvent,
    MouseButton, MouseButtonAction, MouseButtonEvent, MouseMoveEvent,
    Servo, ServoBuilder, WebView, WebViewBuilder, WebViewDelegate,
    WebViewPoint, WheelDelta, WheelEvent, WheelMode, WindowRenderingContext,
    RenderingContext, ConsoleLogLevel,
};
use euclid::Scale;
use url::Url;
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};

use std::sync::atomic::{AtomicBool, Ordering};

struct FerrumWebViewDelegate {
    window: Arc<Window>,
    frame_ready: Arc<AtomicBool>,
}

impl WebViewDelegate for FerrumWebViewDelegate {
    fn notify_new_frame_ready(&self, _: WebView) {
        self.frame_ready.store(true, Ordering::Release);
        self.window.request_redraw();
    }

    fn show_console_message(&self, _: WebView, level: ConsoleLogLevel, message: String) {
        println!("[WebView Console] [{:?}] {}", level, message);
    }
}

#[derive(Clone)]
struct RenderWaker(winit::event_loop::EventLoopProxy<()>);

impl EventLoopWaker for RenderWaker {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }

    fn wake(&self) {
        let _ = self.0.send_event(());
    }
}

pub struct AppBuilder {
    window_builder: Option<WindowBuilder>,
    helper_binary_path: Option<PathBuf>,
    html_path: Option<PathBuf>,
    commands: HashMap<String, Box<dyn Fn(serde_json::Value) -> serde_json::Value + Send + Sync>>,
}

impl AppBuilder {
    pub fn new() -> Self {
        Self {
            window_builder: None,
            helper_binary_path: None,
            html_path: None,
            commands: HashMap::new(),
        }
    }

    pub fn with_window(mut self, window_builder: WindowBuilder) -> Self {
        self.window_builder = Some(window_builder);
        self
    }

    pub fn helper_binary_path(mut self, path: PathBuf) -> Self {
        self.helper_binary_path = Some(path);
        self
    }

    pub fn html_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.html_path = Some(path.into());
        self
    }

    pub fn invoke_handler<F>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(serde_json::Value) -> serde_json::Value + Send + Sync + 'static,
    {
        self.commands.insert(name.into(), Box::new(handler));
        self
    }

    pub async fn build(self) -> Result<App> {
        let core = Arc::new(
            FerrumEngineCore::bootstrap()
                .map_err(|e| FerrumError::BootstrapError(e.to_string()))?,
        );

        let router = core.router();
        for (name, handler) in self.commands {
            router.register_command(name, handler).await;
        }

        let helper_path = match self.helper_binary_path {
            Some(p) => p,
            None => {
                // Determine a sane default during dev vs production
                let mut path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("."));
                path.pop(); // Pop executable name
                // Try to find the helper next to current executable
                path.push("ferrum-helper");
                if !path.exists() {
                    // Try dev path hack
                    if let Ok(cargo_dir) = std::env::var("CARGO_MANIFEST_DIR") {
                        let mut dev_path = PathBuf::from(cargo_dir);
                        dev_path.pop();
                        dev_path.pop();
                        dev_path.push("target");
                        dev_path.push("debug");
                        dev_path.push("ferrum-helper");
                        if dev_path.exists() {
                            path = dev_path;
                        }
                    }
                }
                path
            }
        };

        let helper_str_path = helper_path
            .to_str()
            .ok_or_else(|| FerrumError::BootstrapError("Invalid helper path".to_string()))?;

        core.launch_sandboxed_workers(helper_str_path).await
            .map_err(|e| FerrumError::BootstrapError(e.to_string()))?;

        let event_loop = EventLoop::new().map_err(|e| FerrumError::WindowBuildError(e.to_string()))?;
        
        Ok(App {
            core,
            event_loop: Some(event_loop),
            window_builder: self.window_builder.unwrap_or_default(),
            html_path: self.html_path,
        })
    }
}

impl Default for AppBuilder {
    fn default() -> Self {
        Self::new()
    }
}

pub struct App {
    core: Arc<FerrumEngineCore>,
    event_loop: Option<EventLoop<()>>,
    window_builder: WindowBuilder,
    html_path: Option<PathBuf>,
}

impl App {
    pub fn builder() -> AppBuilder {
        AppBuilder::new()
    }

    pub fn run(mut self) -> Result<()> {
        let event_loop = self.event_loop.take().expect("Event loop already consumed");
        event_loop.set_control_flow(ControlFlow::Wait);

        let core_clone = Arc::clone(&self.core);
        tokio::spawn(async move {
            core_clone.run_loop().await;
        });

        let proxy = event_loop.create_proxy();
        let proxy_clone = proxy.clone();
        ferrum_core::ipc::register_wake_callback(move || {
            let _ = proxy_clone.send_event(());
        });

        let mut runner = AppRunner {
            core: self.core,
            window: None,
            window_bridge: None,
            window_builder: self.window_builder,
            rendering_context: None,
            servo: None,
            webview: None,
            html_path: self.html_path,
            cursor_pos: (0.0, 0.0),
            event_loop_proxy: proxy,
            frame_ready: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };

        event_loop.run_app(&mut runner).map_err(|e| FerrumError::WindowBuildError(e.to_string()))?;
        Ok(())
    }
}

struct AppRunner {
    core: Arc<FerrumEngineCore>,
    window: Option<Arc<Window>>,
    window_bridge: Option<FerrumWindowBridge>,
    window_builder: WindowBuilder,
    rendering_context: Option<Rc<WindowRenderingContext>>,
    servo: Option<Servo>,
    webview: Option<WebView>,
    html_path: Option<PathBuf>,
    cursor_pos: (f64, f64),
    event_loop_proxy: winit::event_loop::EventLoopProxy<()>,
    frame_ready: Arc<AtomicBool>,
}

impl ApplicationHandler for AppRunner {
    fn resumed(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        if self.window.is_none() {
            let attrs = self.window_builder.build_attributes();

            if let Ok(w) = event_loop.create_window(attrs) {
                w.set_visible(true);
                w.focus_window();
                w.request_redraw();

                let window_arc = Arc::new(w);
                let bridge = FerrumWindowBridge::new(self.core.router(), Arc::clone(&window_arc));
                
                let display_handle = event_loop.display_handle().expect("Failed to get display handle");
                let window_handle = window_arc.window_handle().expect("Failed to get window handle");

                let rendering_context = Rc::new(
                    WindowRenderingContext::new(display_handle, window_handle, window_arc.inner_size())
                        .expect("Could not create WindowRenderingContext for window."),
                );

                rendering_context.make_current().expect("Failed to make rendering context current");

                let waker = RenderWaker(self.event_loop_proxy.clone());
                
                let servo = ServoBuilder::default()
                    .event_loop_waker(Box::new(waker))
                    .build();
                servo.setup_logging();

                let html_path_buf = self.html_path.clone().unwrap_or_else(|| PathBuf::from("ui/index.html"));
                let absolute_path = std::fs::canonicalize(&html_path_buf)
                    .unwrap_or_else(|_| html_path_buf);
                let url = Url::from_file_path(absolute_path)
                    .expect("Failed to create file URL for HTML path");

                let delegate = Rc::new(FerrumWebViewDelegate {
                    window: Arc::clone(&window_arc),
                    frame_ready: Arc::clone(&self.frame_ready),
                });

                let webview = WebViewBuilder::new(&servo, rendering_context.clone())
                    .url(url)
                    .hidpi_scale_factor(Scale::new(window_arc.scale_factor() as f32))
                    .delegate(delegate)
                    .build();

                webview.show();

                let size = window_arc.inner_size();
                webview.resize(size);
                servo.spin_event_loop();

                self.window = Some(window_arc);
                self.window_bridge = Some(bridge);
                self.rendering_context = Some(rendering_context);
                self.servo = Some(servo);
                self.webview = Some(webview);
                println!("[UI Engine] Direct on-screen GPU window mapped and presentation loop active.");
            }
        }
    }

    fn user_event(&mut self, _event_loop: &winit::event_loop::ActiveEventLoop, _event: ()) {
        if let Some(ref servo) = self.servo {
            servo.spin_event_loop();
        }
        if let Some(ref webview) = self.webview {
            while let Some(script) = ferrum_core::ipc::pop_js_script() {
                webview.evaluate_javascript(script, |_| {});
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        _window_id: winit::window::WindowId,
        event: WindowEvent,
    ) {
        if let Some(ref servo) = self.servo {
            servo.spin_event_loop();
        }

        match event {
            WindowEvent::RedrawRequested => {
                if let (Some(webview), Some(context)) = (&self.webview, &self.rendering_context) {
                    let _ = context.make_current();
                    if let Some(ref servo) = self.servo {
                        servo.spin_event_loop();
                    }
                    context.prepare_for_rendering();
                    webview.paint();
                    context.present();
                }
            }
            WindowEvent::Resized(physical_size) => {
                if let (Some(webview), Some(context)) = (&self.webview, &self.rendering_context) {
                    let _ = context.make_current();
                    
                    // MUST clear the flag BEFORE calling webview.resize to avoid race conditions!
                    // If resize() finishes instantly on a background thread, we'd overwrite its 'true' with 'false' and wait 50ms unnecessarily.
                    self.frame_ready.store(false, Ordering::Release);
                    webview.resize(physical_size);
                    
                    if let Some(ref servo) = self.servo {
                        servo.spin_event_loop();
                        
                        // Synchronously wait for Servo to finish asynchronous layout for up to 50ms
                        // so we don't paint a stale, misaligned frame during continuous window dragging.
                        let start = std::time::Instant::now();
                        while !self.frame_ready.load(Ordering::Acquire) {
                            if start.elapsed().as_millis() > 50 {
                                break;
                            }
                            servo.spin_event_loop();
                            std::thread::sleep(std::time::Duration::from_millis(1));
                        }
                    }
                    
                    // Now that layout is ready, paint exactly matches the new window size
                    context.prepare_for_rendering();
                    webview.paint();
                    context.present();
                    if let Some(ref window) = self.window {
                        window.request_redraw();
                    }
                }
                if let Some(ref bridge) = self.window_bridge {
                    let bridge_clone = bridge.clone();
                    let width = physical_size.width;
                    let height = physical_size.height;
                    tokio::spawn(async move {
                        let _ = bridge_clone.dispatch_resize_event(width, height).await;
                    });
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos = (position.x, position.y);
                if let Some(ref webview) = self.webview {
                    let point = DevicePoint::new(position.x as f32, position.y as f32);
                    webview.notify_input_event(InputEvent::MouseMove(MouseMoveEvent::new(point.into())));
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if let Some(ref webview) = self.webview {
                    let (dx, dy, mode) = match delta {
                        winit::event::MouseScrollDelta::LineDelta(x, y) => (x as f64 * 38.0, y as f64 * 38.0, WheelMode::DeltaLine),
                        winit::event::MouseScrollDelta::PixelDelta(pos) => (pos.x, pos.y, WheelMode::DeltaPixel),
                    };
                    let point = DevicePoint::new(self.cursor_pos.0 as f32, self.cursor_pos.1 as f32);
                    webview.notify_input_event(InputEvent::Wheel(WheelEvent::new(
                        WheelDelta { x: dx, y: dy, z: 0.0, mode },
                        point.into(),
                    )));
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if let Some(ref webview) = self.webview {
                    let point = DevicePoint::new(self.cursor_pos.0 as f32, self.cursor_pos.1 as f32);
                    
                    if state == winit::event::ElementState::Pressed {
                        if let Some(ref window) = self.window {
                            let size = window.inner_size();
                            println!("[DEBUG MOUSE] Native Window Click -> Pos: (X: {}, Y: {}) | Window Size: (W: {}, H: {})", 
                                self.cursor_pos.0, self.cursor_pos.1, size.width, size.height);
                        }
                    }

                    let device_point: WebViewPoint = point.into();
                    let button_action = match state {
                        winit::event::ElementState::Pressed => MouseButtonAction::Down,
                        winit::event::ElementState::Released => MouseButtonAction::Up,
                    };
                    let button_type = match button {
                        winit::event::MouseButton::Left => MouseButton::Left,
                        winit::event::MouseButton::Right => MouseButton::Right,
                        winit::event::MouseButton::Middle => MouseButton::Middle,
                        _ => return,
                    };
                    webview.notify_input_event(InputEvent::MouseButton(
                        MouseButtonEvent::new(button_action, button_type, device_point),
                    ));
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let Some(ref webview) = self.webview {
                    if event.state == winit::event::ElementState::Pressed {
                        match event.logical_key {
                            winit::keyboard::Key::Named(winit::keyboard::NamedKey::F5) => {
                                println!("[App] Developer reload requested.");
                                webview.reload();
                                return;
                            }
                            winit::keyboard::Key::Named(winit::keyboard::NamedKey::F11) => {
                                if let Some(ref window) = self.window {
                                    if window.fullscreen().is_some() {
                                        window.set_fullscreen(None);
                                        println!("[App] Exited fullscreen.");
                                    } else {
                                        window.set_fullscreen(Some(winit::window::Fullscreen::Borderless(None)));
                                        println!("[App] Entered fullscreen.");
                                    }
                                }
                                return;
                            }
                            winit::keyboard::Key::Named(winit::keyboard::NamedKey::Escape) => {
                                if let Some(ref window) = self.window {
                                    if window.fullscreen().is_some() {
                                        window.set_fullscreen(None);
                                        println!("[App] Exited fullscreen.");
                                    }
                                }
                                return;
                            }
                            _ => {}
                        }
                    }

                    let key = if let winit::keyboard::Key::Named(winit::keyboard::NamedKey::Backspace) = event.logical_key {
                        Key::Named(servo::NamedKey::Backspace)
                    } else if let Some(t) = event.text {
                        Key::Character(t.to_string())
                    } else {
                        return;
                    };

                    let key_state = match event.state {
                        winit::event::ElementState::Pressed => KeyState::Down,
                        winit::event::ElementState::Released => KeyState::Up,
                    };

                    let keyboard_event = KeyboardEvent::from_state_and_key(key_state, key);
                    webview.notify_input_event(InputEvent::Keyboard(keyboard_event));
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(ref webview) = self.webview {
                    webview.set_hidpi_scale_factor(Scale::new(scale_factor as f32));
                }
            }
            WindowEvent::CloseRequested => {
                self.core.trigger_shutdown();
                event_loop.exit();
            }
            _ => {}
        }
    }
}
