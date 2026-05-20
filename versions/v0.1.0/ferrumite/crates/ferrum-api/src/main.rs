// Inside /crates/ferrum-api/src/main.rs

use ferrum_core::FerrumEngineCore;
use ferrum_core::host::window::FerrumWindowBridge;
use std::path::PathBuf;
use std::sync::Arc;
use winit::event::{Event, WindowEvent};
use winit::event_loop::{ControlFlow, EventLoop};
use winit::window::WindowBuilder;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("[Ecosystem Setup] Bootstrapping Ferrumite Engine Core...");

    // 1. Initialize the master orchestrator engine layer states
    let core = FerrumEngineCore::bootstrap()?;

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

    // 4. Instantiate the native OS event loop block frame via winit
    let event_loop = EventLoop::new()?;
    let window = Arc::new(
        WindowBuilder::new()
            .with_title("Ferrumite Engine")
            .with_inner_size(winit::dpi::LogicalSize::new(1280.0, 720.0))
            .build(&event_loop)?,
    );

    // 5. Connect the active window handle into our cross-process Servo viewport bridge fabric
    let window_bridge =
        FerrumWindowBridge::new(core.host_manager().router().clone(), Arc::clone(&window));

    println!("[Ecosystem Setup] Event Loop active. Awaiting OS context events...");

    // 6. Direct execution flow control completely into the high-frequency thread matrix loop
    event_loop.set_control_flow(ControlFlow::Wait);
    event_loop.run(move |event, elwt| {
        match event {
            Event::WindowEvent { window_id, event } if window_id == window.id() => {
                match event {
                    WindowEvent::Resized(physical_size) => {
                        // Fire cross-process resizing packet events asynchronously into the Renderer process
                        let bridge_ref = &window_bridge;
                        tokio::runtime::Handle::current().block_on(async move {
                            if let Err(e) = bridge_ref.dispatch_resize_event(physical_size.width, physical_size.height).await {
                                eprintln!("[Viewport Error] Failed to stream frame resize vector downstream: {:?}", e);
                            }
                        });
                    }
                    WindowEvent::CloseRequested => {
                        println!("[Ecosystem Shutdown] Intercepted termination sequence intercept. Dropping active process allocations...");
                        elwt.exit();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    })?;

    Ok(())
}
