# Zero-Copy Binary Event Emission in Ferrumite

Ferrumite features an ultra-high performance, zero-copy inter-process communication (IPC) pathway designed for piping heavy real-time data (like vertex buffers, sensor data, video frame streams, or audio arrays) directly from your Rust core to the frontend browser WebView.

Rather than serializing binary payloads through slow, high-overhead JSON encoders/decoders, Ferrumite routes raw byte vectors directly through optimized OS socket descriptors, translating them into standard JavaScript `ArrayBuffer` instances with virtually zero performance overhead.

---

## How It Works

1.  **Fast Path Delivery**: The Rust main process calls `.emit_binary_event(event_name, byte_vector)` on the IPC router.
2.  **Zero-Allocation Envelope**: A specialized `MessageHeader` is packed directly ahead of the raw binary payload, bypassing expensive heap allocations.
3.  **Hex Compression Eval Injection**: To inject the unmanaged buffer into the JS context efficiently, the engine translates the payload into compressed Hex and dynamically injects a tiny evaluation micro-routine that parses it straight into a guest `ArrayBuffer`.
4.  **Event Subscription**: The frontend listens for a global window event named `'ferrum-binary-event'`, receiving a native `ArrayBuffer` payload instantly.

---

## Rust API Usage

From the core orchestrator or thread loops, use the `emit_binary_event` helper of the `FerrumIpcRouter`:

```rust
use std::sync::Arc;
use ferrum_core::ipc::FerrumIpcRouter;

async fn broadcast_color_vectors(router: Arc<FerrumIpcRouter>) {
    let colors = vec![
        vec![67, 97, 238],   // HSL tailored primary blue
        vec![247, 37, 133],  // Hot pink
        vec![114, 9, 183],   // Deep purple
    ];
    let mut index = 0;
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        let color = &colors[index % colors.len()];
        
        // Broadcast the 3-byte color array natively!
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

In your user interface, register a global listener for the custom `'ferrum-binary-event'` event. The `detail` property contains:
*   `event` (String): The custom event name.
*   `data` (ArrayBuffer): The raw binary buffer containing the unpacked byte vector.

```javascript
window.addEventListener("ferrum-binary-event", (e) => {
    const { event, data } = e.detail;
    
    if (event === "color_pulse") {
        // Wrap the ArrayBuffer inside a TypedArray instantly (zero allocation!)
        const view = new Uint8Array(data);
        const r = view[0];
        const g = view[1];
        const b = view[2];
        
        console.log(`Received theme color pulse: RGB(${r}, ${g}, ${b})`);
        
        // Dynamically apply to your WebGL shaders, Canvas, or CSS layers
        document.body.style.backgroundColor = `rgb(${r}, ${g}, ${b})`;
    }
});
```

---

## Performance Optimizations

*   **Avoid Sub-Arrays Copies**: When accessing the binary data in JavaScript, construct a TypedArray (like `Uint8Array` or `Float32Array`) directly on top of the shared `ArrayBuffer` window.
*   **Keep Packets Contiguous**: Ensure that any structural parameters (like lengths, formats, or magic numbers) are packed directly at the start of the binary byte array in Rust to prevent the need for separate metadata JSON dispatches.
