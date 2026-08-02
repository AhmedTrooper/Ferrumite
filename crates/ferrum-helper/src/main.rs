// Inside /crates/ferrum-helper/src/main.rs

use ferrum_sandbox::{SandboxOutcome, SandboxOutcomeKind, SandboxProfile};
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
        if let Some(value) = arg.strip_prefix("--type=") {
            process_type = value.to_string();
        } else if let Some(value) = arg.strip_prefix("--bootstrap-channel=") {
            bootstrap_channel_name = value.to_string();
        } else if let Some(value) = arg.strip_prefix("--plugin-id=") {
            plugin_id = value.to_string();
        } else if let Some(value) = arg.strip_prefix("--wasm-path=") {
            wasm_path = value.to_string();
        } else if let Some(value) = arg.strip_prefix("--token=") {
            token = value.parse().unwrap_or(0);
        } else if let Some(value) = arg.strip_prefix("--manifest-path=") {
            manifest_path = Some(value.to_string());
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

    // P-03: structured boot diagnostic. The outcome is the single
    // source of truth for the helper's boot log AND the helper→Main
    // attestation packet sent on the IPC channel after handshake.
    let skip_requested = std::env::var_os("FERRUMITE_SKIP_SANDBOX").is_some();
    let attestation: ferrum_sandbox::SandboxOutcome = if skip_requested || sandbox_policy == "off" {
        // FERRUMITE_SKIP_SANDBOX is dev-only. In release builds we
        // refuse to honour it unless the helper was built with the
        // explicit `--features allow-skip-sandbox` Cargo feature.
        // This makes "sandbox skipped" a build-time choice, not a
        // runtime env var a production user can flip.
        #[cfg(not(debug_assertions))]
        {
            const ALLOW_FEATURE: bool = cfg!(feature = "allow-skip-sandbox");
            if ALLOW_FEATURE && skip_requested {
                eprintln!(
                    "[helper] Sandbox SKIPPED (FERRUMITE_SKIP_SANDBOX=1, allow-skip-sandbox feature active) for {:?}",
                    profile
                );
                ferrum_sandbox::SandboxOutcome {
                    profile,
                    kind: ferrum_sandbox::SandboxOutcomeKind::Skipped {
                        reason: "FERRUMITE_SKIP_SANDBOX=1 with allow-skip-sandbox feature".into(),
                    },
                }
            } else {
                eprintln!(
                    "[helper] FERRUMITE_SKIP_SANDBOX is dev-only; ignoring in release build. \
                     Rebuild with `--features allow-skip-sandbox` if you really need to opt out."
                );
                let outcome = ferrum_sandbox::apply_sandbox(profile);
                log_outcome(&outcome, &sandbox_policy, profile);
                outcome
            }
        }
        #[cfg(debug_assertions)]
        {
            if skip_requested {
                eprintln!(
                    "[helper] Sandbox skipped (debug build, SKIP_SANDBOX set) for {:?}",
                    profile
                );
            }
            ferrum_sandbox::SandboxOutcome {
                profile,
                kind: ferrum_sandbox::SandboxOutcomeKind::Skipped {
                    reason: if skip_requested {
                        "FERRUMITE_SKIP_SANDBOX=1 (debug build)".into()
                    } else {
                        format!("policy='{}' (off)", sandbox_policy)
                    },
                },
            }
        }
    } else {
        let outcome = ferrum_sandbox::apply_sandbox(profile);
        log_outcome(&outcome, &sandbox_policy, profile);
        outcome
    };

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
        "app" => {
            ferrum_core::app_process::run_app_process(&bootstrap_channel_name, Some(&attestation))
        }
        _ => unreachable!(),
    };

    if let Err(err) = res {
        eprintln!("Runtime Process Failure: {}", err);
        std::process::exit(1);
    }

    Ok(())
}

/// P-03: emit one structured boot log line per sandbox outcome and
/// abort the helper when `policy == "strict"` and the kernel layer
/// did not actually engage. Best-effort policies log and continue.
fn log_outcome(outcome: &SandboxOutcome, policy: &str, profile: SandboxProfile) {
    match &outcome.kind {
        SandboxOutcomeKind::Applied => {
            eprintln!(
                "[helper] Sandbox APPLIED ({}) — kernel isolation active [policy={}]",
                profile, policy
            );
        }
        SandboxOutcomeKind::Failed { error } => {
            if policy == "strict" {
                eprintln!(
                    "[helper] Sandbox FAILED for {:?} ({}). Strict policy active, aborting boot.",
                    profile, error
                );
                std::process::exit(1);
            } else {
                eprintln!(
                    "[helper] Sandbox FAILED for {:?} ({}); policy='{}' — continuing without kernel isolation. \
                     Capability enforcement at the IPC layer is still active.",
                    profile, error, policy
                );
            }
        }
        SandboxOutcomeKind::UnsupportedPlatform => {
            eprintln!(
                "[helper] Sandbox UNSUPPORTED on this platform for {:?}; policy='{}' — continuing.",
                profile, policy
            );
        }
        SandboxOutcomeKind::Skipped { reason } => {
            eprintln!(
                "[helper] Sandbox SKIPPED for {:?} ({}); policy='{}'",
                profile, reason, policy
            );
        }
    }
}
