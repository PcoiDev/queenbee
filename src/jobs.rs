//! jobs.rs puts a bee's programs into Windows job objects, which are groups
//! of processes that Windows limits and stops together, and lists or closes
//! programs by name in the current session. The agent uses it to enforce
//! the bee's memory limit, report memory use and stop the macro.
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
//!
//! A program only counts against the limit if it is in the `BeeJob` before
//! it can start anything else. `spawn` starts every program suspended, adds it
//! to its jobs, then lets it run, so its children are born inside the same
//! jobs. Programs may still leave the job on purpose (breakaway is allowed so
//! launchers keep working), which is why the agent calls `BeeJob::adopt` for
//! Roblox every couple of seconds.
//!
//! The memory shown for a bee doesn't depend on that group alone. A macro
//! opened by hand in the session is never in the `BeeJob`, and Windows can
//! refuse to put Roblox in it: `BeeJob::memory_used_mb` finds both by name
//! too, so the figure stays right even when the limit can't apply.
//!
//! Closing a job handle does not close its programs: no job here asks Windows
//! to kill on close. Dropping a `MacroJob` therefore leaves the macro running
//! inside the `BeeJob`; only `MacroJob::stop` closes it.

use std::path::Path;

use anyhow::Context;
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation,
};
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

/// File name of the Roblox game client, used to find Roblox among running
/// programs and in its install folder.
pub const ROBLOX_PLAYER: &str = "RobloxPlayerBeta.exe";

/// Bytes in one MB, to convert between the MB of the settings and the bytes
/// Windows uses.
const MB: u64 = 1024 * 1024;

/// All of a bee's programs, with its memory limit. The agent owns exactly one
/// for the life of its process.
pub struct BeeJob {
    job: HANDLE,   // job object handle, closed in `Drop`
    limit_mb: u32, // limit last applied, in MB (0 = none)
}

impl BeeJob {
    /// Creates an empty job with no memory limit and breakaway allowed.
    /// Fails if Windows cannot create the job or set its limits. The agent
    /// then applies the plan's limit with `set_limit`.
    pub fn new() -> anyhow::Result<Self> {
        // SAFETY: plain call; the handle is closed in `Drop`.
        let job = unsafe { CreateJobObjectW(None, PCWSTR::null())? };
        let mut bee_job = Self { job, limit_mb: 0 };
        bee_job.set_limit(0)?;
        Ok(bee_job)
    }

    /// Takes over the job another agent shared with `share`, with its
    /// programs and its limit (`handover.rs`). Fails when `number` is not a
    /// job's handle in this process.
    pub fn from_shared(number: usize) -> anyhow::Result<Self> {
        let (job, limit_mb) = shared_job(number)?;
        Ok(Self { job, limit_mb })
    }

    /// Lets the programs this process starts with inherited handles use this
    /// job (`on`), or not any more, and returns its handle's number.
    pub fn share(&self, on: bool) -> anyhow::Result<usize> {
        share_handle(self.job, on)
    }

    /// Returns the memory limit currently applied, in MB (0 = no limit).
    pub fn limit_mb(&self) -> u32 {
        self.limit_mb
    }

