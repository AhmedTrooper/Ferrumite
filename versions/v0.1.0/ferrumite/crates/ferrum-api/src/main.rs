// Inside /crates/ferrum-api/src/main.rs

use ferrum_core::FerrumEngineCore;
use ferrum_core::host::window::FerrumWindowBridge;
use std::path::PathBuf;
use std::sync::Arc;
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ControlFlow, EventLoop};
use winit::window::{Window, WindowAttributes};

struct FerrumApp {
    core: Arc<FerrumEngineCore>,
    window: Option<Arc<Window>>,
    window_bridge: Option<FerrumWindowBridge>,
}

impl ApplicationHandler for FerrumApp {
    fn resumed(&mut self, event_loop: &winit::event_loop::ActiveEventLoop) {
        if self.window.is_none() {
            let attrs = WindowAttributes::default()
                .with_title("Ferrumite Engine")
                .with_inner_size(winit::dpi::LogicalSize::new(1280.0, 720.0));

            if let Ok(w) = event_loop.create_window(attrs) {
                let window_arc = Arc::new(w);

                // Extract the shared router atomic reference handle cleanly
                let bridge = FerrumWindowBridge::new(self.core.router(), Arc::clone(&window_arc));

                self.window = Some(window_arc);
                self.window_bridge = Some(bridge);
                println!(
                    "[Ecosystem Setup] Winit Window built and connected to downstream viewport bridges."
                );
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
            WindowEvent::Resized(physical_size) => {
                if let Some(ref bridge) = self.window_bridge {
                    let bridge_ref = bridge;
                    // Stream size updates safely over into the isolated Servo rendering sandbox
                    tokio::runtime::Handle::current().block_on(async move {
                        if let Err(e) = bridge_ref.dispatch_resize_event(physical_size.width, physical_size.height).await {
                            eprintln!("[Viewport Error] Failed streaming resize frames to Renderer process: {:?}", e);
                        }
                    });
                }
            }
            WindowEvent::CloseRequested => {
                println!(
                    "[Ecosystem Shutdown] Close requested. Shutting down process mesh sandboxes..."
                );
                self.core.trigger_shutdown();
                event_loop.exit();
            }
            _ => {}
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("[Ecosystem Setup] Bootstrapping Ferrumite Engine Core...");

    // 1. Initialize the master orchestrator engine layer states
    let core = Arc::new(FerrumEngineCore::bootstrap()?);

    // 2. Compute the runtime location path targeting the helper child binary worker
    let mut helper_binary_path = env!("CARGO_MANIFEST_DIR").parse::<PathBuf>().unwrap();

    // Step back to the target directory where workspace builds compile artifacts
    helper_binary_path.pop(); // Pop 'crates'
    helper_binary_path.pop(); // Pop 'ferrum-api'
    helper_binary_path.push("target");
    helper_binary_path.push("debug");
    helper_binary_path.push("ferrum-helper");

    let helper_str_path = helper_binary_path
        .to_str()
        .ok_or("Invalid path formatting mapping")?;

    // 3. Launch the 3 production-isolated multi-process sandboxed worker structures natively
    core.launch_sandboxed_workers(helper_str_path)?;

    // 4. Instantiate the native OS event loop block frame via winit v0.30
    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Wait);

    let mut app = FerrumApp {
        core,
        window: None,
        window_bridge: None,
    };

    println!("[Ecosystem Setup] Event Loop active. Transferring execution thread control...");
    event_loop.run_app(&mut app)?;

    Ok(())
}
