use ferrum_api::app::App;
use ferrum_api::window::WindowBuilder;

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
        .invoke_handler("greet", |args| {
            println!("[Rust Command] greet invoked with: {:?}", args);
            let name = args.get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("World");
            serde_json::json!({
                "message": format!("Hello, {}! Welcome to your new Ferrumite application.", name)
            })
        })
        .build()
        .await?;

    println!("[demo-app] Application event loop active.");
    app.run()
}
