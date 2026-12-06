//! rdpwrapkit.rs detects RDPWrapKit and installs it: it downloads the
//! latest release from GitHub, checks its SHA-256 fingerprint and runs the
//! installer as administrator. Windows Home doesn't allow several
//! simultaneous RDP sessions. RDPWrapKit (https://github.com/cpdx4/RDPWrapKit)
//! installs TermWrap, which patches the Remote Desktop service (TermService)
//! to allow it.
//!
//! Detection uses the same rule as RDPWrapKit's own installer
//! (`IsTermWrapInstalled` in RDPWrapKit.iss):
//! - `TermWrap.dll` and `Zydis.dll` exist in `C:\Program Files\RDPWrapKit`;
//! - the `ServiceDll` of TermService points to `TermWrap.dll`.
//!
//! Queenbee also checks that the TermService service is running, and reads
//! the RDP port, which the bees' `.rdp` files need. The installer is only
//! run when GitHub gives a fingerprint for it and the downloaded bytes
//! match it; a file that fails the check is deleted before it gets the
//! installer's name.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_MANAGER_CONNECT,
    SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS,
};
use windows::core::w;

use crate::registry;

/// Project page, shown to the user.
pub const PROJECT_URL: &str = "https://github.com/cpdx4/RDPWrapKit";
/// GitHub API: description of the latest published release.
const LATEST_RELEASE_API: &str = "https://api.github.com/repos/cpdx4/RDPWrapKit/releases/latest";
/// Name of the installer file in each release.
const SETUP_ASSET_NAME: &str = "RDPWrapKit-Setup.exe";
/// Safety limit for the download (the installer is about 4 MB).
const MAX_DOWNLOAD_BYTES: u64 = 64 * 1024 * 1024;

/// Registry keys under HKEY_LOCAL_MACHINE read by `check`: TermService's
/// `ServiceDll` (which DLL runs the service) and RDP-Tcp's `PortNumber`.
const TERMSERVICE_PARAMS: &str = r"SYSTEM\CurrentControlSet\Services\TermService\Parameters";
const RDP_TCP: &str = r"SYSTEM\CurrentControlSet\Control\Terminal Server\WinStations\RDP-Tcp";
/// Port used by RDP when nothing else is configured; `.rdp` files leave it
/// out of the address.
pub const DEFAULT_RDP_PORT: u16 = 3389;

// ---------------------------------------------------------------------------
// Detection
// ---------------------------------------------------------------------------

/// Status is the result of the RDPWrapKit check, shown in the window and
/// used for the RDP port of every session it opens.
#[derive(Debug, Clone)]
pub struct Status {
    /// TermWrap.dll and Zydis.dll are in the install folder.
    pub files_present: bool,
    /// Current value of TermService's ServiceDll (for display).
    pub service_dll: Option<String>,
    /// ServiceDll points to TermWrap.dll.
    pub service_dll_ok: bool,
    /// The TermService service is running (`None` = could not ask).
    pub service_running: Option<bool>,
    /// RDP port (RDPWrapKit's installer lets you change it). `DEFAULT_RDP_PORT`
    /// when the registry has none or a value that doesn't fit in 16 bits.
    pub rdp_port: u16,
}

impl Status {
    /// is_installed reports whether TermWrap is installed (files + registry),
    /// as RDPWrapKit itself checks it.
    pub fn is_installed(&self) -> bool {
        self.files_present && self.service_dll_ok
    }

    /// is_ready reports whether TermWrap is installed AND the service is
    /// running, so sessions can be opened. An unknown service state counts
    /// as not ready.
    pub fn is_ready(&self) -> bool {
        self.is_installed() && self.service_running == Some(true)
    }

    /// details returns a multi-line explanation of each check, for a tooltip.
    pub fn details(&self) -> String {
        let yes_no = |ok: bool| if ok { "yes" } else { "no" };
        format!(
            "TermWrap files present: {}\nServiceDll: {}\nTermService running: {}\nRDP port: {}",
            yes_no(self.files_present),
            self.service_dll.as_deref().unwrap_or("(not found)"),
            match self.service_running {
                Some(running) => yes_no(running),
                None => "unknown",
            },
            self.rdp_port,
        )
    }
}

/// install_dir returns the folder where RDPWrapKit installs TermWrap:
/// `C:\Program Files\RDPWrapKit` on a usual system.
fn install_dir() -> PathBuf {
    // `ProgramW6432` always points to the 64-bit "Program Files" folder.
    let program_files = std::env::var_os("ProgramW6432")
        .or_else(|| std::env::var_os("ProgramFiles"))
        .unwrap_or_else(|| r"C:\Program Files".into());
    PathBuf::from(program_files).join("RDPWrapKit")
}

