//! app.rs runs the Queenbee window: it keeps the whole application state in
//! `QueenbeeApp`, turns clicks in the Slint window (`ui/app.slint`, Windows
//! 11 Fluent style) into actions, and pushes the state back into the window.
//! The window has no logic of its own. It shows what `sync` writes into the
//! `App` global and sends clicks back through the `act`, `bee-changed`,
//! `dialog-ok` and `dialog-cancel` callbacks.
//!
//! Layout (a fixed-size window):
//! ```text
//! ┌ Sessions · Automation · Settings ────────── New session ┐
//! │ page of the selected tab                              │
//! ├───────────────────────────────────────────────────────┤
//! │ ▶ Start all  ⏸ Pause all  ■ Stop all   2 of 3 │
//! └───────────────────────────────────────────────────────┘
//! ```
//! - Sessions (`Page::Hive`): running bees and memory at a glance, then every bee with an
//!   on/off switch; click one to open its settings right under it (saved
//!   as you change them), in four sections: Account, Session, Macro (the
//!   bee's Revolution Macro window, used from here) and Live (a picture of
//!   the bee's screen);
//! - Automation: what Queenbee does by itself. Alerts (which alerts, and
//!   where), Reminders, Schedule (when the sessions start and stop, and the
//!   PC shuts down), Discord (the webhook and the account its messages
//!   mention);
//! - Settings (`Page::System`): General (version, theme, closing), Startup
//!   (opening at Windows startup), Remote Desktop (RDPWrapKit, the Remote
//!   Desktop warning, session windows), Folders (where RevolutionMacro.exe
//!   is, and the shared folders).
//!
//! Everything here runs on the window's thread, so a slow job would freeze
//! the window. Admin tasks (with their UAC prompt), copying a bee's macro
//! before its session opens, switching a bee's macro and installing
//! RDPWrapKit each run in a background thread that sends its result through
//! an `mpsc` channel. Every 250 ms (`TICK`) a timer calls `tick`, which
//! checks those channels with `try_recv`, reads the sessions and the agents'
//! statuses again every 2 seconds and saves bee settings that stopped
//! changing; then `sync` updates the window. A channel that closes without a
//! result means its thread ended early (a panic): the job counts as failed
//! instead of staying "in progress" forever.
//!
//! Queenbee never talks to a bee's agent directly. It leaves orders in a
//! file (`shared::send_command`) and reads the status file the agent writes
//! every 2 seconds; a status older than 10 seconds means the agent doesn't
//! answer. The state shown for a bee combines that status with the open
//! Windows sessions, the mstsc windows Queenbee launched and the bees still
//! being prepared (see `QueenbeeApp::state`).
//!
//! Opening or closing a session freezes the PC for about a second (Windows
//! adds or removes a virtual screen). So bees are meant to be started once,
//! before you play, and left on; their windows open minimized. Queenbee
//! warns first if your own Roblox or Discord runs.
//!
//! Dialogs: New bee, delete confirmation, rename, freeze warning, Windows
//! password, RDPWrapKit, close confirmation, copy Revolution settings.
//! Right-click menus on the bees and on the empty part of a page.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime};

use slint::{CloseRequestResponse, ComponentHandle, Model, ModelRc, SharedString, VecModel};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use zeroize::Zeroizing;

use crate::alerts::{self, DiscordAlert, Fix, Kind, Tone as AlertTone};
use crate::config::{self, Bee, Config, RESOLUTIONS, Reminder, ReminderTarget, ThemeChoice};
use crate::rdp::Show;
use crate::rdpwrapkit::{self, InstallEvent};
use crate::revolution::{self, Location, Parts, Summary};
use crate::schedule::{self, Moment};
use crate::sessions::{self, Session, SessionState};
use crate::shared::{self, AgentCommand, AgentStatus};
use crate::{
    admin, credentials, jobs, live, macroview, rdp, registry, reminders, shell, startup, tray,
    update, viewer,
};

/// The window's Rust types (`AppWindow`, the `App` global, the row structs),
/// generated from `ui/app.slint` by `build.rs`.
mod ui {
    slint::include_modules!();
}
use ui::{AlertRow, App, AppWindow, BeeRow, CopyTarget, PresetRow, ReminderRow, Tone};

/// How often `poll_states` reads the sessions, the agents' statuses and the
/// Windows theme again. Setting `last_poll` to `None` skips the wait once.
const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// How long a session asked to stop shows as `Stopping` at most. Its agent
/// signs it out within seconds, or once it starts when the session was
/// still signing in (up to a minute or two); past this, the stop is taken
/// as failed and the session shows its real state again, so it can be
/// stopped again.
const STOP_WAIT: Duration = Duration::from_secs(120);
/// How long an agent that took the order to sign out gets before it is
/// asked again.
const STOP_AGAIN: Duration = Duration::from_secs(8);
/// How long `open_viewer` waits for a session's mstsc window to appear
/// before giving up on showing it in its own window.
const VIEWER_WAIT: Duration = Duration::from_secs(30);
/// How long a bee's settings must stay unchanged before `autosave_bee_edit`
/// saves them, so dragging a slider writes the file once instead of at
/// every step.
const SAVE_DELAY: Duration = Duration::from_millis(600);
/// How often the timer in `run` calls `tick` (background results, polling,
/// autosave) and then `sync` to bring the window up to date.
const TICK: Duration = Duration::from_millis(250);
/// Your programs that suffer when a session opens or closes: process name,
/// then the name `freeze_risk` shows in the freeze warning.
const SENSITIVE_APPS: [(&str, &str); 2] =
    [(jobs::ROBLOX_PLAYER, "Roblox"), ("Discord.exe", "Discord")];

/// Returns the key that identifies a bee in Queenbee's maps: its Windows
/// account name in lowercase, because Windows account names are
/// case-insensitive: `Bot1` and `bot1` are the same account.
fn key(user: &str) -> String {
    user.to_lowercase()
}

/// The tabs at the top of the window, in the order the window shows them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    /// The sessions ("bees" in the code), their switches and their settings.
    Hive,
    /// What Queenbee does by itself: alerts, reminders, schedule, Discord.
    Automation,
    /// Queenbee's own settings, macro locations, Remote Desktop, folders.
    System,
}

impl Page {
    /// Every tab, in tab order: the window's `show` click and its `page`
    /// property use the position in this array.
    const ALL: [Page; 3] = [Page::Hive, Page::Automation, Page::System];

    /// Returns the page's position in `ALL`, which is also its tab's index
    /// in the window.
    fn index(self) -> usize {
        self as usize
    }

    /// Returns the tab's name, matched against `QUEENBEE_PAGE` in debug
    /// previews only.
    #[cfg(debug_assertions)]
    fn label(self) -> &'static str {
        match self {
            Page::Hive => "Sessions",
            Page::Automation => "Automation",
            Page::System => "Settings",
        }
    }
}

/// What a bee is doing, as shown by badges and dots. `QueenbeeApp::state`
/// works it out from the sessions, the mstsc windows and the agent's status.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BeeState {
    /// No session, no mstsc window, nothing being prepared.
    Off,
    /// Its macro is being prepared or its mstsc window is opening, and no
    /// session exists yet.
    Opening,
    /// Session open but no window shows it: the macro can't see the game.
    NoWindow,
    /// Stop was asked and the session is signing out. It counts as off,
    /// so the switch shows off at once and a second click can't reopen
    /// the session while it closes (a start waits until it is gone).
    Stopping,
    /// Session open, waiting for the agent.
    Starting,
    /// Session open, Revolution closed.
    Idle,
    /// Session open, Revolution open but its macro stopped or paused.
    MacroStopped,
    /// Session open and the agent reports the macro running.
    Running,
}

impl BeeState {
    /// Returns the word shown in the bee's badge.
    fn label(self) -> &'static str {
        match self {
            BeeState::Off => "Off",
            BeeState::Opening => "Opening",
            BeeState::NoWindow => "No window",
            BeeState::Stopping => "Stopping",
            BeeState::Starting => "Starting",
            BeeState::Idle => "Idle",
            BeeState::MacroStopped => "Macro stopped",
            BeeState::Running => "Running",
        }
    }

    /// Returns the color of the bee's badge and dot: gray when off, accent
    /// while on its way or idle, warning without a window, green when running.
    fn tone(self) -> Tone {
        match self {
            BeeState::Off | BeeState::Stopping => Tone::Secondary,
            BeeState::Opening | BeeState::Starting | BeeState::Idle => Tone::Accent,
            BeeState::NoWindow | BeeState::MacroStopped => Tone::Warning,
            BeeState::Running => Tone::Success,
        }
    }

    /// Reports whether the session exists or is being opened, which is when
    /// the bee's switch shows "on".
    fn is_on(self) -> bool {
        !matches!(self, BeeState::Off | BeeState::Stopping)
    }
}

/// The whole application state: the configuration, what was last read about
/// the sessions and agents, the background jobs, and what the window shows.
/// Maps keyed by bee use `key` (the lowercase account name).
pub struct QueenbeeApp {
    /// Path of the TOML file (`None` if APPDATA could not be found).
    config_path: Option<PathBuf>,
    /// Folder where `.rdp` files are generated.
    rdp_dir: Option<PathBuf>,
    /// The bees and general settings, as last loaded or saved.
    config: Config,
    /// Error from the last load, shown in an info bar.
    config_error: Option<String>,
    /// Is a password saved for each address? (`Err` = could not check)
    credential_state: HashMap<Ipv4Addr, Result<bool, String>>,
    /// Result of the last RDPWrapKit check.
    rdpwrapkit: rdpwrapkit::Status,
    /// Where we are in the RDPWrapKit installation.
    install: Install,
    /// mstsc windows opened by Queenbee, by bee. `tick` forgets a window once
    /// its process ends; while a bee has one and no session yet, it shows as
    /// `Opening`.
    mstsc_windows: HashMap<String, Child>,
    /// Open Windows sessions, by bee.
    sessions: HashMap<String, Session>,
    /// Last status written by each bee's agent, fresh or not.
    statuses: HashMap<String, AgentStatus>,
    /// Memory each open session takes besides its macro and Roblox, in MB,
    /// by bee: Windows in the session and the Remote Desktop window. Only
    /// the bees whose agent answers have one.
    rdp_memory: HashMap<String, u64>,
    /// When `poll_states` last read the sessions and statuses. Actions that
    /// change a bee set it to `None` so the next tick reads them at once
    /// instead of up to `POLL_INTERVAL` later.
    last_poll: Option<Instant>,
    /// Physical memory of this PC, in MB.
    total_ram_mb: u64,
    /// Selected bee, as a `key`.
    selected: Option<String>,
    /// Tab shown at the top.
    page: Page,
    /// The selected bee's settings being edited (saved automatically).
    bee_edit: Option<BeeEdit>,
    /// The open dialog, if any.
    dialog: Option<Dialog>,
    /// Password dialog (can open on top of another one).
    password_dialog: Option<PasswordDialog>,
    /// Admin task running in the background (account creation…). Only one
    /// runs at a time: `run_task` refuses another while this is `Some`.
    task: Option<Task>,
    /// Message shown in the corner for a few seconds.
    status: Option<StatusMessage>,
    /// Windows apps are dark (read again every 2 seconds).
    system_dark: bool,
    /// Theme the window and its title bar were last painted for.
    dark: Option<bool>,
    /// Ticks since start, saturating; `sync` repaints the title bar during
    /// the first 8.
    ticks: u32,
    /// The close was confirmed (or needs no confirmation): let it happen.
    quitting: bool,
    /// The note "Queenbee keeps running next to the clock" was shown, the
    /// first time the window hid there.
    told_tray: bool,
    /// Close the window now (asked from the window, not its title bar).
    close_now: bool,
    /// A dialog just opened: its fields must be filled in the window.
    form_changed: bool,
    /// The selected bee's Revolution settings, read again every few seconds.
    revolution_view: Option<RevolutionView>,
    /// Bees whose macro is being prepared (copied…) before their session
    /// opens, in the background so the window never freezes.
    preparing: HashMap<String, Preparing>,
    /// Sessions waiting to open, one at a time (`run_start_queue`): account
    /// name in lowercase, and whether to start the macro.
    start_queue: VecDeque<(String, bool)>,
    /// The session the queue opened last, and when: the next one waits for
    /// it (`STAGGER_MIN`, `STAGGER_MAX`).
    queue_last: Option<(String, Instant)>,
    /// The bee shown in the Live section of the Hive, if that section is open.
    live: Option<LiveView>,
    /// The bee shown in the Macro section of the Hive, if that section is open.
    macro_view: Option<MacroView>,
    /// This PC opens the bees' .rdp files without the April 2026 warning
    /// (see `rdp::rdp_files_allowed`).
    rdp_files_allowed: bool,
    /// Follows the sessions between polls to tell problems from what you
    /// asked for (see `alerts.rs`).
    watcher: alerts::Watcher,
    /// Shows alerts as Windows notifications.
    notifier: alerts::Notifier,
    /// When Queenbee fixed each session lately (`on_alert`), by account name
    /// in lowercase, to stop after `MAX_FIXES` an hour.
    fixes_done: HashMap<String, Vec<Instant>>,
    /// Sessions Queenbee fixed, by account name in lowercase, and when:
    /// `check_fixes` looks `FIX_CHECK` later whether they are back.
    fixing: HashMap<String, Instant>,
    /// The mstsc process showing each connected session, by account name in
    /// lowercase, also the ones opened before Queenbee restarted. How it
    /// ended tells a window you closed from one that broke.
    window_processes: HashMap<String, rdp::WindowProcess>,
    /// Sessions that lost their window and have none yet, by account name
    /// in lowercase (`watch_windows`).
    lost_windows: HashMap<String, LostWindow>,
    /// The last session you or the schedule stopped, by account name in
    /// lowercase, and when (`OTHER_STOP_WAIT`). One stopped because you
    /// closed its window doesn't count: you may close the next one too.
    last_stop: Option<(String, Instant)>,
    /// Sessions whose macro you turned off, by account name in lowercase, as
    /// their agents last said: nothing starts it again but you.
    macro_off: HashSet<String>,
    /// Sessions that ended while their mstsc process stayed, by account
    /// name in lowercase, and when (`drop_leftover_windows`).
    ended: HashMap<String, Instant>,
    /// When `run_schedule` last looked at the clock; `None` before the
    /// first tick.
    schedule_checked: Option<Moment>,
    /// When `run_reminders` last looked at the clock; `None` before the
    /// first tick.
    reminders_checked: Option<Moment>,
    /// "Start every session on launch" still has to run: true until the
    /// first tick, which has read the sessions' states.
    open_start_pending: bool,
    /// Sessions asked to stop, by account name in lowercase, and when:
    /// `BeeState::Stopping` until their session is gone, or `STOP_WAIT` at
    /// most (a sign-out that never came lets you try again).
    stopping: HashMap<String, Instant>,
    /// Sessions turned off while they were connecting, by account name in
    /// lowercase, and when: closing the mstsc window doesn't always stop
    /// Windows from opening the session, so `poll_states` stops it if it
    /// still appears within `STOP_WAIT`.
    stop_on_open: HashMap<String, Instant>,
    /// A session asked to show in its own window (`viewer`) before its
    /// mstsc window existed: the bee, how, and when it was asked.
    pending_viewer: Option<(String, Show, Instant)>,
    /// The reminder whose card is open in Automation > Reminders, if any.
    editing_reminder: Option<usize>,
    /// When Ctrl+Alt+F was last handled (`viewer_key`).
    viewer_key_at: Option<Instant>,
    /// When the schedule's stop time came with "Shut down the PC" on:
    /// `run_shutdown` shuts the PC down once every session is closed, or
    /// gives up after `SHUTDOWN_WAIT`. `None` when no shutdown is waiting.
    shutdown_since: Option<Instant>,
    /// Windows opened this window at sign-in (`startup::ARG`): the first
    /// look at the schedule starts the sessions if a run is under way.
    startup_launch: bool,
    /// Windows opens Queenbee at sign-in (`startup::is_on`), read again at
    /// every tick since Task Manager can change it.
    startup_on: bool,
    /// Queenbee asked Windows not to sleep (`keep_awake`), because a
    /// session is on and Keep the PC awake is on.
    awake: bool,
    /// What the last look for a newer Queenbee found (Settings > General).
    update: UpdateState,
    /// Receives the answer of the look under way (`update::check`).
    update_check: Option<Receiver<Result<Option<update::Release>, String>>>,
    /// When the last look started; `None` before the first.
    update_checked_at: Option<Instant>,
}

/// What Queenbee knows about newer releases, shown in Settings > General.
enum UpdateState {
    /// Not asked yet, or the answer hasn't come.
    Checking,
    /// This is the latest release.
    UpToDate,
    /// A newer release can be installed.
    Available(update::Release),
    /// GitHub couldn't be asked; the reason.
    Failed(String),
}

/// How long the schedule waits for every session to close before it gives
/// up shutting the PC down. A sign-out takes seconds; a session still open
/// after this is stuck or was started again by hand, and the PC stays on.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(15 * 60);

/// How many times an hour Queenbee fixes one session by itself
/// (`on_alert`). A problem that comes back faster isn't one a restart
/// fixes: the alert then asks for you instead of restarting in a loop.
const MAX_FIXES: usize = 3;

/// How long after a fix `check_fixes` looks at the session again: longer
/// than a slow sign-in, and than the watcher's quiet time.
const FIX_CHECK: Duration = Duration::from_secs(120);

/// How long mstsc gets to exit after its session was disconnected. One you
/// closed exits at once; one that lost its connection stays, to reconnect
/// or to show its error.
const WINDOW_EXIT_WAIT: Duration = Duration::from_secs(6);

/// How long a session must be gone before the mstsc process it left is
/// closed: Windows can leave a session out of its list for a moment.
const ENDED_WAIT: Duration = Duration::from_secs(10);

/// How long after a session was asked to stop another one losing its window
/// counts as cut by Windows, not closed by you: a sign-out can disconnect the
/// other sessions, whose mstsc then exits as if you had closed it.
const OTHER_STOP_WAIT: Duration = Duration::from_secs(30);

/// LostWindow is a session whose Remote Desktop window went away.
struct LostWindow {
    since: Instant,
    judged: bool, // `closed_by_you` answered, and it wasn't you
}

/// closed_by_you tells whether a session's window went away because you
/// closed it, from its mstsc process and how long ago the session was
/// disconnected. `None` means it is too early to say. An mstsc still there,
/// or ended by a crash, lost the session by itself. One nobody could follow
/// (`process` is `None`) counts as closed by you.
fn closed_by_you(process: Option<rdp::ProcessState>, since: Duration) -> Option<bool> {
    match process {
        Some(rdp::ProcessState::Running) if since < WINDOW_EXIT_WAIT => None,
        Some(rdp::ProcessState::Running) => Some(false),
        Some(rdp::ProcessState::Exited(code)) => Some(!rdp::is_crash(code)),
        None => Some(true),
    }
}

/// cut_by_other_stop reports whether `user` lost its window at `since` right
/// after `last_stop`, the stop of another session.
fn cut_by_other_stop(user: &str, since: Instant, last_stop: Option<&(String, Instant)>) -> bool {
    last_stop.is_some_and(|(stopped, at)| {
        stopped != user && since.saturating_duration_since(*at) < OTHER_STOP_WAIT
    })
}

/// Shortest time between two sessions opened by the queue
/// (`run_start_queue`), so the PC gets over one sign-in before the next.
const STAGGER_MIN: Duration = Duration::from_secs(10);
/// Longest wait for the previous session of the queue: one that takes
/// longer to sign in doesn't hold the others back.
const STAGGER_MAX: Duration = Duration::from_secs(45);

/// Seconds Windows waits between its "about to shut down" warning and the
/// shutdown. `shutdown /a` cancels it in that time.
const SHUTDOWN_DELAY_SECS: u32 = 60;

/// A bee being prepared in a background thread.
struct Preparing {
    /// Start its macro too (Start all can open the sessions only).
    with_macro: bool,
    /// Turned off meanwhile: its session must not open at the end.
    cancelled: bool,
    /// Receives `shared::prepare_bee`'s result once the thread ends.
    done: Receiver<Result<(), String>>,
}

/// The Live section of a bee's settings: which bee, and its last picture.
struct LiveView {
    /// The bee shown, as a `key`.
    user: String,
    /// When the picture shown was taken.
    taken: Option<SystemTime>,
    /// When we last asked the agent for pictures.
    asked: Option<Instant>,
}

/// The Macro section of a bee's settings: its Revolution Macro window,
/// shown and used from here (see `macroview.rs`).
struct MacroView {
    /// The bee shown, as a `key`.
    user: String,
    /// When the picture shown was taken.
    taken: Option<SystemTime>,
    /// When we last asked the agent for pictures.
    asked: Option<Instant>,
    /// Mouse moves not sent yet (sent by the `FAST` timer); presses, wheel
    /// turns and keys leave at once, with the moves before them.
    pending: Vec<macroview::Input>,
    /// Revolution's windows as the agent last listed them, for the tabs.
    windows: Vec<macroview::WindowEntry>,
    /// The window last picked in the tabs, passed to the agent with each
    /// request; its `seq` grows at each pick, starting from 1.
    pick: Option<macroview::Pick>,
}

impl MacroView {
    /// Sends the events waiting in `pending` and empties it. They are sent
    /// only while the picture is live (under 2 seconds old), so they land on
    /// what you see; others are dropped. A lost event is like a click the
    /// window missed: nothing to undo.
    fn send_pending(&mut self) {
        let live = self
            .taken
            .and_then(|taken| taken.elapsed().ok())
            .is_some_and(|age| age < Duration::from_secs(2));
        if live && !self.pending.is_empty() {
            let _ = macroview::send(&self.user, &self.pending);
        }
        self.pending.clear();
    }
}

/// How often the Macro section sends its moves, and the Macro and Live
/// sections show a new picture.
const FAST: Duration = Duration::from_millis(15);

/// fitted_image turns an agent's picture into the image drawn in an area of
/// `area` (width, height, in logical pixels, at `scale` screen pixels each),
/// keeping its shape. A picture larger than where it is drawn is first
/// averaged down to that size (`live::shrink`): Slint's smoothing only
/// blends neighboring pixels, which drops thin strokes of text. A smaller
/// one is kept as is and Slint enlarges it.
fn fitted_image(
    frame: &live::Frame,
    (area_width, area_height): (f32, f32),
    scale: f32,
) -> slint::Image {
    let (area_width, area_height) = (area_width * scale, area_height * scale);
    let fit = (area_width / frame.width as f32).min(area_height / frame.height as f32);
    let buffer = if fit > 0.0 && fit < 1.0 {
        let width = ((frame.width as f32 * fit).round() as u32).max(1);
        let height = ((frame.height as f32 * fit).round() as u32).max(1);
        let pixels = live::shrink(&frame.pixels, frame.width, frame.height, width, height);
        slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&pixels, width, height)
    } else {
        slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
            &frame.pixels,
            frame.width,
            frame.height,
        )
    };
    slint::Image::from_rgba8(buffer)
}
/// At most this many characters are typed by one Ctrl+V in that section.
const PASTE_LIMIT: usize = 1000;

/// What a Revolution bee's settings hold, as last read.
struct RevolutionView {
    /// The bee read, as a `key`.
    user: String,
    /// When it was read; `refresh_revolution_view` reads again after 3 seconds.
    read_at: Instant,
    /// The bee's presets and profiles (`None`: no settings file yet).
    summary: Option<Summary>,
    /// Settings sent while the bee was off.
    pending: bool,
}

/// A place Revolution settings can be copied from or to.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Spot {
    /// Your own Revolution Macro.
    Pc,
    /// A Revolution bee, by account name.
    Bee(String),
    /// A saved export, by name.
    Export(String),
    /// A new saved export, named in the window (only as a target).
    NewExport,
}

/// The state of the copy window for Revolution settings.
struct CopyForm {
    /// Every place to copy from, in the order of the window's list.
    sources: Vec<Spot>,
    /// Index of the chosen source in `sources`.
    source: usize,
    /// Where it can go, ticked or not, with a word about each.
    targets: Vec<CopyChoice>,
    /// What the source holds, or why it can't be read.
    summary: Result<Summary, String>,
    /// Which parts of the settings to copy (ticked in the window).
    parts: Parts,
    /// Name typed for a new export.
    export_name: String,
    /// Why the last copy failed, shown in the window.
    error: Option<String>,
}

/// One place the copy window can copy to.
struct CopyChoice {
    /// The place itself.
    spot: Spot,
    /// Ticked in the window.
    on: bool,
    /// Short text shown next to it (on, off, waiting…).
    note: String,
}

/// RDPWrapKit installation steps.
enum Install {
    /// Nothing happening.
    Idle,
    /// The confirmation dialog is open.
    Confirming,
    /// The installer thread is working.
    Running {
        /// Steps and the final result, sent by `rdpwrapkit::download_and_install`.
        events: Receiver<InstallEvent>,
        /// Last step, shown in an info bar.
        step: String,
    },
}

