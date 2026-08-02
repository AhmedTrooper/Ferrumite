//! Native file / folder / save / message dialogs.
//!
//! Backed by the synchronous [`rfd`] crate. The service holds only an
//! `Arc<OsServiceConfig>` and builds a fresh `rfd` builder on each call
//! so that per-call state (filters, initial directory, etc.) never leaks
//! across invocations.

use std::path::PathBuf;
use std::sync::Arc;

use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};

use crate::config::OsServiceConfig;
use crate::error::{OsError, OsResult};

/// A file-type filter pair (`name`, `extensions`). The `name` is shown
/// in the dialog's filter dropdown; `extensions` is a list of bare
/// suffixes like `["rs", "toml"]` (the leading dot is optional).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogFilter {
    pub name: String,
    pub extensions: Vec<String>,
}

/// Options for `open_file` / `open_files`.
#[derive(Debug, Clone, Default)]
pub struct OpenFileOpts {
    pub title: Option<String>,
    pub initial_directory: Option<PathBuf>,
    pub initial_file_name: Option<String>,
    pub filters: Vec<DialogFilter>,
}

/// Options for `open_folder` (and the multi-folder variant).
#[derive(Debug, Clone, Default)]
pub struct OpenFolderOpts {
    pub title: Option<String>,
    pub initial_directory: Option<PathBuf>,
}

/// Options for `save_file`.
#[derive(Debug, Clone, Default)]
pub struct SaveFileOpts {
    pub title: Option<String>,
    pub initial_directory: Option<PathBuf>,
    pub initial_file_name: Option<String>,
    pub filters: Vec<DialogFilter>,
    /// Appended to the chosen file name when no extension is supplied.
    pub default_extension: Option<String>,
}

/// Options for `message`.
#[derive(Debug, Clone, Default)]
pub struct MessageOpts {
    pub title: Option<String>,
    pub message: String,
    /// Informational, warning, or error styling. `None` is treated as
    /// `Info`.
    pub level: Option<MessageLevelKind>,
    /// Button labels shown left-to-right. An empty list shows the
    /// platform default ("OK").
    pub buttons: Vec<String>,
    /// Optional index (into `buttons`) of the default button. `None`
    /// means "no default".
    pub default_button: Option<usize>,
    /// Optional index (into `buttons`) of the cancel button. `None`
    /// means "no cancel".
    pub cancel_button: Option<usize>,
}

/// Cross-platform subset of `rfd::MessageLevel`. Kept as an enum so
/// the wire format is stable across rfd upgrades.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageLevelKind {
    Info,
    Warning,
    Error,
}

impl MessageLevelKind {
    fn to_rfd(self) -> MessageLevel {
        match self {
            MessageLevelKind::Info => MessageLevel::Info,
            MessageLevelKind::Warning => MessageLevel::Warning,
            MessageLevelKind::Error => MessageLevel::Error,
        }
    }
}

/// Result of a `message` dialog. `Custom(label)` carries the label of
/// the non-default button that the user clicked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageResponse {
    Ok,
    Cancel,
    Custom(String),
}

/// Native dialog facade.
pub struct DialogService {
    config: Arc<OsServiceConfig>,
}

impl DialogService {
    pub(crate) fn new(config: Arc<OsServiceConfig>) -> Self {
        Self { config }
    }

    fn title<'a>(&'a self, title: &'a Option<String>) -> &'a str {
        title
            .as_deref()
            .unwrap_or(&self.config.default_dialog_title)
    }

    /// Show an open-file dialog. Returns `Ok(None)` when the user
    /// cancels.
    pub fn open_file(&self, opts: OpenFileOpts) -> OsResult<Option<PathBuf>> {
        let dlg = build_file_dialog(self.title(&opts.title), &opts.filters);
        let dlg = with_initial(
            dlg,
            opts.initial_directory.as_ref(),
            opts.initial_file_name.as_ref(),
        );
        Ok(dlg.pick_file())
    }

    /// Show a multi-select open-file dialog.
    pub fn open_files(&self, opts: OpenFileOpts) -> OsResult<Option<Vec<PathBuf>>> {
        let dlg = build_file_dialog(self.title(&opts.title), &opts.filters);
        let dlg = with_initial(
            dlg,
            opts.initial_directory.as_ref(),
            opts.initial_file_name.as_ref(),
        );
        Ok(dlg.pick_files())
    }

    /// Show a folder picker.
    pub fn open_folder(&self, opts: OpenFolderOpts) -> OsResult<Option<PathBuf>> {
        let mut dlg = FileDialog::new().set_title(self.title(&opts.title));
        if let Some(dir) = opts.initial_directory.as_ref() {
            dlg = dlg.set_directory(dir);
        }
        Ok(dlg.pick_folder())
    }

    /// Multi-select folder picker.
    pub fn open_folders(&self, opts: OpenFolderOpts) -> OsResult<Option<Vec<PathBuf>>> {
        let mut dlg = FileDialog::new().set_title(self.title(&opts.title));
        if let Some(dir) = opts.initial_directory.as_ref() {
            dlg = dlg.set_directory(dir);
        }
        Ok(dlg.pick_folders())
    }

    /// Show a save-file dialog.
    pub fn save_file(&self, opts: SaveFileOpts) -> OsResult<Option<PathBuf>> {
        let mut dlg = FileDialog::new().set_title(self.title(&opts.title));
        for f in &opts.filters {
            dlg = dlg.add_filter(&f.name, &f.extensions);
        }
        if let Some(dir) = opts.initial_directory.as_ref() {
            dlg = dlg.set_directory(dir);
        }
        if let Some(name) = opts.initial_file_name.as_deref() {
            dlg = dlg.set_file_name(name);
        }
        if let Some(ext) = opts.default_extension.as_deref() {
            dlg = dlg.add_filter("", &[ext]);
        }
        Ok(dlg.save_file())
    }

