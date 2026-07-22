use std::path::PathBuf;

use ferrum_api::app::App;
use ferrum_api::window::WindowBuilder;
use ferrum_core::command;

/// Typed command handler exercised by `window.ferrum.invoke('greet', { name })`
/// and `window.ferrum.invoke('greet_optional', {})`. The
/// `#[ferrum_core::command]` macro generates the
/// `fn(args: serde_json::Value) -> Result<Value, Value>` wrapper used
/// by `App::builder().invoke_handler` (P-07).
#[command]
fn greet(name: String) -> Result<String, String> {
    Ok(format!(
        "Hello, {name}! Welcome to your new Ferrumite application."
    ))
}

/// Demonstrates `Option<T>` arg support: missing or null becomes `None`.
#[command]
fn greet_optional(name: Option<String>) -> Result<String, String> {
    Ok(match name {
        Some(n) => format!("Hello, {n}!"),
        None => "Hello, stranger!".to_string(),
    })
}

#[tokio::main]
async fn main() -> ferrum_api::error::Result<()> {
    println!("[demo-app] Starting Ferrumite application...");

    let window = WindowBuilder::new()
        .title("demo-app")
        .inner_size(1024.0, 768.0)
        .resizable(true);

    let app = App::builder()
        .with_window(window)
        .html_path("ui/index.html")
        .invoke_handler("greet", greet)
        .invoke_handler("greet_optional", greet_optional)
        .build()
        .await?;

    println!("[demo-app] Application event loop active.");
    app.run()
}
