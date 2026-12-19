//! Small Win32 helpers: find/close an app's processes, and run an installer
//! through ShellExecuteEx (so installers that need admin get their UAC prompt)
//! and wait for it to finish.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, BOOL, HWND, INVALID_HANDLE_VALUE, LPARAM, TRUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, TerminateProcess,
    WaitForSingleObject, INFINITE, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
};
use windows_sys::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, MessageBoxW, PostMessageW, MB_ICONERROR, MB_OK, SW_SHOWNORMAL, WM_CLOSE,
};

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

fn norm(p: &str) -> String {
    p.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

fn matches(path: &str, exe: Option<&str>, dir: Option<&str>) -> bool {
    let p = norm(path);
    exe.is_some_and(|e| norm(e) == p) || dir.is_some_and(|d| p.starts_with(&format!("{}\\", norm(d))))
}

/// Running processes (pid, image path) whose image is `exe`, or lives under `dir`.
pub fn find_processes(exe: Option<&str>, dir: Option<&str>) -> Vec<(u32, String)> {
    if exe.is_none() && dir.is_none() {
        return vec![];
    }
    let me = unsafe { GetCurrentProcessId() };
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut entry);
        while ok != 0 {
            let pid = entry.th32ProcessID;
            if pid != 0 && pid != me {
                if let Some(path) = image_path(pid) {
                    if matches(&path, exe, dir) {
                        out.push((pid, path));
                    }
                }
            }
            ok = Process32NextW(snap, &mut entry);
        }
        CloseHandle(snap);
    }
    out
}

fn image_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let path = handle_path(h);
        CloseHandle(h);
        path
    }
}

unsafe fn handle_path(h: windows_sys::Win32::Foundation::HANDLE) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
    (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
}

unsafe extern "system" fn close_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let pids = &*(lparam as *const Vec<u32>);
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pids.contains(&pid) {
        PostMessageW(hwnd, WM_CLOSE, 0, 0);
    }
    TRUE
}

/// Ask the processes to close (WM_CLOSE to their windows), wait a moment,
/// then end whatever is still running. Only called after the user clicked
/// "Close & update".
pub async fn close_processes(exe: Option<&str>, dir: Option<&str>) {
    let pids: Vec<u32> = find_processes(exe, dir).into_iter().map(|(pid, _)| pid).collect();
    if pids.is_empty() {
        return;
    }
    unsafe {
        EnumWindows(Some(close_cb), &pids as *const Vec<u32> as LPARAM);
    }
    for _ in 0..20 {
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        if find_processes(exe, dir).is_empty() {
            return;
        }
    }
    // Apps that hide to the tray on close are still around: end them.
    // The handle is checked against the app's path before it's used, so a
    // PID that was reused by another program in the meantime is left alone.
    for (pid, _) in find_processes(exe, dir) {
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if !h.is_null() {
                if handle_path(h).is_some_and(|p| matches(&p, exe, dir)) {
                    TerminateProcess(h, 0);
                    WaitForSingleObject(h, 3000);
                }
                CloseHandle(h);
            }
        }
    }
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
}

pub enum RunError {
    /// The user said no to the UAC prompt.
    Cancelled,
    Failed(String),
}

/// Start `file` with `args` via ShellExecuteEx and block until it exits.
/// Returns the exit code. Call from a blocking thread.
pub fn run_and_wait(file: &Path, args: &str) -> Result<u32, RunError> {
    let file_w = wide(file.as_os_str());
    let args_w = wide(OsStr::new(args));
    let verb = wide(OsStr::new("open"));
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file_w.as_ptr();
        info.lpParameters = if args.is_empty() { std::ptr::null() } else { args_w.as_ptr() };
        info.nShow = SW_SHOWNORMAL;
        if ShellExecuteExW(&mut info) == 0 {
            let err = GetLastError();
            return Err(if err == 1223 {
                RunError::Cancelled
            } else {
                RunError::Failed(format!("Windows couldn't start the installer (error {err})"))
            });
        }
        if info.hProcess.is_null() {
            return Ok(0);
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 0u32;
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
        Ok(code)
    }
}

/// Start a program without waiting (used to relaunch an app we closed).
pub fn launch(exe: &str) -> bool {
    std::process::Command::new(exe)
        .current_dir(Path::new(exe).parent().unwrap_or(Path::new(".")))
        .spawn()
        .is_ok()
}

pub fn error_box(title: &str, text: &str) {
    let t = wide(OsStr::new(title));
    let m = wide(OsStr::new(text));
    unsafe {
        MessageBoxW(std::ptr::null_mut(), m.as_ptr(), t.as_ptr(), MB_OK | MB_ICONERROR);
    }
}
