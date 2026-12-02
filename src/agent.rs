//! The agent: `queenbee.exe --agent`, started automatically in each bee
//! session when it opens (scheduled task "at log on", see `admin.rs`).
//!
//! It runs invisibly in the bee's session and:
//! 1. installs Roblox for this account if it is missing;
//! 2. starts the macro (and Bee Swarm Simulator if asked);
//! 3. restarts the macro if it crashes;
//! 4. obeys Queenbee's orders (restart / stop the macro, sign out);
//! 5. writes its status every 2 seconds so Queenbee can show it.
//!
//! The macro runs inside a Windows "job object": a group of processes. When
//! we stop the macro we close the whole group at once, including the
//! programs it started itself (AutoHotkey, Roblox…).

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Console::FreeConsole;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JobObjectBasicAccountingInformation, QueryInformationJobObject, TerminateJobObject,
};
use windows::Win32::System::RemoteDesktop::{
    WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTSLogoffSession,
};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CreateMutexW, CreateProcessW, PROCESS_INFORMATION,
    ResumeThread, STARTUPINFOW,
};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use crate::shared::{self, AgentCommand, Plan};

/// Bee Swarm Simulator, opened through the Roblox protocol.
const BEE_SWARM_LINK: &str = "roblox://experiences/start?placeId=1537690962";
/// Official Roblox installer (installs for the current account only).
const ROBLOX_INSTALLER_URL: &str = "https://www.roblox.com/download/client?os=win";

/// Entry point of `queenbee.exe --agent`.
pub fn run() -> anyhow::Result<()> {
    // Debug builds have a console window: hide it, the agent is invisible.
    // SAFETY: plain call, failing is harmless (no console attached).
    let _ = unsafe { FreeConsole() };

    // Only one agent per session ("Local\" = this session only).
    // SAFETY: the name is a static string; the handle lives until the process ends.
    let _mutex = unsafe { CreateMutexW(None, true, w!("Local\\QueenbeeAgent"))? };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return Ok(());
    }

    let user = std::env::var("USERNAME").context("USERNAME is not set")?;
    let mut agent = Agent {
        user,
        job: None,
        wanted: false,
        last_start: None,
        message: "Agent started.".into(),
    };
    agent.on_session_start();

    loop {
        if let Some(command) = shared::take_command(&agent.user) {
            agent.obey(command);
        }
        agent.watch_crash();
        let running = agent.macro_running();
        shared::write_status(&agent.user, running, &agent.message);
        std::thread::sleep(Duration::from_secs(2));
    }
}

struct Agent {
    user: String,
    /// The running macro, if any.
    job: Option<MacroJob>,
    /// Should the macro be running? (false after a "stop" order)
    wanted: bool,
    /// When the macro was last started, to avoid restarting it in a loop.
    last_start: Option<Instant>,
    message: String,
}

impl Agent {
    fn plan(&mut self) -> Option<Plan> {
        match Plan::read(&self.user) {
            Ok(plan) => Some(plan),
            Err(e) => {
                self.message = format!("No plan for this bee: {e:#}");
                None
            }
        }
    }

    fn on_session_start(&mut self) {
        let Some(plan) = self.plan() else { return };
        if (plan.start_macro || plan.open_roblox)
            && let Err(e) = ensure_roblox_installed()
        {
            self.message = format!("Roblox install failed: {e:#}");
        }
        if plan.open_roblox {
            crate::shell::open_url(BEE_SWARM_LINK);
        }
        if plan.start_macro {
            self.start_macro();
        }
    }

    fn obey(&mut self, command: AgentCommand) {
        match command {
            AgentCommand::StartMacro => {
                if !self.macro_running() {
                    self.start_macro();
                }
            }
            AgentCommand::RestartMacro => {
                self.stop_macro();
                self.start_macro();
            }
            AgentCommand::StopMacro => {
                self.stop_macro();
                self.message = "Macro stopped.".into();
            }
            AgentCommand::SignOut => {
                self.stop_macro();
                shared::write_status(&self.user, false, "Signing out…");
                // Sign out of this session only (not a PC shutdown).
                // SAFETY: plain call on our own session.
                let _ = unsafe {
                    WTSLogoffSession(Some(WTS_CURRENT_SERVER_HANDLE), WTS_CURRENT_SESSION, false)
                };
            }
        }
    }

    fn start_macro(&mut self) {
        let Some(plan) = self.plan() else { return };
        let Some(command) = plan.macro_command else {
            self.message = "No macro configured.".into();
            return;
        };
        self.wanted = true;
        self.last_start = Some(Instant::now());
        match MacroJob::start(&command) {
            Ok(job) => {
                self.job = Some(job);
                self.message = "Macro running.".into();
            }
            Err(e) => self.message = format!("Cannot start the macro: {e:#}"),
        }
    }

    fn stop_macro(&mut self) {
        self.wanted = false;
        if let Some(job) = self.job.take() {
            job.stop();
        }
    }