/// check inspects the RDPWrapKit installation and returns its `Status`. It
/// is quick, needs no admin rights and never fails: anything it cannot read
/// shows up as "no" or "unknown" in the result. The window runs it at
/// start, on Refresh and after an install.
pub fn check() -> Status {
    let dir = install_dir();
    let files_present = dir.join("TermWrap.dll").is_file() && dir.join("Zydis.dll").is_file();

    let service_dll = registry::read_string(HKEY_LOCAL_MACHINE, TERMSERVICE_PARAMS, "ServiceDll");
    let service_dll_ok = service_dll
        .as_deref()
        .is_some_and(|dll| dll.to_lowercase().contains("termwrap.dll"));

    let rdp_port = registry::read_dword(HKEY_LOCAL_MACHINE, RDP_TCP, "PortNumber")
        .and_then(|port| u16::try_from(port).ok())
        .unwrap_or(DEFAULT_RDP_PORT);

    Status {
        files_present,
        service_dll,
        service_dll_ok,
        service_running: termservice_running().ok(),
        rdp_port,
    }
}

/// termservice_running asks the Service Control Manager whether TermService
/// is running. It returns an error when the manager or the service cannot
/// be opened or queried; `check` turns that into "unknown".
fn termservice_running() -> windows::core::Result<bool> {
    // SAFETY: handles are checked by `?` and closed before returning.
    unsafe {
        // Read-only rights: no admin needed.
        let manager = OpenSCManagerW(None, None, SC_MANAGER_CONNECT)?;
        // Not `?` here: the manager handle must still be closed below when
        // the service cannot be opened.
        let service = OpenServiceW(manager, w!("TermService"), SERVICE_QUERY_STATUS);
        let result = service.and_then(|service| {
            let mut status = SERVICE_STATUS::default();
            let query = QueryServiceStatus(service, &mut status);
            let _ = CloseServiceHandle(service);
            query.map(|()| status.dwCurrentState == SERVICE_RUNNING)
        });
        let _ = CloseServiceHandle(manager);
        result
    }
}

// ---------------------------------------------------------------------------
// Installation
// ---------------------------------------------------------------------------

/// GithubRelease is the part of GitHub's "latest release" answer we need
/// (the rest is ignored).
#[derive(Deserialize)]
pub struct GithubRelease {
    pub tag_name: String,         // release's version tag, shown to the user
    pub assets: Vec<GithubAsset>, // files attached to the release
}

/// GithubAsset is one file attached to a release, as GitHub describes it.
#[derive(Deserialize)]
pub struct GithubAsset {
    pub name: String,                 // file name, compared with SETUP_ASSET_NAME
    pub browser_download_url: String, // direct download address
    /// Fingerprint computed by GitHub, e.g. "sha256:1d09b4…". `None` when
    /// GitHub gives none, and the installation is then refused.
    pub digest: Option<String>,
}

/// InstallEvent is what `download_and_install` reports to the interface:
/// `Step` carries the text of each new step, and `Finished` comes once at
/// the end with a success message or the error text.
pub enum InstallEvent {
    Step(String),
    Finished(Result<String, String>),
}

/// http_agent returns an HTTP client using Windows' own TLS (SChannel), so
/// it trusts exactly the same certificates as the rest of the system. The
/// agent also uses it to download the Roblox installer.
pub fn http_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                // ureq's default (WebPki) turns off Windows' trusted roots
                // and only accepts its own bundled list, which SChannel
                // rejects for some sites, Discord among them ("unable to
                // find any user-specified roots"). Use the system store.
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

/// download_and_install runs the full installation: find the latest
/// release, download and verify its installer, then run it as admin. It
/// blocks until the installer ends, so run it in a background thread.
///
/// `report` receives a `Step` before each phase and exactly one `Finished`
/// at the end, also on errors; nothing is returned. A nonzero installer
/// exit code (cancelled or failed) is reported as an error. The downloaded
/// installer is deleted after it ran, but stays in the temporary folder
/// when the UAC prompt is refused.
pub fn download_and_install(report: impl Fn(InstallEvent)) {
    let result = (|| -> anyhow::Result<String> {
        let agent = http_agent();

        report(InstallEvent::Step("Looking for the latest version…".into()));
        let release = fetch_latest_release(&agent)?;

        report(InstallEvent::Step(format!(
            "Downloading RDPWrapKit {}…",
            release.tag
        )));
        let dir = std::env::temp_dir().join("Queenbee");
        std::fs::create_dir_all(&dir)?;
        let setup = dir.join(format!("RDPWrapKit-Setup-{}.exe", release.tag));
        download_verified(&agent, &release.url, &release.sha256, &setup)?;

        report(InstallEvent::Step(
            "Installer started: accept the administrator prompt, then follow the installer.".into(),
        ));
        let exit_code = crate::shell::run_elevated_and_wait(&setup, "")?;
        let _ = std::fs::remove_file(&setup);

        // Inno Setup returns 0 on success, something else if cancelled or failed.
        if exit_code != 0 {
            bail!("the installer exited with code {exit_code} (cancelled or failed)");
        }
        Ok(format!("RDPWrapKit {} installed.", release.tag))
    })();

    report(InstallEvent::Finished(result.map_err(|e| format!("{e:#}"))));
}

