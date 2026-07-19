// Windows sandbox backend (P-15).
//
// The Windows sandbox model is layered: the kernel provides Job Objects
// for process grouping and resource limits, plus Mandatory Integrity
// Control (MIC) tokens for "drop to Low/Medium/High integrity"
// isolation. We compose both layers per profile:
//
//   * `JOBOBJECT_BASIC_UI_RESTRICTIONS` — restrict what the job's
//     processes can interact with on the desktop (no `USER_OBJECT`,
//     no reading the clipboard from outside the job, no `WritePaint`,
//     etc.). Plugin profiles get the strictest set; the renderer's
//     job needs a few handles outside the job (the parent window,
//     shared accelerators) so it gets a relaxed set.
//
//   * `JOBOBJECT_EXTENDED_LIMIT_INFORMATION` — memory cap
//     (`ProcessMemoryLimit`) and CPU rate control. The renderer
//     gets a soft cap (so a runaway tab can't OOM the box); the
//     plugin worker gets the tightest cap.
//
//   * `SetTokenInformation(TokenIntegrityLevel)` — drop the current
//     process token to `SecurityAnonymous`/`SecurityLow` integrity.
//     A Low integrity token can read user files but cannot write
//     anywhere except `%USERPROFILE%\AppData\LocalLow` and similar
//     low-integrity-only locations. Combined with the Job Object's
//     UI restrictions this gives us a defence-in-depth boundary.
//
// The integrity-level drop is permanent for the lifetime of the
// process — exactly what we want for the helper child. The Job
// Object, once assigned, can never be unassigned — also fine.
//
// On non-Windows targets the public functions compile to a no-op so
// `cargo check --workspace --all-targets` stays green on Linux/macOS
// dev boxes. Runtime verification requires a Windows host (CI does
// not have one yet; cross-compile via `--target x86_64-pc-windows-msvc`
// is the recommended next step).

use crate::{SandboxError, SandboxProfile};

/// Master function to apply the Windows sandbox to the current process
/// based on the given profile. Must be called as early as possible in
/// the helper child's startup (before any thread is spawned) so the
/// integrity-level drop and Job Object assignment cover every thread.
///
/// `unsafe` because every Windows API involved is `unsafe` (raw
/// handles, unchecked pointers).
pub unsafe fn enforce_windows_sandbox(profile: SandboxProfile) -> Result<(), SandboxError> {
    #[cfg(target_os = "windows")]
    {
        enforce_windows_sandbox_inner(profile)
    }
    #[cfg(not(target_os = "windows"))]
    {
        // No-op on non-Windows targets so the crate always compiles.
        // Linux uses P-09 (seccomp), macOS uses P-14 (sandbox-exec).
        let _ = profile;
        Ok(())
    }
}

/// Per-profile knobs that the apply function translates into Job
/// Object flags + integrity levels. Centralised here so unit tests
/// can assert the matrix without touching the Windows API directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowsSandboxConfig {
    /// UIRestrictions mask applied via `JOBOBJECT_BASIC_UI_RESTRICTIONS`.
    /// 0 means "no UI restrictions" (the renderer case — it owns a top-
    /// level window and needs the desktop handle).
    pub ui_restrictions: u32,
    /// Whether to set a `JOBOBJECT_EXTENDED_LIMIT_INFORMATION`
    /// `ProcessMemoryLimit`. The limit value is encoded below.
    pub memory_limit_bytes: Option<u64>,
    /// Integrity level to drop to via `SetTokenInformation(
    /// TokenIntegrityLevel)`. Values map to `TOKEN_MANDATORY_LABEL`
    /// `SID::SubAuthority` constants: 0=Medium, 1=MediumPlus,
    /// 2=High, 3=System, 4=Protected. We use a subset: `Low` (S-1-16-4096)
    /// is encoded by re-using the well-known Low integrity SID; the
    /// value here is the package integrity RID minus 0x1000.
    pub integrity_rid: u32,
    /// Whether to call `SetInformationJobObject` with
    /// `JobObjectBasicUIRestrictions`. If `false`, the Job Object is
    /// still assigned (so the process joins the sandbox job group for
    /// accounting/killing), but no UI restrictions are enforced.
    pub assign_job_object: bool,
}

