//! File access that survives what Windows does to files.
//!
//! Antivirus, sync tools, Studio and editors hold files for a moment. Those cases are retried.
//! What cannot be fixed by waiting is reported in plain words, with the path.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
    thread::sleep,
    time::Duration,
};

/// Waits between tries, about 0.6 seconds in total.
const WAITS: [u64; 6] = [10, 20, 40, 80, 160, 320];

/// Access denied, sharing violation, lock violation, and a file with an open memory map.
fn passes(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::Interrupted || (cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33 | 1224)))
}

/// Repeats an operation while another program holds the file.
pub fn retry<T>(mut act: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for wait in WAITS {
        match act() {
            Err(e) if passes(&e) => sleep(Duration::from_millis(wait)),
            done => return done,
        }
    }
    act()
}

/// What went wrong and what to do about it.
pub fn explain(path: &Path, e: &io::Error) -> String {
    let what = match (e.raw_os_error(), e.kind()) {
        (_, io::ErrorKind::NotFound) => "is not there. It may have been moved, renamed or deleted".to_string(),
        (Some(32 | 33 | 1224), _) if cfg!(windows) => "is in use by another program. Close it there and try again".into(),
        (_, io::ErrorKind::PermissionDenied) if path.is_dir() => "is a folder that Windows does not let RoVora use. Allow RoVora in Windows Security under Ransomware protection, or use a folder you own".into(),
        (_, io::ErrorKind::PermissionDenied) if fs::metadata(path).is_ok_and(|m| m.permissions().readonly()) => "is marked read-only. Clear Read-only in its Properties and try again".into(),
        (_, io::ErrorKind::PermissionDenied) => "is blocked by Windows. Allow RoVora in Windows Security under Ransomware protection, or check who owns the folder".into(),
        (_, io::ErrorKind::StorageFull) => "could not be saved because the disk is full".into(),
        _ => format!("could not be used: {e}"),
    };
    format!("{} {what}.", path.display())
}

pub fn read(path: &Path) -> Result<Vec<u8>, String> {
    // Windows answers "access denied" for a folder, which says nothing useful and never passes.
    if path.is_dir() {
        return Err(format!("{} is a folder, not a file.", path.display()));
    }
    retry(|| fs::read(path)).map_err(|e| explain(path, &e))
}

/// Windows-1252 characters for the bytes 0x80 to 0x9F. The other bytes match Unicode.
const WESTERN: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

/// Text in UTF-8, UTF-16 or Windows-1252, and whether it had to be converted.
pub fn decode_text(bytes: Vec<u8>) -> (String, bool) {
    let wide = |rest: &[u8], unit: fn([u8; 2]) -> u16| String::from_utf16_lossy(&rest.chunks_exact(2).map(|c| unit([c[0], c[1]])).collect::<Vec<_>>());
    match bytes.as_slice() {
        [0xEF, 0xBB, 0xBF, rest @ ..] if std::str::from_utf8(rest).is_ok() => return (String::from_utf8_lossy(rest).into_owned(), false),
        [0xFF, 0xFE, rest @ ..] => return (wide(rest, u16::from_le_bytes), true),
        [0xFE, 0xFF, rest @ ..] => return (wide(rest, u16::from_be_bytes), true),
        _ => {}
    }
    match String::from_utf8(bytes) {
        Ok(text) => (text, false),
        Err(e) => (e.as_bytes().iter().map(|b| if (0x80..0xA0).contains(b) { WESTERN[*b as usize - 0x80] } else { *b as char }).collect(), true),
    }
}

pub fn text(path: &Path) -> Result<(String, bool), String> {
    let bytes = read(path)?;
    if bytes.iter().take(4096).any(|b| *b == 0) && !bytes.starts_with(&[0xFF, 0xFE]) && !bytes.starts_with(&[0xFE, 0xFF]) {
        return Err(format!("{} is not a text file.", path.display()));
    }
    Ok(decode_text(bytes))
}

pub fn folder(path: &Path) -> Result<(), String> {
    retry(|| fs::create_dir_all(path)).map_err(|e| explain(path, &e))
}

