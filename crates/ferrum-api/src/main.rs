use ferrum_api::app::App;
use ferrum_api::window::WindowBuilder;

#[tokio::main]
async fn main() -> ferrum_api::error::Result<()> {
    println!("[Ecosystem Setup] Bootstrapping Ferrumite Engine using Builder API...");

    let window = WindowBuilder::new()
        .title("Ferrumite Awesome App")
        .inner_size(1024.0, 768.0)
        .resizable(true);

    let app = App::builder()
        .with_window(window)
        .html_path("ui/index.html")
        // Production-grade path: spawn `ferrum-helper --type=app` and
        // let it own the winit EventLoop + WindowRenderingContext. Main
        // becomes a pure daemon. To use the legacy offscreen + SHM +
        // softbuffer blit pipeline instead, comment this line out.
        .app_process_mode(true)
        // Register our two-way test command
        .invoke_handler("process_array", |args| {
            println!("[Rust Command] Received array to process: {:?}", args);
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

    println!("[Ecosystem Setup] Running application loop...");
    app.run()
}