/// The dialog open over the page (the password dialog is separate, see
/// `QueenbeeApp::password_dialog`).
enum Dialog {
    /// Add a bee: a new account or one that already exists.
    NewBee(NewBeeForm),
    /// Confirm deleting `user`; `delete_account` also deletes its Windows
    /// account (ticked by default for accounts Queenbee made).
    Delete { user: String, delete_account: bool },
    /// Your Roblox / Discord runs and `action` opens or closes sessions.
    /// `apps` names the programs found; `dont_ask` is the "don't ask again"
    /// box, which turns the warning off when ticked.
    SessionWarning {
        action: Action,
        apps: Vec<String>,
        dont_ask: bool,
    },
    /// A newer Queenbee was found: offers to install it.
    Update,
    /// Closing Queenbee while bees are on. `stop` signs the bees out on the
    /// way out; `dont_ask` skips this dialog next time. `stop` starts from
    /// the saved setting, `dont_ask` unticked; OK saves both.
    Quit { stop: bool, dont_ask: bool },
    /// Copy Revolution Macro settings.
    Copy(Box<CopyForm>),
    /// Rename the bee `user` and its Windows account; `error` says why the
    /// last try was refused.
    Rename { user: String, error: Option<String> },
}

/// The New bee dialog's fields, as last read from the window or as first
/// suggested by `open_new_bee`.
struct NewBeeForm {
    /// `true` = use an account that already exists.
    existing: bool,
    /// Windows account name typed.
    user: String,
    /// Only for an existing account (a new one gets a random password).
    password: Zeroizing<String>,
    /// Roblox username (may stay empty).
    roblox: String,
    /// Session width in pixels.
    width: u32,
    /// Session height in pixels.
    height: u32,
    /// Memory limit, in MB.
    memory_limit_mb: u32,
    /// Why the form was refused, shown in the dialog.
    error: Option<String>,
}

/// The selected bee's settings as the window edits them, before they are
/// saved into `QueenbeeApp::config`.
struct BeeEdit {
    /// The bee edited, as a `key`.
    user: String,
    /// The edited copy of its settings.
    bee: Bee,
    /// When the first unsaved change was made (`None`: nothing to save).
    /// `autosave_bee_edit` saves once `SAVE_DELAY` has passed since then.
    dirty_since: Option<Instant>,
}

/// The dialog that saves a bee's Windows password in the Credential Manager.
struct PasswordDialog {
    /// The bee's address: the password is saved for it.
    host: Ipv4Addr,
    /// The bee's account name.
    user: String,
    /// Wiped from memory when the dialog closes.
    password: Zeroizing<String>,
}

/// A blocking job (usually an admin task with its UAC prompt) running in
/// a background thread so the window stays responsive.
struct Task {
    /// What it does, shown in the info bar while it runs.
    label: String,
    /// Receives the job's result once its thread ends.
    result: Receiver<TaskResult>,
}

/// What a background task reports once it ends, applied by `poll_task`.
struct TaskResult {
    /// Change to make in the configuration.
    effect: Effect,
    /// Text for the corner message.
    message: String,
    /// Show the message as an error.
    is_error: bool,
}

/// What to change in the configuration once a task is done.
enum Effect {
    /// Nothing (the task failed or changed nothing Queenbee keeps).
    None,
    /// The Remote Desktop warning no longer stops the bees.
    RdpFilesAllowed,
    /// The session of this bee (a `key`) could not be signed out: it is
    /// still on.
    StopFailed(String),
    /// Add this new bee and select it.
    AddBee(Box<Bee>),
    /// Forget the bee with this account name.
    RemoveBee(String),
    /// Start this downloaded setup of a newer Queenbee, then close.
    RunSetup(PathBuf),
    /// The bee `old` is now `new`; ask its password again if `ask_password`.
    RenameBee {
        old: String,
        new: String,
        ask_password: bool,
    },
}

/// The message shown in the corner of the window (the "toast").
struct StatusMessage {
    /// Text shown.
    text: String,
    /// Shown in red, and longer (8 seconds instead of 3.5).
    is_error: bool,
    /// When it was set; `sync` hides it once it is old enough.
    at: Instant,
}

/// Everything the user can ask for (the window's `act` callback is turned
/// into one, see `QueenbeeApp::act`).
#[derive(Clone)]
enum Action {
    /// Read the settings, RDPWrapKit and the sessions again.
    Refresh,
    /// Open the RDPWrapKit confirmation dialog.
    InstallRdpWrapKit,
    /// Bring back the Remote Desktop warning of before (admin rights).
    AllowRdpFiles,
    /// Open the New bee dialog.
    NewBee,
    /// Choose your RevolutionMacro.exe.
    BrowseRevolution,
    /// Select this bee.
    Select(String),
    /// Show this tab.
    Show(Page),
    /// Select a bee and show one of its pages.
    OpenPage(String, Page),
    /// Open the session, and start the macro if the bee's "Open Revolution
    /// at startup" setting is on.
    Start(String),
    /// Start the macro, opening the session first if needed, whatever that
    /// setting says ("Open Revolution" in the Macro section).
    OpenMacro(String),
    /// Stop the macro, keep the session.
    Pause(String),
    /// Stop the macro and sign the session out.
    Stop(String),
    /// Start every bee that isn't running, each as `Start` does.
    StartAll,
    /// Stop every running macro, keep the sessions.
    PauseAll,
    /// Turn every bee that is on off.
    StopAll,
    /// Show the session window (open the session if needed).
    OpenWindow(String),
    /// Same, maximized: to use the bee with the mouse and keyboard.
    FullScreen(String),
    /// Ask before deleting this bee.
    Delete(String),
    /// Open the password dialog for this bee: an existing account's
    /// current password, which Queenbee saves but never changes. For an
    /// account Queenbee made, nobody knows the password, so the corner
    /// points to Reset password instead.
    Password(String),
    /// Give this bee, an account Queenbee made, a new random password
    /// (admin rights) and save it.
    ResetPassword(String),
    /// Open this folder in Explorer (created first if missing).
    OpenFolder(PathBuf),
    /// Open the copy window for Revolution settings: from this bee
    /// (`from`), or to this bee (`to`).
    CopyRevolution {
        from: Option<String>,
        to: Option<String>,
    },
    /// Follow Windows, or always light or dark.
    SetTheme(ThemeChoice),
    /// Ask before closing Queenbee while bees are on.
    SetConfirmClose(bool),
    /// Sign the bees out when Queenbee closes.
    SetStopOnClose(bool),
    /// Low RAM mode for every bee.
    LowRamAll,
    /// Minimized session windows stay in the taskbar (`true`) or leave it.
    SetWindowsInTaskbar(bool),
    /// Close the window (asks first if bees are on).
    Quit,
    /// Run Queenbee's uninstaller, then close (asking first if bees are on).
    Uninstall,
}

impl QueenbeeApp {
    /// Builds the starting state: loads the settings, checks RDPWrapKit, the
    /// Remote Desktop warning and the saved passwords, and selects the first
    /// bee. Sessions and statuses are read at the first `tick`.
    fn new() -> Self {
        let mut app = Self {
            config_path: config::config_path().ok(),
            rdp_dir: config::app_dir().ok().map(|dir| dir.join("rdp")),
            config: Config::default(),
            config_error: None,
            credential_state: HashMap::new(),
            rdpwrapkit: rdpwrapkit::check(),
            install: Install::Idle,
            mstsc_windows: HashMap::new(),
            sessions: HashMap::new(),
            statuses: HashMap::new(),
            rdp_memory: HashMap::new(),
            last_poll: None,
            total_ram_mb: total_ram_mb(),
            selected: None,
            page: Page::Hive,
            bee_edit: None,
            dialog: None,
            password_dialog: None,
            task: None,
            status: None,
            system_dark: system_dark(),
            dark: None,
            ticks: 0,
            quitting: false,
            close_now: false,
            form_changed: false,
            revolution_view: None,
            preparing: HashMap::new(),
            start_queue: VecDeque::new(),
            queue_last: None,
            live: None,
            macro_view: None,
            rdp_files_allowed: rdp::rdp_files_allowed(),
            watcher: alerts::Watcher::default(),
            notifier: alerts::Notifier::default(),
            schedule_checked: None,
            reminders_checked: None,
            open_start_pending: true,
            stopping: HashMap::new(),
            stop_on_open: HashMap::new(),
            pending_viewer: None,
            editing_reminder: None,
            viewer_key_at: None,
            fixes_done: HashMap::new(),
            fixing: HashMap::new(),
            window_processes: HashMap::new(),
            lost_windows: HashMap::new(),
            last_stop: None,
            macro_off: HashSet::new(),
            ended: HashMap::new(),
            shutdown_since: None,
            startup_launch: false,
            startup_on: startup::is_on(),
            awake: false,
            told_tray: false,
            update: UpdateState::Checking,
            update_check: None,
            update_checked_at: None,
        };
        app.reload_config();
        app.selected = app.config.bees.first().map(|bee| key(&bee.windows_user));
        app
    }

    // ----- Configuration -----

    /// Loads the settings file again. On failure the previous settings stay
    /// in memory and `config_error` holds the reason for the info bar. Either
    /// way the bee being edited is dropped without saving, and the saved
    /// passwords are read again.
    fn reload_config(&mut self) {
        let Some(path) = &self.config_path else {
            self.config_error = Some("%APPDATA% folder not found".into());
            return;
        };
        match Config::load(path) {
            Ok(config) => {
                self.config = config;
                self.config_error = None;
            }
            // `{:#}` displays the whole chain of errors ("invalid config: …: …").
            Err(e) => self.config_error = Some(format!("{e:#}")),
        }
        self.bee_edit = None;
        self.refresh_credentials();
    }

    /// Writes `config` to the settings file and reports whether it worked.
    /// A write error is shown in the corner; without an APPDATA folder it
    /// returns `false` silently (the info bar already says so). Callers that
    /// changed `config` first decide whether to keep the change.
    fn save_config(&mut self) -> bool {
        let Some(path) = &self.config_path else {
            return false;
        };
        match self.config.save(path) {
            Ok(()) => true,
            Err(e) => {
                self.set_status(format!("Cannot save the settings: {e:#}"), true);
                false
            }
        }
    }

    /// Asks the Credential Manager again whether each bee's address has a
    /// saved password, without reading the passwords.
    fn refresh_credentials(&mut self) {
        self.credential_state = self
            .config
            .bees
            .iter()
            .map(|bee| {
                (
                    bee.host,
                    credentials::exists(bee.host).map_err(|e| e.message()),
                )
            })
            .collect();
    }

    /// Reports whether a password is known to be saved for the bee, as of
    /// the last `refresh_credentials`. A failed check counts as no password.
    fn has_password(&self, bee: &Bee) -> bool {
        self.credential_state.get(&bee.host) == Some(&Ok(true))
    }

    /// Shows `text` in the corner, replacing the previous message, in red
    /// when `is_error`.
    fn set_status(&mut self, text: impl Into<String>, is_error: bool) {
        self.status = Some(StatusMessage {
            text: text.into(),
            is_error,
            at: Instant::now(),
        });
    }

    /// Returns the bee using the Windows account `user`, in any letter case.
    fn bee(&self, user: &str) -> Option<&Bee> {
        self.config.bee(user)
    }

    /// Returns the selected bee, if one is selected and still exists.
    fn selected_bee(&self) -> Option<&Bee> {
        self.selected.as_deref().and_then(|user| self.bee(user))
    }

    // ----- Live state -----

    /// Reads the sessions, the agents' statuses and the Windows theme again,
    /// at most once per `POLL_INTERVAL` unless `last_poll` was cleared. It
    /// also takes the taskbar buttons of the bees' minimized windows away
    /// again when they should stay out of the taskbar.
    fn poll_states(&mut self) {
        if self
            .last_poll
            .is_some_and(|at| at.elapsed() < POLL_INTERVAL)
        {
            return;
        }
        self.last_poll = Some(Instant::now());
        self.system_dark = system_dark();
        let now = sessions::list_after(&self.sessions);
        let before = std::mem::replace(&mut self.sessions, now);
        // A stop is over once its session is gone, or given up after
        // `STOP_WAIT`. The mstsc window of a session that is gone goes with
        // it: left to close by itself, it would show the session as Opening
        // again, and a start would take it for a window already open.
        let sessions = &self.sessions;
        let windows = &mut self.mstsc_windows;
        self.stopping.retain(|user, at| {
            let open = sessions.contains_key(user);
            if !open && let Some(mut child) = windows.remove(user) {
                let _ = child.kill();
            }
            open && at.elapsed() < STOP_WAIT
        });
        // Turned off while connecting, and open all the same.
        let late: Vec<String> = self
            .stop_on_open
            .keys()
            .filter(|user| sessions.contains_key(*user))
            .cloned()
            .collect();
        self.stop_on_open
            .retain(|user, at| !sessions.contains_key(user) && at.elapsed() < STOP_WAIT);
        for user in late {
            self.stop(&user);
        }
        self.drop_leftover_windows(&before);
        self.watch_windows(&before);
        // Minimized session windows stay out of the taskbar. Windows may put
        // a button back (Explorer restarting…), so this runs at every poll.
        if !self.config.general.session_windows_in_taskbar {
            for bee in &self.config.bees {
                if self.sessions.contains_key(&key(&bee.windows_user)) {
                    let pid = self
                        .mstsc_windows
                        .get(&key(&bee.windows_user))
                        .map(Child::id);
                    rdp::taskbar_buttons(pid, bee.host, true);
                }
            }
        }
        // A status that can't be read (its agent is writing it) keeps its
        // last value: for one poll without it, the agent would look gone.
        let mut last = std::mem::take(&mut self.statuses);
        self.statuses = self
            .config
            .bees
            .iter()
            .filter_map(|bee| {
                let user = key(&bee.windows_user);
                shared::read_status(&bee.windows_user)
                    .or_else(|| last.remove(&user))
                    .map(|status| (user, status))
            })
            .collect();
        let mut macro_off = std::mem::take(&mut self.macro_off);
        for bee in &self.config.bees {
            let user = key(&bee.windows_user);
            // Signing out stops the macro too: that isn't turning it off.
            if self.stopping.contains_key(&user) {
                macro_off.remove(&user);
            } else if let Some(status) = self.agent_status(&user) {
                if status.macro_off_by_you {
                    macro_off.insert(user);
                } else {
                    macro_off.remove(&user);
                }
            }
        }
        self.macro_off = macro_off;
        self.rdp_memory = self.measure_rdp();
        self.stop_again();
        #[cfg(debug_assertions)]
        if std::env::var_os("QUEENBEE_DEMO").is_some() {
            self.fake_states();
        }
        self.watch_alerts();
        self.check_fixes();
    }

    /// Measures `rdp_memory`. The agent can't: it has no right to look at the
    /// Remote Desktop window, which runs in your session.
    fn measure_rdp(&self) -> HashMap<String, u64> {
        // The process list is only read when a session is there to measure.
        let mut list = None;
        self.config
            .bees
            .iter()
            .filter_map(|bee| {
                let used = self.agent_status(&bee.windows_user)?.memory_used_mb;
                let user = key(&bee.windows_user);
                let session = self.sessions.get(&user)?.id;
                let pid = self.mstsc_windows.get(&user).map(Child::id);
                let viewer = rdp::viewer_pid(pid, bee.host);
                let list = list.get_or_insert_with(jobs::processes_memory);
                Some((user, jobs::rdp_memory_mb(list, session, viewer, used)))
            })
            .collect()
    }

    /// Tells the agent of the session in front, if one is, that you are using
    /// it: a macro stopped there meanwhile was stopped by you.
    fn note_use(&self) {
        for bee in &self.config.bees {
            let user = key(&bee.windows_user);
            if self.sessions.get(&user).map(|s| s.state) == Some(SessionState::Connected)
                && rdp::is_in_front(self.mstsc_windows.get(&user).map(Child::id), bee.host)
            {
                shared::mark_in_use(&user);
            }
        }
    }

    /// Asks again the agents that took the order to sign out `STOP_AGAIN`
    /// ago or more and still answer: Windows can refuse a sign-out, and
    /// another order sent at the same moment can replace this one.
    fn stop_again(&self) {
        for (user, at) in &self.stopping {
            if at.elapsed() >= STOP_AGAIN
                && self.agent_status(user).is_some()
                && shared::pending_command(user).is_none()
            {
                // Tried again at the next poll if it can't be written.
                let _ = shared::send_command(user, AgentCommand::SignOut);
            }
        }
    }

    /// Closes the mstsc process a session left behind when it ended by
    /// itself: it stays to show an error, and the session would read as
    /// Opening for good, with no alert and nothing able to start it again.
    /// Once closed, the session is Off and the alert's fix reopens it.
    fn drop_leftover_windows(&mut self, before: &HashMap<String, Session>) {
        for user in before.keys() {
            if !self.sessions.contains_key(user) && self.mstsc_windows.contains_key(user) {
                self.ended.entry(user.clone()).or_insert_with(Instant::now);
            }
        }
        let (sessions, windows) = (&self.sessions, &self.mstsc_windows);
        self.ended
            .retain(|user, _| !sessions.contains_key(user) && windows.contains_key(user));
        let over: Vec<String> = self
            .ended
            .iter()
            .filter(|(_, at)| at.elapsed() >= ENDED_WAIT)
            .map(|(user, _)| user.clone())
            .collect();
        for user in over {
            self.ended.remove(&user);
            self.drop_window(&user);
        }
    }

    /// Ends the mstsc process of `user` (lowercase), if one is left, so
    /// `open_window` opens a new one.
    fn drop_window(&mut self, user: &str) {
        self.lost_windows.remove(user);
        if let Some(process) = self.window_processes.remove(user) {
            process.end();
        }
        if let Some(mut child) = self.mstsc_windows.remove(user) {
            let _ = child.kill();
        }
    }

    /// Follows the sessions that lose their window: connected at the
    /// previous poll (`before`), disconnected now, without Queenbee asking.
    ///
    /// When you closed the window (`closed_by_you`), the session is stopped:
    /// left alone it would stay open as "No window", its macro blind.
    /// Settings > General > "Closing a session's window stops it" turns that
    /// off. When mstsc crashed or lost its connection, the session is kept,
    /// and the "Session window lost" alert opens its window again. One cut
    /// while another session was stopping (`OTHER_STOP_WAIT`) is kept too,
    /// and its window opens again at once.
    fn watch_windows(&mut self, before: &HashMap<String, Session>) {
        let bees: Vec<(String, Ipv4Addr)> = self
            .config
            .bees
            .iter()
            .map(|bee| (bee.windows_user.clone(), bee.host))
            .collect();
        for (name, host) in bees {
            let user = key(&name);
            let state = self.sessions.get(&user).map(|session| session.state);
            if state == Some(SessionState::Connected) {
                self.lost_windows.remove(&user);
                let child = self.mstsc_windows.get(&user).map(Child::id);
                if let Some(pid) = child.or_else(|| rdp::viewer_pid(None, host))
                    && self.window_processes.get(&user).map(|p| p.pid) != Some(pid)
                    && let Some(process) = rdp::WindowProcess::open(pid)
                {
                    self.window_processes.insert(user, process);
                }
                continue;
            }
            if state.is_none() || self.stopping.contains_key(&user) {
                self.lost_windows.remove(&user);
                self.window_processes.remove(&user);
                continue;
            }
            if before.get(&user).map(|s| s.state) == Some(SessionState::Connected) {
                self.lost_windows.insert(
                    user.clone(),
                    LostWindow {
                        since: Instant::now(),
                        judged: false,
                    },
                );
            }
            let process = self.window_processes.get(&user).map(|p| p.state());
            let Some(lost) = self.lost_windows.get_mut(&user).filter(|l| !l.judged) else {
                continue;
            };
            let Some(yours) = closed_by_you(process, lost.since.elapsed()) else {
                continue;
            };
            lost.judged = true;
            let since = lost.since;
            if yours && cut_by_other_stop(&user, since, self.last_stop.as_ref()) {
                if let Some(bee) = self.bee(&name).cloned()
                    && self.open_window(&bee, Show::Minimized)
                {
                    self.set_status(
                        format!(
                            "{name}: Windows closed its window with the other session's. Opening it again."
                        ),
                        false,
                    );
                }
            } else if yours && !self.config.general.keep_session_on_window_close {
                let last_stop = self.last_stop.take();
                self.stop(&name);
                self.last_stop = last_stop;
                self.set_status(
                    format!("{name}: its window was closed, so its session is closing."),
                    false,
                );
            }
        }
    }

    /// Looks again at each session Queenbee fixed, `FIX_CHECK` after: one
    /// still off or without a window raises its alert again, which fixes it
    /// again, within `MAX_FIXES`. The watcher can't see it: the session was
    /// quiet during the fix, so a fix that failed looked like nothing.
    fn check_fixes(&mut self) {
        let due: Vec<String> = self
            .fixing
            .iter()
            .filter(|(_, at)| at.elapsed() >= FIX_CHECK)
            .map(|(user, _)| user.clone())
            .collect();
        for user in due {
            // Its turn hasn't come: the time counts from its start.
            if self.queued(&user) || self.being_prepared(&user) {
                self.fixing.insert(user, Instant::now());
                continue;
            }
            self.fixing.remove(&user);
            let Some(bee) = self.bee(&user).cloned() else {
                continue;
            };
            let name = bee.windows_user.clone();
            let (kind, text) = match self.state(&bee) {
                BeeState::Off | BeeState::Opening => (
                    Kind::SessionClosed,
                    format!("{name}: its session didn't open again."),
                ),
                BeeState::NoWindow => (
                    Kind::WindowLost,
                    format!("{name}: its Remote Desktop window didn't open again."),
                ),
                _ => continue,
            };
            self.watcher.expect(&name);
            self.drop_window(&user);
            self.on_alert(kind, text, &name);
        }
    }

    /// Hands every bee's new state to the alert watcher and sends the
    /// alerts it returns. Called after each poll, so the watcher sees the
    /// sessions every `POLL_INTERVAL`.
    fn watch_alerts(&mut self) {
        let now = Instant::now();
        let snapshots: Vec<(String, alerts::Snapshot)> = self
            .config
            .bees
            .iter()
            .map(|bee| {
                let user = key(&bee.windows_user);
                let session = self.sessions.get(&user).map(|session| session.state);
                let status = self.statuses.get(&user);
                let fresh = self.agent_status(&bee.windows_user);
                let snapshot = alerts::Snapshot {
                    on: self.state(bee).is_on(),
                    // One being stopped loses its window on the way.
                    session_open: session.is_some() && !self.stopping.contains_key(&user),
                    connected: session == Some(SessionState::Connected),
                    has_status: status.is_some(),
                    answering: fresh.is_some(),
                    macro_running: fresh.is_some_and(|s| s.macro_running),
                    roblox_running: fresh.is_some_and(|s| s.roblox_running),
                    disconnected: fresh.is_some_and(|s| s.roblox_disconnected.is_some()),
                    off_by_you: self.macro_off.contains(&user),
                    restarts: status.map_or(0, |s| s.macro_restarts),
                    memory_used_mb: fresh.map_or(0, |s| s.memory_used_mb),
                    memory_limit_mb: fresh.map_or(0, |s| s.memory_limit_mb),
                };
                (bee.windows_user.clone(), snapshot)
            })
            .collect();
        for (user, snapshot) in snapshots {
            for (kind, text) in self.watcher.observe(&user, snapshot, now) {
                self.on_alert(kind, text, &user);
            }
        }
    }

    /// Handles an alert about `user`'s session that `watcher` raised: when
    /// its kind is on and Automation > Alerts says to fix it, does the fix
    /// (`apply_fix`) and says so in the alert, at most `MAX_FIXES` times an
    /// hour per session; then sends the alert. A disconnected Roblox's alert
    /// also gives the reason Roblox wrote.
    fn on_alert(&mut self, kind: Kind, mut text: String, user: &str) {
        if kind == Kind::RobloxDisconnected
            && let Some(reason) = self
                .agent_status(user)
                .and_then(|status| status.roblox_disconnected.clone())
        {
            text.push_str(&format!(" Roblox says: \"{reason}\"."));
        }
        let settings = &self.config.general.alerts;
        let mut action = None;
        let mut tone = kind.tone();
        if let Some(fix) = kind.fix()
            && kind.enabled(settings)
            && kind.fixes(settings)
            && !(fix.starts_macro() && self.macro_off.contains(&key(user)))
        {
            let done = self.fixes_done.entry(key(user)).or_default();
            done.retain(|at| at.elapsed() < Duration::from_secs(60 * 60));
            if done.len() < MAX_FIXES {
                done.push(Instant::now());
                self.apply_fix(fix, user);
                action = Some(fix.doing().to_owned());
                tone = AlertTone::Warning;
            } else {
                action = Some(format!(
                    "Queenbee already fixed this session {MAX_FIXES} times in the last hour: it needs you."
                ));
                tone = AlertTone::Problem;
            }
        }
        self.send_alert(kind, &text, Some(user), action.as_deref(), tone);
    }

    /// Does `fix` for `user`'s session. The session is kept quiet first
    /// (`Watcher::expect`), so what the fix stops on its way (the macro,
    /// Roblox) doesn't raise alerts of its own.
    fn apply_fix(&mut self, fix: Fix, user: &str) {
        let Some(bee) = self.bee(user).cloned() else {
            return;
        };
        self.watcher.expect(user);
        self.fixing.insert(key(user), Instant::now());
        let command = match fix {
            Fix::StartSession => {
                self.drop_window(&key(user));
                let with_macro = bee.start_macro && !self.macro_off.contains(&key(user));
                self.start_soon(user, with_macro);
                return;
            }
            Fix::OpenWindow => {
                // An mstsc that lost its connection may still be there.
                self.drop_window(&key(user));
                self.open_window(&bee, Show::Minimized);
                return;
            }
            Fix::StartMacro => AgentCommand::StartMacro,
            Fix::RestartMacro => AgentCommand::RestartMacro,
            Fix::RestartRoblox => AgentCommand::RestartRoblox,
        };
        if let Err(e) = shared::send_command(user, command) {
            self.set_status(format!("Cannot fix {user}: {e:#}"), true);
        }
        self.last_poll = None;
    }

