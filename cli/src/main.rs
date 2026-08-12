use std::env;
use std::fs;
use std::path::Path;
use std::process::{Command, exit};

mod bundle_linux;
mod bundle_macos;
mod bundle_windows;
mod deep_links;
mod dev;
mod npm_plugins;
mod sign;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();

    if args.len() < 2 {
        print_usage();
        exit(1);
    }

    let command = &args[1];
    match command.as_str() {
        "new" => {
            if args.len() < 3 {
                eprintln!("Error: Missing project name.");
                print_usage();
                exit(1);
            }
            let project_name = &args[2];
            scaffold_project(project_name)?;
        }
        "build" => {
            let with_plugins = args.iter().any(|a| a == "--with-plugins");
            build_project(true, with_plugins)?;
        }
        "dev" => {
            dev::run_dev_mode()?;
        }
        "bundle" => {
            let target = parse_target_arg(&args[2..]);
            let macos_opts = bundle_macos::parse_macos_bundle_opts(&args[2..])
                .map_err(|e| format!("invalid --sign/--notarize options: {e}"))?;
            let win_opts = bundle_windows::parse_windows_bundle_opts(&args[2..])
                .map_err(|e| format!("invalid Windows bundling options: {e}"))?;
            let linux_opts = bundle_linux::parse_linux_bundle_opts(&args[2..])
                .map_err(|e| format!("invalid Linux bundling options: {e}"))?;
            bundle_project(
                target.as_deref(),
                Some(&macos_opts),
                Some(&win_opts),
                Some(&linux_opts),
            )?;
        }
        "sign-update" => {
            if let Err(e) = sign::run_sign_update(&args[2..]) {
                eprintln!("sign-update failed: {e}");
                exit(1);
            }
        }
        "generate-key" => {
            if let Err(e) = sign::run_generate_key() {
                eprintln!("generate-key failed: {e}");
                exit(1);
            }
        }
        "--help" | "-h" => {
            print_usage();
        }
        "--version" | "-v" => {
            println!("Ferrumite CLI v0.1.0");
        }
        _ => {
            eprintln!("Error: Unknown command '{}'", command);
            print_usage();
            exit(1);
        }
    }

    Ok(())
}

fn print_usage() {
    println!("Ferrumite CLI - Build blazing fast desktop apps");
    println!("Usage:");
    println!("  ferrumite <command> [args]");
    println!("\nCommands:");
    println!("  new <name>                  Create a new Ferrumite project");
    println!("  build                       Compile the current project for production");
    println!("  dev                         Run the current project in development mode");
    println!(
        "  bundle [--target <target>]  Package application into distribution installers (.AppImage, .dmg, .nsi, tar.gz)"
    );
    println!(
        "  sign-update --private-key <b64> --manifest <path>  Sign an update manifest (ed25519 canonical)"
    );
    println!("  generate-key                            Generate ed25519 keypair for updater");
    println!("\nBundle options (macOS only):");
    println!(
        "  --sign <IDENTITY>           Codesign with the given Developer ID (e.g. \"Developer ID Application: Foo (TEAMID)\")"
    );
    println!("  --notarize                  Submit the DMG to Apple notarisation (implies --sign)");
    println!("  --keychain-profile <NAME>   notarytool keychain profile name");
    println!("  --entitlements <PATH>       Custom entitlements plist (default: synthesised)");
    println!(
        "  --sandbox <off|app-store>   Enable App Sandbox (off=developer, app-store=App Store submission)"
    );
    println!(
        "  --dry-run                   Print codesign/notarytool commands without running them"
    );
    println!("\nBundle options (Windows only):");
    println!("  --cert-pfx <PATH>           Sign MSIX/MSI with a .pfx code-signing certificate");
    println!("  --cert-pfx-password <PWD>   Password for --cert-pfx");
    println!("  --cert-pfx-password-empty   Pass an empty password to signtool (test certs)");
    println!("  --cert-thumbprint <SHA1>    Sign with a cert already in the certificate store");
    println!("  --cert-store <NAME>         Certificate store name (default: My)");
    println!("  --timestamp-url <URL>       RFC 3161 timestamp server (recommended)");
    println!("  --publisher <CN=>           MSIX publisher identity (default: CN=Ferrumite)");
    println!("  --publisher-display-name <NAME>   MSIX publisher display name (default: app name)");
    println!("  --dry-run                   Print makeappx/signtool commands without running them");
    println!("\nBundle options (Linux only):");
    println!("  --snap-grade <stable|candidate|beta|edge>   Snap channel grade (default: stable)");
    println!(
        "  --snap-confinement <strict|devmode|classic> Snap confinement mode (default: strict)"
    );
    println!(
        "  --flatpak-runtime <ID//VER>      Flatpak runtime (default: org.freedesktop.Platform//23.08)"
    );
    println!(
        "  --flatpak-sdk <ID//VER>          Flatpak SDK (default: org.freedesktop.Sdk//23.08)"
    );
    println!(
        "  --dry-run                        Print snapcraft/flatpak-builder commands without running them"
    );
    println!("\nOptions:");
    println!("  -h, --help                  Show help information");
    println!("  -v, --version               Show version information");
}

