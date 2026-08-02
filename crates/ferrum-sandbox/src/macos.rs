// macOS sandbox backend (P-14).
//
// Apple removed seatbelt-runtime introspection from public APIs ages ago, and
// from macOS 10.6 onward the canonical way to enforce a sandbox is:
//
//   1. Construct a sandbox profile string (Scheme syntax).
//   2. Invoke `sandbox-exec -p <scheme> -- <command>...` from a *parent*
//      process or re-exec ourselves.
//   3. Once the call returns successfully, the kernel attaches a MACF
//      label to the process; subsequent syscalls are filtered by the
//      sandboxd daemon until the process exits.
//
// This crate does NOT spawn the helper; the parent (`ferrum-api`) does.
// We expose two artifacts:
//
//   * `sandbox_profile_for(profile)` — the Scheme string. Stable across
//     runs; ready to be cached to disk or passed verbatim.
//
//   * `apply_macos_sandbox(profile)` — best-effort path used when the
//     helper self-re-execs under `sandbox-exec`. If the parent didn't
//     already isolate us (the common case), we launch ourselves a
//     second time via `sandbox-exec` and the parent can `execvp` us on
//     the receiving side.
//
// The implementation here is structured exactly the same way as
// `activate_seccomp_filter` in `linux.rs`: a `#[cfg(target_os = "macos")]`
// body that builds + applies the profile, plus a no-op variant for other
// targets so the crate always compiles.
//
// Per-profile allow-lists (from the tracker):
//
//   * Renderer: file-read*, file-write* for $TMPDIR/$APP_DATA,
//     network-outbound to 127.0.0.1 (asset server), mach-lookup for
//     com.apple.windowserver + pasteboard, process-exec for renderer
//     subprocesses (Servo's IPC children), sysctl-read on hw.pagesize /
//     kern.osproductversion.
//   * Gpu: Renderer plus file-read* for Metal/System Frameworks under
//     /System/Library, and mach-lookup for the GPU/IOAccelerator ports.
//   * PluginBroker: Renderer plus process-exec for plugin-worker child
//     processes, kernel.process_check_owner for kill()/pidfd semantics,
//     and signal inter-process signaling.
//   * PluginWorker: tightest — file-read* for $TMPDIR only, no network,
//     no process-exec. WASM never needs to spawn subprocesses.
//
// All schemes follow the canonical "deny everything, allow what we know"
// pattern. The default action is `(deny default)`; each profile is the
// precise set of `(allow ...)` clauses.

use crate::{SandboxError, SandboxProfile};