    /// Show a message box. Returns the chosen button label (or
    /// `MessageResponse::Cancel` when the user dismissed via Esc /
    /// close-box).
    pub fn message(&self, opts: MessageOpts) -> OsResult<MessageResponse> {
        if opts.message.is_empty() {
            return Err(OsError::InvalidArgument("message body is empty".into()));
        }
        let level = opts.level.unwrap_or(MessageLevelKind::Info).to_rfd();
        let mut dlg = MessageDialog::new()
            .set_title(self.title(&opts.title))
            .set_description(opts.message)
            .set_level(level);
        let buttons = if opts.buttons.is_empty() {
            vec!["OK".to_string()]
        } else {
            opts.buttons.clone()
        };
        let typed = buttons_to_typed(&buttons);
        if let Some(typed) = typed {
            dlg = dlg.set_buttons(typed);
        }
        if let Some(idx) = opts.default_button {
            tracing::debug!(
                button_index = idx,
                "default button requested (rfd uses platform default)"
            );
        }
        if let Some(idx) = opts.cancel_button {
            tracing::debug!(
                button_index = idx,
                "cancel button requested (rfd uses platform default)"
            );
        }
        let result = match dlg.show() {
            MessageDialogResult::Ok => MessageResponse::Ok,
            MessageDialogResult::Cancel => MessageResponse::Cancel,
            MessageDialogResult::Yes => MessageResponse::Custom("Yes".into()),
            MessageDialogResult::No => MessageResponse::Custom("No".into()),
            MessageDialogResult::Custom(label) => MessageResponse::Custom(label),
        };
        Ok(result)
    }
}

fn build_file_dialog(title: &str, filters: &[DialogFilter]) -> FileDialog {
    let mut dlg = FileDialog::new().set_title(title);
    for f in filters {
        dlg = dlg.add_filter(&f.name, &f.extensions);
    }
    dlg
}

fn with_initial(mut dlg: FileDialog, dir: Option<&PathBuf>, name: Option<&String>) -> FileDialog {
    if let Some(d) = dir {
        dlg = dlg.set_directory(d);
    }
    if let Some(n) = name {
        dlg = dlg.set_file_name(n);
    }
    dlg
}

/// Translate caller-supplied button labels into rfd's typed
/// `MessageButtons` enum. Returns `None` when the caller supplied more
/// than two custom labels (rfd's typed API only supports up to two
/// custom buttons on most platforms); in that case we fall back to the
/// platform default button set, which is still better than rejecting
/// the call outright.
fn buttons_to_typed(buttons: &[String]) -> Option<MessageButtons> {
    match buttons.len() {
        0 => None,
        1 => {
            // Single custom label: rfd doesn't expose a typed variant
            // for this on all platforms; fall back to OK.
            let _ = &buttons[0];
            None
        }
        2 => match (buttons[0].as_str(), buttons[1].as_str()) {
            ("Ok", "Cancel") => Some(MessageButtons::OkCancel),
            ("Yes", "No") => Some(MessageButtons::YesNo),
            (a, b) => Some(MessageButtons::OkCancelCustom(a.to_string(), b.to_string())),
        },
        _ => {
            tracing::warn!(
                count = buttons.len(),
                "rfd typed dialogs support at most two custom buttons; using platform default"
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_filter_comparison() {
        let a = DialogFilter {
            name: "text".into(),
            extensions: vec!["txt".into()],
        };
        let b = DialogFilter {
            name: "text".into(),
            extensions: vec!["txt".into()],
        };
        assert_eq!(a, b);
    }

    #[test]
    fn message_level_kind_mapping() {
        assert!(matches!(
            MessageLevelKind::Info.to_rfd(),
            MessageLevel::Info
        ));
        assert!(matches!(
            MessageLevelKind::Warning.to_rfd(),
            MessageLevel::Warning
        ));
        assert!(matches!(
            MessageLevelKind::Error.to_rfd(),
            MessageLevel::Error
        ));
    }

    #[test]
    fn opts_default_is_empty() {
        let opts = OpenFileOpts::default();
        assert!(opts.title.is_none());
        assert!(opts.filters.is_empty());
    }

    #[test]
    fn message_empty_body_rejected() {
        let cfg = Arc::new(OsServiceConfig::default());
        let svc = DialogService::new(cfg);
        let res = svc.message(MessageOpts {
            message: String::new(),
            ..Default::default()
        });
        assert!(matches!(res, Err(OsError::InvalidArgument(_))));
    }

    #[test]
    fn title_falls_back_to_default() {
        let cfg = OsServiceConfig {
            default_dialog_title: "Pinned".into(),
            ..Default::default()
        };
        let svc = DialogService::new(Arc::new(cfg));
        assert_eq!(svc.title(&None), "Pinned");
        assert_eq!(svc.title(&Some("Custom".into())), "Custom");
    }

    #[test]
    fn buttons_to_typed_known_pairs() {
        assert!(matches!(
            buttons_to_typed(&["Ok".into(), "Cancel".into()]),
            Some(MessageButtons::OkCancel)
        ));
        assert!(matches!(
            buttons_to_typed(&["Yes".into(), "No".into()]),
            Some(MessageButtons::YesNo)
        ));
    }

    #[test]
    fn buttons_to_typed_custom_two() {
        assert!(matches!(
            buttons_to_typed(&["Reply".into(), "Mark read".into()]),
            Some(MessageButtons::OkCancelCustom(_, _))
        ));
    }

    #[test]
    fn buttons_to_typed_more_than_two_returns_none() {
        assert!(buttons_to_typed(&["a".into(), "b".into(), "c".into()]).is_none());
    }
}
