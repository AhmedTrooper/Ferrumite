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
        .invoke_handler("get_system_info", |_args| {
            println!("[Main Process] Command 'get_system_info' called from JS bridge!");
            // Return some mock system info
            b"{\"os\": \"FerrumOS\", \"version\": \"0.1.0\"}".to_vec()
        })
        .build().await?;

    println!("[Ecosystem Setup] Running application loop...");
    app.run()
}