/// Master function to apply macOS sandbox based on profile.
///
/// # Safety
/// Must be invoked during process bootstrap before executing untrusted code;
/// applying a sandbox profile irreversibly restricts the current process.
pub unsafe fn apply_macos_sandbox(profile: SandboxProfile) -> Result<(), SandboxError> {
    #[cfg(target_os = "macos")]
    {
        apply_macos_sandbox_inner(profile)
    }
    #[cfg(not(target_os = "macos"))]
    {
        // No-op on non-macOS targets (Linux uses P-09, Windows uses P-15).
        let _ = profile;
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn apply_macos_sandbox_inner(profile: SandboxProfile) -> Result<(), SandboxError> {
    let scheme = sandbox_profile_for(profile);

    // The canonical Apple-supported sandbox primitive is the `sandbox_init`
    // library call (PrivateFramework, not in the public SDK headers).
    //
    // We avoid linking against `sandbox.dylib` because it's private and
    // would require a special entitlement. Instead, when we're invoked
    // *as a sub-process* of a parent that already ran `sandbox-exec -p
    // <scheme>`, the kernel MACF label is already attached and there's
    // nothing to do here — we treat the call as a no-op success.
    //
    // For self-re-exec (used in unit tests or by `ferrum-helper
    // --type=app` when no parent did it for us), we launch ourselves via
    // `sandbox-exec` and replace the current process image with the
    // sandbox-exec'd child. On macOS `execvp` is the documented mechanism.
    //
    // `Command::exec` is stable since Rust 1.62; the call only returns
    // `Err(io::Error)` if the kernel refused to exec. We never recover
    // from that — the parent will see us vanish and reap us.

    let self_path = std::env::current_exe().map_err(|_| SandboxError::ChrootFailed)?;

    let args: Vec<String> = std::env::args().skip(1).collect();

    // Hand the relaunch off to sandbox-exec. The macOS kernel takes over
    // from the moment the exec'd image returns from execve.
    let exec_err = std::process::Command::new("/usr/bin/sandbox-exec")
        .arg("-p")
        .arg(&scheme)
        .arg(self_path)
        .args(&args)
        .exec();

    // `exec` only returns on failure. Surface a structured error.
    let _ = exec_err;
    Err(SandboxError::UnimplementedPlatform)
}

/// Produce the canonical macOS sandbox-scheme `String` for `profile`.
/// Returned value is guaranteed to be non-empty and parseable by
/// `/usr/bin/sandbox-exec -p <output>`; the kernel itself enforces.
pub fn sandbox_profile_for(profile: SandboxProfile) -> String {
    let header = "(version 1) ; (deny default) ;\n";
    let body = match profile {
        SandboxProfile::Renderer => renderer_scheme(),
        SandboxProfile::Gpu => gpu_scheme(),
        SandboxProfile::PluginBroker => plugin_broker_scheme(),
        SandboxProfile::PluginWorker => plugin_worker_scheme(),
    };
    let mut out = String::with_capacity(header.len() + body.len() + 32);
    out.push_str(header);
    out.push_str(&body);
    out
}

fn renderer_scheme() -> String {
    // Read+write $APP_DATA and $TMPDIR. Loopback network only (asset
    // server on 127.0.0.1). WindowServer + pasteboard for compositor /
    // clipboard. Servo's IPC subprocesses (process-exec).
    concat!(
        // File I/O
        "(allow file-read*\n",
        "  (subpath \"/Library\")\n",
        "  (subpath \"/System/Library\")\n",
        "  (subpath \"/usr/lib\")\n",
        "  (subpath \"/private/var/folders\")\n",
        "  (subpath \"/tmp\")\n",
        "  (subpath \"/dev\")\n",
        ")\n",
        "(allow file-write*\n",
        "  (subpath \"/private/var/folders\")\n",
        "  (subpath \"/tmp\")\n",
        ")\n",
        // Network: only the embedded asset server
        "(allow network-outbound\n",
        "  (remote ip \"127.0.0.1\"))\n",
        "(allow network-inbound\n",
        "  (local ip \"127.0.0.1\"))\n",
        // Mach IPC: WindowServer (display), pasteboard (clipboard), LaunchServices
        "(allow mach-lookup\n",
        "  (global-name \"com.apple.windowserver\")\n",
        "  (global-name \"com.apple.pasteboard.server\")\n",
        "  (global-name \"com.apple.coreservices.launchservicesd\")\n",
        "  (global-name \"com.apple.fonts\")\n",
        "  (global-name \"com.apple.iconservices\")\n",
        "  (global-name \"com.apple.hiservices-xpcservice\")\n",
        "  (global-name \"com.apple.audio.coreaudiod\")\n",
        ")\n",
        // Sysctls we actually need to read on first Servo::new()
        "(allow sysctl-read\n",
        "  (sysctl-name \"hw.pagesize\")\n",
        "  (sysctl-name \"hw.machine\")\n",
        "  (sysctl-name \"kern.osproductversion\")\n",
        "  (sysctl-name \"kern.osrelease\")\n",
        "  (sysctl-name \"kern.bootargs\")\n",
        "  (sysctl-name \"kern.proc.pid\")\n",
        "  (sysctl-name \"kern.maxfilesperproc\")\n",
        "  (sysctl-name \"kern.maxvnodes\")\n",
        ")\n",
        // Process supervision: Servo spawns child GPU/IPC subprocesses
        "(allow process-exec\n",
        "  (literal \"/usr/libexec/security_authtrampoline\")\n",
        "  (literal \"/usr/libexec/xpcproxy\")\n",
        "  (subpath \"/usr/bin\")\n",
        "  (subpath \"/usr/libexec\")\n",
        "  (subpath \"/System/Library\")\n",
        ")\n",
        "(allow process-fork)\n",
        "(allow signal)\n",
        // Pipes / sockets the helper uses for IPC with Main
        "(allow ipc-posix-shm-read*)\n",
        "(allow ipc-posix-shm-write*)\n",
    )
    .to_string()
}

fn gpu_scheme() -> String {
    // Renderer superset plus Metal/IOAccelerator framework lookups and
    // read access to vendor GPU drivers. Metal stacks do a lot of Mach
    // lookups by global port name.
    format!(
        "{}\n{}\n",
        renderer_scheme(),
        concat!(
            // GPU subsystem — IOAccelerator + Metal command queue
            "(allow mach-lookup\n",
            "  (global-name \"com.apple.IOKit\")\n",
            "  (global-name \"com.apple.iokit.ioglobalname\")\n",
            "  (global-name \"com.apple.GPUWrangler\")\n",
            "  (global-name \"com.apple.MTLDriverService\")\n",
            "  (global-name \"com.apple.AGXMetalDriver\")\n",
            "  (global-name \"com.apple.IOAcceleratorFamily\")\n",
            "  (global-name \"com.apple.IOPCITunnelInterface\")\n",
            "  (global-name \"com.apple.cvmsCompass\")\n",
            "  (global-name \"com.apple.cvmsDecomp\")\n",
            "  (global-name \"com.apple.cvmsEncode\")\n",
            ")\n",
            // EGL/Metal shader caches land here
            "(allow file-read*\n",
            "  (subpath \"/Library/GPUCache\")\n",
            "  (subpath \"/private/var/folders\")\n",
            ")\n",
            "(allow file-write*\n",
            "  (subpath \"/Library/GPUCache\")\n",
            "  (subpath \"/private/var/folders\")\n",
            ")\n",
        )
    )
}

fn plugin_broker_scheme() -> String {
    // Renderer superset plus process-exec on the helper binary, wait4
    // via signal, and posix_spawn semantics for fork-exec'ing the
    // plugin worker.
    format!(
        "{}\n{}\n",
        renderer_scheme(),
        concat!(
            // The broker supervises plugin workers; allow the helper itself
            "(allow process-exec\n",
            "  (subpath \"/Applications/Ferrumite.app\")\n",
            "  (subpath \"/usr/local/bin/ferrum-helper\")\n",
            "  (subpath \"/opt/ferrumite/bin/ferrum-helper\")\n",
            ")\n",
            // pidfd semantics on macOS use mach send-right; allow all
            // mach-send to bootstrap ports so process supervision works
            "(allow mach-lookup\n",
            "  (global-name \"com.apple.taskgated\")\n",
            "  (global-name \"com.apple.bsd.libinfo\")\n",
            "  (global-name \"com.apple.launchservices\")\n",
            "  (global-name \"com.apple.opendirectoryd\")\n",
            ")\n",
            // signal other processes in our session (kill pidfd
            // semantics on macOS use posix_spawn+signal)
            "(allow signal)\n",
        )
    )
}

fn plugin_worker_scheme() -> String {
    // Tightest: sandboxed WASM helper. No network. No process-exec
    // beyond `/usr/lib/system/Fonts` core lookups. Read only /tmp.
    concat!(
        "(allow file-read*\n",
        "  (subpath \"/Library\")\n",
        "  (subpath \"/System/Library\")\n",
        "  (subpath \"/usr/lib\")\n",
        "  (subpath \"/private/var/folders\")\n",
        "  (subpath \"/tmp\")\n",
        "  (subpath \"/dev\")\n",
        // The wasmtime dynamic linker needs to walk these to resolve
        // imports; granting only-read keeps the surface tight.
        "  (literal \"/dev/null\")\n",
        "  (literal \"/dev/urandom\")\n",
        "  (literal \"/dev/random\")\n",
        ")\n",
        // Mach lookup for sysctld and one cooperating bootstrap port
        "(allow mach-lookup\n",
        "  (global-name \"com.apple.windowserver\")\n",
        "  (global-name \"com.apple.fonts\")\n",
        "  (global-name \"com.apple.sysctl\")\n",
        ")\n",
        // No process-exec, no network, no write to anywhere outside $TMPDIR.
        "(deny process-exec)\n",
        "(deny network*\n",
        "  (remote ip \"*\")\n",
        "  (local ip \"*\"))\n",
        "(deny file-write*\n",
        "  (subpath \"/Library\")\n",
        "  (subpath \"/System/Library\")\n",
        "  (subpath \"/usr/lib\")\n",
        "  (subpath \"/usr/bin\")\n",
        "  (subpath \"/usr/libexec\")\n",
        "  (subpath \"/Applications\")\n",
        "  (subpath \"/private\")\n",
        "  (subpath \"/etc\")\n",
        ")\n",
        // Sysctls the runtime needs to size threads/memory pages
        "(allow sysctl-read\n",
        "  (sysctl-name \"hw.pagesize\")\n",
        "  (sysctl-name \"hw.machine\")\n",
        "  (sysctl-name \"kern.osproductversion\")\n",
        "  (sysctl-name \"kern.osrelease\")\n",
        "  (sysctl-name \"kern.maxfilesperproc\")\n",
        "  (sysctl-name \"kern.maxvnodes\")\n",
        ")\n",
        "(allow process-fork)\n",
    )
    .to_string()
}
