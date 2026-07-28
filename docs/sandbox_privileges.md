# Sandbox privileges by platform (P-03)

Ferrumite's kernel-level sandbox is enforced by `ferrum-sandbox` and
applied inside each helper process (`ferrum-helper --type=app`,
`plugin-broker`, `plugin-worker`) before any winit, Servo, or wasmtime
work starts. This page documents what each platform needs for the
sandbox to install cleanly, and what happens when it can't.

## TL;DR

| Platform | What the sandbox does | Privileges required | Failure mode (strict policy) |
|---|---|---|---|
| Linux | `unshare(CLONE_NEWPID \| CLONE_NEWNET [+ CLONE_NEWNS for plugin workers])` + seccomp BPF allow-list | `CAP_SYS_ADMIN` (or equivalent unprivileged-user-namespace rights) | Helper aborts boot with a structured diagnostic |
| macOS | `sandbox-exec` profile applied via the kernel's seatbelt API | Granted to the running process; no extra privilege needed; profile lives in `ferrum-sandbox/src/macos.rs` | Helper aborts boot with a structured diagnostic |
| Windows | Job-object + restricted-token AppContainer enforcement | Process must not be running elevated; AppContainer profile is built into `ferrum-sandbox/src/windows.rs` | Helper aborts boot with a structured diagnostic |
| Other (BSD, etc.) | `apply_sandbox` returns `SandboxOutcome { kind: UnsupportedPlatform }` | n/a | `SandboxOutcomeKind::UnsupportedPlatform` is reported; helper continues, Main logs and records the attestation |

## Per-OS details

### Linux

The sandbox uses two layers:

1. **Namespaces** — `unshare(CLONE_NEWPID | CLONE_NEWNET)` puts the
   helper into its own PID + network namespace. Plugin workers
   additionally get `CLONE_NEWNS` so they can't observe the parent's
   mount table.
2. **Seccomp BPF** — after the namespaces are in place, a strict
   syscall allow-list is installed via `seccompiler`. Default action
   is `KillProcess`; each rule maps a syscall number to `Allow`.

The full allow-list per profile lives in `ferrum-sandbox/src/linux.rs`.
Renderer / Gpu / PluginBroker / PluginWorker each have their own
minimal set; any syscall outside that set terminates the process.

**Required privilege**: `CAP_SYS_ADMIN`, **OR** the kernel must allow
unprivileged user namespaces (`/proc/sys/kernel/unprivileged_userns_clone=1`,
which is the default on most modern distros but not on RHEL/CentOS Stream 8).

**Sandbox-restricted CI runners** (Docker without `--privileged`,
Podman without `--userns=host`, GitHub Actions default runners
without `--cap-add=SYS_ADMIN`) will fail to apply. Two opt-outs:

- `SandboxPolicy::BestEffort` in `ferrum.config.json` — the helper
  logs the failure and continues. IPC-layer capability enforcement
  is still active.
- `--features allow-skip-sandbox` at helper build time, combined
  with `FERRUMITE_SKIP_SANDBOX=1` at runtime — the helper refuses
  to apply the sandbox entirely.

The runtime attestation from the helper records which path was
taken; Main logs `[Main] SandboxAttestation ...` and exposes
`core.kernel_isolation_active()` for downstream code.

### macOS

`ferrum-sandbox/src/macos.rs` enforces a seatbelt `sandbox-exec`
profile with the `deny`/`allow` rules tuned for each helper type.
The process does not need any special entitlement; seatbelt is a
kernel feature available to every process.

**Required privilege**: none.

**Sandbox-restricted CI runners**: rare on macOS; if you see a
`SandboxError::UnimplementedPlatform` here, file a bug.

### Windows

`ferrum-sandbox/src/windows.rs` builds an AppContainer profile and
attaches the helper process to it via JobObject + restricted token.

**Required privilege**: the helper process must not be running
elevated. If the user launches the parent app elevated, AppContainer
attachment fails; in that case the helper logs the failure and either
aborts (strict) or continues (best-effort).

**Sandbox-restricted CI runners**: GitHub Actions windows-latest
runs the build agent as a service account with low privileges, so
AppContainer attachment usually succeeds. If your CI build runs the
helper elevated, switch the build to non-elevated or use
`SandboxPolicy::BestEffort`.

## Runtime attestation

Every helper sends a `MessageType::SandboxAttestation` packet to
Main immediately after handshake. The packet carries:

```json
{
  "helper_type": "app",
  "profile": "renderer",
  "outcome_kind": "applied" | "skipped" | "failed" | "unsupported_platform",
  "reason": "optional human-readable detail",
  "policy": "strict" | "best_effort" | "off"
}
```

Main stores the most recent report per helper type. Code that wants
to claim "kernel isolation" should call:

```rust
let core: &FerrumEngineCore = /* ... */;
if !core.kernel_isolation_active() {
    // don't claim sandbox isolation in user-visible messaging
}
```

The same `SandboxAttestation` packet is also printed to the Main log
on receive, so a CI run that boots the framework will always leave
an attestation trail even if downstream logging is silenced.

## Boot diagnostic format

`ferrum-sandbox` returns a `SandboxOutcome` with one of four kinds:

| Kind | Meaning |
|---|---|
| `Applied` | Kernel-level profile installed. The only state where "kernel isolation" claims are honest. |
| `Skipped { reason }` | `FERRUMITE_SKIP_SANDBOX=1` (dev only) or `SandboxPolicy::Off`. |
| `Failed { error }` | Backend returned `SandboxError`. Under `Strict` policy the helper aborts boot. |
| `UnsupportedPlatform` | No kernel sandbox backend for this OS. Helper continues and Main logs the unsupported state. |

`SandboxOutcome::summary()` produces the one-line boot log; the
`SandboxAttestation` IPC packet is the structured wire form.
