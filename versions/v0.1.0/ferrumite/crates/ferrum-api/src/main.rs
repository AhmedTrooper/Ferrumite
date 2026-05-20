// Inside /crates/ferrum-api/src/main.rs

use ferrum_core::FerrumEngineCore;
use std::path::PathBuf;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("[Ecosystem Setup] Bootstrapping Ferrumite Engine Core...");

    // 1. Initialize the master orchestrator engine layer states
    let core = FerrumEngineCore::bootstrap()?;

    // 2. Compute the runtime location path targeting the helper child binary worker
    // For standard execution context tracking, it lives right next to the current application binary executable
    let mut helper_binary_path = env!("CARGO_MANIFEST_DIR")
        .parse::<PathBuf>()
        .unwrap();

    // Step back to the target directory where workspace builds compile artifacts
    helper_binary_path.pop(); // Pop 'crates'
    helper_binary_path.pop(); // Pop 'ferrum-api'
    helper_binary_path.push("target");
    helper_binary_path.push("debug");
    helper_binary_path.push("ferrum-helper");

    let helper_str_path = helper_binary_path.to_str().ok_or("Invalid path formatting mapping")?;

    // 3. Launch the 3 production-isolated multi-process sandboxed worker structures natively
    core.launch_sandboxed_workers(helper_str_path)?;

    // 4. Hand execution tracking off directly to the high-frequency event loop thread matrix
    // This maintains process mesh boundaries continuously until standard teardown intercepts are invoked
    core.run_loop().await;

    Ok(())
}
