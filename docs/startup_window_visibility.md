# Startup Window Lazy-Spawning & Conditional Instantiation

A key architectural priority of the Ferrumite framework is resource minimization. To prevent heavy initialization overhead on application bootstrap, Ferrumite implements a **Lazy-Spawning / Conditional Instantiation** model for all windows configured within the `"windows"` array in `ferrum.config.json`.

---

## The Visibility Rule

When your application bootstraps, the framework scans the `"windows"` configuration array:
*   **`"visible": true`**: The native OS window and its associated Servo WebView, layout thread, and JS engine are immediately instantiated and presented on startup.
*   **`"visible": false`**: The window is **not** created at startup. No OS window handle is requested, and zero Servo rendering contexts or webview threads are spawned. 

This saves significant RAM, GPU memory, and CPU overhead during bootstrap.

---

## Configuration Example (`ferrum.config.json`)

```json
{
  "windows": [
    {
      "label": "main",
      "title": "My Application",
      "visible": true,
      "width": 1024,
      "height": 768,
      "html_path": "ui/index.html"
    },
    {
      "label": "settings",
      "title": "Settings Pane",
      "visible": false,
      "width": 600,
      "height": 450,
      "html_path": "ui/settings.html"
    }
  ]
}
```

In the configuration above:
1.  The `"main"` window is instantiated and shown immediately on startup.
2.  The `"settings"` window is **completely skipped** during boot, consuming zero resources.

---

## Spawning skipped windows at runtime

When you are ready to display a skipped window, call the dynamic window creation API from your frontend JavaScript:

```javascript
// Triggers native, thread-safe creation of the settings window at runtime!
window.ferrum.invoke('window:create', {
    label: 'settings',
    title: 'Settings Pane',
    width: 600,
    height: 450,
    html_path: 'ui/settings.html'
});
```

The enforcer verifies permissions for `"window:create"`, and the framework dynamically boots the `winit` window and Servo renderer only when needed.
