// Inside /crates/ferrum-helper/src/main.rs

mod persona;

use persona::WorkerPersona;
use std::env;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();

    // 1. Extract required command-line routing configurations passed down by the Parent Host Manager
    let mut persona_opt = None;
    let mut bootstrap_opt = None;

    for arg in &args {
        if arg.starts_with("--type=") {
            persona_opt = match &arg[7..] {
                "renderer" => Some(WorkerPersona::Renderer),
                "gpu" => Some(WorkerPersona::Gpu),
                "plugin-host" => Some(WorkerPersona::PluginHost),
                _ => None,
            };
        } else if arg.starts_with("--bootstrap-channel=") {
            bootstrap_opt = Some(arg[20..].to_string());
        }
    }

    // 2. Fail closed immediately if an unauthorized process execution format is attempted
    let persona = match persona_opt {
        Some(p) => p,
        None => {
            eprintln!("Error: Missing or invalid worker --type specification.");
            std::process::exit(1);
        }
    };

    let bootstrap_channel_name = match bootstrap_opt {
        Some(b) => b,
        None => {
            eprintln!("Error: Missing required parent --bootstrap-channel connection token.");
            std::process::exit(1);
        }
    };

    // 3. Apply the strict kernel-level security isolation profile BEFORE starting any system loops
    unsafe {
        if let Err(err) = persona.apply_sandboxing_profile() {
            eprintln!("Security Sandbox Failure: {}", err);
            std::process::exit(1);
        }
    }

    // 4. Enter the dedicated process isolation event loop execution chain
    if let Err(err) = persona.run_event_loop(&bootstrap_channel_name) {
        eprintln!("Runtime Process Failure: {}", err);
        std::process::exit(1);
    }

    Ok(())
}
