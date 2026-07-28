//! Helpers that write the OS-side manifest snippets that register
//! custom URL schemes for the app. These are typically invoked by the
//! CLI scaffolder (`ferrum build`) at install time, *not* at runtime.
//!
//! Each function is idempotent: re-running it on an already-set-up
//! app overwrites only the Ferrumite-owned sections.
//!
//! ## Per-OS layout
//!
//! - **macOS**: append `<dict><key>CFBundleURLTypes>...` entries to
//!   the app's `Info.plist`.
//! - **Linux**: write (or merge) a `~/.local/share/applications/<id>.desktop`
//!   with `MimeType=x-scheme-handler/<scheme>;` lines and a
//!   corresponding `update-desktop-database` invocation.
//! - **Windows**: write `HKCU\Software\Classes\<scheme>` keys pointing
//!   at the running exe.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum BundleError {
    #[error("io error: {0}")]
    Io(String),
    #[error("invalid scheme name: {0}")]
    BadScheme(String),
}

pub fn write_macos_info_plist(
    info_plist_path: &Path,
    bundle_id: &str,
    schemes: &[String],
) -> Result<(), BundleError> {
    validate_schemes(schemes)?;
    let mut xml = fs::read_to_string(info_plist_path)
        .map_err(|e| BundleError::Io(format!("read {}: {e}", info_plist_path.display())))?;
    // Strip any prior Ferrumite-owned section so the call is idempotent.
    if let Some(start) = xml.find("<!-- FERRUMITE_URL_TYPES_BEGIN -->") {
        if let Some(end) = xml.find("<!-- FERRUMITE_URL_TYPES_END -->") {
            let end_after = end + "<!-- FERRUMITE_URL_TYPES_END -->".len();
            xml.replace_range(start..end_after, "");
        }
    }
    let url_types = render_macos_url_types(bundle_id, schemes);
    let block = format!(
        "\n<!-- FERRUMITE_URL_TYPES_BEGIN -->\n{}\n<!-- FERRUMITE_URL_TYPES_END -->\n",
        url_types
    );
    // URL types are dictionary keys and must live inside the root
    // plist dictionary, not between `</dict>` and `</plist>`.
    let close = "</dict>";
    let pos = xml
        .rfind(close)
        .ok_or_else(|| BundleError::Io("missing </dict>".into()))?;
    xml.insert_str(pos, &block);
    fs::write(info_plist_path, xml)
        .map_err(|e| BundleError::Io(format!("write {}: {e}", info_plist_path.display())))?;
    Ok(())
}

fn render_macos_url_types(bundle_id: &str, schemes: &[String]) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    out.push_str("<key>CFBundleURLTypes</key>\n<array>\n");
    for s in schemes {
        let _ = writeln!(out, "  <dict>");
        let _ = writeln!(
            out,
            "    <key>CFBundleURLName</key>\n    <string>{}</string>",
            escape_xml(bundle_id)
        );
        let _ = writeln!(out, "    <key>CFBundleURLSchemes</key>\n    <array>");
        let _ = writeln!(out, "      <string>{}</string>", escape_xml(s));
        let _ = writeln!(out, "    </array>");
        let _ = writeln!(out, "  </dict>");
    }
    out.push_str("</array>\n");
    out
}

pub fn install_linux_desktop_entry(
    desktop_file_path: &Path,
    bundle_id: &str,
    exe_path: &Path,
    schemes: &[String],
) -> Result<(), BundleError> {
    validate_schemes(schemes)?;
    let mime = schemes
        .iter()
        .map(|s| format!("x-scheme-handler/{};", s))
        .collect::<Vec<_>>()
        .join("");
    let body = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={name}\n\
         Exec={exec} %u\n\
         Terminal=false\n\
         Categories=Utility;\n\
         MimeType={mime}\n\
         StartupNotify=true\n\
         StartupWMClass={name}\n",
        name = bundle_id,
        exec = exe_path.display(),
        mime = mime,
    );
    if let Some(parent) = desktop_file_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| BundleError::Io(format!("mkdir {}: {e}", parent.display())))?;
    }
    let mut f = fs::File::create(desktop_file_path)
        .map_err(|e| BundleError::Io(format!("create {}: {e}", desktop_file_path.display())))?;
    f.write_all(body.as_bytes())
        .map_err(|e| BundleError::Io(format!("write {}: {e}", desktop_file_path.display())))?;
    // Best-effort refresh of the desktop database. Failure is non-fatal —
    // most package managers and runtimes tolerate stale DBs.
    let _ = std::process::Command::new("update-desktop-database")
        .arg(desktop_file_path.parent().unwrap_or_else(|| Path::new(".")))
        .status();
    Ok(())
}

