//! registry.rs reads and writes single Windows registry values for the rest
//! of Queenbee: RDPWrapKit detection, the Remote Desktop client settings, the
//! admin tasks and the light session. Each helper wraps one Win32 registry
//! call in a safe function. Reads answer `None` (or an empty list) for both
//! "missing" and "unreadable", because every caller handles the two the
//! same way.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, KEY_QUERY_VALUE, REG_DWORD, REG_SZ, RRF_NOEXPAND, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD,
    RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegCloseKey, RegDeleteKeyValueW, RegEnumValueW,
    RegGetValueW, RegOpenKeyExW, RegSetKeyValueW,
};
use windows::core::HSTRING;

/// read_string reads a text value (REG_SZ or REG_EXPAND_SZ) under
/// `root\subkey`. It returns `None` when the value is missing, empty,
/// unreadable or of another type. `%SystemRoot%`-style variables are
/// returned as-is (not expanded), and the text stops at the first 0.
pub fn read_string(root: HKEY, subkey: &str, value: &str) -> Option<String> {
    let (subkey, value) = (HSTRING::from(subkey), HSTRING::from(value));
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;

    // First call: ask Windows for the size of the value in bytes.
    let mut size = 0u32;
    // SAFETY: valid strings, no output buffer, `size` is a valid out-pointer.
    let status = unsafe { RegGetValueW(root, &subkey, &value, flags, None, None, Some(&mut size)) };
    if status != ERROR_SUCCESS || size == 0 {
        return None;
    }

    // Second call: read into a buffer of that size (UTF-16, so size / 2 units).
    let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
    // SAFETY: `buffer` holds at least `size` bytes.
    let status = unsafe {
        RegGetValueW(
            root,
            &subkey,
            &value,
            flags,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    // Cut at the terminating 0.
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len]))
}

/// read_dword reads a 32-bit number (REG_DWORD) under `root\subkey`.
/// It returns `None` when the value is missing, unreadable or of another
/// type, so callers can tell "never set" apart from a stored 0.
pub fn read_dword(root: HKEY, subkey: &str, value: &str) -> Option<u32> {
    let (subkey, value) = (HSTRING::from(subkey), HSTRING::from(value));
    let mut data = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: `data` is a 4-byte buffer and `size` says so.
    let status = unsafe {
        RegGetValueW(
            root,
            &subkey,
            &value,
            RRF_RT_REG_DWORD,
            None,
            Some((&mut data as *mut u32).cast()),
            Some(&mut size),
        )
    };
    (status == ERROR_SUCCESS).then_some(data)
}

/// write_dword writes a 32-bit number (REG_DWORD), creating the key if
/// needed and replacing any value of the same name. Without admin rights it
/// only works under `HKEY_CURRENT_USER`; elsewhere it returns the access
/// error, which several callers ignore on purpose.
pub fn write_dword(root: HKEY, subkey: &str, value: &str, data: u32) -> windows::core::Result<()> {
    let (subkey, value) = (HSTRING::from(subkey), HSTRING::from(value));
    // SAFETY: `data` is 4 bytes and lives during the call.
    unsafe {
        RegSetKeyValueW(
            root,
            &subkey,
            &value,
            REG_DWORD.0,
            Some((&data as *const u32).cast()),
            size_of::<u32>() as u32,
        )
    }
    .ok()
}

/// write_string writes a text value (REG_SZ), creating the key if needed
/// and replacing any value of the same name. Like `write_dword`, it only
/// works under `HKEY_CURRENT_USER` without admin rights.
pub fn write_string(root: HKEY, subkey: &str, value: &str, data: &str) -> windows::core::Result<()> {
    let (subkey, value) = (HSTRING::from(subkey), HSTRING::from(value));
    // REG_SZ is UTF-16 with its final 0, which the size counts.
    let data: Vec<u16> = data.encode_utf16().chain([0]).collect();
    // SAFETY: `data` lives during the call and its size in bytes is given.
    unsafe {
        RegSetKeyValueW(
            root,
            &subkey,
            &value,
            REG_SZ.0,
            Some(data.as_ptr().cast()),
            (data.len() * size_of::<u16>()) as u32,
        )
    }
    .ok()
}

/// read_binary reads raw bytes (REG_BINARY) under `root\subkey`. It returns
/// `None` when the value is missing, empty, unreadable or of another type;
/// the bytes are cut to the size Windows reports on the second read.
pub fn read_binary(root: HKEY, subkey: &str, value: &str) -> Option<Vec<u8>> {
    let (subkey, value) = (HSTRING::from(subkey), HSTRING::from(value));
    let mut size = 0u32;
    // SAFETY: first call only asks for the size; the second fills a buffer
    // of exactly that size.
    unsafe {
        let status = RegGetValueW(
            root,
            &subkey,
            &value,
            RRF_RT_REG_BINARY,
            None,
            None,
            Some(&mut size),
        );
        if status != ERROR_SUCCESS || size == 0 {
            return None;
        }
        let mut buffer = vec![0u8; size as usize];
        let status = RegGetValueW(
            root,
            &subkey,
            &value,
            RRF_RT_REG_BINARY,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        );
        buffer.truncate(size as usize);
        (status == ERROR_SUCCESS).then_some(buffer)
    }
}

/// value_names lists the names of the values stored directly in
/// `root\subkey`, in Windows' enumeration order. It returns an empty list
/// when the key is missing or cannot be opened for reading.
pub fn value_names(root: HKEY, subkey: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut key = HKEY::default();
    // SAFETY: `key` is closed below; each name buffer is big enough for the
    // longest value name Windows allows (16383 characters).
    unsafe {
        if RegOpenKeyExW(
            root,
            &HSTRING::from(subkey),
            None,
            KEY_QUERY_VALUE,
            &mut key,
        ) != ERROR_SUCCESS
        {
            return names;
        }
        let mut buffer = vec![0u16; 16384];
        for index in 0.. {
            let mut len = buffer.len() as u32;
            let status = RegEnumValueW(
                key,
                index,
                Some(windows::core::PWSTR(buffer.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            );
            if status != ERROR_SUCCESS {
                // ERROR_NO_MORE_ITEMS ends the list. Any other error also
                // stops here and keeps the names read so far.
                break;
            }
            names.push(String::from_utf16_lossy(&buffer[..len as usize]));
        }
        let _ = RegCloseKey(key);
    }
    names
}

/// delete_value deletes one value under `root\subkey` and returns Windows'
/// error when it is missing or access is refused. Without admin rights it
/// only works under `HKEY_CURRENT_USER`.
pub fn delete_value(root: HKEY, subkey: &str, value: &str) -> windows::core::Result<()> {
    // SAFETY: valid strings during the call.
    unsafe { RegDeleteKeyValueW(root, &HSTRING::from(subkey), &HSTRING::from(value)) }.ok()
}
