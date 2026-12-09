//! startup.rs opens Queenbee when you sign in to Windows (Settings > General >
//! Open at Windows startup). It is one value, "Queenbee", in the current
//! account's `Run` key, which needs no admin rights. Task Manager's Startup
//! apps list shows it; turning it off there leaves the value but marks it
//! in `APPROVED_KEY`, which `is_on` reads too, so the switch here follows.
//! The command carries `--startup`, so the window can
//! tell a startup launch from one you made (`app::run`): only a startup
//! launch opens minimized and catches up with the schedule.
//!
//! The uninstaller deletes the value (`installer/queenbee.iss`).

use windows::Win32::System::Registry::HKEY_CURRENT_USER;

use crate::registry;

/// RUN_KEY lists the programs Windows starts when this account signs in.
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// APPROVED_KEY holds what Task Manager and Settings > Apps > Startup set
/// for each `RUN_KEY` entry: a value whose first byte is odd (3) is turned
/// off; a missing one, or an even first byte (2), is on.
const APPROVED_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

/// VALUE is Queenbee's entry in `RUN_KEY`.
const VALUE: &str = "Queenbee";

/// ARG marks a launch by Windows at sign-in.
pub const ARG: &str = "--startup";

/// is_on reports whether Windows opens Queenbee at sign-in: the entry is
/// there and Task Manager didn't turn it off.
pub fn is_on() -> bool {
    let turned_off = registry::read_binary(HKEY_CURRENT_USER, APPROVED_KEY, VALUE)
        .is_some_and(|data| data.first().is_some_and(|byte| byte & 1 == 1));
    registry::read_string(HKEY_CURRENT_USER, RUN_KEY, VALUE).is_some() && !turned_off
}

/// set turns the startup entry on, pointing at this queenbee.exe, or off.
/// Turning it on also forgets Task Manager's "off" mark; turning off an
/// entry that isn't there is not an error.
pub fn set(on: bool) -> anyhow::Result<()> {
    if on {
        registry::write_string(HKEY_CURRENT_USER, RUN_KEY, VALUE, &command()?)?;
    } else if registry::read_string(HKEY_CURRENT_USER, RUN_KEY, VALUE).is_some() {
        registry::delete_value(HKEY_CURRENT_USER, RUN_KEY, VALUE)?;
    }
    // Missing in both cases is fine: on is the default, and off has no entry.
    let _ = registry::delete_value(HKEY_CURRENT_USER, APPROVED_KEY, VALUE);
    Ok(())
}

/// refresh points an existing entry at this queenbee.exe, in case Queenbee
/// moved since it was turned on. Debug builds leave it alone, so running a
/// build from `target` never takes the place of the installed copy.
pub fn refresh() {
    if cfg!(debug_assertions) {
        return;
    }
    if let Some(saved) = registry::read_string(HKEY_CURRENT_USER, RUN_KEY, VALUE)
        && let Ok(command) = command()
        && saved != command
    {
        let _ = registry::write_string(HKEY_CURRENT_USER, RUN_KEY, VALUE, &command);
    }
}

/// command returns the startup command: this queenbee.exe, quoted because
/// its path may hold spaces, then `ARG`.
fn command() -> anyhow::Result<String> {
    let exe = std::env::current_exe()?;
    Ok(format!("\"{}\" {ARG}", exe.display()))
}
