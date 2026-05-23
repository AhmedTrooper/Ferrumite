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
        // NOTE: We no longer register "get_system_info" here. 
        // The framework will automatically delegate it to the PluginHost process.
        .build().await?;

    println!("[Ecosystem Setup] Running application loop...");
    app.run()
}
