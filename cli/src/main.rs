use std::env;
use std::fs;
use std::path::Path;
use std::process::{Command, exit};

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
            build_project(true)?;
        }
        "dev" => {
            build_project(false)?;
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
    println!("  new <name>    Create a new Ferrumite project");
    println!("  build         Compile the current project for production");
    println!("  dev           Run the current project in development mode");
    println!("\nOptions:");
    println!("  -h, --help    Show help information");
    println!("  -v, --version Show version information");
}

fn scaffold_project(name: &str) -> Result<(), Box<dyn std::error::Error>> {
    let path = Path::new(name);
    if path.exists() {
        eprintln!("Error: Directory '{}' already exists.", name);
        exit(1);
    }

    println!("🚀 Initializing new Ferrumite project: {}", name);

    // Create directories
    fs::create_dir_all(path.join("src"))?;
    fs::create_dir_all(path.join("ui"))?;

    // Determine path of ferrum-api dynamically for local monorepo builds
    let local_api_path = "/home/ahmedtrooper/ProgrammingFiles/Proffes/Ferrumite/crates/ferrum-api";
    let api_dep = if Path::new(local_api_path).exists() {
        format!("path = \"{}\"", local_api_path)
    } else {
        "version = \"0.1.0\"".to_string()
    };

    // Cargo.toml template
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

    // ferrum.config.json template
    let config_json = format!(
        r#"{{
  "app": {{
    "name": "{name}",
    "version": "0.1.0"
  }},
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
        "identifier": "fs:read",
        "allow": ["$APP_DATA/*"]
      }},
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
        "identifier": "window:show"
      }},
      {{
        "identifier": "window:hide"
      }},
      {{
        "identifier": "window:focus"
      }},
      {{
        "identifier": "window:is_visible"
      }},
      {{
        "identifier": "window:close"
      }}
    ]
  }}
}}
"#
    );

    // src/main.rs template
    let main_rs = format!(
        r#"use ferrum_api::app::App;
use ferrum_api::window::WindowBuilder;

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
        .invoke_handler("greet", |args| {{
            println!("[Rust Command] greet invoked with: {{:?}}", args);
            let name = args.get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("World");
            serde_json::json!({{
                "message": format!("Hello, {{}}! Welcome to your new Ferrumite application.", name)
            }})
        }})
        .build()
        .await?;

    println!("[{name}] Application event loop active.");
    app.run()
}}
"#
    );

    // ui/index.html template (Premium high-end glassmorphic template)
    let index_html = r#"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="UTF-8">
    <meta name="viewport" content="width=device-width, initial-scale=1.0">
    <title>Welcome to Ferrumite</title>
    <link href="https://fonts.googleapis.com/css2?family=Outfit:wght@300;400;600;800&display=swap" rel="stylesheet">
    <style>
        :root {
            --primary: hsl(225, 85%, 62%);
            --primary-glow: hsla(225, 85%, 62%, 0.35);
            --accent: hsl(195, 90%, 65%);
            --accent-glow: hsla(195, 90%, 65%, 0.3);
            --bg-dark: hsl(230, 25%, 6%);
            --card-bg: hsla(230, 20%, 10%, 0.7);
            --border: hsla(255, 255%, 255%, 0.08);
            --text-main: hsl(220, 15%, 80%);
            --text-bright: hsl(0, 0%, 100%);
        }

        body {
            margin: 0;
            padding: 0;
            background-color: var(--bg-dark);
            color: var(--text-main);
            font-family: 'Outfit', system-ui, -apple-system, sans-serif;
            min-height: 100vh;
            display: flex;
            align-items: center;
            justify-content: center;
            overflow-x: hidden;
            background-image: 
                radial-gradient(at 10% 20%, hsla(225, 80%, 40%, 0.15) 0px, transparent 50%),
                radial-gradient(at 90% 80%, hsla(280, 80%, 45%, 0.12) 0px, transparent 50%);
            padding-top: 32px;
            box-sizing: border-box;
        }

        .container {
            max-width: 600px;
            width: 90%;
            perspective: 1000px;
        }

        .card {
            background: var(--card-bg);
            backdrop-filter: blur(20px);
            border: 1px solid var(--border);
            border-radius: 24px;
            padding: 48px;
            box-shadow: 
                0 30px 60px rgba(0, 0, 0, 0.4),
                0 0 100px rgba(67, 97, 238, 0.05);
            text-align: center;
            transform: translateY(0);
            transition: all 0.5s cubic-bezier(0.165, 0.84, 0.44, 1);
            animation: slideIn 0.8s cubic-bezier(0.16, 1, 0.3, 1) forwards;
        }

        @keyframes slideIn {
            from {
                opacity: 0;
                transform: translateY(40px) scale(0.95);
            }
            to {
                opacity: 1;
                transform: translateY(0) scale(1);
            }
        }

        .logo-container {
            margin-bottom: 24px;
            display: inline-flex;
            justify-content: center;
            align-items: center;
        }

        .logo-icon {
            font-size: 3rem;
            filter: drop-shadow(0 0 15px var(--primary-glow));
            animation: float 4s ease-in-out infinite;
        }

        @keyframes float {
            0%, 100% { transform: translateY(0); }
            50% { transform: translateY(-10px); }
        }

        h1 {
            font-size: 2.5rem;
            font-weight: 800;
            margin: 0 0 12px 0;
            color: var(--text-bright);
            letter-spacing: -0.5px;
            background: linear-gradient(135deg, var(--text-bright) 30%, var(--accent));
            -webkit-background-clip: text;
            -webkit-text-fill-color: transparent;
        }

        p.subtitle {
            font-size: 1.1rem;
            color: var(--text-main);
            margin: 0 0 32px 0;
            line-height: 1.6;
        }

        .interactive-section {
            background: rgba(255, 255, 255, 0.02);
            border: 1px solid var(--border);
            border-radius: 16px;
            padding: 24px;
            margin-bottom: 24px;
        }

        .input-group {
            display: flex;
            gap: 12px;
            margin-bottom: 16px;
        }

        input[type="text"] {
            flex: 1;
            background: rgba(0, 0, 0, 0.3);
            border: 1px solid var(--border);
            border-radius: 12px;
            padding: 14px 20px;
            color: var(--text-bright);
            font-size: 1rem;
            font-family: inherit;
            transition: all 0.3s ease;
        }

        input[type="text"]:focus {
            outline: none;
            border-color: var(--primary);
            box-shadow: 0 0 15px var(--primary-glow);
        }

        button {
            background: linear-gradient(135deg, var(--primary), hsl(225, 75%, 52%));
            border: none;
            border-radius: 12px;
            padding: 14px 24px;
            color: var(--text-bright);
            font-size: 1rem;
            font-weight: 600;
            font-family: inherit;
            cursor: pointer;
            box-shadow: 0 4px 15px var(--primary-glow);
            transition: all 0.3s cubic-bezier(0.175, 0.885, 0.32, 1.275);
        }

        button:hover {
            transform: translateY(-2px);
            box-shadow: 0 8px 25px var(--primary-glow);
        }

        button:active {
            transform: translateY(0);
        }

        .response-box {
            min-height: 24px;
            font-size: 0.95rem;
            color: var(--accent);
            font-weight: 600;
            opacity: 0;
            transition: opacity 0.3s ease;
        }

        .response-box.show {
            opacity: 1;
        }

        .framework-status {
            display: flex;
            justify-content: center;
            gap: 20px;
            font-size: 0.85rem;
            opacity: 0.6;
        }

        .status-item {
            display: flex;
            align-items: center;
            gap: 6px;
        }

        .indicator {
            width: 8px;
            height: 8px;
            background-color: #2ec4b6;
            border-radius: 50%;
            box-shadow: 0 0 8px #2ec4b6;
            animation: pulse 1.5s infinite;
        }

        @keyframes pulse {
            0%, 100% { opacity: 0.5; }
            50% { opacity: 1; }
        }
    </style>