    /// Sets the memory limit in MB (0 = no limit). Takes effect at once,
    /// even with the programs running. On error the previous limit stays in
    /// place and `limit_mb` still returns it, so the agent tries again at its
    /// next check.
    pub fn set_limit(&mut self, limit_mb: u32) -> anyhow::Result<()> {
        // SAFETY: an all-zero structure is valid ("no limits").
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        // Programs may ask to leave the job (some launchers do; refusing
        // would make them fail). Roblox is caught again by `adopt`.
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        if limit_mb > 0 {
            info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
            // Windows counts the limit in bytes, the settings in MB.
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
    /// `.bat` and `.cmd` files run through `cmd.exe /c` without a window; other
    /// files run directly. The working folder is the one holding `command`.
    ///
    /// The caller keeps the returned `MacroJob` to check and stop the macro.
    /// Dropping it does not stop the macro (see the file overview).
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
    /// this job. Returns once `cmd.exe` is started, without waiting for the
    /// link's program; an error means `cmd.exe` could not be started.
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
    /// Returns how many could not be added: the agent then warns that Roblox
    /// runs outside the memory limit. Programs of other sessions are skipped.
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
                // If the check fails, `inside` stays false and the program is
                // assigned anyway: a wrong "not inside" only costs one extra
                // assignment, and a failed assignment is counted below.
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

    /// Returns the memory used by the bee's programs, in MB ("commit": what
    /// the limit counts), rounded down. `names` are the programs that count
    /// even outside the job, see `program_ids`.
    ///
    /// The sizes come from the list of all processes, which Windows gives
    /// without opening each program. One missing from it is opened instead,
    /// and counts as 0 if that fails too (it has usually just closed).
    pub fn memory_used_mb(&self, names: &[&str]) -> u64 {
        let list = processes_memory();
        self.program_ids(names)
            .into_iter()
            .map(|pid| {
                list.iter()
                    .find(|p| p.pid == pid)
                    .map_or_else(|| private_bytes(pid), |p| p.bytes)
            })
            .sum::<u64>()
            / MB
    }

    /// Returns the ids of the bee's programs, each once: those in the job,
    /// then the programs of this session named in `names` and what they
    /// started, which may run outside it.
    fn program_ids(&self, names: &[&str]) -> Vec<u32> {
        let mut ids = job_process_ids(self.job);
        for name in names {
            // Explorer's parent has ended, and Windows may give its id to one
            // of these programs: without this, the whole desktop would count.
            let (own, started) = family_here(name, &["explorer.exe"], &[]);
            ids.extend(own);
            ids.extend(started);
        }
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// Asks every program of the bee to give back the memory it isn't using
    /// right now (Windows moves it out of RAM; what they need again comes
    /// back by itself). Low RAM mode, see `lowram.rs`. Best effort: programs
    /// that cannot be opened or trimmed are skipped without error.
    pub fn trim_memory(&self) {
        for pid in job_process_ids(self.job) {
            // SAFETY: plain calls; the handle is closed right after.
            unsafe {
                if let Ok(process) = OpenProcess(
                    PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION,
                    false,
                    pid,
                ) {
                    let _ = EmptyWorkingSet(process);
                    let _ = CloseHandle(process);
                }
            }
        }
    }

    /// Reports whether a program named `exe_name` runs in this job or in a
    /// job nested inside it. The name match ignores ASCII case.
    pub fn runs(&self, exe_name: &str) -> bool {
        let ids = job_process_ids(self.job);
        processes()
            .iter()
            .any(|p| ids.contains(&p.pid) && p.name.eq_ignore_ascii_case(exe_name))
    }
}

impl Drop for BeeJob {
    /// Closes the job handle; the bee's programs keep running.
    fn drop(&mut self) {
        // SAFETY: created by CreateJobObjectW, closed once.
        let _ = unsafe { CloseHandle(self.job) };
    }
}

/// The macro and every program it started, in a job nested inside the
/// `BeeJob`.
pub struct MacroJob {
    job: HANDLE, // nested job handle, closed in `Drop`
}

impl MacroJob {
    /// Does `BeeJob::from_shared` for the macro's job.
    pub fn from_shared(number: usize) -> anyhow::Result<Self> {
        let (job, _) = shared_job(number)?;
        Ok(Self { job })
    }

    /// Does `BeeJob::share` for the macro's job.
    pub fn share(&self, on: bool) -> anyhow::Result<usize> {
        share_handle(self.job, on)
    }

    /// The macro itself is still running. Roblox doesn't count: if the macro
    /// crashed but left Roblox open, the macro must still be restarted.
    ///
    /// When Windows can't list the PC's programs for a moment, anything left
    /// in the job counts as the macro: taken for a crash, that moment would
    /// open a second macro next to the first.
    pub fn is_running(&self) -> bool {
        let ids = job_process_ids(self.job);
        let processes = processes();
        if processes.is_empty() {
            return !ids.is_empty();
        }
        processes
            .iter()
            .any(|p| ids.contains(&p.pid) && !p.name.to_lowercase().starts_with("roblox"))
    }

    /// Closes the macro and every program still in its job. Errors are
    /// ignored; the job handle is closed when `self` is dropped at the end of
    /// this call.
    pub fn stop(self) {
        // SAFETY: valid job handle (closed in `Drop`).
        let _ = unsafe { TerminateJobObject(self.job, 1) };
    }
}

impl Drop for MacroJob {
    /// Closes the nested job handle without stopping the macro.
    fn drop(&mut self) {
        // SAFETY: created by CreateJobObjectW, closed once.
        let _ = unsafe { CloseHandle(self.job) };
    }
}

/// Makes `job` inheritable or not, and returns its number, which is the same
/// in a process that inherits it.
fn share_handle(job: HANDLE, on: bool) -> anyhow::Result<usize> {
    let flags = if on {
        HANDLE_FLAG_INHERIT
    } else {
        HANDLE_FLAGS(0)
    };
    // SAFETY: plain call on a handle this process owns.
    unsafe { SetHandleInformation(job, HANDLE_FLAG_INHERIT.0, flags) }
        .context("cannot share the job")?;
    Ok(job.0 as usize)
}

/// Returns the inherited job handle `number` and its memory limit in MB,
/// after checking that it is a job. The programs this process starts don't
/// inherit it in turn.
fn shared_job(number: usize) -> anyhow::Result<(HANDLE, u32)> {
    let job = HANDLE(number as *mut _);
    // SAFETY: zero is a valid structure, and its real size is passed; a wrong
    // handle only makes the call fail.
    let info = unsafe {
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        QueryInformationJobObject(
            Some(job),
            JobObjectExtendedLimitInformation,
            (&mut info as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            None,
        )
        .context("no job was handed over")?;
        info
    };
    share_handle(job, false)?;
    let limited = info
        .BasicLimitInformation
        .LimitFlags
        .contains(JOB_OBJECT_LIMIT_JOB_MEMORY);
    let limit_mb = if limited {
        (info.JobMemoryLimit as u64 / MB) as u32
    } else {
        0
    };
    Ok((job, limit_mb))
}

/// Starts `command_line` suspended, puts it in `jobs` (in that order), then
/// lets it run. Being suspended, it can't start anything before being in
/// the jobs, so nothing escapes.
///
/// The order of `jobs` matters: the first job must be the outer one. Adding
/// the process to the bee's job and then to an empty macro job makes Windows
/// nest the macro job inside the bee's job, so the memory limit still covers
/// the macro.
///
/// If any assignment fails, the process is killed before it ever runs and the
/// error is returned. `directory` is the working folder (`None` = the
/// current folder of this process), and `flags` are added to
/// `CREATE_SUSPENDED`.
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
            // Never let it run outside its jobs: the process has not run a
            // single instruction yet, so killing it loses nothing and keeps
            // a program from escaping the memory limit.
            let _ = TerminateProcess(process.hProcess, 1);
        }
        let _ = CloseHandle(process.hThread);
        let _ = CloseHandle(process.hProcess);
        result.context("cannot put the program in its job")?;
    }
    Ok(())
}

/// Ids of the processes in a job (and in the jobs nested inside it), at most
/// 512. Returns an empty list when the query fails, so callers see "no
/// programs" instead of an error.
fn job_process_ids(job: HANDLE) -> Vec<u32> {
    /// JOBOBJECT_BASIC_PROCESS_ID_LIST with room for 512 ids.
    #[repr(C)]
    struct IdList {
        assigned: u32,     // processes in the job
        listed: u32,       // ids actually written in `ids`
        ids: [usize; 512], // process ids, as Windows writes them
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
        // Never read past the array, even if Windows reports more ids.
        let listed = (list.listed as usize).min(list.ids.len());
        list.ids[..listed].iter().map(|&id| id as u32).collect()
    }
}

/// Committed private memory of a process, in bytes. Returns 0 when the
/// process cannot be opened or read, for example after it has exited.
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

/// One entry of the process list: what this file needs to find a program.
struct ProcessInfo {
    pid: u32,     // process id
    parent: u32,  // id of the process that started it (it may have ended since)
    name: String, // executable file name, like "RobloxPlayerBeta.exe"
}

/// Every process of the PC (id, parent and file name), from a Toolhelp
/// snapshot.
/// Returns an empty list if the snapshot cannot be taken.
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
                parent: entry.th32ParentProcessID,
                name: String::from_utf16_lossy(&entry.szExeFile[..len]),
            });
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    list
}

