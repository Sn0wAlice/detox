//! The trash of the freedesktop.org specification, shared with the file
//! managers: a file goes to `files/`, and `info/<name>.trashinfo` remembers
//! where it was, so that they can put it back as well as `detox undo` does.
//!
//! <https://specifications.freedesktop.org/trash-spec/latest/>

use std::fs;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use super::{fsx, linux};
use crate::format;

/// Folder of a kind (`XDG_CACHE_HOME`…), or its default inside the home.
/// A relative value is to be ignored, says the specification.
pub fn xdg(variable: &str, fallback: &str) -> PathBuf {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| fsx::home_join(fallback))
}

/// The user's own trash.
pub fn home_trash() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share").join("Trash")
}

/// Device of a folder, or of the closest one above it that exists.
fn device(path: &Path) -> Option<u64> {
    path.ancestors()
        .find_map(|dir| fs::metadata(dir).ok())
        .map(|meta| meta.dev())
}

/// The trash that serves a path, and the top of its volume when it is not the
/// user's own: files never change volume on their way to the trash.
fn trash_for(path: &Path) -> (PathBuf, Option<PathBuf>) {
    let home = home_trash();
    let parent = path.parent().unwrap_or(path);
    if device(parent) == device(&home) {
        return (home, None);
    }
    let top = linux::top_dir(parent);
    (volume_trash(&top, fsx::uid()), Some(top))
}

/// `$top/.Trash/$uid` where an administrator set it up safely (a real folder,
/// with the sticky bit), else `$top/.Trash-$uid`.
fn volume_trash(top: &Path, uid: u32) -> PathBuf {
    let shared = top.join(".Trash");
    let safe = fs::symlink_metadata(&shared)
        .is_ok_and(|meta| meta.is_dir() && meta.permissions().mode() & 0o1000 != 0);
    if safe {
        shared.join(uid.to_string())
    } else {
        top.join(format!(".Trash-{uid}"))
    }
}

/// A real folder of the user's. On a volume anybody may write to, someone else
/// can prepare one, or a link that leads out of there.
fn mine(dir: &Path) -> bool {
    fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir() && meta.uid() == fsx::uid())
}

/// The user's trash, plus their own on every mounted volume.
pub fn all() -> Vec<PathBuf> {
    let uid = fsx::uid();
    let mut found = vec![home_trash()];
    for mount in linux::mounts() {
        for dir in [
            mount.point.join(".Trash").join(uid.to_string()),
            mount.point.join(format!(".Trash-{uid}")),
        ] {
            if mine(&dir) && !found.contains(&dir) {
                found.push(dir);
            }
        }
    }
    found
}

/// Moves an entry to the trash, returning where it landed.
pub fn put(path: &Path, dry_run: bool) -> io::Result<PathBuf> {
    let path = std::path::absolute(path)?;
    let (trash, top) = trash_for(&path);
    if top.is_some() && fs::symlink_metadata(&trash).is_ok() && !mine(&trash) {
        let shown = trash.display();
        return Err(io::Error::other(format!(
            "{shown} is not yours: nothing goes there"
        )));
    }
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("path has no name"))?
        .to_str()
        // The journal is JSON: it could not say where this one goes back.
        .ok_or_else(|| {
            let shown = format::tilde(&path);
            io::Error::other(format!(
                "{shown}: this name is not valid text, only --purge removes it"
            ))
        })?;
    // `.trashinfo` must still fit in the 255 bytes a name may take.
    let cut = (0..=name.len().min(230)).rfind(|&at| name.is_char_boundary(at));
    let name = &name[..cut.unwrap_or(0)];
    let (files, info) = (trash.join("files"), trash.join("info"));
    let free = |name: &str| {
        !info.join(format!("{name}.trashinfo")).exists()
            && fs::symlink_metadata(files.join(name)).is_err()
    };
    let mut names = std::iter::once(name.to_string())
        .chain((2..10_000).map(|n| format!("{name} {n}")))
        .filter(|name| free(name));

    if dry_run {
        return Ok(files.join(names.next().unwrap_or_default()));
    }

    for dir in [&files, &info] {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|err| no_trash(&path, &err))?;
    }
    // The information first, and only if nobody took that name meanwhile.
    let (name, record, mut file) = loop {
        let name = names
            .next()
            .ok_or_else(|| io::Error::other("the trash is full of that name"))?;
        let record = info.join(format!("{name}.trashinfo"));
        match fs::File::create_new(&record) {
            Ok(file) => break (name, record, file),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(no_trash(&path, &err)),
        }
    };
    let destination = files.join(name);
    // Relative on a volume: it may be mounted elsewhere next time.
    let origin = top
        .and_then(|top| path.strip_prefix(top).ok())
        .unwrap_or(&path);
    let moved = file
        .write_all(trash_info(origin, format::epoch_now()).as_bytes())
        .and_then(|()| fs::rename(&path, &destination));
    if let Err(err) = moved {
        let _ = fs::remove_file(record);
        return Err(if err.kind() == io::ErrorKind::CrossesDevices {
            no_trash(&path, &err)
        } else {
            io::Error::new(err.kind(), format!("{}: {err}", format::tilde(&path)))
        });
    }
    Ok(destination)
}

