# Binary Event Emission in Ferrumite

Ferrumite supports emitting raw byte payloads from the Rust backend to frontend WebViews as JavaScript `ArrayBuffer` instances without JSON-encoding the payload over the Rust IPC wire.

> **Implementation note:** This path avoids JSON serialization between Main and the App helper, but it is **not** true zero-copy into JavaScript memory. Because Servo 0.3 does not yet expose a native host↔DOM binary `MessagePort`, the App helper hex-encodes the received bytes into an `evaluate_javascript` snippet that constructs an `ArrayBuffer` in the WebView. Keep binary events small/bounded; for Rust-to-Rust inter-process shared memory buffers, see `ferrum-shm` / `ferrum-shm-bridge`.

---

## How It Works

1.  **Binary IPC Frame**: The Rust Main process calls `.emit_binary_event(event_name, byte_vector)` on `FerrumIpcRouter`, framing `[u32 BE name_len][name bytes][raw bytes]` inside a `MessageType::EmitEvent` packet over `ipc-channel` (avoiding JSON encoding across processes).
2.  **App Helper WebView Injection**: The App helper (`ferrum-helper --type=app`) receives the packet, hex-encodes the byte slice, and evaluates a small JS snippet that decodes the hex into a `Uint8Array` and dispatches `'ferrum-binary-event'` with its underlying `ArrayBuffer`.
3.  **Event Subscription**: Frontend code listens via `window.ferrum.listen_binary(event, cb)` or `window.addEventListener("ferrum-binary-event", ...)`.

---

## Rust API Usage

From the core orchestrator or background tasks, use `emit_binary_event` on `FerrumIpcRouter`:

```rust
use std::sync::Arc;
use ferrum_core::ipc::FerrumIpcRouter;

async fn broadcast_color_vectors(router: Arc<FerrumIpcRouter>) {
    let colors = vec![
        vec![67, 97, 238],
        vec![247, 37, 133],
        vec![114, 9, 183],
    ];
    let mut index = 0;
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        let color = &colors[index % colors.len()];

        let _ = router.emit_binary_event(
            "color_pulse".to_string(),
            color.clone()
        ).await;

        index += 1;
    }
}
```

---

## JavaScript API Usage

Register a listener for `'ferrum-binary-event'` (or use `window.ferrum.listen_binary`):
*   `event` (String): The custom event name.
*   `data` (ArrayBuffer): The decoded byte buffer.

```javascript
window.addEventListener("ferrum-binary-event", (e) => {
    const { event, data } = e.detail;

    if (event === "color_pulse") {
        const view = new Uint8Array(data);
        const r = view[0];
        const g = view[1];
        const b = view[2];

        console.log(`Received theme color pulse: RGB(${r}, ${g}, ${b})`);
        document.body.style.backgroundColor = `rgb(${r}, ${g}, ${b})`;
    }
});
```

---

## Practical Tips

*   **Keep payloads compact**: Because delivery into Servo currently hex-encodes bytes into `evaluate_javascript`, avoid streaming multi-megabyte frames through `emit_binary_event`.
*   **Use typed views in JS**: Wrap the delivered `ArrayBuffer` in `Uint8Array` / `Float32Array` directly rather than copying elements into plain JS arrays.