/// Memory of one running process, as `processes_memory` lists it.
pub struct ProcessMemory {
    pub pid: u32,     // process id
    pub session: u32, // Windows session it runs in (as in `qwinsta`)
    pub bytes: u64,   // private memory, counted like `private_bytes`
}

/// Memory of every process of the PC, including those of other accounts:
/// `private_bytes` can't open these without admin rights, but the process
/// list Windows gives to anyone has the same number. It is how Queenbee
/// counts what a bee's session uses besides the macro and Roblox.
/// Returns an empty list if Windows refuses the list.
pub fn processes_memory() -> Vec<ProcessMemory> {
    use windows::Wdk::System::SystemInformation::{
        NtQuerySystemInformation, SystemProcessInformation,
    };
    use windows::Win32::Foundation::STATUS_INFO_LENGTH_MISMATCH;
    use windows::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;

    let mut list = Vec::new();
    // Windows tells the size it needs, but programs may start before the next
    // call: each try asks for some more. `u64` keeps the entries aligned.
    let mut buffer: Vec<u64> = vec![0; 64 * 1024];
    let mut filled = false;
    for _ in 0..5 {
        let mut needed = 0u32;
        // SAFETY: the size passed is the buffer's, in bytes.
        let status = unsafe {
            NtQuerySystemInformation(
                SystemProcessInformation,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * 8) as u32,
                &mut needed,
            )
        };
        if status == STATUS_INFO_LENGTH_MISMATCH {
            buffer = vec![0; needed as usize / 8 + 16 * 1024];
            continue;
        }
        filled = status.is_ok();
        break;
    }
    if !filled {
        return list;
    }
    let size = buffer.len() * 8;
    let mut at = 0;
    while at + size_of::<SYSTEM_PROCESS_INFORMATION>() <= size {
        // SAFETY: the entry lies inside the buffer (checked above), and any
        // bytes are a valid value of this plain struct.
        let entry = unsafe {
            buffer
                .as_ptr()
                .cast::<u8>()
                .add(at)
                .cast::<SYSTEM_PROCESS_INFORMATION>()
                .read_unaligned()
        };
        list.push(ProcessMemory {
            pid: entry.UniqueProcessId.0 as usize as u32,
            session: entry.SessionId,
            bytes: entry.PagefileUsage as u64,
        });
        if entry.NextEntryOffset == 0 {
            break;
        }
        at += entry.NextEntryOffset as usize;
    }
    list
}

