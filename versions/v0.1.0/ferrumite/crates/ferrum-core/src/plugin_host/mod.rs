pub mod host_calls;

pub async fn run_plugin_host_loop() -> Result<(), Box<dyn std::error::Error>> {
    println!("Plugin Process: Initializing Wasmtime execution engine...");
    Ok(())
}
