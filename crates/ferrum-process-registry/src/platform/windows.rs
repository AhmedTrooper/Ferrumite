//! Windows backend — `TerminateProcess` and `EnumProcesses` +
//! `PROCESS_BASIC_INFORMATION` parent walks.

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, TerminateProcess,
};

use crate::Signal;

pub fn send_signal(pid: u32, sig: Signal) -> Result<(), String> {
    let access = PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION;
    let Ok(handle) = (unsafe { OpenProcess(access, false, pid) }) else {
        return Err(format!("OpenProcess({pid}) failed"));
    };
    let code = match sig {
        Signal::Term | Signal::Kill | Signal::Interrupt | Signal::Hangup => 1,
    };
    let res = unsafe { TerminateProcess(handle, code) };
    unsafe {
        let _ = CloseHandle(handle);
    };
    res.map_err(|e| e.to_string())
}

pub fn is_alive(pid: u32) -> bool {
    let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }) else {
        return false;
    };
    unsafe {
        let _ = CloseHandle(handle);
    }
    true
}

pub fn collect_descendants(root_pid: u32) -> Vec<u32> {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
    };

    let mut children = Vec::new();
    let mut frontier = vec![root_pid];
    let mut visited = std::collections::HashSet::new();
    visited.insert(root_pid);

    let Ok(snapshot) = (unsafe {
        CreateToolhelp32Snapshot(
            windows::Win32::System::Diagnostics::ToolHelp::TH32CS_SNAPPROCESS,
            0,
        )
    }) else {
        return children;
    };

    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };

    unsafe {
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                let pid = entry.th32ProcessID;
                let ppid = entry.th32ParentProcessID;
                if visited.contains(&ppid) && visited.insert(pid) {
                    children.push(pid);
                    frontier.push(pid);
                }
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
    }

    let _ = frontier;
    children
}
