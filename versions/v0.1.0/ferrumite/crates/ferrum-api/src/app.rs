use crate::error::{FerrumError, Result};
use crate::window::WindowBuilder;
use ferrum_core::FerrumEngineCore;
use ferrum_core::host::window::FerrumWindowBridge;
use std::path::PathBuf;
use std::sync::Arc;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ControlFlow, EventLoop};
use winit::window::Window;

pub struct AppBuilder {
    window_builder: Option<WindowBuilder>,
    helper_binary_path: Option<PathBuf>,
}

impl AppBuilder {
    pub fn new() -> Self {
        Self {
            window_builder: None,
            helper_binary_path: None,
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

    pub async fn build(self) -> Result<App> {
        let core = Arc::new(
            FerrumEngineCore::bootstrap()
                .map_err(|e| FerrumError::BootstrapError(e.to_string()))?,
        );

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
}

impl App {
    pub fn builder() -> AppBuilder {
        AppBuilder::new()
    }

    pub fn run(mut self) -> Result<()> {
        let event_loop = self.event_loop.take().expect("Event loop already consumed");
        event_loop.set_control_flow(ControlFlow::Wait);

        let mut runner = AppRunner {
            core: self.core,
            window: None,
            window_bridge: None,
            window_builder: self.window_builder,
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
                // In a real app, this is where we would swap the buffers from the Renderer process.
                // For now, we just acknowledge the OS event to keep the window mapped.
            }
            WindowEvent::Resized(physical_size) => {
                if let Some(ref bridge) = self.window_bridge {
                    let bridge_clone = bridge.clone();
                    tokio::spawn(async move {
                        if let Err(e) = bridge_clone.dispatch_resize_event(physical_size.width, physical_size.height).await {
                            eprintln!("[Viewport Error] Failed streaming resize frames to Renderer process: {:?}", e);
                        }
                    });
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