/// Release is what the installation needs to know about the latest release.
struct Release {
    tag: String, // version tag, used in messages and the file name
    url: String, // download address of the installer
    /// Expected SHA-256 of the installer, in hexadecimal.
    sha256: String,
}

/// fetch_latest_release asks GitHub for the latest release and returns its
/// installer's address and fingerprint. It fails when GitHub cannot be
/// reached, answers something unreadable, has no `SETUP_ASSET_NAME` in the
/// release, or gives no SHA-256 fingerprint for it.
fn fetch_latest_release(agent: &ureq::Agent) -> anyhow::Result<Release> {
    let release: GithubRelease = agent
        .get(LATEST_RELEASE_API)
        .header("User-Agent", "Queenbee")
        .header("Accept", "application/vnd.github+json")
        .call()
        .context("cannot reach GitHub")?
        .body_mut()
        .read_json()
        .context("unreadable answer from GitHub")?;

    let asset = release
        .assets
        .into_iter()
        .find(|asset| asset.name == SETUP_ASSET_NAME)
        .with_context(|| {
            format!(
                "{SETUP_ASSET_NAME} missing from release {}",
                release.tag_name
            )
        })?;
    // Without a fingerprint we can't check the file: refuse.
    let sha256 = asset
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .context("GitHub gives no SHA-256 fingerprint: installation refused")?
        .to_owned();

    Ok(Release {
        tag: release.tag_name,
        url: asset.browser_download_url,
        sha256,
    })
}

/// download_verified downloads `url` into `dest`, computing its SHA-256 on
/// the fly. The file only gets its final name if the fingerprint matches
/// `expected_hex` (in any letter case), replacing an older `dest`.
///
/// A wrong fingerprint deletes the partial file and returns an error. A
/// download that fails midway, or goes over `MAX_DOWNLOAD_BYTES`, also
/// returns an error but leaves the `.part` file behind; the next attempt
/// overwrites it.
pub fn download_verified(
    agent: &ureq::Agent,
    url: &str,
    expected_hex: &str,
    dest: &Path,
) -> anyhow::Result<()> {
    let mut response = agent
        .get(url)
        .header("User-Agent", "Queenbee")
        .call()
        .context("download failed")?;
    let mut reader = response
        .body_mut()
        .with_config()
        .limit(MAX_DOWNLOAD_BYTES)
        .reader();

    // Write to a ".part" file first: a half-downloaded or tampered file
    // must never be mistaken for the real installer.
    let partial = dest.with_extension("part");
    let mut file = std::fs::File::create(&partial)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer).context("download interrupted")?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        file.write_all(&buffer[..read])?;
    }
    // Close the file before renaming or deleting it: Windows refuses both
    // on a file that is still open.
    drop(file);

    let actual = to_hex(&hasher.finalize());
    if !actual.eq_ignore_ascii_case(expected_hex) {
        let _ = std::fs::remove_file(&partial);
        bail!("wrong SHA-256 fingerprint: file rejected (expected {expected_hex}, got {actual})");
    }
    std::fs::rename(&partial, dest)?;
    Ok(())
}

/// to_hex turns bytes into lowercase hexadecimal text, two digits per byte.
fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// sha256_hex_of_known_value hashes "abc" and compares it with the
    /// published reference value. It protects `to_hex`'s format (lowercase,
    /// two digits per byte), which must match GitHub's fingerprints.
    #[test]
    fn sha256_hex_of_known_value() {
        // Reference value: SHA-256 of "abc".
        assert_eq!(
            to_hex(&Sha256::digest(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    /// downloads_and_verifies_latest_installer really downloads the latest
    /// installer and checks its fingerprint, without running it. It also
    /// checks that a wrong fingerprint is rejected and leaves no file
    /// behind. Needs Internet: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn downloads_and_verifies_latest_installer() {
        let agent = http_agent();
        let release = fetch_latest_release(&agent).unwrap();
        let dest = std::env::temp_dir().join("queenbee-test-RDPWrapKit-Setup.exe");
        download_verified(&agent, &release.url, &release.sha256, &dest).unwrap();
        assert!(std::fs::metadata(&dest).unwrap().len() > 1_000_000);
        std::fs::remove_file(&dest).unwrap();

        // A wrong fingerprint must be rejected and leave no file behind.
        let wrong = "0".repeat(64);
        assert!(download_verified(&agent, &release.url, &wrong, &dest).is_err());
        assert!(!dest.exists() && !dest.with_extension("part").exists());
    }

    /// check_does_not_panic runs the real detection on this machine, with
    /// or without RDPWrapKit installed. It must return a status whose
    /// details text is not empty, without panicking on missing keys.
    #[test]
    fn check_does_not_panic() {
        // Just makes sure the detection runs on this machine.
        let status = check();
        assert!(!status.details().is_empty());
    }
}
