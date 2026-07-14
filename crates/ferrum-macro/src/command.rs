use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, ItemFn};

/// Generates a wrapper closure extracting each named arg from the `args: Value` JSON object with proper type coercion.
pub fn expand_ferrum_command(_attr: TokenStream, item: TokenStream) -> TokenStream {
    let input_fn = parse_macro_input!(item as ItemFn);
    let fn_name = &input_fn.sig.ident;
    let fn_inputs = &input_fn.sig.inputs;
    let fn_output = &input_fn.sig.output;
    let fn_block = &input_fn.block;
    let vis = &input_fn.vis;
    let asyncness = &input_fn.sig.asyncness;
    
    let mut extractions = Vec::new();
    let mut arg_names = Vec::new();
    
    for arg in fn_inputs {
        if let syn::FnArg::Typed(pat_type) = arg {
            if let syn::Pat::Ident(pat_ident) = &*pat_type.pat {
                let arg_name = &pat_ident.ident;
                let arg_name_str = arg_name.to_string();
                let arg_type = &pat_type.ty;
                
                extractions.push(quote! {
                    let #arg_name: #arg_type = match serde_json::from_value(
                        args.get(#arg_name_str).cloned().unwrap_or(serde_json::Value::Null)
                    ) {
                        Ok(v) => v,
                        Err(e) => return Err(serde_json::json!({
                            "err": format!("failed to parse argument '{}': {}", #arg_name_str, e)
                        })),
                    };
                });
                arg_names.push(arg_name);
            }
        }
    }
    
    let expanded = quote! {
        #vis fn #fn_name(args: serde_json::Value) -> std::result::Result<serde_json::Value, serde_json::Value> {
            #(#extractions)*
            
            #asyncness fn __ferrum_inner(#fn_inputs) #fn_output {
                #fn_block
            }
            
            let result = __ferrum_inner(#(#arg_names),*);
            
            match result {
                Ok(val) => match serde_json::to_value(val) {
                    Ok(v) => Ok(v),
                    Err(e) => Err(serde_json::json!({
                        "err": format!("failed to serialize success response: {}", e)
                    })),
                },
                Err(err) => Err(serde_json::json!({
                    "err": format!("{:?}", err)
                }))
            }
        }
    };
    
    TokenStream::from(expanded)
}