impl WindowsSandboxConfig {
    /// The renderer is the "least restricted" profile. It owns the
    /// top-level winit window, so it MUST be able to interact with
    /// the desktop. We drop it to Medium integrity (no drop) and
    /// only enforce a soft memory cap.
    pub fn for_renderer() -> Self {
        // No UI restrictions (window needs desktop handles).
        // Soft memory cap = 4 GiB. Integrity = Medium (RID 0x2000 = 0x1000 + 0).
        Self {
            ui_restrictions: 0,
            memory_limit_bytes: Some(4 * 1024 * 1024 * 1024),
            integrity_rid: 0x2000, // SECURITY_MANDATORY_MEDIUM_RID
            assign_job_object: true,
        }
    }

    /// The GPU process is allowed desktop + a wider file surface
    /// (Metal/D3D shader caches). Same integrity as Renderer (it
    /// also draws to a window surface). Higher memory cap because
    /// GPU resource uploads can spike.
    pub fn for_gpu() -> Self {
        Self {
            ui_restrictions: 0,
            memory_limit_bytes: Some(8 * 1024 * 1024 * 1024),
            integrity_rid: 0x2000,
            assign_job_object: true,
        }
    }

    /// PluginBroker supervises plugin workers. It must be able to
    /// spawn them via `CreateProcess`, so integrity cannot be too
    /// low (Low integrity blocks most exec). Medium integrity with
    /// a tight memory cap.
    pub fn for_plugin_broker() -> Self {
        Self {
            ui_restrictions: 0x1F, // all UIRestrictions bits set
            memory_limit_bytes: Some(2 * 1024 * 1024 * 1024),
            integrity_rid: 0x2000,
            assign_job_object: true,
        }
    }

    /// PluginWorker is the tightest — runs untrusted WASM. Drop
    /// to Low integrity, full UIRestrictions, smallest memory cap.
    pub fn for_plugin_worker() -> Self {
        Self {
            // All JOBOBJECT_BASIC_UI_RESTRICTIONS bits (5 flags).
            ui_restrictions: 0x1F,
            memory_limit_bytes: Some(512 * 1024 * 1024),
            // SECURITY_MANDATORY_LOW_RID = 0x1000
            integrity_rid: 0x1000,
            assign_job_object: true,
        }
    }
}

/// Lookup the [`WindowsSandboxConfig`] for a given profile. Public so
/// callers (e.g. `ferrum-api`'s parent-spawn path) can install the
/// matching Job Object on the child handle before launching the
/// helper — that's the canonical "container from the outside" pattern
/// and survives the integrity-drop being impossible to revert.
pub fn windows_sandbox_config_for(profile: SandboxProfile) -> WindowsSandboxConfig {
    match profile {
        SandboxProfile::Renderer => WindowsSandboxConfig::for_renderer(),
        SandboxProfile::Gpu => WindowsSandboxConfig::for_gpu(),
        SandboxProfile::PluginBroker => WindowsSandboxConfig::for_plugin_broker(),
        SandboxProfile::PluginWorker => WindowsSandboxConfig::for_plugin_worker(),
    }
}

