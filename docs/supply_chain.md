# Supply Chain & Dependency Pin Policy (P-36)

Shipping Servo means **Ferrumite owns CVEs** (Electron model). This doc is the pin + upgrade playbook.

## Pinned engine versions (workspace `Cargo.toml`)

- `servo 0.3.0`, `webrender 0.68.0`, `winit 0.30.0`, `wasmtime 21.0.0`, `rustls 0.23` (`aws_lc_rs`)
- Pinned via `workspace.dependencies` — bump only with explicit `cargo update -p <crate>` + `make precommit` + manual Servo compat check (`docs/supported_web_stacks.md`).

## Upgrade cadence

- **Monthly**: run `cargo audit` / `cargo deny check` locally (advisories, bans, licenses). Note: `cargo-deny` is not yet wired as a CI job in `.github/workflows/ci.yml`.
- **Quarterly**: major engine bumps (Servo/wasmtime/rustls) — create a dedicated PR, document behavior changes in `README.md` / `docs/supported_web_stacks.md`, and verify `cargo run -p minimal --release` + `cargo run -p capability-demo --release` boot cleanly.
- **Immediate**: `RUSTSEC` advisory with `critical` — patch within 24h and cut a hotfix release.

## Verification

- Local advisory checks: `cargo install cargo-audit && cargo audit` or `cargo install cargo-deny && cargo deny check`.
- Lockfiles: `Cargo.lock` is committed and updated via `cargo add` / `cargo update`; do not hand-edit lockfiles.

## Updater vs framework releases

- **Updater** (`ferrum-updater`) signs **app bundles** (ed25519 via `ferrumite-cli sign-update`) — rotate keys via `ManifestKeyring::Multi`.
- **Framework** releases bump `workspace.package.version` in `Cargo.toml`.

## Next steps

- [ ] Add `deny.toml` (bans: `GPL-3.0` copyleft, duplicate `serde` major) and wire `cargo-deny` into `.github/workflows/ci.yml`.
- [ ] Add a dedicated `SECURITY.md` disclosure policy alongside the note in `README.md`.
