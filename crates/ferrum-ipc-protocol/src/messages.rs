// Inside /crates/ferrum-ipc-protocol/src/messages.rs

use ipc_channel::ipc::IpcSender;
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

/// Window attributes shared across the IPC boundary so the helper process can
/// create winit `Window`s with the exact size/title/decorations the user
/// configured (and so JS-driven `window:create` can pass new configs over IPC).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct WindowConfig {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub width: f64,
    #[serde(default)]
    pub height: f64,
    #[serde(default)]
    pub resizable: bool,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default)]
    pub decorations: bool,
    #[serde(default)]
    pub transparent: bool,
    #[serde(default)]
    pub fullscreen: bool,
    #[serde(default)]
    pub html_path: Option<String>,
    /// Optional vibrancy / blur material for the window. P-17.
    #[serde(default)]
    pub vibrancy: Option<String>,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(default)]
    pub maximized: Option<bool>,
    #[serde(default = "default_true")]
    pub remember_state: bool,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            label: "main".to_string(),
            title: "Ferrumite App".to_string(),
            width: 800.0,
            height: 600.0,
            x: None,
            y: None,
            maximized: None,
            remember_state: true,
            resizable: true,
            visible: true,
            decorations: true,
            transparent: false,
            fullscreen: false,
            html_path: None,
            vibrancy: None,
        }
    }
}

impl WindowConfig {
    /// Resolve the URL the WebView should load, given the asset server base URL.
    pub fn resolved_url(&self, base: &str) -> Option<String> {
        let html_path = self.html_path.as_deref()?;
        let clean = html_path
            .trim_start_matches("ui/")
            .trim_start_matches("dist/")
            .trim_start_matches('/');
        Some(format!("{}/{}", base.trim_end_matches('/'), clean))
    }
}

/// The initial handshake message sent by a child process to register its communication channel.
#[derive(Debug, Serialize, Deserialize)]
pub struct HandshakeMessage {
    pub sender: IpcSender<Vec<u8>>, // Parent uses this to send to Child
    pub reply_sender: IpcSender<IpcSender<Vec<u8>>>, // Child uses this to receive Parent's sender
}

/// Unique identifier mapping a dedicated plugin instance inside the 4th process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PluginId(pub u64);

/// Cryptographic capabilities validation token distributed by the Main process enforcer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapabilityToken(pub u64);

/// Framework liveness probe exchanged between Main and a helper.
/// The responder echoes `nonce` unchanged so a delayed reply from an earlier
/// probe cannot satisfy the current watchdog interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchdogPayload {
    pub nonce: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u16)]
pub enum MessageType {
    InvokeCommand = 0,
    CommandResponse = 1,
    CapabilityViolation = 2,
    SharedMemorySync = 3,
    WatchdogPing = 4,
    WatchdogPong = 5,
    InitializeRenderer = 6,
    ResizeRenderer = 7,
    MouseEvent = 8,
    KeyboardEvent = 9,
    ScrollEvent = 10,
    HoverEvent = 11,
    LoadPlugin = 12,
    PluginCommand = 13,
    GpuCommand = 14,
    EmitEvent = 15,

    // ── NEW: GPU Process Messages ──
    GpuInit = 16,
    GpuCompositeFrame = 17,
    GpuFramePresented = 18,
    GpuReadyForFrame = 19,
    GpuResize = 20,
    GpuError = 21,

    // ── NEW: Plugin Broker Messages ──
    PluginSpawn = 22,
    PluginSpawned = 23,
    PluginCrashed = 24,
    PluginKill = 25,
    PluginShutdownAll = 26,
    PluginResponse = 27,

    // ── NEW: Plugin Worker ↔ Broker Messages ──
    PluginWorkerReady = 28,
    PluginWorkerExec = 29,
    PluginWorkerResult = 30,
    PluginToRenderer = 31,
    PluginToGpu = 32,
    PluginBridgeResponse = 33,

    // ── NEW: Inter-process channel passing ──
    ChannelGrant = 34,
    Shutdown = 35,

    // ── Window management (Main → App helper) ──
    WindowCommand = 36,
    WindowCreate = 37,
    WindowCreated = 38,
    WindowQueryResult = 39,

    // ── Window lifecycle events + close confirmation ──
    /// Helper → Main → JS: forwarded native window events
    /// (resized/moved/focus/blur/minimized/maximized/scale-factor-changed/close-requested/destroyed).
    WindowEvent = 40,
    /// Main → helper: JS response to a `close-requested` event.
    /// When `confirm == true`, the helper destroys the window.
    /// When `confirm == false`, the helper cancels the close and
    /// leaves the window visible.
    CloseConfirm = 41,
    /// Helper → Main → Main process: emitted when the last visible
    /// window has been destroyed. Main decides whether to keep the
    /// process alive based on a user-registered keep_alive policy.
    WindowAllClosed = 42,
    BeforeExit = 67,

    // ── Process registry events (Main → JS) ──
    /// Helper → Main → JS: lifecycle or stream event from a tracked
    /// process. Carries `kind ∈ {spawned, exited, failed, status,
    /// stdout, stderr}` plus the entry's `id`, `pid`, and event data.
    ProcessEvent = 43,

