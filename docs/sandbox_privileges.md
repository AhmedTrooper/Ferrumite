# Sandbox privileges by platform (P-03)

Ferrumite's kernel-level sandbox is implemented in `ferrum-sandbox` and
invoked inside each helper process (`ferrum-helper --type=app`,
`plugin-broker`, `plugin-worker`) before any `winit`, Servo, or `wasmtime`
work starts. This page documents what each platform currently implements,
what privileges are required, and the real gaps in tree today.

## TL;DR

| Platform | What the code currently does | Privileges / caveats | Failure mode (`strict` policy) |
|---|---|---|---|
| Linux | `unshare(CLONE_NEWPID \| CLONE_NEWNET [+ CLONE_NEWNS for plugin workers])` + `seccompiler` BPF syscall allowlist | Requires `CAP_SYS_ADMIN` today (`CLONE_NEWUSER` is not set); if `unshare` fails with `EPERM`, seccomp is not installed | Helper aborts boot with a structured diagnostic |
| macOS | SBPL scheme strings drafted in `ferrum-sandbox/src/macos.rs` | **Currently incomplete/broken**: `lib.rs` calls `macos::enforce_macos_sandbox` while `macos.rs` defines `apply_macos_sandbox`, `(deny default)` is commented out in the SBPL header, and self-re-exec lacks `CommandExt` and a loop guard | Not yet functional on macOS |
| Windows | `JobObject` (`UIRestrictions`) + Mandatory Integrity Control (`SetTokenInformation(TokenIntegrityLevel)` for `Medium`/`Low`) | **Not** AppContainer; `ProcessMemoryLimit` currently leaves `JOB_OBJECT_LIMIT_PROCESS_MEMORY` unset in `LimitFlags`; helper should run non-elevated | Helper aborts boot with a structured diagnostic |
| Other (BSD, etc.) | `apply_sandbox` returns `SandboxOutcome { kind: UnsupportedPlatform }` | n/a | `SandboxOutcomeKind::UnsupportedPlatform` is reported; helper continues |

## Per-OS details

### Linux

`crates/ferrum-sandbox/src/linux.rs` applies two layers in order:

1. **Namespaces** — `unshare(CLONE_NEWPID | CLONE_NEWNET)` puts the
   helper into its own PID + network namespace. Plugin workers
   additionally pass `CLONE_NEWNS` so they cannot see the parent's
   mount table.
2. **Seccomp BPF** — after `unshare` succeeds, a strict syscall allowlist
   is installed via `seccompiler`. Default action is `KillProcess`; each
   rule maps a syscall number to `Allow`.

The per-profile allowlists (`Renderer`, `Gpu`, `PluginBroker`,
`PluginWorker`) live in `crates/ferrum-sandbox/src/linux.rs`.

**Required privilege (current code)**: `CAP_SYS_ADMIN`. Because
`enforce_linux_namespaces` does **not** pass `CLONE_NEWUSER` (and does
not write `/proc/self/uid_map` / `gid_map`), unprivileged Linux desktop
users and unprivileged containers fail `unshare` with `EPERM`
(`SandboxError::NamespaceCreationFailed`) before `activate_seccomp_filter`
is reached.

**Unprivileged dev / CI opt-outs**:

- `"sandbox": "best_effort"` in `ferrum.config.json` — the helper logs
  the failure and continues. IPC-layer capability enforcement in Main is
  still active.
- `--features allow-skip-sandbox` at helper build time, combined with
  `FERRUMITE_SKIP_SANDBOX=1` at runtime (in debug builds
  `FERRUMITE_SKIP_SANDBOX=1` works without the feature flag).

The App helper reports the actual outcome via `SandboxAttestation`; Main
logs `[Main] SandboxAttestation ...` and exposes
`core.kernel_isolation_active()` for downstream code.

### macOS *(currently incomplete/broken)*

`crates/ferrum-sandbox/src/macos.rs` contains SBPL profile generators for
each `SandboxProfile` (`Renderer`, `Gpu`, `PluginBroker`, `PluginWorker`)
and a `/usr/bin/sandbox-exec` self-re-exec helper, but macOS enforcement
is **not yet functional** in the current tree:

- `crates/ferrum-sandbox/src/lib.rs` calls `macos::enforce_macos_sandbox`,
  while `macos.rs` defines `apply_macos_sandbox`.
- `sandbox_profile_for` emits `"(version 1) ; (deny default) ;\n"` where
  `;` starts a Scheme line comment, commenting out `(deny default)`.
- `apply_macos_sandbox_inner` calls `.exec()` without importing
  `std::os::unix::process::CommandExt` and without an env guard to stop
  infinite self-re-exec.

Do not treat macOS kernel sandboxing as active until these defects are
fixed and verified on a macOS runner.

### Windows

`crates/ferrum-sandbox/src/windows.rs` enforces isolation using **Windows
Job Objects + Mandatory Integrity Control (MIC)** (it does **not** build
or attach an AppContainer profile):

1. Drops process token integrity to **Low** (`0x1000`) for `PluginWorker`
   via `SetTokenInformation(TokenIntegrityLevel)` (`Renderer`, `Gpu`, and
   `PluginBroker` stay at **Medium** `0x2000`).
2. Creates an unnamed `JobObject` via `CreateJobObjectW`, applies
   `JOBOBJECT_BASIC_UI_RESTRICTIONS` (`0x1F`) for `PluginBroker` and
   `PluginWorker` (none for `Renderer`/`Gpu`), and attaches the current
   process via `AssignProcessToJobObject`.
3. Note: `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` populates
   `ProcessMemoryLimit`, but `BasicLimitInformation.LimitFlags` is
   currently left at `0` (`JOB_OBJECT_LIMIT_PROCESS_MEMORY` is not set),
   so memory limits are not yet enforced by Windows.

**Required privilege**: run non-elevated. If the helper fails to drop
integrity or assign the job object, `strict` aborts boot and
`best_effort` logs and continues.

## Runtime attestation

Currently, **`ferrum-helper --type=app`** sends a
`MessageType::SandboxAttestation` packet to Main immediately after
handshake (`plugin-broker` and `plugin-worker` apply their sandbox in
`ferrum-helper/src/main.rs` but do not yet send `SandboxAttestation`
packets to Main). The packet carries:

```json
{
  "helper_type": "app",
  "profile": "renderer",
  "outcome_kind": "applied" | "skipped" | "failed" | "unsupported_platform",
  "reason": "optional human-readable detail",
  "policy": "strict" | "best_effort" | "off"
}
```

Main stores the most recent report per helper type. Code that wants to
claim kernel isolation should check:

```rust
let core: &FerrumEngineCore = /* ... */;
if !core.kernel_isolation_active() {
    // don't claim sandbox isolation in user-visible messaging
}
```

## Boot diagnostic format

`ferrum-sandbox` returns a `SandboxOutcome` with one of four kinds:

| Kind | Meaning |
|---|---|
| `Applied` | Kernel-level profile installed. The only state where "kernel isolation" claims are honest. |
| `Skipped { reason }` | `FERRUMITE_SKIP_SANDBOX=1` (dev only, or release with `--features allow-skip-sandbox`) or `SandboxPolicy::Off`. |
| `Failed { error }` | Backend returned `SandboxError`. Under `Strict` policy the helper aborts boot. |
| `UnsupportedPlatform` | No kernel sandbox backend for this OS. Helper continues. |

`SandboxOutcome::summary()` produces the one-line boot log; the
`SandboxAttestation` IPC packet is the structured wire form.
