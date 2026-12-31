# Commit Rules

Applies to every commit in this repo, whoever makes it (human or agent).

This file is the source of truth for commit requirements. Root `Makefile`
targets validate the Rust workspace (`crates/`, `cli/`, `plugins/`, `examples/`)
and the TypeScript/JavaScript bridge packages (`packages/api/`, `packages/test/`).

## Implementation quality

- Complete the feature or fix; do not hide known failures or leave unfinished work
  behind a TODO without the user's agreement.
- Add meaningful automated coverage for new behavior and nontrivial bug fixes
  (Rust unit/integration tests, bridge contract tests, or JS drift/smoke tests as
  appropriate).
- Strictly use Bun (`bun`) for JavaScript/TypeScript dependencies, tooling, and
  scripts. Never use `npm`, `npx`, `pnpm`, or `yarn`. Use Cargo (`cargo`) for Rust.
- Update `README.md` with relevant feature, architecture, or development-workflow
  changes before committing. Describe Ferrumite honestly against the actual codebase.

## Commit message

- The headline is a single line. Extra info goes in the body, never in the headline.
- Write it like a human: say what changed and why. No AI-ness — no emoji spam, no
  marketing words, no "various improvements", no summary-of-nothing.
- Never append `Co-authored-by: ...` or any "generated with ..." trailer.
- Body is optional. If used, one blank line after the headline.

Good:

```
clamp helper restart bounds and normalize deep link schemes

prevent unbounded restart backoff on repeated helper crashes and strip trailing
colons when matching registered URL schemes
```

Bad:

```
feat(core): ✨ enhance repo structure using best practices 🚀 (AI-assisted)

Co-authored-by: SomeAgent <noreply@agents.example>
```

## Pre-commit rule

Before anything else, inspect the real changes — `git status` alone is not enough:

```sh
git status
git diff            # unstaged content
git diff --staged   # what will actually be committed
```

Read the diff content, not just the file names. The commit message, what gets
staged, and whether it should be split into several commits are decided from what
the diff actually does.

Then run:

```sh
make precommit
```

`make precommit` runs these phases in order, with all tests passing before
formatting, linting, build, and compilation checks:

| Phase | Target | Commands / coverage |
| --- | --- | --- |
| 1 | `make test` | `make test-js` (`ferrum-bridge-manifest`, `packages/api/test_drift.js`, `packages/test/test_ui_smoke.js`, `packages/test/test_shim_isolation.js`) and `make test-rust` (`cargo test --workspace`, with `xvfb-run -a` when headless on Linux) |
| 2 | `make fmt-check` | `cargo fmt --all -- --check` |
| 3 | `make clippy` | `cargo clippy --workspace --all-targets --all-features -- -D warnings` |
| 4 | `make build-js` | `bun run build` (`tsc`) in `packages/api/` and `packages/test/` |
| 5 | `make check` | `cargo check --workspace --all-targets`; `bun x tsc --noEmit` in `packages/api/` and `packages/test/` |

Individual targets include `make test-js`, `make test-rust`, `make bridge-check`,
`make fmt`, and `make hooks`. The `Makefile` is the executable definition of these
commands; keep this table aligned when its targets change.

To avoid RAM/swap spikes and excessive SSD writes when compiling and linking Servo
on 16 GB machines, `Makefile` routes Rust build, test, and lint phases through
`.githooks/run-bounded.sh` with conservative defaults:

- `PRECOMMIT_CORES=3` / `PRECOMMIT_THREADS=6` — pins CPU affinity via `taskset`
  (Linux) and caps `RUST_TEST_THREADS`, `RAYON_NUM_THREADS`, `TOKIO_WORKER_THREADS`,
  and `OMP_NUM_THREADS` to at most 6 threads across 3 physical cores.
- `CARGO_JOBS=2` — limits concurrent `rustc` / linker jobs (`-j 2`) so simultaneous
  Servo binary links do not exhaust 16 GB RAM.
- `CARGO_INCREMENTAL=0` — avoids writing ~900 MB of incremental cache shards to
  SSD for workspace crates during pre-commit.
- `nice -n 10` and `ionice -c 2 -n 7` — keeps desktop and disk I/O responsive.

If a phase fails, fix the problem and rerun `make precommit` before committing.
Resolve missing system dependencies rather than skipping the affected crate or
package. Never knowingly commit failing checks. `--no-verify` is for emergencies
only, and the fix must follow immediately.

The checked-in `.githooks/pre-commit` hook calls `make precommit` automatically.
Enable it once per clone with `make hooks`, which sets `core.hooksPath` to
`.githooks`.

### Bridge & runtime verification

- Whenever `packages/api/shim.js`, `@ferrumite/api` (`packages/api/src/`),
  `crates/ferrum-api/src/builtin_channels.rs`, or `crates/ferrum-core/src/commands/`
  change, `make test-js` must pass with zero Rust/JS manifest drift and intact V8
  shim sealing (`window.ferrum` non-writable, non-configurable, frozen).
- Whenever `crates/ferrum-core/src/invoke_transport.rs` changes, keep the wire
  transport isolated behind `InvokeTransportKind` so Ferrumite can adopt Servo's
  native embedder `MessagePort` API once upstream
  [servo/servo#35665](https://github.com/servo/servo/issues/35665) (consolidating
  [servo/servo#47370](https://github.com/servo/servo/issues/47370), PR
  [servo/servo#50462](https://github.com/servo/servo/pull/50462)) lands in a Servo
  release.
- Whenever windowing, Servo embedding, or process-lifecycle code changes,
  smoke-boot `make run-release` (`examples/minimal`) or `make run-demo`
  (`examples/capability-demo`) to confirm clean startup without panic or handshake
  stall.

## When to commit

Commit after a feature or fix is complete and the pre-commit rule passes, unless
the user explicitly asks not to commit yet. Keep each commit focused on one
feature or fix; split unrelated changes into separate commits.
