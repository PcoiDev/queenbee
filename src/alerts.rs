//! alerts.rs tells you when a session needs you: it watches each session's
//! state as `app.rs` polls it, decides which changes deserve an alert, and
//! sends them as Windows notifications and, if set, to a Discord webhook.
//! System > Alerts turns each kind of alert on or off (`Kind`).
//!
//! The hard part is telling a problem from something you asked for. A
//! session you stop closes too, and a macro you pause stops too. So
//! `Watcher` only alerts on a change it saw happen while the session was not
//! "expected" to change: `app.rs` calls `Watcher::expect` whenever it gives a
//! session an order (pause, stop, settings that restart the macro), which
//! keeps that session quiet for `QUIET`. A condition that began during that
//! time never alerts, even once the time is over: a paused macro stays
//! stopped for hours, and that is what you wanted.
//!
//! Most conditions must also last a while before they alert (`Rule::delay`):
//! Revolution restarts Roblox by itself, and the agent restarts a crashed
//! macro within seconds, so a short gap is no news. Each condition alerts
//! once, and again only after it ended and came back.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use serde::Serialize;
use windows::Win32::Foundation::HWND;

use crate::config::AlertSettings;

/// QUIET is how long a session stays quiet after `Watcher::expect`: long
/// enough for a sign-out or a macro restart to finish.
const QUIET: Duration = Duration::from_secs(90);

/// Kind is one kind of alert, as listed in System > Alerts in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    SessionClosed,  // the session turned off by itself
    WindowLost,     // its Remote Desktop window closed: the macro is blind
    MacroStopped,   // the macro stopped and stayed stopped
    MacroRestarted, // the agent restarted a crashed macro
    RobloxClosed,   // the macro runs without Roblox
    NotAnswering,   // the agent stopped answering
    StartFailed,    // a session couldn't start
    MemoryHigh,     // near the session's memory limit
    Schedule,       // the schedule started or stopped sessions
}

impl Kind {
    /// ALL lists every kind in the order System > Alerts shows them.
    pub const ALL: [Kind; 9] = [
        Kind::SessionClosed,
        Kind::WindowLost,
        Kind::MacroStopped,
        Kind::RobloxClosed,
        Kind::NotAnswering,
        Kind::StartFailed,
        Kind::MacroRestarted,
        Kind::MemoryHigh,
        Kind::Schedule,
    ];

    /// key names the kind in the settings file (`AlertSettings::choices`).
    pub fn key(self) -> &'static str {
        match self {
            Kind::SessionClosed => "session-closed",
            Kind::WindowLost => "window-lost",
            Kind::MacroStopped => "macro-stopped",
            Kind::MacroRestarted => "macro-restarted",
            Kind::RobloxClosed => "roblox-closed",
            Kind::NotAnswering => "not-answering",
            Kind::StartFailed => "start-failed",
            Kind::MemoryHigh => "memory-high",
            Kind::Schedule => "schedule",
        }
    }

    /// title is the kind's name in System > Alerts and in the notification.
    pub fn title(self) -> &'static str {
        match self {
            Kind::SessionClosed => "Session closed",
            Kind::WindowLost => "Session window lost",
            Kind::MacroStopped => "Macro stopped",
            Kind::MacroRestarted => "Macro restarted after a crash",
            Kind::RobloxClosed => "Roblox closed",
            Kind::NotAnswering => "Session not answering",
            Kind::StartFailed => "Session couldn't start",
            Kind::MemoryHigh => "Memory almost full",
            Kind::Schedule => "Schedule",
        }
    }

    /// description says when the kind alerts, for System > Alerts.
    pub fn description(self) -> &'static str {
        match self {
            Kind::SessionClosed => "A session turned off without you stopping it",
            Kind::WindowLost => "Its window closed for 30 s: the macro can't see the game",
            Kind::MacroStopped => "The macro stopped for 1 min without you pausing it",
            Kind::MacroRestarted => "The macro crashed and Queenbee restarted it",
            Kind::RobloxClosed => "The macro runs but Roblox has been closed for 5 min",
            Kind::NotAnswering => "The session stopped answering Queenbee for 1 min",
            Kind::StartFailed => "Preparing or opening a session failed",
            Kind::MemoryHigh => "A session used 95% of its memory limit for 1 min",
            Kind::Schedule => "The schedule started or stopped sessions",
        }
    }

    /// default_on says whether the kind is on until you change it: on for
    /// what stops the farming and needs you, off for what fixed itself or
    /// is only news.
    pub fn default_on(self) -> bool {
        !matches!(
            self,
            Kind::MacroRestarted | Kind::MemoryHigh | Kind::Schedule
        )
    }

    /// enabled reports whether the kind is on in `settings`: your choice if
    /// you made one, its default otherwise.
    pub fn enabled(self, settings: &AlertSettings) -> bool {
        settings
            .choices
            .get(self.key())
            .copied()
            .unwrap_or(self.default_on())
    }

    /// set records your choice for the kind in `settings`; a choice equal
    /// to the default is removed, so the settings file only keeps changes.
    pub fn set(self, settings: &mut AlertSettings, on: bool) {
        if on == self.default_on() {
            settings.choices.remove(self.key());
        } else {
            settings.choices.insert(self.key().to_owned(), on);
        }
    }
}

