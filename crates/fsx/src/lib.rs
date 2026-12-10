//! Durable file primitives shared by the workspace: flushing a file, a write-through rename (atomic no-replace where the
//! platform has it), bounded reads, and atomic replacement of a small file (settings, tokens, registries).
//!
//! A leaf crate (std, plus libc on Linux and macOS), so crates that must not depend on `designllm-core` (bridge,
//! desktop, application) use the same writes as the store.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Flush data and metadata of a file (FlushFileBuffers on Windows; needs a writable handle).
pub fn sync_file(path: &Path) -> io::Result<()> {
    OpenOptions::new().write(true).open(path)?.sync_all()
}

/// Same-volume rename. With `replace == false` an existing target makes the call fail with
/// `ErrorKind::AlreadyExists`; there is no check-then-act window for the no-replace case.
#[cfg(windows)]
pub fn rename_durable(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x0000_0001;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x0000_0008;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    fn wide(p: &Path) -> io::Result<Vec<u16>> {
        let absolute = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir()?.join(p) };
        let units: Vec<u16> = absolute.as_os_str().encode_wide().collect();
        fn has_dot_segments(path: &[u16]) -> bool {
            let mut start = 0;
            for end in 0..=path.len() {
                if end == path.len() || path[end] == b'\\' as u16 || path[end] == b'/' as u16 {
                    let component = &path[start..end];
                    if component == [b'.' as u16] || component == [b'.' as u16, b'.' as u16] {
                        return true;
                    }
                    start = end + 1;
                }
            }
            false
        }
        if units.starts_with(&"\\\\?\\".encode_utf16().collect::<Vec<_>>()) {
            let mut extended = units;
            for unit in &mut extended {
                if *unit == b'/' as u16 {
                    *unit = b'\\' as u16;
                }
            }
            if has_dot_segments(&extended) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "verbatim Windows path contains ambiguous '.' or '..' components"));
            }
            return Ok(extended.into_iter().chain(std::iter::once(0)).collect());
        }
        if units.len() <= 259 {
            return Ok(p.as_os_str().encode_wide().chain(std::iter::once(0)).collect());
        }

        let mut normalized = units;
        for unit in &mut normalized {
            if *unit == b'/' as u16 {
                *unit = b'\\' as u16;
            }
        }
        if has_dot_segments(&normalized) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "long Windows path with '.' or '..' components is refused; choose a canonical path"));
        }
        let mut extended: Vec<u16>;
        if normalized.starts_with(&[b'\\' as u16, b'\\' as u16]) {
            extended = "\\\\?\\UNC\\".encode_utf16().collect();
            extended.extend_from_slice(&normalized[2..]);
        } else if normalized.len() >= 3 && normalized[1] == b':' as u16 && normalized[2] == b'\\' as u16 {
            extended = "\\\\?\\".encode_utf16().collect();
            extended.extend_from_slice(&normalized);
        } else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "long Windows path is not an absolute drive or UNC path"));
        }
        if extended.len() >= 32_767 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "long Windows path exceeds the extended path limit"));
        }
        Ok(extended.into_iter().chain(std::iter::once(0)).collect())
    }
    let flags = MOVEFILE_WRITE_THROUGH | if replace { MOVEFILE_REPLACE_EXISTING } else { 0 };
    let (src, dst) = (wide(from)?, wide(to)?);
    // SAFETY: both buffers are NUL-terminated UTF-16 strings that outlive the call.
    let ok = unsafe { MoveFileExW(src.as_ptr(), dst.as_ptr(), flags) };
    if ok == 0 {
        let err = io::Error::last_os_error();
        // ERROR_ALREADY_EXISTS (183) / ERROR_FILE_EXISTS (80)
        if matches!(err.raw_os_error(), Some(183) | Some(80)) {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, err));
        }
        Err(err)
    } else {
        Ok(())
    }
}

