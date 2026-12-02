//! Windows sessions on this PC (what `qwinsta` shows): which account has a
//! session open, and is someone connected to it?

use std::collections::HashMap;

use windows::Win32::System::RemoteDesktop::{
    WTS_CURRENT_SERVER_HANDLE, WTS_SESSION_INFOW, WTSActive, WTSDisconnected,
    WTSEnumerateSessionsW, WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName,
};
use windows::core::PWSTR;

/// State of a bee's Windows session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    /// Open and shown in a Remote Desktop window: the macro can see the game.
    Connected,
    /// Open but no window shows it: programs keep running but can't draw,
    /// so pixel-reading macros are blind.
    Disconnected,
}

#[derive(Debug, Clone, Copy)]
pub struct Session {
    pub id: u32,
    pub state: SessionState,
}

/// Open sessions, by account name in lowercase.
pub fn list() -> HashMap<String, Session> {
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
            return sessions;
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
            }
        }
        WTSFreeMemory(infos.cast());
    }
    sessions
}