/// Memory a bee's session takes besides its macro and Roblox, in MB: the
/// Windows desktop and background programs of session `session`, and the
/// Remote Desktop window `viewer` that shows it here. `job_mb` is the macro
/// and Roblox memory its agent reports, part of the session's total.
pub fn rdp_memory_mb(
    list: &[ProcessMemory],
    session: u32,
    viewer: Option<u32>,
    job_mb: u64,
) -> u64 {
    let sum = |wanted: &dyn Fn(&ProcessMemory) -> bool| -> u64 {
        list.iter().filter(|p| wanted(p)).map(|p| p.bytes).sum()
    };
    let inside = sum(&|p| p.session == session) / MB;
    let window = sum(&|p| p.session != session && Some(p.pid) == viewer) / MB;
    // The agent measured its part up to a few seconds earlier: it can be
    // more than the total when Roblox just closed.
    inside.saturating_sub(job_mb) + window
}

/// Remote Desktop session id of a process, or `None` if Windows cannot tell.
fn session_of(pid: u32) -> Option<u32> {
    let mut session = 0;
    // SAFETY: plain call with a valid out-pointer.
    unsafe { ProcessIdToSessionId(pid, &mut session) }
        .ok()
        .map(|()| session)
}

/// Session id of the process running this code.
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

/// family_here returns the programs of this session that belong to the
/// program `name`, as two lists of ids: the programs named `name`, then the
/// others, which are the programs they started (and those started in turn,
/// at any depth) and the programs named in `also`. Programs named in `skip`
/// are left out with everything they started.
///
/// A parent id can belong to a program that ended and whose id Windows gave
/// to a new one; the session check keeps such a mix-up inside this session,
/// where it only adds a window to look at.
pub fn family_here(name: &str, skip: &[&str], also: &[&str]) -> (Vec<u32>, Vec<u32>) {
    let session = current_session();
    let here: Vec<ProcessInfo> = processes()
        .into_iter()
        .filter(|p| session_of(p.pid) == session)
        .collect();
    let named =
        |p: &ProcessInfo, names: &[&str]| names.iter().any(|n| p.name.eq_ignore_ascii_case(n));
    let roots: Vec<u32> = here
        .iter()
        .filter(|p| p.name.eq_ignore_ascii_case(name))
        .map(|p| p.pid)
        .collect();
    let mut family = roots.clone();
    // One more generation at each pass, until a pass adds nobody.
    loop {
        let children: Vec<u32> = here
            .iter()
            .filter(|p| !family.contains(&p.pid) && family.contains(&p.parent) && !named(p, skip))
            .map(|p| p.pid)
            .collect();
        if children.is_empty() {
            break;
        }
        family.extend(children);
    }
    let mut others: Vec<u32> = family.split_off(roots.len());
    let browsers: Vec<u32> = here
        .iter()
        .filter(|p| named(p, also) && !roots.contains(&p.pid) && !others.contains(&p.pid))
        .map(|p| p.pid)
        .collect();
    others.extend(browsers);
    (roots, others)
}

