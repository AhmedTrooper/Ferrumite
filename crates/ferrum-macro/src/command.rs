//! `#[ferrum::command]` attribute macro.
//!
//! The macro turns a normal Rust function whose signature is
//!
//! ```ignore
//! #[ferrum::command]
//! fn add(a: i64, b: i64) -> Result<i64, String> { Ok(a + b) }
//! ```
//!
//! into a `Value -> Result<Value, Value>` wrapper closure that
//! `FerrumIpcRouter::register_command` accepts. Argument extraction
//! is type-driven:
//!
//! * **Required args** — `String`, `i64`, `bool`, `serde_json::Value`,
//!   etc. — must be present in the incoming JSON object. A missing
//!   key, a `null`, or a value of the wrong JSON shape becomes
//!   `Err({ "err": "failed to parse argument '<name>': <serde err>" })`.
//! * **Optional args** — declared as `Option<T>` for some `T` — fall
//!   back to `None` when the key is missing or the JSON value is
//!   `null`. Present-but-malformed values still error.
//!
//! The success arm of the inner `Result` is serialised via
//! `serde_json::to_value`. The error arm is rendered with
//! `format!("{}", err)` so any `Display`-able error type works.
//!
//! Async fns and non-`Result` return types are rejected at compile
//! time with a `compile_error!`.

use proc_macro::TokenStream;
use quote::quote;
use syn::{FnArg, ItemFn, Pat, ReturnType, Type, parse_macro_input};

pub fn expand_ferrum_command(_attr: TokenStream, item: TokenStream) -> TokenStream {
    let input_fn = parse_macro_input!(item as ItemFn);
    let fn_name = &input_fn.sig.ident;
    let fn_inputs = &input_fn.sig.inputs;
    let fn_output = &input_fn.sig.output;
    let fn_block = &input_fn.block;
    let fn_vis = &input_fn.vis;

    if input_fn.sig.asyncness.is_some() {
        return TokenStream::from(quote! {
            compile_error!("#[ferrum::command] requires a sync function; router handlers run on the IPC pump, which is sync");
        });
    }

    let is_result = matches!(
        fn_output,
        ReturnType::Type(_, ty)
            if matches!(&**ty, Type::Path(p) if p.path.segments.last().map(|s| s.ident == "Result").unwrap_or(false))
    );
    if !is_result {
        return TokenStream::from(quote! {
            compile_error!("#[ferrum::command] return type must be Result<T, E> where E: std::fmt::Display and T: serde::Serialize");
        });
    }

    let mut extractions = Vec::new();
    let mut arg_names = Vec::new();

    for arg in fn_inputs {
        let FnArg::Typed(pat_type) = arg else {
            return reject(
                "#[ferrum::command] does not support `self` arguments; use a free function",
            );
        };
        let Pat::Ident(pat_ident) = &*pat_type.pat else {
            return reject("#[ferrum::command] only supports simple identifier arguments");
        };
        let arg_name = &pat_ident.ident;
        let arg_name_str = arg_name.to_string();
        let arg_type = &pat_type.ty;
        let is_optional = type_is_option(arg_type);

        if is_optional {
            // For `Option<T>`: missing or null → None; present → Some(T).
            extractions.push(quote! {
                let #arg_name: #arg_type = match args.get(#arg_name_str) {
                    None | Some(serde_json::Value::Null) => None,
                    Some(v) => match serde_json::from_value(v.clone()) {
                        Ok(v) => Some(v),
                        Err(e) => return Err(serde_json::json!({
                            "err": format!(
                                "failed to parse argument '{}': {}",
                                #arg_name_str, e
                            )
                        })),
                    },
                };
            });
        } else {
            // Required: must be present and parse.
            extractions.push(quote! {
                let #arg_name: #arg_type = match serde_json::from_value(
                    args.get(#arg_name_str)
                        .cloned()
                        .unwrap_or(serde_json::Value::Null)
                ) {
                    Ok(v) => v,
                    Err(e) => return Err(serde_json::json!({
                        "err": format!(
                            "failed to parse argument '{}': {}",
                            #arg_name_str, e
                        )
                    })),
                };
            });
        }
        arg_names.push(arg_name);
    }

    let expanded = quote! {
        #fn_vis fn #fn_name(args: serde_json::Value) -> std::result::Result<serde_json::Value, serde_json::Value> {
            #(#extractions)*

            fn __ferrum_inner(#fn_inputs) #fn_output {
                #fn_block
            }

            match __ferrum_inner(#(#arg_names),*) {
                Ok(val) => match serde_json::to_value(val) {
                    Ok(v) => Ok(v),
                    Err(e) => Err(serde_json::json!({
                        "err": format!("failed to serialise success response: {}", e)
                    })),
                },
                Err(err) => Err(serde_json::json!({
                    "err": format!("{}", err)
                })),
            }
        }
    };

    TokenStream::from(expanded)
}

/// Returns `true` iff `ty` is exactly `Option<T>` for some `T`. Used
/// to switch between required and optional extraction strategies.
fn type_is_option(ty: &Type) -> bool {
    let Type::Path(p) = ty else {
        return false;
    };
    let Some(last) = p.path.segments.last() else {
        return false;
    };
    if last.ident != "Option" {
        return false;
    }
    // Reject exotic Option paths like `<T as Trait>::Option` — the
    // safe default is "treat as required". This matches the macro's
    // no-surprises principle.
    p.qself.is_none() && p.path.leading_colon.is_none()
}

fn reject(msg: &str) -> TokenStream {
    TokenStream::from(quote! { compile_error!(#msg); })
}