/// Same-volume rename with atomic no-replace on Linux and macOS. The parent folder is flushed afterwards, so the new
/// name survives a crash.
#[cfg(not(windows))]
pub fn rename_durable(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    if replace {
        std::fs::rename(from, to)?;
    } else {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt;
            let from = CString::new(from.as_os_str().as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))?;
            let to = CString::new(to.as_os_str().as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))?;
            // SAFETY: both paths are valid NUL-terminated strings for the duration of the call.
            #[cfg(target_os = "linux")]
            let result = unsafe { libc::renameat2(libc::AT_FDCWD, from.as_ptr(), libc::AT_FDCWD, to.as_ptr(), libc::RENAME_NOREPLACE) };
            #[cfg(target_os = "macos")]
            let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
            if result != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            std::fs::hard_link(from, to)?;
            std::fs::remove_file(from)?;
        }
    }
    if let Some(dir) = to.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// Read at most `max` bytes at `offset`; returns (bytes, total file length).
pub fn read_range(path: &Path, offset: u64, max: usize) -> io::Result<(Vec<u8>, u64)> {
    let mut file = File::open(path)?;
    let total = file.metadata()?.len();
    if offset >= total {
        return Ok((Vec::new(), total));
    }
    file.seek(SeekFrom::Start(offset))?;
    let want = usize::try_from((total - offset).min(max as u64)).unwrap_or(max);
    let mut buf = vec![0u8; want];
    file.read_exact(&mut buf)?;
    Ok((buf, total))
}

/// Replaces `path` with `bytes` atomically: readers see the old content or the new content, never a mix, and the new
/// content is on disk when this returns. The bytes go to a new temporary file next to `path` (a name no other writer of
/// this or another process uses), which is flushed and then renamed over `path` with [`rename_durable`]. The temporary
/// file is removed when a step fails.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with(path, bytes, false)
}

/// [`write_atomic`] for a file only the current user may read: on Unix it is created with mode `0600` (on Windows the
/// file takes the ACL of its folder, which is per user for the application's folders).
pub fn write_atomic_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with(path, bytes, true)
}

fn write_atomic_with(path: &Path, bytes: &[u8], private: bool) -> io::Result<()> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the path has no file name"))?;
    let dir = path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    let mut attempt = 0;
    let (temp, mut file) = loop {
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temp = dir.join(format!(".{}.{}-{sequence}-{nanos:x}.tmp", name.to_string_lossy(), std::process::id()));
        let mut options = OpenOptions::new();
        // create_new is O_CREAT|O_EXCL: it never follows a link planted at the temporary name.
        options.write(true).create_new(true);
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = private;
        match options.open(&temp) {
            Ok(file) => break (temp, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && attempt < 16 => attempt += 1,
            Err(error) => return Err(error),
        }
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| replace_with_retry(&temp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

/// `rename_durable(temp, path, true)`. On Windows a replace fails with access denied while another rename onto the same
/// target is in flight (two processes saving one settings file), so that case is retried for up to about half a second.
fn replace_with_retry(temp: &Path, path: &Path) -> io::Result<()> {
    let mut attempt = 0u32;
    loop {
        match rename_durable(temp, path, true) {
            Err(error) if cfg!(windows) && error.kind() == io::ErrorKind::PermissionDenied && attempt < 10 => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(u64::from(attempt) * 10));
            }
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("designllm-fsx-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn an_atomic_write_replaces_the_file_and_leaves_no_temporary_file() {
        let dir = scratch("replace");
        let path = dir.join("settings.json");
        write_atomic(&path, b"first").unwrap();
        write_atomic(&path, b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "only the target remains");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_atomic_writes_never_mix_their_contents() {
        let dir = scratch("concurrent");
        let path = dir.join("registry.json");
        let writers: Vec<_> = (0..8u8)
            .map(|n| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for _ in 0..20 {
                        write_atomic(&path, &[n; 4096]).unwrap();
                    }
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        let content = std::fs::read(&path).unwrap();
        assert_eq!(content.len(), 4096);
        assert!(content.iter().all(|&b| b == content[0]), "one writer's bytes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_private_write_is_readable_by_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("private");
        let path = dir.join("token");
        write_atomic_private(&path, b"secret").unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_no_replace_rename_refuses_an_existing_target() {
        let dir = scratch("noreplace");
        let (from, to) = (dir.join("a"), dir.join("b"));
        std::fs::write(&from, b"a").unwrap();
        std::fs::write(&to, b"b").unwrap();
        assert_eq!(rename_durable(&from, &to, false).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        rename_durable(&from, &to, true).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"a");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
