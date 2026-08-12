use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeepLinkBundleConfig {
    pub bundle_id: String,
    pub schemes: Vec<String>,
}

pub fn from_config(config: Option<&Value>, app_name: &str) -> Result<DeepLinkBundleConfig, String> {
    let Some(config) = config else {
        return Ok(DeepLinkBundleConfig::default());
    };
    let Some(deep_links) = config.get("deep_links") else {
        return Ok(DeepLinkBundleConfig::default());
    };
    if deep_links.get("disabled").and_then(Value::as_bool) == Some(true) {
        return Ok(DeepLinkBundleConfig::default());
    }

    let raw_schemes = match deep_links.get("schemes") {
        Some(value) => value.as_array().ok_or_else(|| {
            "deep_links.schemes must be an array of URI scheme strings".to_string()
        })?,
        None => return Ok(DeepLinkBundleConfig::default()),
    };
    let mut schemes = Vec::with_capacity(raw_schemes.len());
    for value in raw_schemes {
        let raw = value
            .as_str()
            .ok_or_else(|| "deep_links.schemes must contain only strings".to_string())?;
        let scheme = raw.trim().to_ascii_lowercase();
        if scheme.is_empty() {
            return Err("deep_links.schemes must not contain empty strings".to_string());
        }
        if !schemes.contains(&scheme) {
            schemes.push(scheme);
        }
    }
    ferrum_single_instance::bundle::validate_schemes(&schemes)
        .map_err(|error| format!("invalid deep_links.schemes: {error}"))?;

    if schemes.is_empty() {
        return Ok(DeepLinkBundleConfig::default());
    }
    let bundle_id = deep_links
        .get("bundle_id")
        .and_then(Value::as_str)
        .or_else(|| config.get("bundle_id").and_then(Value::as_str))
        .map(str::to_owned)
        .unwrap_or_else(|| default_bundle_id(app_name));

    Ok(DeepLinkBundleConfig { bundle_id, schemes })
}

fn default_bundle_id(app_name: &str) -> String {
    let slug: String = app_name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "com.ferrumite.app".to_string()
    } else {
        format!("com.ferrumite.{slug}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_normalizes_and_deduplicates_schemes() {
        let config = serde_json::json!({
            "deep_links": {
                "bundle_id": "dev.ferrum.Example",
                "schemes": ["MyApp", "myapp", "myapp-beta"]
            }
        });
        let parsed = from_config(Some(&config), "Example").unwrap();
        assert_eq!(parsed.bundle_id, "dev.ferrum.Example");
        assert_eq!(parsed.schemes, ["myapp", "myapp-beta"]);
    }

    #[test]
    fn rejects_invalid_scheme_before_packaging() {
        let config = serde_json::json!({ "deep_links": { "schemes": ["bad scheme"] } });
        assert!(from_config(Some(&config), "Example").is_err());
    }
}
