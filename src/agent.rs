//! agent.rs runs the agent, `queenbee.exe --agent`, which starts
//! automatically in each bee session when it opens (scheduled task "at log
//! on", see `admin.rs`) and drives that session until it closes.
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
//!     bee's programs give back unused memory every minute (`lowram.rs`);
//! 11. shows Queenbee its Revolution Macro window and passes it your clicks
//!     and keys, on a thread of its own (`macroview.rs`);
//! 12. gives its place to the agent of a newer Queenbee, with the macro
//!     still running (`handover.rs`).
//!
//! Queenbee and the agent never talk directly. Queenbee writes the bee's
//! plan and leaves orders as files in the shared folder; the agent reads them
//! on its next check and writes its status back (`shared.rs`). One loop does
//! all of this, so the agent's state is only changed from that loop.
//!
//! Installing Roblox is the one slow job, so it runs on its own thread while
//! the loop keeps reporting and obeying. What should happen after the install
//! is kept in `AfterInstall`, and orders received meanwhile change it instead
//! of acting at once: a "start" during the install is remembered, and a
//! "stop" cancels a start that was waiting. The loop checks the thread every
//! two seconds and runs what is left when it finishes.

use std::path::Path;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Context;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Console::FreeConsole;
use windows::Win32::System::RemoteDesktop::{
    WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION, WTSLogoffSession,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::w;

use crate::handover::{self, Handover};
use crate::jobs::{self, BeeJob, MacroJob};
use crate::macrolog::{MacroLog, MacroState, TurnedOff};
use crate::shared::{self, AgentCommand, AgentStatus, Plan};
use crate::{hotkey, light, live, lowram, macroview, revolution, robloxlog};

/// Bee Swarm Simulator, opened through the Roblox protocol when the plan asks
/// the agent to open Roblox.
const BEE_SWARM_LINK: &str = "roblox://experiences/start?placeId=1537690962";
/// Programs like OneDrive start a little after logon: lighten the session
/// again this long after it opened.
const LIGHTEN_AGAIN_AFTER: Duration = Duration::from_secs(60);
/// How often the agent wakes up. The loop in `run` counts these beats to
/// space out its other work.
const BEAT: Duration = Duration::from_millis(250);
/// Official Roblox installer (installs for the current account only),
/// downloaded by `install_roblox` when Roblox is missing.
const ROBLOX_INSTALLER_URL: &str = "https://www.roblox.com/download/client?os=win";

/// How long after a failed handover the agent tries again.
const HAND_OVER_AGAIN: Duration = Duration::from_secs(60);
/// How long an agent that takes over waits for the old one to exit.
const OLD_AGENT_EXIT: Duration = Duration::from_secs(15);

/// Entry point of `queenbee.exe --agent`; `args` is what follows it: nothing
/// at logon, or what an older agent hands over (`handover.rs`). Returns `Ok(())` right away when
/// another agent already runs in this session. Otherwise it never returns
/// once the loop starts: the agent lives until the session closes or Windows
/// ends it.
///
/// It fails before the loop when the single-agent mutex, `USERNAME` or the
/// bee's job object cannot be obtained, or when what is handed over can't be
/// used; `main.rs` prints that error.
pub fn run(args: &[String]) -> anyhow::Result<()> {
    // Debug builds have a console window: hide it, the agent is invisible.
    // SAFETY: plain call, failing is harmless (no console attached).
    let _ = unsafe { FreeConsole() };

    let handover = Handover::parse(args)?;
    let mut agent = match handover {
        Some(handover) => Agent::take_over(handover)?,
        None => {
            // The mutex is held until the process ends.
            if single_agent(Duration::ZERO)?.is_none() {
                return Ok(());
            }
            Agent::new(BeeJob::new()?)?
        }
    };
    agent.apply_plan_limit();
    // Its own thread: it polls every 10 ms while Queenbee shows the view,
    // and never touches the agent's state.
    let view_user = agent.user.clone();
    std::thread::spawn(move || macroview::serve(&view_user));
    // The Live section's pictures, in a thread of their own too, so a slow
    // screen copy never delays the agent's work.
    let live_user = agent.user.clone();
    std::thread::spawn(move || live::serve(&live_user));
    // An agent that took over finds its session ready.
    if handover.is_none() {
        // Turned off while the session was still signing in: sign out before
        // anything opens. Any other order waits for the loop below.
        if shared::pending_command(&agent.user) == Some(AgentCommand::SignOut) {
            let _ = shared::take_command(&agent.user);
            agent.obey(AgentCommand::SignOut);
        } else {
            agent.on_session_start();
        }
    }
    let started = Instant::now();
    let mut lightened_again = handover.is_some();
    // One beat every 250 ms: the usual work every 8 beats (2 seconds).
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
            agent.watch_log();
            agent.watch_crash();
            agent.watch_resume();
            agent.report();
            agent.watch_update();
        }
        // Wrapping back to 0 after about 34 years of beats is harmless: the
        // counter only decides which work runs on this beat.
        beats = beats.wrapping_add(1);
        std::thread::sleep(BEAT);
    }
}

