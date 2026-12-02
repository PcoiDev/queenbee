//! Detection and installation of RDPWrapKit.
//!
//! Windows Home doesn't allow several simultaneous RDP sessions. RDPWrapKit
//! (https://github.com/cpdx4/RDPWrapKit) installs TermWrap, which patches the
//! Remote Desktop service (TermService) to allow it.
//!
//! Detection uses the same rule as RDPWrapKit's own installer
//! (`IsTermWrapInstalled` in RDPWrapKit.iss):
//! - `TermWrap.dll` and `Zydis.dll` exist in `C:\Program Files\RDPWrapKit`;
//! - the `ServiceDll` of TermService points to `TermWrap.dll`.
//!
//! We also check that the TermService service is running.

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

const TERMSERVICE_PARAMS: &str = r"SYSTEM\CurrentControlSet\Services\TermService\Parameters";
const RDP_TCP: &str = r"SYSTEM\CurrentControlSet\Control\Terminal Server\WinStations\RDP-Tcp";
/// Port used by RDP when nothing else is configured.
pub const DEFAULT_RDP_PORT: u16 = 3389;

// ---------------------------------------------------------------------------
// Detection
// ---------------------------------------------------------------------------

/// Result of the RDPWrapKit check.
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
    /// RDP port (RDPWrapKit's installer lets you change it).
    pub rdp_port: u16,
}

impl Status {
    /// TermWrap is installed (files + registry), as RDPWrapKit itself checks it.
    pub fn is_installed(&self) -> bool {
        self.files_present && self.service_dll_ok
    }

    /// Installed AND the service is running: sessions can be opened.
    pub fn is_ready(&self) -> bool {
        self.is_installed() && self.service_running == Some(true)
    }

    /// Detailed explanation, for a tooltip.
    pub fn details(&self) -> String {
        let yes_no = |ok: bool| if ok { "oui" } else { "non" };
        format!(
            "Fichiers TermWrap présents : {}\nServiceDll : {}\nService TermService démarré : {}\nPort RDP : {}",
            yes_no(self.files_present),
            self.service_dll.as_deref().unwrap_or("(introuvable)"),
            match self.service_running {
                Some(running) => yes_no(running),
                None => "inconnu",
            },
            self.rdp_port,
        )
    }
}

/// Folder where RDPWrapKit installs TermWrap: `C:\Program Files\RDPWrapKit`.
fn install_dir() -> PathBuf {
    // `ProgramW6432` always points to the 64-bit "Program Files" folder.
    let program_files = std::env::var_os("ProgramW6432")
        .or_else(|| std::env::var_os("ProgramFiles"))
        .unwrap_or_else(|| r"C:\Program Files".into());
    PathBuf::from(program_files).join("RDPWrapKit")
}

/// Checks the RDPWrapKit installation. Quick, no admin rights needed.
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

/// Asks the Service Control Manager whether TermService is running.
fn termservice_running() -> windows::core::Result<bool> {
    // SAFETY: handles are checked by `?` and closed before returning.
    unsafe {
        // Read-only rights: no admin needed.
        let manager = OpenSCManagerW(None, None, SC_MANAGER_CONNECT)?;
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

/// Part of the GitHub API answer we need (the rest is ignored).
#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    /// Fingerprint computed by GitHub, e.g. "sha256:1d09b4…".
    digest: Option<String>,
}

/// Steps reported to the interface while installing.
pub enum InstallEvent {
    Step(String),
    Finished(Result<String, String>),
}

/// HTTP client using Windows' own TLS (SChannel), so it trusts exactly the
/// same certificates as the rest of the system.
fn http_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .build(),
        )
        .build()
        .into()
}

