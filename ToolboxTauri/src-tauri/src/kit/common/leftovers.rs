use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

const STALE_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
const RESWEEP_AFTER: Duration = Duration::from_secs(60 * 60);

/// When each folder was last swept, behind a lock of its own.
type Registry = Mutex<Option<HashMap<PathBuf, Arc<Mutex<Option<Instant>>>>>>;

/// Sweeps the folder a reservation is about to claim in. A batch reserves many
/// outputs in one folder, so each folder is swept at most once an hour; an item
/// only becomes stale after a day, so that delays its removal by an hour at most.
pub(crate) fn sweep_before_reserving(directory: &Path) {
    static SWEPT: Registry = Mutex::new(None);
    sweep_once(&SWEPT, directory, Instant::now(), || sweep(directory, SystemTime::now()));
}

/// Runs `sweep` for `directory` unless it ran there within the hour. The folder's
/// own lock is held while sweeping, so no parallel reservation claims in that
/// folder before its stale claims are gone, while the shared lock is held only to
/// find the folder, so sweeps elsewhere do not wait. Adding a folder drops the
/// records of folders swept more than an hour ago that nothing is using.
fn sweep_once(registry: &Registry, directory: &Path, now: Instant, sweep: impl FnOnce()) {
    let fresh = |last: &Option<Instant>| last.is_some_and(|last| now.saturating_duration_since(last) < RESWEEP_AFTER);
    let folder = {
        let mut folders = registry.lock().unwrap_or_else(PoisonError::into_inner);
        let folders = folders.get_or_insert_with(HashMap::new);
        if !folders.contains_key(directory) {
            folders.retain(|_, folder| Arc::strong_count(folder) > 1 || folder.try_lock().is_ok_and(|last| fresh(&last)));
            folders.insert(directory.to_path_buf(), Arc::default());
        }
        Arc::clone(&folders[directory])
    };
    let mut last = folder.lock().unwrap_or_else(PoisonError::into_inner);
    if fresh(&last) {
        return;
    }
    sweep();
    *last = Some(now);
}

/// Removes crash leftovers that Toolbox can prove are its own from `directory`:
/// marked items last modified more than a day before `now`. Anything unmarked,
/// younger, of the wrong kind or unreadable is kept, and failures are ignored.
pub(crate) fn sweep(directory: &Path, now: SystemTime) {
    let Ok(entries) = std::fs::read_dir(directory) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(kind) = name.to_str().and_then(marked_kind) else { continue };
        let path = entry.path();
        let Ok(metadata) = std::fs::symlink_metadata(&path) else { continue };
        let stale = metadata.modified().ok().and_then(|modified| now.duration_since(modified).ok()).is_some_and(|age| age > STALE_AFTER);
        if !stale {
            continue;
        }
        let _ = match kind {
            Kind::File if metadata.file_type().is_file() => std::fs::remove_file(&path),
            Kind::Folder if metadata.file_type().is_dir() => std::fs::remove_dir_all(&path),
            _ => Ok(()),
        };
    }
}

/// A leading dot does not hide a file on Windows, so claims and staging folders
/// get the hidden attribute there. Temporary files stay visible: helpers such as
/// qpdf open their output with a truncating create, which Windows refuses on a
/// hidden file. A failure leaves the item visible and is otherwise ignored.
#[cfg(windows)]
pub(crate) fn set_hidden(path: &Path, hidden: bool) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, INVALID_FILE_ATTRIBUTES};

    let wide = path.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<u16>>();
    let attributes = unsafe { GetFileAttributesW(wide.as_ptr()) };
    if attributes == INVALID_FILE_ATTRIBUTES {
        return;
    }
    let wanted = if hidden { attributes | FILE_ATTRIBUTE_HIDDEN } else { attributes & !FILE_ATTRIBUTE_HIDDEN };
    if wanted != attributes {
        unsafe { SetFileAttributesW(wide.as_ptr(), wanted) };
    }
}

#[cfg(not(windows))]
pub(crate) fn set_hidden(_path: &Path, _hidden: bool) {}

enum Kind { File, Folder }

/// Recognises only the exact names `OutputNaming` and the folder write check create:
/// `.{name}.toolbox-reservation`, `.{stem}.toolbox-tmp-{n}-{n}[.{ext}]`,
/// `.{name}.toolbox-staging-{n}-{n}` and `.toolbox-write-check-{n}-{n}`.
fn marked_kind(name: &str) -> Option<Kind> {
    if let Some(rest) = name.strip_prefix(".toolbox-write-check-") {
        return is_counter_pair(rest).then_some(Kind::File);
    }
    let rest = name.strip_prefix('.')?;
    if rest.strip_suffix(".toolbox-reservation").is_some_and(|output| !output.is_empty()) {
        return Some(Kind::File);
    }
    if let Some((_, tail)) = rest.rsplit_once(".toolbox-staging-") {
        return is_counter_pair(tail).then_some(Kind::Folder);
    }
    let (_, tail) = rest.rsplit_once(".toolbox-tmp-")?;
    let counters = match tail.split_once('.') {
        Some((counters, extension)) if !extension.is_empty() && !extension.contains('.') => counters,
        Some(_) => return None,
        None => tail,
    };
    is_counter_pair(counters).then_some(Kind::File)
}

