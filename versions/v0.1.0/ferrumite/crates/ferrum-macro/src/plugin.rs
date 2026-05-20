use proc_macro::TokenStream;
use quote::quote;
use syn::{ItemStruct, parse_macro_input};

pub fn expand_ferrum_plugin(_attr: TokenStream, item: TokenStream) -> TokenStream {
    let input_struct = parse_macro_input!(item as ItemStruct);
    let struct_name = &input_struct.ident;
    let struct_vis = &input_struct.vis;
    let struct_fields = &input_struct.fields;

    let expanded = quote! {
        #struct_vis struct #struct_name #struct_fields
    };

    TokenStream::from(expanded)
}
