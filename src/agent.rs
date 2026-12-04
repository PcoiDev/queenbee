//! The agent: `queenbee.exe --agent`, started automatically in each bee
//! session when it opens (scheduled task "at log on", see `admin.rs`).
//!
//! It runs invisibly in the bee's session and:
//! 1. installs Roblox for this account if it is missing;
//! 2. starts the macro (and Bee Swarm Simulator if asked);
//! 3. keeps the macro and Roblox under the bee's memory limit (`jobs.rs`);
//! 4. restarts the macro if it crashes;
//! 5. obeys Queenbee's orders (restart / stop the macro, sign out);
//! 6. writes its status every 2 seconds so Queenbee can show it;
//! 7. keeps the session light: only Roblox and the macro (`light.rs`);
//! 8. applies the Revolution Macro settings Queenbee sends, and shows it
//!    this bee's movement profiles (`revolution.rs`);
//! 9. takes pictures of its screen while Queenbee shows it live (`live.rs`);
//! 10. in low RAM mode, sets Roblox to its lowest graphics and makes the
//!     bee's programs give back unused memory every minute (`lowram.rs`).

use std::path::Path;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Context;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Console::FreeConsole;
use windows::Win32::System::RemoteDesktop::{
    WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTSLogoffSession,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::w;

use crate::jobs::{self, BeeJob, MacroJob};
use crate::shared::{self, AgentCommand, AgentStatus, Plan};
use crate::{light, live, lowram, revolution};

/// Bee Swarm Simulator, opened through the Roblox protocol.
const BEE_SWARM_LINK: &str = "roblox://experiences/start?placeId=1537690962";
/// Programs like OneDrive start a little after logon: lighten the session
/// again this long after it opened.
const LIGHTEN_AGAIN_AFTER: Duration = Duration::from_secs(60);
/// How often the agent wakes up.
const BEAT: Duration = Duration::from_millis(250);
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
        bee_job: BeeJob::new()?,
        macro_job: None,
        wanted: false,
        last_start: None,
        message: "Agent started.".into(),
        roblox_install: None,
        after_install: AfterInstall::default(),
    };
    agent.apply_plan_limit();
    agent.on_session_start();
    let started = Instant::now();
    let mut lightened_again = false;
    // One beat every 250 ms: the usual work every 8 beats (2 seconds), a
    // picture of the screen every 2 beats while Queenbee shows it live.
    let mut beats: u32 = 0;

    loop {
        if beats.is_multiple_of(8) {
            // About once a minute: Queenbee can read this bee's profiles.
            if beats.is_multiple_of(8 * 30) {
                revolution::mirror_profiles(&agent.user, &appdata());
                if Plan::read(&agent.user).is_ok_and(|plan| plan.low_ram) {
                    agent.bee_job.trim_memory();
                }
            }
            agent.watch_install();
            if !lightened_again && started.elapsed() >= LIGHTEN_AGAIN_AFTER {
                lightened_again = true;
                agent.lighten();
            }
            agent.apply_plan_limit();
            if let Some(command) = shared::take_command(&agent.user) {
                agent.obey(command);
            }
            agent.watch_crash();
            agent.report();
        }
        if beats.is_multiple_of(2) && live::wanted(&agent.user) {
            let _ = live::write_frame(&agent.user);
        }
        beats = beats.wrapping_add(1);
        std::thread::sleep(BEAT);
    }
}

struct Agent {
    user: String,
    /// Every program of this bee, under its memory limit.
    bee_job: BeeJob,
    /// The running macro, if any.
    macro_job: Option<MacroJob>,
    /// Should the macro be running? (false after a "stop" order)
    wanted: bool,
    /// When the macro was last started, to avoid restarting it in a loop.
    last_start: Option<Instant>,
    message: String,
    /// Roblox being installed for this account, in a background thread so
    /// the agent keeps reporting and obeying meanwhile.
    roblox_install: Option<JoinHandle<anyhow::Result<()>>>,
    /// What to do once that install is done.
    after_install: AfterInstall,
}

/// What waits for Roblox to be installed.
#[derive(Default)]
struct AfterInstall {
    open_roblox: bool,
    start_macro: bool,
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

    /// Applies the memory limit from the plan, if it changed (Queenbee
    /// rewrites the plan when you change the bee's settings: live change).
    fn apply_plan_limit(&mut self) {
        let Ok(plan) = Plan::read(&self.user) else {
            return;
        };
        if plan.memory_limit_mb != self.bee_job.limit_mb()
            && let Err(e) = self.bee_job.set_limit(plan.memory_limit_mb)
        {
            self.message = format!("{e:#}");
        }
    }

    /// Strips the session down, if the plan asks for it.
    fn lighten(&mut self) {
        if Plan::read(&self.user).is_ok_and(|plan| plan.light_session) {
            self.message = light::lighten_session();
        }
    }