fn resolve_ferrum_api_dependency() -> String {
    // Check FERRUMITE_PATH env var first to allow overriding the local api path
    if let Ok(env_path) = env::var("FERRUMITE_PATH") {
        let p = Path::new(&env_path);
        if p.join("crates/ferrum-api").exists() {
            return format!("path = \"{}\"", p.join("crates/ferrum-api").display());
        } else if p.exists() && p.file_name().and_then(|n| n.to_str()) == Some("ferrum-api") {
            return format!("path = \"{}\"", p.display());
        }
    }

    // Search parent directories to find the monorepo workspace root for ferrum-api
    if let Ok(mut current_dir) = env::current_dir() {
        loop {
            let candidate = current_dir.join("crates/ferrum-api");
            if candidate.exists() {
                if let Ok(canonical) = candidate.canonicalize() {
                    return format!("path = \"{}\"", canonical.display());
                } else {
                    return format!("path = \"{}\"", candidate.display());
                }
            }
            if !current_dir.pop() {
                break;
            }
        }
    }

    // Fallback to crates.io published version if no local monorepo source is found
    "version = \"0.1.0\"".to_string()
}

fn scaffold_project(name: &str) -> Result<(), Box<dyn std::error::Error>> {
    let path = Path::new(name);
    if path.exists() {
        eprintln!("Error: Directory '{}' already exists.", name);
        exit(1);
    }

    println!("🚀 Initializing new Ferrumite project: {}", name);

    // Create the src and ui directories for the new project layout
    fs::create_dir_all(path.join("src"))?;
    fs::create_dir_all(path.join("ui"))?;

    // Resolve the ferrum-api dependency path to support both monorepo development and standalone usage
    let api_dep = resolve_ferrum_api_dependency();

    // Define the initial Cargo.toml configuration for the new project
    let cargo_toml = format!(
        r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2024"

[dependencies]
ferrum-api = {{ {api_dep} }}
tokio = {{ version = "1.38.0", features = ["full"] }}
serde = {{ version = "1.0", features = ["derive"] }}
serde_json = "1.0"
"#
    );

    // Generate a default README to guide the user on project structure
    let readme_md = format!(
        r#"# {name}

Generated by Ferrumite.

## Project Structure
- `src/main.rs`: The core Rust application logic.
- `ui/index.html`: Your app's frontend entry point.
- `ui/style.css`: Local stylesheet (no remote fonts).
- `ui/app.js`: Frontend IPC bridge that calls `window.ferrum.invoke`.
- `ferrum.config.json`: The application's core configuration, including security and capability rules. 

### Security & Capabilities
By default, the template only grants the exact window permissions needed for the custom titlebar (`window:drag`, `window:minimize`, `window:maximize`, `window:close`). 

If your app needs to read files, fetch URLs, or use other OS services, you MUST explicitly opt-in by adding them to the `permissions.rules` array in `ferrum.config.json`. For example:
```json
{{
  "identifier": "fs:read",
  "allow": ["$APP_DATA/**"]
}}
```

## Running the App
Use `ferrumite dev` to start development.
"#
    );

    // Derive bundle_id for namespacing (P-30: secret store + config scope)
    let bundle_id = format!(
        "com.ferrumite.{}",
        name.to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>()
            .trim_matches('-')
    );
    let bundle_id = if bundle_id == "com.ferrumite." {
        "com.ferrumite.app".to_string()
    } else {
        bundle_id
    };

    // Setup the default ferrum config with strict security defaults
    let config_json = format!(
        r#"{{
  "app": {{
    "name": "{name}",
    "version": "0.1.0"
  }},
  "bundle_id": "{bundle_id}",
  "window": {{
    "title": "{name} - Ferrumite View",
    "width": 1024,
    "height": 768,
    "resizable": true,
    "visible": false,
    "decorations": false,
    "transparent": true,
    "fullscreen": false
  }},
  "security": {{
    "sandbox": "strict"
  }},
  "shortcuts": {{
    "F5": "Reload",
    "Ctrl+R": "Reload",
    "F11": "ToggleFullscreen",
    "Escape": "ExitFullscreen",
    "Ctrl+W": "Close"
  }},
  "permissions": {{
    "rules": [
      {{
        "identifier": "window:drag"
      }},
      {{
        "identifier": "window:minimize"
      }},
      {{
        "identifier": "window:maximize"
      }},
      {{
        "identifier": "window:close"
      }}
    ]
  }}
}}
"#
    );

    // Generate the main entry point code for the Rust application
    let main_rs = format!(
        r#"use ferrum_api::app::App;
use ferrum_api::window::WindowBuilder;
use ferrum_api::command;

#[derive(serde::Serialize)]
struct GreetResponse {{
    message: String,
}}

#[command]
fn greet(name: Option<String>) -> Result<GreetResponse, String> {{
    let n = name.unwrap_or_else(|| "World".to_string());
    println!("[Rust Command] greet invoked with: {{}}", n);
    Ok(GreetResponse {{
        message: format!("Hello, {{}}! Welcome to your new Ferrumite application.", n)
    }})
}}

#[tokio::main]
async fn main() -> ferrum_api::error::Result<()> {{
    println!("[{name}] Starting Ferrumite application...");

    let window = WindowBuilder::new()
        .title("{name}")
        .inner_size(1024.0, 768.0)
        .resizable(true);

    let app = App::builder()
        .with_window(window)
        .html_path("ui/index.html")
        .invoke_handler("greet", greet)
        .build()
        .await?;

    println!("[{name}] Application event loop active.");
    app.run()
}}
"#
    );

    // Provide a default frontend template. Local assets only — no CDN,
    // no inline event handlers, no 'unsafe-inline'. CSP enforced by
    // `default-src 'self'` shipped in the config above.
    let index_html = format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="UTF-8">
    <meta name="viewport" content="width=device-width, initial-scale=1.0">
    <title>{name}</title>
    <link rel="stylesheet" href="style.css">
