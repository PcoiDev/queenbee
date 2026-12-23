//! macrolog.rs tells the agent whether you turned the macro off yourself, from
//! the log Revolution writes as it runs (`revolution::latest_log_path`) and
//! from when you last used the session (`shared::in_use_at`).
//! A macro you stopped, paused or closed must stay that way: without this it
//! looks like one that crashed, and Queenbee starts it again.
//!
//! Revolution writes "Starting Macro" and "Macro Unpaused" when it runs,
//! "Macro Stopped" and "Macro Paused" when it is stopped or paused, and
//! "Stopping all macro instances before shutdown..." when its window is
//! closed. One that crashes, or that Queenbee ends, writes none of them.
//!
//! It never writes who stopped it, so a stop only counts as yours when you
//! were using the session at that moment (`TurnedOff`). One that comes while
//! nobody is there is a bug's, and Queenbee goes on fixing it.
//!
//! A log grows to tens of MB, so `MacroLog` reads it line by line and only
//! what it gained since its last look.

use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::revolution;

/// MacroState is what the log last said about the macro.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MacroState {
    #[default]
    Unknown, // nothing yet: Revolution is loading, or open and never started
    Running,
    Paused,  // paused in Revolution
    Stopped, // stopped in Revolution, which is still open
    Closed,  // Revolution was closed from its window
}

/// MacroLog follows the log of the Revolution opened at `since`.
pub struct MacroLog {
    since: SystemTime,
    file: Option<PathBuf>, // the log being read
    offset: u64,           // how much of it was read
    state: MacroState,
}

impl MacroLog {
    /// Follows the newest log created after `since`.
    pub fn new(since: SystemTime) -> Self {
        Self {
            since,
            file: None,
            offset: 0,
            state: MacroState::Unknown,
        }
    }

    /// update reads what `user`'s log gained. A log that can't be read leaves
    /// the state as it was; a new one (Revolution restarted) starts it over.
    pub fn update(&mut self, user: &str) {
        let Some(newest) = revolution::latest_log_path(user, self.since) else {
            return;
        };
        if self.file.as_ref() != Some(&newest) {
            self.file = Some(newest.clone());
            self.offset = 0;
            self.state = MacroState::Unknown;
        }
        let _ = read_new_lines(&newest, &mut self.offset, &mut self.state);
    }

    pub fn state(&self) -> MacroState {
        self.state
    }

    /// Reports whether the macro was paused, stopped or closed.
    pub fn turned_off(&self) -> bool {
        matches!(
            self.state,
            MacroState::Paused | MacroState::Stopped | MacroState::Closed
        )
    }
}

/// How long before a stop is seen you may have last used the session: the
/// agent looks at the log every 2 seconds, and Queenbee notes your use about
/// as often.
const USED_BEFORE: Duration = Duration::from_secs(8);
/// How long after a stop is seen the note of your use may still come.
const USED_AFTER: Duration = Duration::from_secs(4);

/// TurnedOff is a macro that was stopped, paused or closed, and whether by
/// you.
#[derive(Debug, Clone, Copy)]
pub struct TurnedOff {
    seen: SystemTime,
    by_you: bool,
}

impl TurnedOff {
    /// A stop seen at `seen`, not known to be yours yet.
    pub fn new(seen: SystemTime) -> Self {
        Self {
            seen,
            by_you: false,
        }
    }

    /// A stop already known to be yours.
    pub fn by_you_at(seen: SystemTime) -> Self {
        Self { seen, by_you: true }
    }

    /// judge makes the stop yours when you `used` the session around it. Using
    /// it later, to see why the macro stands still, doesn't count.
    pub fn judge(&mut self, used: Option<SystemTime>) {
        let near = used
            .is_some_and(|at| at + USED_BEFORE >= self.seen && at <= self.seen + USED_AFTER);
        self.by_you |= near;
    }

    pub fn by_you(&self) -> bool {
        self.by_you
    }