    /// Sends one alert where Automation > Alerts says, if its kind is on: a
    /// Windows notification and the Discord webhook. Nothing waits: the
    /// webhook is posted on its own thread.
    fn alert(&mut self, kind: Kind, text: &str) {
        self.send_alert(kind, text, None, None, kind.tone());
    }

    /// `alert` with everything an alert can carry: the session it is about
    /// (`user`, whose name starts `text`), what Queenbee does about it
    /// (`action`), and how bad it is (`tone`, the Discord embed's color).
    /// On Discord, kinds that can have one (`Kind::pictured`) carry a
    /// picture of the session's game.
    fn send_alert(
        &mut self,
        kind: Kind,
        text: &str,
        user: Option<&str>,
        action: Option<&str>,
        tone: AlertTone,
    ) {
        let settings = &self.config.general.alerts;
        if !kind.enabled(settings) {
            return;
        }
        if settings.windows {
            let full = match action {
                Some(action) => format!("{text} {action}"),
                None => text.to_owned(),
            };
            self.notifier
                .notify(kind.title(), &full, kind != Kind::Schedule);
        }
        if settings.discord && alerts::is_discord_webhook(&settings.discord_webhook) {
            let alert = DiscordAlert {
                title: kind.title().to_owned(),
                session: user.map(str::to_owned),
                text: user.map_or_else(
                    || text.to_owned(),
                    |user| alerts::without_session(text, user),
                ),
                action: action.map(str::to_owned),
                tone,
                mention: alerts::mention_id(&settings.discord_mention).map(str::to_owned),
            };
            alerts::send_discord(
                settings.discord_webhook.clone(),
                alert,
                user.filter(|_| kind.pictured()).map(str::to_owned),
            );
        }
    }

    /// Starts every session that isn't running, each with its macro if its
    /// settings say so: Start all, without the freeze warning (`handle`
    /// shows it first for a click). Sessions to open wait in the queue.
    /// Unless it is `by_you`, a macro you turned off stays off.
    fn start_all(&mut self, by_you: bool) {
        let users: Vec<(String, bool)> = self
            .config
            .bees
            .iter()
            .filter(|bee| self.state(bee) != BeeState::Running)
            .map(|bee| {
                let off = !by_you && self.macro_off.contains(&key(&bee.windows_user));
                let stopped = by_you && self.state(bee) == BeeState::MacroStopped;
                (bee.windows_user.clone(), (bee.start_macro || stopped) && !off)
            })
            .collect();
        for (user, with_macro) in &users {
            self.start_soon(user, *with_macro);
        }
        // One summary line for several bees, unless a start already
        // put an error in the corner: hiding it would lose the reason.
        if users.len() > 1 && !self.status.as_ref().is_some_and(|s| s.is_error) {
            self.set_status(format!("Starting {} sessions…", users.len()), false);
        }
    }

    /// Does Start all once, at the first tick, when "Start every session on
    /// launch" is on. The sessions were read just before, in the same tick,
    /// so open ones only get their macro started and running ones are left
    /// alone. Nobody may be there to answer the freeze warning (Windows
    /// opened Queenbee at sign-in), so none is shown.
    fn run_open_start(&mut self) {
        if std::mem::take(&mut self.open_start_pending) && self.config.general.start_all_on_open {
            self.start_all(false);
        }
    }

    /// Rings the reminders of Automation > Reminders whose time came since the
    /// previous tick (see `reminders::rings`), where each one says: a
    /// Windows notification, a Discord message or both. Discord needs its
    /// webhook. The first tick only notes the time.
    fn run_reminders(&mut self) {
        let now = Moment::now();
        let Some(previous) = self.reminders_checked.replace(now) else {
            return;
        };
        if previous == now {
            return;
        }
        let due: Vec<Reminder> = self
            .config
            .general
            .reminders
            .iter()
            .filter(|reminder| reminders::rings(reminder, previous, now))
            .cloned()
            .collect();
        for reminder in &due {
            self.ring(reminder, now);
        }
    }

    /// Sends one reminder now, as `run_reminders` and its Test button do.
    /// It returns false when it went nowhere: for Discord only, without a
    /// webhook.
    fn ring(&mut self, reminder: &Reminder, now: Moment) -> bool {
        let settings = self.config.general.alerts.clone();
        let title = if reminder.name.trim().is_empty() {
            "Reminder".to_owned()
        } else {
            reminder.name.trim().to_owned()
        };
        // Only the wait until the next ring: "Next in 15 min".
        let next = reminders::next(reminder, now);
        let text = format!(
            "Next in {}.",
            reminders::wait_text(next.minutes() - now.minutes())
        );
        if reminder.to.windows() {
            self.notifier.notify(&title, &text, false);
        }
        let discord =
            reminder.to.discord() && alerts::is_discord_webhook(&settings.discord_webhook);
        if discord {
            let alert = DiscordAlert {
                title,
                session: None,
                text,
                action: None,
                tone: AlertTone::Good,
                mention: alerts::mention_id(&settings.discord_mention).map(str::to_owned),
            };
            alerts::send_discord(settings.discord_webhook, alert, None);
        }
        reminder.to.windows() || discord
    }

    /// Starts and stops the sessions that follow the schedule when one of
    /// its times has come since the previous tick (see `schedule::due`).
    /// The first tick only notes the time. Sessions already in the wanted
    /// state are left alone, the freeze warning is skipped (nobody may be
    /// there to answer it), and stopped sessions don't raise alerts.
    ///
    /// When Windows opened Queenbee at sign-in (`startup_launch`), the first
    /// tick starts the sessions if a run is under way (`schedule::in_run`):
    /// a PC restarted at night farms again without you. The sessions were
    /// read just before, in the same tick, so open ones are left alone.
    fn run_schedule(&mut self) {
        let now = Moment::now();
        let Some(previous) = self.schedule_checked.replace(now) else {
            if self.startup_launch && schedule::in_run(&self.config.general.schedule, now) {
                self.apply_schedule(true);
            }
            return;
        };
        for event in schedule::due(&self.config.general.schedule, previous, now) {
            let start = event == schedule::Event::Start;
            // A stop time arms the shutdown even when every session is
            // already off; a start time disarms it.
            self.shutdown_since =
                (!start && self.config.general.schedule.shutdown).then(Instant::now);
            self.apply_schedule(start);
        }
    }

    /// Starts (`start`) or stops the sessions that follow the schedule and
    /// aren't already in that state, then says so in the corner and as a
    /// Schedule alert.
    fn apply_schedule(&mut self, start: bool) {
        let users: Vec<String> = self
            .config
            .bees
            .iter()
            .filter(|bee| bee.follow_schedule && self.state(bee).is_on() != start)
            .map(|bee| bee.windows_user.clone())
            .collect();
        if users.is_empty() {
            return;
        }
        for user in &users {
            if start {
                let with_macro = self.bee(user).is_some_and(|bee| bee.start_macro);
                self.start_soon(user, with_macro);
            } else {
                self.stop(user);
            }
        }
        let text = format!(
            "Schedule: {} {}.",
            if start { "starting" } else { "stopping" },
            users.join(", ")
        );
        // A start that failed already put its reason in the corner.
        if !self.status.as_ref().is_some_and(|s| s.is_error) {
            self.set_status(text.clone(), false);
        }
        self.alert(Kind::Schedule, &text);
    }

    /// Looks for a newer Queenbee at the first tick and every
    /// `update::CHECK_EVERY` after, in a thread, and picks up its answer. A
    /// newer release found for the first time is said in the corner too.
    fn poll_update(&mut self) {
        if let Some(answer) = &self.update_check {
            let answer = match answer.try_recv() {
                Ok(answer) => answer,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err("the check stopped".into()),
            };
            self.update_check = None;
            let known = match &self.update {
                UpdateState::Available(release) => Some(release.version.clone()),
                _ => None,
            };
            self.update = match answer {
                Ok(Some(release)) => {
                    if known.as_deref() != Some(release.version.as_str()) {
                        // Only over a free window: never replaces a form being filled in.
                        if self.dialog.is_none() {
                            self.dialog = Some(Dialog::Update);
                        }
                        self.set_status(
                            format!(
                                "Queenbee {} is available: Settings > General > Install.",
                                release.version
                            ),
                            false,
                        );
                    }
                    UpdateState::Available(release)
                }
                Ok(None) => UpdateState::UpToDate,
                Err(e) => UpdateState::Failed(e),
            };
            return;
        }
        // A failed look (no network yet, GitHub busy) is tried again soon.
        let every = match self.update {
            UpdateState::Failed(_) => update::RETRY_AFTER,
            _ => update::CHECK_EVERY,
        };
        if self
            .update_checked_at
            .is_none_or(|at| at.elapsed() >= every)
        {
            self.check_update();
        }
    }

