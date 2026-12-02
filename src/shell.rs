//! Launching programs through the Windows shell.
//!
//! `run_elevated_and_wait` is the ONLY place where Queenbee asks for admin
//! rights: Windows shows the UAC prompt, and only the launched program runs
//! as administrator. Queenbee itself always stays a normal process.

use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED};
use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

/// Opens a web address in the default browser.
pub fn open_url(url: &str) {
    let url = HSTRING::from(url);
    // SAFETY: all strings are valid for the duration of the call.
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &url,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
}

/// Runs `exe` as administrator (UAC prompt) with the command-line
/// `parameters` (may be empty), waits for it to finish and returns its exit
/// code. Blocking: call it from a background thread.
pub fn run_elevated_and_wait(exe: &Path, parameters: &str) -> anyhow::Result<u32> {
    let file = HSTRING::from(exe.as_os_str());
    let parameters = HSTRING::from(parameters);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // NOCLOSEPROCESS: give us a handle to the process so we can wait for it.
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        // The "runas" verb is what triggers the UAC prompt.
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        // Our own admin helper has nothing to show; installers do.
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };

    // SAFETY: `info` is fully initialized and `file` outlives the call.
    if let Err(e) = unsafe { ShellExecuteExW(&mut info) } {
        if e.code() == ERROR_CANCELLED.to_hresult() {
            anyhow::bail!("elevation refused (\"No\" was clicked in the UAC prompt)");
        }
        return Err(anyhow::anyhow!(
            "cannot start {}: {}",
            exe.display(),
            e.message()
        ));
    }

    let process = info.hProcess;
    let mut exit_code = 0u32;
    // SAFETY: `process` is a valid handle returned by ShellExecuteExW;
    // we close it exactly once.
    unsafe {
        WaitForSingleObject(process, INFINITE);
        let result = GetExitCodeProcess(process, &mut exit_code);
        let _ = CloseHandle(process);
        result?;
    }
    Ok(exit_code)
}
