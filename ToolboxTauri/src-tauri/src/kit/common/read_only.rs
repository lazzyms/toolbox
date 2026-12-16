//! Whether read-only files and folders stop this process, for tests.
//!
//! Several tests make a file or folder read-only and expect a write or removal to fail. Root
//! ignores those permissions, so when the tests run as root (cloud sandboxes and some
//! containers do) the write succeeds and they prove nothing. Those tests return early when
//! `is_enforced` is false.

use std::os::unix::fs::PermissionsExt;
use std::sync::OnceLock;

/// True when this process is refused a write into a read-only folder. Checked once, on a
/// scratch folder of its own.
pub fn is_enforced() -> bool {
    static ENFORCED: OnceLock<bool> = OnceLock::new();
    *ENFORCED.get_or_init(|| {
        let folder = std::env::temp_dir().join(format!("toolbox_read_only_check_{}", std::process::id()));
        let _ = std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("create the read-only check folder");
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).expect("make the check folder read-only");
        let refused = std::fs::write(folder.join("check"), b"").is_err();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).expect("make the check folder writable again");
        std::fs::remove_dir_all(&folder).expect("remove the read-only check folder");
        refused
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn read_only_stops_everyone_but_root() {
        let root = unsafe { libc::geteuid() } == 0;
        assert_eq!(super::is_enforced(), !root);
    }
}