    /// Starts a look for a newer Queenbee in a thread; `poll_update` picks
    /// up the answer. Does nothing while one is under way.
    fn check_update(&mut self) {
        if self.update_check.is_some() {
            return;
        }
        let (sender, answer) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(update::check().map_err(|e| format!("{e:#}")));
        });
        self.update_check = Some(answer);
        self.update_checked_at = Some(Instant::now());
        if !matches!(self.update, UpdateState::Available(_)) {
            self.update = UpdateState::Checking;
        }
    }

    /// Downloads the newer release's setup in the background; `poll_task`
    /// then starts it and closes Queenbee (`Effect::RunSetup`).
    fn install_update(&mut self) {
        let UpdateState::Available(release) = &self.update else {
            return;
        };
        let release = release.clone();
        self.run_task(
            format!("Downloading Queenbee {}", release.version),
            move || match update::download(&release) {
                Ok(path) => TaskResult {
                    effect: Effect::RunSetup(path),
                    message: format!("Installing Queenbee {}…", release.version),
                    is_error: false,
                },
                Err(e) => TaskResult {
                    effect: Effect::None,
                    message: format!("Cannot download Queenbee {}: {e:#}", release.version),
                    is_error: true,
                },
            },
        );
    }

    /// Shuts the PC down once the schedule stopped the sessions with "Shut
    /// down the PC" on (`shutdown_since`) and every session is closed, the
    /// ones that don't follow the schedule too: one still open means
    /// someone wants it. Windows shows its warning and waits
    /// `SHUTDOWN_DELAY_SECS`, which leaves time for the alert to reach
    /// Discord and for `shutdown /a` to cancel. Turning the setting off
    /// cancels a shutdown still waiting; after `SHUTDOWN_WAIT` it gives up.
    fn run_shutdown(&mut self) {
        let Some(since) = self.shutdown_since else {
            return;
        };
        let plan = &self.config.general.schedule;
        if !plan.shutdown || !plan.stop_on {
            self.shutdown_since = None;
            return;
        }
        let open: Vec<String> = self
            .config
            .bees
            .iter()
            .filter(|bee| self.state(bee).is_on())
            .map(|bee| bee.windows_user.clone())
            .collect();
        if open.is_empty() {
            self.shutdown_since = None;
            let (text, failed) = match shut_down_pc() {
                Ok(()) => (
                    format!(
                        "Every session is closed: the PC shuts down in {SHUTDOWN_DELAY_SECS} s."
                    ),
                    false,
                ),
                Err(e) => (format!("Cannot shut the PC down: {e:#}"), true),
            };
            self.set_status(text.clone(), failed);
            let tone = if failed {
                AlertTone::Problem
            } else {
                AlertTone::Good
            };
            self.send_alert(Kind::Schedule, &text, None, None, tone);
        } else if since.elapsed() >= SHUTDOWN_WAIT {
            self.shutdown_since = None;
            let text = format!(
                "The PC stays on: {} still open {} min after the stop time.",
                open.join(", "),
                SHUTDOWN_WAIT.as_secs() / 60
            );
            self.set_status(text.clone(), true);
            self.send_alert(Kind::Schedule, &text, None, None, AlertTone::Warning);
        }
    }

    /// Debug builds only, with `QUEENBEE_DEMO` set: pretend the bees are in
    /// various states, to see what the interface looks like
    /// (`QUEENBEE_DEMO=idle`: sessions open, no macro running; `stopped`: the
    /// macros stopped in Revolution).
    #[cfg(debug_assertions)]
    fn fake_states(&mut self) {
        let states = [
            (SessionState::Connected, true, 2900, "Macro running."),
            (SessionState::Connected, true, 3850, "Macro running."),
            (SessionState::Disconnected, true, 1700, "Macro running."),
        ];
        let demo = std::env::var("QUEENBEE_DEMO").unwrap_or_default();
        let (idle, stopped) = (demo == "idle", demo == "stopped");
        for (bee, (state, running, used, message)) in self.config.bees.iter().zip(states) {
            let running = running && !idle;
            let user = key(&bee.windows_user);
            self.sessions
                .insert(user.clone(), Session { id: 99, state });
            self.rdp_memory.insert(user.clone(), 1200 + used / 8);
            self.statuses.insert(
                user,
                AgentStatus {
                    updated: shared::now_seconds(),
                    macro_running: running,
                    roblox_running: running,
                    memory_used_mb: used,
                    memory_limit_mb: bee.memory_limit_mb,
                    message: if stopped {
                        "You stopped the macro in Revolution: it stays stopped until you start it."
                    } else {
                        message
                    }
                    .into(),
                    revolution_window: Some(running),
                    macro_restarts: 0,
                    roblox_disconnected: None,
                    macro_off_by_you: stopped,
                    macro_stopped: stopped,
                },
            );
        }
    }

    /// Returns the agent's status when the bee's session is open and the
    /// agent wrote it in the last 10 seconds (`AgentStatus::is_fresh`).
    /// `None` means there is no agent to give orders to right now, so
    /// callers fall back (an admin sign-out, applying settings later).
    fn agent_status(&self, user: &str) -> Option<&AgentStatus> {
        let user = key(user);
        self.sessions.contains_key(&user).then_some(())?;
        self.statuses.get(&user).filter(|status| status.is_fresh())
    }

    /// Works out what the bee is doing from three sources that change on
    /// their own: the Windows sessions, the mstsc windows and preparation
    /// threads Queenbee started, and the agent's status file.
    ///
    /// Without a session, a bee still being prepared or whose mstsc window
    /// is opening counts as `Opening`, so its switch stays on during the
    /// seconds before Windows lists the session. A session that no window
    /// shows is `NoWindow` whatever the agent says, because the macro can't
    /// see the game then.
    ///
    /// A connected session is `Running` or `Idle` only while the agent's
    /// status is fresh; a stale or missing status shows as `Starting`, the
    /// state of a session whose agent hasn't started yet.
    fn state(&self, bee: &Bee) -> BeeState {
        let user = key(&bee.windows_user);
        match self.sessions.get(&user).map(|session| session.state) {
            None if self.mstsc_windows.contains_key(&user)
                || self.being_prepared(&user)
                || self.queued(&user) =>
            {
                BeeState::Opening
            }
            None => BeeState::Off,
            Some(_) if self.stopping.contains_key(&user) => BeeState::Stopping,
            Some(SessionState::Disconnected) => BeeState::NoWindow,
            Some(SessionState::Connected) => match self.agent_status(&bee.windows_user) {
                Some(status) if status.macro_stopped => BeeState::MacroStopped,
                Some(status) if status.macro_running => BeeState::Running,
                Some(_) => BeeState::Idle,
                None => BeeState::Starting,
            },
        }
    }

    /// Returns one line about what the bee is doing, and its color, for the
    /// bee's row while it is on.
    ///
    /// Without a session the line says which step is under way: preparing
    /// the macro, then opening the session. With one, a fresh status gives
    /// the agent's own message, and a status that isn't fresh says the agent
    /// doesn't answer, in red. No status at all means the agent has not
    /// started yet: `open_window` deletes the previous session's status
    /// before it opens a new session, so a bee that is signing in says so
    /// instead of reporting a dead agent.
    fn activity(&self, bee: &Bee) -> (String, Tone) {
        let user = key(&bee.windows_user);
        if !self.sessions.contains_key(&user) {
            return if self.being_prepared(&user) {
                ("Preparing its macro…".into(), Tone::Secondary)
            } else if self.queued(&user) {
                (
                    "Waiting for the session before it to open…".into(),
                    Tone::Secondary,
                )
            } else if self.mstsc_windows.contains_key(&user) {
                ("Opening the session…".into(), Tone::Secondary)
            } else {
                ("Off".into(), Tone::Secondary)
            };
        }
        match (
            self.agent_status(&bee.windows_user),
            self.statuses.get(&user),
        ) {
            // The default message adds nothing to the badge: say more.
            (Some(status), _) if status.macro_running && status.message == "Macro running." => {
                if status.roblox_running {
                    ("In Bee Swarm Simulator".into(), Tone::Normal)
                } else {
                    ("Macro running, Roblox not open yet".into(), Tone::Secondary)
                }
            }
            (Some(status), _) if status.macro_running => (status.message.clone(), Tone::Normal),
            (Some(status), _) => (status.message.clone(), Tone::Secondary),
            (None, Some(_)) => ("The agent doesn't answer".into(), Tone::Error),
            (None, None) => (
                "Signing in (1-2 minutes the first time)…".into(),
                Tone::Secondary,
            ),
        }
    }

    // ----- Actions -----

    /// Does `action` open or close a session while your Roblox or Discord
    /// runs? Then it returns their names, to warn you first. Returns `None`
    /// when the warning is turned off, when the action connects or signs out
    /// nothing (showing a window that already exists, pausing…), or when
    /// neither program runs in your session.
    fn freeze_risk(&self, action: &Action) -> Option<Vec<String>> {
        if self.config.general.skip_session_warning {
            return None;
        }
        // Would opening this bee connect a session (instead of showing one)?
        let connects = |bee: &Bee| matches!(self.state(bee), BeeState::Off | BeeState::NoWindow);
        let bees = &self.config.bees;
        let risky = match action {
            Action::Start(user) | Action::OpenMacro(user) => self.bee(user).is_some_and(connects),
            Action::StartAll => bees.iter().any(connects),
            Action::Stop(user) => self.bee(user).is_some_and(|bee| self.state(bee).is_on()),
            Action::StopAll => bees.iter().any(|bee| self.state(bee).is_on()),
            Action::OpenWindow(user) | Action::FullScreen(user) => {
                self.bee(user).is_some_and(|bee| {
                    let pid = self.mstsc_windows.get(&key(user)).map(Child::id);
                    !rdp::has_window(pid, bee.host)
                })
            }
            _ => false,
        };
        if !risky {
            return None;
        }
        let names: Vec<&str> = SENSITIVE_APPS.iter().map(|(exe, _)| *exe).collect();
        let running = jobs::running_here(&names);
        let apps: Vec<String> = SENSITIVE_APPS
            .iter()
            .filter(|(exe, _)| running.iter().any(|r| r == exe))
            .map(|(_, name)| (*name).to_owned())
            .collect();
        (!apps.is_empty()).then_some(apps)
    }

    /// Handles a click, after a warning if it would freeze your game. When
    /// `freeze_risk` finds a risk, the action waits in the warning dialog
    /// and runs only if you press OK there (see `dialog_ok`).
    fn handle(&mut self, action: Action) {
        if let Some(apps) = self.freeze_risk(&action) {
            self.dialog = Some(Dialog::SessionWarning {
                action,
                apps,
                dont_ask: false,
            });
            self.form_changed = true;
            return;
        }
        self.perform(action);
    }

    /// Does what `action` asks, without the freeze warning: `handle` calls
    /// it once the warning is settled, and `dialog_ok` calls it after the
    /// warning's OK. Errors end up in the corner message; long or blocking
    /// work goes to a background thread.
    fn perform(&mut self, action: Action) {
        match action {
            Action::Refresh => {
                self.rdp_files_allowed = rdp::rdp_files_allowed();
                self.reload_config();
                self.rdpwrapkit = rdpwrapkit::check();
                // Read the sessions at the next tick.
                self.last_poll = None;
                if self.config_error.is_none() {
                    self.set_status("Refreshed.", false);
                }
            }
            Action::AllowRdpFiles => {
                self.run_task("Changing the Remote Desktop warning".into(), || {
                    match admin::allow_rdp_files() {
                        Ok(()) => TaskResult {
                            effect: Effect::RdpFilesAllowed,
                            message: "Done: the sessions open without a click.".into(),
                            is_error: false,
                        },
                        Err(e) => TaskResult {
                            effect: Effect::None,
                            message: format!("Cannot change the Remote Desktop warning: {e:#}"),
                            is_error: true,
                        },
                    }
                })
            }
            Action::InstallRdpWrapKit => {
                if matches!(self.install, Install::Idle) {
                    self.install = Install::Confirming;
                }
            }
            Action::NewBee => self.open_new_bee(),
            Action::BrowseRevolution => {
                let picked = rfd::FileDialog::new()
                    .set_title("Revolution Macro")
                    .add_filter("Program", &["exe"])
                    .pick_file();
                if let Some(file) = picked {
                    self.config.general.revolution_exe = Some(file);
                    if self.save_config() {
                        self.set_status("Revolution Macro saved.", false);
                    }
                }
            }
            Action::Select(user) => {
                self.flush_bee_edit();
                self.selected = Some(key(&user));
            }
            Action::Show(page) => {
                self.flush_bee_edit();
                self.page = page;
            }
            Action::Start(user) => {
                // On a stopped macro, Start can only mean the macro.
                let with_macro = self.bee(&user).is_some_and(|bee| {
                    bee.start_macro || self.state(bee) == BeeState::MacroStopped
                });
                self.start(&user, with_macro);
            }
            Action::OpenMacro(user) => self.start(&user, true),
            Action::Pause(user) => {
                // Without an agent nothing runs a macro to stop.
                if self.agent_status(&user).is_some() {
                    self.watcher.expect(&user);
                    match shared::send_command(&user, AgentCommand::StopMacro) {
                        Ok(()) => self.set_status(
                            format!("Pausing {user}: the macro stops, the session stays open."),
                            false,
                        ),
                        Err(e) => self.set_status(format!("{e:#}"), true),
                    }
                    // Poll at the next tick so the badge follows the agent
                    // without waiting up to `POLL_INTERVAL`.
                    self.last_poll = None;
                }
            }
            Action::Stop(user) => self.stop(&user),
            Action::StartAll => self.start_all(true),
            Action::PauseAll => {
                let users: Vec<String> = self
                    .config
                    .bees
                    .iter()
                    .filter(|bee| self.state(bee) == BeeState::Running)
                    .map(|bee| bee.windows_user.clone())
                    .collect();
                // A bee whose order can't be written keeps running and its
                // badge still says so; one message covers all the bees.
                for user in users {
                    self.watcher.expect(&user);
                    let _ = shared::send_command(&user, AgentCommand::StopMacro);
                }
                self.set_status("Pausing: the macros stop, the sessions stay open.", false);
                self.last_poll = None;
            }
            Action::StopAll => {
                let users: Vec<String> = self
                    .config
                    .bees
                    .iter()
                    .filter(|bee| {
                        // A closing session can wait to open again.
                        self.state(bee).is_on() || self.queued(&key(&bee.windows_user))
                    })
                    .map(|bee| bee.windows_user.clone())
                    .collect();
                for user in &users {
                    self.stop(user);
                }
            }
            Action::OpenWindow(user) => self.open_viewer(&user, Show::Normal),
            Action::FullScreen(user) => self.open_viewer(&user, Show::Maximized),
            Action::Delete(user) => {
                if let Some(bee) = self.bee(&user) {
                    self.dialog = Some(Dialog::Delete {
                        user: bee.windows_user.clone(),
                        delete_account: bee.managed,
                    });
                    self.form_changed = true;
                }
            }
            Action::Password(user) => {
                if let Some(bee) = self.bee(&user).filter(|bee| bee.managed) {
                    // Typing a password here would only save a wrong one:
                    // the account keeps its random password.
                    let user = bee.windows_user.clone();
                    self.set_status(
                        format!("{user} has no usable saved password: use Reset password on it."),
                        true,
                    );
                } else if let Some(bee) = self.bee(&user) {
                    self.password_dialog = Some(PasswordDialog {
                        host: bee.host,
                        user: bee.windows_user.clone(),
                        password: Zeroizing::new(String::new()),
                    });
                    self.form_changed = true;
                }
            }
            Action::ResetPassword(user) => {
                // Only accounts Queenbee made: your own accounts keep the
                // password you know, which Queenbee never changes.
                let Some(bee) = self.bee(&user).filter(|bee| bee.managed).cloned() else {
                    return;
                };
                let user = bee.windows_user;
                self.run_task(format!("Resetting the password of {user}"), move || {
                    match admin::reset_password(&user, bee.host) {
                        Ok(()) => TaskResult {
                            effect: Effect::None,
                            message: format!("{user} has a new password, saved."),
                            is_error: false,
                        },
                        Err(e) => TaskResult {
                            effect: Effect::None,
                            message: format!("Cannot reset the password of {user}: {e:#}"),
                            is_error: true,
                        },
                    }
                });
            }
            Action::OpenFolder(dir) => {
                // A bee's folder may not exist before its first start: create
                // it so Explorer opens it. Failures leave nothing to undo, and
                // a missing window is the visible sign.
                let _ = std::fs::create_dir_all(&dir);
                let _ = Command::new("explorer.exe").arg(dir).spawn();
            }
            Action::CopyRevolution { from, to } => self.open_copy(from, to),
            Action::OpenPage(user, page) => {
                self.perform(Action::Select(user));
                self.perform(Action::Show(page));
            }
            Action::SetTheme(choice) => {
                // The window follows in `sync`.
                self.config.general.theme = choice;
                self.save_config();
            }
            Action::SetConfirmClose(ask) => {
                self.config.general.skip_close_confirm = !ask;
                self.save_config();
            }
            Action::SetStopOnClose(stop) => {
                self.config.general.stop_bees_on_close = stop;
                self.save_config();
            }
            Action::SetWindowsInTaskbar(on) => {
                self.config.general.session_windows_in_taskbar = on;
                self.save_config();
                // Put the buttons back now; hiding them again is left to
                // `poll_states`, which does it at every poll while this is off.
                if on {
                    for bee in &self.config.bees {
                        let pid = self
                            .mstsc_windows
                            .get(&key(&bee.windows_user))
                            .map(Child::id);
                        rdp::taskbar_buttons(pid, bee.host, false);
                    }
                }
            }
            Action::LowRamAll => {
                // The open form would save its own copy over this: save it
                // first, and start it again from the new settings.
                self.flush_bee_edit();
                self.bee_edit = None;
                for bee in &mut self.config.bees {
                    bee.low_ram = true;
                }
                if self.save_config() {
                    self.set_status(
                        "Low RAM mode on for every session (graphics: next time each one opens).",
                        false,
                    );
                }
            }
            Action::Quit => self.close_now = self.close_requested(),
            Action::Uninstall => self.uninstall(),
        }
    }

    /// Opens the New bee dialog with suggested values: the next free "botN"
    /// name, 1920x1080 (`config::DEFAULT_RESOLUTION`) and the default
    /// memory limit.
    fn open_new_bee(&mut self) {
        self.dialog = Some(Dialog::NewBee(NewBeeForm {
            existing: false,
            user: self.config.next_free_user(),
            password: Zeroizing::new(String::new()),
            roblox: String::new(),
            width: config::DEFAULT_RESOLUTION.0,
            height: config::DEFAULT_RESOLUTION.1,
            memory_limit_mb: config::DEFAULT_MEMORY_LIMIT_MB,
            error: None,
        }));
        self.form_changed = true;
    }

    /// Turns a bee on: prepares its macro (in the background: copying a
    /// macro takes a moment), then opens its session and, if `with_macro`,
    /// asks its agent to start the macro (see `finish_start`).
    ///
    /// Pending bee settings are saved first, so the thread prepares the bee
    /// from the settings you see. Without a saved password nothing starts
    /// and the password dialog opens instead. A bee already being prepared
    /// is left alone, so pressing Start twice copies its macro once; one
    /// turned off meanwhile goes on as if it had not been. A bee whose
    /// session is still closing waits in the queue until it is gone.
    ///
    /// The thread works on a copy of the bee and the general settings and
    /// sends its result through `preparing`; `poll_preparing` picks it up at
    /// a later tick, and the bee shows as `Opening` meanwhile.
    fn start(&mut self, user: &str, with_macro: bool) {
        self.flush_bee_edit();
        let Some(mut bee) = self.bee(user).cloned() else {
            return;
        };
        if self.state(&bee) == BeeState::Stopping {
            // Opening a window now would reconnect the session signing out.
            if !self.queued(&key(user)) {
                self.start_queue.push_back((key(user), with_macro));
            }
            self.set_status(
                format!(
                    "{} is still closing: it starts again right after.",
                    bee.windows_user
                ),
                false,
            );
            return;
        }
        // On again: a session still connecting may open after all.
        self.stop_on_open.remove(&key(user));
        if let Some(preparing) = self.preparing.get_mut(&key(user)) {
            if preparing.cancelled {
                preparing.cancelled = false;
                preparing.with_macro = with_macro;
            }
            return; // already on its way
        }
        if !self.has_password(&bee) {
            self.set_status(
                format!(
                    "No saved password for {}: enter it first.",
                    bee.windows_user
                ),
                true,
            );
            self.handle(Action::Password(bee.windows_user));
            return;
        }
        if !with_macro {
            // Its plan must not start the macro at logon either.
            bee.start_macro = false;
        }
        let general = self.config.general.clone();
        let (sender, done) = mpsc::channel();
        std::thread::spawn(move || {
            let result = shared::prepare_bee(&bee, &general).map_err(|e| format!("{e:#}"));
            // Sending fails only once the receiver is gone (Queenbee is
            // closing): nobody is left to tell.
            let _ = sender.send(result);
        });
        self.preparing.insert(
            key(user),
            Preparing {
                with_macro,
                cancelled: false,
                done,
            },
        );
        // Poll at the next tick so the row switches to `Opening` at once.
        self.last_poll = None;
    }

    /// Starts `user` now when its session is already open (it only needs
    /// the order to start its macro), or puts it in the queue otherwise:
    /// opening a session freezes the PC for a moment and loads it for a
    /// while, so Start all and the schedule open them one at a time.
    fn start_soon(&mut self, user: &str, with_macro: bool) {
        let Some(bee) = self.bee(user) else {
            return;
        };
        // A session still closing waits in the queue until it is gone.
        if matches!(
            self.state(bee),
            BeeState::Off | BeeState::NoWindow | BeeState::Stopping
        ) {
            if !self.queued(&key(user)) {
                self.start_queue.push_back((key(user), with_macro));
            }
        } else {
            self.start(user, with_macro);
        }
    }

    /// Reports whether the macro of `user` (lowercase) is being prepared for
    /// a start that still holds (not turned off meanwhile).
    fn being_prepared(&self, user: &str) -> bool {
        self.preparing.get(user).is_some_and(|p| !p.cancelled)
    }

    /// Reports whether the session `user` (lowercase) waits in the queue.
    fn queued(&self, user: &str) -> bool {
        self.start_queue.iter().any(|(queued, _)| queued == user)
    }

    /// Starts the next session of the queue once the previous one is on its
    /// way: its session exists, or it gave up (nothing left of it), at
    /// least `STAGGER_MIN` after it started; or `STAGGER_MAX` after, if it
    /// is still signing in.
    fn run_start_queue(&mut self) {
        let Some((user, with_macro)) = self.start_queue.front().cloned() else {
            return;
        };
        // Its previous session is still signing out: wait for it.
        if self
            .bee(&user)
            .is_some_and(|bee| self.state(bee) == BeeState::Stopping)
        {
            return;
        }
        let ready = match &self.queue_last {
            None => true,
            Some((previous, at)) => {
                let settled = self.sessions.contains_key(previous)
                    || !(self.being_prepared(previous)
                        || self.mstsc_windows.contains_key(previous));
                at.elapsed() >= STAGGER_MAX || (at.elapsed() >= STAGGER_MIN && settled)
            }
        };
        if ready {
            self.start_queue.pop_front();
            self.queue_last = Some((user.clone(), Instant::now()));
            self.start(&user, with_macro);
        }
    }

    /// Opens the session of each bee whose preparation finished, or shows
    /// why it failed. Called at every tick; it never waits for a thread.
    /// A thread that ended without sending a result (a panic) counts as a
    /// failure, so the bee leaves `Opening` instead of waiting forever.
    fn poll_preparing(&mut self) {
        let finished: Vec<(String, bool, Result<(), String>)> = self
            .preparing
            .iter()
            .filter_map(|(user, preparing)| match preparing.done.try_recv() {
                Ok(result) => Some((user.clone(), preparing.with_macro, result)),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some((
                    user.clone(),
                    preparing.with_macro,
                    Err("the preparation stopped unexpectedly".into()),
                )),
            })
            .collect();
        for (user, with_macro, result) in finished {
            if self.preparing.remove(&user).is_some_and(|p| p.cancelled) {
                continue; // turned off meanwhile
            }
            match result {
                Ok(()) => self.finish_start(&user, with_macro),
                Err(e) => {
                    let text = format!("Cannot start {user}: {e}");
                    self.send_alert(
                        Kind::StartFailed,
                        &text,
                        Some(&user),
                        None,
                        AlertTone::Problem,
                    );
                    self.set_status(text, true);
                }
            }
        }
    }

    /// Second half of `start`, once the bee's macro is ready: leaves the
    /// "start the macro" order if `with_macro`, then opens a minimized
    /// session window unless the session is already shown. If the order
    /// can't be written, no window opens and the error is shown. A bee
    /// deleted meanwhile is skipped.
    fn finish_start(&mut self, user: &str, with_macro: bool) {
        let Some(bee) = self.bee(user).cloned() else {
            return;
        };
        // Picked up by the agent within 2 seconds, or right after logon.
        if with_macro
            && let Err(e) = shared::send_command(&bee.windows_user, AgentCommand::StartMacro)
        {
            let text = format!("Cannot start {}: {e:#}", bee.windows_user);
            self.send_alert(
                Kind::StartFailed,
                &text,
                Some(&bee.windows_user),
                None,
                AlertTone::Problem,
            );
            self.set_status(text, true);
            return;
        }
        // A connected session just gets the order: opening a window again
        // would reconnect it, and freeze the PC for nothing.
        let connected = matches!(
            self.state(&bee),
            BeeState::Starting
                | BeeState::Idle
                | BeeState::MacroStopped
                | BeeState::Running
        );
        if connected || self.open_window(&bee, Show::Minimized) {
            self.set_status(format!("Starting {}…", bee.windows_user), false);
        }
        // Poll at the next tick: the new mstsc window or order shows sooner.
        self.last_poll = None;
    }

    /// Shows `user`'s session in its own window (`viewer`), maximized when
    /// `how` says so. A session without an mstsc window gets one first,
    /// minimized, and `run_pending_viewer` moves it in once it appears.
    fn open_viewer(&mut self, user: &str, how: Show) {
        let Some(bee) = self.bee(user).cloned() else {
            return;
        };
        let pid = self.mstsc_windows.get(&key(user)).map(Child::id);
        let maximized = how == Show::Maximized;
        match rdp::main_window(pid, bee.host) {
            Some(window) => {
                if !viewer::open(
                    window,
                    &format!("{} - Queenbee", bee.windows_user),
                    bee.width,
                    bee.height,
                    maximized,
                ) {
                    // No window of our own: the plain mstsc window, as before.
                    self.show_window(user, how);
                }
            }
            None => {
                if self.open_window(&bee, Show::Minimized) {
                    self.pending_viewer = Some((key(user), how, Instant::now()));
                }
            }
        }
    }

    /// Opens the session window asked by `open_viewer` once the session's
    /// mstsc window exists, for up to `VIEWER_WAIT`.
    fn run_pending_viewer(&mut self) {
        let Some((user, how, asked)) = self.pending_viewer.clone() else {
            return;
        };
        if asked.elapsed() > VIEWER_WAIT {
            self.pending_viewer = None;
            return;
        }
        let Some(bee) = self.bee(&user) else {
            self.pending_viewer = None;
            return;
        };
        let pid = self.mstsc_windows.get(&user).map(Child::id);
        if rdp::main_window(pid, bee.host).is_some() {
            self.pending_viewer = None;
            self.open_viewer(&user, how);
        }
    }

    /// Handles Ctrl+Alt+F (`tray::Event::Viewer`), pressed anywhere: in a session window,
    /// it maximizes it or gives it its size back; in a plain mstsc window,
    /// it moves the session into one of Queenbee's. Out of any session, it
    /// opens the selected session's window if it is on.
    fn viewer_key(&mut self) {
        // One press can reach Queenbee twice while a session has the
        // keyboard: the second, right after, would undo the first.
        if self
            .viewer_key_at
            .is_some_and(|at| at.elapsed() < Duration::from_millis(600))
        {
            return;
        }
        self.viewer_key_at = Some(Instant::now());
        if let Some(session) = viewer::front_session() {
            viewer::toggle_maximized(session);
            return;
        }
        let window_of = |app: &Self, bee: &Bee| {
            (
                app.mstsc_windows.get(&key(&bee.windows_user)).map(Child::id),
                bee.host,
            )
        };
        let on: Vec<&Bee> = self
            .config
            .bees
            .iter()
            .filter(|bee| self.state(bee).is_on())
            .collect();
        let target = on
            .iter()
            .find(|bee| {
                let (pid, host) = window_of(self, bee);
                rdp::is_in_front(pid, host)
            })
            .or_else(|| {
                on.iter()
                    .find(|bee| self.selected.as_deref() == Some(key(&bee.windows_user).as_str()))
            })
            .map(|bee| bee.windows_user.clone());
        if let Some(user) = target {
            self.open_viewer(&user, Show::Normal);
        }
    }

    /// Shows the bee's session window in front, as `how` says. When no
    /// window shows the bee, it opens one, which connects the session and
    /// may freeze the PC for a second (`handle` warns before that).
    fn show_window(&mut self, user: &str, how: Show) {
        if let Some(bee) = self.bee(user).cloned() {
            let pid = self.mstsc_windows.get(&key(user)).map(Child::id);
            if !rdp::show(pid, bee.host, how) {
                self.open_window(&bee, how);
            }
        }
    }

    /// Turns a bee off, wherever it is on its way: the agent stops the macro
    /// and signs the session out.
    ///
    /// Without a session yet, it cancels the preparation and closes the
    /// mstsc window being opened; a session that appears all the same is
    /// stopped then (`stop_on_open`). In a session still signing in, whose
    /// agent has not started, the order waits for the agent, which takes it
    /// before it opens anything. With an agent that doesn't answer any more,
    /// or that never took that order, it signs the session out through an
    /// admin task instead (UAC prompt), which needs no agent.
    fn stop(&mut self, user: &str) {
        let Some(bee) = self.bee(user).cloned() else {
            return;
        };
        let name = bee.windows_user.clone();
        self.watcher.expect(&name);
        self.fixing.remove(&key(&name));
        // A session still waiting its turn just leaves the queue.
        self.start_queue.retain(|(queued, _)| *queued != key(&name));
        if let Some(preparing) = self.preparing.get_mut(&key(&name)) {
            preparing.cancelled = true;
        }
        let Some(session) = self.sessions.get(&key(&name)).copied() else {
            // Not open yet: just close the window being opened. The window
            // is forgotten even if `kill` fails: there is no other way to
            // close it from here.
            if let Some(mut child) = self.mstsc_windows.remove(&key(&name)) {
                let _ = child.kill();
                self.stop_on_open.insert(key(&name), Instant::now());
            }
            // The order to start its macro, left for an agent to come.
            shared::clear_command(&name);
            self.last_poll = None;
            return;
        };
        // Shown as Stopping from now until the session is gone.
        self.stopping.insert(key(&name), Instant::now());
        self.last_stop = Some((key(&name), Instant::now()));
        let signing_in = !self.statuses.contains_key(&key(&name))
            && shared::pending_command(&name) != Some(AgentCommand::SignOut);
        if self.agent_status(&name).is_some() || signing_in {
            match shared::send_command(&name, AgentCommand::SignOut) {
                Ok(()) => self.set_status(format!("Stopping {name}…"), false),
                Err(e) => {
                    self.stopping.remove(&key(&name));
                    self.set_status(format!("{e:#}"), true);
                }
            }
        } else if self.task.is_some() {
            // `run_task` would refuse: the session stays on, and shows it.
            self.stopping.remove(&key(&name));
            self.set_status(
                format!("Cannot stop {name} yet: wait for the current task to finish."),
                true,
            );
        } else {
            // No agent to ask: sign the session out with admin rights.
            let user = key(&name);
            self.run_task(
                format!("Signing {name} out"),
                move || match admin::sign_out(session.id) {
                    Ok(()) => TaskResult {
                        effect: Effect::None,
                        message: format!("{name} is off."),
                        is_error: false,
                    },
                    Err(e) => TaskResult {
                        effect: Effect::StopFailed(user),
                        message: format!("Cannot sign {name} out: {e:#}"),
                        is_error: true,
                    },
                },
            );
        }
        // Poll at the next tick so the row follows the sign-out sooner.
        self.last_poll = None;
    }

    /// Opens the bee's session in an mstsc window, shown `how` (minimized:
    /// without taking the focus). Returns `false` on error, after showing
    /// why in the corner or opening the password dialog when no password is
    /// saved. Returns `true` without a second window when Queenbee already
    /// has an mstsc window for the bee. Windows' "Unknown remote connection"
    /// warning is answered by `rdp::launch`, so the session opens alone.
    fn open_window(&mut self, bee: &Bee, how: Show) -> bool {
        if !self.rdpwrapkit.is_installed() {
            self.set_status("Install RDPWrapKit first (Settings tab).", true);
            return false;
        }
        if !self.has_password(bee) {
            self.handle(Action::Password(bee.windows_user.clone()));
            return false;
        }
        let user = key(&bee.windows_user);
        // One that lost its session shows nothing any more: replaced.
        if self.lost_windows.get(&user).is_some_and(|lost| lost.judged) {
            self.drop_window(&user);
        }
        if self.mstsc_windows.contains_key(&user) {
            return true; // already open
        }
        let Some(rdp_dir) = self.rdp_dir.clone() else {
            return false;
        };
        if !self.sessions.contains_key(&user) {
            // A new session: the status left by the previous one is old, and
            // would read as "the agent doesn't answer" until the new agent
            // starts, 30 s or more later. Without it the bee shows "Signing
            // in…" meanwhile.
            shared::clear_status(&bee.windows_user);
            self.statuses.remove(&user);
            // An order to sign out that the previous session never took
            // would close this one as soon as it opens.
            if shared::pending_command(&bee.windows_user) == Some(AgentCommand::SignOut) {
                shared::clear_command(&bee.windows_user);
            }
        }
        self.stop_on_open.remove(&user);
        match rdp::launch(
            bee,
            self.rdpwrapkit.rdp_port,
            &self.config.general,
            &rdp_dir,
        ) {
            Ok(child) => {
                if how == Show::Minimized {
                    rdp::keep_minimized(child.id(), bee.host);
                } else {
                    // The .rdp file opens it minimized: bring it up. The
                    // window appears some time after mstsc starts, so a
                    // thread tries every 200 ms and gives up after 10 seconds.
                    let (pid, host) = (child.id(), bee.host);
                    std::thread::spawn(move || {
                        for _ in 0..50 {
                            std::thread::sleep(Duration::from_millis(200));
                            if rdp::show(Some(pid), host, how) {
                                break;
                            }
                        }
                    });
                }
                self.mstsc_windows.insert(user, child);
                self.set_status(format!("Opening {}…", bee.windows_user), false);
                true
            }
            Err(e) => {
                self.set_status(format!("{e:#}"), true);
                false
            }
        }
    }

    // ----- Background tasks -----

    /// Runs `job` in a background thread and shows `label` in the info bar
    /// until it ends. Only one task runs at a time: while one runs, the new
    /// job is dropped without running and the corner says to wait. The job
    /// must not touch `QueenbeeApp`; its `TaskResult` says what to change,
    /// and `poll_task` applies it on the window's thread.
    fn run_task(&mut self, label: String, job: impl FnOnce() -> TaskResult + Send + 'static) {
        if self.task.is_some() {
            self.set_status("Wait for the current task to finish.", true);
            return;
        }
        // The result is picked up by `poll_task` (every tick).
        let (sender, result) = mpsc::channel();
        std::thread::spawn(move || {
            // Fails only once the receiver is gone, as Queenbee closes.
            let _ = sender.send(job());
        });
        self.task = Some(Task { label, result });
    }

    /// Applies the result of the background task once it ends: changes the
    /// configuration as its `Effect` says, saves it, and shows its message.
    /// Called at every tick; does nothing while the task still runs. A task
    /// thread that ended without a result (a panic) is reported as an error
    /// and changes nothing.
    fn poll_task(&mut self) {
        let Some(task) = &self.task else { return };
        let result = match task.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => TaskResult {
                effect: Effect::None,
                message: "The task stopped unexpectedly.".into(),
                is_error: true,
            },
        };
        self.task = None;
        match result.effect {
            Effect::None => {}
            Effect::RunSetup(path) => {
                // /SILENT shows only the progress, without questions; the
                // setup closes what is left of Queenbee, replaces it and
                // opens the new one (`installer/queenbee.iss`).
                match Command::new(&path)
                    .args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
                    .spawn()
                {
                    Ok(_) => {
                        self.set_status(result.message, false);
                        // Not `Action::Quit`: Queenbee comes back in a
                        // moment, so it asks nothing and stops no session.
                        self.quitting = true;
                        self.close_now = true;
                    }
                    Err(e) => self.set_status(format!("Cannot start the setup: {e}"), true),
                }
                return;
            }
            Effect::AddBee(bee) => {
                self.selected = Some(key(&bee.windows_user));
                self.config.bees.push(*bee);
                self.save_config();
            }
            Effect::RenameBee {
                old,
                new,
                ask_password,
            } => {
                if let Some(bee) = self
                    .config
                    .bees
                    .iter_mut()
                    .find(|bee| key(&bee.windows_user) == key(&old))
                {
                    bee.windows_user = new.clone();
                }
                self.watcher.forget(&old);
                self.save_config();
                // The old name's .rdp file is useless now (the next launch
                // writes one under the new name). If it can't be deleted it
                // only takes a little disk space.
                if let Some(dir) = &self.rdp_dir {
                    let _ = std::fs::remove_file(dir.join(format!("{old}.rdp")));
                }
                // Everything kept under the old name would show the wrong
                // bee or read the old folder: drop it and let the next sync
                // build it again for the new name.
                self.selected = Some(key(&new));
                self.bee_edit = None;
                self.revolution_view = None;
                self.live = None;
                if ask_password {
                    self.perform(Action::Password(new));
                }
            }
            Effect::RdpFilesAllowed => self.rdp_files_allowed = true,
            Effect::StopFailed(user) => {
                self.stopping.remove(&user);
            }
            Effect::RemoveBee(user) => {
                self.watcher.forget(&user);
                self.config
                    .bees
                    .retain(|bee| key(&bee.windows_user) != key(&user));
                self.save_config();
                self.bee_edit = None;
                self.selected = self.config.bees.first().map(|bee| key(&bee.windows_user));
            }
        }
        // Tasks add, remove or rename accounts and passwords: read the
        // passwords and sessions again rather than guessing what changed.
        self.refresh_credentials();
        self.last_poll = None;
        self.set_status(result.message, result.is_error);
    }

    /// Checks the "New bee" form and starts the admin task. Returns `false`
    /// with `form.error` set when the form is refused, so the dialog stays
    /// open; `true` once the task is started. `true` also comes back when
    /// `run_task` refuses the task because another one runs; the corner
    /// says so, and an existing account's password stays saved then.
    ///
    /// For an existing account the password is saved in your own Credential
    /// Manager before the task starts (no admin rights needed; the admin
    /// task never receives it). If the task then fails to set up the
    /// account, it deletes that password again so a failed attempt leaves
    /// nothing behind.
    ///
    /// The bee is added to the configuration only through
    /// `Effect::AddBee`, after the account exists. A failure while preparing
    /// its macro still adds it, with an error message, because the account
    /// is already there and Start prepares the macro again.
    fn create_bee(&mut self, form: &mut NewBeeForm) -> bool {
        let user = form.user.trim().to_owned();
        let error = if let Err(e) = config::validate_user_name(&user) {
            Some(format!("{e}"))
        } else if self.bee(&user).is_some() {
            Some(format!("{user} already has a session."))
        } else if form.existing && form.password.is_empty() {
            Some("Enter the account's Windows password.".into())
        } else {
            self.missing_macro()
        };
        if error.is_some() {
            form.error = error;
            return false;
        }

        let host = self.config.next_free_host();
        let mut bee = Bee::new(user.clone(), host);
        bee.roblox.username = form.roblox.trim().to_owned();
        bee.width = form.width;
        bee.height = form.height;
        bee.memory_limit_mb = form.memory_limit_mb;
        bee.managed = !form.existing;

        let existing = form.existing;
        if existing {
            // Your own Credential Manager: no admin rights needed.
            if let Err(e) = credentials::save(host, &user, &form.password) {
                form.error = Some(format!("Cannot save the password: {}", e.message()));
                return false;
            }
        }
        let general = self.config.general.clone();
        self.run_task(format!("Setting up {user}"), move || {
            let account = if existing {
                admin::adopt_account(&user)
            } else {
                admin::create_account(&user, host)
            };
            if let Err(e) = account {
                // Undo the password saved above. If that fails too, the
                // setup error below is still the one worth showing.
                if existing {
                    let _ = credentials::delete(host);
                }
                return TaskResult {
                    effect: Effect::None,
                    message: format!("Cannot set up {user}: {e:#}"),
                    is_error: true,
                };
            }
            // Copy its macro and write its plan.
            let (message, is_error) = match shared::prepare_bee(&bee, &general) {
                Ok(()) => (format!("{user} is ready: press Start."), false),
                Err(e) => (format!("{user} was created, but: {e:#}"), true),
            };
            TaskResult {
                effect: Effect::AddBee(Box::new(bee)),
                message,
                is_error,
            }
        });
        true
    }

    /// Returns the error to show if RevolutionMacro.exe isn't chosen yet in
    /// the Settings tab, or `None` when it is.
    fn missing_macro(&self) -> Option<String> {
        self.config
            .general
            .revolution_exe
            .is_none()
            .then(|| "Choose RevolutionMacro.exe in the Settings tab first.".into())
    }

    /// Deletes the bee in an admin task: its Windows account if
    /// `delete_account`, otherwise only what made it a bee, then its saved
    /// password and its shared folder. If the account step fails, nothing
    /// else is removed and the bee stays. Once it succeeds the bee is removed
    /// from the configuration (`Effect::RemoveBee`) even when some of its
    /// files remain, and the message gives the error.
    fn delete_bee(&mut self, user: String, delete_account: bool) {
        let Some(bee) = self.bee(&user).cloned() else {
            return;
        };
        // Its session closing now was asked for: no alert.
        self.watcher.expect(&user);
        self.fixing.remove(&key(&user));
        // The session ends: forget its window. It is forgotten even if
        // `kill` fails, since the bee is going away.
        if let Some(mut child) = self.mstsc_windows.remove(&key(&user)) {
            let _ = child.kill();
        }
        self.run_task(format!("Deleting {user}"), move || {
            let result = if delete_account {
                admin::delete_account(&user)
            } else {
                admin::release_account(&user)
            };
            if let Err(e) = result {
                return TaskResult {
                    effect: Effect::None,
                    message: format!("Cannot delete {user}: {e:#}"),
                    is_error: true,
                };
            }
            // The account is gone or released: a password left behind can't
            // block anything, and a new bee at this address saves its own.
            let _ = credentials::delete(bee.host);
            let (message, is_error) = match shared::remove_bee(&user) {
                Ok(()) => (format!("{user} deleted."), false),
                Err(e) => (
                    format!("{user} deleted, but some files remain: {e:#}"),
                    true,
                ),
            };
            TaskResult {
                effect: Effect::RemoveBee(user),
                message,
                is_error,
            }
        });
    }

    /// Opens the Rename dialog (the bee must be off). For a bee that is on,
    /// the corner says to stop it first and no dialog opens.
    fn open_rename(&mut self, user: &str) {
        let Some(bee) = self.bee(user).cloned() else {
            return;
        };
        if self.state(&bee).is_on() {
            self.set_status(
                format!(
                    "Stop {} first: it can't be renamed while on.",
                    bee.windows_user
                ),
                true,
            );
            return;
        }
        self.dialog = Some(Dialog::Rename {
            user: bee.windows_user,
            error: None,
        });
        self.form_changed = true;
    }

    /// Checks the new name and starts the admin task. `Err` = what's wrong
    /// (the dialog stays open). A change of letter case alone is allowed.
    ///
    /// The bee must be off, because its account, folder and session window
    /// all carry the name. Pending settings are saved and its mstsc window
    /// is closed first. The task renames the Windows account, then the
    /// bee's shared folder. A failed account rename stops there and changes
    /// nothing; a failed folder rename still renames the bee, because the
    /// account already has the new name.
    ///
    /// The configuration changes only through `Effect::RenameBee`, once the
    /// task ends. Accounts Queenbee made get a new random password, saved
    /// by the task; for your own accounts the password dialog opens so you
    /// save the password again under the new name.
    fn rename_bee(&mut self, user: &str, new: &str) -> Result<(), String> {
        let new = new.trim().to_owned();
        config::validate_user_name(&new).map_err(|e| format!("{e}"))?;
        let Some(bee) = self.bee(user).cloned() else {
            return Err("This session doesn't exist anymore.".into());
        };
        if new == bee.windows_user {
            return Err("That's already its name.".into());
        }
        if key(&new) != key(user) && self.bee(&new).is_some() {
            return Err(format!("{new} already has a session."));
        }
        if self.state(&bee).is_on() {
            return Err("Stop this session first.".into());
        }
        self.flush_bee_edit();
        // Close any mstsc window still listed under the old name: after the
        // rename nothing would look it up again. It is forgotten even if
        // `kill` fails.
        if let Some(mut child) = self.mstsc_windows.remove(&key(user)) {
            let _ = child.kill();
        }
        let old = bee.windows_user.clone();
        let managed = bee.managed;
        self.run_task(format!("Renaming {old} to {new}"), move || {
            if let Err(e) = admin::rename_account(&old, &new, bee.host, managed) {
                return TaskResult {
                    effect: Effect::None,
                    message: format!("Cannot rename {old}: {e:#}"),
                    is_error: true,
                };
            }
            let (message, is_error) = match shared::rename_bee(&old, &new) {
                Ok(()) if managed => (format!("{old} is now {new}."), false),
                Ok(()) => (
                    format!("{old} is now {new}: enter its Windows password again."),
                    false,
                ),
                Err(e) => (format!("{old} is now {new}, but {e:#}"), true),
            };
            TaskResult {
                effect: Effect::RenameBee {
                    old,
                    new,
                    ask_password: !managed,
                },
                message,
                is_error,
            }
        });
        Ok(())
    }

    // ----- Bee settings, saved automatically -----

    /// Saves the edited bee once `SAVE_DELAY` has passed since its first
    /// unsaved change. Called at every tick.
    fn autosave_bee_edit(&mut self) {
        if self
            .bee_edit
            .as_ref()
            .and_then(|edit| edit.dirty_since)
            .is_some_and(|since| since.elapsed() >= SAVE_DELAY)
        {
            self.flush_bee_edit();
        }
    }

    /// Saves the edited bee now if it changed. Actions that read the bee's
    /// settings or move away from them (start, rename, selecting another
    /// bee or tab) call this first so they never act on stale settings.
    ///
    /// The new settings replace the bee in `config` and the file is written; if writing fails, the previous
    /// settings go back into `config`, so memory and file stay the same.
    /// The form keeps the unsaved values and is saved again only after the
    /// next change.
    ///
    /// After a successful save the bee's plan is rewritten, which the agent
    /// reads by itself.
    fn flush_bee_edit(&mut self) {
        let Some(edit) = &mut self.bee_edit else {
            return;
        };
        if edit.dirty_since.take().is_none() {
            return;
        }
        let bee = edit.bee.clone();
        let name = bee.windows_user.clone();
        let Some(index) = self
            .config
            .bees
            .iter()
            .position(|b| key(&b.windows_user) == key(&name))
        else {
            return;
        };
        if self.config.bees[index] == bee {
            return;
        }
        let previous = std::mem::replace(&mut self.config.bees[index], bee.clone());
        if !self.save_config() {
            self.config.bees[index] = previous;
            return;
        }
        // Only the plan: the agent applies a new memory limit at once.
        match shared::write_plan(&bee) {
            Ok(()) => self.set_status(format!("{name}: saved."), false),
            Err(e) => self.set_status(format!("{name}: saved, but {e:#}"), true),
        }
    }

    /// Returns the name the copy window shows for a place.
    fn spot_label(spot: &Spot) -> String {
        match spot {
            Spot::Pc => "Your PC".into(),
            Spot::Bee(user) => user.clone(),
            Spot::Export(name) => format!("Saved: {name}"),
            Spot::NewExport => "New saved export".into(),
        }
    }

    /// Where a place keeps its settings (`None`: your Revolution isn't set,
    /// or a new export).
    fn spot_location(&self, spot: &Spot) -> Option<Location> {
        match spot {
            Spot::Pc => self
                .config
                .general
                .revolution_exe
                .as_deref()
                .map(revolution::pc_location),
            Spot::Bee(user) => Some(revolution::bee_location(user)),
            Spot::Export(name) => Some(revolution::export_location(name)),
            Spot::NewExport => None,
        }
    }

    /// Returns the account names of the bees that use Revolution Macro.
    fn revolution_bees(&self) -> Vec<String> {
        self.config
            .bees
            .iter()
            .map(|bee| bee.windows_user.clone())
            .collect()
    }

    /// Opens the copy window: from `from` (a bee) or your PC, to `to`.
    /// Sources are your PC (when RevolutionMacro.exe is chosen), the
    /// Revolution bees, then the saved exports; without `from`, or when it
    /// isn't among them, the first one is chosen. With no source at all,
    /// the corner asks to choose RevolutionMacro.exe and nothing opens.
    fn open_copy(&mut self, from: Option<String>, to: Option<String>) {
        let mut sources = Vec::new();
        if self.config.general.revolution_exe.is_some() {
            sources.push(Spot::Pc);
        }
        sources.extend(self.revolution_bees().into_iter().map(Spot::Bee));
        sources.extend(revolution::saved_exports().into_iter().map(Spot::Export));
        if sources.is_empty() {
            self.set_status("Choose RevolutionMacro.exe in the Settings tab first.", true);
            return;
        }
        let wanted = from.map(Spot::Bee);
        let source = wanted
            .and_then(|spot| sources.iter().position(|s| *s == spot))
            .unwrap_or(0);
        let ticked: Vec<Spot> = to.map(Spot::Bee).into_iter().collect();
        let mut form = CopyForm {
            targets: self.copy_targets(&sources[source], &ticked),
            summary: Err(String::new()),
            parts: Parts::default(),
            export_name: revolution::clean_export_name(
                &Self::spot_label(&sources[source]).replace("Saved: ", ""),
            ),
            error: None,
            sources,
            source,
        };
        form.summary = self.copy_summary(&form);
        self.dialog = Some(Dialog::Copy(Box::new(form)));
        self.form_changed = true;
    }

    /// Where settings from `source` can go: the other Revolution bees, your
    /// PC, a new export. `ticked` stay ticked.
    fn copy_targets(&self, source: &Spot, ticked: &[Spot]) -> Vec<CopyChoice> {
        let mut spots: Vec<Spot> = self.revolution_bees().into_iter().map(Spot::Bee).collect();
        if self.config.general.revolution_exe.is_some() {
            spots.push(Spot::Pc);
        }
        spots.push(Spot::NewExport);
        spots
            .into_iter()
            .filter(|spot| spot != source)
            .map(|spot| {
                let note = match &spot {
                    Spot::Bee(user) if revolution::pending(user) => {
                        "settings already waiting".into()
                    }
                    Spot::Bee(user) if self.agent_status(user).is_some() => {
                        "on: applied now, its macro restarts".into()
                    }
                    Spot::Bee(_) => "off: applied when it starts".into(),
                    Spot::Pc if !jobs::running_here(&[revolution::EXE_NAME]).is_empty() => {
                        "close your Revolution first".into()
                    }
                    Spot::Pc => "your own Revolution Macro".into(),
                    _ => "in the Drop folder".into(),
                };
                CopyChoice {
                    on: ticked.contains(&spot),
                    spot,
                    note,
                }
            })
            .collect()
    }

    /// Reads what the chosen source holds, or returns the sentence the copy
    /// window shows instead: RevolutionMacro.exe isn't chosen, or the place
    /// has no settings yet (any read error is shown that way).
    fn copy_summary(&self, form: &CopyForm) -> Result<Summary, String> {
        let spot = &form.sources[form.source];
        let location = self
            .spot_location(spot)
            .ok_or_else(|| "Choose RevolutionMacro.exe in the Settings tab first.".to_owned())?;
        revolution::summary(&location).map_err(|_| match spot {
            Spot::Bee(user) => {
                format!("{user} has no Revolution settings yet: they appear after its first start.")
            }
            _ => "No Revolution settings here yet: start Revolution once.".to_owned(),
        })
    }

    /// Another source was picked in the copy window: lists the targets for
    /// it again, keeping the ones ticked, and reads what it holds. An index
    /// out of range or the same source changes nothing.
    fn copy_source_changed(&mut self, index: usize) {
        let Some(Dialog::Copy(mut form)) = self.dialog.take() else {
            return;
        };
        if index < form.sources.len() && index != form.source {
            form.source = index;
            let ticked: Vec<Spot> = form
                .targets
                .iter()
                .filter(|choice| choice.on)
                .map(|choice| choice.spot.clone())
                .collect();
            form.targets = self.copy_targets(&form.sources[index], &ticked);
            form.summary = self.copy_summary(&form);
            form.error = None;
        }
        self.dialog = Some(Dialog::Copy(form));
    }

    /// Does the copy. `false` = something failed: the window stays open
    /// and says what.
    ///
    /// Each ticked target is copied on its own and nothing is undone: when
    /// one fails, the others keep their copy, the corner lists the places
    /// that got it, and `form.error` lists the failures, one per line. Your
    /// PC is skipped with an error while your Revolution Macro runs, because
    /// it must be closed for its settings to change. A new export saves the
    /// whole source, so it needs no part ticked; other targets do.
    fn copy_revolution(&mut self, form: &mut CopyForm) -> bool {
        let Some(from) = self.spot_location(&form.sources[form.source]) else {
            form.error = Some("Choose RevolutionMacro.exe in the Settings tab first.".into());
            return false;
        };
        let chosen: Vec<Spot> = form
            .targets
            .iter()
            .filter(|choice| choice.on)
            .map(|choice| choice.spot.clone())
            .collect();
        if chosen.iter().any(|spot| *spot != Spot::NewExport) && !form.parts.any() {
            form.error = Some("Tick at least one thing to copy.".into());
            return false;
        }
        let (mut done, mut errors) = (Vec::new(), Vec::new());
        for spot in chosen {
            let result = match &spot {
                Spot::Bee(user) => {
                    // Applying settings restarts a running macro.
                    self.watcher.expect(user);
                    self.send_revolution(&from, user, form.parts).map(|now| {
                        format!("{user} ({})", if now { "now" } else { "when it starts" })
                    })
                }
                Spot::Pc if !jobs::running_here(&[revolution::EXE_NAME]).is_empty() => {
                    Err(anyhow::anyhow!("close your Revolution Macro first"))
                }
                // `copy_targets` lists your PC only when RevolutionMacro.exe
                // is chosen, so a missing location is skipped silently.
                Spot::Pc => match self.spot_location(&Spot::Pc) {
                    Some(to) => {
                        revolution::apply(&from, &to, form.parts).map(|()| "your PC".to_owned())
                    }
                    None => continue,
                },
                Spot::NewExport => {
                    let name = revolution::clean_export_name(&form.export_name);
                    revolution::save_export(&from, &name).map(|()| format!("export \"{name}\""))
                }
                // Saved exports are sources only; `copy_targets` never
                // offers one as a target.
                Spot::Export(_) => continue,
            };
            match result {
                Ok(text) => done.push(text),
                Err(e) => errors.push(format!("{}: {e:#}", Self::spot_label(&spot))),
            }
        }
        if !done.is_empty() {
            self.set_status(
                format!("Revolution settings copied to {}.", done.join(", ")),
                false,
            );
        }
        if errors.is_empty() {
            // The selected bee may be a target: read its settings again so
            // the Macro page shows the copy (or its "pending" mark).
            self.revolution_view = None;
            true
        } else {
            form.error = Some(errors.join("\n"));
            false
        }
    }

    /// Sends settings to a bee; `Ok(true)` if it applies them now (on).
    /// `Ok(false)` means the package waits in the bee's folder until its
    /// agent applies it when the session next opens. A bee that never
    /// started has no folder yet and gets an error instead.
    fn send_revolution(&self, from: &Location, user: &str, parts: Parts) -> anyhow::Result<bool> {
        if !shared::bee_dir(user).exists() {
            anyhow::bail!("start it once first");
        }
        revolution::send_to_bee(from, user, parts)?;
        if self.agent_status(user).is_some() {
            shared::send_command(user, AgentCommand::ImportSettings)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// The Live section of the Hive: while it shows a bee that is on, asks
    /// its agent for pictures of its screen, and says whether they are
    /// live. Called by `sync` at every refresh; the pictures themselves are
    /// shown by `poll_live`, every `FAST`.
    ///
    /// Queenbee and the agent only share files. Queenbee touches a "wanted"
    /// file at most once a second while the section is open, and the agent
    /// writes a picture about 11 times a second for 3 seconds after each
    /// touch. So the pictures stop by themselves soon after the section
    /// closes or Queenbee quits, and nothing has to tell the agent to stop.
    ///
    /// Leaving the section, or switching to another bee, clears the picture
    /// and closes the big view, so an old bee's screen never shows under a
    /// new name. The text under the picture says "Live" while it is under
    /// 2 seconds old.
    fn sync_live(&mut self, ui: &AppWindow, selected: Option<&Bee>) {
        let g = ui.global::<App>();
        // Section 3 of a bee's settings is "Live" (see `ui/app.slint`).
        let shown = self.page == Page::Hive && g.get_hive_open() && g.get_bee_section() == 3;
        let Some(bee) = selected.filter(|_| shown) else {
            if self.live.take().is_some() {
                g.set_live_frame(slint::Image::default());
                g.set_live_has_frame(false);
            }
            g.set_live_big(false);
            return;
        };
        let user = key(&bee.windows_user);
        if self.live.as_ref().is_none_or(|live| live.user != user) {
            self.live = Some(LiveView {
                user: user.clone(),
                taken: None,
                asked: None,
            });
            g.set_live_frame(slint::Image::default());
            g.set_live_has_frame(false);
        }
        let agent = self.agent_status(&bee.windows_user).is_some();
        let on = self.state(bee).is_on();
        let Some(live) = self.live.as_mut() else {
            return;
        };
        // Asking once a second keeps the agent's 3-second window open
        // without writing the file at every 250 ms refresh.
        if agent
            && live
                .asked
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
        {
            live::request(&user);
            live.asked = Some(Instant::now());
        }
        let age = live
            .taken
            .and_then(|taken| taken.elapsed().ok())
            .map(|age| age.as_secs());
        g.set_live_text(
            match (on, agent, age) {
                (false, _, _) => "Start this session to see it live.".to_owned(),
                (true, false, _) => "Waiting for the session to be ready…".to_owned(),
                (true, true, Some(age)) if age < 2 => "Live".to_owned(),
                (true, true, Some(age)) => format!("Last picture {age} s ago"),
                (true, true, None) => "Waiting for the first picture…".to_owned(),
            }
            .into(),
        );
    }

    /// Keeps the Macro section (section 2 of an open bee) going while it is
    /// shown: asks the bee's agent for pictures of its Revolution Macro
    /// window about once a second, as `sync_live` does for the screen, and
    /// says what the section shows. The pictures and the events go through
    /// `poll_macro_view`, every `FAST`.
    ///
    /// Leaving the section or switching bees clears the picture, the tabs
    /// of Revolution's windows and the big view. A picture left from before
    /// the section opened is never shown: you would click on what is no
    /// longer there. The tabs change only when the agent's list does, so a
    /// tab just clicked keeps its mark until the agent shows that window.
    fn sync_macro_view(&mut self, ui: &AppWindow, selected: Option<&Bee>) {
        let g = ui.global::<App>();
        // Section 2 of a bee's settings is "Macro" (see `ui/app.slint`).
        let shown = self.page == Page::Hive && g.get_hive_open() && g.get_bee_section() == 2;
        let clear = || {
            g.set_macro_frame(slint::Image::default());
            g.set_macro_has_frame(false);
        };
        let Some(bee) = selected.filter(|_| shown) else {
            if self.macro_view.take().is_some() {
                clear();
                g.set_macro_windows(Default::default());
            }
            g.set_macro_big(false);
            return;
        };
        let user = key(&bee.windows_user);
        if self
            .macro_view
            .as_ref()
            .is_none_or(|view| view.user != user)
        {
            self.macro_view = Some(MacroView {
                user: user.clone(),
                taken: SystemTime::now().checked_sub(Duration::from_secs(2)),
                asked: None,
                pending: Vec::new(),
                windows: Vec::new(),
                pick: None,
            });
            clear();
            g.set_macro_windows(Default::default());
        }
        let on = self.state(bee).is_on();
        // (Revolution's window is open, Revolution runs), from the agent.
        let status = self
            .agent_status(&bee.windows_user)
            .map(|status| (status.revolution_window, status.macro_running));
        let Some(view) = self.macro_view.as_mut() else {
            return;
        };
        if status.is_some()
            && view
                .asked
                .is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
        {
            macroview::request(&user, view.pick);
            view.asked = Some(Instant::now());
        }
        let open = matches!(status, Some((Some(true), _)));
        // An unreadable list (being replaced) keeps the tabs as they are; a
        // closed Revolution has no tabs.
        let windows = if open {
            macroview::windows(&user)
        } else {
            Some(Vec::new())
        };
        if let Some(windows) = windows
            && windows != view.windows
        {
            let titles: Vec<slint::SharedString> = windows
                .iter()
                .map(|entry| entry.title.as_str().into())
                .collect();
            g.set_macro_windows(slint::ModelRc::new(slint::VecModel::from(titles)));
            if let Some(index) = windows.iter().position(|entry| entry.shown) {
                g.set_macro_window(index as i32);
            }
            view.windows = windows;
        }
        if !open && g.get_macro_has_frame() {
            clear();
        }
        let age = view
            .taken
            .filter(|_| g.get_macro_has_frame())
            .and_then(|taken| taken.elapsed().ok())
            .map(|age| age.as_secs());
        let text = match (on, status) {
            (false, _) => "Start this session to use its Revolution Macro here.".to_owned(),
            (true, None) => "Waiting for the session to be ready…".to_owned(),
            (true, Some((None, _))) => {
                "This session's agent is older than Queenbee: stop the session and start it again to use Revolution here.".to_owned()
            }
            (true, Some((Some(false), false))) => "Revolution Macro is closed.".to_owned(),
            (true, Some((Some(false), true))) => "Revolution Macro runs but shows no window yet…".to_owned(),
            (true, Some((Some(true), _))) => match age {
                Some(age) if age < 2 => "Live".to_owned(),
                Some(age) => format!("Last picture {age} s ago"),
                None => "Waiting for the first picture…".to_owned(),
            },
        };
        g.set_macro_text(text.into());
        g.set_macro_can_open(matches!((on, status), (true, Some((Some(false), false)))));
    }

    /// Every `FAST` while the Macro section is shown: shows the agent's
    /// newest picture of Revolution's window, and sends the moves made on
    /// it since the last call.
    fn poll_macro_view(&mut self, ui: &AppWindow) {
        let Some(view) = self.macro_view.as_mut() else {
            return;
        };
        let g = ui.global::<App>();
        if let Some(frame) = live::read_frame_file(&macroview::frame_path(&view.user), view.taken) {
            let area = (g.get_macro_area_width(), g.get_macro_area_height());
            g.set_macro_frame(fitted_image(&frame, area, ui.window().scale_factor()));
            // Pointer positions map to the agent's picture, not the smaller one.
            g.set_macro_width(frame.width as i32);
            g.set_macro_height(frame.height as i32);
            g.set_macro_has_frame(true);
            view.taken = Some(frame.taken);
        }
        view.send_pending();
    }

    /// Every `FAST` while the Live section is shown: shows the agent's
    /// newest picture of the bee's screen, shrunk to where it is drawn as
    /// in the Macro section. The picture file is read only when it is newer
    /// than the one shown.
    fn poll_live(&mut self, ui: &AppWindow) {
        let Some(view) = self.live.as_mut() else {
            return;
        };
        let g = ui.global::<App>();
        if let Some(frame) = live::read_frame(&view.user, view.taken) {
            let area = (g.get_live_area_width(), g.get_live_area_height());
            g.set_live_frame(fitted_image(&frame, area, ui.window().scale_factor()));
            g.set_live_width(frame.width as i32);
            g.set_live_height(frame.height as i32);
            g.set_live_has_frame(true);
            view.taken = Some(frame.taken);
        }
    }

    /// Queues one event made on the Macro section's picture; a move
    /// replaces the move before it, if not sent yet. Anything but a move is
    /// sent at once, with the moves before it, instead of waiting up to
    /// `FAST` for `poll_macro_view`: a click shows sooner.
    fn macro_event(&mut self, event: macroview::Input) {
        let Some(view) = self.macro_view.as_mut() else {
            return;
        };
        if matches!(
            (view.pending.last(), event),
            (
                Some(macroview::Input::Move { .. }),
                macroview::Input::Move { .. }
            )
        ) {
            view.pending.pop();
        }
        view.pending.push(event);
        if !matches!(event, macroview::Input::Move { .. }) {
            // First, so the agent knows it when the click stops the macro.
            shared::mark_in_use(&view.user);
            view.send_pending();
        }
    }

    /// Runs the uninstaller the setup put next to queenbee.exe
    /// (`unins000.exe`, which asks for confirmation itself), then closes
    /// Queenbee as Quit does, so the uninstaller can delete queenbee.exe. A
    /// Queenbee that was not installed with its setup has no uninstaller:
    /// it says so and stays open. The sessions' Windows accounts and
    /// `C:\ProgramData\Queenbee` are not removed.
    fn uninstall(&mut self) {
        let uninstaller = std::env::current_exe()
            .ok()
            .and_then(|exe| Some(exe.parent()?.join("unins000.exe")))
            .filter(|path| path.is_file());
        let Some(uninstaller) = uninstaller else {
            self.set_status(
                "This Queenbee was not installed with its setup: delete its folder to remove it.",
                true,
            );
            return;
        };
        match Command::new(&uninstaller).spawn() {
            Ok(_) => self.handle(Action::Quit),
            Err(e) => self.set_status(format!("Cannot run the uninstaller: {e}"), true),
        }
    }

    /// Shows the Revolution window at `index` in the Macro section's tabs:
    /// the pick is written for the agent at once, which shows that window
    /// at its next scan (within a quarter of a second). An index past the
    /// list (it changed meanwhile) is ignored.
    fn pick_macro_window(&mut self, index: usize) {
        let Some(view) = self.macro_view.as_mut() else {
            return;
        };
        let Some(entry) = view.windows.get(index) else {
            return;
        };
        let seq = view.pick.map_or(1, |pick| pick.seq + 1);
        view.pick = Some(macroview::Pick {
            seq,
            window: entry.id,
        });
        macroview::request(&view.user, view.pick);
        view.asked = Some(Instant::now());
    }

    /// A key pressed while the Macro section's picture has the focus: the
    /// key or text sent to Revolution, or for Ctrl+V the text on this PC's
    /// clipboard (typed: the web view can't see a Ctrl held from here).
    /// Returns whether anything is sent; other keys go on to the window.
    fn macro_key(&mut self, text: &str, control: bool, alt: bool) -> bool {
        let events = if control && !alt && text.eq_ignore_ascii_case("v") {
            let pasted = clipboard_text().unwrap_or_default();
            macroview::typed(&pasted)
                .into_iter()
                .take(PASTE_LIMIT)
                .collect()
        } else {
            macroview::key_input(text, control, alt)
        };
        for event in &events {
            self.macro_event(*event);
        }
        !events.is_empty()
    }

    /// Reads the selected Revolution bee's settings again when the copy
    /// shown is more than 3 seconds old or belongs to another bee, because
    /// the bee's macro may have changed them since. With no bee selected,
    /// `revolution_view` is cleared instead.
    ///
    /// A failed read leaves `summary` empty, which the Macro page shows as
    /// "no settings yet", so a bee that never ran Revolution shows no error.
    fn refresh_revolution_view(&mut self) {
        let Some(bee) = self.selected_bee() else {
            self.revolution_view = None;
            return;
        };
        let user = key(&bee.windows_user);
        let fresh = self.revolution_view.as_ref().is_some_and(|view| {
            view.user == user && view.read_at.elapsed() < Duration::from_secs(3)
        });
        if !fresh {
            // A bee set up when every bee shared `bin\RevolutionMacro.exe`
            // has no settings of its own yet: it gets a copy of the shared
            // ones before they are read. A failed copy is ignored here; the
            // page then shows the bee as having no settings yet.
            let _ = revolution::adopt_shared_settings(&user);
            self.revolution_view = Some(RevolutionView {
                summary: revolution::summary(&revolution::bee_location(&user)).ok(),
                pending: revolution::pending(&user),
                user,
                read_at: Instant::now(),
            });
        }
    }

    // ----- Closing Queenbee -----

    /// Reports whether at least one bee counts as on (see `BeeState::is_on`),
    /// which decides whether closing Queenbee asks first.
    fn any_bee_on(&self) -> bool {
        self.config.bees.iter().any(|bee| self.state(bee).is_on())
    }

    /// Hides the window next to the clock instead of closing Queenbee,
    /// when it keeps running there (Settings > General), and reports whether
    /// it did. The first time, a notification says where it went.
    fn hide_to_tray(&mut self) -> bool {
        if self.config.general.quit_on_close || self.quitting {
            return false;
        }
        if !self.told_tray {
            self.told_tray = true;
            self.notifier.notify(
                "Queenbee keeps running",
                "It's next to the clock: click its icon to open it, right-click for Start all, Stop all or Quit.",
                false,
            );
        }
        true
    }

    /// Does what the icon next to the clock asked since the last tick
    /// (`tray::take_events`), and reports whether the window must show: to
    /// open it, or because what was asked opened a dialog (a warning, the
    /// Quit question) that nobody would see while it is hidden.
    fn tray_events(&mut self) -> bool {
        let events = tray::take_events();
        if events.is_empty() {
            return false;
        }
        let mut show = false;
        for event in events {
            match event {
                tray::Event::Open => show = true,
                tray::Event::StartAll => self.handle(Action::StartAll),
                tray::Event::PauseAll => self.handle(Action::PauseAll),
                tray::Event::StopAll => self.handle(Action::StopAll),
                tray::Event::Quit => self.handle(Action::Quit),
                tray::Event::Viewer => self.viewer_key(),
                tray::Event::IconLost => {
                    let shown = !self.config.general.quit_on_close;
                    self.notifier.set_shown(shown);
                }
            }
        }
        show || self.dialog.is_some()
    }

    /// Answers a request to close the window (title bar or "Close
    /// Queenbee") and returns `true` when the window may close now.
    ///
    /// While a bee is on and Settings does not skip the question, it opens
    /// the Quit dialog and returns `false`; the dialog's OK then closes the
    /// window through `close_now`. A second request while the dialog is
    /// open changes nothing. Once `quitting` is set, every later request is
    /// accepted, so the close the dialog triggers is not asked again.
    fn close_requested(&mut self) -> bool {
        if self.quitting {
            return true;
        }
        if self.any_bee_on() && !self.config.general.skip_close_confirm {
            if self.dialog.is_none() {
                self.dialog = Some(Dialog::Quit {
                    stop: self.stops_on_quit(),
                    dont_ask: false,
                });
                self.form_changed = true;
            }
            false
        } else {
            self.quitting = true;
            self.stop_bees_if_asked();
            true
        }
    }

    /// Reports whether quitting Queenbee stops the sessions: when Settings >
    /// General says so, and Queenbee doesn't keep running next to the
    /// clock. Kept running there, Queenbee is meant to stay up with the
    /// sessions, and Quit leaves them running (Stop all stops them).
    fn stops_on_quit(&self) -> bool {
        self.config.general.stop_bees_on_close && self.config.general.quit_on_close
    }

    /// Asks every bee that is on to sign out when Settings says to stop the
    /// bees on close. It only leaves the order in each bee's command file
    /// and returns at once: the agents sign out after Queenbee has gone. A
    /// bee whose order cannot be written stays on, and nothing reports it
    /// because the window is closing.
    fn stop_bees_if_asked(&self) {
        if !self.stops_on_quit() {
            return;
        }
        for bee in self
            .config
            .bees
            .iter()
            .filter(|bee| self.state(bee).is_on())
        {
            let _ = shared::send_command(&bee.windows_user, AgentCommand::SignOut);
        }
    }

    // ----- RDPWrapKit -----

    /// Starts the RDPWrapKit download and installation in a background
    /// thread and switches `install` to `Running`, whose events
    /// `poll_install` reads at every tick. The thread blocks on the UAC
    /// prompt and the installer, so it must not run on the window's thread.
    fn start_install(&mut self) {
        let (sender, events) = mpsc::channel();
        std::thread::spawn(move || {
            rdpwrapkit::download_and_install(|event| {
                // A send fails only when Queenbee stopped listening (the
                // window closed): the installer goes on without reporting.
                let _ = sender.send(event);
            });
        });
        self.install = Install::Running {
            events,
            step: "Preparing…".into(),
        };
    }

    /// Reads every step the installer thread sent since the last tick,
    /// shows the newest one in the info bar and, once the thread finishes,
    /// checks RDPWrapKit again and shows the result in the corner. It
    /// never waits: an empty channel ends the reading until the next tick.
    fn poll_install(&mut self) {
        let Install::Running { events, step } = &mut self.install else {
            return;
        };
        loop {
            match events.try_recv() {
                Ok(InstallEvent::Step(text)) => *step = text,
                Ok(InstallEvent::Finished(result)) => {
                    self.install = Install::Idle;
                    self.rdpwrapkit = rdpwrapkit::check();
                    match result {
                        Ok(text) => self.set_status(text, false),
                        Err(text) => {
                            self.set_status(format!("RDPWrapKit installation: {text}"), true)
                        }
                    }
                    return;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    // The thread ended without its `Finished` event (a
                    // panic): back to idle so the info bar does not show
                    // the last step forever.
                    self.install = Install::Idle;
                    return;
                }
            }
        }
    }

    // =====================================================================
    // The window: what it asks for
    // =====================================================================

    /// Runs the background work of one timer tick (every `TICK`): results
    /// of background threads, the sessions and agents' statuses (every
    /// `POLL_INTERVAL`) and the autosave of the edited bee. `sync` then
    /// shows the result; `refresh` calls both in that order.
    fn tick(&mut self) {
        // Forget mstsc windows that were closed
        // (`try_wait` returns `Ok(None)` while the process is still running).
        self.mstsc_windows
            .retain(|_, child| matches!(child.try_wait(), Ok(None)));
        self.poll_install();
        self.poll_preparing();
        self.poll_task();
        self.poll_states();
        self.note_use();
        self.startup_on = startup::is_on();
        // Awake while a session is on, unless sleep is allowed.
        let awake = !self.config.general.allow_sleep
            && self.config.bees.iter().any(|bee| self.state(bee).is_on());
        if awake != self.awake {
            keep_awake(awake);
            self.awake = awake;
        }
        self.poll_update();
        let running = self
            .config
            .bees
            .iter()
            .filter(|bee| self.state(bee) == BeeState::Running)
            .count();
        let tip = format!("{running} of {} running", self.config.bees.len());
        self.notifier.set_tip(&tip);
        self.run_start_queue();
        viewer::prune();
        self.run_pending_viewer();
        self.run_schedule();
        self.run_open_start();
        self.run_reminders();
        self.run_shutdown();
        self.autosave_bee_edit();
        self.ticks = self.ticks.saturating_add(1);
    }

    /// Turns the window's `act` callback into an `Action` and hands it to
    /// `handle`. `kind` names the click; `arg` is usually a bee's account
    /// name, and for some clicks a number (a list index, or "1"/"0" for a
    /// switch). An unknown `kind` is ignored.
    ///
    /// Clicks that only change what the window shows (the copy window's
    /// ticks, links to web pages) are done
    /// here and never reach `handle`, so they never show the freeze
    /// warning.
    fn act(&mut self, kind: &str, arg: &str, ui: &AppWindow) {
        let user = arg.to_owned();
        let number = arg.parse::<usize>().unwrap_or(0);
        let action = match kind {
            "refresh" => Action::Refresh,
            "install-rdp" => Action::InstallRdpWrapKit,
            "allow-rdp-files" => Action::AllowRdpFiles,
            "new-bee" => Action::NewBee,
            "browse-revolution" => Action::BrowseRevolution,
            "choose-macro" => {
                // Section 3 of Settings is "Folders", where RevolutionMacro.exe
                // is chosen (see `ui/app.slint`).
                ui.global::<App>().set_system_section(3);
                Action::Show(Page::System)
            }
            "select" => Action::Select(user),
            "show" => Action::Show(Page::ALL.get(number).copied().unwrap_or(Page::Hive)),
            "bee-settings" => {
                // Its settings open under its row in the Hive.
                ui.global::<App>().set_hive_open(true);
                Action::OpenPage(user, Page::Hive)
            }
            "macro-settings" => {
                // The Macro section of its settings, under its row.
                let g = ui.global::<App>();
                g.set_hive_open(true);
                g.set_bee_section(2);
                Action::OpenPage(user, Page::Hive)
            }
            "start" => Action::Start(user),
            "open-macro" => Action::OpenMacro(user),
            "pause" => Action::Pause(user),
            "stop" => Action::Stop(user),
            "start-all" => Action::StartAll,
            "pause-all" => Action::PauseAll,
            "stop-all" => Action::StopAll,
            "open-window" => Action::OpenWindow(user),
            "fullscreen" => Action::FullScreen(user),
            "macro-window" => return self.pick_macro_window(number),
            "delete" => Action::Delete(user),
            "password" => Action::Password(user),
            "reset-password" => Action::ResetPassword(user),
            "rename" => return self.open_rename(&user),
            "open-backups" => Action::OpenFolder(shared::backups_dir(&user)),
            "open-drop" => Action::OpenFolder(shared::drop_dir()),
            "open-rev-exports" => Action::OpenFolder(revolution::exports_dir()),
            "open-shared" => Action::OpenFolder(shared::root()),
            "open-app-dir" => match config::app_dir() {
                Ok(dir) => Action::OpenFolder(dir),
                Err(_) => return,
            },
            "rev-copy-to" => Action::CopyRevolution {
                from: None,
                to: Some(user),
            },
            "rev-copy-from" => Action::CopyRevolution {
                from: Some(user),
                to: None,
            },
            "rc-source" => return self.copy_source_changed(number),
            "rc-target" => {
                if let Some(Dialog::Copy(form)) = &mut self.dialog
                    && let Some(choice) = form.targets.get_mut(number)
                {
                    choice.on = !choice.on;
                    form.error = None;
                }
                return;
            }
            "rdp-project" => return shell::open_url(rdpwrapkit::PROJECT_URL),
            "dismiss-toast" => {
                // A click on the toast hides it at once. Forgetting the
                // message also lets the next one replace it even when this
                // one was an error (see `set_status`'s callers), and `sync`
                // leaves toast-shown alone while there is none, so it is
                // set here.
                self.status = None;
                ui.global::<App>().set_toast_shown(false);
                return;
            }
            "theme" => Action::SetTheme(
                [ThemeChoice::System, ThemeChoice::Light, ThemeChoice::Dark]
                    .get(number)
                    .copied()
                    .unwrap_or_default(),
            ),
            "startup" => {
                match startup::set(arg == "1") {
                    Ok(()) => self.startup_on = startup::is_on(),
                    Err(e) => {
                        self.set_status(format!("Cannot change the startup entry: {e:#}"), true)
                    }
                }
                return;
            }
            "update-install" => return self.install_update(),
            "update-check" => return self.check_update(),
            "update-notes" => {
                if let UpdateState::Available(release) = &self.update {
                    shell::open_url(&release.page);
                }
                return;
            }
            "close-to-tray" => {
                self.config.general.quit_on_close = arg != "1";
                let shown = !self.config.general.quit_on_close;
                self.notifier.set_shown(shown);
                self.save_config();
                return;
            }
            "keep-awake" => {
                self.config.general.allow_sleep = arg != "1";
                self.save_config();
                return;
            }
            "startup-minimized" => {
                self.config.general.show_window_at_startup = arg != "1";
                self.save_config();
                return;
            }
            "close-window-stops" => {
                self.config.general.keep_session_on_window_close = arg != "1";
                self.save_config();
                return;
            }
            "start-all-on-open" => {
                self.config.general.start_all_on_open = arg == "1";
                self.save_config();
                return;
            }
            "rem-add" | "rem-preset" | "rem-edit" | "rem-delete" | "rem-on" | "rem-name" | "rem-every" | "rem-unit"
            | "rem-time" | "rem-now" | "rem-to" | "rem-test" => return self.reminders_act(kind, arg),
            "ask-close" => Action::SetConfirmClose(arg == "1"),
            "stop-on-close" => Action::SetStopOnClose(arg == "1"),
            "low-ram-all" => Action::LowRamAll,
            "windows-in-taskbar" => Action::SetWindowsInTaskbar(arg == "1"),
            "alert" | "alert-fix" | "alert-windows" | "alert-discord" | "alert-test"
            | "discord-webhook" | "discord-mention" | "discord-test"
            | "sched-start-on" | "sched-stop-on" | "sched-shutdown" | "sched-time"
            | "sched-day" | "sched-bee" => {
                return self.alerts_and_schedule(kind, arg, ui);
            }
            "quit" => Action::Quit,
            "uninstall" => Action::Uninstall,
            _ => return,
        };
        self.handle(action);
    }

    /// Handles the clicks of Automation > Alerts, Discord and Schedule, which
    /// only change settings: each saves them at once, and the window shows
    /// the saved values at the next sync. `arg` is "index:1" or "index:0"
    /// for an alert's switch, "1" or "0" for the other switches, the typed
    /// text for the webhook link or the account to mention, a day's index
    /// (Monday = 0), or a
    /// session's account name. The times are read from the window's
    /// pickers, as minutes in steps of 5.
    ///
    /// The Test button of Alerts sends a notification at once; the one of
    /// Discord posts in a background task that reports whether Discord took
    /// it.
    fn alerts_and_schedule(&mut self, kind: &str, arg: &str, ui: &AppWindow) {
        let general = &mut self.config.general;
        match kind {
            "alert" => {
                let (index, on) = arg.split_once(':').unwrap_or((arg, "0"));
                if let Some(alert) = index.parse::<usize>().ok().and_then(|i| Kind::ALL.get(i)) {
                    alert.set(&mut general.alerts, on == "1");
                }
            }
            "alert-fix" => {
                let (index, on) = arg.split_once(':').unwrap_or((arg, "0"));
                if let Some(alert) = index.parse::<usize>().ok().and_then(|i| Kind::ALL.get(i)) {
                    alert.set_fix(&mut general.alerts, on == "1");
                }
            }
            "alert-windows" => general.alerts.windows = arg == "1",
            "alert-discord" => general.alerts.discord = arg == "1",
            "alert-test" => return self.test_notification(),
            "discord-webhook" => general.alerts.discord_webhook = arg.trim().to_owned(),
            "discord-mention" => general.alerts.discord_mention = arg.trim().to_owned(),
            "discord-test" => return self.test_discord(),
            "sched-start-on" => general.schedule.start_on = arg == "1",
            "sched-stop-on" => general.schedule.stop_on = arg == "1",
            "sched-shutdown" => {
                general.schedule.shutdown = arg == "1";
                // Shutting down follows the stop time: it can only work with it on.
                general.schedule.stop_on |= general.schedule.shutdown;
            }
            "sched-time" => {
                let g = ui.global::<App>();
                // Picker indexes: hours 0-23, minutes in steps of 5.
                let minutes =
                    |hour: i32, five: i32| (hour.clamp(0, 23) * 60 + five.clamp(0, 11) * 5) as u16;
                general.schedule.start =
                    minutes(g.get_sched_start_hour(), g.get_sched_start_minute());
                general.schedule.stop = minutes(g.get_sched_stop_hour(), g.get_sched_stop_minute());
            }
            "sched-day" => {
                if let Some(day) = arg
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| general.schedule.days.get_mut(i))
                {
                    *day = !*day;
                }
            }
            "sched-bee" => {
                if let Some(bee) = self
                    .config
                    .bees
                    .iter_mut()
                    .find(|bee| key(&bee.windows_user) == key(arg))
                {
                    bee.follow_schedule = !bee.follow_schedule;
                    // The open editor holds a copy of this bee: keep it in
                    // step, or its next autosave would undo the tick.
                    if let Some(edit) = &mut self.bee_edit
                        && edit.user == key(arg)
                    {
                        edit.bee.follow_schedule = bee.follow_schedule;
                    }
                }
            }
            _ => return,
        }
        self.save_config();
    }

    /// Handles the clicks of Automation > Reminders, which only change settings
    /// and save them at once; the window shows the saved values at the next
    /// sync. `arg` starts with the reminder's index, then ":" and the value
    /// where there is one: "1"/"0" for the switch and the hours box, the
    /// place in `ReminderTarget::ALL` for where it goes, the typed name or number, or "hour:minute" for the first time. A number
    /// that isn't one (an empty box while typing) is ignored.
    fn reminders_act(&mut self, kind: &str, arg: &str) {
        let now = Moment::now();
        let (index, value) = arg.split_once(':').unwrap_or((arg, ""));
        let index = index.parse::<usize>().ok();
        let list = &mut self.config.general.reminders;
        if kind == "rem-add" {
            // The new one opens, to be named.
            self.editing_reminder = Some(list.len());
            list.push(Reminder {
                name: String::new(),
                every: 15,
                in_hours: false,
                since: now.minutes(),
                on: true,
                to: ReminderTarget::default(),
            });
            self.save_config();
            return;
        }
        if kind == "rem-preset" {
            if let Some(preset) = index.and_then(|i| reminders::PRESETS.get(i)) {
                list.push(reminders::from_preset(preset, now));
                self.save_config();
            }
            return;
        }
        let Some(index) = index.filter(|&i| i < list.len()) else {
            return;
        };
        if kind == "rem-test" {
            let reminder = list[index].clone();
            if !self.ring(&reminder, now) {
                self.set_status("Add a webhook in the Discord tab first.", true);
            }
            return;
        }
        if kind == "rem-edit" {
            // One open at a time: opening one closes the other.
            self.editing_reminder = (self.editing_reminder != Some(index)).then_some(index);
            return;
        }
        if kind == "rem-delete" {
            list.remove(index);
            // The open one keeps its card when the list moves up.
            self.editing_reminder = match self.editing_reminder {
                Some(open) if open == index => None,
                Some(open) if open > index => Some(open - 1),
                open => open,
            };
            self.save_config();
            return;
        }
        let reminder = &mut list[index];
        // The number in the box, in its unit.
        let shown = |reminder: &Reminder| {
            if reminder.in_hours {
                reminder.every / 60
            } else {
                reminder.every
            }
        };
        match kind {
            "rem-on" => reminder.on = value == "1",
            "rem-name" => reminder.name = value.to_owned(),
            "rem-every" => {
                let Some(number) = value.trim().parse::<u32>().ok().filter(|&n| n > 0) else {
                    return;
                };
                let minutes = if reminder.in_hours {
                    number.saturating_mul(60)
                } else {
                    number
                };
                reminder.every = minutes.min(reminders::MAX_EVERY);
            }
            "rem-unit" => {
                // The number stays, its unit changes: 2 min becomes 2 h.
                let number = shown(reminder).max(1);
                reminder.in_hours = value == "1";
                let minutes = if reminder.in_hours {
                    number * 60
                } else {
                    number
                };
                reminder.every = minutes.min(reminders::MAX_EVERY);
            }
            "rem-time" => {
                let (hour, minute) = value.split_once(':').unwrap_or((value, "0"));
                let hour = hour.parse::<u16>().unwrap_or(0).min(23);
                let minute = minute.parse::<u16>().unwrap_or(0).min(59);
                reminder.since = reminders::today_at(now, hour * 60 + minute).minutes();
            }
            "rem-now" => reminder.since = now.minutes(),
            "rem-to" => {
                let Some(to) = value
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| ReminderTarget::ALL.get(i))
                else {
                    return;
                };
                reminder.to = *to;
            }
            _ => return,
        }
        self.save_config();
    }

    /// Shows a test Windows notification.
    fn test_notification(&mut self) {
        self.notifier
            .notify("Test", "Alerts from Queenbee show up like this.", false);
        self.set_status("Test notification sent.", false);
    }

    /// Posts a test message to the Discord webhook, mentioning the account
    /// the others will; the result shows in the corner once Discord answers.
    fn test_discord(&mut self) {
        let settings = self.config.general.alerts.clone();
        if !alerts::is_discord_webhook(&settings.discord_webhook) {
            self.set_status(
                if settings.discord_webhook.is_empty() {
                    "Paste a webhook link first."
                } else {
                    "That link isn't a Discord webhook."
                },
                true,
            );
            return;
        }
        let url = settings.discord_webhook;
        let mention = alerts::mention_id(&settings.discord_mention).map(str::to_owned);
        // With a session on, the test shows its picture as the alerts will.
        let pictured = self
            .config
            .bees
            .iter()
            .find(|bee| self.state(bee).is_on())
            .map(|bee| bee.windows_user.clone());
        self.run_task("Sending a test message to Discord".into(), move || {
            let picture = pictured.as_deref().and_then(alerts::session_picture);
            let text = match &pictured {
                Some(user) => format!(
                    "Alerts from Queenbee show up like this, with a picture of {user} when it helps."
                ),
                None => "Alerts from Queenbee show up like this.".to_owned(),
            };
            let alert = DiscordAlert {
                title: "Test".to_owned(),
                session: pictured.clone(),
                text,
                action: None,
                tone: AlertTone::Good,
                mention,
            };
            match alerts::post_discord(&url, &alert, picture.as_deref()) {
                Ok(()) => TaskResult {
                    effect: Effect::None,
                    message: "Test message sent to Discord.".into(),
                    is_error: false,
                },
                Err(e) => TaskResult {
                    effect: Effect::None,
                    message: format!("Discord refused the test message: {e:#}"),
                    is_error: true,
                },
            }
        });
    }

    /// Points the editor at the selected bee: `bee_edit` is replaced by a
    /// fresh copy of its settings when another bee is selected. With no bee
    /// selected, `bee_edit` is cleared.
    ///
    /// A replaced `bee_edit` is dropped without saving, so callers that
    /// change the selection save it first with `flush_bee_edit`.
    fn ensure_editors(&mut self) {
        let Some(bee) = self.selected_bee().cloned() else {
            self.bee_edit = None;
            return;
        };
        let user = key(&bee.windows_user);
        if self.bee_edit.as_ref().is_none_or(|edit| edit.user != user) {
            self.bee_edit = Some(BeeEdit {
                user: user.clone(),
                bee: bee.clone(),
                dirty_since: None,
            });
        }
    }

    /// Applies one change from the selected bee's settings to `bee_edit`
    /// (the window's `bee-changed` callback). `field` names the setting;
    /// `value` is text, "1"/"0" for a switch, or an index for a list.
    ///
    /// Nothing is written here: when the value really changed, `dirty_since`
    /// starts the countdown and `autosave_bee_edit` saves once the settings
    /// stop changing for `SAVE_DELAY`. An index out of range or an unknown
    /// field leaves the settings as they were.
    fn bee_changed(&mut self, field: &str, value: &str) {
        self.ensure_editors();
        let Some(edit) = &mut self.bee_edit else {
            return;
        };
        let b = &mut edit.bee;
        let before = b.clone();
        let number = value.parse::<i64>().unwrap_or(-1);
        let index = usize::try_from(number).ok();
        match field {
            "roblox" => b.roblox.username = value.to_owned(),
            "start-macro" => b.start_macro = value == "1",
            "start-gathering" => b.start_gathering = value == "1",
            "resolution" => {
                if let Some(&(w, h)) = index.and_then(|i| RESOLUTIONS.get(i)) {
                    (b.width, b.height) = (w, h);
                }
            }
            // 0 means no memory limit, so a value that is not a number
            // (parsed as -1) turns the limit off.
            "memory" => b.memory_limit_mb = u32::try_from(number).unwrap_or(0),
            "low-ram" => b.low_ram = value == "1",
            "fps" => {
                if let Some(&cap) = index.and_then(|i| config::FPS_CAPS.get(i)) {
                    b.fps_cap = cap;
                }
            }
            _ => {}
        }
        if *b != before {
            edit.dirty_since = Some(Instant::now());
        }
    }

    /// Handles the main button of the dialog `name` (the window's
    /// `dialog-ok` callback), reading the dialog's fields from the window.
    ///
    /// The dialog is taken out of `dialog` first. When its work fails (a
    /// refused new bee, copy or rename), the form goes back into `dialog`
    /// with its error, so the dialog stays open with what was typed. When
    /// `name` does not match the open dialog, the dialog is put back
    /// untouched and `name` may instead be the password or RDPWrapKit
    /// dialog, which live outside `dialog`.
    fn dialog_ok(&mut self, name: &str, ui: &AppWindow) {
        let g = ui.global::<App>();
        match (name, self.dialog.take()) {
            ("new", Some(Dialog::NewBee(mut form))) => {
                form.existing = g.get_nb_existing();
                form.user = g.get_nb_user().into();
                form.password = Zeroizing::new(g.get_nb_password().into());
                form.roblox = g.get_nb_roblox().into();
                let index = |i: i32| usize::try_from(i).unwrap_or(0);
                (form.width, form.height) =
                    RESOLUTIONS[index(g.get_nb_res()).min(RESOLUTIONS.len() - 1)];
                form.memory_limit_mb = u32::try_from(g.get_nb_memory()).unwrap_or(0);
                if self.create_bee(&mut form) {
                    g.set_nb_password(SharedString::new());
                } else {
                    self.dialog = Some(Dialog::NewBee(form));
                }
            }
            ("delete", Some(Dialog::Delete { user, .. })) => {
                self.delete_bee(user, g.get_del_account());
            }
            ("warn", Some(Dialog::SessionWarning { action, .. })) => {
                if g.get_warn_dont_ask() {
                    self.config.general.skip_session_warning = true;
                    self.save_config();
                }
                self.perform(action);
            }
            ("copy", Some(Dialog::Copy(mut form))) => {
                form.parts = Parts {
                    presets: g.get_rc_p_presets(),
                    app: g.get_rc_p_app(),
                    hotbar: g.get_rc_p_hotbar(),
                    accounts: g.get_rc_p_accounts(),
                    profiles: g.get_rc_p_profiles(),
                };
                form.export_name = g.get_rc_export_name().into();
                if !self.copy_revolution(&mut form) {
                    self.dialog = Some(Dialog::Copy(form));
                }
            }
            ("rename", Some(Dialog::Rename { user, .. })) => {
                let new: String = g.get_rn_name().into();
                if let Err(error) = self.rename_bee(&user, &new) {
                    self.dialog = Some(Dialog::Rename {
                        user,
                        error: Some(error),
                    });
                }
            }
            ("update", Some(Dialog::Update)) => self.install_update(),
            ("quit", Some(Dialog::Quit { .. })) => {
                // The dialog only offers the choice when quitting can stop
                // the sessions (`stops_on_quit`).
                if self.config.general.quit_on_close {
                    self.config.general.stop_bees_on_close = g.get_quit_stop();
                }
                self.config.general.skip_close_confirm = g.get_quit_dont_ask();
                self.save_config();
                self.quitting = true;
                self.stop_bees_if_asked();
                self.close_now = true;
            }
            (_, dialog) => {
                self.dialog = dialog;
                match name {
                    "password" => self.save_password(ui),
                    "install" if matches!(self.install, Install::Confirming) => {
                        self.start_install();
                    }
                    _ => {}
                }
            }
        }
    }

    /// Saves the password typed in the password dialog to the Credential
    /// Manager for the bee's address, then reports the result in the corner
    /// and reads the saved-password states again.
    ///
    /// An empty password keeps the dialog open. The window's field is
    /// emptied as soon as the text is read, and the copy held here is wiped
    /// when the dialog is dropped, whether the save worked or not.
    fn save_password(&mut self, ui: &AppWindow) {
        let g = ui.global::<App>();
        let Some(mut dialog) = self.password_dialog.take() else {
            return;
        };
        // The window's own copy of the text can't be wiped, only emptied;
        // ours is wiped on drop (`Zeroizing`).
        dialog.password = Zeroizing::new(g.get_pw_text().into());
        g.set_pw_text(SharedString::new());
        if dialog.password.is_empty() {
            self.password_dialog = Some(dialog);
            return;
        }
        let result = credentials::save(dialog.host, &dialog.user, &dialog.password);
        let user = dialog.user.clone();
        // Dropping the dialog wipes the password (thanks to `Zeroizing`).
        drop(dialog);
        match result {
            Ok(()) => self.set_status(format!("Password for {user} saved."), false),
            Err(e) => self.set_status(format!("Cannot save it: {}", e.message()), true),
        }
        self.refresh_credentials();
    }

    /// Closes the dialog `name` without doing its work (Cancel or Escape),
    /// and empties the password fields so no typed password stays in the
    /// window. Cancelling the RDPWrapKit dialog stops nothing once the
    /// installation is running: only the confirmation can be cancelled.
    fn dialog_cancel(&mut self, name: &str, ui: &AppWindow) {
        let g = ui.global::<App>();
        match name {
            "password" => {
                self.password_dialog = None;
                g.set_pw_text(SharedString::new());
            }
            "install" => {
                if matches!(self.install, Install::Confirming) {
                    self.install = Install::Idle;
                }
            }
            _ => {
                self.dialog = None;
                g.set_nb_password(SharedString::new());
            }
        }
    }

    // =====================================================================
    // The window: what it shows
    // =====================================================================

    /// Builds the row the Hive list and the selected bee's pages show for
    /// `bee`: its state, a detail line and its memory use. The detail is
    /// the Roblox account and macro while the bee is off, and what the
    /// agent reports while it is on; the memory stays empty without a
    /// fresh agent status.
    fn bee_row(&self, bee: &Bee) -> BeeRow {
        let state = self.state(bee);
        let agent = self.agent_status(&bee.windows_user);
        // Off: which account and macro. On: what it is doing right now.
        let (detail, detail_tone) = if state.is_on() {
            self.activity(bee)
        } else if bee.roblox.username.is_empty() {
            ("Revolution Macro".to_owned(), Tone::Secondary)
        } else {
            (
                format!("{} · Revolution Macro", bee.roblox.username),
                Tone::Secondary,
            )
        };
        let (memory, memory_tone) = match agent {
            Some(status) if status.memory_limit_mb > 0 => {
                let fraction = status.memory_used_mb as f32 / status.memory_limit_mb as f32;
                // Orange from 80 % of the limit, red from 95 %: Windows
                // refuses the bee any memory above its limit.
                let tone = if fraction < 0.8 {
                    Tone::Normal
                } else if fraction < 0.95 {
                    Tone::Warning
                } else {
                    Tone::Error
                };
                (
                    format!(
                        "{} / {}",
                        gigabytes(status.memory_used_mb),
                        gigabytes(u64::from(status.memory_limit_mb))
                    ),
                    tone,
                )
            }
            Some(status) => (gigabytes(status.memory_used_mb), Tone::Normal),
            None => (String::new(), Tone::Secondary),
        };
        BeeRow {
            user: bee.windows_user.as_str().into(),
            on: state.is_on(),
            running: state == BeeState::Running,
            stopped: state == BeeState::MacroStopped,
            state: state.label().into(),
            state_tone: state.tone(),
            detail: detail.into(),
            detail_tone,
            memory: memory.into(),
            memory_tone,
            agent: agent.is_some(),
            managed: bee.managed,
        }
    }

    /// Pushes the whole state into the window's `App` global and lists,
    /// after every tick and every click. Setting a value that did not change
    /// costs almost nothing (Slint ignores it), and `update_model` touches
    /// only the rows that changed, so pushing everything each time is cheap.
    ///
    /// A dialog's fields are not overwritten every time, because the window
    /// owns them while you type: they are filled only once, when
    /// `form_changed` says the dialog just opened. Everything else is shown
    /// as `QueenbeeApp` holds it.
    fn sync(&mut self, ui: &AppWindow, models: &Models) {
        self.ensure_editors();
        let g = ui.global::<App>();
        let s = |text: &str| SharedString::from(text);

        // ----- Frame -----
        let bees = self.config.bees.clone();
        let states: Vec<BeeState> = bees.iter().map(|bee| self.state(bee)).collect();
        let running = states.iter().filter(|s| **s == BeeState::Running).count();
        let macros_mb: u64 = bees
            .iter()
            .filter_map(|bee| self.agent_status(&bee.windows_user))
            .map(|status| status.memory_used_mb)
            .sum();
        let rdp_mb: u64 = bees
            .iter()
            .filter(|bee| self.agent_status(&bee.windows_user).is_some())
            .filter_map(|bee| self.rdp_memory.get(&key(&bee.windows_user)))
            .sum();
        let used_mb = macros_mb + rdp_mb;
        g.set_page(self.page.index() as i32);
        update_model(
            &models.bees,
            bees.iter().map(|bee| self.bee_row(bee)).collect(),
        );
        update_model(
            &models.names,
            bees.iter().map(|bee| s(&bee.windows_user)).collect(),
        );
        let selected = self.selected_bee().cloned();
        let selected_index = self
            .selected
            .as_ref()
            .and_then(|user| bees.iter().position(|bee| &key(&bee.windows_user) == user));
        g.set_selected_index(selected_index.map_or(-1, |i| i as i32));
        g.set_selected_user(
            selected
                .as_ref()
                .map_or_else(SharedString::new, |bee| s(&bee.windows_user)),
        );
        g.set_running_text(
            match bees.len() {
                0 => "No sessions yet".to_owned(),
                count if used_mb > 0 => {
                    format!("{running} of {count} running · {}", gigabytes(used_mb))
                }
                count => format!("{running} of {count} running"),
            }
            .into(),
        );
        g.set_can_start(states.iter().any(|s| *s != BeeState::Running));
        g.set_can_pause(running > 0);
        g.set_can_stop(states.iter().any(|s| s.is_on()));

        // Info bars.
        g.set_task_text(self.task.as_ref().map_or_else(SharedString::new, |task| {
            format!("{}… Accept the Windows prompt if one appears.", task.label).into()
        }));
        let installing = match &self.install {
            Install::Running { step, .. } => step.clone(),
            _ => String::new(),
        };
        g.set_install_step(installing.into());
        let (message, button) = if self.rdpwrapkit.is_ready() {
            ("", "")
        } else if !self.rdpwrapkit.is_installed() {
            ("RDPWrapKit is needed to open several sessions.", "Install")
        } else {
            ("The Remote Desktop service is stopped.", "Repair")
        };
        g.set_rdp_message(message.into());
        g.set_rdp_button(button.into());
        let general = self.config.general.clone();
        g.set_macro_missing(general.revolution_exe.is_none());
        g.set_config_error(self.config_error.clone().unwrap_or_default().into());

        // Toast: slides in, stays a few seconds, fades out. Errors stay
        // 8 seconds instead of 3.5, long enough to read a longer reason.
        if let Some(status) = &self.status {
            let stay = if status.is_error { 8.0 } else { 3.5 };
            g.set_toast_text(s(&status.text));
            g.set_toast_error(status.is_error);
            g.set_toast_shown(status.at.elapsed().as_secs_f32() < stay);
        }

        // Memory limits. The slider goes up to this PC's memory, rounded
        // down to whole GB and kept between 2 and 32 GB.
        let max_mb = (self.total_ram_mb / 1024).clamp(2, 32) as i32 * 1024;
        g.set_mem_min(config::MIN_MEMORY_LIMIT_MB as i32);
        g.set_mem_max(max_mb);
        g.set_mem_default(config::DEFAULT_MEMORY_LIMIT_MB as i32);

        // ----- Hive: memory of all the bees, against this PC's -----
        let allowed_mb: u64 = bees.iter().map(|bee| u64::from(bee.memory_limit_mb)).sum();
        // At least 1 MB so the fractions below never divide by zero.
        let total = self.total_ram_mb.max(1) as f32;
        g.set_stat_running(format!("{running} of {}", bees.len()).into());
        g.set_stat_used(gigabytes(used_mb).into());
        g.set_stat_macros(format!("Macros {}", gigabytes(macros_mb)).into());
        g.set_stat_rdp(if rdp_mb > 0 {
            format!("RDP {}", gigabytes(rdp_mb)).into()
        } else {
            SharedString::new()
        });
        g.set_stat_total(format!("of {}", gigabytes(self.total_ram_mb)).into());
        g.set_stat_allowed(if allowed_mb == 0 {
            "No limits".into()
        } else {
            gigabytes(allowed_mb).into()
        });
        g.set_mem_used(used_mb as f32 / total);
        g.set_mem_rdp(rdp_mb as f32 / total);
        g.set_mem_allowed(allowed_mb as f32 / total);
        // The limits together allow more than 90 % of this PC's memory;
        // the Hive then says "More than this PC can spare".
        g.set_mem_warning(allowed_mb as f32 > total * 0.9);
        g.set_some_off(states.iter().any(|s| !s.is_on()));

        // ----- Selected bee -----
        if let Some(bee) = &selected {
            g.set_sel(self.bee_row(bee));
            g.set_b_host(bee.host.to_string().into());
            g.set_b_managed(bee.managed);
            g.set_b_has_password(self.has_password(bee));
        } else {
            g.set_sel(BeeRow::default());
        }
        if let Some(edit) = &self.bee_edit {
            let b = &edit.bee;
            g.set_b_roblox(s(&b.roblox.username));
            g.set_b_start_macro(b.start_macro);
            g.set_b_start_gathering(b.start_gathering);
            let res = RESOLUTIONS
                .iter()
                .position(|&(w, h)| w == b.width && h == b.height);
            g.set_b_res(res.map_or(-1, |i| i as i32));
            g.set_b_memory(b.memory_limit_mb as i32);
            g.set_b_low_ram(b.low_ram);
            let fps = config::FPS_CAPS.iter().position(|&cap| cap == b.fps_cap);
            g.set_b_fps(fps.map_or(-1, |i| i as i32));
        }

        // ----- Live view of the selected bee -----
        self.sync_live(ui, selected.as_ref());
        self.sync_macro_view(ui, selected.as_ref());

        // ----- Revolution settings of the selected bee -----
        self.refresh_revolution_view();
        let view = self.revolution_view.as_ref();
        let summary = view.and_then(|view| view.summary.as_ref());
        g.set_r_pending(view.is_some_and(|view| view.pending));
        g.set_r_has_settings(summary.is_some());
        update_model(
            &models.presets,
            summary.map(preset_rows).unwrap_or_default(),
        );
        g.set_r_line(s(&match summary {
            Some(summary) if !summary.presets.is_empty() => {
                let names: Vec<&str> = summary.presets.iter().map(|p| p.name.as_str()).collect();
                format!("{} preset(s): {}", names.len(), names.join(", "))
            }
            Some(_) => "No presets yet".to_owned(),
            None => "No settings yet: Revolution creates them at its first start".to_owned(),
        }));
        g.set_r_profiles(s(&summary
            .map(|s| s.profiles.join(", "))
            .unwrap_or_default()));

        // ----- System -----
        g.set_theme_choice(match general.theme {
            ThemeChoice::System => 0,
            ThemeChoice::Light => 1,
            ThemeChoice::Dark => 2,
        });
        g.set_startup_on(self.startup_on);
        g.set_startup_minimized(!general.show_window_at_startup);
        g.set_start_all_on_open(general.start_all_on_open);
        g.set_close_window_stops(!general.keep_session_on_window_close);
        g.set_keep_awake(!general.allow_sleep);
        g.set_close_to_tray(!general.quit_on_close);
        g.set_app_version(update::VERSION.into());
        g.set_update_available(matches!(self.update, UpdateState::Available(_)));
        g.set_update_text(
            match &self.update {
                UpdateState::Checking => "Looking for a newer version…".to_owned(),
                UpdateState::UpToDate => "Up to date".to_owned(),
                UpdateState::Available(release) => {
                    format!("Queenbee {} is available", release.version)
                }
                UpdateState::Failed(reason) => format!("Couldn't look for updates: {reason}"),
            }
            .into(),
        );
        g.set_ask_close(!general.skip_close_confirm);
        g.set_stop_on_close(general.stop_bees_on_close);
        g.set_windows_in_taskbar(general.session_windows_in_taskbar);
        // Only the last part fits; the whole path is in the tooltip.
        let path_texts = |path: &Option<PathBuf>| match path {
            Some(path) => (
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string()),
                path.display().to_string(),
            ),
            None => (String::new(), String::new()),
        };
        let (short, full) = path_texts(&general.revolution_exe);
        g.set_rev_path(short.into());
        g.set_rev_path_full(full.into());
        g.set_rdp_ready(self.rdpwrapkit.is_ready());
        g.set_rdp_installed(self.rdpwrapkit.is_installed());
        g.set_rdp_details(self.rdpwrapkit.details().into());
        g.set_rdp_port(self.rdpwrapkit.rdp_port.to_string().into());
        g.set_rdp_files_allowed(self.rdp_files_allowed);
        g.set_has_app_dir(config::app_dir().is_ok());

        // ----- Alerts -----
        let alert_settings = &general.alerts;
        update_model(
            &models.alerts,
            Kind::ALL
                .iter()
                .map(|kind| AlertRow {
                    label: kind.title().into(),
                    note: kind.description().into(),
                    on: kind.enabled(alert_settings),
                    fixable: kind.fix().is_some(),
                    fix: kind.fixes(alert_settings),
                    fix_text: kind.fix().map_or("", Fix::explain).into(),
                })
                .collect(),
        );
        g.set_alert_windows(alert_settings.windows);
        g.set_alert_discord(alert_settings.discord);

        // ----- Discord -----
        let webhook = &alert_settings.discord_webhook;
        let ready = alerts::is_discord_webhook(webhook);
        g.set_discord_ready(ready);
        // The fields own what is being typed: only a different saved value
        // (settings reloaded) replaces it.
        if g.get_discord_webhook().trim() != webhook.as_str() {
            g.set_discord_webhook(webhook.as_str().into());
        }
        g.set_discord_webhook_note(
            if webhook.is_empty() {
                "The channel that gets the messages"
            } else if ready {
                "Messages are posted in that channel"
            } else {
                "That link isn't a Discord webhook"
            }
            .into(),
        );
        let mention = &alert_settings.discord_mention;
        if g.get_discord_mention().trim() != mention.as_str() {
            g.set_discord_mention(mention.as_str().into());
        }
        g.set_discord_mention_note(match alerts::mention_id(mention) {
            Some(id) => format!("Every message pings <@{id}>").into(),
            None if mention.is_empty() => "Optional: empty pings nobody".into(),
            None => "That isn't a user ID: it has 17 to 20 digits".into(),
        });

        // ----- Reminders -----
        let now = Moment::now();
        update_model(
            &models.reminders,
            general
                .reminders
                .iter()
                .enumerate()
                .map(|(i, reminder)| {
                    let since = Moment::from_minutes(reminder.since).minute();
                    let every = if reminder.in_hours {
                        reminder.every / 60
                    } else {
                        reminder.every
                    };
                    ReminderRow {
                        name: reminder.name.as_str().into(),
                        every: every.to_string().into(),
                        in_hours: reminder.in_hours,
                        hour: i32::from(since / 60),
                        minute: i32::from(since % 60),
                        on: reminder.on,
                        summary: reminders::summary(reminder, now).into(),
                        to: ReminderTarget::ALL
                            .iter()
                            .position(|to| *to == reminder.to)
                            .unwrap_or_default() as i32,
                        editing: self.editing_reminder == Some(i),
                    }
                })
                .collect(),
        );

        // ----- Schedule -----
        let plan = &general.schedule;
        g.set_sched_start_on(plan.start_on);
        g.set_sched_stop_on(plan.stop_on);
        g.set_sched_shutdown(plan.shutdown);
        g.set_sched_start_hour(i32::from(plan.start / 60));
        g.set_sched_start_minute(i32::from(plan.start % 60 / 5));
        g.set_sched_stop_hour(i32::from(plan.stop / 60));
        g.set_sched_stop_minute(i32::from(plan.stop % 60 / 5));
        update_model(&models.days, plan.days.to_vec());
        update_model(
            &models.schedule_bees,
            bees.iter()
                .map(|bee| CopyTarget {
                    label: bee.windows_user.as_str().into(),
                    note: SharedString::new(),
                    on: bee.follow_schedule,
                })
                .collect(),
        );
        g.set_sched_summary(schedule::summary(plan, Moment::now()).into());

        // ----- Dialogs -----
        g.set_dialog(s(match &self.dialog {
            None => "",
            Some(Dialog::NewBee(_)) => "new",
            Some(Dialog::Delete { .. }) => "delete",
            Some(Dialog::SessionWarning { .. }) => "warn",
            Some(Dialog::Quit { .. }) => "quit",
            Some(Dialog::Update) => "update",
            Some(Dialog::Copy(_)) => "copy",
            Some(Dialog::Rename { .. }) => "rename",
        }));
        g.set_password_open(self.password_dialog.is_some());
        g.set_install_open(matches!(self.install, Install::Confirming));
        if std::mem::take(&mut self.form_changed) {
            // The window owns the fields while the dialog is open, so they
            // are filled once when it opens; refilling them at every tick
            // would undo what you type. Password fields always start empty.
            match &self.dialog {
                Some(Dialog::NewBee(form)) => {
                    g.set_nb_existing(form.existing);
                    g.set_nb_user(s(&form.user));
                    g.set_nb_password(SharedString::new());
                    g.set_nb_roblox(s(&form.roblox));
                    g.set_nb_res(
                        RESOLUTIONS
                            .iter()
                            .position(|&(w, h)| w == form.width && h == form.height)
                            .unwrap_or(0) as i32,
                    );
                    g.set_nb_memory(form.memory_limit_mb as i32);
                }
                Some(Dialog::Delete { delete_account, .. }) => g.set_del_account(*delete_account),
                Some(Dialog::SessionWarning { dont_ask, .. }) => g.set_warn_dont_ask(*dont_ask),
                Some(Dialog::Quit { stop, dont_ask }) => {
                    g.set_quit_stop(*stop);
                    g.set_quit_dont_ask(*dont_ask);
                }
                Some(Dialog::Rename { user, .. }) => g.set_rn_name(s(user)),
                Some(Dialog::Copy(form)) => {
                    g.set_rc_source(form.source as i32);
                    g.set_rc_export_name(s(&form.export_name));
                    g.set_rc_p_presets(form.parts.presets);
                    g.set_rc_p_app(form.parts.app);
                    g.set_rc_p_hotbar(form.parts.hotbar);
                    g.set_rc_p_accounts(form.parts.accounts);
                    g.set_rc_p_profiles(form.parts.profiles);
                }
                None | Some(Dialog::Update) => {}
            }
            if self.password_dialog.is_some() {
                g.set_pw_text(SharedString::new());
            }
        }
        match &self.dialog {
            Some(Dialog::NewBee(form)) => g.set_nb_error(s(form.error.as_deref().unwrap_or(""))),
            Some(Dialog::Delete { user, .. }) => {
                g.set_del_user(s(user));
                g.set_del_managed(self.bee(user).is_some_and(|bee| bee.managed));
            }
            Some(Dialog::SessionWarning { apps, .. }) => g.set_warn_text(
                format!(
                    "{} {} open. When a session opens or closes, Windows adds or \
                     removes a virtual screen: for about a second the PC freezes, Roblox \
                     may close and voice chat may cut.",
                    apps.join(" and "),
                    if apps.len() > 1 { "are" } else { "is" }
                )
                .into(),
            ),
            Some(Dialog::Rename { user, error }) => {
                g.set_rn_user(s(user));
                g.set_rn_managed(self.bee(user).is_some_and(|bee| bee.managed));
                g.set_rn_error(s(error.as_deref().unwrap_or("")));
            }
            Some(Dialog::Copy(form)) => {
                update_model(
                    &models.sources,
                    form.sources
                        .iter()
                        .map(|spot| s(&Self::spot_label(spot)))
                        .collect(),
                );
                g.set_rc_source(form.source as i32);
                let (presets, extra, error) = match &form.summary {
                    Ok(summary) => {
                        let mut extra = Vec::new();
                        if !summary.profiles.is_empty() {
                            extra.push(format!(
                                "Movement profiles: {}",
                                summary.profiles.join(", ")
                            ));
                        }
                        if summary.accounts + summary.servers > 0 {
                            extra.push(format!(
                                "{} account(s), {} private server(s)",
                                summary.accounts, summary.servers
                            ));
                        }
                        (preset_rows(summary), extra.join("\n"), String::new())
                    }
                    Err(error) => (Vec::new(), String::new(), error.clone()),
                };
                update_model(&models.copy_presets, presets);
                g.set_rc_extra(extra.into());
                g.set_rc_error(error.into());
                update_model(
                    &models.targets,
                    form.targets
                        .iter()
                        .map(|choice| CopyTarget {
                            label: s(&Self::spot_label(&choice.spot)),
                            note: s(&choice.note),
                            on: choice.on,
                        })
                        .collect(),
                );
                g.set_rc_export_on(
                    form.targets
                        .iter()
                        .any(|c| c.on && c.spot == Spot::NewExport),
                );
                g.set_rc_can_copy(form.summary.is_ok() && form.targets.iter().any(|c| c.on));
                g.set_rc_message(s(form.error.as_deref().unwrap_or("")));
            }
            Some(Dialog::Quit { .. }) => g.set_quit_text(
                format!(
                    "{} session(s) are on. They keep running without Queenbee, but you can't \
                     control them until you open it again.",
                    states.iter().filter(|s| s.is_on()).count()
                )
                .into(),
            ),
            None | Some(Dialog::Update) => {}
        }
        if let Some(dialog) = &self.password_dialog {
            g.set_pw_user(s(&dialog.user));
            g.set_pw_target(credentials::target_name(dialog.host).into());
        }

        // ----- Theme, and the title bar in the same colors -----
        let dark = match general.theme {
            ThemeChoice::System => self.system_dark,
            ThemeChoice::Light => false,
            ThemeChoice::Dark => true,
        };
        if self.dark != Some(dark) {
            ui.invoke_set_dark(dark);
            self.dark = Some(dark);
            color_title_bar(dark);
        } else if self.ticks < 8 {
            // During the first 2 seconds the window may not be shown yet,
            // and a window that does not exist yet can't be colored, so the
            // title bar is painted again at each of the first 8 ticks.
            color_title_bar(dark);
        }
    }
}

