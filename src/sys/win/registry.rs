//! The few registry reads and writes detox needs.

use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS};
pub use windows_sys::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use windows_sys::Win32::System::Registry::{
    KEY_READ, KEY_SET_VALUE, REG_BINARY, REG_DWORD, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
    RRF_NOEXPAND, RRF_RT_ANY, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegEnumKeyExW,
    RegEnumValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};

use super::wide;

/// An open key, closed when dropped.
struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: opened by `open` or `create`, and closed only here.
        unsafe { RegCloseKey(self.0) };
    }
}

fn check(code: u32) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32))
    }
}

fn open(root: HKEY, path: &str) -> io::Result<Key> {
    let mut key = null_mut();
    // SAFETY: the path is NUL-terminated and `key` outlives the call.
    check(unsafe { RegOpenKeyExW(root, wide(path).as_ptr(), 0, KEY_READ, &mut key) })?;
    Ok(Key(key))
}

/// The longest key name is 255 characters, the longest value name 16383.
fn names(next: impl Fn(u32, &mut [u16], &mut u32) -> u32) -> io::Result<Vec<String>> {
    let mut found = Vec::new();
    let mut buffer = vec![0u16; 16_384];
    loop {
        let mut length = buffer.len() as u32;
        match next(found.len() as u32, &mut buffer, &mut length) {
            0 => found.push(String::from_utf16_lossy(&buffer[..length as usize])),
            ERROR_NO_MORE_ITEMS => return Ok(found),
            code => return Err(io::Error::from_raw_os_error(code as i32)),
        }
    }
}

/// Names of the keys inside a key. A missing key is an error.
pub fn keys(root: HKEY, path: &str) -> io::Result<Vec<String>> {
    let key = open(root, path)?;
    names(|index, name, length| {
        // SAFETY: `name` holds `length` characters, and both outlive the call.
        unsafe {
            RegEnumKeyExW(
                key.0,
                index,
                name.as_mut_ptr(),
                length,
                null(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        }
    })
}

/// Names of the values of a key. A missing key is an error.
pub fn values(root: HKEY, path: &str) -> io::Result<Vec<String>> {
    let key = open(root, path)?;
    names(|index, name, length| {
        // SAFETY: `name` holds `length` characters, and both outlive the call.
        unsafe {
            RegEnumValueW(
                key.0,
                index,
                name.as_mut_ptr(),
                length,
                null(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        }
    })
}

/// A value and its type; `%VARIABLES%` are expanded unless `flags` says not to.
fn raw(root: HKEY, path: &str, name: &str, flags: u32) -> io::Result<(REG_VALUE_TYPE, Vec<u8>)> {
    let (path, name) = (wide(path), wide(name));
    let mut data = vec![0u8; 1024];
    loop {
        let (mut kind, mut size) = (0, data.len() as u32);
        // SAFETY: both names are NUL-terminated, and `size` is what `data` holds.
        let code = unsafe {
            RegGetValueW(
                root,
                path.as_ptr(),
                name.as_ptr(),
                flags,
                &mut kind,
                data.as_mut_ptr().cast(),
                &mut size,
            )
        };
        const MORE_DATA: u32 = 234;
        // Expansion may still ask for more than the size it announced.
        if code == MORE_DATA && data.len() < 1 << 20 {
            data.resize((size as usize).max(data.len() * 2), 0);
            continue;
        }
        check(code)?;
        data.truncate(size as usize);
        return Ok((kind, data));
    }
}

/// A text value, when there is one and it is not empty.
pub fn text(root: HKEY, path: &str, name: &str) -> Option<String> {
    let (kind, data) = raw(root, path, name, RRF_RT_ANY).ok()?;
    decode(kind, &data)
}

/// A text value as it is written, and whether Windows expands it.
pub fn literal(root: HKEY, path: &str, name: &str) -> Option<(bool, String)> {
    let (kind, data) = raw(root, path, name, RRF_RT_ANY | RRF_NOEXPAND).ok()?;
    Some((kind == REG_EXPAND_SZ, decode(kind, &data)?))
}

fn decode(kind: REG_VALUE_TYPE, data: &[u8]) -> Option<String> {
    if kind != REG_SZ && kind != REG_EXPAND_SZ {
        return None;
    }
    let units: Vec<u16> = data
        .as_chunks()
        .0
        .iter()
        .map(|&two| u16::from_le_bytes(two))
        .take_while(|&unit| unit != 0)
        .collect();
    let text = OsString::from_wide(&units).to_string_lossy().into_owned();
    (!text.trim().is_empty()).then_some(text)
}

pub fn number(root: HKEY, path: &str, name: &str) -> Option<u32> {
    let (kind, data) = raw(root, path, name, RRF_RT_ANY).ok()?;
    let bytes = data.get(..4)?.try_into().ok()?;
    (kind == REG_DWORD).then(|| u32::from_le_bytes(bytes))
}

pub fn binary(root: HKEY, path: &str, name: &str) -> Option<Vec<u8>> {
    let (kind, data) = raw(root, path, name, RRF_RT_ANY).ok()?;
    (kind == REG_BINARY).then_some(data)
}

/// Writes a binary value, creating its key.
pub fn set_binary(root: HKEY, path: &str, name: &str, data: &[u8]) -> io::Result<()> {
    let mut key = null_mut();
    // SAFETY: the path is NUL-terminated and `key` outlives the call.
    check(unsafe {
        RegCreateKeyExW(
            root,
            wide(path).as_ptr(),
            0,
            null(),
            0,
            KEY_SET_VALUE,
            null(),
            &mut key,
            null_mut(),
        )
    })?;
    let key = Key(key);
    // SAFETY: the name is NUL-terminated, and `data` says its own size.
    check(unsafe {
        RegSetValueExW(
            key.0,
            wide(name).as_ptr(),
            0,
            REG_BINARY,
            data.as_ptr(),
            data.len() as u32,
        )
    })
}

/// Deletes a value; one that is already gone is fine.
pub fn delete_value(root: HKEY, path: &str, name: &str) -> io::Result<()> {
    let mut key = null_mut();
    // SAFETY: the path is NUL-terminated and `key` outlives the call.
    check(unsafe { RegOpenKeyExW(root, wide(path).as_ptr(), 0, KEY_SET_VALUE, &mut key) })?;
    let key = Key(key);
    // SAFETY: the name is NUL-terminated.
    match unsafe { RegDeleteValueW(key.0, wide(name).as_ptr()) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        code => check(code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_every_windows_has() {
        const NT: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        let root = text(HKEY_LOCAL_MACHINE, NT, "SystemRoot").unwrap();
        assert!(std::path::Path::new(&root).is_dir(), "{root}");
        assert!(number(HKEY_LOCAL_MACHINE, NT, "CurrentMajorVersionNumber").unwrap() >= 10);
        assert!(text(HKEY_LOCAL_MACHINE, NT, "detox no such value").is_none());
        assert!(!values(HKEY_LOCAL_MACHINE, NT).unwrap().is_empty());
        assert!(!keys(HKEY_LOCAL_MACHINE, NT).unwrap().is_empty());
        assert!(keys(HKEY_LOCAL_MACHINE, r"SOFTWARE\detox no such key").is_err());
    }
}