/// Snapshot is what `app.rs` knows about one session at a poll, reduced to
/// what the alerts need.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub on: bool,             // open, opening or being prepared
    pub session_open: bool,   // Windows lists its session
    pub connected: bool,      // a Remote Desktop window shows the session
    pub has_status: bool,     // its agent wrote a status in this session
    pub answering: bool,      // that status is fresh
    pub macro_running: bool,  // the agent reports the macro running
    pub roblox_running: bool, // the agent reports Roblox running
    pub restarts: u32,        // crashed macros the agent restarted so far
    pub memory_used_mb: u64,  // macro + Roblox memory, in MB
    pub memory_limit_mb: u32, // their limit, in MB (0 = none)
}

/// Rule is a condition that alerts once it lasted `delay`. `holds` says
/// whether it is true in a snapshot; `began` whether it became true
/// between two snapshots in a way that counts (a macro that was running and
/// stopped, not one that never ran).
struct Rule {
    kind: Kind,
    delay: Duration,
    holds: fn(&Snapshot) -> bool,
    began: fn(before: &Snapshot, now: &Snapshot) -> bool,
}

/// RULES are the conditions `Watcher` follows over time; a session closing
/// and a macro restart are single changes, handled in `Watcher::observe`.
const RULES: [Rule; 5] = [
    Rule {
        kind: Kind::WindowLost,
        delay: Duration::from_secs(30),
        holds: |s| s.session_open && !s.connected,
        began: |before, _| before.connected,
    },
    Rule {
        kind: Kind::MacroStopped,
        delay: Duration::from_secs(60),
        holds: |s| s.connected && s.answering && !s.macro_running,
        began: |before, _| before.macro_running,
    },
    Rule {
        kind: Kind::RobloxClosed,
        delay: Duration::from_secs(300),
        holds: |s| s.answering && s.macro_running && !s.roblox_running,
        began: |before, _| before.roblox_running,
    },
    Rule {
        kind: Kind::NotAnswering,
        delay: Duration::from_secs(60),
        holds: |s| s.connected && s.has_status && !s.answering,
        began: |before, _| before.answering,
    },
    Rule {
        kind: Kind::MemoryHigh,
        delay: Duration::from_secs(60),
        holds: |s| {
            s.memory_limit_mb > 0 && s.memory_used_mb * 100 >= u64::from(s.memory_limit_mb) * 95
        },
        began: |_, _| true,
    },
];

/// Seen is what `Watcher` remembers of one session between polls.
#[derive(Default)]
struct Seen {
    last: Snapshot,                // the previous snapshot
    since: HashMap<Kind, Instant>, // when each counting condition began
    alerted: HashSet<Kind>,        // conditions already alerted, until they end
}

/// Watcher turns the snapshots of each session into alerts (see the file's
/// overview for what counts).
#[derive(Default)]
pub struct Watcher {
    seen: HashMap<String, Seen>,     // by account name in lowercase
    quiet: HashMap<String, Instant>, // sessions kept quiet, until when
}

