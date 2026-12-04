//! Job objects: groups of processes that Windows limits and stops together.
//!
//! Each bee session has one `BeeJob`. Everything the bee runs goes in it:
//! the macro, the programs the macro starts (AutoHotkey, Roblox…). The bee's
//! memory limit is set on the `BeeJob`: Windows adds up the memory of all
//! its processes and refuses to give them more than the limit. That makes it
//! a real cap: the macro and Roblox together can never use more.
//!
//! Inside the `BeeJob`, the macro gets its own `MacroJob` (a "nested" job),
//! so "stop the macro" can close the macro and what it started, at once.
//!
//! ```text
//! BeeJob   (memory limit)
//! ├── MacroJob: START.bat → AutoHotkey → Roblox
//! └── Roblox opened in another way (caught by `adopt`)
//! ```

use std::path::Path;

use anyhow::Context;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
    JOB_OBJECT_LIMIT_JOB_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicProcessIdList,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject,
};
use windows::Win32::System::ProcessStatus::{
    EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CreateProcessW, GetCurrentProcessId, OpenProcess,
    PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SET_QUOTA, PROCESS_TERMINATE, ResumeThread, STARTUPINFOW, TerminateProcess,
};
use windows::core::{BOOL, HSTRING, PCWSTR, PWSTR};

/// The Roblox game client.
pub const ROBLOX_PLAYER: &str = "RobloxPlayerBeta.exe";

const MB: u64 = 1024 * 1024;

/// All of a bee's programs, with its memory limit.
pub struct BeeJob {
    job: HANDLE,
    limit_mb: u32,
}

impl BeeJob {
    pub fn new() -> anyhow::Result<Self> {
        // SAFETY: plain call; the handle is closed in `Drop`.
        let job = unsafe { CreateJobObjectW(None, PCWSTR::null())? };
        let mut bee_job = Self { job, limit_mb: 0 };
        bee_job.set_limit(0)?;
        Ok(bee_job)
    }

    pub fn limit_mb(&self) -> u32 {
        self.limit_mb
    }

    /// Sets the memory limit in MB (0 = no limit). Takes effect at once,
    /// even with the programs running.
    pub fn set_limit(&mut self, limit_mb: u32) -> anyhow::Result<()> {
        // SAFETY: an all-zero structure is valid ("no limits").
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        // Programs may ask to leave the job (some launchers do; refusing
        // would make them fail). Roblox is caught again by `adopt`.
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        if limit_mb > 0 {
            info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
            info.JobMemoryLimit = (u64::from(limit_mb) * MB) as usize;
        }
        // SAFETY: `info` is the structure this information class expects.
        unsafe {
            SetInformationJobObject(
                self.job,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
            .context("cannot set the memory limit")?;
        }
        self.limit_mb = limit_mb;
        Ok(())
    }

    /// Starts the macro (a .bat or .exe) in a new `MacroJob` inside this job.
    pub fn start_macro(&self, command: &Path) -> anyhow::Result<MacroJob> {
        let is_script = command
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("bat") || ext.eq_ignore_ascii_case("cmd"));
        // .bat files are run by cmd.exe, without showing its black window.
        let (command_line, flags) = if is_script {
            (
                format!("cmd.exe /c \"{}\"", command.display()),
                CREATE_NO_WINDOW,
            )
        } else {
            (
                format!("\"{}\"", command.display()),
                PROCESS_CREATION_FLAGS(0),
            )
        };
        // SAFETY: plain call; the handle is closed in `Drop`.
        let macro_job = MacroJob {
            job: unsafe { CreateJobObjectW(None, PCWSTR::null())? },
        };
        // First in the bee's job, then in the macro's: this nests the
        // macro's job inside the bee's.
        spawn(
            &[self.job, macro_job.job],
            &command_line,
            command.parent(),
            flags,
        )
        .with_context(|| format!("cannot run {}", command.display()))?;
        Ok(macro_job)
    }

    /// Opens a link (like `roblox://…`) so the program it starts runs in
    /// this job.
    pub fn open_url(&self, url: &str) -> anyhow::Result<()> {
        // `start` asks Windows to open the link from inside cmd.exe, which
        // is in the job: the program it starts is too.
        spawn(
            &[self.job],
            &format!("cmd.exe /c start \"\" \"{url}\""),
            None,
            CREATE_NO_WINDOW,
        )
    }

    /// Puts the programs named `exe_name` running in this session into the
    /// job, if they aren't in it yet (Roblox opened from a browser…).
    /// Returns how many could not be added.
    pub fn adopt(&self, exe_name: &str) -> usize {
        let mut failed = 0;
        let session = current_session();
        for process in processes() {
            if !process.name.eq_ignore_ascii_case(exe_name) || session_of(process.pid) != session {
                continue;
            }
            // SAFETY: the handle is checked and closed; IsProcessInJob and
            // AssignProcessToJobObject only need these rights.
            unsafe {
                let Ok(handle) = OpenProcess(
                    PROCESS_SET_QUOTA | PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
                    false,
                    process.pid,
                ) else {
                    failed += 1;
                    continue;
                };
                let mut inside = BOOL(0);
                let _ = IsProcessInJob(handle, Some(self.job), &mut inside);
                if !inside.as_bool() && AssignProcessToJobObject(self.job, handle).is_err() {
                    failed += 1;
                }
                let _ = CloseHandle(handle);
            }
        }
        failed
    }

