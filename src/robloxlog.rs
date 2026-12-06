//! robloxlog.rs tells the agent when Roblox lost the game server in its
//! session (error 277, kicked, server shut down…), by reading the log Roblox
//! writes as it plays, in `%LOCALAPPDATA%\Roblox\logs`. The game then shows
//! its "Disconnected" box and farms nothing until someone rejoins.
//!
//! Roblox writes one log per launch, named `…_Player_…_last.log`, and in it
//! a line `[FLog::Network] Lost connection with reason : <reason>` when it
//! loses the server. Leaving a game yourself writes the same line with the
//! reason "Client initiated disconnect", which doesn't count. Joining a game
//! writes `! Joining game`, which ends the disconnection (Revolution
//! rejoined, or a teleport).
//!
//! `DisconnectWatch` reads only what the log gained since its last look, so
//! a long session's log is never read again from the start; a new log (a new
//! Roblox) starts the reading over.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// The line Roblox writes when it loses the game server.
const LOST: &str = "Lost connection with reason";
/// The reason of a game you left yourself.
const LEFT: &str = "Client initiated disconnect";
/// The line Roblox writes when it joins a game.
const JOINING: &str = "! Joining game";

/// DisconnectWatch follows the current Roblox log of this session.
#[derive(Default)]
pub struct DisconnectWatch {
    file: Option<PathBuf>,  // the log being read
    offset: u64,            // how much of it was read
    reason: Option<String>, // why Roblox is disconnected, if it is
}

impl DisconnectWatch {
    /// update reads what the newest Roblox log gained and returns why Roblox
    /// is disconnected from its game, or `None` while it plays (or doesn't
    /// run: `roblox_running` false forgets everything). A log that can't be
    /// read leaves the answer as it was.
    pub fn update(&mut self, roblox_running: bool) -> Option<String> {
        if !roblox_running {
            *self = Self::default();
            return None;
        }
        let Some(newest) = newest_log(&logs_dir()) else {
            return self.reason.clone();
        };
        if self.file.as_ref() != Some(&newest) {
            // A new Roblox: its log starts afresh.
            *self = Self {
                file: Some(newest.clone()),
                ..Self::default()
            };
        }
        if let Ok(added) = read_from(&newest, &mut self.offset) {
            scan(&added, &mut self.reason);
        }
        self.reason.clone()
    }
}

/// logs_dir returns `%LOCALAPPDATA%\Roblox\logs` of this account.
fn logs_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
        .join("Roblox")
        .join("logs")
}

/// newest_log returns the Roblox player log in `dir` written last, `None`
/// when there is none (Roblox Studio's logs are left out).
fn newest_log(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|entry| {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            name.contains("_player_") && name.ends_with(".log")
        })
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, path)| path)
}

/// read_from returns the whole lines `path` gained after `offset` and moves
/// `offset` past them; a line still being written waits for the next look.
/// A file shorter than `offset` (replaced) is read from its start.
fn read_from(path: &Path, offset: &mut u64) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    if file.metadata()?.len() < *offset {
        *offset = 0;
    }
    file.seek(SeekFrom::Start(*offset))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let whole = bytes.iter().rposition(|&byte| byte == b'\n').map_or(0, |end| end + 1);
    *offset += whole as u64;
    Ok(String::from_utf8_lossy(&bytes[..whole]).into_owned())
}

/// scan follows `text`, lines of a Roblox log in order, and leaves in
/// `reason` why Roblox is disconnected after them, or `None` if it plays.
fn scan(text: &str, reason: &mut Option<String>) {
    for line in text.lines() {
        if let Some(at) = line.find(LOST) {
            let said = line[at + LOST.len()..]
                .trim_start_matches([' ', ':'])
                .trim();
            if !said.contains(LEFT) {
                *reason = Some(if said.is_empty() {
                    "no reason given".to_owned()
                } else {
                    said.to_owned()
                });
            }
        } else if line.contains(JOINING) {
            *reason = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// disconnections_come_and_go reads lines as Roblox writes them: a lost
    /// connection sets the reason, leaving a game yourself doesn't, and
    /// joining a game clears it.
    #[test]
    fn disconnections_come_and_go() {
        let mut reason = None;
        scan(
            "2026-12-05T00:23:50.272Z,200.27,a278,7,Warning [FLog::Network] Lost connection with reason : Client initiated disconnect\n",
            &mut reason,
        );
        assert_eq!(reason, None);
        scan(
            "2026-12-06T02:10:00.000Z,9000.1,a278,7,Warning [FLog::Network] Lost connection with reason : Lost connection to the game server, please reconnect (Error Code: 277)\n",
            &mut reason,
        );
        assert_eq!(
            reason.as_deref(),
            Some("Lost connection to the game server, please reconnect (Error Code: 277)")
        );
        scan(
            "2026-12-06T02:11:00.000Z,9060.1,6e4,6 [FLog::Output] ! Joining game '96a44e06' place 1537690962 at 10.0.0.1\n",
            &mut reason,
        );
        assert_eq!(reason, None);
    }

    /// reads_only_whole_new_lines appends to a log in two steps, the first
    /// ending mid-line: the half line waits, and nothing is read twice.
    #[test]
    fn reads_only_whole_new_lines() {
        let dir = std::env::temp_dir().join(format!("queenbee-robloxlog-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("0.1_Player_ABC_last.log");
        std::fs::write(&path, "one\ntw").unwrap();
        let mut offset = 0;
        assert_eq!(read_from(&path, &mut offset).unwrap(), "one\n");
        std::fs::write(&path, "one\ntwo\nthree\n").unwrap();
        assert_eq!(read_from(&path, &mut offset).unwrap(), "two\nthree\n");
        assert_eq!(read_from(&path, &mut offset).unwrap(), "");
        assert_eq!(newest_log(&dir), Some(path));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