impl Watcher {
    /// expect keeps the session `user` quiet for `QUIET`: changes that
    /// begin meanwhile were asked for and never alert.
    pub fn expect(&mut self, user: &str) {
        self.quiet
            .insert(user.to_lowercase(), Instant::now() + QUIET);
    }

    /// forget drops what is known of `user` (a session deleted or renamed),
    /// so its next snapshot starts fresh instead of looking like a change.
    pub fn forget(&mut self, user: &str) {
        self.seen.remove(&user.to_lowercase());
    }

    /// observe takes the session's snapshot at `now` and returns the alerts
    /// it causes, with their text. The first snapshot of a session only sets
    /// the reference: Queenbee just opened, and nothing changed yet.
    pub fn observe(&mut self, user: &str, now_seen: Snapshot, now: Instant) -> Vec<(Kind, String)> {
        let id = user.to_lowercase();
        let quiet = self.quiet.get(&id).is_some_and(|until| now < *until);
        let Some(seen) = self.seen.get_mut(&id) else {
            self.seen.insert(
                id,
                Seen {
                    last: now_seen,
                    ..Seen::default()
                },
            );
            return Vec::new();
        };
        let before = seen.last;
        seen.last = now_seen;
        let mut alerts = Vec::new();

        if before.on && !now_seen.on && !quiet {
            alerts.push((Kind::SessionClosed, format!("{user}: its session closed.")));
        }
        if now_seen.restarts > before.restarts {
            alerts.push((
                Kind::MacroRestarted,
                format!("{user}: the macro closed and was restarted."),
            ));
        }
        for rule in &RULES {
            if !(rule.holds)(&now_seen) {
                seen.since.remove(&rule.kind);
                seen.alerted.remove(&rule.kind);
                continue;
            }
            // Memory is never asked for: it counts even while quiet.
            let counts = !quiet || rule.kind == Kind::MemoryHigh;
            if !(rule.holds)(&before) && (rule.began)(&before, &now_seen) && counts {
                seen.since.insert(rule.kind, now);
            }
            let lasted = seen
                .since
                .get(&rule.kind)
                .is_some_and(|began| now.duration_since(*began) >= rule.delay);
            if lasted && seen.alerted.insert(rule.kind) {
                alerts.push((rule.kind, message(rule.kind, user, &now_seen)));
            }
        }
        alerts
    }
}

/// message writes the alert text of a lasting condition.
fn message(kind: Kind, user: &str, seen: &Snapshot) -> String {
    match kind {
        Kind::WindowLost => {
            format!("{user}: its Remote Desktop window closed, so the macro can't see the game.")
        }
        Kind::MacroStopped => format!("{user}: the macro stopped a minute ago."),
        Kind::RobloxClosed => {
            format!("{user}: Roblox has been closed for 5 minutes while the macro runs.")
        }
        Kind::NotAnswering => format!("{user}: the session hasn't answered for a minute."),
        Kind::MemoryHigh => format!(
            "{user}: {} of its {} MB memory limit used.",
            seen.memory_used_mb, seen.memory_limit_mb
        ),
        _ => format!("{user}: {}.", kind.title()),
    }
}

/// is_discord_webhook reports whether `url` looks like a Discord webhook
/// link, the only kind `send_discord` posts to.
pub fn is_discord_webhook(url: &str) -> bool {
    [
        "https://discord.com/api/webhooks/",
        "https://discordapp.com/api/webhooks/",
        "https://ptb.discord.com/api/webhooks/",
        "https://canary.discord.com/api/webhooks/",
    ]
    .iter()
    .any(|start| url.starts_with(start))
}

/// DiscordMessage is the JSON body of a webhook post.
#[derive(Serialize)]
struct DiscordMessage<'a> {
    username: &'a str, // name the message shows as
    content: &'a str,  // its text
}

/// post_discord sends `text` to the webhook `url` and waits for Discord's
/// answer; an error names what failed. It blocks: callers run it on a
/// thread (`send_discord`, or the Test button's task).
pub fn post_discord(url: &str, text: &str) -> anyhow::Result<()> {
    crate::rdpwrapkit::http_agent()
        .post(url)
        .send_json(&DiscordMessage {
            username: "Queenbee",
            content: text,
        })?;
    Ok(())
}