    // ── Proxy layer (Main → JS, JS → Main) ──
    /// JS → Main: change the active proxy configuration. The payload
    /// describes which scope (call / window / app / global) is being
    /// updated and the new config. `None` clears the scope.
    ProxyConfigChanged = 44,

    // ── Persistent app config (Main → JS) ──
    /// Main → JS: the config store changed (in-memory mutation or live
    /// disk reload). The payload identifies the scope, path, new value,
    /// and the origin of the change.
    ConfigChanged = 45,

    // ── OS bridge (Main → App → JS) ──
    /// Main → App → JS: a notification action was invoked, or the
    /// notification was closed. Payload is [`NotificationEventPayload`].
    NotificationEvent = 46,
    /// App helper → Main: bounded WebView console output.
    WebViewConsole = 66,

    // ── SHM bulk transfer (Main → App) ──
    /// Main → App → JS: a shared memory segment handle is being shared.
    /// Payload is [`ShmSegmentMeta`]. The JS side receives the OS id
    /// and can attach by string via `ferrum.shm.attach(id)`.
    ShmSegmentHandle = 47,

    // ── Raw process stream chunks (Main → App → JS) ──
    /// Main → App → JS: a chunked stdout/stderr read from a tracked
    /// process. Payload is [`ProcessStreamChunkWire`]. Only fires for
    /// processes spawned with `stdout_mode == "chunk"` or
    /// `stderr_mode == "chunk"`.
    ProcessStreamChunk = 48,

    // ── Single-instance + deep-link forwarding ──
    /// Main → App → JS: a deep-link URL was received. Payload is
    /// [`DeepLinkEventPayload`]. Fires when (a) the primary launches
    /// with a `myscheme://...` argv token (cold-start deep link) or
    /// (b) a secondary instance shipped a URL over the
    /// single-instance channel (warm-start deep link).
    DeepLinkEvent = 49,
    /// Main → App → JS: another instance tried to launch and was
    /// redirected to this primary. Payload is
    /// [`SecondaryInstancePayload`].
    SecondaryInstance = 50,

    // ── Auto-updater (Main → App, App → Main) ──
    /// JS → Main: ask the updater to fetch the manifest and report
    /// back. `UpdateCheckRequest` carries the channel name (so JS
    /// can override the config default on the fly). Reply is a
    /// normal `CommandResponse` with the manifest JSON.
    UpdateCheck = 51,
    /// JS → Main: ask the updater to download + stage the
    /// manifest. Reply is `CommandResponse { ok: { phase: 'staged' } }`
    /// on success. Progress arrives as `UpdateProgress` packets.
    UpdateDownload = 52,
    /// JS → Main: ask the updater to swap the staged bundle into
    /// `current/` (and arrange for restart per the strategy). Reply
    /// is `CommandResponse`; a `MessageType::UpdateApplied` packet
    /// follows if the swap succeeded.
    UpdateApply = 53,
    /// JS → Main: cancel an in-flight download.
    UpdateCancel = 54,
    /// Main → JS: a fresh manifest was found during on-launch check.
    /// Payload is [`UpdateAvailablePayload`].
    UpdateAvailable = 55,
    /// Main → JS: progress update for an in-flight download / apply
    /// flow. Payload is [`UpdateProgressPayload`].
    UpdateProgress = 56,
    /// Main → JS: the staged update has been promoted to `current/`
    /// and the app will restart per the apply strategy.
    UpdateApplied = 57,
    /// Main → JS: the updater rolled back to the previous build.
    UpdateRolledBack = 58,

