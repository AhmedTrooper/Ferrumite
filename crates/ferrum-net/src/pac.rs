//! PAC (Proxy Auto-Configuration) evaluator.
//!
//! PAC scripts are JavaScript snippets that expose `FindProxyForURL(url, host)`.
//! We run them in an embedded [`boa_engine`] context — this gives us a
//! deterministic, dependency-free PAC runner that works in both the main
//! daemon and the app helper process.
//!
//! The most common PAC helpers (`dnsDomainIs`, `isPlainHostName`, `shExpMatch`)
//! are registered as native bindings so scripts don't have to depend on a
//! browser environment.

use std::sync::Arc;

use boa_engine::{
    js_string,
    native_function::NativeFunction,
    Context, JsNativeError, JsResult, JsString, JsValue, Source,
};
use parking_lot::Mutex;
use url::Url;

use crate::error::{ProxyError, ProxyResult};

type Args = Vec<JsValue>;

fn dns_domain_is(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let host = arg_str(args, 0, ctx)?;
    let suffix = arg_str(args, 1, ctx)?;
    Ok(JsValue::from(
        host.to_std_string_escaped()
            .ends_with(&suffix.to_std_string_escaped()),
    ))
}

fn is_plain_host_name(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let host = arg_str(args, 0, ctx)?;
    Ok(JsValue::from(!host.to_std_string_escaped().contains('.')))
}

fn sh_exp_match(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let s = arg_str(args, 0, ctx)?.to_std_string_escaped();
    let pat = arg_str(args, 1, ctx)?.to_std_string_escaped();
    Ok(JsValue::from(glob_match(&pat, &s)))
}

fn arg_str(args: &[JsValue], idx: usize, ctx: &mut Context) -> JsResult<JsString> {
    args.get(idx)
        .cloned()
        .unwrap_or(JsValue::undefined())
        .to_string(ctx)
}

/// A compiled PAC script, ready to evaluate against any URL.
#[derive(Clone)]
pub struct PacScript {
    source: Arc<String>,
    /// A long-lived boa context, lazily created on first evaluation.
    ctx: Arc<Mutex<Option<Context>>>,
}

impl PacScript {
    /// Compile a PAC script. Compilation is cheap — it only parses and
    /// installs the helper globals; the JS function bodies run on demand.
    pub fn compile(source: impl Into<String>) -> ProxyResult<Self> {
        let source: String = source.into();
        let ctx = Arc::new(Mutex::new(None));
        // Warm up eagerly so syntax errors surface immediately.
        {
            let mut guard = ctx.lock();
            *guard = Some(Self::build_context(&source)?);
        }
        Ok(Self {
            source: Arc::new(source),
            ctx,
        })
    }

    /// Evaluate the PAC script for `url` and return the directive string
    /// expected by browsers (`"PROXY host:port"`, `"SOCKS5 ..."`,
    /// `"DIRECT"`, or a semicolon-separated chain).
    pub fn evaluate(&self, url: &Url) -> ProxyResult<String> {
        let mut guard = self.ctx.lock();
        let ctx = match guard.as_mut() {
            Some(c) => c,
            None => {
                *guard = Some(Self::build_context(&self.source)?);
                guard.as_mut().expect("just initialised")
            }
        };

        let url_arg = js_string!(url.as_str());
        let host_arg = js_string!(url.host_str().unwrap_or(""));

        let func = ctx
            .global_object()
            .get(js_string!("FindProxyForURL"), ctx)
            .map_err(|e| ProxyError::PacFailed(format!("{e:?}")))?;

        let obj = func
            .as_object()
            .ok_or_else(|| ProxyError::PacFailed("FindProxyForURL is not an object".into()))?
            .clone();

        let js_func = boa_engine::object::builtins::JsFunction::from_object(obj)
            .ok_or_else(|| ProxyError::PacFailed("FindProxyForURL is not callable".into()))?
            .typed::<(JsString, JsString), JsValue>();

        let result = js_func
            .call(ctx, (url_arg, host_arg))
            .map_err(|e| ProxyError::PacFailed(format!("{e:?}")))?;

        result
            .as_string()
            .map(|s| s.to_std_string_escaped())
            .ok_or_else(|| ProxyError::PacFailed("FindProxyForURL did not return a string".into()))
    }

    fn build_context(source: &str) -> ProxyResult<Context> {
        let mut ctx = Context::default();
        Self::install_helpers(&mut ctx).map_err(|e| ProxyError::PacFailed(format!("{e:?}")))?;
        ctx.eval(Source::from_bytes(source))
            .map_err(|e| ProxyError::PacFailed(format!("{e:?}")))?;
        Ok(ctx)
    }

    fn install_helpers(ctx: &mut Context) -> JsResult<()> {
        ctx.register_global_builtin_callable(
            js_string!("dnsDomainIs"),
            2,
            NativeFunction::from_fn_ptr(dns_domain_is),
        )?;
        ctx.register_global_builtin_callable(
            js_string!("isPlainHostName"),
            1,
            NativeFunction::from_fn_ptr(is_plain_host_name),
        )?;
        ctx.register_global_builtin_callable(
            js_string!("shExpMatch"),
            2,
            NativeFunction::from_fn_ptr(sh_exp_match),
        )?;
        Ok(())
    }
}

fn glob_match(pattern: &str, input: &str) -> bool {
    let p = pattern.as_bytes();
    let s = input.as_bytes();
    glob_recurse(p, 0, s, 0)
}

fn glob_recurse(p: &[u8], pi: usize, s: &[u8], si: usize) -> bool {
    let mut pi = pi;
    let mut si = si;
    while pi < p.len() {
        match p[pi] {
            b'*' => {
                // Try matching the rest of `p` against every suffix of `s`.
                while pi + 1 < p.len() && p[pi + 1] == b'*' {
                    pi += 1;
                }
                if pi + 1 == p.len() {
                    return true;
                }
                for j in si..=s.len() {
                    if glob_recurse(p, pi + 1, s, j) {
                        return true;
                    }
                }
                return false;
            }
            b'?' if si < s.len() => {
                pi += 1;
                si += 1;
            }
            c if si < s.len() && s[si] == c => {
                pi += 1;
                si += 1;
            }
            _ => return false,
        }
    }
    si == s.len()
}

#[allow(dead_code)]
fn _unused_anchor(_: JsNativeError) {}
#[allow(dead_code)]
fn _args_unused(_: Args) {}