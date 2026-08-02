//! `font:load` invoke command handler.

use super::*;

pub fn register_font_commands(router: &Arc<FerrumIpcRouter>) {
    router.register_command("font:load".to_string(), move |args: serde_json::Value| {
        let path = args
            .get("path")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| serde_json::json!({ "err": "missing font path" }))?;
        let url =
            resolve_bundle_font_url(path).map_err(|error| serde_json::json!({ "err": error }))?;
        Ok(serde_json::json!({ "ok": true, "url": url }))
    });
}

fn resolve_bundle_font_url(path: &str) -> Result<String, String> {
    let asset_root = std::env::var_os("FERRUM_BUNDLE_ASSET_ROOT")
        .ok_or_else(|| "bundle asset root is unavailable".to_string())?;
    let asset_base = std::env::var("FERRUM_FONT_ASSET_BASE")
        .map_err(|_| "bundle asset transport is unavailable".to_string())?;
    resolve_bundle_font_url_from(path, std::path::Path::new(&asset_root), &asset_base)
}

pub(crate) fn resolve_bundle_font_url_from(
    path: &str,
    asset_root: &std::path::Path,
    asset_base: &str,
) -> Result<String, String> {
    use std::path::{Component, Path};

    let relative = Path::new(path.trim_start_matches('/'));
    if path.trim().is_empty()
        || relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err("font path must be a relative bundle path".to_string());
    }

    let extension = relative
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| "font path must end in .woff2 or .ttf".to_string())?;
    if !matches!(extension.as_str(), "woff2" | "ttf") {
        return Err("only .woff2 and .ttf bundle fonts are supported".to_string());
    }

    let encoded_path = relative
        .components()
        .map(|component| match component {
            Component::Normal(segment) => Ok(percent_encoding::utf8_percent_encode(
                segment
                    .to_str()
                    .ok_or_else(|| "font path must be valid UTF-8".to_string())?,
                percent_encoding::NON_ALPHANUMERIC,
            )
            .to_string()),
            _ => Err("font path must be a relative bundle path".to_string()),
        })
        .collect::<Result<Vec<_>, _>>()?
        .join("/");

    let root = asset_root
        .canonicalize()
        .map_err(|error| format!("bundle asset root is unavailable: {error}"))?;
    let candidate = root.join(relative);
    let canonical = candidate
        .canonicalize()
        .map_err(|_| format!("bundle font not found: {path}"))?;
    if !canonical.starts_with(&root) || !canonical.is_file() {
        return Err(format!("bundle font not found: {path}"));
    }
    Ok(format!(
        "{}/{encoded_path}",
        asset_base.trim_end_matches('/')
    ))
}
