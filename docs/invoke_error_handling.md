# Result-Based Invoke Error Propagation

This guide explains how to write custom Rust command handlers in **Ferrumite** that return standard Rust `Result<T, E>` types, and how to cleanly intercept success or failure states in your frontend using JavaScript Promises, `try/catch` statements, or `.catch()` handlers.

---

## Overview

In desktop frameworks, when a frontend JavaScript application invokes a backend Rust command, it receives a `Promise`. 
Ferrumite automatically translates Rust command outcomes into JavaScript Promise states:
- **Rust `Ok(T)` or flat returns** $\rightarrow$ Resolves the JavaScript Promise with the serialized value.
- **Rust `Err(E)`** $\rightarrow$ Rejects the JavaScript Promise, triggering catch blocks in frontend code.

Framework admission failures also reject immediately. They do not wait for the
30-second invoke timeout. These failures use `{ code, message }` objects:

| Code | Meaning |
|---|---|
| `IPC_ORIGIN_DENIED` | The current document origin is not in `security.allow_ipc`. |
| `WINDOW_IDENTITY_MISMATCH` | The request did not belong to its owning WebView. |
| `INVOKE_QUEUE_FULL` | The per-window/global pending-invoke limit was reached or an active callback ID was duplicated. |
| `INVOKE_SERIALIZATION_FAILED` | The validated request could not be encoded for Main. |
| `MAIN_PROCESS_UNAVAILABLE` | Delivery to Main failed because its IPC endpoint was unavailable. |

Application code should branch on `error.code`; messages are intended for logs
and user diagnostics and may become more specific over time.

The typed Bun/TypeScript API exports `FerrumInvokeErrorCode`,
`FerrumInvokeError`, and `isFerrumInvokeError` from `@ferrumite/api`:

```typescript
import {
  FerrumInvokeErrorCode,
  isFerrumInvokeError,
} from "@ferrumite/api";

try {
  await window.ferrum.process.spawn({ program: "worker" });
} catch (error: unknown) {
  if (isFerrumInvokeError(error) &&
      error.code === FerrumInvokeErrorCode.InvokeQueueFull) {
    showBusyStateAndRetryLater();
  }
}
```

```javascript
try {
  await window.ferrum.process.spawn({ program: "worker" });
} catch (error) {
  if (error?.code === "IPC_ORIGIN_DENIED") {
    showSecurityConfigurationError();
  } else if (error?.code === "INVOKE_QUEUE_FULL") {
    showBusyStateAndRetryLater();
  } else {
    reportUnexpectedInvokeFailure(error);
  }
}
```

---

## 1. Defining Rust Handlers with Results

Custom Rust commands are registered using `.invoke_handler` in the application builder. Handlers can return standard Rust `Result<T, E>` types, provided both the success type `T` and error type `E` implement `serde::Serialize` (which is standard for all transferable IPC data).

### Example Rust Command:

```rust
use serde::{Serialize, Deserialize};

#[derive(Serialize)]
struct User {
    username: String,
    role: String,
}

#[derive(Serialize)]
struct ApiError {
    code: u16,
    message: String,
}

// In main.rs:
let app = App::builder()
    .with_window(window)
    .html_path("ui/index.html")
    
    // Register a command that can succeed or fail!
    .invoke_handler("fetch_user_profile", |args| -> Result<User, ApiError> {
        let user_id = args.get("userId")
            .and_then(|v| v.as_str())
            .unwrap_or("");

        if user_id == "admin" {
            Ok(User {
                username: "Administrator".to_string(),
                role: "Superuser".to_string(),
            })
        } else {
            Err(ApiError {
                code: 404,
                message: format!("User profile for '{}' not found", user_id),
            })
        }
    })
    .build()
    .await?;
```

---

## 2. Catching Errors in the Frontend (JavaScript)

On the JavaScript side, `window.ferrum.invoke(cmd, args)` returns a `Promise`. There is no other bridge — every invoke goes through this one transport (`POST http://ferrum.invoke/?payload=…`). Handle successes and errors using the standard `async/await` syntax with `try/catch`, or chain `.then()` and `.catch()` callbacks.

### Option A: `async/await` and `try/catch` (Recommended)

```javascript
async function loadProfile(userId) {
  try {
    const user = await window.ferrum.invoke("fetch_user_profile", { userId });
    console.log("Successfully fetched user profile:", user.username);
    // Render user profile UI...
  } catch (error) {
    console.error(`Failed to load profile (Code ${error.code}):`, error.message);
    // Render error notification UI...
  }
}
```

### Option B: Promise Chain (`.then()` and `.catch()`)

```javascript
window.ferrum.invoke("fetch_user_profile", { userId: "guest" })
  .then((user) => {
    console.log("User loaded:", user);
  })
  .catch((error) => {
    console.warn("Could not fetch user profile:", error);
  });
```

---

## 3. Backwards Compatibility

A core design priority of the Ferrumite framework is developer ergonomics and backwards compatibility. **Existing command handlers returning raw JSON values (`serde_json::Value`) compile and execute with zero modifications.**

If a handler returns `serde_json::Value`, it is automatically treated as a successful completion (`Ok`), resolving the frontend Promise with the returned value cleanly:

```rust
// This legacy handler continues to compile and work perfectly!
.invoke_handler("legacy_command", |args| {
    // Simply returns a raw JSON value without needing a Result wrapper
    serde_json::json!({
        "status": "legacy_success",
        "data": args
    })
})
```

---

## 4. How It Works Under the Hood

1. **Serialization Boundary**: When a command handler returns, Ferrumite maps the output using the `IntoInvokeResponse` trait.
2. **Envelope Delivery**: The value is serialized into a structural JSON transport envelope containing either `{"ok": value}` or `{"err": error}`.
3. **Promise Orchestration**: In the WebView, the core injection layer unpacks this envelope and executes the corresponding resolve/reject routine:
   - If `ok` is present: `window.__ferrum_callbacks[cb_id].resolve(ok_value)`
   - If `err` is present: `window.__ferrum_callbacks[cb_id].reject(err_value)`
