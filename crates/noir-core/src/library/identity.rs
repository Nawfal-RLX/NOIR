//! Which file is this? A key that stays the same when the file is renamed or moved on its drive.
//!
//! The library uses it to recognise a renamed show folder or a moved episode as the *same* thing,
//! so that watch history, favourites and the rest follow it, instead of treating the new path as a
//! brand-new file and the old one as gone.
//!
//! * Unix: the device and inode numbers.
//! * Windows: the volume serial number and the file ID that NTFS and ReFS keep for the life of a
//!   file (read through a handle opened for attributes only, which does not touch the file's data,
//!   its last-access time, or block anyone else from using it).
//!
//! The key is only ever compared with other keys (together with size and modification time), never
//! shown to the person. `None` means the file system does not say (some network shares), and
//! matching falls back to the folder and file names.

use std::fs;
use std::path::Path;

/// The identity of the file at `path`, whose metadata is `md`.
pub fn file_identity(path: &Path, md: &fs::Metadata) -> Option<String> {
    imp::file_identity(path, md)
}

#[cfg(unix)]
mod imp {
    use std::fs;
    use std::path::Path;

    pub fn file_identity(_path: &Path, md: &fs::Metadata) -> Option<String> {
        use std::os::unix::fs::MetadataExt;
        Some(format!("{}:{}", md.dev(), md.ino()))
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::fs;
    use std::mem::{size_of, zeroed};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;

    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::{
        FileIdInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_INFO, FILE_READ_ATTRIBUTES,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    pub fn file_identity(path: &Path, _md: &fs::Metadata) -> Option<String> {
        // std opens it, so long paths, Unicode names and closing the handle are std's business
        let file = fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .ok()?;
        identity_of(file.as_raw_handle() as HANDLE)
    }

    fn identity_of(handle: HANDLE) -> Option<String> {
        // Windows 8 and later: the 64-bit volume number and the 128-bit file ID, which is the only
        // identity ReFS guarantees to be unique.
        // SAFETY: `handle` is open for the duration of the call, and the buffer is a
        // `FILE_ID_INFO` of exactly the size passed.
        let mut id: FILE_ID_INFO = unsafe { zeroed() };
        let ok = unsafe {
            GetFileInformationByHandleEx(
                handle,
                FileIdInfo,
                std::ptr::addr_of_mut!(id).cast::<c_void>(),
                size_of::<FILE_ID_INFO>() as u32,
            )
        };
        if ok != 0 {
            let bytes = id.FileId.Identifier;
            // an all-zero ID means "not supported here", not a file
            if bytes.iter().any(|b| *b != 0) {
                let mut hex = String::with_capacity(32);
                for b in bytes {
                    hex.push_str(&format!("{b:02x}"));
                }
                return Some(format!("w{:016x}:{hex}", id.VolumeSerialNumber));
            }
        }
        // Older systems and unusual file systems: the 32-bit volume serial and the 64-bit index.
        // SAFETY: as above, with a `BY_HANDLE_FILE_INFORMATION`.
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { zeroed() };
        if unsafe { GetFileInformationByHandle(handle, &mut info) } == 0 {
            return None;
        }
        let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        (index != 0).then(|| format!("w{:08x}:{index:016x}", info.dwVolumeSerialNumber))
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    use std::fs;
    use std::path::Path;

    pub fn file_identity(_path: &Path, _md: &fs::Metadata) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(path: &Path) -> Option<String> {
        file_identity(path, &fs::metadata(path).unwrap())
    }

    #[test]
    fn a_file_keeps_its_identity_when_it_is_renamed_or_moved() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("Show.S01E01.mkv");
        fs::write(&a, b"0123456789").unwrap();
        let before = key(&a);
        assert!(before.is_some(), "a local drive must tell files apart");
        let renamed = dir.path().join("Show - S01E01 - Pilot.mkv");
        fs::rename(&a, &renamed).unwrap();
        assert_eq!(key(&renamed), before, "a rename is the same file");
        fs::create_dir(dir.path().join("Season 1")).unwrap();
        let moved = dir.path().join("Season 1").join("Pilot.mkv");
        fs::rename(&renamed, &moved).unwrap();
        assert_eq!(
            key(&moved),
            before,
            "a move within the drive is the same file"
        );
    }

    #[test]
    fn different_files_have_different_identities_and_copies_are_new_files() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.mkv");
        let b = dir.path().join("b.mkv");
        fs::write(&a, b"same bytes").unwrap();
        fs::write(&b, b"same bytes").unwrap();
        assert_ne!(key(&a), key(&b), "equal content does not make one file");
        let copy = dir.path().join("copy.mkv");
        fs::copy(&a, &copy).unwrap();
        assert_ne!(key(&a), key(&copy));
    }

    #[test]
    fn a_folder_that_is_renamed_keeps_the_identity_of_what_is_inside() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("Breaking Bad,series");
        fs::create_dir(&old).unwrap();
        fs::write(old.join("S01E01.mkv"), b"x").unwrap();
        let before = key(&old.join("S01E01.mkv"));
        let new = dir.path().join("Breaking Bad (2008),series");
        fs::rename(&old, &new).unwrap();
        assert_eq!(key(&new.join("S01E01.mkv")), before);
    }

    #[test]
    fn a_file_in_use_by_a_player_can_still_be_identified() {
        // a video that is playing (or being copied) is open elsewhere: reading its identity must
        // neither fail nor stop the other user
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("playing.mkv");
        fs::write(&a, b"0123456789").unwrap();
        let held = fs::File::open(&a).unwrap();
        assert!(key(&a).is_some());
        drop(held);
    }

    #[cfg(windows)]
    #[test]
    fn windows_keys_name_the_volume_and_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.mkv");
        fs::write(&a, b"x").unwrap();
        let k = key(&a).unwrap();
        // (the 128-bit ID form is `w<16 hex>:<32 hex>`; the older form is `w<8 hex>:<16 hex>`)
        eprintln!("windows file identity: {k}");
        assert!(k.starts_with('w') && k.contains(':'), "unexpected key {k}");
    }
}