    // ── System Tray Events (Main → App → JS) ──
    /// Main → App → JS: a tray icon was clicked or a tray menu item was selected.
    TrayEvent = 59,
    /// Main → App → JS: a targeted event delivered to a single window only.
    /// Payload is [`EmitEventToPayload`]; unlike `EmitEvent` (which
    /// broadcasts to every registered WebView), `EmitEventTo` carries a
    /// `target_label` and is delivered only to the WebView whose registry
    /// label matches. P-13.
    EmitEventTo = 60,
    /// Main → App → JS: a native application menu item was selected.
    /// Payload is [`MenuEventPayload`]. P-23.
    MenuEvent = 61,
    /// App → Main (or directly dispatched): a global hotkey was pressed.
    /// Payload is [`GlobalShortcutEventPayload`]. P-24.
    GlobalShortcutEvent = 62,
    /// Main → App helper: apply the security policy (navigation
    ApplySecurityPolicy = 63,
    /// Internal: A framework-owned helper process (App, Broker, etc) exited unexpectedly.
    /// Emitted by the supervisor thread to the Main event loop for respawn/crash handling. P-32.
    HelperExited = 64,
    /// P-03: Helper → Main runtime attestation report. Sent once
    /// per helper process, immediately after the standard
    /// `HandshakeMessage`, so Main can record what the kernel
    /// sandbox actually did. Never claim "kernel isolation" without
    /// seeing `outcome_kind == "applied"` here.
    SandboxAttestation = 65,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BeforeExitPayload {
    pub reason: String,
}

// ── NEW PAYLOAD STRUCTS ──

/// P-25: Security policy packet sent from Main to the App helper once
/// at bootstrap. The helper stores the policy in `AppProcess` and
/// applies it on every WebView via `WebViewDelegate::request_navigation`
/// (URL allowlist check) and `WebViewDelegate::load_web_resource`
/// (CSP header injection into HTML responses).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SecurityPolicyPayload {
    /// `Content-Security-Policy` header value. Empty string = disabled.
    pub csp: String,
    /// URL glob patterns the WebView may navigate to. Empty list
    /// = allow only the embedded asset-server origin (127.0.0.1).
    pub allow_navigation: Vec<String>,
    /// URL glob patterns whose documents may call the IPC bridge.
    /// Empty = asset-server origin only.
    pub allow_ipc: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MenuEventPayload {
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalShortcutEventPayload {
    pub id: String,
    pub accelerator: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrayEventPayload {
    pub kind: String,
    pub id: String,
    pub button: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelperExitedPayload {
    pub helper_type: String,
    pub pid: u32,
    pub exit_code: Option<i32>,
}

/// P-03: Helper → Main sandbox attestation.
///
/// Emitted once per helper process, immediately after the standard
/// `HandshakeMessage`. Main reads it to record what the kernel
/// sandbox actually did on the wire, not what the config claimed.
///
/// `outcome_kind` is one of:
///   - "applied"              — kernel profile installed; safe to claim isolation
///   - "skipped"              — `FERRUMITE_SKIP_SANDBOX=1` (dev only) or `SandboxPolicy::Off`
///   - "failed"               — backend returned `SandboxError`; reason in `reason`
///   - "unsupported_platform" — no kernel sandbox for this OS
///
/// `policy` is the value of `FERRUMITE_SANDBOX_POLICY` the helper
/// observed at boot (informational; lets Main correlate with the
/// config the operator intended).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SandboxAttestationPayload {
    pub helper_type: String,
    pub profile: String,
    pub outcome_kind: String,
    pub reason: Option<String>,
    pub policy: String,
}

/// Wire-format payload for `MessageType::EmitEventTo` (P-13).
///
/// `target_label` is the destination window's stable label (matches the
/// `WindowConfig::label` field). The App process looks the label up in its
/// window registry and dispatches the event to **only** that WebView. If no
/// window matches, the packet is silently dropped (logged but not surfaced to
/// JS — there is no listener to surface it to anyway).
///
/// `name` is the JS event name (delivered as a `ferrum-event` CustomEvent with
/// `detail.event === name`). `data` is an arbitrary JSON value delivered as
/// `detail.data`. We use a JSON envelope (not the raw `[u32 BE name_len][name]
/// [body]` frame used by `EmitEvent`) so the producer side stays simple and the
/// target label can travel alongside the event body in one serialisable struct.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmitEventToPayload {
    pub target_label: String,
    pub name: String,
    pub data: serde_json::Value,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GpuInitPayload {
    pub window_handle_raw: u64,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GpuCompositeFramePayload {
    pub shm_segment_id: String,
    pub frame_id: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GpuFramePresentedPayload {
    pub frame_id: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GpuResizePayload {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GpuErrorPayload {
    pub code: u32,
    pub description: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PluginSpawnPayload {
    pub plugin_id: String,
    pub wasm_path: String,
    /// P-37: filesystem path to a JSON file containing the plugin's
    /// fine-grained permissions manifest (a [`PermissionsConfig`] —
    /// the schema mirrors `permissions.rules` from `ferrum.config.json`
    /// but only contains rules for *this* plugin). The Main process
    /// writes the manifest to a per-spawn temp file and passes the
    /// path here; the worker reads + parses it at boot. Stays
    /// `Option`-typed so older producers that don't know about the
    /// manifest path can still spawn workers (which fall back to
    /// default-deny at the per-worker enforcer).
    ///
    /// `None` ⇒ **no permissions at all** — the worker enforcer is
    /// constructed with `PermissionsConfig::default()`, which is a
    /// default-deny posture for every capability the plugin might
    /// attempt. This is the secure default; producers that want to
    /// grant capabilities must write a manifest file and pass the
    /// path.
    #[serde(default)]
    pub manifest_path: Option<String>,
    /// P-37: same identifier list as the manifest, kept inline so the
    /// broker can build a token bitmask without having to read the
    /// manifest file itself. Worker side does not need this — it
    /// reads the manifest for path/url scoping — but the broker /
    /// Main use it for `register_plugin_token`.
    #[serde(default)]
    pub permissions: Vec<String>,
    pub token: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PluginSpawnedPayload {
    pub plugin_id: String,
    pub pid: u32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PluginCrashedPayload {
    pub plugin_id: String,
    pub exit_code: Option<i32>,
    pub error: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PluginKillPayload {
    pub plugin_id: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PluginCommandPayload {
    pub plugin_id: String,
    pub command: String,
    pub payload: Vec<u8>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PluginResponsePayload {
    pub plugin_id: String,
    pub request_id: u64,
    pub success: bool,
    pub payload: Vec<u8>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PluginWorkerReadyPayload {
    pub plugin_id: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PluginWorkerExecPayload {
    /// P-21: the string plugin_id the Main producer received from the
    /// `plugin.invoke` JS call. The broker keys its worker registry on
    /// this exact string (it was the value used when `PluginSpawn`
    /// registered the worker), so the worker side does not need to
    /// inspect this field — it is purely a routing hint from Main to
    /// broker to worker.
    pub plugin_id: String,
    pub command: String,
    pub payload: Vec<u8>,
    pub request_id: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PluginWorkerResultPayload {
    /// P-21: same routing hint echoed back so the broker can
    /// attribute the result to the right plugin without inspecting
    /// `request_id`. Worker → broker → Main propagation.
    pub plugin_id: String,
    pub request_id: u64,
    pub success: bool,
    pub payload: Vec<u8>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PluginBridgeRequestPayload {
    pub request_id: u64,
    pub action: String,
    pub payload: Vec<u8>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PluginBridgeResponsePayload {
    pub request_id: u64,
    pub payload: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
pub struct ChannelGrantPayload {
    pub renderer_endpoint: Option<IpcSender<Vec<u8>>>,
    pub gpu_endpoint: Option<IpcSender<Vec<u8>>>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CommandRequest {
    pub name: String,
    pub args: serde_json::Value,
    #[serde(default)]
    pub caller: Option<CommandCaller>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommandCaller {
    pub window_label: String,
    pub document_origin: String,
}

/// Reply to `CommandRequest`. Main produces one of these for every
/// invoke that comes from JS (forwarded by the renderer or app
/// process) and echoes it back carrying the same `sequence_id` so
/// the caller can correlate the result to the originating Promise.
/// Exactly one of `ok` or `err` is populated; the other is `None`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandResponse {
    pub sequence_id: u32,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub ok: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub err: Option<serde_json::Value>,
}

impl CommandResponse {
    pub fn ok(sequence_id: u32, value: serde_json::Value) -> Self {
        Self {
            sequence_id,
            ok: Some(value),
            err: None,
        }
    }
    pub fn err(sequence_id: u32, value: serde_json::Value) -> Self {
        Self {
            sequence_id,
            ok: None,
            err: Some(value),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ShmInfo {
    pub os_id: String,
    pub size: usize,
    pub width: u32,
    pub height: u32,
    /// HiDPI scale factor reported by the OS window (e.g. 1.0 for standard
    /// displays, 2.0 for typical "retina" / HiDPI displays). The renderer
    /// forwards this to Servo via `WebViewBuilder::hidpi_scale_factor` so
    /// CSS pixel / device pixel ratios match the OS expectation. Hardcoded
    /// to 1.0 in the renderer process is wrong on any HiDPI screen.
    pub scale_factor: f32,
    pub html_content: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct InitializeRendererPayload {
    pub shm_info: ShmInfo,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ResizeRendererPayload {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct MouseEventPayload {
    pub x: u32,
    pub y: u32,
    pub state: u8,  // 0 = Up, 1 = Down
    pub button: u8, // 0 = Left, 1 = Right, 2 = Middle
}

#[derive(Debug, Serialize, Deserialize)]
pub struct HoverEventPayload {
    pub x: u32,
    pub y: u32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ScrollEventPayload {
    pub dx: i32,
    pub dy: i32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct KeyboardEventPayload {
    pub is_backspace: bool,
    pub text: String,
}

/// The immutable header appended to every binary transport packet inside Ferrumite.
/// We use explicit C representation to maintain exact multi-process network byte ordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(C)]
pub struct MessageHeader {
    pub magic: [u8; 4],        // Always b"FRMT"
    pub version: u16,          // Protocol schema version tracker
    pub msg_type: MessageType, // Packet identification category
    pub _reserved: u8,         // Explicit padding byte to keep 32/64-bit bounds aligned perfectly
    pub sequence_id: u32,      // Monotonically increasing request identifier
    pub plugin_id: u64,        // Targeted plugin subsystem identifier
    pub token: u64,            // Capability validation authorization bits
    pub payload_len: u32,      // Exact footprint length of the contiguous binary body
}

impl MessageHeader {
    pub const MAGIC: [u8; 4] = *b"FRMT";
    pub const CURRENT_VERSION: u16 = 1;

    #[inline]
    pub fn new(
        msg_type: MessageType,
        sequence_id: u32,
        plugin_id: u64,
        token: u64,
        payload_len: u32,
    ) -> Self {
        Self {
            magic: Self::MAGIC,
            version: Self::CURRENT_VERSION,
            msg_type,
            _reserved: 0,
            sequence_id,
            plugin_id,
            token,
            payload_len,
        }
    }

    #[inline]
    pub fn is_valid(&self) -> bool {
        self.magic == Self::MAGIC && self.version == Self::CURRENT_VERSION
    }
}

// ── Window Management Payloads (Main → App helper) ──────────────────────────

/// Generic window manipulation command (minimize, maximize, hide, focus,
/// set_title, etc.) routed Main → App helper. For query commands the helper
/// replies with `WindowQueryResultPayload`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowCommandPayload {
    pub window_label: String,
    pub command: String,
    pub args: serde_json::Value,
}

/// Create a new window with the given attributes (used by both boot-time
/// `windows[]` config and runtime `window:create` JS invoke).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowCreatePayload {
    pub config: WindowConfig,
    /// Whether this descriptor originated from the runtime `window:create`
    /// API and should participate in helper-crash session restoration.
    #[serde(default)]
    pub runtime: bool,
    /// Optional fully-resolved URL (e.g. `http://127.0.0.1:54321/index.html`)
    /// that the helper's WebView should load. When `None`, the helper falls
    /// back to `config.html_path` (a relative path) joined with the
    /// asset-server base, or `about:blank` if no asset server is running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Reply from the helper acknowledging a successful window creation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowCreatedPayload {
    pub config: WindowConfig,
    pub runtime: bool,
}

/// Reply from the helper for query-style window commands (`is_visible`,
/// `is_maximized`, `is_minimized`). The caller correlates by `sequence_id`
/// in the enclosing `MessageHeader`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowQueryResultPayload {
    pub window_label: String,
    pub command: String,
    pub value: serde_json::Value,
}

// ── Window Lifecycle Events ───────────────────────────────────────────────

/// Categorical name of a native window lifecycle event forwarded from the
/// helper to Main (and then to JS via `ferrum-window-event`). Values are
/// stable string identifiers — never reuse a name once retired, because
/// application code may listen by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WindowEventKind {
    CloseRequested,
    Destroyed,
    Resized,
    Moved,
    Focused,
    Blurred,
    Minimized,
    Deminimized,
    Maximized,
    Unmaximized,
    ScaleFactorChanged,
    ThemeChanged,
    /// A file was dropped onto the window. P-11.
    /// `data` carries `{ "path": "..." }`.
    DragDrop,
    /// A file is being hovered over the window during a drag. P-11.
    /// `data` carries `{ "path": "..." }`.
    DragHover,
    /// A previous drag-hover was cancelled (no file was dropped). P-11.
    DragHoverCancelled,
}

/// Event payload from helper → Main → JS. `kind` is the stable event name,
/// `label` is the originating window, and `data` is event-specific JSON
/// (size for `resized`, position for `moved`, etc.).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowEventPayload {
    pub kind: WindowEventKind,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

/// Reply from JS to a previously-emitted `close-requested` event. When
/// `confirm == true`, the helper proceeds with destruction; when `false`,
/// the helper cancels the close and leaves the window visible.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloseConfirmPayload {
    pub label: String,
    pub confirm: bool,
}

/// A console message emitted by page content. The helper truncates messages
/// before sending them so untrusted page content cannot exhaust IPC memory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebViewConsolePayload {
    pub window_label: String,
    pub level: String,
    pub message: String,
}

// ── Process Registry Events ───────────────────────────────────────────────

/// Categorical name of a process-registry event relayed to JS via
/// `ferrum-process-event`. Values are stable and may be subscribed to
/// directly from JS via `ferrum.process.onSpawned` / `onExited` / etc.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProcessEventKind {
    /// Framework App helper lifecycle event: a new helper generation is ready.
    HelperStarted,
    /// Framework App helper lifecycle event: the helper exited unexpectedly.
    HelperCrashed,
    /// Framework App helper lifecycle event: a replacement helper accepted
    /// recreation of every configured visible window after a crash.
    HelperRecovered,
    /// Framework App helper lifecycle event: restart policy exhausted.
    HelperRecoveryExhausted,
    /// Framework App helper lifecycle event: the watchdog forced termination.
    WatchdogTimeout,
    /// A tracked process has been spawned and a `pid` is now known.
    Spawned,
    /// A tracked process has exited on its own with the given code.
    Exited,
    /// A tracked process has been killed by an explicit registry call.
    Killed,
    /// A tracked process failed to spawn or supervise.
    Failed,
    /// A single line of stdout has been captured.
    Stdout,
    /// A single line of stderr has been captured.
    Stderr,
}

/// One process-registry event. `id` is the registry's `ProcessId`
/// (UUID, stable across pid-recycle). `pid` is the kernel pid at the
/// time of the event. `data` carries event-specific information
/// (exit code, line text, error message, etc.).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessEventPayload {
    pub kind: ProcessEventKind,
    pub id: String,
    pub pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

/// Recovery metadata carried in [`ProcessEventPayload::data`] for
/// [`ProcessEventKind::HelperRecovered`]. Runtime-created windows and page
/// state are intentionally outside this contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperRecoveredData {
    pub role: String,
    pub attempt: u32,
    pub previous_pid: u32,
    pub new_pid: u32,
    pub restored_windows: Vec<String>,
    pub configured_windows: Vec<String>,
    pub runtime_windows: Vec<String>,
}

// ── Proxy Configuration (JS ⇄ Main) ─────────────────────────────────────

/// Stable scope identifier for proxy configuration. Mirrors `ferrum_net::ProxyScope`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProxyScope {
    /// Per-call override (highest priority; supplied in `ferrum.net.fetch` opts).
    Call,
    /// Bound to a single window label.
    Window,
    /// Bound to the entire app process.
    App,
    /// Global default consulted when no other scope applies.
    Global,
}

/// Tag for where a proxy config originated (manual / PAC / system / etc).
/// Mirrors `ferrum_net::ProxySourceKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProxySourceKind {
    Off,
    Manual,
    System,
    Wpad,
    Pac,
    Inherited,
}

/// Wire-format proxy configuration. Sent from JS to Main to install a
/// proxy at a particular scope. `None` clears the scope.
///
/// Fields use `serde_json::Value` for URLs so callers don't need to know
/// the `url::Url` parser — the host resolves them at install time.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyConfigPayload {
    pub scope: ProxyScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_id: Option<String>,
    pub kind: ProxySourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub https: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_proxy: Option<String>,
    /// PAC script source. When present, the proxy layer installs a PAC
    /// script evaluated for URLs not handled by an explicit config.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pac: Option<String>,
}

// ── Persistent App Config + Secrets (JS ⇄ Main) ────────────────────────

/// Stable scope identifier for config payloads. Mirrors
/// `ferrum_config::Scope`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ConfigScope {
    /// Per-window config. `label` is the window's stable identifier.
    Window { label: String },
    /// App-wide config.
    App,
    /// Global default.
    Global,
    /// Window state scope.
    WindowState,
}

/// What operation a [`ConfigPayload`] represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConfigOp {
    /// Read a value (returns the current JSON).
    Get,
    /// Set / overwrite a value.
    Set,
    /// Remove a value (`path` is required).
    Remove,
    /// Reset every value at the given scope.
    Reset,
}

/// Read or mutate a config entry. The handler on Main responds with a
/// normal `CommandResponse`. For change notifications pushed from Main to
/// JS we use [`MessageType::ConfigChanged`] (see below).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigPayload {
    pub scope: ConfigScope,
    pub op: ConfigOp,
    /// Dotted path (e.g. `"ui.theme"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// New value (only meaningful for `op = set`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
}

/// Read, write, or delete a secret stored in the OS keyring.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecretPayload {
    /// Key under which the secret is stored.
    pub key: String,
    /// Operation to perform (get/set/delete). Required because the
    /// absence of `value` is ambiguous.
    pub op: SecretOp,
    /// Secret material (only meaningful for `op = set`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

/// What operation a [`SecretPayload`] represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SecretOp {
    /// Read a value (returns the current string).
    Get,
    /// Set / overwrite a value.
    Set,
    /// Delete a value.
    Delete,
}

/// Wire-format config change event, pushed from Main → JS whenever the
/// store updates (either from in-memory mutation or a live-reload from
/// disk).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigChangedPayload {
    pub scope: ConfigScope,
    /// Dotted path that changed, or `"*"` when the change originates from
    /// a disk reload and we don't know the exact path.
    pub path: String,
    /// New value, or `None` when the path was removed. For full-document
    /// disk reloads this carries the new full value tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
    /// Where the change came from.
    pub origin: ConfigChangeWireOrigin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConfigChangeWireOrigin {
    /// A direct in-memory mutation via `set` / `remove` / `reset`.
    Memory,
    /// The on-disk file changed and the watcher reloaded it.
    Disk,
}

// ── OS Bridge (Notifications, Dialogs, Clipboard) ───────────────────────

/// Push event from the OS-bridge layer. Sent Main → App → JS as a
/// `ferrum-notification-event` CustomEvent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NotificationEventKind {
    ActionInvoked,
    Closed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationEventPayload {
    /// Uuid hex of the notification this event refers to.
    pub notification_id: String,
    pub kind: NotificationEventKind,
    /// Populated when `kind = action-invoked`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_id: Option<String>,
    /// Populated when `kind = closed`. One of
    /// `"dismissed"` / `"timed-out"` / `"user"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Request to send a notification. Mirrors
/// `ferrum_os::NotificationSpec`; the response is the assigned id.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationSendRequest {
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<NotificationActionWire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_identifier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationActionWire {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationCancelRequest {
    pub notification_id: String,
}

/// Native file-dialog level. `None` on the wire defaults to `info`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DialogLevel {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DialogFilter {
    pub name: String,
    pub extensions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DialogOpenFileRequest {
    #[serde(default)]
    pub multiple: bool,
    #[serde(default)]
    pub folder: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<DialogFilter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DialogSaveFileRequest {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<DialogFilter>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_extension: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DialogMessageRequest {
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<DialogLevel>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buttons: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_button: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel_button: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellOpenUrlRequest {
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellOpenPathRequest {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellShowInFolderRequest {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DialogMessageResponse {
    /// `Ok` / `Cancel` / `Custom(<label>)` from the user.
    pub choice: DialogMessageChoice,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DialogMessageChoice {
    Ok,
    Cancel,
    Custom,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardReadTextRequest;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardWriteTextRequest {
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardReadImageRequest;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardWriteImageRequest {
    pub width: u32,
    pub height: u32,
    pub rgba_base64: String,
}

/// Wire-encoded clipboard image returned to JS.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardImageResponse {
    pub width: u32,
    pub height: u32,
    pub rgba_base64: String,
}

// ── SHM bridge (JS ↔ Main, request/response rides CommandResponse) ──

/// JS → Main: allocate a new SHM segment. When `share` is `true`, the
/// response is also pushed as a `ShmSegmentHandle` packet so other
/// windows / renderers can attach by id without an extra round-trip.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShmAllocRequest {
    pub byte_len: usize,
    #[serde(default)]
    pub share: bool,
}

/// JS → Main: copy `data_b64` into the segment at `offset`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShmWriteRequest {
    pub id: String,
    pub offset: usize,
    pub data_b64: String,
}

/// JS → Main: copy `len` bytes starting at `offset` out of the segment.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShmReadRequest {
    pub id: String,
    pub offset: usize,
    pub len: usize,
}

/// Response to [`ShmReadRequest`]. Raw bytes are base64-encoded to keep
/// the IPC envelope UTF-8 safe; the JS shim decodes back into a
/// `Uint8Array`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShmReadResponse {
    pub data_b64: String,
}

/// JS → Main: free an allocated or attached segment and unlink the OS id.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShmFreeRequest {
    pub id: String,
}

/// JS → Main: attach to an existing segment by OS id.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShmAttachRequest {
    pub id: String,
}

/// Standard handle response used by `shm:alloc`, `shm:attach`, and the
/// inline payload of `shm:share`. Mirrors `ferrum_shm_bridge::ShmHandle`
/// so callers don't need a second crate import.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShmHandleResponse {
    pub id: String,
    pub byte_len: usize,
    pub owner_pid: u32,
}

/// Payload of a `MessageType::ShmSegmentHandle` packet. Mirrors
/// `ferrum_shm_bridge::ShmSegmentMeta` with a monotonic `version` so
/// receivers can detect stale references after a `free`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShmSegmentMeta {
    pub id: String,
    pub byte_len: usize,
    pub owner_pid: u32,
    pub version: u64,
}

// ── Raw process stream chunks (Main → App → JS) ──

/// Identifies which stream the chunk came from.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum StreamChannel {
    Stdout,
    Stderr,
}

/// Payload of a `MessageType::ProcessStreamChunk` packet. The chunk
/// bytes are base64-encoded so the JSON envelope stays UTF-8 safe; the
/// App process decodes back into a `Uint8Array` before dispatching the
/// `ferrum-process-stream-chunk` CustomEvent.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessStreamChunkWire {
    pub id: String,
    pub channel: StreamChannel,
    pub seq: u64,
    pub data_b64: String,
    pub offset_in_stream: u64,
}

// ── Single-instance + deep-link payloads ─────────────────────────────

/// Where the deep-link event originated. JS can inspect this to
/// decide whether to spawn a fresh UI or merge with an existing
/// navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeepLinkOrigin {
    /// The primary process itself was launched with a `scheme://`
    /// token in its `argv`.
    ColdStart,
    /// A secondary instance was launched, forwarded its argv over
    /// the single-instance IPC, and exited.
    SecondaryInstance,
}

/// Payload of a `MessageType::DeepLinkEvent` packet. The App process
/// translates this into a `ferrum-deeplink` CustomEvent on every
/// WebView. `urls` is the filtered deep-link list (only entries that
/// matched one of the registered schemes); `argv` is the full
/// secondary argv for debugging / advanced routing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeepLinkEventPayload {
    pub urls: Vec<String>,
    pub origin: DeepLinkOrigin,
    pub argv: Vec<String>,
}

/// Payload of a `MessageType::SecondaryInstance` packet. Fires
/// whenever a second process tried to acquire the single-instance
/// lock and was redirected to this one. The App process translates
/// it into a `ferrum-secondary-instance` CustomEvent.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecondaryInstancePayload {
    /// Pid of the secondary process that just exited.
    pub from_pid: u32,
    /// Plain (non-URL) CLI arguments forwarded by the secondary.
    /// Useful when the primary wants to surface "what did the user
    /// try to do" to the JS shim.
    pub argv: Vec<String>,
    /// ISO-8601-ish timestamp the secondary launched at.
    pub launched_at_ms: u64,
}

// ── Auto-updater wire-format payloads ─────────────────────────────

/// Wire format of the manifest itself. Mirrors
/// `ferrum_updater::UpdateManifest` exactly so the JS shim can use
/// the same shape. Extra fields (e.g. `platforms`) are accepted but
/// not forwarded to JS unless explicitly read.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateManifestWire {
    pub version: String,
    pub channel: String,
    #[serde(default)]
    pub min_supported: String,
    pub signed_url: String,
    pub signature_algo: String,
    pub signature_b64: String,
    pub sha256: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub release_notes: String,
    #[serde(default)]
    pub mandatory: bool,
}

/// JS → Main: ask the updater to check for an update.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCheckRequest {
    /// `null` ⇒ use the channel from `ferrum.config.json`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// When `true`, force a re-fetch even if a recent response is
    /// cached.
    #[serde(default)]
    pub force: bool,
}

/// Main → JS: a manifest is available. Sent once per on-launch
/// check, and again whenever `updater:check` is invoked from JS.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateAvailablePayload {
    pub manifest: UpdateManifestWire,
    /// Whether the running version meets the manifest's
    /// `min_supported` floor. If `false`, the user has no choice but
    /// to update (the manifest declared itself mandatory).
    pub current_supported: bool,
}

/// Where the apply flow places the staged bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateStrategyWire {
    OnLaunch,
    OnQuit,
    Manual,
}

/// JS → Main: ask the updater to download + stage the manifest.
/// `strategy` overrides the config default for this single update.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateDownloadRequest {
    pub manifest: UpdateManifestWire,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategy: Option<UpdateStrategyWire>,
}

/// JS → Main: ask the updater to perform the swap (apply).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateApplyRequest {
    /// `None` ⇒ use the strategy the manifest was downloaded with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategy: Option<UpdateStrategyWire>,
}

/// JS → Main: cancel an in-flight download. Idempotent.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateCancelRequest;

/// Payload of a `MessageType::UpdateProgress` packet. Carries the
/// current phase, percent (0-100, integer), bytes downloaded, total
/// bytes, and a free-form note (e.g. error reason on
/// `phase = "failed"`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateProgressPayload {
    /// One of: `checking`, `downloading`, `verifying`, `swapping`,
    /// `waiting-for-restart`, `awaiting-good-boot`, `rolling-back`,
    /// `done`, `failed`.
    pub phase: String,
    /// 0-100 integer; `0` when phase doesn't make sense (e.g.
    /// `done`, `failed`).
    pub percent: u32,
    pub downloaded: u64,
    pub total: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Payload of a `MessageType::UpdateApplied` packet. The app should
/// restart per the strategy; this is informational so JS can show
/// a "Update installed — restart pending" toast.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateAppliedPayload {
    pub new_version: String,
    pub strategy: UpdateStrategyWire,
}

/// Payload of a `MessageType::UpdateRolledBack` packet. The new
/// build was reverted to `.previous-build/`; the app is now
/// running on the prior version again.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateRolledBackPayload {
    pub failed_build: String,
    pub restored_build: String,
    pub reason: String,
}

#[cfg(test)]
mod helper_recovery_tests {
    use super::{
        HelperRecoveredData, ProcessEventKind, ProcessEventPayload, WindowConfig,
        WindowCreatePayload, WindowCreatedPayload,
    };

    #[test]
    fn helper_recovery_payload_preserves_bounded_restoration_metadata() {
        let payload = ProcessEventPayload {
            kind: ProcessEventKind::HelperRecovered,
            id: "app-helper:43".to_string(),
            pid: 43,
            data: Some(
                serde_json::to_value(HelperRecoveredData {
                    role: "app-helper".to_string(),
                    attempt: 1,
                    previous_pid: 42,
                    new_pid: 43,
                    restored_windows: vec!["main".to_string(), "settings".to_string()],
                    configured_windows: vec!["main".to_string()],
                    runtime_windows: vec!["settings".to_string()],
                })
                .unwrap(),
            ),
        };

        let encoded = serde_json::to_value(payload).unwrap();
        assert_eq!(encoded["kind"], "helper-recovered");
        assert_eq!(encoded["data"]["attempt"], 1);
        assert_eq!(encoded["data"]["previous_pid"], 42);
        assert_eq!(encoded["data"]["new_pid"], 43);
        assert_eq!(encoded["data"]["restored_windows"][1], "settings");
    }

    #[test]
    fn helper_recovery_exhaustion_kind_has_stable_wire_name() {
        let encoded = serde_json::to_value(ProcessEventKind::HelperRecoveryExhausted).unwrap();
        assert_eq!(encoded, "helper-recovery-exhausted");
    }

    #[test]
    fn runtime_window_origin_round_trips_through_create_acknowledgement() {
        let create = WindowCreatePayload {
            config: WindowConfig {
                label: "settings".to_string(),
                html_path: Some("settings.html".to_string()),
                ..WindowConfig::default()
            },
            runtime: true,
            url: Some("ferrum://app/settings.html".to_string()),
        };
        let decoded: WindowCreatePayload =
            serde_json::from_slice(&serde_json::to_vec(&create).unwrap()).unwrap();
        let acknowledged = WindowCreatedPayload {
            config: decoded.config,
            runtime: decoded.runtime,
        };

        assert!(acknowledged.runtime);
        assert_eq!(acknowledged.config.label, "settings");
        assert_eq!(
            acknowledged.config.html_path.as_deref(),
            Some("settings.html")
        );
    }
}
