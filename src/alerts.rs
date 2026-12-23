//! alerts.rs tells you when a session needs you: it watches each session's
//! state as `app.rs` polls it, decides which changes deserve an alert, and
//! sends them as Windows notifications and, if set, to a Discord webhook.
//! Automation > Alerts turns each kind of alert on or off (`Kind`).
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

use windows::Win32::Foundation::HWND;

use crate::config::AlertSettings;
use crate::live;

/// QUIET is how long a session stays quiet after `Watcher::expect`: long
/// enough for a sign-out or a macro restart to finish.
const QUIET: Duration = Duration::from_secs(90);

/// Kind is one kind of alert, as listed in Automation > Alerts in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    SessionClosed,      // the session turned off by itself
    WindowLost,         // its Remote Desktop window closed: the macro is blind
    MacroStopped,       // the macro stopped and stayed stopped
    MacroRestarted,     // the agent restarted a crashed macro
    RobloxClosed,       // the macro runs without Roblox
    RobloxDisconnected, // Roblox lost the game server
    NotAnswering,       // the agent stopped answering
    StartFailed,        // a session couldn't start
    MemoryHigh,         // near the session's memory limit
    Schedule,           // the schedule started or stopped sessions
}

impl Kind {
    /// ALL lists every kind in the order Automation > Alerts shows them.
    pub const ALL: [Kind; 10] = [
        Kind::SessionClosed,
        Kind::WindowLost,
        Kind::MacroStopped,
        Kind::RobloxClosed,
        Kind::RobloxDisconnected,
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
            Kind::RobloxDisconnected => "roblox-disconnected",
            Kind::NotAnswering => "not-answering",
            Kind::StartFailed => "start-failed",
            Kind::MemoryHigh => "memory-high",
            Kind::Schedule => "schedule",
        }
    }

    /// title is the kind's name in Automation > Alerts and in the notification.
    pub fn title(self) -> &'static str {
        match self {
            Kind::SessionClosed => "Session closed",
            Kind::WindowLost => "Session window lost",
            Kind::MacroStopped => "Macro stopped",
            Kind::MacroRestarted => "Macro restarted after a crash",
            Kind::RobloxClosed => "Roblox closed",
            Kind::RobloxDisconnected => "Roblox disconnected",
            Kind::NotAnswering => "Session not answering",
            Kind::StartFailed => "Session couldn't start",
            Kind::MemoryHigh => "Memory almost full",
            Kind::Schedule => "Schedule",
        }
    }

    /// description says when the kind alerts, for Automation > Alerts.
    pub fn description(self) -> &'static str {
        match self {
            Kind::SessionClosed => "A session turned off without you stopping it",
            Kind::WindowLost => "Its window closed for 30 s: the macro can't see the game",
            Kind::MacroStopped => "The macro stopped for 1 min without you pausing it",
            Kind::MacroRestarted => "The macro crashed and Queenbee restarted it",
            Kind::RobloxClosed => "The macro runs but Roblox has been closed for 5 min",
            Kind::RobloxDisconnected => "Roblox lost the game server for 30 s (error 277, kicked…)",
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

    /// pictured says whether the kind's Discord message carries a picture
    /// of the session's game (`session_picture`): only when the session is
    /// still open and its agent answers, so a picture can come.
    pub fn pictured(self) -> bool {
        matches!(
            self,
            Kind::WindowLost
                | Kind::MacroStopped
                | Kind::MacroRestarted
                | Kind::RobloxClosed
                | Kind::RobloxDisconnected
                | Kind::MemoryHigh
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

    /// fix is what Queenbee can do about the kind's problem, `None` when it
    /// can't do anything alone: a session that doesn't answer is signed
    /// out with admin rights (a UAC prompt nobody may be there to answer),
    /// and a crash the agent already restarted needs nothing.
    pub fn fix(self) -> Option<Fix> {
        match self {
            Kind::SessionClosed => Some(Fix::StartSession),
            Kind::WindowLost => Some(Fix::OpenWindow),
            Kind::MacroStopped => Some(Fix::StartMacro),
            Kind::RobloxClosed => Some(Fix::RestartMacro),
            Kind::RobloxDisconnected | Kind::MemoryHigh => Some(Fix::RestartRoblox),
            Kind::MacroRestarted | Kind::NotAnswering | Kind::StartFailed | Kind::Schedule => None,
        }
    }

    /// fixes reports whether Queenbee fixes the kind's problem when it
    /// alerts: your choice if you made one, otherwise on for every kind it
    /// can fix but a full memory, which the agent already handles when the
    /// macro crashes from it.
    pub fn fixes(self, settings: &AlertSettings) -> bool {
        self.fix().is_some()
            && settings
                .fixes
                .get(self.key())
                .copied()
                .unwrap_or(self != Kind::MemoryHigh)
    }

    /// tone is how bad the kind is when nobody fixes it: green for news,
    /// orange for what fixed itself or may need you soon, red for the rest.
    pub fn tone(self) -> Tone {
        match self {
            Kind::Schedule => Tone::Good,
            Kind::MacroRestarted | Kind::MemoryHigh => Tone::Warning,
            _ => Tone::Problem,
        }
    }

    /// set_fix records whether Queenbee fixes the kind's problem; a choice
    /// equal to the default is removed, as `set` does.
    pub fn set_fix(self, settings: &mut AlertSettings, on: bool) {
        settings.fixes.remove(self.key());
        if self.fixes(settings) != on {
            settings.fixes.insert(self.key().to_owned(), on);
        }
    }
}

/// Fix is what Queenbee does about a problem an alert reports, when Automation
/// > Alerts says to (`Kind::fixes`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fix {
    StartSession,  // open the session again, macro included
    OpenWindow,    // open its Remote Desktop window again
    StartMacro,    // start the macro again
    RestartMacro,  // close the macro and start it again (it opens Roblox)
    RestartRoblox, // close Roblox and the macro, start the macro again
}

impl Fix {
    /// starts_macro reports whether the fix is there to have the macro run.
    pub fn starts_macro(self) -> bool {
        matches!(self, Fix::StartMacro | Fix::RestartMacro | Fix::RestartRoblox)
    }

    /// explain says what "Fix it" does, for its info tooltip.
    pub fn explain(self) -> &'static str {
        match self {
            Fix::StartSession => "Fix it: Queenbee opens the session again.",
            Fix::OpenWindow => "Fix it: Queenbee opens the session's window again.",
            Fix::StartMacro => "Fix it: Queenbee starts the macro again.",
            Fix::RestartMacro => {
                "Fix it: Queenbee restarts the macro, which opens Roblox and joins the game."
            }
            Fix::RestartRoblox => {
                "Fix it: Queenbee closes Roblox and restarts the macro, which opens Roblox and joins the game again."
            }
        }
    }

    /// doing says what Queenbee does, to end the alert's text.
    pub fn doing(self) -> &'static str {
        match self {
            Fix::StartSession => "Queenbee is opening it again.",
            Fix::OpenWindow => "Queenbee is opening its window again.",
            Fix::StartMacro => "Queenbee is starting the macro again.",
            Fix::RestartMacro => "Queenbee is restarting the macro, which opens Roblox.",
            Fix::RestartRoblox => "Queenbee is restarting Roblox and the macro.",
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
    pub disconnected: bool,   // the agent reports Roblox lost the game server
    pub off_by_you: bool,     // the agent reports you turned the macro off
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
const RULES: [Rule; 6] = [
    Rule {
        kind: Kind::WindowLost,
        delay: Duration::from_secs(30),
        holds: |s| s.session_open && !s.connected,
        began: |before, _| before.connected,
    },
    Rule {
        kind: Kind::MacroStopped,
        delay: Duration::from_secs(60),
        holds: |s| s.connected && s.answering && !s.macro_running && !s.off_by_you,
        began: |before, _| before.macro_running,
    },
    Rule {
        kind: Kind::RobloxClosed,
        delay: Duration::from_secs(300),
        holds: |s| s.answering && s.macro_running && !s.roblox_running && !s.off_by_you,
        began: |before, _| before.roblox_running,
    },
    // Revolution may rejoin by itself: 30 s gives it the time.
    Rule {
        kind: Kind::RobloxDisconnected,
        delay: Duration::from_secs(30),
        holds: |s| s.answering && s.roblox_running && s.disconnected && !s.off_by_you,
        began: |_, _| true,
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
        Kind::RobloxDisconnected => {
            format!("{user}: Roblox was disconnected from the game 30 seconds ago.")
        }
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

/// mention_id returns the Discord user ID in `text`, or `None` when there is
/// none: the ID alone, or a whole mention ("<@123…>"). Discord's IDs are
/// numbers of 17 to 20 digits.
pub fn mention_id(text: &str) -> Option<&str> {
    let text = text.trim();
    let id = text
        .strip_prefix("<@")
        .and_then(|rest| rest.strip_suffix('>'))
        .map_or(text, |id| id.trim_start_matches('!'));
    let is_id = (17..=20).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_digit());
    is_id.then_some(id)
}

/// Tone is how bad an alert is, shown as the color of its Discord embed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Problem, // red: the farming stopped and nobody is fixing it
    Warning, // orange: Queenbee is fixing it, or it may need you soon
    Good,    // green: news, nothing wrong
}

impl Tone {
    /// color is the embed's color, as Discord takes it (0xRRGGBB).
    pub fn color(self) -> u32 {
        match self {
            Tone::Problem => 0xE5_48_4D,
            Tone::Warning => 0xF5_9E_0B,
            Tone::Good => 0x2E_CC_71,
        }
    }
}

/// DiscordAlert is one alert as Discord shows it: an embed titled with the
/// problem, naming the session, colored by its `tone`.
#[derive(Debug, Clone)]
pub struct DiscordAlert {
    pub title: String,           // the kind of problem ("Macro stopped")
    pub session: Option<String>, // the session it is about, if one
    pub text: String,            // what happened
    pub action: Option<String>,  // what Queenbee does about it
    pub tone: Tone,
    pub mention: Option<String>, // ID of the Discord account to ping (`mention_id`)
}

/// Discord's limits for an embed's description and a field's value.
const DESCRIPTION_MAX: usize = 4000;
const FIELD_MAX: usize = 1000;

impl DiscordAlert {
    /// payload is the webhook's JSON body; `pictured` shows the attached
    /// `session.png` in the embed.
    fn payload(&self, pictured: bool, now: std::time::SystemTime) -> serde_json::Value {
        let mut fields = Vec::new();
        if let Some(session) = &self.session {
            fields.push(serde_json::json!({
                "name": "Session",
                "value": cut(session, FIELD_MAX),
                "inline": true,
            }));
        }
        if let Some(action) = &self.action {
            fields.push(serde_json::json!({
                "name": "Queenbee",
                "value": cut(action, FIELD_MAX),
                "inline": true,
            }));
        }
        let mut embed = serde_json::json!({
            "title": self.title,
            "description": cut(&self.text, DESCRIPTION_MAX),
            "color": self.tone.color(),
            "fields": fields,
            "footer": { "text": format!("Queenbee {}", crate::update::VERSION) },
            "timestamp": iso_time(now),
        });
        if pictured {
            embed["image"] = serde_json::json!({ "url": "attachment://session.png" });
        }
        let mut message = serde_json::json!({
            "username": "Queenbee",
            "embeds": [embed],
            // Nobody gets pinged by what a Roblox error says.
            "allowed_mentions": { "parse": [] },
        });
        if let Some(id) = &self.mention {
            // Next to the embed: Discord pings nobody from inside one.
            message["content"] = format!("<@{id}>").into();
            message["allowed_mentions"]["users"] = serde_json::json!([id]);
        }
        message
    }
}

/// without_session returns an alert's `text` without the "`user`: " it
/// starts with, which the embed shows apart, and with a capital first
/// letter.
pub fn without_session(text: &str, user: &str) -> String {
    let rest = text
        .strip_prefix(user)
        .and_then(|rest| rest.strip_prefix(": "))
        .unwrap_or(text);
    let mut chars = rest.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// cut returns `text` cut to `max` characters, with "…" when it was longer.
fn cut(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// iso_time writes `time` as Discord's timestamps want it, in UTC
/// ("2026-12-06T14:05:09Z").
fn iso_time(time: std::time::SystemTime) -> String {
    let secs = time
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

/// post_discord sends `alert` to the webhook `url` as an embed, with
/// `picture` (a PNG file's bytes) attached and shown in it when there is
/// one, and waits for Discord's answer; an error names what failed. It
/// blocks: callers run it on a thread (`send_discord`, or the Test
/// button's task).
pub fn post_discord(url: &str, alert: &DiscordAlert, picture: Option<&[u8]>) -> anyhow::Result<()> {
    let message = alert.payload(picture.is_some(), std::time::SystemTime::now());
    let agent = crate::rdpwrapkit::http_agent();
    let Some(picture) = picture else {
        agent.post(url).send_json(&message)?;
        return Ok(());
    };
    // A file goes in a multipart form: the message as `payload_json`, the
    // file as `files[0]`. The boundary only has to appear nowhere in the
    // parts; a PNG holding this exact text is not a real risk.
    let boundary = "queenbee-alert-6f4b1c2a8e3d4a57";
    let mut body = Vec::with_capacity(picture.len() + 512);
    body.extend(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\n\
             Content-Type: application/json\r\n\r\n{}\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"files[0]\"; \
             filename=\"session.png\"\r\nContent-Type: image/png\r\n\r\n",
            serde_json::to_string(&message)?
        )
        .bytes(),
    );
    body.extend(picture);
    body.extend(format!("\r\n--{boundary}--\r\n").bytes());
    agent
        .post(url)
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .send(&body[..])?;
    Ok(())
}

/// send_discord posts `alert` to the webhook `url` on its own thread, so
/// the window never waits for the network, with a picture of `picture_of`'s
/// session when it is given and one arrives (`session_picture`). A failure
/// is only printed: an alert can't usefully alert about itself.
pub fn send_discord(url: String, alert: DiscordAlert, picture_of: Option<String>) {
    std::thread::spawn(move || {
        let picture = picture_of.and_then(|user| session_picture(&user));
        if let Err(e) = post_discord(&url, &alert, picture.as_deref()) {
            eprintln!("cannot send the alert to Discord: {e:#}");
        }
    });
}

/// How long `session_picture` waits for the agent's picture. The agent
/// answers within half a second; one that doesn't answer gives none.
const PICTURE_WAIT: Duration = Duration::from_secs(5);
/// Largest width of the pictures sent to Discord, which shows them smaller
/// anyway: a smaller file goes faster.
const PICTURE_WIDTH: u32 = 1280;

/// session_picture asks `user`'s agent for a fresh picture of its game,
/// as the Live section does (`live::request`), waits for it up to
/// `PICTURE_WAIT` and returns it as a PNG file's bytes. `None` when no
/// picture came (session closed, agent not answering). It blocks: callers
/// run it on a thread.
pub fn session_picture(user: &str) -> Option<Vec<u8>> {
    let asked = std::time::SystemTime::now();
    let end = Instant::now() + PICTURE_WAIT;
    live::request(user);
    let frame = loop {
        if let Some(frame) = live::read_frame(user, Some(asked)) {
            break frame;
        }
        if Instant::now() >= end {
            return None;
        }
        std::thread::sleep(Duration::from_millis(150));
    };
    let (mut width, mut height, mut pixels) = (frame.width, frame.height, frame.pixels);
    if width > PICTURE_WIDTH {
        let new_height =
            ((u64::from(height) * u64::from(PICTURE_WIDTH) / u64::from(width)) as u32).max(1);
        pixels = live::shrink(&pixels, width, height, PICTURE_WIDTH, new_height);
        (width, height) = (PICTURE_WIDTH, new_height);
    }
    encode_png(width, height, &pixels)
}

/// encode_png writes a picture (red, green, blue, alpha pixels, top line
/// first) as a PNG file's bytes, without its alpha, which is always opaque.
fn encode_png(width: u32, height: u32, pixels: &[u8]) -> Option<Vec<u8>> {
    let rgb: Vec<u8> = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[red, green, blue, _]| [red, green, blue])
        .collect();
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&rgb).ok()?;
    writer.finish().ok()?;
    Some(file)
}

/// Notifier owns Queenbee's icon in the notification area, and shows
/// Windows notifications through it, the way programs without a Store
/// identity can. The icon is there while Queenbee keeps running in the
/// notification area (`set_shown`), otherwise from the first notification
/// on; it goes when the Notifier is dropped (Queenbee closing). Its clicks
/// go to the hidden window `tray.rs` makes. Windows shows each "balloon" as
/// a notification and keeps it in the notification center while the icon
/// exists.
#[derive(Default)]
pub struct Notifier {
    window: Option<HWND>, // the hidden window that owns the icon
    shown: bool,          // the icon is wanted even without a notification
    tip: String,          // the icon's tooltip, after "Queenbee"
}

impl Notifier {
    /// open makes the icon's window now rather than at the first
    /// notification, so a second Queenbee can find this one through it.
    pub fn open(&mut self) -> Option<HWND> {
        if self.window.is_none() {
            self.window = crate::tray::create_window();
        }
        self.window
    }

    /// set_shown puts the icon in the notification area (`shown`) or takes
    /// it away. Called again after Explorer restarted, it adds it back.
    pub fn set_shown(&mut self, shown: bool) {
        use windows::Win32::UI::Shell::{NIM_ADD, NIM_DELETE, NIM_MODIFY, Shell_NotifyIconW};
        self.shown = shown;
        let Some(window) = self.open() else {
            return;
        };
        let data = self.icon(window);
        // SAFETY: `data` is a complete NOTIFYICONDATAW for this process's
        // window; adding an icon that is there fails, so it is modified.
        unsafe {
            if shown {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &data).as_bool()
                    || Shell_NotifyIconW(NIM_ADD, &data).as_bool();
            } else {
                let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            }
        }
    }

    /// set_tip changes the line under "Queenbee" in the icon's tooltip
    /// ("1 of 2 running"); only a different line reaches Windows.
    pub fn set_tip(&mut self, tip: &str) {
        if self.tip == tip {
            return;
        }
        tip.clone_into(&mut self.tip);
        if self.shown {
            self.set_shown(true);
        }
    }

    /// icon returns the icon's data without a notification: its picture,
    /// its tooltip and the message its clicks send.
    fn icon(&self, window: HWND) -> windows::Win32::UI::Shell::NOTIFYICONDATAW {
        use windows::Win32::UI::Shell::{NIF_ICON, NIF_MESSAGE, NIF_TIP};
        let mut data = icon_data(window);
        data.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE;
        data.uCallbackMessage = crate::tray::CALLBACK;
        data.hIcon = app_icon();
        let tip = if self.tip.is_empty() {
            "Queenbee".to_owned()
        } else {
            format!(
                "Queenbee
{}",
                self.tip
            )
        };
        copy_text(&mut data.szTip, &tip);
        data
    }

    /// notify shows a notification with `title` and `text`, a warning
    /// sign when `warning`, and reports whether Windows took it. Callers
    /// may ignore a failure: Windows' notifications may also be turned off,
    /// and the alert then goes nowhere on this PC whatever this returns.
    pub fn notify(&mut self, title: &str, text: &str, warning: bool) -> bool {
        use windows::Win32::UI::Shell::{
            NIF_INFO, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_MODIFY, Shell_NotifyIconW,
        };

        let Some(window) = self.open() else {
            return false;
        };
        let mut data = self.icon(window);
        data.uFlags |= NIF_INFO;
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

/// app_icon returns Queenbee's icon from the exe (resource 1, put there by
/// `build.rs`), or Windows' generic program icon if it can't be loaded.
pub fn app_icon() -> windows::Win32::UI::WindowsAndMessaging::HICON {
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

    /// embeds_name_the_session_and_problem builds the JSON of an alert
    /// about a session that Queenbee fixes: the session and the fix in
    /// fields, the text without the session's name, orange, with the
    /// picture and Discord's kind of timestamp.
    #[test]
    fn embeds_name_the_session_and_problem() {
        let alert = DiscordAlert {
            title: Kind::MacroStopped.title().to_owned(),
            session: Some("bot1".to_owned()),
            text: without_session("bot1: the macro stopped a minute ago.", "bot1"),
            action: Some(Fix::StartMacro.doing().to_owned()),
            tone: Tone::Warning,
            mention: None,
        };
        let at = std::time::UNIX_EPOCH + Duration::from_secs(1_796_565_909);
        let json = alert.payload(true, at);
        let embed = &json["embeds"][0];
        assert_eq!(embed["title"], "Macro stopped");
        assert_eq!(embed["description"], "The macro stopped a minute ago.");
        assert_eq!(embed["color"], 0xF5_9E_0B);
        assert_eq!(embed["fields"][0]["value"], "bot1");
        assert_eq!(
            embed["fields"][1]["value"],
            "Queenbee is starting the macro again."
        );
        assert_eq!(embed["image"]["url"], "attachment://session.png");
        assert_eq!(embed["timestamp"], "2026-12-06T14:05:09Z");
        assert!(alert.payload(false, at)["embeds"][0].get("image").is_none());
        assert!(json.get("content").is_none());
    }

    /// only_the_chosen_account_is_pinged reads the ID as people paste it,
    /// and checks the message pings that account and nobody else, even when
    /// the text holds another mention.
    #[test]
    fn only_the_chosen_account_is_pinged() {
        let id = "123456789012345678";
        assert_eq!(mention_id(id), Some(id));
        assert_eq!(mention_id(" <@123456789012345678> "), Some(id));
        assert_eq!(mention_id("<@!123456789012345678>"), Some(id));
        for bad in ["", "pcoi", "1234", "<@123456789012345678", "@everyone"] {
            assert_eq!(mention_id(bad), None, "{bad}");
        }
        let alert = DiscordAlert {
            title: "Boost".to_owned(),
            session: None,
            text: "@everyone".to_owned(),
            action: None,
            tone: Tone::Good,
            mention: Some(id.to_owned()),
        };
        let json = alert.payload(false, std::time::UNIX_EPOCH);
        assert_eq!(json["content"], "<@123456789012345678>");
        assert_eq!(
            json["allowed_mentions"],
            serde_json::json!({ "parse": [], "users": [id] })
        );
    }

    /// texts_are_cut_and_dates_written checks the helpers the embed uses.
    #[test]
    fn texts_are_cut_and_dates_written() {
        assert_eq!(cut("abcdef", 3), "abc…");
        assert_eq!(cut("abc", 3), "abc");
        assert_eq!(
            without_session("Cannot start bot2: no", "bot2"),
            "Cannot start bot2: no"
        );
        assert_eq!(iso_time(std::time::UNIX_EPOCH), "1970-01-01T00:00:00Z");
        let leap = std::time::UNIX_EPOCH + Duration::from_secs(951_782_400);
        assert_eq!(iso_time(leap), "2000-02-29T00:00:00Z");
    }

    /// png_keeps_the_picture encodes a 3 x 2 picture and reads it back: same
    /// size, same colors, alpha dropped. A broken file would reach Discord
    /// as an attachment it can't show.
    #[test]
    fn png_keeps_the_picture() {
        let pixels: Vec<u8> = (0..6u8)
            .flat_map(|i| [i * 40, 255 - i * 40, i, 255])
            .collect();
        let file = encode_png(3, 2, &pixels).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(file))
            .read_info()
            .unwrap();
        let mut out = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut out).unwrap();
        assert_eq!((info.width, info.height), (3, 2));
        assert_eq!(info.color_type, png::ColorType::Rgb);
        let expected: Vec<u8> = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|&[red, green, blue, _]| [red, green, blue])
            .collect();
        assert_eq!(&out[..info.buffer_size()], &expected[..]);
    }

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

    /// a_disconnection_alerts_after_30_seconds follows a Roblox that loses
    /// the server: nothing while Revolution may still rejoin, one alert at
    /// 30 s, and a new one after it played again and lost it again.
    #[test]
    fn a_disconnection_alerts_after_30_seconds() {
        let mut watcher = Watcher::default();
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let lost = Snapshot {
            disconnected: true,
            ..running()
        };
        let kinds = |alerts: Vec<(Kind, String)>| {
            alerts.into_iter().map(|(kind, _)| kind).collect::<Vec<_>>()
        };
        assert!(watcher.observe("bot1", running(), at(0)).is_empty());
        assert!(watcher.observe("bot1", lost, at(2)).is_empty());
        assert!(watcher.observe("bot1", lost, at(20)).is_empty());
        assert_eq!(
            kinds(watcher.observe("bot1", lost, at(34))),
            [Kind::RobloxDisconnected]
        );
        assert!(watcher.observe("bot1", lost, at(60)).is_empty());
        assert!(watcher.observe("bot1", running(), at(62)).is_empty());
        assert!(watcher.observe("bot1", lost, at(64)).is_empty());
        assert_eq!(
            kinds(watcher.observe("bot1", lost, at(96))),
            [Kind::RobloxDisconnected]
        );
    }

    /// a_macro_you_turned_off_never_alerts stops the macro, then closes
    /// Roblox and loses its game: none may alert, since each alert's fix
    /// would start the macro again.
    #[test]
    fn a_macro_you_turned_off_never_alerts() {
        let start = Instant::now();
        let off = Snapshot {
            off_by_you: true,
            ..running()
        };
        let cases = [
            Snapshot { macro_running: false, ..off },
            Snapshot { roblox_running: false, ..off },
            Snapshot { disconnected: true, ..off },
        ];
        for now_seen in cases {
            let mut watcher = Watcher::default();
            for (after, seen) in [(0, running()), (2, now_seen), (400, now_seen)] {
                let alerts = watcher.observe("bot1", seen, start + Duration::from_secs(after));
                assert!(alerts.is_empty(), "{alerts:?}");
            }
        }
    }

    /// fixes_follow_defaults_and_choices checks "Fix it": on by default for
    /// what Queenbee can fix but a full memory, never for what it can't,
    /// and a choice back to the default leaves the settings file unchanged.
    #[test]
    fn fixes_follow_defaults_and_choices() {
        let mut settings = AlertSettings::default();
        assert!(Kind::RobloxDisconnected.fixes(&settings));
        assert!(Kind::SessionClosed.fixes(&settings));
        assert!(!Kind::MemoryHigh.fixes(&settings));
        assert!(!Kind::NotAnswering.fixes(&settings));
        Kind::RobloxDisconnected.set_fix(&mut settings, false);
        assert!(!Kind::RobloxDisconnected.fixes(&settings));
        Kind::RobloxDisconnected.set_fix(&mut settings, true);
        assert!(settings.fixes.is_empty());
        Kind::MemoryHigh.set_fix(&mut settings, true);
        assert!(Kind::MemoryHigh.fixes(&settings));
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
