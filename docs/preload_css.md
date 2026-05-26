# Preloading Custom CSS Stylesheets

This guide explains how to preload and bundle external CSS files natively inside the **Ferrumite** framework. This lets you enforce styles, define global layouts, or inject styling resets directly from your Rust codebase, keeping your user-facing HTML files clean and completely decoupled.

---

## The Preloading API

The `AppBuilder` provides a public `.preload_css(...)` method that registers a custom CSS string to be natively injected into the browser viewport before any page elements are rendered.

### How to use it:

```rust
    let app = App::builder()
        .with_window(window)
        .html_path("ui/index.html")
        // Preload any custom CSS stylesheet rules!
        .preload_css("body { background-color: #121212 !important; }")
        .preload_css(".card { border: 2px solid #4361ee !important; }")
        .build()
        .await?;
```

---

## Where to Place and How to Load Your CSS Files

Instead of writing hardcoded CSS strings directly in Rust, you should place your styles in standalone `.css` files. You have two options for loading them into the builder:

### Option A: Compile-Time Embedding (Highly Recommended)
You can use Rust's standard `include_str!` macro. It automatically reads the CSS file and bundles its contents straight into your final application executable binary at build-time. 

1. **Place your CSS file** anywhere in your project (e.g., `ui/custom-preload.css`).
2. **Read it using `include_str!`** in `main.rs`:

```rust
use ferrum_api::app::App;
use ferrum_api::window::WindowBuilder;

#[tokio::main]
async fn main() -> ferrum_api::error::Result<()> {
    let window = WindowBuilder::new()
        .title("My App")
        .inner_size(1024.0, 768.0);

    // 1. Embed your CSS file at compile time!
    let my_custom_css = include_str!("../ui/custom-preload.css");

    let app = App::builder()
        .with_window(window)
        .html_path("ui/index.html")
        // 2. Preload it natively into the engine!
        .preload_css(my_custom_css) 
        .build()
        .await?;

    app.run()
}
```

* **Pros:** Extremely fast, requires only 1 line of Rust, zero runtime file-loading overhead, and you don't need to distribute extra CSS files alongside your executable.

---

### Option B: Dynamic Runtime Loading
If you want to modify the CSS file on disk *without* having to recompile your Rust application, you can read the file at runtime using standard Rust file tools (`std::fs`):

1. **Place your CSS file** inside your application distribution folder (e.g., `ui/custom-preload.css`).
2. **Read it using `fs::read_to_string`** in `main.rs`:

```rust
use ferrum_api::app::App;
use ferrum_api::window::WindowBuilder;
use std::fs;

#[tokio::main]
async fn main() -> ferrum_api::error::Result<()> {
    let window = WindowBuilder::new()
        .title("My App")
        .inner_size(1024.0, 768.0);

    // 1. Read the CSS file dynamically from disk at runtime
    let my_custom_css = fs::read_to_string("ui/custom-preload.css")
        .unwrap_or_else(|_| "/* Fallback if file not found */".to_string());

    let app = App::builder()
        .with_window(window)
        .html_path("ui/index.html")
        // 2. Preload it natively into the engine
        .preload_css(my_custom_css)
        .build()
        .await?;

    app.run()
}
```

* **Pros:** You can tweak styles dynamically in production without recompiling the executable.
