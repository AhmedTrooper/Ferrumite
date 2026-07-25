# Deep analysis: why layout differs from the browser

**Short answer:** it is **both** — mostly **your Servo embedding defaults + DPI wiring**, and secondarily **Servo not being Chromium**. The biggest layout breakers are not mysterious paint bugs; they are concrete, code-level mismatches.

You run **Servo `0.3.0`** with Stylo `0.18` / `servo-layout-0.3.0`. The browser path is a full Chromium/Gecko engine. Same HTML does not imply same layout.

---

## Architecture (what actually paints)

| Piece | Role |
|--------|------|
| `ferrum-helper` → `app_process::run_app_process` | Owns winit + Servo |
| `ServoBuilder::default().build()` | Engine with **default prefs** |
| `WindowRenderingContext` | GPU surface for the OS window |
| `WebViewBuilder` | Loads URL, sets HiDPI once |
| Asset server (`127.0.0.1` + token) | Serves `ui/index.html` over HTTP + CSP |
| Browser | Opens same URL (or file) with full CSS Grid, fonts, etc. |

You do **not** reimplement layout yourself. Layout is Servo. What you control is: prefs, window size units, scale factor updates, resource policy, and which CSS the page uses.

---

## Root cause #1 (primary): CSS Grid is **off** — and you never turn it on

Servo’s default preferences:

```485:518:/home/ahmedtrooper/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/servo-config-0.3.0/prefs.rs
            layout_grid_enabled: false,
            ...
            layout_variable_fonts_enabled: false,
            ...
            viewport_meta_enabled: false,
```

Stylo only accepts `display: grid` when that pref is true:

```456:491:/home/ahmedtrooper/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/stylo-0.18.0/values/specified/box.rs
            "inline-grid" if grid_enabled() => Full(Display::InlineGrid),
            ...
            "grid" if grid_enabled() => Inside(DisplayInside::Grid),
```

Your embedding:

```1441:1443:crates/ferrum-core/src/app_process.rs
        let servo = ServoBuilder::default()
            .event_loop_waker(Box::new(waker))
            .build();
```

There is **no** `.preferences(...)` call anywhere in your crates. So `layout.grid.enabled` stays **false**.

Your dashboard depends on grid heavily (`ui/index.html`):

- `.grid-stats { display: grid; grid-template-columns: repeat(auto-fit, minmax(240px, 1fr)); }`
- `.grid-bento { display: grid; grid-template-columns: 2fr 1fr; }`
- `.settings-grid { display: grid; ... }`

When grid is disabled, `display: grid` is an **invalid value** and is dropped. Divs fall back to **`display: block`**. Cards stack vertically, the 2/1 bento collapses, `gap`/`fr` tracks no longer apply as a grid. Flex still works (`display: flex` is not gated), so the shell (sidebar + main) can look “sort of OK” while the inner dashboard looks broken.

**Verdict:** This is **your implementation gap** against Servo’s defaults (Servo ships grid behind a pref; you must enable it for desktop UI). Not a bug inside Servo’s grid algorithm — grid never runs.

**Fix direction:** before `build()`:

```rust
let mut prefs = Preferences::default();
prefs.layout_grid_enabled = true;
// strongly recommended for your UI:
prefs.layout_variable_fonts_enabled = true;
// prefs.viewport_meta_enabled = true; // if you rely on meta viewport
ServoBuilder::default()
    .preferences(prefs)
    .event_loop_waker(...)
    .build();
```

---

## Root cause #2: window size is **physical**, config is **logical**

```76:81:crates/ferrum-core/src/app_process.rs
fn attrs_from_config(cfg: &WindowConfig) -> WindowAttributes {
    let attrs = Window::default_attributes().with_title(&cfg.title);
    let attrs = if cfg.width > 0.0 && cfg.height > 0.0 {
        attrs.with_inner_size(PhysicalSize::new(cfg.width as u32, cfg.height as u32))
```