// ----- Small helpers -----

/// Models holds the lists the window shows. The window keeps a handle to
/// each one, so `sync` updates their rows in place and the window redraws
/// only the rows that changed, keeping scroll positions and focus.
struct Models {
    bees: Rc<VecModel<BeeRow>>,        // every bee, Hive list
    names: Rc<VecModel<SharedString>>, // bee names, Macro page picker
    presets: Rc<VecModel<PresetRow>>,  // selected Revolution bee's presets
    // The copy window's lists: where to copy from (`sources`), the presets
    // the chosen source holds (`copy_presets`) and where to copy to
    // (`targets`), all rebuilt from the open `CopyForm`.
    sources: Rc<VecModel<SharedString>>,   // places to copy from
    copy_presets: Rc<VecModel<PresetRow>>, // presets of the source
    targets: Rc<VecModel<CopyTarget>>,     // places to copy to, ticked or not
    // Automation > Alerts and Automation > Schedule: every kind of alert with its
    // switch (`alerts`), the days the schedule runs (`days`), and every
    // session ticked if it follows the schedule (`schedule_bees`).
    alerts: Rc<VecModel<AlertRow>>, // kinds of alerts, on or off, fixed or not
    days: Rc<VecModel<bool>>,       // days of the schedule, Monday first
    schedule_bees: Rc<VecModel<CopyTarget>>, // sessions, ticked if they follow it
    reminders: Rc<VecModel<ReminderRow>>,    // Automation > Reminders, in their order
}