/// Replaces a file in one step, so a crash cannot leave half of it.
pub fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    // Saving through a link must change the file it points to, not replace the link.
    let real = if path.is_symlink() { fs::canonicalize(path).unwrap_or_else(|_| path.into()) } else { path.to_path_buf() };
    let path = real.as_path();
    if let Some(parent) = path.parent() {
        folder(parent)?;
    }
    // RoVora's own data can end up read-only when a project is copied from a disc, an archive or a server.
    if path.components().any(|c| c.as_os_str() == ".rovora")
        && let Ok(meta) = fs::metadata(path)
        && meta.permissions().readonly()
    {
        writable(path, &meta);
    }
    // The app and an agent's tool process can save the same file at once, so they never share a temporary name.
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let temp = path.with_file_name(format!(".{name}.{}-{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let staged = retry(|| fs::write(&temp, bytes)).and_then(|()| retry(|| fs::rename(&temp, path)));
    let Err(first) = staged else { return Ok(()) };
    // Some editors allow writing to an open file but not replacing it.
    match in_place(path, bytes) {
        Ok(()) => {
            let _ = fs::remove_file(&temp);
            Ok(())
        }
        Err(Failed::Unchanged) => {
            let _ = fs::remove_file(&temp);
            Err(explain(path, &first))
        }
        Err(Failed::Partly) => Err(format!("{} was only partly saved. The complete version is in {}.", path.display(), temp.display())),
    }
}

#[allow(clippy::permissions_set_readonly_false)]
fn writable(path: &Path, meta: &fs::Metadata) {
    let mut permissions = meta.permissions();
    permissions.set_readonly(false);
    let _ = fs::set_permissions(path, permissions);
}

enum Failed {
    Unchanged,
    Partly,
}

fn in_place(path: &Path, bytes: &[u8]) -> Result<(), Failed> {
    // Nothing is cut before the file is really open.
    let mut file = fs::OpenOptions::new().write(true).open(path).map_err(|_| Failed::Unchanged)?;
    file.write_all(bytes).and_then(|()| file.set_len(bytes.len() as u64)).and_then(|()| file.sync_all()).map_err(|_| Failed::Partly)
}

/// Removes a file. One that is already gone counts as removed.
pub fn remove(path: &Path) -> Result<(), String> {
    match retry(|| fs::remove_file(path)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(explain(path, &e)),
        _ => Ok(()),
    }
}

pub fn rename(from: &Path, to: &Path) -> Result<(), String> {
    retry(|| fs::rename(from, to)).map_err(|e| explain(if from.exists() { to } else { from }, &e))
}

pub fn copy(from: &Path, to: &Path) -> Result<(), String> {
    folder(to.parent().unwrap_or(to))?;
    retry(|| fs::copy(from, to)).map(drop).map_err(|e| explain(if from.exists() { to } else { from }, &e))
}

/// Tries to save in a project folder, so a blocked folder is known before work is lost.
pub fn check_folder(project: &Path) -> Result<(), String> {
    if !project.is_dir() {
        return Err(format!("{} is not there. It may have been moved or renamed.", project.display()));
    }
    let probe: PathBuf = project.join(".rovora").join(format!("access-{}.tmp", std::process::id()));
    folder(&project.join(".rovora"))?;
    retry(|| fs::write(&probe, b"ok")).map_err(|e| explain(&project.join(".rovora"), &e))?;
    remove(&probe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_writers_never_collide() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a/state.json");
        std::thread::scope(|s| {
            for n in 0..8u8 {
                let file = &file;
                s.spawn(move || (0..25).for_each(|_| write(file, &[b'0' + n; 4000]).unwrap()));
            }
        });
        let bytes = fs::read(&file).unwrap();
        assert!(bytes.len() == 4000 && bytes.iter().all(|b| *b == bytes[0]));
        assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 1, "no temporary files stay behind");
    }

    #[cfg(windows)]
    #[test]
    fn a_held_file_is_waited_for_and_then_explained() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Shop.luau");
        fs::write(&file, "old").unwrap();
        let hold = |share: u32| fs::OpenOptions::new().read(true).share_mode(share).open(&file).unwrap();

        // Nobody else may touch it, but only for a moment.
        let held = hold(0);
        let release = std::thread::spawn(move || {
            sleep(Duration::from_millis(120));
            drop(held);
        });
        assert_eq!(read(&file).unwrap(), b"old");
        release.join().unwrap();

        // Open in an editor that allows writing but not replacing.
        let held = hold(3);
        write(&file, b"new").unwrap();
        drop(held);
        assert_eq!(fs::read(&file).unwrap(), b"new");

        // Locked for good: nothing is lost and the reason is clear.
        let held = hold(1);
        let error = write(&file, b"lost").unwrap_err();
        drop(held);
        assert!(error.contains("another program") || error.contains("blocked by Windows"), "{error}");
        assert_eq!((fs::read(&file).unwrap(), fs::read_dir(dir.path()).unwrap().count()), (b"new".to_vec(), 1));
    }

    #[test]
    fn folders_and_missing_files_are_named_for_what_they_are() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read(dir.path()).unwrap_err().contains("is a folder"));
        assert!(read(&dir.path().join("no.txt")).unwrap_err().contains("is not there"));
        assert!(remove(&dir.path().join("no.txt")).is_ok());
        assert!(check_folder(dir.path()).is_ok() && check_folder(&dir.path().join("gone")).is_err());
    }

    #[test]
    #[allow(clippy::permissions_set_readonly_false)]
    fn read_only_is_cleared_for_our_data_and_respected_for_yours() {
        let dir = tempfile::tempdir().unwrap();
        for (name, saved) in [(".rovora/style.json", true), ("src/Main.luau", false)] {
            let file = dir.path().join(name);
            write(&file, b"1").unwrap();
            let mut p = fs::metadata(&file).unwrap().permissions();
            p.set_readonly(true);
            fs::set_permissions(&file, p.clone()).unwrap();
            let result = write(&file, b"2");
            assert_eq!(result.is_ok(), saved || cfg!(not(windows)), "{name}: {result:?}");
            p.set_readonly(false);
            fs::set_permissions(&file, p).unwrap();
        }
    }

    #[test]
    fn old_encodings_open() {
        assert_eq!(decode_text(b"\xEF\xBB\xBFhi".to_vec()), ("hi".into(), false));
        assert_eq!(decode_text(b"\xFF\xFEh\0i\0".to_vec()), ("hi".into(), true));
        assert_eq!(decode_text(b"caf\xE9 \x93ok\x94".to_vec()), ("café “ok”".into(), true));
    }
}
