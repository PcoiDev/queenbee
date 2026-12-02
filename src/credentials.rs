//! Windows passwords of the bees, stored in the Windows Credential Manager.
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

/// Credential name for a given address, e.g. "TERMSRV/127.0.0.2".
/// The "TERMSRV/" prefix is what the Remote Desktop client looks for.
pub fn target_name(host: Ipv4Addr) -> String {
    format!("TERMSRV/{host}")
}

/// Saves (or replaces) the password used to open `user`'s session on `host`.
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

/// Tells whether a password is saved for `host`, without reading it.
pub fn exists(host: Ipv4Addr) -> windows::core::Result<bool> {
    let target = HSTRING::from(target_name(host));
    let mut credential: *mut CREDENTIALW = std::ptr::null_mut();

    // SAFETY: `credential` is a valid out-pointer; on success Windows allocates
    // the struct and we must release it with `CredFree`.
    match unsafe { CredReadW(&target, CRED_TYPE_GENERIC, None, &mut credential) } {
        Ok(()) => {
            // We only wanted to know if it exists: free it immediately.
            unsafe { CredFree(credential as *const _) };
            Ok(true)
        }
        Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(false),
        Err(e) => Err(e),
    }
}

/// Deletes the saved password for `host`. Does nothing if there is none.
pub fn delete(host: Ipv4Addr) -> windows::core::Result<()> {
    let target = HSTRING::from(target_name(host));
    // SAFETY: `target` is a valid null-terminated UTF-16 string.
    match unsafe { CredDeleteW(&target, CRED_TYPE_GENERIC, None) } {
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

    #[test]
    fn target_name_format() {
        assert_eq!(
            target_name(Ipv4Addr::new(127, 0, 0, 2)),
            "TERMSRV/127.0.0.2"
        );
    }

    /// Writes then deletes a real credential on an address no bee will use.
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
