//! credentials.rs saves, checks and deletes the Windows passwords of the bees
//! in the Windows Credential Manager. Each bee has its own loopback address,
//! and its password is stored under that address, so the Remote Desktop
//! client can open the bee's session without asking for it.
//!
//! This does exactly what `cmdkey /generic:TERMSRV/127.0.0.2 /user:bot1 /pass:…`
//! does: it creates a "generic" credential whose target is `TERMSRV/<address>`.
//! mstsc (and later the embedded RDP control) finds it automatically and
//! connects without asking for the password.
//!
//! The password is encrypted by Windows (DPAPI) and tied to the current Windows
//! account: Queenbee never writes it to disk itself.

use std::net::Ipv4Addr;

use windows::Win32::Foundation::ERROR_NOT_FOUND;
use windows::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
    CredWriteW,
};
use windows::core::{HSTRING, PWSTR};
use zeroize::Zeroizing;

/// Returns the credential name for a given address, e.g. "TERMSRV/127.0.0.2".
/// The "TERMSRV/" prefix is what the Remote Desktop client looks for. The
/// password dialog in `app.rs` also shows this name to the user.
pub fn target_name(host: Ipv4Addr) -> String {
    format!("TERMSRV/{host}")
}

/// Saves the password used to open `user`'s session on `host`. A credential
/// already saved for `host` is replaced, whatever user it named, because the
/// target name depends only on the address.
///
/// The credential is kept across reboots and belongs to the Windows account
/// that calls this function. That is why the admin copy in `admin.rs` checks
/// that it runs as the same account before it saves a new bee's password.
/// Errors come straight from `CredWriteW`.
pub fn save(host: Ipv4Addr, user: &str, password: &str) -> windows::core::Result<()> {
    // Win32 "W" functions expect UTF-16 strings ending with a 0.
    let mut target = to_wide(&target_name(host));
    let mut user = to_wide(user);

    // The password is stored as raw UTF-16 bytes, without the final 0
    // (same format as cmdkey). `Zeroizing` wipes this copy from memory
    // as soon as it goes out of scope.
    let blob: Zeroizing<Vec<u8>> =
        Zeroizing::new(password.encode_utf16().flat_map(u16::to_le_bytes).collect());

    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target.as_mut_ptr()),
        UserName: PWSTR(user.as_mut_ptr()),
        CredentialBlobSize: blob.len() as u32,
        // Windows only reads the blob; the `*mut` is just how the struct is declared.
        CredentialBlob: blob.as_ptr() as *mut u8,
        // Kept across reboots, for the current Windows account only.
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };

    // SAFETY: every pointer in `credential` points to buffers (`target`, `user`,
    // `blob`) that live until the end of this function, so they stay valid
    // during the call.
    unsafe { CredWriteW(&credential, 0) }
}

/// Reports whether a password is saved for `host`, without keeping it.
/// Returns `Ok(false)` when there is no credential for that address. Any other
/// Credential Manager error is returned, so the caller can tell "no password"
/// apart from "cannot check".
pub fn exists(host: Ipv4Addr) -> windows::core::Result<bool> {
    let target = HSTRING::from(target_name(host));
    let mut credential: *mut CREDENTIALW = std::ptr::null_mut();

    // SAFETY: `credential` is a valid out-pointer; on success Windows allocates
    // the struct and we must release it with `CredFree`.
    match unsafe { CredReadW(&target, CRED_TYPE_GENERIC, None, &mut credential) } {
        Ok(()) => {
            // The read copied the password into memory Windows allocated. Only
            // its existence matters here, so free that copy right away.
            unsafe { CredFree(credential as *const _) };
            Ok(true)
        }
        // "Not found" is the normal answer for a bee whose password was never
        // saved, so it becomes `false` instead of an error.
        Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(false),
        Err(e) => Err(e),
    }
}

/// Deletes the saved password for `host`. Returns `Ok(())` when there was no
/// password to delete, so callers can use it as cleanup without checking
/// first. Other Credential Manager errors are returned.
pub fn delete(host: Ipv4Addr) -> windows::core::Result<()> {
    let target = HSTRING::from(target_name(host));
    // SAFETY: `target` is a valid null-terminated UTF-16 string.
    match unsafe { CredDeleteW(&target, CRED_TYPE_GENERIC, None) } {
        // Nothing saved for this address means the goal, no password, is
        // already reached: report success.
        Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(()),
        other => other,
    }
}

/// Converts a Rust string to a null-terminated UTF-16 buffer.
fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks the credential name built for a bee address. The Remote Desktop
    /// client only finds a saved password under the exact `TERMSRV/<address>`
    /// form, so a change in this format would make every session ask again.
    #[test]
    fn target_name_format() {
        assert_eq!(
            target_name(Ipv4Addr::new(127, 0, 0, 2)),
            "TERMSRV/127.0.0.2"
        );
    }

    /// Writes then deletes a real credential on an address no bee will use,
    /// and checks that `exists` sees each change.
    /// Ignored by default because it touches the Credential Manager:
    /// run it with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn save_exists_delete_roundtrip() {
        let host = Ipv4Addr::new(127, 0, 0, 250);
        save(host, "queenbee-test", "not-a-real-password").unwrap();
        assert!(exists(host).unwrap());
        delete(host).unwrap();
        assert!(!exists(host).unwrap());
    }
}
