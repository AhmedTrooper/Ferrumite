use std::env;
use std::process::exit;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();

    // The first argument represents the required process persona
    let process_type = args.get(1).map(|s| s.as_str()).unwrap_or("unknown");

    match process_type {
        "--type=renderer" => {
            // production complete execution boundary for Servo engine
            ferrum_core::renderer::run_renderer_loop().await?;
        }
        "--type=gpu" => {
            // isolated WebRender graphics canvas loop
            ferrum_core::gpu::run_gpu_loop().await?;
        }
        "--type=plugin-host" => {
            // deterministic Fuel-tracked Wasm isolation host
            ferrum_core::plugin_host::run_plugin_host_loop().await?;
        }
        _ => {
            eprintln!("Fatal error: Unknown or missing Ferrumite process identity flag.");
            exit(1);
        }
    }

    Ok(())
}
