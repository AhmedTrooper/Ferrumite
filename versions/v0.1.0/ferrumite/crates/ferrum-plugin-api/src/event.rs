// Inside /crates/ferrum-plugin-api/src/event.rs

/// Structural collection of high-frequency system hooks mapped across process boundaries.
/// Edits or additions to this type will never break compilation due to the #[non_exhaustive] flag wrapper.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AppEvent {
    WindowResized { width: u32, height: u32 },
    ThemeChanged { is_dark: bool },
    LifecycleSuspended,
}