</head>
<body>
    <div id="titlebar" data-tauri-drag-region>
        <span class="title">{name}</span>
        <div class="titlebar-buttons">
            <button id="tb-min" type="button" aria-label="Minimize"></button>
            <button id="tb-max" type="button" aria-label="Maximize"></button>
            <button id="tb-close" type="button" aria-label="Close"></button>
        </div>
    </div>
    <main>
        <h1>{name}</h1>
        <p>Edit <code>ui/index.html</code> and rebuild to iterate.</p>
        <form id="greet-form">
            <label for="name-input">Name</label>
            <input id="name-input" type="text" value="Developer" autocomplete="off">
            <button type="submit">Greet backend</button>
        </form>
        <pre id="response" aria-live="polite">No invocation yet.</pre>
    </main>
    <script src="app.js"></script>
</body>
</html>
"#
    );

    // Minimal scaffold CSS — local, no remote fonts. The CSP shipped in
    // ferrum.config.json is `default-src 'self'`, so this is the only
    // stylesheet the page is allowed to load.
    let style_css = r#"/* baseline styles */
:root {
    color-scheme: light dark;
    --fg: #111;
    --muted: #666;
    --bg: #fafafa;
    --accent: #1f6feb;
    --titlebar-bg: #ececec;
    --titlebar-fg: #333;
}
@media (prefers-color-scheme: dark) {
    :root {
        --fg: #f5f5f5;
        --muted: #aaa;
        --bg: #111;
        --accent: #58a6ff;
        --titlebar-bg: #1c1c1c;
        --titlebar-fg: #ddd;
    }
}
* { box-sizing: border-box; }
html, body { margin: 0; padding: 0; height: 100%; }
body {
    font-family: system-ui, -apple-system, sans-serif;
    background: var(--bg);
    color: var(--fg);
}
#titlebar {
    position: fixed;
    top: 0; left: 0; right: 0;
    height: 32px;
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 0 12px;
    background: var(--titlebar-bg);
    color: var(--titlebar-fg);
    -webkit-user-select: none;
    user-select: none;
}
.title { font-weight: 600; font-size: 0.9rem; }
.titlebar-buttons { display: flex; gap: 8px; }
.titlebar-buttons button {
    width: 14px; height: 14px; padding: 0;
    border: none; border-radius: 50%;
    cursor: pointer; outline: none;
}
#tb-min { background: #ffbd44; }
#tb-max { background: #00ca56; }
#tb-close { background: #ff605c; }
main {
    max-width: 32rem;
    margin: 64px auto 0;
    padding: 1rem;
}
h1 { margin: 0 0 0.5rem 0; }
p { color: var(--muted); margin: 0 0 1.5rem 0; }
form {
    display: flex; gap: 0.5rem; align-items: center;
    margin-bottom: 1rem;
}
label { font-weight: 600; }
input[type="text"] {
    flex: 1; padding: 0.4rem 0.6rem;
    border: 1px solid var(--muted); border-radius: 4px;
    background: var(--bg); color: var(--fg);
}
button[type="submit"] {
    padding: 0.4rem 0.8rem;
    border: 0; border-radius: 4px;
    background: var(--accent); color: #fff;
    cursor: pointer;
}
pre {
    padding: 0.75rem 1rem;
    background: rgba(127,127,127,0.1);
    border-radius: 4px;
    white-space: pre-wrap;
}
"#;

    // Minimal IPC bridge. Uses `window.ferrum.invoke` (the shim
    // contract — see `packages/api/shim.js`). Titlebar buttons also
    // call window-control IPC if those permissions are configured.
    let app_js = r#"// IPC entry points. The framework injects `window.ferrum.invoke`
// before this script runs. CSP shipped by the scaffold forbids inline
// event handlers; all listeners are wired in this file.
const form = document.getElementById('greet-form');
const input = document.getElementById('name-input');
const out = document.getElementById('response');