/// send_discord posts `text` to the webhook `url` on its own thread, so
/// the window never waits for the network. A failure is only printed: an
/// alert can't usefully alert about itself.
pub fn send_discord(url: String, text: String) {
    std::thread::spawn(move || {
        if let Err(e) = post_discord(&url, &text) {
            eprintln!("cannot send the alert to Discord: {e:#}");
        }
    });
}

/// Notifier shows Windows notifications through a notification-area icon,
/// the way programs without a Store identity can: the icon is added at the
/// first notification, through a hidden message-only window made for it,
/// and removed when the Notifier is dropped (Queenbee closing). Windows
/// shows each "balloon" as a notification and keeps it in the notification
/// center while the icon exists.
#[derive(Default)]
pub struct Notifier {
    window: Option<HWND>, // the hidden window that owns the icon
}

impl Notifier {
    /// notify shows a notification with `title` and `text`, a warning
    /// sign when `warning`, and reports whether Windows took it. Callers
    /// may ignore a failure: Windows' notifications may also be turned off,
    /// and the alert then goes nowhere on this PC whatever this returns.
    pub fn notify(&mut self, title: &str, text: &str, warning: bool) -> bool {
        use windows::Win32::UI::Shell::{
            NIF_ICON, NIF_INFO, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_MODIFY,
            Shell_NotifyIconW,
        };

        let Some(window) = self.window.or_else(|| {
            self.window = hidden_window();
            self.window
        }) else {
            return false;
        };
        let mut data = icon_data(window);
        data.uFlags = NIF_ICON | NIF_TIP | NIF_INFO;
        data.hIcon = app_icon();
        copy_text(&mut data.szTip, "Queenbee");
        copy_text(&mut data.szInfoTitle, title);
        copy_text(&mut data.szInfo, text);
        data.dwInfoFlags = if warning { NIIF_WARNING } else { NIIF_INFO };
        // SAFETY: `data` is a complete NOTIFYICONDATAW for this process's
        // window. Modify fails while the icon isn't there (first use, or
        // Explorer restarted): it is added, notification included.
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &data).as_bool()
                || Shell_NotifyIconW(NIM_ADD, &data).as_bool()
        }
    }
}

impl Drop for Notifier {
    /// Removes the icon and its window, so no dead icon stays in the
    /// notification area after Queenbee closes.
    fn drop(&mut self) {
        use windows::Win32::UI::Shell::{NIM_DELETE, Shell_NotifyIconW};
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
        if let Some(window) = self.window.take() {
            // SAFETY: the icon and the window were made by this Notifier.
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(window));
                let _ = DestroyWindow(window);
            }
        }
    }
}

/// icon_data returns the notification data naming Queenbee's icon (id 1 of
/// `window`), with nothing else set.
fn icon_data(window: HWND) -> windows::Win32::UI::Shell::NOTIFYICONDATAW {
    windows::Win32::UI::Shell::NOTIFYICONDATAW {
        cbSize: size_of::<windows::Win32::UI::Shell::NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        ..Default::default()
    }
}

/// hidden_window makes the message-only window that owns the icon, `None`
/// if Windows refuses. It uses the built-in STATIC class: no messages from
/// the icon are handled.
fn hidden_window() -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
    };
    use windows::core::w;
    // SAFETY: a plain window of a system class, without parameters.
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("Queenbee alerts"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )
        .ok()
    }
}

/// app_icon returns Queenbee's icon from the exe (resource 1, put there by
/// `build.rs`), or Windows' generic program icon if it can't be loaded.
fn app_icon() -> windows::Win32::UI::WindowsAndMessaging::HICON {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{IDI_APPLICATION, LoadIconW};
    use windows::core::PCWSTR;
    // SAFETY: integer resource ids are passed as PCWSTR by design
    // (MAKEINTRESOURCE); icons from LoadIconW are shared and never freed.
    #[allow(clippy::manual_dangling_ptr)] // resource id 1, not a pointer
    unsafe {
        GetModuleHandleW(None)
            .and_then(|module| LoadIconW(Some(module.into()), PCWSTR(1 as *const u16)))
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .unwrap_or_default()
    }
}