    fn macro_running(&self) -> bool {
        self.job.as_ref().is_some_and(MacroJob::is_running)
    }

    /// Restarts the macro if it closed on its own (crash), at most once
    /// every 30 seconds.
    fn watch_crash(&mut self) {
        let recently_started = self
            .last_start
            .is_some_and(|at| at.elapsed() < Duration::from_secs(30));
        if self.wanted && !self.macro_running() && !recently_started {
            self.message = "The macro closed: restarting it.".into();
            self.start_macro();
        }
    }
}

/// A macro and every program it starts, grouped in a job object.
struct MacroJob {
    job: HANDLE,
}

impl MacroJob {
    /// Starts `command` (a .bat or .exe) inside a new job.
    fn start(command: &Path) -> anyhow::Result<Self> {
        let is_script = command
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("bat") || ext.eq_ignore_ascii_case("cmd"));
        // .bat files are run by cmd.exe, without showing its black window.
        let (command_line, flags) = if is_script {
            (
                format!("cmd.exe /c \"{}\"", command.display()),
                CREATE_SUSPENDED | CREATE_NO_WINDOW,
            )
        } else {
            (format!("\"{}\"", command.display()), CREATE_SUSPENDED)
        };
        let directory = HSTRING::from(command.parent().unwrap_or(Path::new(".")).as_os_str());
        // CreateProcessW may modify the command line buffer: give it a copy.
        let mut command_line: Vec<u16> = command_line.encode_utf16().chain([0]).collect();

        // SAFETY: every pointer refers to a local that outlives the calls;
        // handles are closed exactly once.
        unsafe {
            let job = CreateJobObjectW(None, PCWSTR::null())?;
            let startup = STARTUPINFOW {
                cb: size_of::<STARTUPINFOW>() as u32,
                ..Default::default()
            };
            let mut process = PROCESS_INFORMATION::default();
            // Started "suspended": it can't start child processes before
            // being placed in the job, so none escape.
            let created = CreateProcessW(
                PCWSTR::null(),
                Some(PWSTR(command_line.as_mut_ptr())),
                None,
                None,
                false,
                flags,
                None,
                &directory,
                &startup,
                &mut process,
            );
            if let Err(e) = created {
                let _ = CloseHandle(job);
                return Err(e).with_context(|| format!("cannot run {}", command.display()));
            }
            let assigned = AssignProcessToJobObject(job, process.hProcess);
            ResumeThread(process.hThread);
            let _ = CloseHandle(process.hThread);
            let _ = CloseHandle(process.hProcess);
            assigned?;
            Ok(Self { job })
        }
    }

    /// At least one process of the group is still alive.
    fn is_running(&self) -> bool {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: `info` is the right structure for this information class.
        let ok = unsafe {
            QueryInformationJobObject(
                Some(self.job),
                JobObjectBasicAccountingInformation,
                (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                None,
            )
        };
        ok.is_ok() && info.ActiveProcesses > 0
    }

    /// Closes every process of the group.
    fn stop(self) {
        // SAFETY: `self.job` is a valid job handle (closed in `Drop`).
        let _ = unsafe { TerminateJobObject(self.job, 1) };
    }
}

impl Drop for MacroJob {
    fn drop(&mut self) {
        // SAFETY: the handle was created by CreateJobObjectW and is closed once.
        let _ = unsafe { CloseHandle(self.job) };
    }
}

/// Roblox installs per account. If this account doesn't have it yet,
/// download and run the official installer (no admin rights needed).
fn ensure_roblox_installed() -> anyhow::Result<()> {
    if roblox_installed() {
        return Ok(());
    }
    let user = std::env::var("USERNAME").unwrap_or_default();
    shared::write_status(&user, false, "Installing Roblox for this account…");

    let installer = std::env::temp_dir().join("RobloxPlayerInstaller.exe");
    let mut response = crate::rdpwrapkit::http_agent()
        .get(ROBLOX_INSTALLER_URL)
        .header("User-Agent", "Queenbee")
        .call()
        .context("cannot download the Roblox installer")?;
    let mut reader = response
        .body_mut()
        .with_config()
        .limit(200 * 1024 * 1024)
        .reader();
    let mut file = std::fs::File::create(&installer)?;
    std::io::copy(&mut reader, &mut file)?;
    drop(file);

    let status = std::process::Command::new(&installer).status()?;
    let _ = std::fs::remove_file(&installer);
    if !roblox_installed() {
        anyhow::bail!("the installer finished (code {status}) but Roblox is still missing");
    }
    Ok(())
}

/// Roblox is installed for this account when a version folder contains
/// RobloxPlayerBeta.exe.
fn roblox_installed() -> bool {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return false;
    };
    let versions = Path::new(&local).join(r"Roblox\Versions");
    std::fs::read_dir(versions)
        .map(|entries| {
            entries
                .flatten()
                .any(|entry| entry.path().join("RobloxPlayerBeta.exe").exists())
        })
        .unwrap_or(false)
}
