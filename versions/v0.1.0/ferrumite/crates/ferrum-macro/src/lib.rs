extern crate proc_macro;

use proc_macro::TokenStream;

// Make these internal to the macro crate so Rust doesn't complain
mod command;
mod plugin;

/// Registers an asynchronous framework command inside a plugin,
/// automatically generating zero-copy serialization and Wasm ABI wrappers.
#[proc_macro_attribute]
pub fn ferrum_command(attr: TokenStream, item: TokenStream) -> TokenStream {
    command::expand_ferrum_command(attr, item)
}

/// Marks a struct as a production-ready Ferrumite plugin, injecting
/// framework lifecycle tracking and manifest layout hooks.
#[proc_macro_attribute]
pub fn ferrum_plugin(attr: TokenStream, item: TokenStream) -> TokenStream {
    plugin::expand_ferrum_plugin(attr, item)
}
