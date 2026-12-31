# Dynamic Frontend Asynchronous Event API

Ferrumite features a high-performance, decoupled event bus that routes events bidirectionally between the Rust backend and guest WebViews, as well as enabling cross-window WebView event broadcasts.

This API is exposed directly under the `window.ferrum` global namespace inside all active windows.

---

## 1. API Methods

### `window.ferrum.listen(event, callback)`
Subscribes to global asynchronous events emitted by the Rust backend or other active WebViews.

*   **Parameters**:
    *   `event` (string): Unique identifier of the event to listen for.
    *   `callback` (function): Handler called with the JSON deserialized payload value as its argument.
*   **Returns**: An unlisten destructor function. Calling this function instantly tear down the listener, avoiding resource leaks.

**Example**:
```javascript
// Listen to a configuration theme sync event
const unlisten = window.ferrum.listen('theme-sync', (payload) => {
  console.log('Received new theme:', payload.theme);
  document.body.className = payload.theme; // e.g. 'dark'
});

// Later, when tearing down your frontend component:
unlisten();
```

---

### `window.ferrum.listen_binary(event, callback)`
Subscribes to binary events (`ArrayBuffer`) emitted from Rust via `emit_binary_event`, avoiding JSON encoding on the Rust IPC wire (note: the App helper currently hex-encodes bytes into `evaluate_javascript` to build the `ArrayBuffer`, so this is not true zero-copy into JS; see `docs/binary_events.md`).

*   **Parameters**:
    *   `event` (string): Unique identifier of the binary event to listen for.
    *   `callback` (function): Handler called with the raw `ArrayBuffer` payload.
*   **Returns**: An unlisten destructor function.

**Example**:
```javascript
const unlistenBin = window.ferrum.listen_binary('vertex-stream', (arrayBuffer) => {
  const floatArray = new Float32Array(arrayBuffer);
  console.log('Received raw vertex data buffer length:', floatArray.length);
});
```

---

### `window.ferrum.emit(event, payload)`
Asynchronously dispatches an event broadcast across all other active windows and to any registered Rust-side listeners.

*   **Parameters**:
    *   `event` (string): Unique identifier of the event to dispatch.
    *   `payload` (any): The serializable JSON value to broadcast.
*   **Returns**: A `Promise<void>` that resolves when the event is successfully dispatched.

**Example**:
```javascript
// Broadcast a settings change from the settings panel window to the main dashboard
window.ferrum.emit('settings-changed', {
  notifications: true,
  refreshInterval: 60000
}).then(() => {
  console.log('Event successfully broadcasted!');
}).catch((err) => {
  console.error('Failed to emit event (possibly due to missing capabilities):', err);
});
```

---

## 2. Capabilities & Permissions

Because Ferrumite employs a strict **capability-based security model**, a frontend context is only authorized to broadcast events if the `"event:emit"` permission rule is explicitly configured inside the application's capability matrix.

### Config Matrix (`ferrum.config.json`):
```json
{
  "permissions": {
    "rules": [
      {
        "identifier": "event:emit"
      }
    ]
  }
}
```

If `"event:emit"` is absent from the active permissions configuration, any invocation of `window.ferrum.emit` will reject with a permission error, preventing arbitrary cross-process event contamination.
