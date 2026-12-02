//! Opening an RDP session with mstsc (phase 1).
//!
//! For each bee we generate a `.rdp` file (the format mstsc uses to remember a
//! connection) in `%APPDATA%\Queenbee\rdp\`, then launch `mstsc.exe` on it.
//! In phase 2 this external window will be replaced by an RDP control
//! embedded in Queenbee, but the settings below will stay the same.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use anyhow::Context;

use crate::config::{Bee, General};
use crate::rdpwrapkit::DEFAULT_RDP_PORT;

/// Builds the content of the `.rdp` file for a bee.
///
/// Each line has the form `name:type:value` (`s` = text, `i` = integer).
pub fn rdp_file_contents(bee: &Bee, port: u16) -> String {
    // The port is only written when it isn't the default one (3389).
    let address = if port == DEFAULT_RDP_PORT {
        bee.host.to_string()
    } else {
        format!("{}:{port}", bee.host)
    };
    let settings = [
        // Where and as whom to connect. The password is NOT here: mstsc reads it
        // from the Credential Manager (target "TERMSRV/<address>").
        format!("full address:s:{address}"),
        format!("username:s:{}", bee.windows_user),
        "prompt for credentials:i:0".into(),
        // The certificate of a loopback connection is self-signed: don't warn.
        "authentication level:i:0".into(),
        "enablecredsspsupport:i:1".into(),
        // Fixed resolution: 1 = windowed (2 would be full screen).
        "screen mode id:i:1".into(),
        format!("desktopwidth:i:{}", bee.width),
        format!("desktopheight:i:{}", bee.height),
        "session bpp:i:32".into(),
        // Resizing the window must NOT change the session resolution,
        // otherwise the macros' pixel detection breaks.
        "dynamic resolution:i:0".into(),
        // Resizing the window scales the image instead.
        "smart sizing:i:1".into(),
        // 100% scaling inside the session (macros expect it).
        "desktopscalefactor:i:100".into(),
        // 2 = play no sound (otherwise you hear every Roblox at the same time).
        "audiomode:i:2".into(),
        // Reconnect automatically after a network glitch.
        "autoreconnection enabled:i:1".into(),
        // Local connection: no need to save bandwidth.
        "connection type:i:6".into(),
        "networkautodetect:i:0".into(),
        "redirectclipboard:i:1".into(),
        // Less work per frame = less lag with many sessions at once:
        // no wallpaper, no font smoothing, no window animations.
        "disable wallpaper:i:1".into(),
        "allow font smoothing:i:0".into(),
        "disable full window drag:i:1".into(),
        "disable menu anims:i:1".into(),
        // Keep drawn images in a cache on disk between connections.
        "bitmapcachepersistenable:i:1".into(),
    ];
    // .rdp files use Windows line endings.
    settings.join("\r\n") + "\r\n"
}

/// Writes the bee's `.rdp` file into `dir` and returns its path.
pub fn write_rdp_file(bee: &Bee, port: u16, dir: &Path) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let path = dir.join(format!("{}.rdp", bee.windows_user));

    // mstsc itself writes .rdp files in UTF-16 LE with a BOM; doing the same
    // avoids any problem with accented user names.
    let mut bytes = vec![0xFF, 0xFE]; // BOM
    bytes.extend(
        rdp_file_contents(bee, port)
            .encode_utf16()
            .flat_map(u16::to_le_bytes),
    );

    std::fs::write(&path, bytes).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(path)
}

/// Path to mstsc.exe: the one from the config, otherwise `%SystemRoot%\System32`.
fn mstsc_path(general: &General) -> PathBuf {
    if let Some(custom) = &general.mstsc_path {
        return custom.clone();
    }
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(system_root)
        .join("System32")
        .join("mstsc.exe")
}

/// Generates the `.rdp` file then launches mstsc. `port` is the RDP port of
/// this machine (see `rdpwrapkit::Status::rdp_port`). The returned `Child` lets
/// the caller know when the mstsc window gets closed.
pub fn launch(bee: &Bee, port: u16, general: &General, rdp_dir: &Path) -> anyhow::Result<Child> {
    let rdp_file = write_rdp_file(bee, port, rdp_dir)?;
    let exe = mstsc_path(general);
    Command::new(&exe)
        .arg(&rdp_file)
        .spawn()
        .with_context(|| format!("cannot start {}", exe.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn rdp_file_has_address_user_and_resolution() {
        let config = Config::from_toml(
            r#"
            [[bees]]
            windows_user = "bot3"
            host = "127.0.0.4"
            width = 1920
            height = 1080
            "#,
        )
        .unwrap();
        let text = rdp_file_contents(&config.bees[0], DEFAULT_RDP_PORT);
        assert!(text.contains("full address:s:127.0.0.4\r\n"));
        assert!(text.contains("username:s:bot3\r\n"));
        assert!(text.contains("desktopwidth:i:1920\r\n"));
        assert!(text.contains("dynamic resolution:i:0\r\n"));
        // Never any password in the file.
        assert!(!text.to_lowercase().contains("password"));

        // A custom port is appended to the address.
        let text = rdp_file_contents(&config.bees[0], 3390);
        assert!(text.contains("full address:s:127.0.0.4:3390\r\n"));
    }
}
