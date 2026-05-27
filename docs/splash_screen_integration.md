# Zero-Boilerplate Splash Screen Integration Guide

In Tauri, managing a splash screen transition requires complex window-creation handlers and coordination code in both Rust and JS. 

In Ferrumite, we believe developers shouldn't have to write single lines of boilerplate for fundamental desktop behaviors. Ferrumite provides an **automatic, zero-boilerplate splash-screen transition engine** managed entirely by the framework.

---

## 1. Quick Start

To enable a splash screen, simply define a window labeled `"splash"` alongside a window labeled `"main"` in your `ferrum.config.json` `"windows"` array:

```json
{
  "windows": [
    {
      "label": "splash",
      "title": "My Awesome App - Loading",
      "width": 400,
      "height": 300,
      "resizable": false,
      "visible": true,
      "decorations": false,
      "transparent": true,
      "html_path": "ui/splash.html"
    },
    {
      "label": "main",
      "title": "My Awesome App",
      "width": 1024,
      "height": 768,
      "resizable": true,
      "visible": true,
      "html_path": "ui/index.html"
    }
  ]
}
```

---

## 2. Under the Hood (How it Works)

When Ferrumite boots, if both `"splash"` and `"main"` windows exist in the config:

1.  **Immediate Splash Display**: The `"splash"` window spawns and presents itself to the user instantly.
2.  **Background Preloading**: The `"main"` window is spawned natively **initially hidden** in the background, regardless of its `"visible"` flag. It loads its entry HTML page, compiles CSS, and evaluates scripts.
3.  **Auto-Reveal & Splash Tear-down**: Once the first frame of the `"main"` window has been rendered (which prevents any white-flash stutter):
    - The `"main"` window automatically shows and focuses itself natively.
    - The `"splash"` window is automatically closed, tearing down its associated OS window handle and freeing up CPU and WebRender GPU memory.

---

## 3. Custom Configurations

Because the splash screen integration is completely framework-focused:
- **Zero code is required**: The framework coordinates the entire event-loop state transition automatically.
- **Custom entry points**: You can configure distinct widths, transparent backgrounds, or frameless border configurations for your splash screen natively in `ferrum.config.json`.
