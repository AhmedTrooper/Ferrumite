use serde_json::Value;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredPlugin {
    pub id: String,
    pub path: PathBuf,
}

pub fn discover(node_modules: &Path) -> io::Result<Vec<DiscoveredPlugin>> {
    if !node_modules.is_dir() {
        return Ok(Vec::new());
    }

    let mut packages = Vec::new();
    for entry in fs::read_dir(node_modules)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if path.file_name().and_then(|name| name.to_str()) == Some(".bin") {
            continue;
        }
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with('@'))
        {
            for scoped in fs::read_dir(path)? {
                let scoped = scoped?;
                if scoped.path().is_dir() {
                    packages.push(scoped.path());
                }
            }
        } else {
            packages.push(path);
        }
    }

    let mut plugins = packages
        .into_iter()
        .filter_map(|package| discover_package(&package).transpose())
        .collect::<io::Result<Vec<_>>>()?;
    plugins.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(plugins)
}

fn discover_package(package: &Path) -> io::Result<Option<DiscoveredPlugin>> {
    let manifest_path = package.join("package.json");
    let manifest: Value = match fs::read_to_string(&manifest_path) {
        Ok(contents) => serde_json::from_str(&contents).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: {error}", manifest_path.display()),
            )
        })?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let Some(id) = manifest.get("name").and_then(Value::as_str) else {
        return Ok(None);
    };
    if !id.starts_with("@ferrumite/plugin-") && !id.starts_with("ferrumite-plugin-") {
        return Ok(None);
    }

    let wasm_path = manifest
        .pointer("/ferrumite/plugin/wasm")
        .or_else(|| manifest.pointer("/ferrumite/wasm"))
        .or_else(|| manifest.get("wasm"))
        .and_then(Value::as_str)
        .and_then(|path| confined_wasm_path(package, path))
        .or_else(|| find_single_wasm(package));
    Ok(wasm_path.map(|path| DiscoveredPlugin {
        id: id.to_string(),
        path,
    }))
}

fn confined_wasm_path(package: &Path, relative_path: &str) -> Option<PathBuf> {
    let candidate = package.join(relative_path);
    if candidate
        .extension()
        .and_then(|extension| extension.to_str())
        != Some("wasm")
    {
        return None;
    }
    let package = package.canonicalize().ok()?;
    let candidate = candidate.canonicalize().ok()?;
    candidate.starts_with(package).then_some(candidate)
}

fn find_single_wasm(package: &Path) -> Option<PathBuf> {
    let mut wasm_files = fs::read_dir(package)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|extension| extension.to_str()) == Some("wasm"));
    let first = wasm_files.next()?;
    wasm_files.next().is_none().then_some(first)
}

pub fn merge_into_config(config: &mut Value, plugins: &[DiscoveredPlugin]) -> io::Result<usize> {
    let instances = config
        .pointer_mut("/plugins/instances")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "plugins.instances must be an array",
            )
        })?;
    let mut added = 0;
    for plugin in plugins {
        if instances
            .iter()
            .any(|instance| instance.get("id").and_then(Value::as_str) == Some(&plugin.id))
        {
            continue;
        }
        instances.push(serde_json::json!({
            "id": plugin.id,
            "path": plugin.path,
            "permissions": []
        }));
        added += 1;
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn discovers_manifest_declared_scoped_plugin() {
        let root = tempdir().unwrap();
        let node_modules = root.path().join("node_modules");
        let package = node_modules.join("@ferrumite").join("plugin-sql");
        fs::create_dir_all(&package).unwrap();
        fs::write(
            package.join("package.json"),
            r#"{"name":"@ferrumite/plugin-sql","ferrumite":{"plugin":{"wasm":"dist/sql.wasm"}}}"#,
        )
        .unwrap();
        fs::create_dir_all(package.join("dist")).unwrap();
        fs::write(package.join("dist/sql.wasm"), b"wasm").unwrap();

        assert_eq!(
            discover(&node_modules).unwrap(),
            vec![DiscoveredPlugin {
                id: "@ferrumite/plugin-sql".into(),
                path: package.join("dist/sql.wasm"),
            }]
        );
    }

    #[test]
    fn merges_plugin_once() {
        let mut config = serde_json::json!({"plugins":{"instances":[]}});
        let plugin = DiscoveredPlugin {
            id: "@ferrumite/plugin-sql".into(),
            path: PathBuf::from("node_modules/sql/sql.wasm"),
        };
        assert_eq!(
            merge_into_config(&mut config, &[plugin.clone(), plugin]).unwrap(),
            1
        );
        assert_eq!(config["plugins"]["instances"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn rejects_manifest_paths_outside_package() {
        let root = tempdir().unwrap();
        let node_modules = root.path().join("node_modules");
        let package = node_modules.join("@ferrumite").join("plugin-sql");
        fs::create_dir_all(&package).unwrap();
        fs::write(
            package.join("package.json"),
            r#"{"name":"@ferrumite/plugin-sql","wasm":"../../../outside.wasm"}"#,
        )
        .unwrap();
        fs::write(root.path().join("outside.wasm"), b"wasm").unwrap();

        assert!(discover(&node_modules).unwrap().is_empty());
    }
}