    fn on_session_start(&mut self) {
        self.lighten();
        light::drop_shortcut();
        if Plan::read(&self.user).is_ok_and(|plan| plan.light_session) {
            // Slow and nothing waits for it: its own thread, never joined.
            std::thread::spawn(light::remove_apps);
        }
        // Settings sent while the bee was off: before the macro starts.
        self.apply_revolution_settings();
        let Some(plan) = self.plan() else { return };
        // Roblox isn't running yet: its graphics settings can be changed.
        let summary = lowram::apply(plan.low_ram);
        if !summary.is_empty() {
            self.message = summary;
        }
        if (plan.start_macro || plan.open_roblox) && !roblox_installed() {
            // Takes a minute or two: done in the background, the rest waits.
            self.message = "Installing Roblox for this account (1-2 minutes)…".into();
            self.after_install = AfterInstall {
                open_roblox: plan.open_roblox,
                start_macro: plan.start_macro,
            };
            self.roblox_install = Some(std::thread::spawn(install_roblox));
            return;
        }
        if plan.open_roblox {
            self.open_bee_swarm();
        }
        if plan.start_macro {
            self.start_macro();
        }
    }

    fn installing_roblox(&self) -> bool {
        self.roblox_install.is_some()
    }

    /// When the Roblox install finishes: does what was waiting for it.
    fn watch_install(&mut self) {
        if !self
            .roblox_install
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
        {
            return;
        }
        let Some(install) = self.roblox_install.take() else {
            return;
        };
        let after = std::mem::take(&mut self.after_install);
        match install.join() {
            Ok(Ok(())) => {
                self.message = "Roblox installed.".into();
                if after.open_roblox {
                    self.open_bee_swarm();
                }
                if after.start_macro {
                    self.start_macro();
                }
            }
            Ok(Err(e)) => self.message = format!("Roblox install failed: {e:#}"),
            Err(_) => self.message = "Roblox install failed unexpectedly.".into(),
        }
    }

    fn open_bee_swarm(&mut self) {
        if let Err(e) = self.bee_job.open_url(BEE_SWARM_LINK) {
            self.message = format!("Cannot open Bee Swarm Simulator: {e:#}");
        }
    }

    fn obey(&mut self, command: AgentCommand) {
        match command {
            AgentCommand::StartMacro | AgentCommand::RestartMacro if self.installing_roblox() => {
                self.after_install.start_macro = true;
            }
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
                self.after_install.start_macro = false;
                self.stop_macro();
                self.message = "Macro stopped.".into();
            }
            AgentCommand::ImportSettings => {
                // Revolution writes its settings back when it runs: close it.
                let was_running = self.wanted;
                self.stop_macro();
                self.apply_revolution_settings();
                if was_running {
                    self.start_macro();
                }
            }
            AgentCommand::SignOut => {
                self.stop_macro();
                self.message = "Signing out…".into();
                self.report();
                // Sign out of this session only (not a PC shutdown).
                // SAFETY: plain call on our own session.
                let _ = unsafe {
                    WTSLogoffSession(Some(WTS_CURRENT_SERVER_HANDLE), WTS_CURRENT_SESSION, false)
                };
            }
        }
    }

    /// Applies the Revolution settings Queenbee sent, if any (the macro
    /// must be stopped).
    fn apply_revolution_settings(&mut self) {
        match revolution::apply_incoming(&self.user, &appdata()) {
            Ok(true) => self.message = "Revolution Macro settings applied.".into(),
            Ok(false) => {}
            Err(e) => self.message = format!("Cannot apply the Revolution settings: {e:#}"),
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
        match self.bee_job.start_macro(&command) {
            Ok(job) => {
                self.macro_job = Some(job);
                self.message = "Macro running.".into();
            }
            Err(e) => self.message = format!("Cannot start the macro: {e:#}"),
        }
    }

    fn stop_macro(&mut self) {
        self.wanted = false;
        if let Some(job) = self.macro_job.take() {
            job.stop();
        }
    }

    fn macro_running(&self) -> bool {
        self.macro_job.as_ref().is_some_and(MacroJob::is_running)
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

    /// Catches Roblox if it was opened outside the macro, and writes the
    /// status Queenbee shows.
    fn report(&mut self) {
        let outside = self.bee_job.adopt(jobs::ROBLOX_PLAYER);
        if outside > 0 {
            self.message =
                "Roblox runs outside the memory limit (restart it from the macro).".into();
        }
        shared::write_status(
            &self.user,
            &AgentStatus {
                updated: shared::now_seconds(),
                macro_running: self.macro_running(),
                roblox_running: self.bee_job.runs(jobs::ROBLOX_PLAYER),
                memory_used_mb: self.bee_job.memory_used_mb(),
                memory_limit_mb: self.bee_job.limit_mb(),
                message: self.message.clone(),
            },
        );
    }
}

/// `%APPDATA%` of this account.
fn appdata() -> std::path::PathBuf {
    std::env::var_os("APPDATA").unwrap_or_default().into()
}

/// Roblox installs per account: download and run the official installer
/// for this account (no admin rights needed). Blocking: run it in a thread.
fn install_roblox() -> anyhow::Result<()> {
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
                .any(|entry| entry.path().join(jobs::ROBLOX_PLAYER).exists())
        })
        .unwrap_or(false)
}