impl Models {
    /// Creates the empty lists and hands each one to the window, plus the
    /// fixed list of session resolutions. `sync` fills the lists.
    fn new(ui: &AppWindow) -> Self {
        let models = Self {
            bees: Rc::new(VecModel::default()),
            names: Rc::new(VecModel::default()),
            presets: Rc::new(VecModel::default()),
            sources: Rc::new(VecModel::default()),
            copy_presets: Rc::new(VecModel::default()),
            targets: Rc::new(VecModel::default()),
            alerts: Rc::new(VecModel::default()),
            days: Rc::new(VecModel::default()),
            schedule_bees: Rc::new(VecModel::default()),
            reminders: Rc::new(VecModel::default()),
        };
        let g = ui.global::<App>();
        g.set_bees(ModelRc::from(models.bees.clone()));
        g.set_bee_names(ModelRc::from(models.names.clone()));
        g.set_r_presets(ModelRc::from(models.presets.clone()));
        g.set_rc_sources(ModelRc::from(models.sources.clone()));
        g.set_rc_presets(ModelRc::from(models.copy_presets.clone()));
        g.set_rc_targets(ModelRc::from(models.targets.clone()));
        g.set_alert_rows(ModelRc::from(models.alerts.clone()));
        g.set_sched_days(ModelRc::from(models.days.clone()));
        g.set_sched_bees(ModelRc::from(models.schedule_bees.clone()));
        g.set_reminder_rows(ModelRc::from(models.reminders.clone()));
        let presets: Vec<SharedString> = reminders::PRESETS
            .iter()
            .map(|preset| preset.label.into())
            .collect();
        g.set_reminder_presets(ModelRc::new(VecModel::from(presets)));
        let resolutions: Vec<SharedString> = RESOLUTIONS
            .iter()
            .map(|(w, h)| format!("{w} x {h}").into())
            .collect();
        g.set_resolutions(ModelRc::new(VecModel::from(resolutions)));
        models
    }
}