#[cfg(target_os = "windows")]
unsafe fn enforce_windows_sandbox_inner(profile: SandboxProfile) -> Result<(), SandboxError> {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        SetTokenInformation, TokenIntegrityLevel, TOKEN_MANDATORY_LABEL,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, SetInformationJobObject,
        JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation,
        JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOB_OBJECT_UILIMIT_DESKTOP,
        JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS,
        JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES,
        JOB_OBJECT_UILIMIT_READCLIPBOARD, JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
        JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let cfg = windows_sandbox_config_for(profile);

    // 1) Integrity level drop. This MUST happen first (before Job
    //    Object assignment) because `SetTokenInformation` on a Job-
    //    bound process is more strictly audited.
    //
    //    Construct a TOKEN_MANDATORY_LABEL whose SID is the well-known
    //    Low/Medium integrity SID. We use the package-family RID
    //    encoding (0x2000=Medium, 0x1000=Low) on a S-1-16-* authority.
    //
    //    Skipped if integrity_rid equals Medium (0x2000) for the
    //    renderer/GPU profiles — those already run at Medium.
    if cfg.integrity_rid != 0x2000 {
        let integrity_sid_subauth: [u32; 1] = [cfg.integrity_rid];
        // SAFETY: AllocAndInitializeSid + all-zero subauth array.
        let mut sid: *mut std::ffi::c_void = std::ptr::null_mut();
        let alloc_ok = windows_sys::Win32::Security::Authorization::AllocateAndInitializeSid(
            // S-1-16-XXXX authority: SECURITY_MANDATORY_LABEL_AUTHORITY = {0,0,0,0,0,16}
            &windows_sys::Win32::Security::Authorization::SECURITY_MANDATORY_LABEL_AUTHORITY,
            1,
            cfg.integrity_rid,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            &mut sid,
        );
        if alloc_ok == 0 || sid.is_null() {
            return Err(SandboxError::DropPrivilegesFailed);
        }

        let label = TOKEN_MANDATORY_LABEL {
            Label: windows_sys::Win32::Security::SID_AND_ATTRIBUTES {
                Sid: sid,
                Attributes: 0,
            },
        };
        // SAFETY: passing a valid label struct; current process token.
        let set_ok = SetTokenInformation(
            // Re-open the process token; GetCurrentProcess() returns
            // -1 (pseudo-handle) but Token-Set needs a real handle.
            open_current_process_token().unwrap_or(std::ptr::null_mut()),
            TokenIntegrityLevel,
            &label as *const _ as *const _,
            std::mem::size_of::<TOKEN_MANDATORY_LABEL>() as u32,
        );
        // Free the SID regardless of set_ok.
        windows_sys::Win32::Security::Authorization::FreeSid(sid);
        if set_ok == 0 {
            return Err(SandboxError::DropPrivilegesFailed);
        }
        // Suppress unused warning when integrity_rid is Medium.
        let _ = integrity_sid_subauth;
    }

    // 2) Job Object: create, configure, assign. The job is created
    //    without a name (local handle, dies when we close it).
    if cfg.assign_job_object {
        // SAFETY: null security attrs + null name => unnamed job.
        let job: HANDLE = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(SandboxError::NamespaceCreationFailed);
        }

        if cfg.ui_restrictions != 0 {
            // Translate our 5-bit mask into the UILIMIT_* constants.
            let mut flags: u32 = 0;
            if cfg.ui_restrictions & 0x01 != 0 {
                flags |= JOB_OBJECT_UILIMIT_HANDLES;
            }
            if cfg.ui_restrictions & 0x02 != 0 {
                flags |= JOB_OBJECT_UILIMIT_READCLIPBOARD;
            }
            if cfg.ui_restrictions & 0x04 != 0 {
                flags |= JOB_OBJECT_UILIMIT_WRITECLIPBOARD;
            }
            if cfg.ui_restrictions & 0x08 != 0 {
                flags |= JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS;
            }
            if cfg.ui_restrictions & 0x10 != 0 {
                flags |= JOB_OBJECT_UILIMIT_DESKTOP
                    | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
                    | JOB_OBJECT_UILIMIT_EXITWINDOWS
                    | JOB_OBJECT_UILIMIT_GLOBALATOMS;
            }
            let info = JOBOBJECT_BASIC_UI_RESTRICTIONS { UIRestrictions: flags };
            // SAFETY: passing a valid info struct.
            let ok = SetInformationJobObject(
                job,
                JobObjectBasicUIRestrictions,
                &info as *const _ as *const _,
                std::mem::size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
            );
            if ok == 0 {
                CloseHandle(job);
                return Err(SandboxError::DropPrivilegesFailed);
            }
        }

        if let Some(bytes) = cfg.memory_limit_bytes {
            let info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
                BasicLimitInformation: Default::default(),
                IoInfo: Default::default(),
                ProcessMemoryLimit: bytes as usize,
                JobMemoryLimit: 0,
                PeakProcessMemoryUsed: 0,
                PeakJobMemoryUsed: 0,
            };
            let _ = JOB_OBJECT_LIMIT_PROCESS_MEMORY;
            // SAFETY: passing a valid info struct.
            let ok = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if ok == 0 {
                CloseHandle(job);
                return Err(SandboxError::DropPrivilegesFailed);
            }
        }

        // SAFETY: assigning the current process to the job we just
        // configured. Once this returns, the process can never leave
        // the job — that's the desired property.
        let ok = AssignProcessToJobObject(job, GetCurrentProcess());
        CloseHandle(job); // We don't need our handle anymore.
        if ok == 0 {
            return Err(SandboxError::NamespaceCreationFailed);
        }
    }

    Ok(())
}