/// Closes the programs in `names` running in this session (never another
/// session's ones). Returns how many were closed. The programs are ended at
/// once, without a chance to save; one that cannot be opened is skipped.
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

    /// The list must hold this test with about the memory `private_bytes`
    /// reads, and programs of Windows' own session, which this account
    /// can't open: that is what makes it work for the bees' accounts.
    #[test]
    fn processes_memory_sees_every_account() {
        let list = processes_memory();
        let pid = std::process::id();
        let me = list.iter().find(|p| p.pid == pid).expect("this process");
        assert_eq!(Some(me.session), current_session());
        let mine = private_bytes(pid);
        assert!(me.bytes.abs_diff(mine) < 64 * MB, "{} {mine}", me.bytes);
        assert!(list.iter().any(|p| p.session == 0 && p.bytes > MB));
    }

    /// The macro's part is taken out of the session's total, the Remote
    /// Desktop window is added, and other sessions don't count.
    #[test]
    fn rdp_memory_is_the_session_without_its_macro() {
        let process = |pid, session, mb: u64| ProcessMemory {
            pid,
            session,
            bytes: mb * MB,
        };
        let list = [
            process(10, 1, 500), // the viewer, in your session
            process(11, 1, 900), // yours
            process(20, 5, 4000), // the macro and Roblox
            process(21, 5, 1200), // Windows in the bee's session
            process(30, 6, 700), // another bee
        ];
        assert_eq!(rdp_memory_mb(&list, 5, Some(10), 4000), 1700);
        assert_eq!(rdp_memory_mb(&list, 5, None, 4000), 1200);
        assert_eq!(rdp_memory_mb(&list, 5, Some(10), 9000), 500);
        assert_eq!(rdp_memory_mb(&[], 5, Some(10), 4000), 0);
    }

    /// Starts a batch file that waits about 5 seconds as the "macro". It must
    /// show as running, use little memory, and leave no process in the bee's
    /// job after `stop`, which proves the nested job closes the whole tree.
    #[test]
    fn macro_runs_in_its_job_and_stops_with_it() {
        let job = BeeJob::new().unwrap();
        // A harmless "macro" that waits ~5 seconds.
        let script = std::env::temp_dir().join("queenbee-test-macro.bat");
        std::fs::write(&script, "@ping -n 6 127.0.0.1 >nul\r\n").unwrap();
        let macro_job = job.start_macro(&script).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert!(macro_job.is_running());
        assert!(job.memory_used_mb(&[]) < 100);
        macro_job.stop();
        std::thread::sleep(Duration::from_millis(500));
        assert!(job_process_ids(job.job).is_empty());
        let _ = std::fs::remove_file(script);
    }

    /// Starts a program outside the job, as Roblox is when Windows refuses to
    /// put it in. It must count once its name is given, only once even when
    /// named twice, and not at all otherwise.
    #[test]
    fn a_program_outside_the_job_counts_by_name() {
        let job = BeeJob::new().unwrap();
        // A copy under its own name, so no other ping of the PC counts.
        let name = format!("queenbee-outside-{}.exe", std::process::id());
        let exe = std::env::temp_dir().join(&name);
        let system = std::env::var("SystemRoot").unwrap();
        std::fs::copy(Path::new(&system).join(r"System32\ping.exe"), &exe).unwrap();
        let mut outside = std::process::Command::new(&exe)
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = outside.id();
        let unnamed = job.program_ids(&[]);
        let named = job.program_ids(&[&name, &name]);
        let listed = processes_memory()
            .iter()
            .any(|p| p.pid == pid && p.bytes > 0);
        let _ = outside.kill();
        let _ = outside.wait();
        let _ = std::fs::remove_file(exe);
        assert!(!unnamed.contains(&pid));
        assert_eq!(named.iter().filter(|id| **id == pid).count(), 1);
        assert!(listed);
    }

    /// Runs a script that allocates 400 MB under a 250 MB limit, then under a
    /// 1 GB limit. The allocation must fail in the first case and succeed in
    /// the second, so the limit really caps the programs inside the job.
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