/// Replaces the rows of `model` that differ from `rows`. When the number of
/// rows changed, the whole list is replaced instead, which also rebuilds
/// every row's widgets in the window.
fn update_model<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    if model.row_count() != rows.len() {
        model.set_vec(rows);
        return;
    }
    for (index, row) in rows.into_iter().enumerate() {
        if model.row_data(index).as_ref() != Some(&row) {
            model.set_row_data(index, row);
        }
    }
}

/// Turns the presets of a Revolution summary into the window's rows,
/// marking the default preset and naming presets without AI settings.
fn preset_rows(summary: &Summary) -> Vec<PresetRow> {
    summary
        .presets
        .iter()
        .map(|preset| PresetRow {
            name: preset.name.as_str().into(),
            details: if preset.details.is_empty() {
                "No AI settings".into()
            } else {
                preset.details.as_str().into()
            },
            is_default: preset.name == summary.default_preset,
        })
        .collect()
}

fn gigabytes(mb: u64) -> String {
    let gb = mb as f64 / 1024.0;
    if (gb - gb.round()).abs() < 0.05 {
        format!("{} GB", gb.round())
    } else {
        format!("{gb:.1} GB")
    }
}

/// Returns the physical memory of this PC, in MB. When Windows can't tell,
/// it assumes 16 GB, so the memory slider and warnings still work.
fn total_ram_mb() -> u64 {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `dwLength` is set as the function requires.
    match unsafe { GlobalMemoryStatusEx(&mut status) } {
        Ok(()) => status.ullTotalPhys / (1024 * 1024),
        Err(_) => 16 * 1024,
    }
}