</head>
<body>
    <!-- Sleek Custom Glassmorphic Titlebar -->
    <div id="custom-titlebar" style="position: absolute; top: 0; left: 0; width: 100vw; height: 32px; background: rgba(15, 23, 42, 0.4); backdrop-filter: blur(10px); display: flex; justify-content: space-between; align-items: center; border-bottom: 1px solid rgba(255, 255, 255, 0.05); z-index: 9999; user-select: none;">
        <div style="font-size: 0.85rem; font-weight: 600; color: rgba(255, 255, 255, 0.65); padding-left: 16px; font-family: 'Outfit', sans-serif;">{name} App</div>
        <div style="display: flex; gap: 8px; padding-right: 16px;">
            <button id="tb-min" style="width: 14px; height: 14px; border-radius: 50%; border: none; background: #ffbd44; cursor: pointer; padding: 0; outline: none;" title="Minimize"></button>
            <button id="tb-max" style="width: 14px; height: 14px; border-radius: 50%; border: none; background: #00ca56; cursor: pointer; padding: 0; outline: none;" title="Maximize"></button>
            <button id="tb-close" style="width: 14px; height: 14px; border-radius: 50%; border: none; background: #ff605c; cursor: pointer; padding: 0; outline: none;" title="Close"></button>
        </div>
    </div>

    <div class="container">
        <div class="card">
            <div class="logo-container">
                <span class="logo-icon">🚀</span>
            </div>
            <h1>Ferrumite Framework</h1>
            <p class="subtitle">Your Rust-native, high-performance desktop framework powered by Servo is fully configured and ready.</p>
            
            <div class="interactive-section">
                <div class="input-group">
                    <input type="text" id="name-input" placeholder="Enter your name..." value="Developer">
                    <button id="greet-btn">Greet Backend</button>
                </div>
                <div id="response-el" class="response-box">Click the button to test two-way IPC!</div>
            </div>

            <div class="framework-status">
                <div class="status-item">
                    <span class="indicator"></span>
                    <span>Engine: Servo Active</span>
                </div>
                <div class="status-item">
                    <span>OS: Native Window</span>
                </div>
            </div>
        </div>
    </div>

    <script>
        document.getElementById('greet-btn').addEventListener('click', async () => {
            const name = document.getElementById('name-input').value.trim();
            const responseEl = document.getElementById('response-el');
            
            if (!name) return;

            try {
                responseEl.classList.remove('show');
                // Standard Ferrumite backend invoke routing
                if (window.__ferrum_invoke) {
                    const res = await window.__ferrum_invoke('greet', { name });
                    responseEl.innerText = res.message;
                } else {
                    responseEl.innerText = "Error: window.__ferrum_invoke not found. Are we running in the desktop context?";
                }
            } catch (err) {
                console.error(err);
                responseEl.innerText = "IPC error: " + (err.message || JSON.stringify(err));
            } finally {
                responseEl.classList.add('show');
            }
        });

        // Listen for global custom events
        window.addEventListener('ferrum-event', (e) => {
            const { event, data } = e.detail;
            console.log(`Global event intercepted: ${event}`, data);
        });
        // Custom Glassmorphic Titlebar Drag and Actions IPC Hooks
        document.getElementById('custom-titlebar').addEventListener('mousedown', (e) => {
            if (e.target.tagName !== 'BUTTON' && window.ferrum) {
                window.ferrum.invoke('window:drag');
            }
        });

        document.getElementById('tb-min').addEventListener('click', () => {
            if (window.ferrum) window.ferrum.invoke('window:minimize');
        });

        document.getElementById('tb-max').addEventListener('click', () => {
            if (window.ferrum) {
                window.ferrum.invoke('window:maximize');
            }
        });

        document.getElementById('tb-close').addEventListener('click', () => {
            if (window.ferrum) window.ferrum.invoke('window:close');
        });
    </script>
</body>
</html>
"#;

    // ui/style.css template
    let style_css = r#"/* Preloaded baseline layouts & CSS transitions */
:root {
    --transition-smooth: all 0.3s cubic-bezier(0.4, 0, 0.2, 1);
}
"#;

    // .gitignore template
    let gitignore = r#"/target
/Cargo.lock
"#;

    // Write all files
    fs::write(path.join("Cargo.toml"), cargo_toml)?;
    fs::write(path.join("ferrum.config.json"), config_json)?;
    fs::write(path.join("src/main.rs"), main_rs)?;
    fs::write(path.join("ui/index.html"), index_html)?;
    fs::write(path.join("ui/style.css"), style_css)?;
    fs::write(path.join(".gitignore"), gitignore)?;

    println!("✅ Scaffolding complete!");
    Ok(())
}

fn build_project(release: bool) -> Result<(), Box<dyn std::error::Error>> {
    let cargo_toml = Path::new("Cargo.toml");
    if !cargo_toml.exists() {
        eprintln!("Error: Cargo.toml not found in the current directory.");
        exit(1);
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
