//! sessions.rs lists the Windows sessions open on this PC (what `qwinsta`
//! shows) and tells, for each account, whether a Remote Desktop window is
//! connected to its session. The window polls it every 2 seconds to show
//! each bee's state, and `admin.rs` uses it to refuse renaming a signed-in
//! account and to sign a session out before deleting its account. Sessions
//! without a signed-in user (listeners, an empty console) are left out.

use std::collections::HashMap;

use windows::Win32::System::RemoteDesktop::{
    WTS_CURRENT_SERVER_HANDLE, WTS_SESSION_INFOW, WTSActive, WTSDisconnected,
    WTSEnumerateSessionsW, WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName,
};
use windows::core::PWSTR;

/// SessionState tells whether a bee's open Windows session is on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    /// Open and shown in a Remote Desktop window: the macro can see the game.
    Connected,
    /// Open but no window shows it: programs keep running but can't draw,
    /// so pixel-reading macros are blind.
    Disconnected,
}

/// Session is one open Windows session that belongs to a signed-in account.
#[derive(Debug, Clone, Copy)]
pub struct Session {
    pub id: u32,             // Windows session id (as in `qwinsta`)
    pub state: SessionState, // connected to a window or not
}

/// list returns the open sessions, keyed by account name in lowercase, so
/// callers look a bee up with its lowercased Windows user name. When Windows
/// refuses to enumerate the sessions, the map is empty, the same answer as
/// "no bee session open".
pub fn list() -> HashMap<String, Session> {
    list_after(&HashMap::new())
}

/// list_after is `list` for a caller that polls: what Windows refuses to say
/// for a moment, as it can while a session signs out, is taken from
/// `before`, so an open session never looks closed because of it.
pub fn list_after(before: &HashMap<String, Session>) -> HashMap<String, Session> {
    let mut sessions = HashMap::new();
    let mut infos: *mut WTS_SESSION_INFOW = std::ptr::null_mut();
    let mut count = 0u32;

    // SAFETY: on success Windows allocates `count` entries at `infos`, freed
    // with WTSFreeMemory; every user-name buffer is freed the same way.
    unsafe {
        if WTSEnumerateSessionsW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            0,
            1,
            &mut infos,
            &mut count,
        )
        .is_err()
        {
            return before.clone();
        }
        for info in std::slice::from_raw_parts(infos, count as usize) {
            let state = if info.State == WTSActive {
                SessionState::Connected
            } else if info.State == WTSDisconnected {
                SessionState::Disconnected
            } else {
                continue; // listening ports, console without user…
            };
            let mut name = PWSTR::null();
            let mut bytes = 0u32;
            if WTSQuerySessionInformationW(
                Some(WTS_CURRENT_SERVER_HANDLE),
                info.SessionId,
                WTSUserName,
                &mut name,
                &mut bytes,
            )
            .is_ok()
            {
                // The name is copied into a Rust String first, then Windows'
                // buffer is freed right away, so no buffer leaks per session.
                let user = name.to_string().unwrap_or_default().to_lowercase();
                WTSFreeMemory(name.0.cast());
                if !user.is_empty() {
                    sessions.insert(
                        user,
                        Session {
                            id: info.SessionId,
                            state,
                        },
                    );
                }
            } else if let Some((user, _)) = before.iter().find(|(_, s)| s.id == info.SessionId) {
                sessions.insert(
                    user.clone(),
                    Session {
                        id: info.SessionId,
                        state,
                    },
                );
            }
        }
        WTSFreeMemory(infos.cast());
    }
    sessions
}
