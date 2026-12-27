//! The Recycle Bin, written the way Explorer writes it.
//!
//! Every drive has a `$Recycle.Bin`, with one folder per user in it. What is
//! deleted is renamed to `$R` and six characters, next to a `$I` twin that
//! says where it came from, when, and how big it was. Doing that here rather
//! than through the shell is deliberate: the shell deletes for good, without a
//! word, whatever it finds too big for the bin, and does not say where the
//! rest went — which `undo` has to know. A rename either works or changes
//! nothing.

use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::UI::Shell::{SHCNE_UPDATEDIR, SHCNF_FLUSH, SHCNF_PATHW, SHChangeNotify};

use super::{guard, wide};
use crate::format;

/// Seconds from 1601, where Windows starts counting, to 1970.
const EPOCH_1601: u64 = 11_644_473_600;

/// One deleted entry.
pub struct Item {
    /// The `$R` entry itself.
    pub content: PathBuf,
    /// Where it was.
    pub original: PathBuf,
    /// When it was deleted, in seconds since 1970.
    pub deleted: u64,
}

/// This user, the way Windows names their folder in every bin: `S-1-5-21-…`.
pub fn sid() -> Option<&'static str> {
    static SID: OnceLock<Option<String>> = OnceLock::new();
    SID.get_or_init(|| {
        // Aligned like the structure it starts with; the SID follows it.
        let mut buffer = [0u64; 32];
        let (mut token, mut size, mut text) = (null_mut(), 0, null_mut());
        // SAFETY: the token is closed, the buffer says its own size, and the
        // string Windows allocates is NUL-terminated, then freed.
        unsafe {
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return None;
            }
            let ok = GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                size_of_val(&buffer) as u32,
                &mut size,
            );
            CloseHandle(token);
            let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
            if ok == 0 || ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
                return None;
            }
            let length = (0..).take_while(|&i| *text.add(i) != 0).count();
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
            LocalFree(text.cast());
            Some(sid)
        }
    })
    .as_deref()
}

/// This user's bin on every disk that has one.
pub fn bins() -> Vec<PathBuf> {
    const REMOVABLE: u32 = 2;
    const FIXED: u32 = 3;
    let Some(sid) = sid() else {
        return Vec::new();
    };
    // SAFETY: takes nothing, answers one bit per letter.
    let letters = unsafe { GetLogicalDrives() };
    ('A'..='Z')
        .enumerate()
        .filter(|(bit, _)| letters & (1 << bit) != 0)
        .map(|(_, letter)| format!("{letter}:\\"))
        // SAFETY: the path is NUL-terminated.
        .filter(|drive| {
            matches!(
                unsafe { GetDriveTypeW(wide(drive).as_ptr()) },
                REMOVABLE | FIXED
            )
        })
        .map(|drive| Path::new(&drive).join("$Recycle.Bin").join(sid))
        .filter(|bin| bin.is_dir())
        .collect()
}

/// Whether this is something deleted, in this user's own bin.
pub fn holds(path: &Path) -> bool {
    let deleted = path
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with("$R"));
    let (Some(real), Some(sid)) = (guard::resolve(path), sid()) else {
        return false;
    };
    let mut parts = real.components().skip(2).map(|part| part.as_os_str());
    deleted
        && real.components().count() == 5
        && parts
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case("$Recycle.Bin"))
        && parts.next().is_some_and(|name| name == sid)
}

/// The `$I` twin of a `$R` entry.
fn record_of(content: &Path) -> Option<PathBuf> {
    let name = content.file_name()?.to_str()?;
    Some(content.with_file_name(format!("$I{}", name.strip_prefix("$R")?)))
}

/// What a `$I` file holds: version, size, date, then the path.
fn encode(original: &Path, bytes: u64, deleted: u64) -> Vec<u8> {
    let path = wide(original);
    let mut out = Vec::with_capacity(28 + path.len() * 2);
    out.extend(2u64.to_le_bytes());
    out.extend(bytes.to_le_bytes());
    out.extend(((deleted + EPOCH_1601) * 10_000_000).to_le_bytes());
    out.extend((path.len() as u32).to_le_bytes());
    out.extend(path.iter().flat_map(|unit| unit.to_le_bytes()));
    out
}

/// Where the entry was, and when it was deleted.
fn decode(data: &[u8]) -> Option<(PathBuf, u64)> {
    let word = |at: usize| Some(u64::from_le_bytes(data.get(at..at + 8)?.try_into().ok()?));
    let path = match word(0)? {
        // Before Windows 10: a fixed length, no count.
        1 => data.get(24..)?,
        2 => data.get(28..)?,
        _ => return None,
    };
    let units: Vec<u16> = path
        .as_chunks()
        .0
        .iter()
        .map(|&two| u16::from_le_bytes(two))
        .take_while(|&unit| unit != 0)
        .collect();
    use std::os::windows::ffi::OsStringExt;
    let original = PathBuf::from(std::ffi::OsString::from_wide(&units));
    Some((
        original,
        (word(16)? / 10_000_000).saturating_sub(EPOCH_1601),
    ))
}

/// Everything deleted in some bins, and how many of those refused to be read.
pub fn items(bins: &[PathBuf]) -> (Vec<Item>, usize) {
    let mut found = Vec::new();
    let mut denied = 0;
    for bin in bins {
        let Ok(entries) = fs::read_dir(bin) else {
            denied += 1;
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(rest) = name.strip_prefix("$I") else {
                continue;
            };
            let content = bin.join(format!("$R{rest}"));
            // A record left alone names something already gone for good.
            if fs::symlink_metadata(&content).is_err() {
                continue;
            }
            let Some((original, deleted)) =
                fs::read(entry.path()).ok().and_then(|data| decode(&data))
            else {
                denied += 1;
                continue;
            };
            found.push(Item {
                content,
                original,
                deleted,
            });
        }
    }
    (found, denied)
}

