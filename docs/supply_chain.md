# Supply Chain & Dependency Pin Policy (P-36)

Shipping Servo means **Ferrumite owns CVEs** (Electron model). This doc is the pin + upgrade playbook.

## Pinned engine versions (workspace `Cargo.toml`)

- `servo 0.3.0`, `webrender 0.68.0`, `winit 0.30.0`, `wasmtime 21.0.0`, `rustls 0.23` (aws_lc_rs)
- Pinned via `workspace.dependencies` — bump only with explicit `cargo update -p <crate>` + `cargo test --workspace` + manual Servo compat check (`docs/supported_web_stacks.md` matrix).

## Upgrade cadence

- **Monthly**: `cargo audit` / `cargo deny check` (advisories, bans, licenses). CI runs `cargo deny` if present; local: `cargo install cargo-deny && cargo deny check`.
- **Quarterly**: major engine bumps (Servo/wasmtime/rustls) — create dedicated PR, update `architecture.md` decision log, verify `cargo run -p minimal` + `examples/capability-demo` boots.
- **Immediate**: `RUSTSEC` advisory with `critical` — patch within 24h, tag `0.2.x` hotfix.

## Verification

- `cargo deny check` (advisories + bans) — add to `.github/workflows/ci.yml` as soft gate first, promote to hard after fixing existing advisories.
- `cargo audit` alternative: `cargo install cargo-audit && cargo audit`
- Lockfiles: `Cargo.lock` is committed for binaries (`cli`, `examples/*`) and for framework consumers via `cargo update` pin; not hand-edited.

## Updater vs framework releases

- **Updater** (`ferrum-updater`) signs **app bundles** (ed25519, `sign-update` CLI) — rotate keys via `ManifestKeyring::Multi`.
- **Framework** releases bump `workspace.package.version` and note engine bumps in `CHANGELOG.md`.

## Next steps

- [ ] Add `deny.toml` (bans: `GPL-3.0` copyleft, duplicate `serde` major) and CI job `cargo-deny`.
- [ ] Document `SECURITY.md` disclosure channel (private email) — see `README.md` Security disclosures.
