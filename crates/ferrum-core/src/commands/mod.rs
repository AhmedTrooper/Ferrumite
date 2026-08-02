//! P-07: per-module invoke command handlers.
//!
//! Before P-07, every `register_*_commands` lived inline in
//! `crates/ferrum-core/src/lib.rs` (~4.5k lines). Extracting them into
//! `commands/{process,proxy,config,fs,os,shell,shm,updater,window,splash,plugin,font,tray,menu,shortcut,http,app_lifecycle}.rs`
//! keeps `FerrumEngineCore::bootstrap()` small and lets each command
//! surface evolve independently.
//!
//! Re-exports: every public function previously declared in `lib.rs`
//! stays reachable at the same path (`crate::register_process_commands`,
//! etc.) so external callers don't break.

use crate::ipc::FerrumIpcRouter;
use std::sync::Arc;

pub mod app_lifecycle;
pub mod config;
pub mod font;
pub mod fs;
pub mod http;
pub mod menu_bridge;
pub mod os;
pub mod plugin;
pub mod process;
pub mod proxy;
pub mod shell;
pub mod shm;
pub mod shortcut_bridge;
pub mod single_instance;
pub mod splash;
pub mod tray_bridge;
pub mod updater;
pub mod window;
