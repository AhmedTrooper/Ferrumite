// Inside /crates/ferrum-plugin-api/src/event.rs

// using non_exhaustive here so we can add new system events later without breaking plugin compilation
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AppEvent {
    WindowResized { width: u32, height: u32 },
    ThemeChanged { is_dark: bool },
    LifecycleSuspended,
}