/// copy_text writes `text` into a fixed UTF-16 field of the notification
/// data, cut to fit with room for the closing zero.
fn copy_text(field: &mut [u16], text: &str) {
    let units: Vec<u16> = text.encode_utf16().take(field.len() - 1).collect();
    field[..units.len()].copy_from_slice(&units);
    field[units.len()] = 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// running returns the snapshot of a session whose macro farms normally.
    fn running() -> Snapshot {
        Snapshot {
            on: true,
            session_open: true,
            connected: true,
            has_status: true,
            answering: true,
            macro_running: true,
            roblox_running: true,
            ..Snapshot::default()
        }
    }

    /// a_stopped_macro_alerts_once_after_a_minute follows a macro that
    /// stops by itself: nothing at once, one alert after a minute, none
    /// after that while it stays stopped. The agent's own restart within
    /// seconds must stay silent, which the delay ensures.
    #[test]
    fn a_stopped_macro_alerts_once_after_a_minute() {
        let mut watcher = Watcher::default();
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let stopped = Snapshot {
            macro_running: false,
            ..running()
        };
        assert!(watcher.observe("bot1", running(), at(0)).is_empty());
        assert!(watcher.observe("bot1", stopped, at(2)).is_empty());
        let alerts = watcher.observe("bot1", stopped, at(70));
        assert_eq!(
            alerts.iter().map(|(kind, _)| *kind).collect::<Vec<_>>(),
            [Kind::MacroStopped]
        );
        assert!(watcher.observe("bot1", stopped, at(200)).is_empty());
    }

    /// what_you_asked_for_stays_quiet pauses a macro and stops a session
    /// after `expect`: neither the stop nor the closing may alert, even
    /// once the quiet time is over and the macro is still stopped.
    #[test]
    fn what_you_asked_for_stays_quiet() {
        let mut watcher = Watcher::default();
        let start = Instant::now();
        let paused = Snapshot {
            macro_running: false,
            ..running()
        };
        assert!(watcher.observe("bot1", running(), start).is_empty());
        watcher.expect("bot1");
        assert!(watcher.observe("bot1", paused, start).is_empty());
        let later = start + QUIET + Duration::from_secs(120);
        assert!(watcher.observe("bot1", paused, later).is_empty());
        watcher.expect("bot1");
        assert!(
            watcher
                .observe("bot1", Snapshot::default(), Instant::now())
                .is_empty()
        );
    }

    /// a_session_closing_by_itself_alerts_at_once checks the closing alert
    /// and the crash restart alert, which need no delay.
    #[test]
    fn a_session_closing_by_itself_alerts_at_once() {
        let mut watcher = Watcher::default();
        let now = Instant::now();
        assert!(watcher.observe("bot1", running(), now).is_empty());
        let restarted = Snapshot {
            restarts: 1,
            ..running()
        };
        let alerts = watcher.observe("bot1", restarted, now);
        assert_eq!(alerts[0].0, Kind::MacroRestarted);
        let alerts = watcher.observe("bot1", Snapshot::default(), now);
        assert_eq!(alerts[0].0, Kind::SessionClosed);
    }

    /// choices_keep_only_changes checks that turning a kind back to its
    /// default removes it from the settings, so the file stays short.
    #[test]
    fn choices_keep_only_changes() {
        let mut settings = AlertSettings::default();
        Kind::Schedule.set(&mut settings, true);
        assert!(Kind::Schedule.enabled(&settings));
        Kind::Schedule.set(&mut settings, false);
        assert!(settings.choices.is_empty());
        assert!(Kind::SessionClosed.enabled(&settings));
    }
}

/// Manual check of the Windows notification, not run by `cargo test`.
#[cfg(test)]
mod manual {
    /// shows_a_notification shows one real notification on this PC and
    /// removes the icon 5 seconds later. Run it with `cargo test
    /// shows_a_notification -- --ignored` and look at the screen's corner.
    #[test]
    #[ignore]
    fn shows_a_notification() {
        let mut notifier = super::Notifier::default();
        assert!(notifier.notify("Test", "Alerts from Queenbee show up like this.", false));
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
}