/// Moves an entry to the bin of its own drive, and says where it landed.
pub fn send(path: &Path, bytes: u64, dry_run: bool) -> io::Result<PathBuf> {
    let shown = format::tilde(path);
    let real = guard::resolve(path)
        .ok_or_else(|| io::Error::other(format!("{shown}: where it really is is unknown")))?;
    let drive: PathBuf = real.components().take(2).collect();
    let bin = sid()
        .map(|sid| drive.join("$Recycle.Bin").join(sid))
        .filter(|bin| bin.is_dir())
        .ok_or_else(|| {
            io::Error::other(format!(
                "{} has no Recycle Bin of yours: use --purge to remove {shown} for good",
                drive.display()
            ))
        })?;
    send_to(&bin, &real, bytes, dry_run).map_err(|err| {
        if err.kind() == io::ErrorKind::CrossesDevices {
            io::Error::other(format!(
                "{shown} is on another volume than its Recycle Bin — use --purge to remove it for good"
            ))
        } else {
            err
        }
    })
}

fn send_to(bin: &Path, real: &Path, bytes: u64, dry_run: bool) -> io::Result<PathBuf> {
    let extension = real
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default();
    let (content, record) = (0..100)
        .find_map(|_| {
            let name = format!("{}{extension}", random());
            let content = bin.join(format!("$R{name}"));
            let record = bin.join(format!("$I{name}"));
            let free = |path: &Path| fs::symlink_metadata(path).is_err();
            (free(&content) && free(&record)).then_some((content, record))
        })
        .ok_or_else(|| io::Error::other("no free name in the Recycle Bin"))?;
    if dry_run {
        return Ok(content);
    }
    // The record first: an entry without one would be invisible in Explorer.
    let data = encode(real, bytes, format::epoch_now());
    if let Err(err) = fs::write(&record, data).and_then(|()| fs::rename(real, &content)) {
        let _ = fs::remove_file(&record);
        return Err(err);
    }
    Ok(content)
}

/// Six characters nobody else is using.
fn random() -> String {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    // Seeded anew by the standard library each time.
    let mut number = std::hash::RandomState::new().build_hasher().finish();
    (0..6)
        .map(|_| {
            let letter = LETTERS[(number % 36) as usize];
            number /= 36;
            char::from(letter)
        })
        .collect()
}

/// Drops the record of an entry that has left the bin.
pub fn forget(content: &Path) {
    if fs::symlink_metadata(content).is_err()
        && let Some(record) = record_of(content)
    {
        let _ = fs::remove_file(record);
    }
}

/// Makes the desktop icon match what the bin now holds.
pub fn refresh() {
    for bin in bins() {
        let path = wide(&bin);
        // SAFETY: the path is NUL-terminated, and outlives the call: it is
        // flushed before this returns.
        unsafe {
            SHChangeNotify(
                SHCNE_UPDATEDIR as i32,
                SHCNF_PATHW | SHCNF_FLUSH,
                path.as_ptr().cast(),
                std::ptr::null(),
            )
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_says_where_it_came_from() {
        let path = Path::new(r"C:\Users\Zoé\film.mkv");
        assert_eq!(
            decode(&encode(path, 42, 1_790_000_000)),
            Some((path.to_path_buf(), 1_790_000_000))
        );
        // The format of Windows 7: no length before the path.
        let mut old = encode(path, 42, 1_790_000_000);
        old[0] = 1;
        old.drain(24..28);
        assert_eq!(decode(&old).unwrap().0, path);
        assert_eq!(decode(&[0; 40]), None);
        assert_eq!(decode(b"short"), None);
    }

    #[test]
    fn what_goes_in_a_bin_can_be_listed_and_taken_out() {
        let base = std::env::temp_dir().join(format!("detox-bin-{}", std::process::id()));
        let bin = base.join("bin");
        let file = base.join("report.txt");
        fs::create_dir_all(&bin).unwrap();
        fs::write(&file, "x").unwrap();

        send_to(&bin, &file, 1, true).unwrap();
        assert!(file.exists() && items(std::slice::from_ref(&bin)).0.is_empty());

        let landed = send_to(&bin, &file, 1, false).unwrap();
        assert!(!file.exists() && landed.extension().unwrap() == "txt");
        let (found, denied) = items(&[bin.clone(), base.join("missing")]);
        assert_eq!((found.len(), denied), (1, 1));
        assert_eq!((&found[0].original, &found[0].content), (&file, &landed));
        assert!(format::epoch_now() - found[0].deleted < 60);

        fs::rename(&landed, &file).unwrap();
        forget(&landed);
        assert_eq!(fs::read_dir(&bin).unwrap().count(), 0);

        // Nothing is left behind by a move that fails.
        assert!(send_to(&bin, &base.join("missing"), 1, false).is_err());
        assert_eq!(fs::read_dir(&bin).unwrap().count(), 0);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn only_ones_own_deleted_files_are_in_the_bin() {
        assert!(sid().unwrap().starts_with("S-1-"));
        assert!(!holds(Path::new(r"C:\Windows")));
        assert!(!holds(&std::env::temp_dir()));
        assert!(!bins().iter().any(|bin| holds(bin)));
        // Explorer counts the same items; it may refuse without a desktop.
        if let Ok((_, count)) = crate::sys::win::recycle_bin() {
            assert_eq!(items(&bins()).0.len(), count);
        }
    }
}
