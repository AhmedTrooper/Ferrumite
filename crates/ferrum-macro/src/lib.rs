extern crate proc_macro;

use proc_macro::TokenStream;

// Keeping modules internal avoids polluting the public macro namespace with implementation details.
mod command;
mod plugin;

/// Exposing this attribute enables boilerplate-free command serialization and ABI wrapping across the framework.
#[proc_macro_attribute]
pub fn ferrum_command(attr: TokenStream, item: TokenStream) -> TokenStream {
    command::expand_ferrum_command(attr, item)
}

/// Injecting lifecycle tracking at compile time ensures plugins integrate safely with the main engine runloop.
#[proc_macro_attribute]
pub fn ferrum_plugin(attr: TokenStream, item: TokenStream) -> TokenStream {
    plugin::expand_ferrum_plugin(attr, item)
}