/// Takes the mutex that keeps one agent per session, trying for up to `wait`,
/// or returns `None` while another agent has it. Windows frees it when this
/// process ends.
fn single_agent(wait: Duration) -> anyhow::Result<Option<HANDLE>> {
    let end = Instant::now() + wait;
    loop {
        // "Local\" = this session only.
        // SAFETY: the name is a static string; GetLastError is read right
        // after the call, which sets it when the mutex existed.
        let (mutex, taken) = unsafe {
            let mutex = CreateMutexW(None, false, w!("Local\\QueenbeeAgent"))?;
            (mutex, GetLastError() == ERROR_ALREADY_EXISTS)
        };
        if !taken {
            return Ok(Some(mutex));
        }
        // Kept open, it would hold the name after the other agent is gone.
        // SAFETY: opened above, closed once.
        let _ = unsafe { CloseHandle(mutex) };
        if Instant::now() >= end {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Size and date of the agent's file, which change when Queenbee puts a newer
/// one there. `None` while it can't be read.
fn agent_file() -> Option<(u64, std::time::SystemTime)> {
    let meta = shared::agent_exe().metadata().ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// State of the agent between two beats. Only `run`'s loop and the methods
/// it calls touch it, on the agent's main thread.
struct Agent {
    user: String, // Windows account name of this bee, from `USERNAME`
    /// Every program of this bee, under its memory limit.
    bee_job: BeeJob,
    /// The running macro, if any.
    macro_job: Option<MacroJob>,
    /// Should the macro be running? (false after a "stop" order)
    wanted: bool,
    /// When the macro was last started, to avoid restarting it in a loop.
    last_start: Option<Instant>,
    /// The same moment as a date, taken just before the launch, to find the
    /// log that run writes (`Resume`).
    opened_at: std::time::SystemTime,
    /// What Revolution's log says of the macro, to leave one you turned off.
    macro_log: MacroLog,
    /// The stop that log tells, while the macro is stopped or closed there.
    off: Option<TurnedOff>,
    /// Last message worth showing in Queenbee; each step overwrites it and
    /// `report` sends the current one with the status.
    message: String,
    /// Roblox being installed for this account, in a background thread so
    /// the agent keeps reporting and obeying meanwhile.
    roblox_install: Option<JoinHandle<anyhow::Result<()>>>,
    /// What to do once that install is done.
    after_install: AfterInstall,
    /// A macro restarted after it closed on its own, waiting to be set
    /// running again (see `watch_resume`).
    resume: Option<Resume>,
    /// Crashed macros `watch_crash` restarted, reported in the status.
    restarts: u32,
    /// Follows Roblox's log for a lost game server, reported in the status.
    disconnect: robloxlog::DisconnectWatch,
    /// The agent's file this agent was started from (`agent_file`).
    file: Option<(u64, std::time::SystemTime)>,
    /// When the last handover failed, if one did.
    hand_over_failed: Option<Instant>,
}

/// Resume follows a macro that was just opened until it runs: one that
/// `watch_crash` restarted, or one opened while the plan's
/// `start_gathering` asks for it to gather at once. Revolution opens idle
/// and resumes by itself only when it knows it crashed, so without this the
/// bee would stand still until someone pressed Start.
struct Resume {
    started: Instant,                  // when the macro was opened
    started_at: std::time::SystemTime, // the same moment, to compare file dates
    loaded: Option<Instant>,           // when Revolution's log first said "Macro Loaded"
    pressed: Option<Instant>,          // when Start was last pressed
    tries: u32,                        // how many times it was pressed
    in_place: bool,                    // already open and stopped: only Start is missing
    after_crash: bool,                 // reopened by `watch_crash` or a fix, not opened on request
}

impl Resume {
    /// Starts following the macro `start_macro` opened at `opened_at` (just
    /// before it was launched, so its new log is always later); `after_crash`
    /// only changes the messages `watch_resume` writes.
    fn new(opened_at: std::time::SystemTime, after_crash: bool) -> Self {
        Self {
            started: Instant::now(),
            started_at: opened_at,
            loaded: None,
            pressed: None,
            tries: 0,
            in_place: false,
            after_crash,
        }
    }

    /// Follows a macro stopped in a Revolution still open: there is nothing
    /// to load, so Start is pressed at once.
    fn in_place() -> Self {
        let now = Instant::now();
        Self {
            loaded: Some(now.checked_sub(REVOLUTION_GRACE).unwrap_or(now)),
            in_place: true,
            ..Self::new(std::time::SystemTime::now(), false)
        }
    }
}

/// Said while the macro is off because you stopped it in Revolution.
const STOPPED_BY_YOU: &str =
    "You stopped the macro in Revolution: it stays stopped until you start it.";

/// How long `watch_resume` waits for a restarted macro before it presses
/// Start anyway. Revolution loads in about 10 seconds; a busy PC may take
/// several times longer.
const RESUME_GIVE_UP: Duration = Duration::from_secs(120);
/// How long Start is pressed again while the macro doesn't start. Windows
/// refuses keys while the session takes no input (its window still
/// connecting, or locked for a moment), and Revolution misses a key pressed
/// while another window has the focus: both usually pass, and giving up at
/// the first press left the macro idle for good.
const PRESS_GIVE_UP: Duration = Duration::from_secs(10 * 60);
/// How long after "Macro Loaded" Revolution gets to resume by itself before
/// Start is pressed. Its own crash recovery starts within 2 seconds.
const REVOLUTION_GRACE: Duration = Duration::from_secs(6);
/// How long after Start was pressed it is pressed again, if Revolution's log
/// doesn't say it started. It writes "Starting Macro" within a second, so
/// a started macro never gets the key twice.
const PRESS_AGAIN: Duration = Duration::from_secs(5);

/// What `watch_resume` does now about the macro it follows.
#[derive(Debug, PartialEq, Eq)]
enum ResumeStep {
    Wait,    // too early: look again at the next check
    Started, // the macro runs, nothing left to do
    Press,   // press Start
}

/// clicks_start tells how Start is pressed at try number `tries` (from 0):
/// by clicking Revolution's button, or (`false`) with its key. The key only
/// gets through for sure while Revolution is `in_front`, so it goes first
/// then, and the click goes first otherwise. They take turns after that,
/// whatever made the first one fail.
fn clicks_start(tries: u32, in_front: bool) -> bool {
    (tries % 2 == 1) == in_front
}

/// resume_step decides the next step from Revolution's `log` and from how
/// long ago it was opened, said it was loaded, and last got the Start key.
fn resume_step(
    log: &str,
    opened: Duration,
    loaded: Option<Duration>,
    pressed: Option<Duration>,
) -> ResumeStep {
    if log.contains("Starting Macro") {
        return ResumeStep::Started;
    }
    let ready = loaded.is_some_and(|ago| ago >= REVOLUTION_GRACE) || opened >= RESUME_GIVE_UP;
    let just_pressed = pressed.is_some_and(|ago| ago < PRESS_AGAIN);
    if ready && !just_pressed {
        ResumeStep::Press
    } else {
        ResumeStep::Wait
    }
}

/// What waits for Roblox to be installed. The default, both `false`, means
/// nothing waits.
#[derive(Default)]
struct AfterInstall {
    open_roblox: bool, // open Bee Swarm Simulator after the install
    start_macro: bool, // start the macro after the install
}

impl Agent {
    /// Returns an agent with nothing started yet, over `bee_job`. It fails
    /// when `USERNAME` is not set.
    fn new(bee_job: BeeJob) -> anyhow::Result<Self> {
        Ok(Self {
            user: std::env::var("USERNAME").context("USERNAME is not set")?,
            bee_job,
            macro_job: None,
            wanted: false,
            last_start: None,
            opened_at: std::time::SystemTime::now(),
            macro_log: MacroLog::new(std::time::SystemTime::now()),
            off: None,
            message: "Agent started.".into(),
            roblox_install: None,
            after_install: AfterInstall::default(),
            resume: None,
            restarts: 0,
            disconnect: robloxlog::DisconnectWatch::default(),
            file: agent_file(),
            hand_over_failed: None,
        })
    }

    /// Takes the place of the agent that wrote `handover`, with its macro as
    /// it is. The old agent is told only once everything it left is in hand,
    /// so an error before that leaves it in place; this then waits for it to
    /// exit, since one agent at a time may take orders.
    fn take_over(handover: Handover) -> anyhow::Result<Self> {
        let mut agent = Self::new(BeeJob::from_shared(handover.bee_job)?)?;
        agent.macro_job = handover.macro_job.map(MacroJob::from_shared).transpose()?;
        agent.wanted = handover.wanted;
        agent.restarts = handover.restarts;
        if agent.macro_running() {
            // Opened before this agent: its log is the newest there is.
            agent.macro_log = MacroLog::new(std::time::UNIX_EPOCH);
            // Who stopped it was the old agent's to see.
            if shared::read_status(&agent.user).is_some_and(|status| status.macro_off_by_you) {
                agent.off = Some(TurnedOff::by_you_at(std::time::SystemTime::now()));
            }
        }
        agent.message = if agent.off_by_you() {
            STOPPED_BY_YOU.into()
        } else if agent.macro_running() {
            "Macro running.".into()
        } else {
            "Queenbee's agent was updated.".into()
        };
        handover::ready(handover.from)?;
        if single_agent(OLD_AGENT_EXIT)?.is_none() {
            anyhow::bail!("the old agent is still there");
        }
        Ok(agent)
    }

    /// Gives the session to the agent of a newer Queenbee once its file is in
    /// place, then exits; the macro goes on. It waits while something only
    /// this agent knows about is under way: Roblox being installed, or a
    /// macro being started. When the new agent doesn't take over, this one
    /// stays and tries again after `HAND_OVER_AGAIN`.
    fn watch_update(&mut self) {
        if self.installing_roblox() || self.resume.is_some() {
            return;
        }
        let now = agent_file();
        let waiting = self
            .hand_over_failed
            .is_some_and(|at| at.elapsed() < HAND_OVER_AGAIN);
        if now.is_none() || now == self.file || waiting {
            return;
        }
        if self
            .hand_over(&mut std::process::Command::new(shared::agent_exe()))
            .is_ok()
        {
            std::process::exit(0);
        }
        self.hand_over_failed = Some(Instant::now());
    }

    /// Starts `command` with what `Handover` carries and returns once it is
    /// ready to take over; the caller must then exit.
    fn hand_over(&self, command: &mut std::process::Command) -> anyhow::Result<()> {
        let result = self.share_jobs(true).and_then(|(bee_job, macro_job)| {
            let handover = Handover {
                from: std::process::id(),
                bee_job,
                macro_job,
                wanted: self.wanted,
                restarts: self.restarts,
            };
            handover::start(command.args(handover.args()))
        });
        if result.is_err() {
            let _ = self.share_jobs(false);
        }
        result
    }

    /// Lets a new process inherit the jobs, or not any more, and returns
    /// their handles' numbers.
    fn share_jobs(&self, on: bool) -> anyhow::Result<(usize, Option<usize>)> {
        let macro_job = self.macro_job.as_ref().map(|job| job.share(on));
        Ok((self.bee_job.share(on)?, macro_job.transpose()?))
    }

    /// Reads this bee's plan. Returns `None` and puts the error in the status
    /// message when the plan cannot be read or parsed.
    fn plan(&mut self) -> Option<Plan> {
        match Plan::read(&self.user) {
            Ok(plan) => Some(plan),
            Err(e) => {
                self.message = format!("No plan for this session: {e:#}");
                None
            }
        }
    }

    /// Applies the memory limit from the plan, if it changed (Queenbee
    /// rewrites the plan when you change the bee's settings: live change).
    /// A missing plan changes nothing; a refused limit goes to the status
    /// message and is tried again on the next check.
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

    /// Strips the session down, if the plan asks for it (accounts Queenbee
    /// created). The summary of `light::lighten_session` becomes the message.
    fn lighten(&mut self) {
        if Plan::read(&self.user).is_ok_and(|plan| plan.light_session) {
            self.message = light::lighten_session();
        }
    }

    /// Does what a newly opened session needs, in order: lighten it, put the
    /// Drop shortcut on the desktop, start removing apps, apply waiting
    /// Revolution settings, low RAM settings and the FPS cap, then open
    /// Roblox and start
    /// the macro as the plan asks. Settings come first because the macro and
    /// Roblox read them when they start.
    ///
    /// When Roblox is missing and something needs it, the install starts on
    /// its own thread and the rest waits in `after_install`. Without a
    /// readable plan it stops after the Revolution settings.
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
        let summary = lowram::cap_fps(plan.fps_cap);
        if !summary.is_empty() {
            self.message = summary;
        }
        // Revolution sets Roblox's frame rate itself, from its own setting:
        // it gets the same cap. It isn't running yet, so the file can change.
        if plan.fps_cap > 0
            && let Err(e) = revolution::set_roblox_fps(&self.user, plan.fps_cap)
        {
            self.message = format!("Cannot set Revolution's FPS: {e:#}");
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
            self.follow_start();
        }
    }

    /// Reports whether the Roblox install thread is still owned by the agent.
    fn installing_roblox(&self) -> bool {
        self.roblox_install.is_some()
    }

    /// When the Roblox install finishes: does what was waiting for it.
    /// Called every two seconds; it does nothing while the thread still runs
    /// or when no install was started.
    ///
    /// The thread is joined only once it has finished, so the loop never
    /// blocks. `after_install` is taken and reset at that point, which means
    /// orders received after this call act directly instead of waiting.
    ///
    /// A failed install, or a panic in the install thread, ends in a status
    /// message and drops what was waiting: Roblox and the macro stay closed
    /// until the next order or session.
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
                    self.follow_start();
                }
            }
            Ok(Err(e)) => self.message = format!("Roblox install failed: {e:#}"),
            Err(_) => self.message = "Roblox install failed unexpectedly.".into(),
        }
    }

    /// Opens Bee Swarm Simulator inside the bee's job, so Roblox counts
    /// against the memory limit. An error goes to the status message.
    fn open_bee_swarm(&mut self) {
        if let Err(e) = self.bee_job.open_url(BEE_SWARM_LINK) {
            self.message = format!("Cannot open Bee Swarm Simulator: {e:#}");
        }
    }

    /// Carries out one order from Queenbee. While Roblox is being installed,
    /// "start" and "restart" only mark the macro to start after the install,
    /// and "stop" cancels that mark as well as stopping a running macro.
    ///
    /// "Sign out" writes a last status before signing the session out, so
    /// Queenbee sees the reason before the agent ends with the session.
    fn obey(&mut self, command: AgentCommand) {
        match command {
            AgentCommand::StartMacro | AgentCommand::RestartMacro if self.installing_roblox() => {
                self.after_install.start_macro = true;
            }
            AgentCommand::StartMacro => {
                if !self.macro_running() {
                    self.start_macro();
                    self.follow_start();
                } else if self.macro_log.state() == MacroState::Paused {
                    // Start doesn't resume a paused macro for sure: it is
                    // opened again.
                    self.stop_macro();
                    self.start_macro();
                    self.follow_restart();
                } else if self.macro_log.turned_off() {
                    self.wanted = true;
                    self.message = "Starting the macro…".into();
                    self.resume = Some(Resume::in_place());
                }
            }
            // Both are fixes for a bee that was farming: Revolution opens
            // idle after a requested restart (it only resumes by itself after
            // a crash), so Start is pressed once it loaded, as after a crash.
            AgentCommand::RestartMacro => {
                self.stop_macro();
                self.start_macro();
                self.follow_restart();
            }
            AgentCommand::RestartRoblox => {
                // Roblox may run outside the macro's group: close it here
                // by name, then the macro, which opens Roblox again and
                // joins the game when it starts.
                self.stop_macro();
                jobs::close_here(&[jobs::ROBLOX_PLAYER]);
                self.start_macro();
                self.follow_restart();
                self.message = "Roblox restarted.".into();
            }
            AgentCommand::StopMacro => {
                self.after_install.start_macro = false;
                self.stop_macro();
                self.message = "Macro stopped.".into();
            }
            AgentCommand::ImportSettings => {
                // Revolution writes its settings back when it runs: close it.
                let was_running = self.wanted;
                let turned_off = self.off_by_you();
                self.stop_macro();
                self.apply_revolution_settings();
                if was_running {
                    self.start_macro();
                    // Reopened like a macro opened at startup: "Start macro
                    // when opened" decides, unless you had stopped it.
                    if !turned_off {
                        self.follow_start();
                    }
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

    /// Starts the macro command from the plan in a new nested job. It marks
    /// the macro as wanted and records the start time before trying, so a
    /// failed start is retried by `watch_crash` 30 seconds later.
    ///
    /// Does nothing but set the message when the plan cannot be read or has
    /// no macro. It does not check for a macro already running; callers stop
    /// it first or check `macro_running`.
    fn start_macro(&mut self) {
        let Some(plan) = self.plan() else { return };
        let Some(command) = plan.macro_command else {
            self.message = "No macro configured.".into();
            return;
        };
        self.wanted = true;
        // Whoever opens the macro says whether to follow it.
        self.resume = None;
        self.last_start = Some(Instant::now());
        self.opened_at = std::time::SystemTime::now();
        self.macro_log = MacroLog::new(self.opened_at);
        self.off = None;
        match self.bee_job.start_macro(&command) {
            Ok(job) => {
                self.macro_job = Some(job);
                self.message = "Macro running.".into();
            }
            Err(e) => self.message = format!("Cannot start the macro: {e:#}"),
        }
    }

    /// Has `watch_resume` press the macro's Start key once the macro just
    /// opened has loaded, when the plan's `start_gathering` asks for it
    /// ("Start macro when opened" in Queenbee). A macro that failed to open,
    /// or an unreadable plan, starts nothing.
    fn follow_start(&mut self) {
        let gather = Plan::read(&self.user).is_ok_and(|plan| plan.start_gathering);
        if gather && self.macro_running() {
            self.resume = Some(Resume::new(self.opened_at, false));
        }
    }

    /// Has `watch_resume` set the macro just reopened by a fix running
    /// again, whatever "Start macro when opened" says: it was farming.
    fn follow_restart(&mut self) {
        if self.macro_running() {
            self.resume = Some(Resume::new(self.opened_at, true));
        }
    }

    /// Closes the macro and everything it started, and marks it as not
    /// wanted so `watch_crash` leaves it closed.
    fn stop_macro(&mut self) {
        self.wanted = false;
        self.resume = None;
        if let Some(job) = self.macro_job.take() {
            job.stop();
        }
    }

    /// Reports whether the macro started by this agent still runs.
    fn macro_running(&self) -> bool {
        self.macro_job.as_ref().is_some_and(MacroJob::is_running)
    }

    /// Reads what Revolution's log says of the macro and follows what you did
    /// there: a macro you closed is not wanted any more, so `watch_crash`
    /// leaves it closed, and one started again is. One stopped or closed
    /// while you weren't using the session is a bug's: nothing changes.
    fn watch_log(&mut self) {
        let before = self.macro_log.state();
        // Before the log: what closed writes its last lines first.
        let running = self.macro_running();
        self.macro_log.update(&self.user);
        let state = self.macro_log.state();
        if !self.macro_log.turned_off() {
            if self.off.is_some() && state == MacroState::Running {
                self.message = "Macro running.".into();
            }
            self.off = None;
            if running && state == MacroState::Running {
                self.wanted = true;
            }
            return;
        }
        // A stop of yours stays yours; another one is judged again when more
        // happens, like you closing a macro that had stopped on a bug.
        if state != before && !self.off_by_you() {
            self.off = Some(TurnedOff::new(std::time::SystemTime::now()));
            if running {
                self.message = "The macro stopped in Revolution.".into();
            }
        }
        let known = self.off_by_you();
        if let Some(off) = &mut self.off {
            off.judge(shared::in_use_at(&self.user));
        }
        if !self.off_by_you() {
            return;
        }
        if self.wanted && !running {
            self.wanted = false;
            self.resume = None;
            self.message = "You closed the macro: it stays closed until you start it.".into();
        } else if running && !known {
            self.message = STOPPED_BY_YOU.into();
        }
    }

    /// Reports whether you turned the macro off in Revolution.
    fn off_by_you(&self) -> bool {
        self.off.is_some_and(|off| off.by_you())
    }

    /// Restarts the macro if it closed on its own (crash), at most once
    /// every 30 seconds, then hands it to `watch_resume` so it runs again.
    /// A macro that hits the bee's memory limit is refused memory by
    /// Windows and usually closes this way, so the message says so.
    fn watch_crash(&mut self) {
        let recently_started = self
            .last_start
            .is_some_and(|at| at.elapsed() < Duration::from_secs(30));
        let undecided = self
            .off
            .is_some_and(|off| off.undecided(std::time::SystemTime::now()));
        if self.wanted && !self.macro_running() && !recently_started && !undecided {
            self.start_macro();
            if self.macro_running() {
                self.message =
                    "The macro closed (often: it reached the session's memory limit). Restarted it."
                        .into();
                self.resume = Some(Resume::new(self.opened_at, true));
                self.restarts += 1;
            }
        }
    }

    /// Presses the macro's Start key once the macro `resume` follows (one
    /// restarted after a crash, or one opened with `start_gathering`) is
    /// ready, unless it started running by itself. Called every two
    /// seconds; it does nothing when no macro is being followed.
    ///
    /// Revolution writes a new log at each start. Once that log says "Macro
    /// Loaded", Revolution gets `REVOLUTION_GRACE` to resume on its own
    /// ("Starting Macro" in the log), which it does after a crash it noticed;
    /// otherwise Start is pressed, with Revolution's window in front. After
    /// `RESUME_GIVE_UP`, Start is pressed whatever the log says.
    ///
    /// Start is pressed with its key or by clicking its button, in turns
    /// (`clicks_start`). Neither proves anything: Revolution can miss the key,
    /// and the button can be somewhere else. The follow-up
    /// ends when its log says "Starting Macro"; until then Start is pressed
    /// again every `PRESS_AGAIN`, or at the next call when Windows refused
    /// the key, for up to `PRESS_GIVE_UP`. Without a log to check, Start is
    /// pressed only once: pressing it again could disturb a running macro.
    ///
    /// `stop_macro` and `start_macro` end the follow-up too. A macro that
    /// doesn't seem to run only pauses it: if it really closed, `watch_crash`
    /// opens it again and follows the new one.
    fn watch_resume(&mut self) {
        if !self.macro_running() {
            return;
        }
        let Some(resume) = &mut self.resume else {
            return;
        };
        let after_crash = resume.after_crash;
        let log = if resume.in_place {
            // Its log tells the starts before the stop too: only what the
            // macro does now counts.
            let running = self.macro_log.state() == MacroState::Running;
            Some(if running { "Starting Macro" } else { "" }.to_owned())
        } else {
            revolution::latest_log(&self.user, resume.started_at)
        };
        let text = log.as_deref().unwrap_or_default();
        if text.contains("Macro Loaded") && resume.loaded.is_none() {
            resume.loaded = Some(Instant::now());
        }
        let opened = resume.started.elapsed();
        let step = resume_step(
            text,
            opened,
            resume.loaded.map(|at| at.elapsed()),
            resume.pressed.map(|at| at.elapsed()),
        );
        match step {
            ResumeStep::Wait => return,
            ResumeStep::Started => {
                self.message = match (after_crash, resume.pressed.is_some()) {
                    (true, true) => "The macro restarted and was started again.",
                    (true, false) => "The macro restarted and resumed by itself.",
                    (false, _) => "The macro started.",
                }
                .into();
                self.resume = None;
                return;
            }
            ResumeStep::Press => {}
        }
        let give_up = opened >= RESUME_GIVE_UP;
        let press_give_up = opened >= PRESS_GIVE_UP;
        let key = revolution::start_hotkey(&self.user);
        let in_front = macroview::bring_to_front();
        // Without a window to click, the key is all there is.
        let pressed = if clicks_start(resume.tries, in_front) && macroview::click_start() {
            Ok(())
        } else {
            hotkey::parse(&key).and_then(|key| hotkey::press(&key))
        };
        resume.tries += 1;
        match pressed {
            Ok(()) if log.is_none() => {
                self.message = "Pressed Start in Revolution.".into();
                self.resume = None;
            }
            Ok(()) if press_give_up => {
                self.message =
                    "Revolution is open but doesn't start by itself: press Start in it.".into();
                self.resume = None;
            }
            Ok(()) => {
                self.message = if resume.pressed.is_some() {
                    "Revolution didn't start yet: pressed Start again."
                } else {
                    "Pressed Start in Revolution."
                }
                .into();
                resume.pressed = Some(Instant::now());
            }
            Err(e) if press_give_up => {
                self.message = if after_crash {
                    format!("The macro restarted but could not be started: {e:#}")
                } else {
                    format!("Revolution opened but the macro could not be started: {e:#}")
                };
                self.resume = None;
            }
            // Tried again at the next check, until `PRESS_GIVE_UP`.
            Err(e) => {
                if give_up {
                    self.message = format!("Waiting to press {key} in this session: {e:#}");
                }
            }
        }
    }

    /// Catches Roblox if it was opened outside the macro, and writes the
    /// status Queenbee shows. Queenbee treats a status older than 10 seconds
    /// as a dead agent, so this runs every two seconds.
    fn report(&mut self) {
        let outside = self.bee_job.adopt(jobs::ROBLOX_PLAYER);
        let roblox_running = self.bee_job.runs(jobs::ROBLOX_PLAYER);
        let roblox_disconnected = self.disconnect.update(roblox_running);
        if outside > 0 {
            self.message =
                "Roblox runs outside the memory limit (restart it from the macro).".into();
        }
        shared::write_status(
            &self.user,
            &AgentStatus {
                macro_stopped: self.macro_log.turned_off() && self.macro_running(),
                updated: shared::now_seconds(),
                macro_running: self.macro_running(),
                roblox_running,
                memory_used_mb: self
                    .bee_job
                    .memory_used_mb(&[jobs::ROBLOX_PLAYER, revolution::EXE_NAME]),
                memory_limit_mb: self.bee_job.limit_mb(),
                message: self.message.clone(),
                revolution_window: Some(macroview::window_open()),
                macro_restarts: self.restarts,
                roblox_disconnected,
                macro_off_by_you: self.off_by_you()
                    || (!self.wanted && !self.after_install.start_macro),
            },
        );
    }
}

/// `%APPDATA%` of this account, or an empty path when it is not set.
fn appdata() -> std::path::PathBuf {
    std::env::var_os("APPDATA").unwrap_or_default().into()
}

/// Roblox installs per account: download and run the official installer
/// for this account (no admin rights needed). Blocking: run it in a thread.
/// Success means Roblox is found afterwards, whatever code the installer
/// returned; the installer file is deleted in both cases.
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
        // Stop reading after 200 MB, so a wrong or endless download cannot
        // fill the disk; the download then ends with an error.
        .limit(200 * 1024 * 1024)
        .reader();
    let mut file = std::fs::File::create(&installer)?;
    std::io::copy(&mut reader, &mut file)?;
    // Close the file before running it, so every byte is written and no
    // handle of the agent keeps the installer open while it runs.
    drop(file);

    let status = std::process::Command::new(&installer).status()?;
    let _ = std::fs::remove_file(&installer);
    if !roblox_installed() {
        anyhow::bail!("the installer finished (code {status}) but Roblox is still missing");
    }
    Ok(())
}

/// Roblox is installed for this account when a version folder contains
/// RobloxPlayerBeta.exe. A missing `LOCALAPPDATA` or `Roblox\Versions` folder
/// means not installed.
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

#[cfg(test)]
mod tests {
    use super::*;

    /// the_macro_survives_a_new_agent does a whole handover between two
    /// processes: a "macro" runs under a memory limit, a second process
    /// (`new_agent`, below) takes over, and the macro must still be the same
    /// one afterwards. The new agent then stops it, which proves it really
    /// holds it, and finds the limit and the restart count it was left.
    #[test]
    fn the_macro_survives_a_new_agent() {
        let script = std::env::temp_dir().join("queenbee-test-handover.bat");
        std::fs::write(&script, "@ping -n 60 127.0.0.1 >nul\r\n").unwrap();
        let mut bee_job = BeeJob::new().unwrap();
        bee_job.set_limit(700).unwrap();
        let mut old = Agent::new(bee_job).unwrap();
        old.macro_job = Some(old.bee_job.start_macro(&script).unwrap());
        old.wanted = true;
        old.restarts = 2;
        let mutex = single_agent(Duration::ZERO).unwrap().expect("no agent here");

        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command.args(["--exact", "agent::tests::new_agent", "--ignored"]);
        // The test runner refuses arguments it doesn't know, so the handover
        // goes through the environment here.
        let (bee, macro_job) = old.share_jobs(true).unwrap();
        let args = Handover {
            from: std::process::id(),
            bee_job: bee,
            macro_job,
            wanted: old.wanted,
            restarts: old.restarts,
        }
        .args();
        command.env("QUEENBEE_TEST_HANDOVER", args[1..].join(" "));
        handover::start(&mut command).unwrap();

        // Ready, but waiting for the old agent: the macro was not touched.
        std::thread::sleep(Duration::from_millis(500));
        assert!(old.macro_running());
        // The old agent exits; the new one goes on, and stops the macro.
        // SAFETY: the mutex is closed once.
        let _ = unsafe { CloseHandle(mutex) };
        let end = Instant::now() + Duration::from_secs(10);
        while old.macro_running() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!old.macro_running(), "the new agent holds the macro");
        let _ = std::fs::remove_file(script);
    }

    /// new_agent is the second process of `the_macro_survives_a_new_agent`,
    /// which starts it; run alone, it does nothing.
    #[test]
    #[ignore]
    fn new_agent() {
        let Ok(text) = std::env::var("QUEENBEE_TEST_HANDOVER") else {
            return;
        };
        let args: Vec<String> = text.split(' ').map(str::to_owned).collect();
        let handover = Handover::parse(&args).unwrap().expect("a handover");
        let mut agent = Agent::take_over(handover).unwrap();
        // Any of these failing leaves the macro running, which the first
        // process sees.
        assert!(agent.macro_running() && agent.wanted);
        assert_eq!((agent.bee_job.limit_mb(), agent.restarts), (700, 2));
        agent.stop_macro();
    }

    /// start_is_pressed_until_the_log_says_so follows a start whose key is
    /// missed: Start is pressed once Revolution had time to resume by
    /// itself, again after a while, and never once the log says it started.
    #[test]
    fn start_is_pressed_until_the_log_says_so() {
        let secs = Duration::from_secs;
        let loaded = "[23:54:41] INFO: Macro Loaded\n";
        let step = |log, opened, loaded: Option<u64>, pressed: Option<u64>| {
            resume_step(log, secs(opened), loaded.map(secs), pressed.map(secs))
        };
        // Still loading, then loaded a moment ago.
        assert_eq!(step("", 5, None, None), ResumeStep::Wait);
        assert_eq!(step(loaded, 8, Some(2), None), ResumeStep::Wait);
        assert_eq!(step(loaded, 12, Some(6), None), ResumeStep::Press);
        // Just pressed, then the key was missed.
        assert_eq!(step(loaded, 14, Some(8), Some(2)), ResumeStep::Wait);
        assert_eq!(step(loaded, 17, Some(11), Some(5)), ResumeStep::Press);
        // Started, by the key or by itself.
        let started = "[23:54:41] INFO: Macro Loaded\n[23:54:48] INFO: Starting Macro\n";
        assert_eq!(step(started, 22, Some(16), Some(10)), ResumeStep::Started);
        assert_eq!(step(started, 8, Some(1), None), ResumeStep::Started);
        // No log to read: pressed after the long wait.
        assert_eq!(step("", 120, None, None), ResumeStep::Press);
    }

    /// The button is clicked at once when another program is in front, and
    /// both ways are tried within two tries in every case.
    #[test]
    fn start_is_clicked_when_the_key_cannot_work() {
        assert!(clicks_start(0, false));
        assert!(!clicks_start(0, true));
        for in_front in [true, false] {
            assert_ne!(clicks_start(0, in_front), clicks_start(1, in_front));
        }
    }
}