    /// Memory used by all the bee's programs, in MB ("commit": what the
    /// limit counts).
    pub fn memory_used_mb(&self) -> u64 {
        job_process_ids(self.job)
            .into_iter()
            .map(private_bytes)
            .sum::<u64>()
            / MB
    }

    /// Asks every program of the bee to give back the memory it isn't using
    /// right now (Windows moves it out of RAM; what they need again comes
    /// back by itself). Low RAM mode, see `lowram.rs`.
    pub fn trim_memory(&self) {
        for pid in job_process_ids(self.job) {
            // SAFETY: plain calls; the handle is closed right after.
            unsafe {
                if let Ok(process) =
                    OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
                {
                    let _ = EmptyWorkingSet(process);
                    let _ = CloseHandle(process);
                }
            }
        }
    }

    /// Is a program named `exe_name` running in this job?
    pub fn runs(&self, exe_name: &str) -> bool {
        let ids = job_process_ids(self.job);
        processes()
            .iter()
            .any(|p| ids.contains(&p.pid) && p.name.eq_ignore_ascii_case(exe_name))
    }
}

impl Drop for BeeJob {
    fn drop(&mut self) {
        // SAFETY: created by CreateJobObjectW, closed once.
        let _ = unsafe { CloseHandle(self.job) };
    }
}

/// The macro and every program it started.
pub struct MacroJob {
    job: HANDLE,
}

impl MacroJob {
    /// The macro itself is still running. Roblox doesn't count: if the macro
    /// crashed but left Roblox open, the macro must still be restarted.
    pub fn is_running(&self) -> bool {
        let ids = job_process_ids(self.job);
        processes()
            .iter()
            .any(|p| ids.contains(&p.pid) && !p.name.to_lowercase().starts_with("roblox"))
    }

    /// Closes the macro and every program it started.
    pub fn stop(self) {
        // SAFETY: valid job handle (closed in `Drop`).
        let _ = unsafe { TerminateJobObject(self.job, 1) };
    }
}

impl Drop for MacroJob {
    fn drop(&mut self) {
        // SAFETY: created by CreateJobObjectW, closed once.
        let _ = unsafe { CloseHandle(self.job) };
    }
}

/// Starts `command_line` suspended, puts it in `jobs` (in that order), then
/// lets it run. Being suspended, it can't start anything before being in
/// the jobs, so nothing escapes.
fn spawn(
    jobs: &[HANDLE],
    command_line: &str,
    directory: Option<&Path>,
    flags: PROCESS_CREATION_FLAGS,
) -> anyhow::Result<()> {
    let directory = directory.map(|dir| HSTRING::from(dir.as_os_str()));
    // CreateProcessW may modify the command line buffer: give it a copy.
    let mut command_line: Vec<u16> = command_line.encode_utf16().chain([0]).collect();
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: every pointer refers to a local that outlives the calls;
    // handles are closed exactly once.
    unsafe {
        CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR(command_line.as_mut_ptr())),
            None,
            None,
            false,
            flags | CREATE_SUSPENDED,
            None,
            directory
                .as_ref()
                .map_or(PCWSTR::null(), |dir| PCWSTR(dir.as_ptr())),
            &startup,
            &mut process,
        )?;
        let mut result = Ok(());
        for &job in jobs {
            if let Err(e) = AssignProcessToJobObject(job, process.hProcess) {
                result = Err(e);
                break;
            }
        }
        if result.is_ok() {
            ResumeThread(process.hThread);
        } else {
            // Never let it run outside its jobs.
            let _ = TerminateProcess(process.hProcess, 1);
        }
        let _ = CloseHandle(process.hThread);
        let _ = CloseHandle(process.hProcess);
        result.context("cannot put the program in its job")?;
    }
    Ok(())
}

/// Ids of the processes in a job (and in the jobs nested inside it).
fn job_process_ids(job: HANDLE) -> Vec<u32> {
    /// JOBOBJECT_BASIC_PROCESS_ID_LIST with room for 512 ids.
    #[repr(C)]
    struct IdList {
        assigned: u32,
        listed: u32,
        ids: [usize; 512],
    }
    // SAFETY: zero is a valid IdList; we pass its real size.
    unsafe {
        let mut list: IdList = std::mem::zeroed();
        if QueryInformationJobObject(
            Some(job),
            JobObjectBasicProcessIdList,
            (&mut list as *mut IdList).cast(),
            size_of::<IdList>() as u32,
            None,
        )
        .is_err()
        {
            return Vec::new();
        }
        let listed = (list.listed as usize).min(list.ids.len());
        list.ids[..listed].iter().map(|&id| id as u32).collect()
    }
}

