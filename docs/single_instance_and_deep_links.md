# Single-instance enforcement & deep-link forwarding

Ferrumite ships first-class support for "only one instance per user"
and for forwarding custom URL schemes (e.g. `myapp://settings?tab=2`)
into the running JavaScript UI. Together these let your app behave
the way users expect from a desktop app: clicking an icon brings the
existing window forward, and `myapp://` links open the right view
without spawning a duplicate process.

## Enabling the feature

Add a `deep_links` block to your `ferrum.config.json`:

```json
{
  "app": { "name": "My App", "version": "0.1.0" },
  "deep_links": {
    "bundle_id": "com.example.myapp",
    "schemes": ["myapp"]
  }
}
```

| Field        | Required | Description |
|--------------|----------|-------------|
| `bundle_id`  | no       | Reverse-DNS-style identifier for the lock + Info.plist. Defaults to `com.ferrumite.<kebab-app-name>`. |
| `schemes`    | no       | List of accepted URL schemes. Matched case-insensitively. Empty list disables URL forwarding (single-instance lock still applies). |
| `disabled`   | no       | Set to `true` to skip the lock entirely (useful for tests and CLI tools). |

When `deep_links` is absent the framework behaves exactly as before
— no lock is taken, no URL filtering happens.

## Runtime behaviour

### Cold start (user typed `myapp myapp://settings` in a terminal)

1. Main process loads `ferrum.config.json`, extracts the deep-link
   config, and calls `ferrum_single_instance::acquire`.
2. Acquires the OS lock (`flock` on Unix, named `Mutex` on Windows).
3. The argv is scanned for tokens matching a registered scheme.
   Matching tokens are passed to JS via the `ferrum-deeplink`
   CustomEvent with `origin = "cold-start"`.
4. Helper process is spawned, window created, page loaded.
5. JS shim receives the deep-link event on first frame.

### Warm start (user double-clicks the app icon while it's running)

1. A second process starts, calls `ferrum_single_instance::acquire`.
2. Acquisition fails (`flock` returns `EWOULDBLOCK`, or `CreateMutexExW`
   returns `ERROR_ALREADY_EXISTS`).
3. The second process reads the primary's `.meta.json` (Unix) or
   shared mapping (Windows), connects to the primary's IPC channel,
   ships its argv, and exits.
4. The primary's event forwarder receives the payload, splits URLs
   from plain args, and pushes two IPC packets to the App:
   - `MessageType::SecondaryInstance` — always fires.
   - `MessageType::DeepLinkEvent` — fires if the secondary's argv
     contained at least one matching URL.
5. JS shim translates the packets into `ferrum-secondary-instance`
   and `ferrum-deeplink` CustomEvents.

### macOS / Linux open-with behaviour

When the user opens a file via the OS shell (Finder "Open With…",
xdg-open, `open myapp://x`), the OS launches the app's executable
with the URL as argv. On macOS the Info.plist registers the scheme
(via `ferrum-cli install` or `ferrum_single_instance::write_macos_info_plist`).
On Linux the `.desktop` entry does the same
(`ferrum_single_instance::install_linux_desktop_entry`).
On Windows the registry entries under
`HKCU\Software\Classes\<scheme>` (via
`ferrum_single_instance::write_windows_registry`) tell Explorer to
launch your exe with `%1` substituted.

## JS API

The shim exposes three new entry points under `window.ferrum.app`:

```js
// Subscribe to deep links. Returns an unsubscribe function.
const off = window.ferrum.app.onDeepLink(({ urls, origin, argv }) => {
  console.log('deep link received:', urls, '(origin =', origin, ')');
  // e.g. urls = ['myapp://settings?tab=2']
  //      origin = 'cold-start' | 'secondary-instance'
});

// Subscribe to secondary-instance launches (no URL required).
const off2 = window.ferrum.app.onSecondInstance(({ from_pid, argv, launched_at_ms }) => {
  // Maybe show a notification: "Another instance tried to launch".
});

// Read the launch args of the *current* process (cold start only).
const argv = window.ferrum.app.getLaunchArgs();
// e.g. ['myapp', 'myapp://settings']
```

The listeners also fire on the generic `ferrum-event` bus as
`deeplink` and `secondary-instance`, so `ferrum.listen('deeplink', cb)`
works as a thin alias.

## Programmatic helpers

If you want to invoke the registration helpers from your own Rust
build script (instead of going through `ferrum-cli`), import them
from `ferrum_single_instance::bundle`:

```rust
use ferrum_single_instance::bundle::{
    write_macos_info_plist, install_linux_desktop_entry, write_windows_registry,
};

// macOS
write_macos_info_plist(
    std::path::Path::new("./MyApp.app/Contents/Info.plist"),
    "com.example.myapp",
    &["myapp".to_string()],
)?;

// Linux
install_linux_desktop_entry(
    &dir.join("applications/com.example.myapp.desktop"),
    "com.example.myapp",
    Path::new("/usr/local/bin/myapp"),
    &["myapp".to_string()],
)?;

// Windows
write_windows_registry(
    Path::new(r"C:\Program Files\MyApp\myapp.exe"),
    &["myapp".to_string()],
)?;
```

All three helpers are idempotent: re-running them on an
already-set-up app overwrites only the framework-owned sections
(macOS uses `<!-- FERRUMITE_URL_TYPES_BEGIN/END -->` delimiters so the
file remains diffable).

## Lock semantics

| OS      | Lock primitive                       | Release trigger            |
|---------|--------------------------------------|----------------------------|
| Linux   | `flock(LOCK_EX \| LOCK_NB)`          | process exit / fd close    |
| macOS   | `flock` on `$HOME/Library/Application Support/Ferrumite/<bundle>/lock` | process exit |
| Windows | `CreateMutexExW("Global\\Ferrumite.<bundle>")` | process exit / handle close |

All three are *advisory* locks — the real authority is the OS kernel.
On macOS / Linux a malicious process with the same UID could
`flock` the same file ahead of you, but doing so would also break
the install. The capability enforcer at the IPC layer remains the
real security boundary for plugin actions.

## Testing

```bash
# Start the app once (it will keep running)
cargo run -p demo-app -- myapp://hello

# In another terminal, fire a deep link:
cargo run -p demo-app -- myapp://settings?tab=2
# The first instance prints: "[Main] another instance owns ... forwarded argv and exiting"
# The window then receives: { urls: ['myapp://settings?tab=2'], origin: 'secondary-instance' }
```

## Known limitations

- Cold-start deep links delivered via `ferrum-deeplink` events are
  guaranteed to fire on every WebView, but only **after** the shim
  has been injected. If your page performs a synchronous `fetch` in
  `<head>` that depends on the deep-link URL, register the listener
  *before* the fetch and await the URL via `window.ferrum.app.getLaunchArgs()`.
- The macOS `Info.plist` and Linux `.desktop` registration helpers
  must be run at install time, not at runtime. The framework does
  not do this automatically (you typically wrap it in a
  `cargo-ferrum` subcommand or a Makefile target).
- URL schemes are matched against the *first* `://` boundary. URLs
  with embedded credentials (`http://user:pass@host`) won't match
  unless `http` is in the scheme list.