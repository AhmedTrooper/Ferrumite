use crate::error::{FerrumError, Result};
use crate::window::WindowBuilder;
use ferrum_core::FerrumEngineCore;
use ferrum_core::host::window::FerrumWindowBridge;
use ferrum_shm::FerrumShm;
use ferrum_ipc_protocol::messages::{MessageHeader, MessageType, ShmInfo};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ControlFlow, EventLoop};
use winit::window::Window;
use softbuffer::{Context, Surface};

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

        let mut runner = AppRunner {
            core: self.core,
            window: None,
            window_bridge: None,
            window_builder: self.window_builder,
            shm: None,
            sb_surface: None,
            html_path: self.html_path,
            cursor_pos: (0.0, 0.0),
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
    shm: Option<Arc<FerrumShm>>,
    sb_surface: Option<Surface<Arc<Window>, Arc<Window>>>,
    html_path: Option<PathBuf>,
    cursor_pos: (f64, f64),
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
                
                // Initialize softbuffer context and surface
                if let Ok(context) = Context::new(Arc::clone(&window_arc)) {
                    if let Ok(surface) = Surface::new(&context, Arc::clone(&window_arc)) {
                        self.sb_surface = Some(surface);
                    }
                }

                // Initialize Shared Memory based on ACTUAL physical window size
                let size = window_arc.inner_size();
                let width = size.width;
                let height = size.height;
                let shm_size = (width * height * 4) as usize;
                let shm_id = format!("ferrum_shm_{}", std::process::id());

                // Read HTML content if path is provided
                let mut html_content = if let Some(ref path) = self.html_path {
                    std::fs::read_to_string(path).unwrap_or_else(|_| "<html><body><h1>File Not Found</h1></body></html>".to_string())
                } else {
                    "<html><body><h1>Ferrumite Framework</h1></body></html>".to_string()
                };

                // Bundle CSS if it exists in the same directory
                if let Some(ref path) = self.html_path {
                    let mut css_path = path.clone();
                    css_path.set_file_name("style.css");
                    if let Ok(css) = std::fs::read_to_string(css_path) {
                        html_content.push_str("<style>");
                        html_content.push_str(&css);
                        html_content.push_str("</style>");
                    }
                }
                
                if let Ok(shm) = FerrumShm::create(&shm_id, shm_size) {
                    let shm_arc = Arc::new(shm);
                    self.shm = Some(Arc::clone(&shm_arc));

                    // Tell the Renderer process to connect to this SHM
                    let info = ShmInfo {
                        os_id: shm_id,
                        size: shm_size,
                        width: width as u32,
                        height: height as u32,
                        html_content,
                    };

                    let payload = bincode::serialize(&info).unwrap_or_default();
                    let header = MessageHeader::new(
                        MessageType::InitializeRenderer,
                        0,
                        0,
                        0,
                        payload.len() as u32,
                    );

                    let router = self.core.router();
                    tokio::spawn(async move {
                        let _ = router.dispatch_packet(
                            ferrum_core::ipc::ProcessIdentity::Renderer,
                            &header,
                            &payload
                        ).await;
                    });
                }

                self.window = Some(window_arc);
                self.window_bridge = Some(bridge);
                println!("[UI Engine] Window successfully mapped and requested for presentation.");
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        _window_id: winit::window::WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::RedrawRequested => {
                if let (Some(surface), Some(shm)) = (&mut self.sb_surface, &self.shm) {
                    // ONLY paint if a fresh frame is ready
                    if shm.get_state() == ferrum_shm::ShmState::ReadyToRead as u8 {
                        if let Some(ref window) = self.window {
                            let size = window.inner_size();
                            if size.width > 0 && size.height > 0 {
                                let _ = surface.resize(
                                    std::num::NonZeroU32::new(size.width).unwrap(),
                                    std::num::NonZeroU32::new(size.height).unwrap(),
                                );

                                let mut buffer = surface.buffer_mut().unwrap();
                                let shm_data = shm.as_slice();
                                
                                // Copy SHM data to softbuffer (RGBA -> softbuffer format 0x00RRGGBB)
                                for (i, pixel) in buffer.iter_mut().enumerate() {
                                    let offset = i * 4;
                                    if offset + 3 < shm_data.len() {
                                        let r = shm_data[offset] as u32;
                                        let g = shm_data[offset + 1] as u32;
                                        let b = shm_data[offset + 2] as u32;
                                        *pixel = (r << 16) | (g << 8) | b;
                                    }
                                }
                                buffer.present().unwrap();

                                // Signal that we are done reading
                                shm.set_state(ferrum_shm::ShmState::Idle);
                            }
                        }
                    }
                }
                if let Some(ref window) = self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::Resized(physical_size) => {
                let width = physical_size.width;
                let height = physical_size.height;

                if width > 0 && height > 0 {
                    let shm_size = (width * height * 4) as usize;
                    let shm_id = format!("ferrum_shm_{}_{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis());

                    // Read HTML content again or keep old one
                    let mut html_content = if let Some(ref path) = self.html_path {
                        std::fs::read_to_string(path).unwrap_or_else(|_| "<html><body><h1>File Not Found</h1></body></html>".to_string())
                    } else {
                        "<html><body><h1>Ferrumite Framework</h1></body></html>".to_string()
                    };

                    // Bundle CSS if it exists in the same directory
                    if let Some(ref path) = self.html_path {
                        let mut css_path = path.clone();
                        css_path.set_file_name("style.css");
                        if let Ok(css) = std::fs::read_to_string(css_path) {
                            html_content.push_str("<style>");
                            html_content.push_str(&css);
                            html_content.push_str("</style>");
                        }
                    }

                    if let Ok(shm) = FerrumShm::create(&shm_id, shm_size) {
                        let shm_arc = Arc::new(shm);
                        self.shm = Some(Arc::clone(&shm_arc));

                        let info = ShmInfo {
                            os_id: shm_id,
                            size: shm_size,
                            width: width as u32,
                            height: height as u32,
                            html_content,
                        };

                        let payload = bincode::serialize(&info).unwrap_or_default();
                        let header = MessageHeader::new(
                            MessageType::InitializeRenderer,
                            0, 0, 0,
                            payload.len() as u32,
                        );

                        let router = self.core.router();
                        tokio::spawn(async move {
                            let _ = router.dispatch_packet(
                                ferrum_core::ipc::ProcessIdentity::Renderer,
                                &header,
                                &payload
                            ).await;
                        });
                    }
                }

                if let Some(ref bridge) = self.window_bridge {
                    let bridge_clone = bridge.clone();
                    tokio::spawn(async move {
                        if let Err(e) = bridge_clone.dispatch_resize_event(physical_size.width, physical_size.height).await {
                            eprintln!("[Viewport Error] Failed streaming resize frames to Renderer process: {:?}", e);
                        }
                    });
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos = (position.x, position.y);
                let router = self.core.router();
                let mut payload = Vec::with_capacity(8);
                payload.extend_from_slice(&(position.x as u32).to_ne_bytes());
                payload.extend_from_slice(&(position.y as u32).to_ne_bytes());
                
                let header = MessageHeader::new(MessageType::HoverEvent, 0, 0, 0, 8);
                tokio::spawn(async move {
                    let _ = router.dispatch_packet(ferrum_core::ipc::ProcessIdentity::Renderer, &header, &payload).await;
                });
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (dx, dy) = match delta {
                    winit::event::MouseScrollDelta::LineDelta(x, y) => (x as i32 * 20, y as i32 * 20),
                    winit::event::MouseScrollDelta::PixelDelta(pos) => (pos.x as i32, pos.y as i32),
                };
                let router = self.core.router();
                let mut payload = Vec::with_capacity(8);
                payload.extend_from_slice(&dx.to_ne_bytes());
                payload.extend_from_slice(&dy.to_ne_bytes());
                
                let header = MessageHeader::new(MessageType::ScrollEvent, 0, 0, 0, 8);
                tokio::spawn(async move {
                    let _ = router.dispatch_packet(ferrum_core::ipc::ProcessIdentity::Renderer, &header, &payload).await;
                });
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if state == winit::event::ElementState::Pressed && button == winit::event::MouseButton::Left {
                    let router = self.core.router();
                    let (x, y) = self.cursor_pos;
                    
                    let mut payload = Vec::with_capacity(8);
                    payload.extend_from_slice(&(x as u32).to_ne_bytes());
                    payload.extend_from_slice(&(y as u32).to_ne_bytes());

                    let header = MessageHeader::new(
                        MessageType::MouseEvent,
                        0, 0, 0,
                        payload.len() as u32,
                    );

                    tokio::spawn(async move {
                        let _ = router.dispatch_packet(
                            ferrum_core::ipc::ProcessIdentity::Renderer,
                            &header,
                            &payload
                        ).await;
                    });
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == winit::event::ElementState::Pressed {
                    let mut text = String::new();
                    let mut is_backspace = false;

                    if let winit::keyboard::Key::Named(winit::keyboard::NamedKey::Backspace) = event.logical_key {
                        is_backspace = true;
                    } else if let Some(t) = event.text {
                        text = t.to_string();
                    }

                    if !text.is_empty() || is_backspace {
                        let router = self.core.router();
                        let mut payload = Vec::new();
                        payload.push(if is_backspace { 1 } else { 0 }); // Flag for backspace
                        payload.extend_from_slice(text.as_bytes());

                        let header = MessageHeader::new(
                            MessageType::KeyboardEvent,
                            0, 0, 0,
                            payload.len() as u32,
                        );

                        tokio::spawn(async move {
                            let _ = router.dispatch_packet(
                                ferrum_core::ipc::ProcessIdentity::Renderer,
                                &header,
                                &payload
                            ).await;
                        });
                    }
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
