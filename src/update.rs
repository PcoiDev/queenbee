//! update.rs finds out whether a newer Queenbee was released, and downloads
//! its setup. `app.rs` asks GitHub at start and every `CHECK_EVERY`, in a
//! background thread (`check`), and shows the answer in Settings > General.
//! Install downloads the setup (`download`), checks it against the SHA-256
//! fingerprint GitHub computed for it, starts it and closes Queenbee: the
//! setup replaces queenbee.exe, opens the new one (`ARG`) and keeps the
//! settings. The sessions go on meanwhile, and their agents then give their
//! place to the new version's (`handover.rs`).
//!
//! The running version is `VERSION`: the release tag that the release
//! workflow passes as `QUEENBEE_VERSION` when it builds, or Cargo.toml's
//! version for a build by hand.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context;

use crate::rdpwrapkit::{self, GithubRelease};

/// VERSION is this Queenbee's version, such as "0.2.0".
pub const VERSION: &str = match option_env!("QUEENBEE_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

/// ARG tells Queenbee that the setup opens it after an update
/// (`installer/queenbee.iss`).
pub const ARG: &str = "--updated";

/// How often Queenbee asks GitHub again while it stays open.
pub const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// How soon Queenbee asks again after a look that failed.
pub const RETRY_AFTER: Duration = Duration::from_secs(5 * 60);

/// GitHub's description of Queenbee's latest published release (drafts and
/// pre-releases are left out by GitHub).
const LATEST_RELEASE_API: &str = "https://api.github.com/repos/PcoiDev/queenbee/releases/latest";

/// Release is a newer Queenbee, ready to download.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String, // "0.3.0", without the tag's "v"
    pub page: String,    // its release notes on GitHub
    setup_url: String,   // its Queenbee-Setup-<version>.exe
    sha256: String,      // the setup's fingerprint, as GitHub gives it
}

/// check asks GitHub for the latest release and returns it when it is newer
/// than `VERSION` and has a setup with a fingerprint; `None` when this
/// Queenbee is up to date. It blocks for the network: call it on a thread.
pub fn check() -> anyhow::Result<Option<Release>> {
    let release: GithubRelease = rdpwrapkit::http_agent()
        .get(LATEST_RELEASE_API)
        .header("User-Agent", "Queenbee")
        .header("Accept", "application/vnd.github+json")
        .call()
        .context("cannot reach GitHub")?
        .body_mut()
        .read_json()
        .context("unreadable answer from GitHub")?;
    let version = release.tag_name.trim_start_matches('v').to_owned();
    if !newer(&version, VERSION) {
        return Ok(None);
    }
    let asset = release
        .assets
        .into_iter()
        .find(|asset| asset.name.starts_with("Queenbee-Setup") && asset.name.ends_with(".exe"))
        .with_context(|| format!("Queenbee {version} has no setup yet"))?;
    let sha256 = asset
        .digest
        .as_deref()
        .and_then(|digest| digest.strip_prefix("sha256:"))
        .with_context(|| format!("GitHub gives no fingerprint for Queenbee {version}'s setup"))?
        .to_owned();
    Ok(Some(Release {
        page: format!("https://github.com/PcoiDev/queenbee/releases/tag/{}", release.tag_name),
        version,
        setup_url: asset.browser_download_url,
        sha256,
    }))
}

/// download saves `release`'s setup in the temporary folder and returns its
/// path, once its fingerprint matched; a file that doesn't match is
/// deleted. It blocks: call it on a thread.
pub fn download(release: &Release) -> anyhow::Result<PathBuf> {
    let path = std::env::temp_dir().join(format!("Queenbee-Setup-{}.exe", release.version));
    rdpwrapkit::download_verified(
        &rdpwrapkit::http_agent(),
        &release.setup_url,
        &release.sha256,
        &path,
    )?;
    Ok(path)
}

/// newer reports whether version `candidate` comes after `current`, both
/// as "major.minor.patch". Anything after a "-" (such as "-dev") is ignored,
/// and a version that can't be read is never newer.
pub fn newer(candidate: &str, current: &str) -> bool {
    match (parse(candidate), parse(current)) {
        (Some(candidate), Some(current)) => candidate > current,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// parse reads "1.2.3" (missing parts count as 0) into numbers that compare
/// in version order.
fn parse(version: &str) -> Option<(u64, u64, u64)> {
    let version = version.split('-').next()?.trim();
    let mut parts = version.split('.').map(|part| part.parse::<u64>());
    let major = parts.next()?.ok()?;
    let minor = parts.next().unwrap_or(Ok(0)).ok()?;
    let patch = parts.next().unwrap_or(Ok(0)).ok()?;
    parts.next().is_none().then_some((major, minor, patch))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// versions_compare_by_number checks that 0.10.0 comes after 0.9.0
    /// (numbers, not text), that the same version isn't newer, and that a
    /// "-dev" suffix or an unreadable tag never offers an update by mistake.
    #[test]
    fn versions_compare_by_number() {
        assert!(newer("0.10.0", "0.9.0"));
        assert!(newer("1.0", "0.2.0"));
        assert!(!newer("0.2.0", "0.2.0"));
        assert!(!newer("0.1.9", "0.2.0"));
        assert!(!newer("0.2.0", "0.2.0-dev"));
        assert!(newer("0.2.1", "0.2.0-dev"));
        assert!(!newer("latest", "0.2.0"));
        assert!(newer("0.3.0", "not-a-version"));
    }
}

#[cfg(test)]
mod network {
    /// asks_github really asks GitHub (network needed): run with
    /// `cargo test asks_github -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn asks_github() {
        println!("{:?}", super::check());
    }
}
