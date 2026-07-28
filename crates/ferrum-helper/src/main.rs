// Inside /crates/ferrum-helper/src/main.rs

use ferrum_sandbox::SandboxProfile;
use std::env;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // No tracing subscriber in the helper. `tracing_subscriber::fmt`
    // pulls in `tracing-log` which calls `log::set_logger` at
    // construction time — that conflicts with Servo's own
    // `log::set_logger` inside `ServoBuilder::build()` and panics
    // with `Failed to set logger: SetLoggerError(())`. The
    // `tracing::info!` etc. macros in the helper become silent
    // no-ops; the helper's stdout is forwarded to Main so its
    // own println!() output still surfaces in the same log
    // stream. The Main process (`ferrum-api`) installs the proper
    // `tracing_subscriber` for its own output.

    let args: Vec<String> = env::args().collect();

    let mut process_type = String::new();
    let mut bootstrap_channel_name = String::new();
    let mut plugin_id = String::new();
    let mut wasm_path = String::new();
    let mut token: u64 = 0;
    let mut manifest_path: Option<String> = None;

    for arg in &args {
        if arg.starts_with("--type=") {
            process_type = arg[7..].to_string();
        } else if arg.starts_with("--bootstrap-channel=") {
            bootstrap_channel_name = arg[20..].to_string();
        } else if arg.starts_with("--plugin-id=") {
            plugin_id = arg[12..].to_string();
        } else if arg.starts_with("--wasm-path=") {
            wasm_path = arg[12..].to_string();
        } else if arg.starts_with("--token=") {
            token = arg[8..].parse().unwrap_or(0);
        } else if arg.starts_with("--manifest-path=") {
            manifest_path = Some(arg[16..].to_string());
        }
    }

    if process_type.is_empty() {
        eprintln!("Error: Missing or invalid worker --type specification.");
        std::process::exit(1);
    }

    if bootstrap_channel_name.is_empty() {
        eprintln!("Error: Missing required parent --bootstrap-channel connection token.");
        std::process::exit(1);
    }

    let profile = match process_type.as_str() {
        "renderer" => SandboxProfile::Renderer, // legacy (no longer used)
        "gpu" => SandboxProfile::Gpu,           // legacy (no longer used)
        "plugin-broker" => SandboxProfile::PluginBroker,
        "plugin-worker" => SandboxProfile::PluginWorker,
        "app" => SandboxProfile::Renderer, // app process is renderer-grade
        _ => {
            eprintln!("Error: Unknown process type: {}", process_type);
            std::process::exit(1);
        }
    };

    // 3. Apply the kernel-level security isolation profile BEFORE
    //    starting any system loops. The sandbox is defence-in-depth —
    //    if it can't apply under `strict`, we abort boot; under
    //    `best_effort` we log and continue (the central capability
    //    enforcer in Main is still the real security boundary).
    //
    //    P-02: default is now `strict`. Apps that need to run in
    //    unprivileged environments (CI containers, dev sandboxes
    //    without CAP_SYS_ADMIN) must either set this env var or
    //    declare `"sandbox": "best_effort"` in `ferrum.config.json`.
    //
    //    Set `FERRUMITE_SKIP_SANDBOX=1` to bypass entirely during dev.
    let sandbox_policy =
        std::env::var("FERRUMITE_SANDBOX_POLICY").unwrap_or_else(|_| "strict".to_string());

    if std::env::var_os("FERRUMITE_SKIP_SANDBOX").is_some() || sandbox_policy == "off" {
        eprintln!(
            "[helper] Sandbox skipped (policy='{}' or SKIP_SANDBOX set) for {:?}",
            sandbox_policy, profile
        );
    } else if let Err(err) = ferrum_sandbox::apply_sandbox(profile) {
        if sandbox_policy == "strict" {
            eprintln!(
                "[helper] Sandbox could not be applied for {:?} ({:?}). Strict policy active, aborting boot.",
                profile, err
            );
            std::process::exit(1);
        } else {
            eprintln!(
                "[helper] Sandbox could not be applied for {:?} ({:?}); continuing without kernel-level isolation. \
                 Capability enforcement at the IPC layer is still active.",
                profile, err
            );
        }
    }

    // 4. Enter the dedicated process isolation event loop execution chain
    let res = match process_type.as_str() {
        "renderer" | "gpu" => {
            eprintln!(
                "Error: --type={} is no longer supported. The framework \
                 now uses --type=app for the application process; \
                 Main spawns the helper directly.",
                process_type
            );
            std::process::exit(1);
        }
        "plugin-broker" => ferrum_core::plugin_host::run_plugin_broker(&bootstrap_channel_name),
        "plugin-worker" => {
            if plugin_id.is_empty() || wasm_path.is_empty() {
                eprintln!("Error: Plugin worker requires --plugin-id and --wasm-path");
                std::process::exit(1);
            }
            ferrum_core::plugin_worker::run_plugin_worker(
                &bootstrap_channel_name,
                &plugin_id,
                &wasm_path,
                token,
                manifest_path.as_deref(),
            )
        }
        "app" => ferrum_core::app_process::run_app_process(&bootstrap_channel_name),
        _ => unreachable!(),
    };

    if let Err(err) = res {
        eprintln!("Runtime Process Failure: {}", err);
        std::process::exit(1);
    }

    Ok(())
}
