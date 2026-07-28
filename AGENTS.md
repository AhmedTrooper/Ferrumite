1. Treat Ferrumite as a production framework, never as an application, demo, toy, prototype, or proof of concept.
2. Benchmark architecture, security, APIs, tooling, documentation, and developer experience strictly against Tauri v2 and current Electron; Tauri v1 is explicitly not a competitor or reference target.
3. Every changed line must be production-grade, modular, maintainable, testable, secure by default, and justified by a concrete framework requirement.
4. Before editing, inspect all affected modules, public contracts, call sites, tests, documentation, platform implementations, and applicable configuration.
5. Keep changes minimal and root-cause focused; never add placeholders, silent fallbacks, duplicated logic, dead code, speculative abstractions, or unrelated fixes.
6. Preserve strict process isolation, least-privilege capabilities, validated IPC boundaries, bounded resource usage, and explicit error propagation across every platform.
7. Add or update focused tests for every behavior change, regression, public API, security boundary, serialization contract, and platform-specific path.
8. After every change set, run `cargo fmt --all -- --check`, `cargo check --workspace --all-targets`, and `cargo clippy --workspace --all-targets --all-features -- -D warnings`; proceed only when all pass.
9. Before handoff, run the narrowest relevant tests followed by `cargo test --workspace --all-features`, plus affected TypeScript builds and tests; report any blocker without claiming success.
10. Provide a Conventional Commit message only after every required gate passes, and never commit, weaken a gate, suppress a warning, or mark work complete to bypass a failure.
