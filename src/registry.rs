//! Small helpers to read and write Windows registry values.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY, REG_DWORD, RRF_NOEXPAND, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RRF_RT_REG_EXPAND_SZ,
    RRF_RT_REG_SZ, RegGetValueW, RegSetKeyValueW,
};
use windows::core::HSTRING;

/// Reads a text value (REG_SZ or REG_EXPAND_SZ). `None` if it doesn't exist.
/// `%SystemRoot%`-style variables are returned as-is (not expanded).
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

/// Reads a number (REG_DWORD). `None` if it doesn't exist.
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

/// Writes a number (REG_DWORD), creating the key if needed. Only works
/// without admin rights under `HKEY_CURRENT_USER`.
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

/// Reads raw bytes (REG_BINARY). `None` if it doesn't exist.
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
