use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

const STALE_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
const RESWEEP_AFTER: Duration = Duration::from_secs(60 * 60);

/// Sweeps the folder a reservation is about to claim in. A batch reserves many
/// outputs in one folder, so each folder is swept at most once an hour; an item
/// only becomes stale after a day, so that delays its removal by an hour at most.
/// The lock is held while sweeping, so no parallel reservation claims in a folder
/// before its stale claims are gone.
pub(crate) fn sweep_before_reserving(directory: &Path) {
    static SWEPT: Mutex<Option<HashMap<PathBuf, Instant>>> = Mutex::new(None);
    let mut swept = SWEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let swept = swept.get_or_insert_with(HashMap::new);
    if swept.get(directory).is_some_and(|last| last.elapsed() < RESWEEP_AFTER) {
        return;
    }
    sweep(directory, SystemTime::now());
    swept.insert(directory.to_path_buf(), Instant::now());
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