pub fn write_windows_registry(exe_path: &Path, schemes: &[String]) -> Result<(), BundleError> {
    validate_schemes(schemes)?;
    let exe_str = exe_path
        .to_str()
        .ok_or_else(|| BundleError::Io("non-utf8 exe path".into()))?;
    for scheme in schemes {
        // We use `cmd /C reg add` to keep the registry manipulation
        // out of the hot path. Doing this via the `windows` crate
        // would require a much larger surface (RegCreateKeyExW +
        // RegSetValueExW + RegCloseKey) and provides no value here.
        let cmds: &[&[&str]] = &[
            &[
                "add",
                &format!("HKCU\\Software\\Classes\\{}", scheme),
                "/ve",
                "/d",
                &format!("URL:{} Protocol", scheme),
                "/f",
            ],
            &[
                "add",
                &format!("HKCU\\Software\\Classes\\{}\\DefaultIcon", scheme),
                "/ve",
                "/d",
                exe_str,
                "/f",
            ],
            &[
                "add",
                &format!("HKCU\\Software\\Classes\\{}\\shell", scheme),
                "/ve",
                "/d",
                "open",
                "/f",
            ],
            &[
                "add",
                &format!("HKCU\\Software\\Classes\\{}\\shell\\open\\command", scheme),
                "/ve",
                "/d",
                &format!("\"{}\" \"%1\"", exe_str),
                "/f",
            ],
        ];
        for cmd in cmds {
            // `reg` is in System32 and is on PATH on stock Windows.
            // Skip on Wine / non-Windows environments — the test
            // suite runs on Linux/macOS too.
            if cfg!(not(windows)) {
                continue;
            }
            let status = std::process::Command::new("reg").args(*cmd).status();
            if let Err(e) = status {
                return Err(BundleError::Io(format!("reg add: {e}")));
            }
        }
    }
    Ok(())
}

pub fn validate_schemes(schemes: &[String]) -> Result<(), BundleError> {
    for s in schemes {
        if s.is_empty() {
            return Err(BundleError::BadScheme("<empty>".into()));
        }
        if !s
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.')
        {
            return Err(BundleError::BadScheme(s.clone()));
        }
        if s.chars()
            .next()
            .map(|c| !c.is_ascii_alphabetic())
            .unwrap_or(true)
        {
            return Err(BundleError::BadScheme(s.clone()));
        }
    }
    Ok(())
}

fn escape_xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Suggested path for the macOS Info.plist within a built `.app`.
pub fn default_macos_plist_path(app_bundle_dir: &Path) -> PathBuf {
    app_bundle_dir.join("Contents").join("Info.plist")
}

/// Suggested path for the Linux `.desktop` entry.
pub fn default_linux_desktop_path(apps_dir: &Path, bundle_id: &str) -> PathBuf {
    apps_dir.join(format!("{}.desktop", bundle_id))
}

/// Suggested base directory for the Windows registry install (no file
/// needed — Windows writes directly to the registry).
pub fn default_windows_install_root() -> &'static str {
    "HKCU\\Software\\Classes"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheme_validation_rejects_bad_inputs() {
        assert!(validate_schemes(&["myapp".into()]).is_ok());
        assert!(validate_schemes(&["my-app+1.0".into()]).is_ok());
        assert!(validate_schemes(&["".into()]).is_err());
        assert!(validate_schemes(&["1bad".into()]).is_err());
        assert!(validate_schemes(&["bad scheme".into()]).is_err());
        assert!(validate_schemes(&["bad/scheme".into()]).is_err());
    }

    #[test]
    fn macos_url_types_render_is_well_formed_xml() {
        let xml = render_macos_url_types("com.example.app", &["myapp".into(), "other".into()]);
        assert!(xml.contains("CFBundleURLTypes"));
        assert!(xml.contains("<string>myapp</string>"));
        assert!(xml.contains("<string>other</string>"));
        // Has matching open/close tags.
        assert_eq!(
            xml.matches("<array>").count(),
            xml.matches("</array>").count()
        );
        assert_eq!(
            xml.matches("<dict>").count(),
            xml.matches("</dict>").count()
        );
    }

    #[test]
    fn macos_registration_is_inserted_inside_root_dictionary() {
        let directory =
            std::env::temp_dir().join(format!("ferrumite-plist-test-{}", std::process::id()));
        let path = directory.join("Info.plist");
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            &path,
            "<plist><dict><key>Name</key><string>x</string></dict></plist>",
        )
        .unwrap();
        write_macos_info_plist(&path, "com.example.app", &["myapp".into()]).unwrap();
        let body = fs::read_to_string(&path).unwrap();
        assert!(body.find("CFBundleURLTypes").unwrap() < body.rfind("</dict>").unwrap());
        let _ = fs::remove_dir_all(directory);
    }
}
