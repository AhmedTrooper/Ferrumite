// Dispatches sandbox initialization to OS-specific implementations to ensure platform-native isolation.
//
// P-03: `apply_sandbox` now returns a structured [`SandboxOutcome`] rather
// than a bare `Result`, so the helper and Main can both produce a runtime
// attestation (Applied / Skipped / Failed / UnsupportedPlatform) instead of
// only logging "sandbox apply succeeded/failed". Main uses this for the
// `SandboxAttestation` IPC report; the helper uses it for the structured
// boot log line. No binary `Result` is lost — `SandboxOutcome::is_ok()`
// mirrors the previous `Ok`/`Err` distinction.

pub mod linux;
pub mod macos;
pub mod windows;

/// Enumerates failure modes to provide granular diagnostics when sandbox initialization fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxError {
    UnimplementedPlatform,
    NamespaceCreationFailed,
    SeccompFilterFailed,
    ChrootFailed,
    DropPrivilegesFailed,
}

impl std::fmt::Display for SandboxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let msg = match self {
            Self::UnimplementedPlatform => "platform not implemented",
            Self::NamespaceCreationFailed => "namespace creation failed (missing CLONE_* caps?)",
            Self::SeccompFilterFailed => "seccomp BPF install failed",
            Self::ChrootFailed => "chroot failed",
            Self::DropPrivilegesFailed => "drop privileges failed",
        };
        f.write_str(msg)
    }
}

impl std::error::Error for SandboxError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxProfile {
    Renderer,
    Gpu,
    PluginBroker,
    PluginWorker,
}

impl std::fmt::Display for SandboxProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Renderer => "renderer",
            Self::Gpu => "gpu",
            Self::PluginBroker => "plugin-broker",
            Self::PluginWorker => "plugin-worker",
        })
    }
}

/// P-03 structured boot diagnostic. The helper checks `is_ok()` to decide
/// whether to abort (strict policy); Main reads the `kind` to record
/// the runtime attestation. `Skipped` is the only outcome where the
/// process is intentionally allowed to continue: the user opted out
/// via `FERRUMITE_SKIP_SANDBOX=1` (dev only) or set
/// `"sandbox": "off"` / `"best_effort"` in ferrum.config.json.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxOutcome {
    pub profile: SandboxProfile,
    pub kind: SandboxOutcomeKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxOutcomeKind {
    /// Kernel-level profile installed. This is the only state where
    /// "kernel isolation" claims in docs/marketing are honest.
    Applied,
    /// `FERRUMITE_SKIP_SANDBOX=1` was set, or `SandboxPolicy::Off`,
    /// or `apply_sandbox` returned "platform not implemented".
    Skipped { reason: String },
    /// Backend returned a [`SandboxError`]. Under `SandboxPolicy::Strict`
    /// the helper aborts boot; under `BestEffort` it continues.
    Failed { error: SandboxError },
    /// Kernel sandbox isn't implemented for this platform (e.g. BSD,
    /// unknown unix). Treat as `Skipped` for boot purposes.
    UnsupportedPlatform,
}

impl SandboxOutcome {
    /// Mirrors the pre-P-03 `Result` semantics.
    pub fn is_ok(&self) -> bool {
        matches!(self.kind, SandboxOutcomeKind::Applied)
    }

    /// One-line summary suitable for boot logs.
    pub fn summary(&self) -> String {
        match &self.kind {
            SandboxOutcomeKind::Applied => format!("applied ({})", self.profile),
            SandboxOutcomeKind::Skipped { reason } => {
                format!("skipped ({}) [{}]", self.profile, reason)
            }
            SandboxOutcomeKind::Failed { error } => {
                format!("failed ({}) [{}]", self.profile, error)
            }
            SandboxOutcomeKind::UnsupportedPlatform => {
                format!("unsupported_platform ({})", self.profile)
            }
        }
    }
}

/// Apply the kernel sandbox for `profile`. P-03: returns a structured
/// outcome instead of `Result<(), SandboxError>`. The helper still owns
/// the strict-vs-best-effort policy decision; this function only
/// reports what happened.
pub fn apply_sandbox(profile: SandboxProfile) -> SandboxOutcome {
    #[cfg(target_os = "linux")]
    {
        match unsafe { linux::apply_linux_sandbox(profile) } {
            Ok(()) => SandboxOutcome {
                profile,
                kind: SandboxOutcomeKind::Applied,
            },
            Err(error) => SandboxOutcome {
                profile,
                kind: SandboxOutcomeKind::Failed { error },
            },
        }
    }
    #[cfg(target_os = "macos")]
    {
        match unsafe { macos::enforce_macos_sandbox(profile) } {
            Ok(()) => SandboxOutcome {
                profile,
                kind: SandboxOutcomeKind::Applied,
            },
            Err(error) => SandboxOutcome {
                profile,
                kind: SandboxOutcomeKind::Failed { error },
            },
        }
    }
    #[cfg(target_os = "windows")]
    {
        match unsafe { windows::enforce_windows_sandbox(profile) } {
            Ok(()) => SandboxOutcome {
                profile,
                kind: SandboxOutcomeKind::Applied,
            },
            Err(error) => SandboxOutcome {
                profile,
                kind: SandboxOutcomeKind::Failed { error },
            },
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = profile;
        SandboxOutcome {
            profile,
            kind: SandboxOutcomeKind::UnsupportedPlatform,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(kind: SandboxOutcomeKind) -> SandboxOutcome {
        SandboxOutcome {
            profile: SandboxProfile::Renderer,
            kind,
        }
    }

    #[test]
    fn is_ok_only_for_applied() {
        assert!(outcome(SandboxOutcomeKind::Applied).is_ok());
        assert!(!outcome(SandboxOutcomeKind::Skipped { reason: "x".into() }).is_ok());
        assert!(
            !outcome(SandboxOutcomeKind::Failed {
                error: SandboxError::NamespaceCreationFailed,
            })
            .is_ok()
        );
        assert!(!outcome(SandboxOutcomeKind::UnsupportedPlatform).is_ok());
    }

    #[test]
    fn summary_includes_profile_and_kind() {
        let s = outcome(SandboxOutcomeKind::Applied).summary();
        assert!(s.contains("applied"), "summary: {s}");
        assert!(s.contains("renderer"), "summary: {s}");

        let s = outcome(SandboxOutcomeKind::Skipped {
            reason: "user opt-out".into(),
        })
        .summary();
        assert!(s.contains("skipped"), "summary: {s}");
        assert!(s.contains("user opt-out"), "summary: {s}");

        let s = outcome(SandboxOutcomeKind::Failed {
            error: SandboxError::SeccompFilterFailed,
        })
        .summary();
        assert!(s.contains("failed"), "summary: {s}");
        assert!(s.contains("seccomp"), "summary: {s}");
    }

    #[test]
    fn sandbox_error_display_is_actionable() {
        assert_eq!(
            SandboxError::NamespaceCreationFailed.to_string(),
            "namespace creation failed (missing CLONE_* caps?)"
        );
        assert_eq!(
            SandboxError::SeccompFilterFailed.to_string(),
            "seccomp BPF install failed"
        );
    }
}
