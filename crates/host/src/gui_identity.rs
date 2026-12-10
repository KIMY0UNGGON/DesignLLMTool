//! The gui role is verified, not claimed. A `client_role: "gui"` hello is accepted only from the application
//! executable (`DesignLLMTool.exe` in the folder of the running host), and never from a process that runs inside
//! one of the host's job objects. Job processes run the host's own executable (the job's MCP bridge is
//! `DesignLLMTool --mcp`), so the executable check alone cannot tell them apart. Job membership can.

use std::path::{Path, PathBuf};

use designllm_bridge::pipe::Pipe;
use designllm_contracts::{DltError, DltResult};

use crate::jobs::JobSupervisor;

/// The application executable: `DesignLLMTool.exe` (`DesignLLMTool` on macOS and Linux), next to the running host executable.
pub const APP_EXECUTABLE: &str = if cfg!(windows) { "DesignLLMTool.exe" } else { "DesignLLMTool" };

/// Verifies a gui hello on `pipe`. Requires a matching per-host capability token (constant-time comparison), the
/// application executable (or a configured test executable), and that the peer is not inside one of the host's jobs.
pub(crate) fn verify_gui_client(
    pipe: &Pipe,
    jobs: &JobSupervisor,
    configured: &[PathBuf],
    expected_token: &str,
    provided_token: Option<&str>,
) -> DltResult<()> {
    let refuse = |why: String| DltError::invalid(format!("client_role gui is refused: {why}"));
    let Some(provided) = provided_token else {
        return Err(refuse("gui capability token is missing".into()));
    };
    if expected_token.is_empty() || !constant_time_eq(provided.as_bytes(), expected_token.as_bytes()) {
        return Err(refuse("gui capability token is invalid".into()));
    }
    let pid = pipe
        .client_process_id()
        .map_err(|e| refuse(format!("the client process could not be identified ({})", e.message)))?;
    let image = pipe
        .client_image_path()
        .map_err(|e| refuse(format!("the client image could not be read ({})", e.message)))?;
    if !allowed_executables(configured).iter().any(|allowed| same_executable(&image, allowed)) {
        return Err(refuse("the client is not the application executable".into()));
    }
    match jobs.owns_pid(pid) {
        Ok(false) => Ok(()),
        Ok(true) => Err(refuse("this process is a runtime of a job or one of its descendants".into())),
        Err(e) => Err(refuse(format!("the job processes could not be checked ({})", e.message))),
    }
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// The executables that may hold the gui role: `configured`, then the application next to the host.
pub(crate) fn allowed_executables(configured: &[PathBuf]) -> Vec<PathBuf> {
    let mut allowed = configured.to_vec();
    if let Some(dir) = std::env::current_exe().ok().as_deref().and_then(Path::parent) {
        allowed.push(dir.join(APP_EXECUTABLE));
    }
    allowed
}

/// Strips the Linux `/proc/<pid>/exe` `" (deleted)"` suffix appended after an in-place upgrade of a running binary.
fn strip_linux_deleted_suffix(path: &Path) -> Option<PathBuf> {
    let text = path.to_str()?;
    text.strip_suffix(" (deleted)").map(PathBuf::from)
}

/// True when both paths name the same file. Both sides are resolved first, so links do not matter, letter case does not
/// matter on Windows and macOS (case-insensitive file systems), and a missing file never matches.
pub(crate) fn same_executable(a: &Path, b: &Path) -> bool {
    let Ok(canon_b) = std::fs::canonicalize(b) else {
        return false;
    };
    let canon_a = match std::fs::canonicalize(a) {
        Ok(path) => path,
        Err(_) => {
            // On Linux, an in-place binary replacement leaves `/proc/<pid>/exe` ending with `" (deleted)"`.
            if cfg!(any(target_os = "linux", target_os = "android")) {
                match strip_linux_deleted_suffix(a).and_then(|stripped| std::fs::canonicalize(&stripped).ok()) {
                    Some(path) => path,
                    None => return false,
                }
            } else {
                return false;
            }
        }
    };
    if cfg!(any(windows, target_os = "macos")) {
        canon_a.to_string_lossy().to_lowercase() == canon_b.to_string_lossy().to_lowercase()
    } else {
        canon_a == canon_b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_file_matches_in_any_letter_case_and_a_missing_file_never_matches() {
        let exe = std::env::current_exe().expect("test executable");
        assert!(same_executable(&exe, &exe));
        if cfg!(any(windows, target_os = "macos")) {
            let shouted = PathBuf::from(exe.to_string_lossy().to_uppercase());
            assert!(same_executable(&exe, &shouted));
        }
        assert!(!same_executable(&exe, Path::new(r"C:\no\such\folder\DesignLLMTool.exe")));
    }

    #[test]
    fn constant_time_eq_and_deleted_suffix_behave_as_expected() {
        assert!(constant_time_eq(b"secret-token-123", b"secret-token-123"));
        assert!(!constant_time_eq(b"secret-token-123", b"secret-token-124"));
        assert!(!constant_time_eq(b"secret", b"secret-longer"));
        assert_eq!(
            strip_linux_deleted_suffix(Path::new("/usr/bin/DesignLLMTool (deleted)")),
            Some(PathBuf::from("/usr/bin/DesignLLMTool"))
        );
        assert_eq!(strip_linux_deleted_suffix(Path::new("/usr/bin/DesignLLMTool")), None);
    }
}