fn no_trash(path: &Path, err: &io::Error) -> io::Error {
    io::Error::other(format!(
        "{}: no trash can be used on its volume ({err}) — use --purge to remove it for good",
        format::tilde(path)
    ))
}

fn trash_info(origin: &Path, epoch: u64) -> String {
    let mut path = String::new();
    for &byte in origin.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
            path.push(char::from(byte));
        } else {
            path.push_str(&format!("%{byte:02X}"));
        }
    }
    let date = format::datetime(epoch).replace(' ', "T");
    format!("[Trash Info]\nPath={path}\nDeletionDate={date}:00\n")
}

/// Drops what the trash remembered about an entry that just left it, put back
/// or removed for good. Any other path is none of its business.
pub fn forget(entry: &Path) {
    let (Some(dir), Some(name)) = (entry.parent(), entry.file_name()) else {
        return;
    };
    if !dir.ends_with("files") {
        return;
    }
    let mut record = name.to_os_string();
    record.push(".trashinfo");
    let record = dir.with_file_name("info").join(record);
    if fs::read(&record).is_ok_and(|text| text.starts_with(b"[Trash Info]")) {
        let _ = fs::remove_file(record);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_is_what_file_managers_read() {
        let text = trash_info(Path::new("/home/a/été 100%.txt"), 0);
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some("[Trash Info]"));
        assert_eq!(
            lines.next(),
            Some("Path=/home/a/%C3%A9t%C3%A9%20100%25.txt")
        );
        let date = lines.next().unwrap().strip_prefix("DeletionDate=").unwrap();
        assert_eq!((date.len(), &date[10..11]), (19, "T"), "{date}");
    }

    #[test]
    fn the_shared_trash_of_a_volume_must_be_safe() {
        let top = std::env::temp_dir().join(format!("detox-volume-{}", std::process::id()));
        fs::create_dir_all(top.join(".Trash")).unwrap();
        let mode = |bits| fs::set_permissions(top.join(".Trash"), fs::Permissions::from_mode(bits));
        mode(0o777).unwrap();
        assert_eq!(volume_trash(&top, 7), top.join(".Trash-7"));
        mode(0o1777).unwrap();
        assert_eq!(volume_trash(&top, 7), top.join(".Trash/7"));
        fs::remove_dir_all(&top).unwrap();
        std::os::unix::fs::symlink("/tmp", &top).unwrap();
        assert_eq!(volume_trash(&top.join("x"), 7), top.join("x/.Trash-7"));
        fs::remove_file(&top).unwrap();
    }

    #[test]
    fn what_goes_to_the_trash_leaves_it_with_its_record() {
        let dir = fsx::home_join(&format!(".detox-test-trash-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("same name");
        let mut landed = Vec::new();
        for _ in 0..2 {
            fs::write(&file, "x").unwrap();
            assert!(!put(&file, true).unwrap().exists());
            assert!(file.exists(), "a dry run moves nothing");
            landed.push(put(&file, false).unwrap());
        }
        assert_ne!(landed[0], landed[1]);
        let record = |entry: &Path| {
            let name = entry.file_name().unwrap().to_string_lossy().into_owned();
            entry
                .parent()
                .unwrap()
                .with_file_name("info")
                .join(name + ".trashinfo")
        };
        for entry in &landed {
            assert!(entry.exists() && record(entry).exists());
            fs::remove_file(entry).unwrap();
            forget(entry);
            assert!(!record(entry).exists());
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