form.addEventListener('submit', async (e) => {
    e.preventDefault();
    const name = input.value.trim();
    if (!name) return;
    out.textContent = 'Calling backend…';
    try {
        const res = await window.ferrum.invoke('greet', { name });
        out.textContent = JSON.stringify(res, null, 2);
    } catch (err) {
        out.textContent = 'IPC error: ' + (err.message || JSON.stringify(err));
    }
});

const tb = document.getElementById('titlebar');
tb.addEventListener('mousedown', (e) => {
    if (e.target.tagName !== 'BUTTON' && window.ferrum) {
        window.ferrum.invoke('window:drag');
    }
});
document.getElementById('tb-min').addEventListener('click', () => {
    window.ferrum && window.ferrum.invoke('window:minimize');
});
document.getElementById('tb-max').addEventListener('click', () => {
    window.ferrum && window.ferrum.invoke('window:maximize');
});
document.getElementById('tb-close').addEventListener('click', () => {
    window.ferrum && window.ferrum.invoke('window:close');
});

window.addEventListener('ferrum-event', (e) => {
    const { event, data } = e.detail;
    console.log('ferrum-event:', event, data);
});
"#;

    // Ignore standard build artifacts and lockfiles in version control
    let gitignore = r#"/target
/Cargo.lock
"#;

    // Persist all scaffolded templates to the filesystem
    fs::write(path.join("Cargo.toml"), cargo_toml)?;
    fs::write(path.join("ferrum.config.json"), config_json)?;
    fs::write(path.join("src/main.rs"), main_rs)?;
    fs::write(path.join("ui/index.html"), index_html)?;
    fs::write(path.join("ui/style.css"), style_css)?;
    fs::write(path.join("ui/app.js"), app_js)?;
    fs::write(path.join(".gitignore"), gitignore)?;
    fs::write(path.join("README.md"), readme_md)?;

    println!("✅ Scaffolding complete!");
    Ok(())
}