/// Tells Windows not to sleep (`on`), or that it may again. The request
/// belongs to the window's thread, the one `tick` runs on, and lasts until
/// changed or until Queenbee closes. Only sleep is held off: the screen may
/// still turn off and lock, which the sessions don't mind.
fn keep_awake(on: bool) {
    use windows::Win32::System::Power::{
        ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
    };
    let flags = if on {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    // SAFETY: plain call; a failure (0) only leaves Windows' sleep as it was.
    unsafe { SetThreadExecutionState(flags) };
}

/// Asks Windows to shut the PC down in `SHUTDOWN_DELAY_SECS`, with
/// `shutdown.exe`: the signed-in user may shut down without admin rights,
/// and Windows shows its own warning, which `shutdown /a` cancels. It is
/// only called once every session is signed out, so no other account is
/// still signed in (Windows would then ask for admin rights).
fn shut_down_pc() -> anyhow::Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let output = Command::new("shutdown")
        .args(["/s", "/t", &SHUTDOWN_DELAY_SECS.to_string(), "/c"])
        .arg("Queenbee: the schedule stopped the sessions. Run shutdown /a to cancel.")
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    if !output.status.success() {
        anyhow::bail!(
            "shutdown.exe failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

/// Reports whether Windows apps use the dark theme (Settings >
/// Personalization > Colors). A missing value counts as light, Windows'
/// default.
fn system_dark() -> bool {
    registry::read_dword(
        HKEY_CURRENT_USER,
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "AppsUseLightTheme",
    ) == Some(0)
}

/// Paints the title bar of every Queenbee window in the window's colors
/// so it blends with the rest. Windows 10 ignores the request and keeps
/// its own title bar; failures are ignored the same way.
fn color_title_bar(dark: bool) {
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM};
    use windows::Win32::Graphics::Dwm::{
        DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DwmSetWindowAttribute,
    };
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId};
    use windows::core::BOOL;

    /// Colors one top-level window if it belongs to this process;
    /// `EnumWindows` calls it for every window and goes on while it
    /// returns true.
    unsafe extern "system" fn each(window: HWND, colors: LPARAM) -> BOOL {
        // SAFETY: `colors` points to the array below, alive during EnumWindows.
        unsafe {
            let [caption, text] = *(colors.0 as *const [COLORREF; 2]);
            let mut pid = 0;
            GetWindowThreadProcessId(window, Some(&mut pid));
            if pid == GetCurrentProcessId() {
                let size = size_of::<COLORREF>() as u32;
                let _ = DwmSetWindowAttribute(
                    window,
                    DWMWA_CAPTION_COLOR,
                    (&caption as *const COLORREF).cast(),
                    size,
                );
                let _ = DwmSetWindowAttribute(
                    window,
                    DWMWA_TEXT_COLOR,
                    (&text as *const COLORREF).cast(),
                    size,
                );
            }
        }
        BOOL(1)
    }

    // `Theme.window` and `Theme.text` of `ui/controls.slint` (0x00BBGGRR).
    let colors = if dark {
        [COLORREF(0x0020_2020), COLORREF(0x00FF_FFFF)]
    } else {
        [COLORREF(0x00F3_F3F3), COLORREF(0x001B_1B1B)]
    };
    // SAFETY: the callback only reads `colors` during the call.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&colors as *const _ as isize));
    }
}

// =====================================================================
// Running the window
// =====================================================================

/// Brings the window up to date with `sync`, then closes the window and
/// ends the event loop when an action set `close_now`. Every click
/// callback and timer tick ends here.
fn refresh(app: &RefCell<QueenbeeApp>, models: &Models, ui: &AppWindow) {
    // Busy: a file picker opened from a click runs its own message loop,
    // and the timer can fire inside it. The next tick catches up.
    let Ok(mut app) = app.try_borrow_mut() else {
        return;
    };
    app.sync(ui, models);
    if std::mem::take(&mut app.close_now) {
        let _ = ui.hide();
        let _ = slint::quit_event_loop();
    }
}

/// Returns the text on this PC's clipboard, or `None` when it holds no text
/// or another program has it open.
fn clipboard_text() -> Option<String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    // SAFETY: the clipboard's memory is only read while it is locked and
    // the clipboard open, within the size Windows reports.
    unsafe {
        OpenClipboard(None).ok()?;
        let text = GetClipboardData(CF_UNICODETEXT).ok().and_then(|data| {
            let memory = HGLOBAL(data.0);
            let start = GlobalLock(memory) as *const u16;
            if start.is_null() {
                return None;
            }
            let units = std::slice::from_raw_parts(start, GlobalSize(memory) / 2);
            let end = units
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(units.len());
            let text = String::from_utf16_lossy(&units[..end]);
            let _ = GlobalUnlock(memory);
            Some(text)
        });
        let _ = CloseClipboard();
        text
    }
}

/// Opens the window and runs until it closes; `main` calls it when no
/// command-line mode is given. It connects the window's callbacks to
/// `QueenbeeApp`, starts the `TICK` timer and returns Slint's error if the
/// window can't be created.
///
/// The state lives in one `RefCell` shared by every callback. A callback
/// that finds it already borrowed skips its work: that happens when a file
/// picker opened by a click runs its own message loop and a tick fires
/// inside it. The skipped tick costs nothing because the next one catches
/// up, but a click skipped that way is lost.
///
/// `startup_launch`: Windows opened Queenbee at sign-in. `updated`: the setup
/// opened it again after an update.
pub fn run(startup_launch: bool, updated: bool) -> Result<(), slint::PlatformError> {
    // Debug builds: `QUEENBEE_SNAPSHOT=C:\…\page.png` draws the window
    // off-screen (software renderer, no real window) into that file and
    // exits, for previews.
    #[cfg(debug_assertions)]
    let snapshot = std::env::var_os("QUEENBEE_SNAPSHOT").map(|path| (path, preview::install()));

    let ui = AppWindow::new()?;
    let app = Rc::new(RefCell::new(QueenbeeApp::new()));
    {
        let mut app = app.borrow_mut();
        app.startup_launch = startup_launch;
        if updated {
            // The sessions went on, and the ones you turned off stay off.
            app.open_start_pending = false;
            app.set_status(format!("Updated to Queenbee {}.", update::VERSION), false);
        }
        // The icon's window now, so a second Queenbee finds this one. A
        // debug preview (see `main`) puts no icon next to the clock.
        let preview = cfg!(debug_assertions)
            && ["QUEENBEE_SNAPSHOT", "QUEENBEE_DEMO"]
                .iter()
                .any(|name| std::env::var_os(name).is_some());
        if !preview {
            app.notifier.open();
            let shown = !app.config.general.quit_on_close;
            app.notifier.set_shown(shown);
        }
    }
    let models = Rc::new(Models::new(&ui));
    let g = ui.global::<App>();

    // Debug builds: `QUEENBEE_PAGE=settings:1` opens that tab on its second
    // section (`sessions:2`: the first bee's settings, third section), `new` on the New
    // bee dialog, `warn` on the freeze warning, `copy` on the copy window
    // (for previews).
    #[cfg(debug_assertions)]
    if let Ok(value) = std::env::var("QUEENBEE_PAGE") {
        let (name, section) = value.split_once(':').unwrap_or((&value, "0"));
        let section: i32 = section.parse().unwrap_or(0);
        let mut app = app.borrow_mut();
        app.page = Page::ALL
            .into_iter()
            .find(|page| page.label().eq_ignore_ascii_case(name))
            .unwrap_or(Page::Hive);
        match app.page {
            Page::Hive if value.contains(':') => {
                g.set_bee_section(section);
                g.set_hive_open(true);
            }
            Page::Automation => g.set_automation_section(section),
            Page::System => g.set_system_section(section),
            _ => {}
        }
        if name == "rename"
            && let Some(user) = app.config.bees.first().map(|bee| bee.windows_user.clone())
        {
            app.open_rename(&user);
        }
        if name == "copy" {
            let first = app.revolution_bees().into_iter().next();
            app.open_copy(None, first);
        }
        if name == "new" {
            app.open_new_bee();
        }
        if name == "warn" {
            app.dialog = Some(Dialog::SessionWarning {
                action: Action::StartAll,
                apps: vec!["Roblox".into(), "Discord".into()],
                dont_ask: false,
            });
            app.form_changed = true;
        }
        // Open off-screen, so a preview never covers what you're doing.
        ui.window()
            .set_position(slint::PhysicalPosition::new(-4000, -4000));
    }

    // Clicks.
    let weak = ui.as_weak();
    let callback = |f: fn(&mut QueenbeeApp, &AppWindow, SharedString, SharedString)| {
        let (app, models, weak) = (app.clone(), models.clone(), weak.clone());
        move |a: SharedString, b: SharedString| {
            let Some(ui) = weak.upgrade() else { return };
            if let Ok(mut app) = app.try_borrow_mut() {
                f(&mut app, &ui, a, b);
            }
            refresh(&app, &models, &ui);
        }
    };
    g.on_act(callback(|app, ui, kind, arg| app.act(&kind, &arg, ui)));
    g.on_bee_changed(callback(|app, _, field, value| {
        app.bee_changed(&field, &value)
    }));
    let dialog_ok = callback(|app, ui, name, _| app.dialog_ok(&name, ui));
    g.on_dialog_ok(move |name| dialog_ok(name, SharedString::new()));
    let dialog_cancel = callback(|app, ui, name, _| app.dialog_cancel(&name, ui));
    g.on_dialog_cancel(move |name| dialog_cancel(name, SharedString::new()));

    // The title bar's close button.
    {
        let (app, models, weak) = (app.clone(), models.clone(), weak.clone());
        ui.window().on_close_requested(move || {
            // Kept running next to the clock: the window only hides.
            let to_tray = app.try_borrow_mut().is_ok_and(|mut app| app.hide_to_tray());
            if to_tray {
                return CloseRequestResponse::HideWindow;
            }
            let close = app
                .try_borrow_mut()
                .is_ok_and(|mut app| app.close_requested());
            if let Some(ui) = weak.upgrade() {
                refresh(&app, &models, &ui);
            }
            if close {
                // The loop runs until asked to stop, not until the last
                // window hides (`run_event_loop_until_quit` below).
                let _ = slint::quit_event_loop();
                CloseRequestResponse::HideWindow
            } else {
                CloseRequestResponse::KeepWindowShown
            }
        });
    }

    // Live states, background tasks.
    let timer = slint::Timer::default();
    {
        let (app, models, weak) = (app.clone(), models.clone(), weak.clone());
        timer.start(slint::TimerMode::Repeated, TICK, move || {
            let Some(ui) = weak.upgrade() else { return };
            let mut show = false;
            if let Ok(mut app) = app.try_borrow_mut() {
                app.tick();
                show = app.tray_events();
            }
            refresh(&app, &models, &ui);
            if show {
                let _ = ui.show();
                ui.window().set_minimized(false);
                tray::raise_window();
            }
        });
    }
    app.borrow_mut().tick();
    refresh(&app, &models, &ui);

    // The Macro section: events made on Revolution's picture, and the
    // pictures, faster than `TICK`.
    {
        let app = app.clone();
        g.on_macro_mouse(move |event| {
            if let (Ok(mut app), Some(event)) = (app.try_borrow_mut(), macroview::parse(&event)) {
                app.macro_event(event);
            }
        });
    }
    {
        let app = app.clone();
        g.on_macro_key(move |text, control, alt| {
            app.try_borrow_mut()
                .is_ok_and(|mut app| app.macro_key(&text, control, alt))
        });
    }
    let fast = slint::Timer::default();
    {
        let (app, weak) = (app.clone(), weak.clone());
        fast.start(slint::TimerMode::Repeated, FAST, move || {
            if let (Some(ui), Ok(mut app)) = (weak.upgrade(), app.try_borrow_mut()) {
                // Nobody sees the pictures of a hidden or minimized window:
                // asking for none lets the sessions stop taking them.
                if ui.window().is_visible() && !ui.window().is_minimized() {
                    app.poll_macro_view(&ui);
                    app.poll_live(&ui);
                }
            }
        });
    }

    #[cfg(debug_assertions)]
    if let Some((path, window)) = snapshot {
        return preview::save(&ui, &window, std::path::Path::new(&path));
    }
    // What `ui.run()` does, except when Windows opened Queenbee at sign-in
    // and Open minimized is on: it then waits next to the clock, or in the
    // taskbar when it doesn't keep running there, instead of covering the
    // desktop. The loop runs until asked to stop (Quit), since a window
    // hidden next to the clock must not end it.
    let quiet_start = startup_launch && !app.borrow().config.general.show_window_at_startup;
    let to_tray = !app.borrow().config.general.quit_on_close;
    let shown = if quiet_start && to_tray {
        Ok(())
    } else {
        ui.show().map(|()| {
            if quiet_start {
                ui.window().set_minimized(true);
            }
        })
    };
    let result = shown.and_then(|()| slint::run_event_loop_until_quit());
    // Session windows die with Queenbee, and would take the mstsc windows
    // inside them along: those go back first.
    viewer::release_all();
    let _ = ui.hide();
    // The closures still hold the app: drop the notifier now, so its icon
    // leaves the notification area with the window.
    app.borrow_mut().notifier = alerts::Notifier::default();
    result
}

/// Debug builds only: draws the window into a PNG file without showing
/// anything on screen (`QUEENBEE_SNAPSHOT`), for previews.
#[cfg(debug_assertions)]
mod preview {
    use std::path::Path;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use slint::Rgb8Pixel;
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
    use slint::{ComponentHandle, LogicalPosition, PhysicalSize};

    use super::AppWindow;

    /// Headless is the Slint platform for previews: every window is the
    /// same off-screen window, drawn in software.
    struct Headless {
        window: Rc<MinimalSoftwareWindow>,
        start: Instant,
    }

    impl Platform for Headless {
        /// Returns the off-screen window for the window Slint creates.
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(self.window.clone())
        }

        /// Returns the time since the platform was installed, which
        /// drives the timers and animations.
        fn duration_since_start(&self) -> Duration {
            self.start.elapsed()
        }
    }

    /// Replaces the real windows by one off-screen window and returns it.
    /// It must run before any window is created, and only once; a second
    /// call panics.
    pub fn install() -> Rc<MinimalSoftwareWindow> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let platform = Headless {
            window: window.clone(),
            start: Instant::now(),
        };
        slint::platform::set_platform(Box::new(platform)).expect("no window yet");
        window
    }

    /// Lets timers and animations run for `time`, about every 16 ms
    /// (60 frames a second), blocking the thread.
    fn wait(time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            slint::platform::update_timers_and_animations();
            std::thread::sleep(Duration::from_millis(16));
        }
    }

    /// Shows the window, optionally clicks or types (`QUEENBEE_CLICK=r:300,120;l:40,70;k:F5`:
    /// right or left button in pixels, or keys, one after the other), and writes
    /// what it shows to `path`.
    pub fn save(
        ui: &AppWindow,
        window: &MinimalSoftwareWindow,
        path: &Path,
    ) -> Result<(), slint::PlatformError> {
        ui.show()?;
        ui.window().set_size(PhysicalSize::new(720, 520));
        wait(Duration::from_millis(1200));
        let clicks = std::env::var("QUEENBEE_CLICK").unwrap_or_default();
        for click in clicks.split(';').filter(|click| !click.is_empty()) {
            // `k:F5` or `k:text`: keys typed.
            if let Some(keys) = click.strip_prefix("k:") {
                let keys: Vec<slint::SharedString> = match keys {
                    "F5" => vec![slint::platform::Key::F5.into()],
                    text => text.chars().map(|c| c.to_string().into()).collect(),
                };
                for text in keys {
                    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
                    window.dispatch_event(WindowEvent::KeyReleased { text });
                }
                wait(Duration::from_millis(1500));
                continue;
            }
            let (button, at) = match click.split_once(':') {
                Some(("l", at)) => (PointerEventButton::Left, at),
                Some((_, at)) => (PointerEventButton::Right, at),
                None => (PointerEventButton::Right, click),
            };
            let Some((x, y)) = at.split_once(',') else {
                continue;
            };
            let number = |text: &str| text.trim().parse().unwrap_or(0.0);
            let position = LogicalPosition::new(number(x), number(y));
            window.dispatch_event(WindowEvent::PointerMoved { position });
            window.dispatch_event(WindowEvent::PointerPressed { position, button });
            window.dispatch_event(WindowEvent::PointerReleased { position, button });
            wait(Duration::from_millis(600));
        }
        let (width, height) = (720usize, 520usize);
        let mut pixels = vec![Rgb8Pixel::default(); width * height];
        window.request_redraw();
        window.draw_if_needed(|renderer| {
            renderer.render(&mut pixels, width);
        });
        let rgb: Vec<u8> = pixels.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
        std::fs::write(path, png(width as u32, height as u32, &rgb))
            .map_err(|e| slint::PlatformError::Other(e.to_string()))?;
        ui.hide()
    }

    /// Encodes RGB pixels, row after row, as a PNG file. Deflate is used
    /// without compression (stored blocks), so the file is large but needs
    /// no compression crate: fine for debug previews only.
    fn png(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
        let mut raw = Vec::with_capacity(rgb.len() + height as usize);
        for row in rgb.chunks(width as usize * 3) {
            raw.push(0); // no filter
            raw.extend_from_slice(row);
        }
        let mut zlib = vec![0x78, 0x01];
        // A stored deflate block holds at most 65535 bytes; the last one
        // has its first byte set to 1.
        let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
        for (i, block) in blocks.iter().enumerate() {
            zlib.push(u8::from(i + 1 == blocks.len()));
            let len = block.len() as u16;
            zlib.extend_from_slice(&len.to_le_bytes());
            zlib.extend_from_slice(&(!len).to_le_bytes());
            zlib.extend_from_slice(block);
        }
        // Adler-32 of the uncompressed data closes the zlib stream.
        let (mut a, mut b) = (1u32, 0u32);
        for byte in &raw {
            a = (a + u32::from(*byte)) % 65521;
            b = (b + a) % 65521;
        }
        zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());

        let mut header = Vec::new();
        header.extend_from_slice(&width.to_be_bytes());
        header.extend_from_slice(&height.to_be_bytes());
        header.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB
        let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
        for (kind, data) in [(b"IHDR", header), (b"IDAT", zlib), (b"IEND", Vec::new())] {
            file.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let start = file.len();
            file.extend_from_slice(kind);
            file.extend_from_slice(&data);
            let crc = crc32(&file[start..]);
            file.extend_from_slice(&crc.to_be_bytes());
        }
        file
    }

    /// Returns the CRC-32 that ends each PNG chunk (the standard
    /// reflected polynomial, computed bit by bit).
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for byte in bytes {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    /// Checks `crc32` against the checksum every PNG file has for its
    /// empty IEND chunk. A wrong checksum makes image viewers reject the
    /// preview, so this protects every snapshot.
    #[test]
    fn crc32_of_iend() {
        // Every PNG ends with this chunk and checksum.
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;

    /// only_a_window_you_closed_stops_its_session checks the three ways a
    /// window goes away: closed, crashed, and disconnected with mstsc still
    /// there, which is only judged once mstsc had the time to exit.
    #[test]
    fn only_a_window_you_closed_stops_its_session() {
        use rdp::ProcessState::{Exited, Running};
        let now = Duration::ZERO;
        assert_eq!(closed_by_you(Some(Exited(0)), now), Some(true));
        assert_eq!(closed_by_you(Some(Exited(0xC000_0005)), now), Some(false));
        assert_eq!(closed_by_you(Some(Running), now), None);
        assert_eq!(closed_by_you(Some(Running), WINDOW_EXIT_WAIT), Some(false));
        assert_eq!(closed_by_you(None, now), Some(true));
    }

    /// stopping_one_session_keeps_the_others checks that a window lost right
    /// after another session was stopped isn't taken for one you closed.
    #[test]
    fn stopping_one_session_keeps_the_others() {
        let at = Instant::now();
        let stop = ("bot1".to_owned(), at);
        let soon = at + Duration::from_secs(3);
        assert!(cut_by_other_stop("bot2", soon, Some(&stop)));
        assert!(!cut_by_other_stop("bot1", soon, Some(&stop)));
        assert!(!cut_by_other_stop("bot2", at + OTHER_STOP_WAIT, Some(&stop)));
        assert!(!cut_by_other_stop("bot2", soon, None));
    }
}
