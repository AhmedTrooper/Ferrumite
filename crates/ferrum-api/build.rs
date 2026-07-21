/// Build script for `ferrum-api`.
///
/// `ferrum-helper` is a runtime subprocess binary, not a library dep,
/// so it cannot appear in `[dependencies]`. Cargo's artifact-dep feature
/// (`artifact = "bin"`) would handle this cleanly but requires the unstable
/// `-Z bindeps` flag on stable Rust.
///
/// Instead, `locate_helper_binary()` in `app.rs` detects a missing helper at
/// *runtime* (after Cargo has released the build lock) and invokes
/// `cargo build -p ferrum-helper` as a one-shot subprocess — no deadlock.
///
/// This script just emits `rerun-if-changed` directives so that incremental
/// rebuilds of `ferrum-api` stay correct when the helper's source changes.

fn main() {
    println!("cargo:rerun-if-changed=../ferrum-helper/src");
    println!("cargo:rerun-if-changed=../ferrum-helper/Cargo.toml");
}
