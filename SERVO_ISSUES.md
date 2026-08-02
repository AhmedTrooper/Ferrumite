# Servo upstream issues required by Ferrumite

These are concrete integration blockers verified against the Servo 0.3.0
source shipped in Ferrumite's dependency lock. They are intentionally limited
to APIs needed for a production desktop embedder; they are not requests to
recreate Electron's API surface inside Servo.

## 1. Add isolated JavaScript worlds for embedder user scripts

### Problem

`servo_embedder_traits::user_contents::UserScript` contains only script text,
an ID, and an optional source path. `servo::UserContentManager::add_script`
serializes that script through `UserContentManagerAction::AddUserScript`, and
Servo evaluates it in the document's existing `Window` realm. There is no
world/content-world selector in the embedder API.

An embedder therefore cannot inject a privileged bridge that is confidential
from page JavaScript. Freezing a page-world object prevents replacement but
does not prevent a compromised page from reading or invoking it.

### Production impact

Desktop embedders cannot provide an Electron `contextIsolation`-equivalent
boundary for local or remote content. Frameworks must either trust every page
script or disable privileged IPC for pages that could be untrusted.

### Requested API

Extend the public user-content contract with an explicit world choice, for
example:

```rust
pub enum UserScriptWorld {
    Document,
    Isolated { name: String },
}

pub struct UserScript {
    // existing fields
    pub world: UserScriptWorld,
}
```

`UserContentManager` should expose a clear default of `Document` for
backwards compatibility and a constructor/builder for `Isolated`. Each
isolated world must have a separate SpiderMonkey global/realm associated with
the WebView and must not expose page objects or DOM wrappers by identity.

### Acceptance criteria

1. A user script installed in `Isolated` can define a bridge object without
   that object appearing in `window` or being discoverable through page global
   property enumeration.
2. Page JavaScript cannot read, replace, call, or obtain an object reference to
   isolated-world globals.
3. Isolated worlds are scoped to a WebView and are torn down with its document
   lifecycle; they are not shared accidentally across WebViews.
4. Existing `Document` scripts and current embedder tests remain unchanged.
5. Add an end-to-end Servo test covering attempted page access and replacement.

### Likely implementation scope

This requires coordinated changes in `servo-embedder-traits`, constellation
message serialization, `servo`, and `servo-script` realm setup. A change only
to the embedder crate would create an API that still executes in the page
realm and would not solve the security problem.

## 2. Add a privileged, validated script-to-embedder bridge for isolated worlds

### Problem

Servo exposes `ScriptToEmbedderChan`, but the public API routes generic
`EmbedderMsg` values from script to the embedder. It does not provide a
first-class, WebView-bound message channel for an isolated user script, nor a
structured-clone request/response boundary with explicit limits and origin
metadata.

An embedder must currently build a page-world transport (for example, a
special URL or DOM event), which gives page JavaScript an opportunity to call,
observe, replay, or tamper with privileged messages.

### Production impact

Even with isolated script execution, a framework cannot safely expose a
`contextBridge`-style API without a narrow native boundary. Passing arbitrary
JS values or generic embedder messages would also make capability and resource
limits difficult to enforce consistently.

### Requested API

Provide an explicit isolated-world channel associated with a WebView and
script/world identity, for example:

```rust
pub struct IsolatedWorldMessage {
    pub webview_id: WebViewId,
    pub world_id: IsolatedWorldId,
    pub request_id: u64,
    pub payload: StructuredClone,
}
```

The API should support embedder registration of a bounded handler and a
validated response path. It should define maximum serialized size, nesting or
allocation limits, cancellation, and behavior after WebView/world teardown.
The native side must receive the WebView and world identity from Servo rather
than trusting fields supplied by page JavaScript.

### Acceptance criteria

1. Messages can originate only from the registered isolated world; page-world
   scripts cannot synthesize them by dispatching DOM events or calling a page
   global.
2. Payloads use structured clone (or an equivalently specified typed format),
   reject unsupported values deterministically, and enforce documented size
   and nesting limits before allocation becomes unbounded.
3. Every request and response is bound to WebView and world identity, with
   duplicate/replay request IDs rejected.
4. Teardown cancels outstanding requests and no callback can target a destroyed
   WebView or world.
5. Add Servo tests for forged identity, oversized payload, replay, teardown,
   and successful round-trip.

### Relationship to issue 1

This issue depends on isolated worlds from issue 1 for confidentiality. The
two APIs should be designed together, but the message channel must remain
usable only by an explicitly isolated world and must not silently fall back to
the document world.