Config (`ferrum.config.json`): `"width": 1024, "height": 768` — in every desktop toolkit (Tauri, Electron, winit docs) that almost always means **logical / CSS-like** pixels.

You pass them as **`PhysicalSize`**. Then:

```1624:1626:crates/ferrum-core/src/app_process.rs
        let webview = WebViewBuilder::new(&servo, rendering_context.clone())
            .url(parsed_url)
            .hidpi_scale_factor(Scale::new(window.scale_factor() as f32))
```

Servo computes CSS viewport as roughly:

`css_size = physical_size / hidpi_scale_factor`

So on a 2× display:

| | Physical window | CSS viewport |
|--|-----------------|--------------|
| Intended (logical 1024×768) | 2048×1536 | **1024×768** |
| What you do | 1024×768 | **512×384** |

Your own responsive CSS then kicks in:

```css
@media (max-width: 768px) {
  .sidebar { position: absolute; left: -280px; ... }
  .grid-bento { grid-template-columns: 1fr; }
  ...
}
```

Browser at ~1024+ CSS px: desktop layout.  
Ferrum on HiDPI with physical 1024: **mobile layout** (hidden sidebar, single column) even before grid prefs.

`window_state` stores `inner_size()` physical pixels and restores them the same way — so the mistake can persist across launches.

**Verdict:** **your implementation**, not Servo. Servo’s minimal example also uses physical sizes correctly *after* the OS window exists; the bug is treating config numbers as physical.

**Fix direction:** use `LogicalSize::new(cfg.width, cfg.height)` (or `dpi::LogicalSize`), then read `window.inner_size()` (physical) for `WindowRenderingContext` / `webview.resize`.

---

## Root cause #3: scale factor is set once, never updated

On create you set HiDPI correctly. On change you only notify JS:

```1759:1767:crates/ferrum-core/src/app_process.rs
            WinitWindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.emit_window_event(
                    &label,
                    WindowEventKind::ScaleFactorChanged,
                    Some(serde_json::json!({
                        "scale_factor": scale_factor,
                    })),
                );
            }
```

Servo exposes `WebView::set_hidpi_scale_factor` (used by layout for CSS px ↔ device px). You never call it.

If the user moves the window between monitors, or the compositor reports a late scale, CSS layout and hit-testing drift from the browser.

**Verdict:** **your implementation**.

---

## Root cause #4: the page is “browser-grade”; Servo is not Chromium

`ui/index.html` is a premium dashboard, not a Servo-safe subset:

| Feature in your UI | Browser | Servo 0.3 path |
|--------------------|---------|----------------|
| CSS Grid + `auto-fit` / `fr` | Yes | **Off by default** (above) |
| Flex + `gap` | Yes | Flex yes; gap implemented in layout |
| Google Fonts **Inter** (variable) | Yes | Variable fonts **off** by default |
| Font Awesome 6 CDN icons | Yes | Needs HTTPS + `@font-face`; metrics differ if font fails |
| Chart.js canvas | Yes | Canvas 2D exists; incomplete vs Chrome; page even has offline fallback |
| `backdrop-filter` / glass titlebar | Yes | Property exists; paint quality often weaker / incomplete |
| `dialog` + `::backdrop` | Yes | Element exists; polish differs |
| `scroll-behavior: smooth` | Yes | **Not in** your stylo property dump |
| External HTTPS CDNs | Yes | Works if TLS roots OK; CSP can still block |
| Full Chromium UA + fonts | System | Servo UA stylesheet + system fonts only as fallback |

Even with grid enabled, **pixel-perfect** match to Chrome is not realistic: text metrics, antialiasing, default form controls, shadow/filter stacks, and JS APIs differ.

**Verdict:** **Servo engine limits** + **UI written for Chrome**.

---

## Root cause #5: chrome / resources / policy (secondary but visible)