fn is_counter_pair(value: &str) -> bool {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    value.split_once('-').is_some_and(|(first, second)| digits(first) && digits(second))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Duration;

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    fn sandbox(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("toolbox-leftovers-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn entry_names(directory: &Path) -> std::collections::BTreeSet<String> {
        std::fs::read_dir(directory).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect()
    }

    fn registry() -> Registry {
        Mutex::new(None)
    }

    #[test]
    fn a_reservation_waits_for_its_folders_sweep_and_the_folder_is_swept_once() {
        let registry = std::sync::Arc::new(registry());
        let events = std::sync::Arc::new(Mutex::new(Vec::new()));
        let (started_sender, started) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let now = Instant::now();
        let sweeper = {
            let (registry, events) = (registry.clone(), events.clone());
            std::thread::spawn(move || sweep_once(&registry, Path::new("/batch"), now, || {
                started_sender.send(()).unwrap();
                released.recv().unwrap();
                events.lock().unwrap().push("swept");
            }))
        };
        started.recv().unwrap();
        let waiter = {
            let (registry, events) = (registry.clone(), events.clone());
            std::thread::spawn(move || {
                sweep_once(&registry, Path::new("/batch"), now, || events.lock().unwrap().push("swept again"));
                events.lock().unwrap().push("claimed");
            })
        };
        std::thread::sleep(Duration::from_millis(50));
        assert!(events.lock().unwrap().is_empty(), "a reservation in the folder claimed before its sweep finished");
        release.send(()).unwrap();
        sweeper.join().unwrap();
        waiter.join().unwrap();
        assert_eq!(*events.lock().unwrap(), ["swept", "claimed"]);
    }

    #[test]
    fn a_sweep_in_one_folder_does_not_hold_up_reservations_in_another() {
        let registry = std::sync::Arc::new(registry());
        let (started_sender, started) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let now = Instant::now();
        let sweeper = {
            let registry = registry.clone();
            std::thread::spawn(move || sweep_once(&registry, Path::new("/slow"), now, || {
                started_sender.send(()).unwrap();
                released.recv().unwrap();
            }))
        };
        started.recv().unwrap();
        let mut swept_other = false;
        sweep_once(&registry, Path::new("/other"), now, || swept_other = true);
        assert!(swept_other);
        release.send(()).unwrap();
        sweeper.join().unwrap();
    }

    #[test]
    fn folders_are_swept_again_after_an_hour_and_older_records_are_dropped() {
        let registry = registry();
        let start = Instant::now();
        let mut sweeps = 0;
        for folder in ["/a", "/b", "/a"] {
            sweep_once(&registry, Path::new(folder), start, || sweeps += 1);
        }
        assert_eq!(sweeps, 2, "a folder is swept once within the hour");

        let later = start + RESWEEP_AFTER + Duration::from_secs(1);
        sweep_once(&registry, Path::new("/a"), later, || sweeps += 1);
        assert_eq!(sweeps, 3, "a folder is swept again after an hour");
        sweep_once(&registry, Path::new("/c"), later, || sweeps += 1);
        let recorded = registry.lock().unwrap().as_ref().unwrap().keys().cloned().collect::<std::collections::BTreeSet<_>>();
        assert_eq!(recorded, [PathBuf::from("/a"), PathBuf::from("/c")].into(), "the stale record of /b is dropped");
    }

    #[test]
    fn claims_older_than_a_day_are_removed_and_younger_ones_kept() {
        let root = sandbox("claim-age");
        std::fs::write(root.join(".report.pdf.toolbox-reservation"), b"").unwrap();

        sweep(&root, SystemTime::now() + DAY - Duration::from_secs(60));
        assert!(root.join(".report.pdf.toolbox-reservation").exists());

        sweep(&root, SystemTime::now() + DAY + Duration::from_secs(60));
        assert!(entry_names(&root).is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stale_temporary_files_staging_folders_and_write_checks_are_removed() {
        let root = sandbox("kinds");
        std::fs::write(root.join(".report.toolbox-tmp-1764633600000000000-0.pdf"), b"half").unwrap();
        std::fs::write(root.join(".notes.toolbox-tmp-1764633600000000000-12"), b"half").unwrap();
        std::fs::create_dir_all(root.join(".icons.toolbox-staging-1764633600000000000-3/ios")).unwrap();
        std::fs::write(root.join(".icons.toolbox-staging-1764633600000000000-3/ios/icon.png"), b"png").unwrap();
        std::fs::write(root.join(".toolbox-write-check-4242-7"), b"").unwrap();

        sweep(&root, SystemTime::now() + DAY + Duration::from_secs(60));

        assert!(entry_names(&root).is_empty(), "left {:?}", entry_names(&root));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unmarked_look_alike_and_wrong_kind_items_are_never_removed() {
        let root = sandbox("untouched");
        for file in [
            "report.pdf",
            ".DS_Store",
            "notes.toolbox-tmp-1-2.txt",
            ".notes.toolbox-tmp-1-2.tar.gz",
            ".notes.toolbox-tmp-1.txt",
            ".notes.toolbox-tmp-a-2.txt",
            ".toolbox-reservation",
            "report.pdf.toolbox-reservation",
            ".report.pdf.toolbox-reservation.bak",
            ".icons.toolbox-staging-1-2",
            ".toolbox-write-check-1",
        ] {
            std::fs::write(root.join(file), b"user data").unwrap();
        }
        for folder in [".x.toolbox-staging-old", ".report.pdf.toolbox-reservation", ".a.toolbox-tmp-1-2.pdf", "nested"] {
            std::fs::create_dir(root.join(folder)).unwrap();
        }
        std::fs::write(root.join("nested/.inner.pdf.toolbox-reservation"), b"").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("report.pdf"), root.join(".linked.pdf.toolbox-reservation")).unwrap();
        let before = entry_names(&root);

        sweep(&root, SystemTime::now() + DAY * 30);

        assert_eq!(entry_names(&root), before);
        assert!(root.join("nested/.inner.pdf.toolbox-reservation").exists());
        assert_eq!(std::fs::read(root.join("report.pdf")).unwrap(), b"user data");
        std::fs::remove_dir_all(root).unwrap();
    }
}