fn build_project(release: bool, with_plugins: bool) -> Result<(), Box<dyn std::error::Error>> {
    let cargo_toml = Path::new("Cargo.toml");
    if !cargo_toml.exists() {
        eprintln!("Error: Cargo.toml not found in the current directory.");
        exit(1);
    }

    if let Ok(config_str) = fs::read_to_string("ferrum.config.json") {
        let mut v = serde_json::from_str::<serde_json::Value>(&config_str)?;
        let discovered = npm_plugins::discover(Path::new("node_modules"))?;
        let added = npm_plugins::merge_into_config(&mut v, &discovered)?;
        for plugin in &discovered {
            println!(
                "   Discovered npm plugin '{}' at {}",
                plugin.id,
                plugin.path.display()
            );
        }
        if added > 0 {
            fs::write("ferrum.config.json", serde_json::to_string_pretty(&v)?)?;
            println!(
                "   Added {} npm plugin instance(s) to ferrum.config.json",
                added
            );
        }

        if with_plugins {
            println!("⚙️ Building source WASM plugins...");
            {
                if let Some(plugins) = v
                    .get("plugins")
                    .and_then(|p| p.get("instances"))
                    .and_then(|i| i.as_array())
                {
                    for plugin in plugins {
                        if let Some(id) = plugin.get("id").and_then(|id| id.as_str()) {
                            println!("   Compiling plugin '{}' to wasm32-wasip1...", id);
                            let plugin_dir = Path::new("plugins").join(id);
                            if plugin_dir.exists() {
                                let mut cmd = Command::new("cargo");
                                cmd.arg("build")
                                    .arg("--target")
                                    .arg("wasm32-wasip1")
                                    .arg("--release")
                                    .current_dir(&plugin_dir);
                                let status = cmd.spawn()?.wait()?;
                                if !status.success() {
                                    eprintln!("Error: Plugin build failed for {}", id);
                                    exit(status.code().unwrap_or(1));
                                }
                            } else {
                                println!(
                                    "   Warning: Plugin directory {:?} not found, skipping build.",
                                    plugin_dir
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    let mode = if release { "production" } else { "development" };
    println!("⚙️ Starting Ferrumite app in {} mode...", mode);

    let mut cmd = Command::new("cargo");
    if release {
        cmd.arg("build").arg("--release");
    } else {
        cmd.arg("run");
    }

    let mut child = cmd.spawn()?;
    let status = child.wait()?;

    if !status.success() {
        eprintln!(
            "Error: Cargo command failed with exit code {:?}",
            status.code()
        );
        exit(status.code().unwrap_or(1));
    }

    println!("✅ Completed!");
    Ok(())
}

fn parse_target_arg(args: &[String]) -> Option<String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--target" || arg == "-t" {
            if let Some(val) = iter.next() {
                return Some(val.clone());
            }
        } else if arg.starts_with("--target=") {
            return Some(arg.trim_start_matches("--target=").to_string());
        }
    }
    None
}

fn copy_dir_all(src: impl AsRef<Path>, dst: impl AsRef<Path>) -> std::io::Result<()> {
    fs::create_dir_all(&dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        if ty.is_dir() {
            copy_dir_all(entry.path(), dst.as_ref().join(entry.file_name()))?;
        } else {
            fs::copy(entry.path(), dst.as_ref().join(entry.file_name()))?;
        }
    }
    Ok(())
}

fn bundle_project(
    target_opt: Option<&str>,
    macos_opts: Option<&bundle_macos::MacosBundleOptions>,
    win_opts: Option<&bundle_windows::WindowsBundleOptions>,
    linux_opts: Option<&bundle_linux::LinuxBundleOptions>,
) -> Result<(), Box<dyn std::error::Error>> {
    let cargo_toml = Path::new("Cargo.toml");
    if !cargo_toml.exists() {
        eprintln!("Error: Cargo.toml not found in the current directory.");
        exit(1);
    }

    println!("📦 Starting Ferrumite bundle process...");

    // Extract application metadata needed for packaging the bundle
    let mut app_name = "FerrumiteApp".to_string();
    let mut app_version = "0.1.0".to_string();
    let mut raw_config: Option<serde_json::Value> = None;

    if let Ok(config_str) = fs::read_to_string("ferrum.config.json") {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&config_str) {
            if let Some(n) = v
                .get("app")
                .and_then(|a| a.get("name"))
                .and_then(|s| s.as_str())
            {
                app_name = n.to_string();
            }
            if let Some(ver) = v
                .get("app")
                .and_then(|a| a.get("version"))
                .and_then(|s| s.as_str())
            {
                app_version = ver.to_string();
            }
            raw_config = Some(v);
        }
    } else if let Ok(cargo_str) = fs::read_to_string("Cargo.toml") {
        for line in cargo_str.lines() {
            if line.trim().starts_with("name =") {
                let parts: Vec<&str> = line.split('=').collect();
                if parts.len() == 2 {
                    app_name = parts[1].trim().trim_matches('"').to_string();
                }
            }
        }
    }

    // Merge macOS-bundling options out of `ferrum.config.json` so
    // projects can commit their sandbox mode + capability toggles
    // once instead of repeating them on every CLI invocation. CLI
    // flags always win.
    let mut effective_macos_opts: bundle_macos::MacosBundleOptions =
        macos_opts.cloned().unwrap_or_default();
    let mut effective_app_store_caps = bundle_macos::AppStoreCapabilities::default();
    if let Some(cfg) = raw_config.as_ref() {
        bundle_macos::merge_sandbox_mode_from_config(&mut effective_macos_opts.sandbox, cfg)?;
        bundle_macos::merge_app_store_capabilities_from_config(&mut effective_app_store_caps, cfg);
    }

    // Merge Windows-bundling options out of `ferrum.config.json` so
    // projects can commit their publisher identity and cert
    // thumbprint once instead of repeating them on every CLI
    // invocation.
    let mut effective_win_opts: bundle_windows::WindowsBundleOptions =
        win_opts.cloned().unwrap_or_default();
    if let Some(cfg) = raw_config.as_ref() {
        bundle_windows::merge_from_config(&mut effective_win_opts, cfg);
    }

    // Same idea for Linux: pull snap-grade / snap-confinement /
    // flatpak-runtime / flatpak-sdk out of `ferrum.config.json` so
    // projects can commit their target Linux defaults once.
    let mut effective_linux_opts: bundle_linux::LinuxBundleOptions =
        linux_opts.cloned().unwrap_or_default();
    if let Some(cfg) = raw_config.as_ref() {
        bundle_linux::merge_from_config(&mut effective_linux_opts, cfg);
    }
    let deep_links = deep_links::from_config(raw_config.as_ref(), &app_name)?;

    println!("   App Name: {}", app_name);
    println!("   App Version: {}", app_version);

    // Compile the main application binary optimized for distribution
    println!("⚙️ Building release binary...");
    let mut cmd = Command::new("cargo");
    cmd.arg("build").arg("--release");
    let status = cmd.spawn()?.wait()?;
    if !status.success() {
        eprintln!("Error: Release build failed.");
        exit(status.code().unwrap_or(1));
    }

    // Also compile the helper binary if this project utilizes a multiprocess architecture
    let mut helper_cmd = Command::new("cargo");
    helper_cmd
        .arg("build")
        .arg("--release")
        .arg("-p")
        .arg("ferrum-helper");
    let _ = helper_cmd.spawn().and_then(|mut c| c.wait());

    // Create a staging directory to assemble all files before final packaging
    let bundle_dir = Path::new("target/release/bundle");
    let stage_dir = bundle_dir.join(&app_name);
    if stage_dir.exists() {
        let _ = fs::remove_dir_all(&stage_dir);
    }
    fs::create_dir_all(stage_dir.join("bin"))?;

    // Move the compiled application binary into the staging bin folder
    let exe_name = if cfg!(windows) {
        format!("{}.exe", app_name)
    } else {
        app_name.clone()
    };
    let built_exe = Path::new("target/release").join(&exe_name);
    if built_exe.exists() {
        fs::copy(&built_exe, stage_dir.join("bin").join(&exe_name))?;
        println!("   Copied binary: bin/{}", exe_name);
    } else {
        eprintln!(
            "Warning: Compiled binary '{}' not found at {:?}",
            exe_name, built_exe
        );
    }

    // Move the compiled helper binary into the staging bin folder if it exists
    let helper_name = if cfg!(windows) {
        "ferrum-helper.exe"
    } else {
        "ferrum-helper"
    };
    let built_helper = Path::new("target/release").join(helper_name);
    if built_helper.exists() {
        fs::copy(&built_helper, stage_dir.join("bin").join(helper_name))?;
        println!("   Copied helper: bin/{}", helper_name);
    }

    // Include the frontend web assets in the staging directory
    if Path::new("ui").exists() {
        copy_dir_all("ui", stage_dir.join("ui"))?;
        println!("   Copied UI assets to stage/ui");
    }

    // Bundle the core configuration file required at runtime
    if Path::new("ferrum.config.json").exists() {
        fs::copy("ferrum.config.json", stage_dir.join("ferrum.config.json"))?;
        println!("   Copied ferrum.config.json");
    }

    // Automatically select the appropriate packaging format based on the current OS if not specified
    let target = target_opt.unwrap_or(if cfg!(target_os = "macos") {
        "macos-dmg"
    } else if cfg!(target_os = "windows") {
        "windows-nsis"
    } else {
        "linux-appimage"
    });

    println!("🎯 Target package format: {}", target);

    // Generate a platform-agnostic tarball containing all application files
    let tarball_name = format!("{}-{}-{}.tar.gz", app_name, app_version, env::consts::OS);
    let tarball_path = bundle_dir.join(&tarball_name);

    let mut tar_cmd = Command::new("tar");
    tar_cmd
        .arg("-czf")
        .arg(&tarball_path)
        .arg("-C")
        .arg(bundle_dir)
        .arg(&app_name);
    if let Ok(mut c) = tar_cmd.spawn()
        && let Ok(s) = c.wait()
        && s.success()
    {
        println!("✅ Created release archive: {}", tarball_path.display());
    }

    // Generate OS-specific distribution packages (AppImage, DMG, NSIS)
    match target {
        "linux-appimage" | "linux" => {
            let desktop_content = bundle_linux::render_desktop_entry(
                &app_name,
                &exe_name,
                &app_name,
                &deep_links.schemes,
            );
            let desktop_path = stage_dir.join(format!("{}.desktop", app_name));
            fs::write(&desktop_path, desktop_content)?;
            println!("   Created desktop file: {}", desktop_path.display());

            let apprun_content = format!(
                "#!/bin/sh\nHERE=\"$(dirname \"$(readlink -f \"${{0}}\")\")\"\nexec \"${{HERE}}/bin/{}\" \"$@\"\n",
                exe_name
            );
            let apprun_path = stage_dir.join("AppRun");
            fs::write(&apprun_path, apprun_content)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&apprun_path, fs::Permissions::from_mode(0o755))?;
            }

            let icon_path = stage_dir.join(format!("{}.png", app_name));
            if !icon_path.exists() {
                let png_data: [u8; 67] = [
                    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0,
                    0, 1, 8, 6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 10, 73, 68, 65, 84, 120, 156,
                    99, 0, 1, 0, 0, 5, 0, 1, 13, 10, 45, 180, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66,
                    96, 130,
                ];
                fs::write(&icon_path, png_data)?;
            }

            let appimage_name = format!("{}-{}-x86_64.AppImage", app_name, app_version);
            let appimage_out = bundle_dir.join(&appimage_name);

            let mut appimage_cmd = Command::new("appimagetool");
            appimage_cmd.arg(&stage_dir).arg(&appimage_out);
            match appimage_cmd.spawn() {
                Ok(mut child) => match child.wait() {
                    Ok(status) if status.success() => {
                        println!("✅ Created AppImage: {}", appimage_out.display());
                    }
                    Ok(status) => {
                        // P-09: respect --require-tools. Silent
                        // failure produced a partial artifact in
                        // older builds; CI now hard-fails so the
                        // released bundle is always a real bundle.
                        if effective_linux_opts.require_tools {
                            eprintln!(
                                "❌ appimagetool exited with non-zero status ({status}). \
                                 Aborting because --require-tools is set."
                            );
                            exit(1);
                        }
                        println!("⚠️ appimagetool exited with non-zero status.");
                    }
                    Err(e) => {
                        if effective_linux_opts.require_tools {
                            eprintln!(
                                "❌ failed to wait on appimagetool: {e}. \
                                 Aborting because --require-tools is set."
                            );
                            exit(1);
                        }
                        println!("⚠️ failed to wait on appimagetool: {e}");
                    }
                },
                Err(e) => {
                    // P-09: hard-fail in CI / golden-path mode so a
                    // tarball-only artifact never masquerades as a
                    // full Linux bundle.
                    if effective_linux_opts.require_tools {
                        eprintln!(
                            "❌ appimagetool not available ({e}). \
                             Install it (https://github.com/AppImageCommunity/AppImageKit) \
                             or unset --require-tools to skip AppImage generation. \
                             Aborting because --require-tools is set."
                        );
                        exit(1);
                    }
                    println!(
                        "ℹ️ appimagetool not found in PATH; skipping AppImage generation (tar.gz archive available)."
                    );
                }
            }
        }
        "linux-snap" => {
            println!("📦 Building Linux Snap package...");
            // Default plug set; project may override via
            // `ferrum.config.json` -> `linux.snap.plugs`.
            let default_plugs = vec![
                "network".to_string(),
                "home".to_string(),
                "audio-playback".to_string(),
                "desktop".to_string(),
                "x11".to_string(),
            ];
            let project_dir = bundle_linux::build_snap_layout(
                &stage_dir,
                &app_name,
                &app_version,
                &effective_linux_opts,
                &default_plugs,
                &deep_links.schemes,
            )?;
            let snap_path = bundle_dir.join(format!("{}_{}.snap", app_name, app_version));
            bundle_linux::run_snapcraft(&project_dir, &snap_path, effective_linux_opts.dry_run)?;
            println!("✅ Created Linux Snap: {}", snap_path.display());
            bundle_linux::run_post_bundle(std::slice::from_ref(&snap_path), &effective_linux_opts)?;
        }
        "linux-flatpak" => {
            println!("📦 Building Linux Flatpak package...");
            let default_finish_args = vec![
                "--socket=x11".to_string(),
                "--socket=wayland".to_string(),
                "--socket=pulseaudio".to_string(),
                "--share=ipc".to_string(),
                "--share=network".to_string(),
                "--filesystem=home".to_string(),
                "--filesystem=xdg-download".to_string(),
                "--allow=multiarch".to_string(),
            ];
            let (_flatpak_dir, manifest_path) = bundle_linux::build_flatpak_layout(
                &stage_dir,
                &app_name,
                &app_version,
                &effective_linux_opts,
                &default_finish_args,
                &deep_links.bundle_id,
                &deep_links.schemes,
            )?;
            let repo_dir = bundle_dir.join("flatpak-repo");
            let build_dir = bundle_dir.join("flatpak-build");
            bundle_linux::run_flatpak_builder(
                &manifest_path,
                &repo_dir,
                &build_dir,
                effective_linux_opts.dry_run,
            )?;
            let app_id = format!("com.ferrumite.{}", app_name.to_lowercase());
            let flatpak_path = bundle_dir.join(format!("{}-{}.flatpak", app_name, app_version));
            bundle_linux::run_flatpak_build_bundle(
                &repo_dir,
                &flatpak_path,
                &app_id,
                effective_linux_opts.dry_run,
            )?;
            println!("✅ Created Linux Flatpak: {}", flatpak_path.display());
            bundle_linux::run_post_bundle(
                std::slice::from_ref(&flatpak_path),
                &effective_linux_opts,
            )?;
        }
        "macos-dmg" | "macos" => {
            let app_bundle_dir = bundle_dir.join(format!("{}.app", app_name));
            let contents_dir = app_bundle_dir.join("Contents");
            let macos_bin_dir = contents_dir.join("MacOS");
            let resources_dir = contents_dir.join("Resources");

            fs::create_dir_all(&macos_bin_dir)?;
            fs::create_dir_all(&resources_dir)?;

            if built_exe.exists() {
                fs::copy(&built_exe, macos_bin_dir.join(&exe_name))?;
            }
            if built_helper.exists() {
                fs::copy(&built_helper, macos_bin_dir.join(helper_name))?;
            }
            if Path::new("ui").exists() {
                copy_dir_all("ui", resources_dir.join("ui"))?;
            }

            let info_plist = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key>
    <string>{}</string>
    <key>CFBundleIdentifier</key>
    <string>com.ferrumite.{}</string>
    <key>CFBundleName</key>
    <string>{}</string>
    <key>CFBundleVersion</key>
    <string>{}</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
</dict>
</plist>
"#,
                exe_name,
                app_name.to_lowercase(),
                app_name,
                app_version
            );
            fs::write(contents_dir.join("Info.plist"), info_plist)?;
            if !deep_links.schemes.is_empty() {
                ferrum_single_instance::bundle::write_macos_info_plist(
                    &contents_dir.join("Info.plist"),
                    &deep_links.bundle_id,
                    &deep_links.schemes,
                )?;
            }
            println!("✅ Created macOS .app bundle: {}", app_bundle_dir.display());

            // DMG path declared up-front so the post-bundle signing
            // pipeline can re-sign + notarise it. Only used when the
            // user asked for a DMG.
            let dmg_path = bundle_dir.join(format!("{}-{}.dmg", app_name, app_version));

            if target == "macos-dmg" {
                println!("📦 Creating macOS DMG...");
                let mut hdiutil = Command::new("hdiutil");
                hdiutil
                    .arg("create")
                    .arg("-volname")
                    .arg(&app_name)
                    .arg("-srcfolder")
                    .arg(&app_bundle_dir)
                    .arg("-ov")
                    .arg("-format")
                    .arg("UDZO")
                    .arg(&dmg_path);

                if let Ok(mut child) = hdiutil.spawn() {
                    if let Ok(status) = child.wait() {
                        if status.success() {
                            println!("✅ Created macOS DMG: {}", dmg_path.display());
                        } else {
                            eprintln!("Error: hdiutil failed to create DMG.");
                            exit(1);
                        }
                    }
                } else {
                    println!("ℹ️ hdiutil not found in PATH; skipping DMG generation.");
                }
            }

            // P-36: apply App Store entitlements + Info.plist
            // augmentation when `--sandbox app-store` is set.
            // This runs even when no `--sign` was supplied so a
            // developer can preview the App Store bundle locally
            // before wiring up signing.
            bundle_macos::apply_sandbox_artefacts(
                &app_bundle_dir,
                &app_name,
                &app_version,
                &effective_macos_opts,
                &effective_app_store_caps,
            )?;

            // P-33: codesign + (optional) notarise. Runs after the
            // DMG exists so the same identity signs both. Hard
            // errors here abort the bundle — Gatekeeper rejects
            // unsigned DMGs. `dry_run` alone is safe on every host
            // (it just prints commands) so we don't gate on `.active()`.
            if effective_macos_opts.active() {
                bundle_macos::run_post_bundle(
                    &app_bundle_dir,
                    Some(dmg_path.as_path()),
                    &effective_macos_opts,
                )?;
            }
        }
        "windows-nsis" | "windows" => {
            let protocol_install =
                bundle_windows::render_nsis_protocol_install(&exe_name, &deep_links.schemes);
            let nsi_content = format!(
                r#"; NSIS Installer script for {app_name}
OutFile "{app_name}-{app_version}-setup.exe"
InstallDir "$PROGRAMFILES64\{app_name}"
Section "MainSection" SEC01
  SetOutPath "$INSTDIR\bin"
  File /r "bin\*.*"
  SetOutPath "$INSTDIR\ui"
  File /r "ui\*.*"
  SetOutPath "$INSTDIR"
  File "ferrum.config.json"
{protocol_install}
SectionEnd
"#,
                app_name = app_name,
                app_version = app_version,
                protocol_install = protocol_install,
            );
            let nsi_path = stage_dir.join("installer.nsi");
            fs::write(&nsi_path, nsi_content)?;
            println!("   Created NSIS script: {}", nsi_path.display());

            let mut nsis_cmd = Command::new("makensis");
            nsis_cmd.current_dir(&stage_dir).arg("installer.nsi");
            if let Ok(mut child) = nsis_cmd.spawn() {
                if let Ok(status) = child.wait() {
                    if status.success() {
                        println!("✅ Created Windows NSIS installer setup.");
                        let exe_path =
                            stage_dir.join(format!("{}-{}-setup.exe", app_name, app_version));
                        if exe_path.exists() {
                            let dest_path =
                                bundle_dir.join(format!("{}-{}-setup.exe", app_name, app_version));
                            let _ = fs::copy(&exe_path, &dest_path);
                        }
                    } else {
                        eprintln!("Error: makensis failed.");
                        exit(1);
                    }
                }
            } else {
                eprintln!("Error: makensis not found in PATH. Cannot create Windows installer.");
                exit(1);
            }
        }
        "windows-msix" => {
            println!("📦 Building Windows MSIX package...");
            let publisher_display_name = effective_win_opts
                .publisher_display_name
                .clone()
                .unwrap_or_else(|| app_name.clone());
            let layout = bundle_windows::build_msix_layout(
                &stage_dir,
                &app_name,
                &app_version,
                &effective_win_opts,
                &publisher_display_name,
                &deep_links.schemes,
            )?;
            let msix_path = bundle_dir.join(format!("{}-{}.msix", app_name, app_version));
            bundle_windows::run_makeappx(&layout, &msix_path, effective_win_opts.dry_run)?;
            println!("✅ Created Windows MSIX: {}", msix_path.display());
            bundle_windows::run_post_bundle(std::slice::from_ref(&msix_path), &effective_win_opts)?;
        }
        "windows-msi" => {
            println!("📦 Building Windows MSI package (WiX)...");
            let exe_name = format!("{}.exe", app_name);
            let wix_dir = bundle_windows::build_wix_source(
                &stage_dir,
                &app_name,
                &app_version,
                &exe_name,
                &deep_links.schemes,
            )?;
            let wxs = wix_dir.join(format!("{}.wxs", app_name));
            let _wixobj = bundle_windows::run_candle(&wxs, &wix_dir, effective_win_opts.dry_run)?;
            let msi_path = bundle_dir.join(format!("{}-{}.msi", app_name, app_version));
            bundle_windows::run_light(&_wixobj, &msi_path, effective_win_opts.dry_run)?;
            println!("✅ Created Windows MSI: {}", msi_path.display());
            bundle_windows::run_post_bundle(std::slice::from_ref(&msi_path), &effective_win_opts)?;
        }
        _ => {
            println!(
                "   Target bundle format '{}' staged in {}",
                target,
                stage_dir.display()
            );
        }
    }

    println!(
        "🎉 Bundling complete! Output directory: {}",
        bundle_dir.display()
    );
    Ok(())
}
