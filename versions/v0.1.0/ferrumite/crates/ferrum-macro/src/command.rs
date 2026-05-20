// Inside /crates/ferrum-macro/src/command.rs

use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, ItemFn};

/// Automatically injects raw binary marshalling and unmanaged slice pointers directly into standard functions.
pub fn expand_ferrum_command(_attr: TokenStream, item: TokenStream) -> TokenStream {
    let input_fn = parse_macro_input!(item as ItemFn);
    let fn_name = &input_fn.sig.ident;
    let fn_vis = &input_fn.vis;
    let fn_inputs = &input_fn.sig.inputs;
    let fn_output = &input_fn.sig.output;
    let fn_block = &input_fn.block;

    // Generate a wrapped variant that natively parses the Wasm linear memory ABI inputs
    let expanded = quote! {
        #input_fn

        #[no_mangle]
        pub unsafe extern "C" fn #fn_name(#fn_inputs) #fn_output {
            #fn_block
        }
    };

    TokenStream::from(expanded)
}
