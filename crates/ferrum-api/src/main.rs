use ferrum_api::app::App;
use ferrum_api::window::WindowBuilder;
use tracing::info;

#[tokio::main]
async fn main() -> ferrum_api::error::Result<()> {
    // Configuring logging defaults to filter out chatty dependencies while keeping app-level visibility.
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                tracing_subscriber::EnvFilter::new("ferrum_api=info,ferrum_core=info,info")
            }),
        )
        .with_target(false)
        .try_init();

    info!("Bootstrapping Ferrumite Engine using Builder API");

    let window = WindowBuilder::new()
        .title("Ferrumite Awesome App")
        .inner_size(1024.0, 768.0)
        .resizable(true);

    let app = App::builder()
        .with_window(window)
        .html_path("ui/index.html")
        // Offloading UI rendering to a helper process isolates the main daemon from UI crashes.
        .app_process_mode(true)
        // Exposing a test handler to verify bidirectional IPC data serialization.
        .invoke_handler("process_array", |args| {
            tracing::info!("process_array called with: {:?}", args);
            if let Some(arr) = args.as_array() {
                let mut new_arr = Vec::new();
                for val in arr {
                    if let Some(num) = val.as_f64() {
                        new_arr.push(serde_json::json!(num * 2.0));
                    } else if let Some(s) = val.as_str() {
                        new_arr.push(serde_json::json!(format!("Rust processed: {}", s)));
                    } else {
                        new_arr.push(val.clone());
                    }
                }
                serde_json::json!(new_arr)
            } else {
                serde_json::json!([])
            }
        })
        .build()
        .await?;

    info!("Running application loop");
    app.run()
}