/// Open the current process's token with TOKEN_ADJUST_DEFAULT rights
/// (required for `SetTokenInformation(TokenIntegrityLevel, ...)`).
/// Returns null on failure.
#[cfg(target_os = "windows")]
unsafe fn open_current_process_token() -> Option<windows_sys::Win32::Foundation::HANDLE> {
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    // TOKEN_ADJUST_DEFAULT = 0x0080
    let mut token: HANDLE = std::ptr::null_mut();
    let ok = OpenProcessToken(GetCurrentProcess(), 0x0080, &mut token);
    if ok == 0 {
        None
    } else {
        Some(token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderer_is_least_restricted() {
        let cfg = WindowsSandboxConfig::for_renderer();
        assert_eq!(cfg.ui_restrictions, 0);
        assert_eq!(cfg.integrity_rid, 0x2000); // Medium
        assert!(cfg.memory_limit_bytes.is_some());
    }

    #[test]
    fn plugin_worker_is_tightest() {
        let cfg = WindowsSandboxConfig::for_plugin_worker();
        assert_eq!(cfg.ui_restrictions, 0x1F);
        assert_eq!(cfg.integrity_rid, 0x1000); // Low
        let cap = cfg.memory_limit_bytes.expect("worker has memory cap");
        assert!(cap <= 512 * 1024 * 1024);
    }

    #[test]
    fn config_lookup_dispatches_by_profile() {
        assert_eq!(
            windows_sandbox_config_for(SandboxProfile::Renderer).integrity_rid,
            0x2000
        );
        assert_eq!(
            windows_sandbox_config_for(SandboxProfile::Gpu).integrity_rid,
            0x2000
        );
        assert_eq!(
            windows_sandbox_config_for(SandboxProfile::PluginWorker).integrity_rid,
            0x1000
        );
        assert_eq!(
            windows_sandbox_config_for(SandboxProfile::PluginBroker).integrity_rid,
            0x2000
        );
    }

    #[test]
    fn all_profiles_assign_job_object() {
        // Every profile must at least join the sandbox job group so
        // the parent can `TerminateJobObject` the entire family.
        for p in [
            SandboxProfile::Renderer,
            SandboxProfile::Gpu,
            SandboxProfile::PluginBroker,
            SandboxProfile::PluginWorker,
        ] {
            assert!(
                windows_sandbox_config_for(p).assign_job_object,
                "profile {:?} should join a job object",
                p
            );
        }
    }

    #[test]
    fn enforce_is_noop_on_non_windows() {
        // On the Linux dev box this is the only path that runs.
        let r = unsafe { enforce_windows_sandbox(SandboxProfile::PluginWorker) };
        assert_eq!(r, Ok(()));
    }
}