/// Committed private memory of a process, in bytes.
fn private_bytes(pid: u32) -> u64 {
    // SAFETY: the handle is checked and closed; `counters` has the size we pass.
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return 0;
        };
        let mut counters = PROCESS_MEMORY_COUNTERS_EX {
            cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        let ok = GetProcessMemoryInfo(
            handle,
            (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            counters.cb,
        );
        let _ = CloseHandle(handle);
        if ok.is_ok() {
            counters.PrivateUsage as u64
        } else {
            0
        }
    }
}

struct ProcessInfo {
    pid: u32,
    name: String,
}

/// Every process of the PC (id and file name).
fn processes() -> Vec<ProcessInfo> {
    let mut list = Vec::new();
    // SAFETY: the snapshot handle is closed; `entry.dwSize` is set as required.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return list;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            list.push(ProcessInfo {
                pid: entry.th32ProcessID,
                name: String::from_utf16_lossy(&entry.szExeFile[..len]),
            });
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    list
}

fn session_of(pid: u32) -> Option<u32> {
    let mut session = 0;
    // SAFETY: plain call with a valid out-pointer.
    unsafe { ProcessIdToSessionId(pid, &mut session) }
        .ok()
        .map(|()| session)
}

fn current_session() -> Option<u32> {
    // SAFETY: plain call.
    session_of(unsafe { GetCurrentProcessId() })
}

/// Which of the programs in `names` run in this session (yours when called
/// by Queenbee, the bee's when called by its agent). Each name is listed once.
pub fn running_here(names: &[&str]) -> Vec<String> {
    let session = current_session();
    let mut found: Vec<String> = Vec::new();
    for process in processes() {
        let Some(name) = names.iter().find(|n| process.name.eq_ignore_ascii_case(n)) else {
            continue;
        };
        if session_of(process.pid) == session && !found.iter().any(|f| f == name) {
            found.push((*name).to_owned());
        }
    }
    found
}

/// Closes the programs in `names` running in this session (never another
/// session's ones). Returns how many were closed.
pub fn close_here(names: &[&str]) -> usize {
    let session = current_session();
    let mut closed = 0;
    for process in processes() {
        if !names.iter().any(|n| process.name.eq_ignore_ascii_case(n))
            || session_of(process.pid) != session
        {
            continue;
        }
        // SAFETY: the handle is checked and closed right after use.
        unsafe {
            if let Ok(handle) = OpenProcess(PROCESS_TERMINATE, false, process.pid) {
                if TerminateProcess(handle, 0).is_ok() {
                    closed += 1;
                }
                let _ = CloseHandle(handle);
            }
        }
    }
    closed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn macro_runs_in_its_job_and_stops_with_it() {
        let job = BeeJob::new().unwrap();
        // A harmless "macro" that waits ~5 seconds.
        let script = std::env::temp_dir().join("queenbee-test-macro.bat");
        std::fs::write(&script, "@ping -n 6 127.0.0.1 >nul\r\n").unwrap();
        let macro_job = job.start_macro(&script).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert!(macro_job.is_running());
        assert!(job.memory_used_mb() < 100);
        macro_job.stop();
        std::thread::sleep(Duration::from_millis(500));
        assert!(job_process_ids(job.job).is_empty());
        let _ = std::fs::remove_file(script);
    }

    #[test]
    fn memory_limit_is_a_hard_cap() {
        let script = std::env::temp_dir().join("queenbee-test-alloc.bat");
        // Try to fill 400 MB of memory, then report whether it worked.
        std::fs::write(
            &script,
            "@powershell -NoProfile -Command \"try { $a = New-Object byte[] 400MB; $a[0] = 1; exit 0 } catch { exit 7 }\"\r\n\
             @echo %errorlevel% > \"%~dp0queenbee-test-alloc.txt\"\r\n",
        )
        .unwrap();
        let result_file = std::env::temp_dir().join("queenbee-test-alloc.txt");

        let run_with_limit = |limit_mb: u32| -> String {
            let _ = std::fs::remove_file(&result_file);
            let mut job = BeeJob::new().unwrap();
            job.set_limit(limit_mb).unwrap();
            let macro_job = job.start_macro(&script).unwrap();
            for _ in 0..100 {
                std::thread::sleep(Duration::from_millis(200));
                if !macro_job.is_running() {
                    break;
                }
            }
            std::fs::read_to_string(&result_file)
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        assert_eq!(
            run_with_limit(250),
            "7",
            "400 MB must be refused under a 250 MB limit"
        );
        assert_eq!(
            run_with_limit(1024),
            "0",
            "400 MB must work under a 1 GB limit"
        );
        let _ = std::fs::remove_file(script);
        let _ = std::fs::remove_file(result_file);
    }
}
