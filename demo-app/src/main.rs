use std::path::PathBuf;

use ferrum_api::app::App;
use ferrum_api::window::WindowBuilder;
use ferrum_core::command;

/// Macros generate strongly-typed wrappers to ensure IPC payloads are strictly validated before hitting application logic.
#[command]
fn greet(name: String) -> Result<String, String> {
    Ok(format!(
        "Hello, {name}! Welcome to your new Ferrumite application."
    ))
}

/// Optional arguments map missing IPC fields to None, averting panics from malformed frontend calls.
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