    /// Reports whether it is too early at `now` to say it wasn't you.
    pub fn undecided(&self, now: SystemTime) -> bool {
        !self.by_you && now <= self.seen + USED_AFTER
    }
}

/// read_new_lines follows the whole lines `path` gained after `offset` and
/// moves `offset` past them; a line still being written waits.
fn read_new_lines(path: &Path, offset: &mut u64, state: &mut MacroState) -> std::io::Result<()> {
    let mut file = std::fs::File::open(path)?;
    file.seek(SeekFrom::Start(*offset))?;
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    loop {
        line.clear();
        reader.read_until(b'\n', &mut line)?;
        if line.last() != Some(&b'\n') {
            return Ok(());
        }
        *offset += line.len() as u64;
        if let Some(said) = said(&line) {
            *state = said;
        }
    }
}

/// said returns the state a log line announces, if it does. The whole message
/// is compared, so other lines naming the macro ("Macro startup: …") don't
/// count.
fn said(line: &[u8]) -> Option<MacroState> {
    let line = line.trim_ascii_end();
    let at = line.windows(8).position(|part| part == b"] INFO: ")?;
    match &line[at + 8..] {
        b"Starting Macro" | b"Macro Unpaused" => Some(MacroState::Running),
        b"Macro Paused" => Some(MacroState::Paused),
        b"Macro Stopped" => Some(MacroState::Stopped),
        message if message.starts_with(b"Stopping all macro instances before shutdown") => {
            Some(MacroState::Closed)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// the_log_says_when_it_is_off follows a log as Revolution writes it,
    /// in steps: started, stopped, a half line that waits, started again
    /// (what a crash leaves), then closed.
    #[test]
    fn the_log_says_when_it_is_off() {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!("queenbee-macrolog-{}", std::process::id()));
        let mut file = std::fs::File::create(&path).unwrap();
        let (mut offset, mut state) = (0, MacroState::Unknown);
        let mut after = |text: &str| {
            file.write_all(text.as_bytes()).unwrap();
            read_new_lines(&path, &mut offset, &mut state).unwrap();
            state
        };
        assert_eq!(after("[23:54:41] INFO: Macro Loaded\n"), MacroState::Unknown);
        assert_eq!(after("[23:54:48] INFO: Starting Macro\r\n"), MacroState::Running);
        assert_eq!(
            after("[23:54:48] INFO: Macro startup: starting tools\n"),
            MacroState::Running
        );
        assert_eq!(after("[23:55:00] INFO: Macro Paused\n"), MacroState::Paused);
        assert_eq!(after("[23:55:09] INFO: Macro Unpaused\n"), MacroState::Running);
        assert_eq!(after("[23:56:00] INFO: Macro Sto"), MacroState::Running);
        assert_eq!(after("pped\n"), MacroState::Stopped);
        assert_eq!(after("[23:57:00] INFO: Starting Macro\n"), MacroState::Running);
        assert_eq!(
            after("[23:58:00] INFO: Stopping all macro instances before shutdown...\n"),
            MacroState::Closed
        );
        let _ = std::fs::remove_file(&path);
    }

    /// only_a_stop_while_you_are_there_is_yours checks a stop with nobody in
    /// the session, before, around and long after it, and that one found to
    /// be yours stays so.
    #[test]
    fn only_a_stop_while_you_are_there_is_yours() {
        let seen = SystemTime::now();
        let secs = Duration::from_secs;
        let yours = |used: Option<SystemTime>| {
            let mut off = TurnedOff::new(seen);
            off.judge(used);
            off.by_you()
        };
        assert!(!yours(None));
        assert!(!yours(Some(seen - secs(60))));
        assert!(yours(Some(seen - secs(3))));
        assert!(yours(Some(seen + secs(2))));
        assert!(!yours(Some(seen + secs(60))));

        let mut off = TurnedOff::new(seen);
        assert!(off.undecided(seen) && !off.undecided(seen + secs(5)));
        off.judge(Some(seen));
        off.judge(Some(seen + secs(600)));
        assert!(off.by_you() && !off.undecided(seen));
    }
}