### Double chrome
Config has `"decorations": true` **and** the page draws a 32px custom titlebar + `body { padding-top: 32px }`. Browser file open has no OS chrome mismatch like that. You get OS titlebar + fake glass bar → different usable content box.

### CSP + CDNs
`ferrum.config.json` injects CSP on every asset response. It allows some CDNs for script/style/font, but anything not listed is blocked. Chart.js is allowed on `script-src`; connect/font mistakes still cause “missing chunks” of UI. Browser without that CSP loads everything.

### Navigation allowlist
`request_navigation` only auto-allows `http://127.0.0.1` and `about:`. Subresource loads are separate from top-level navigation, so CDNs can still load as subresources — but top-level nav to external URLs is denied. That is intentional security, not layout — unless something reloads via full navigation.

### Asset URL vs “open in browser”
App loads `http://127.0.0.1:PORT/t/<token>/index.html`. Browser may open `file://.../ui/index.html` or the same URL. Same HTML, different origin/CSP/base URL can change relative loads and fonts.

---

## What is *not* the main problem

- **Not** missing paint loop: you `paint()` + `present()` on redraw; `notify_new_frame_ready` requests redraws.
- **Not** SHM softbuffer path: comments correctly say direct `WindowRenderingContext`.
- **Not** “you reimplemented CSS layout wrong”: you didn’t reimplement layout; you under-configured Servo and sized the viewport wrong.
- Resize coalescing (`pending_resize` → `webview.resize`) matches Servo’s own example shape; fine for layout correctness.

---

## Decision matrix: Servo vs your code

| Symptom | Likely cause | Owner |
|---------|--------------|--------|
| Stat cards / bento not in columns; everything stacked | `layout_grid_enabled: false` | **Your embed** (must enable pref) |
| Looks like “mobile” (sidebar gone, narrow columns) | Physical 1024×768 + HiDPI → CSS &lt; 768px | **Your embed** |
| Text too small/large vs browser | HiDPI set once / physical size | **Your embed** |
| Wrong after monitor move | No `set_hidpi_scale_factor` | **Your embed** |
| Missing icons / Inter font | CDN + variable fonts off + fallback fonts | **Both** |
| Glass blur weaker | `backdrop-filter` incomplete | **Servo** |
| Charts missing | Chart.js / canvas / offline | **Both** |
| Extra top bar | Custom titlebar + decorations | **Your UI/config** |
| Grid works but still not pixel-identical | Engine + fonts + UA | **Servo limits** |

---

## Causal chain (what you see)

```text
UI uses display:grid + auto-fit + fr
        │
        ▼
Servo defaults: layout_grid_enabled = false
Ferrum: ServoBuilder::default() — no prefs
        │
        ▼
display:grid ignored → block flow → stacked “broken” dashboard

AND (on HiDPI)

config 1024×768 as PhysicalSize
        │
        ▼
CSS viewport ≈ 512×384
        │
        ▼
@media (max-width: 768px) mobile rules fire
        │
        ▼
sidebar hidden, single-column, “totally different” from browser
```

---

## Bottom line

1. **Main layout difference is not “Servo can’t do CSS”.** Flex is on; grid **is implemented** but **gated off by default**, and **your app never enables it**.
2. **Second major difference is DPI:** config sizes as physical pixels + scale factor, so CSS layout width is wrong and responsive rules fire incorrectly.
3. **Third is content fidelity:** CDN fonts/icons, variable fonts pref, glass effects, Chart.js — browser wins by default.
4. So: **not pure Servo bug, not pure “your CSS is wrong”** — it is **incomplete Servo configuration and viewport embedding**, on top of **Servo ≠ Chrome**.

If you only fix two things, fix these first:

1. Enable `layout_grid_enabled` (and preferably variable fonts) via `ServoBuilder::preferences`.
2. Create windows with **logical** size; keep Servo resize/surface on **physical** size; call `set_hidpi_scale_factor` on scale changes.

After that, remaining differences are mostly engine polish and self-hosted assets (bundle Font Awesome / Inter locally).