/// Full installation: download, verify, run the installer as admin.
/// Blocking: run it in a background thread. `report` receives the progress.
pub fn download_and_install(report: impl Fn(InstallEvent)) {
    let result = (|| -> anyhow::Result<String> {
        let agent = http_agent();

        report(InstallEvent::Step(
            "Recherche de la dernière version…".into(),
        ));
        let release = fetch_latest_release(&agent)?;

        report(InstallEvent::Step(format!(
            "Téléchargement de RDPWrapKit {}…",
            release.tag
        )));
        let dir = std::env::temp_dir().join("Queenbee");
        std::fs::create_dir_all(&dir)?;
        let setup = dir.join(format!("RDPWrapKit-Setup-{}.exe", release.tag));
        download_verified(&agent, &release.url, &release.sha256, &setup)?;

        report(InstallEvent::Step(
            "Installeur lancé : accepte la demande d'administrateur, puis suis l'installeur."
                .into(),
        ));
        let exit_code = crate::shell::run_elevated_and_wait(&setup)?;
        let _ = std::fs::remove_file(&setup);

        // Inno Setup returns 0 on success, something else if cancelled or failed.
        if exit_code != 0 {
            bail!("l'installeur s'est terminé avec le code {exit_code} (annulé ou échoué)");
        }
        Ok(format!("RDPWrapKit {} installé.", release.tag))
    })();

    report(InstallEvent::Finished(result.map_err(|e| format!("{e:#}"))));
}

/// What we need to know about the latest release.
struct Release {
    tag: String,
    url: String,
    /// Expected SHA-256 of the installer, in hexadecimal.
    sha256: String,
}

/// Asks GitHub for the latest release and its installer.
fn fetch_latest_release(agent: &ureq::Agent) -> anyhow::Result<Release> {
    let release: GithubRelease = agent
        .get(LATEST_RELEASE_API)
        .header("User-Agent", "Queenbee")
        .header("Accept", "application/vnd.github+json")
        .call()
        .context("impossible de contacter GitHub")?
        .body_mut()
        .read_json()
        .context("réponse de GitHub illisible")?;

    let asset = release
        .assets
        .into_iter()
        .find(|asset| asset.name == SETUP_ASSET_NAME)
        .with_context(|| {
            format!(
                "{SETUP_ASSET_NAME} absent de la version {}",
                release.tag_name
            )
        })?;
    // Without a fingerprint we can't check the file: refuse.
    let sha256 = asset
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .context("GitHub ne donne pas d'empreinte SHA-256 : installation refusée")?
        .to_owned();

    Ok(Release {
        tag: release.tag_name,
        url: asset.browser_download_url,
        sha256,
    })
}

/// Downloads `url` into `dest`, computing its SHA-256 on the fly. The file only
/// gets its final name if the fingerprint matches `expected_hex`.
fn download_verified(
    agent: &ureq::Agent,
    url: &str,
    expected_hex: &str,
    dest: &Path,
) -> anyhow::Result<()> {
    let mut response = agent
        .get(url)
        .header("User-Agent", "Queenbee")
        .call()
        .context("téléchargement impossible")?;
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
        let read = reader
            .read(&mut buffer)
            .context("téléchargement interrompu")?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        file.write_all(&buffer[..read])?;
    }
    drop(file);

    let actual = to_hex(&hasher.finalize());
    if !actual.eq_ignore_ascii_case(expected_hex) {
        let _ = std::fs::remove_file(&partial);
        bail!(
            "empreinte SHA-256 incorrecte : fichier rejeté (attendu {expected_hex}, reçu {actual})"
        );
    }
    std::fs::rename(&partial, dest)?;
    Ok(())
}

/// Bytes -> lowercase hexadecimal text.
fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_hex_of_known_value() {
        // Reference value: SHA-256 of "abc".
        assert_eq!(
            to_hex(&Sha256::digest(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    /// Really downloads the latest installer and checks its fingerprint,
    /// without running it. Needs Internet: `cargo test -- --ignored`.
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

    #[test]
    fn check_does_not_panic() {
        // Just makes sure the detection runs on this machine.
        let status = check();
        assert!(!status.details().is_empty());
    }
}
