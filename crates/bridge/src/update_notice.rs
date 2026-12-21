//! A newer DesignLLMTool release, told to the agent once per MCP connection. The check itself runs in the application
//! (`designllm_application::update_check`) on a background thread; it fills the slot at most once, and the server adds the
//! notice to the first successful tool result after that. Nothing is downloaded or replaced. The steps it gives depend on
//! how the running copy was installed ([`Install`]).

use std::path::Path;
use std::sync::{Arc, OnceLock};

use serde_json::{json, Value};

/// A release newer than this build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    /// The newer version, without the tag's `v` (for example `0.1.2`).
    pub latest: String,
    /// This build's version.
    pub current: String,
    /// The release page.
    pub html_url: String,
}

/// Set at most once, by the background update check; empty while no newer release is known.
pub type UpdateSlot = Arc<OnceLock<UpdateInfo>>;

/// How the running copy was installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Install {
    /// By the Windows setup (`DesignLLMTool-<version>-setup-win-x64.exe`): the newer setup updates it.
    Setup,
    /// From a clone with `install.sh` or `install.ps1`, or any other way.
    Clone,
}

/// The setup's AppId, as `packaging/windows/DesignLLMTool.iss` defines it (`AppGuid`).
pub const SETUP_APP_ID: &str = "{7120ED72-9989-4D1F-BF49-A7C1AED53C61}";

impl Install {
    /// The running executable's: [`Install::Setup`] when the setup's uninstall entry for the current user
    /// (`HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\<AppId>_is1`, value `Inno Setup: App Path`) names the folder
    /// the executable is in. Anything else, including every macOS and Linux copy, is [`Install::Clone`].
    pub fn running() -> Self {
        match (std::env::current_exe(), setup_app_path()) {
            (Ok(exe), Some(app)) if installed_in(&exe, &app) => Install::Setup,
            _ => Install::Clone,
        }
    }
}

impl UpdateInfo {
    /// The text block added to a tool result.
    pub fn notice_text(&self, install: Install) -> String {
        match install {
            Install::Setup => format!(
                "DesignLLMTool {} is available (this is {}). To update: run \"{}\" from the release page; it installs over this copy. Then restart the AI client. {}",
                self.latest,
                self.current,
                self.setup_file(),
                self.html_url
            ),
            Install::Clone => format!(
                "DesignLLMTool {} is available (this is {}). To update: in the DesignLLMTool clone run \"git pull\" then \"./install.sh\" (macOS/Linux) or \"powershell -ExecutionPolicy Bypass -File .\\install.ps1\" (Windows), and restart the AI client. {}",
                self.latest, self.current, self.html_url
            ),
        }
    }

    /// The `update_available` field added to the result's `structuredContent`.
    pub fn structured(&self, install: Install) -> Value {
        let how_to_update = match install {
            Install::Setup => format!("Run {} from the release page; it installs over this copy. Restart the AI client.", self.setup_file()),
            Install::Clone => "In the DesignLLMTool clone: git pull, then ./install.sh (macOS/Linux) or install.ps1 (Windows); restart the AI client.".to_string(),
        };
        json!({
            "latest_version": self.latest,
            "current_version": self.current,
            "url": self.html_url,
            "how_to_update": how_to_update,
        })
    }

    /// The newer release's setup, as the release build names it.
    fn setup_file(&self) -> String {
        format!("DesignLLMTool-{}-setup-win-x64.exe", self.latest)
    }
}

/// Whether `exe` is in the folder `app` (both resolved, compared without regard to case as Windows paths are).
fn installed_in(exe: &Path, app: &Path) -> bool {
    let resolved = |path: &Path| std::fs::canonicalize(path).ok().map(|path| path.to_string_lossy().to_lowercase());
    match (exe.parent().and_then(resolved), resolved(app)) {
        (Some(folder), Some(app)) => folder == app,
        _ => false,
    }
}

/// The folder the setup installed into, from its uninstall entry for the current user; `None` when there is none.
#[cfg(windows)]
fn setup_app_path() -> Option<std::path::PathBuf> {
    let key = format!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{SETUP_APP_ID}_is1");
    user_registry_text(&key, "Inno Setup: App Path").map(Into::into)
}

/// The string value `value` of the key `key` under HKEY_CURRENT_USER; `None` when either is missing, the value is not a
/// string, or it is empty.
#[cfg(windows)]
fn user_registry_text(key: &str, value: &str) -> Option<std::ffi::OsString> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};

    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (key, value) = (wide(key), wide(value));
    // Long enough for any Windows path, with its terminating null.
    let mut buffer = vec![0u16; 32_768];
    let mut bytes = u32::try_from(buffer.len() * 2).ok()?;
    // SAFETY: the key and value names are null-terminated, and `bytes` is the size of `buffer` in bytes, which
    // RegGetValueW does not write past; RRF_RT_REG_SZ makes it null-terminate what it returns.
    let status = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buffer.as_mut_ptr().cast(), &mut bytes)
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    buffer.truncate(bytes as usize / 2);
    while buffer.last() == Some(&0) {
        buffer.pop();
    }
    (!buffer.is_empty()).then(|| std::ffi::OsString::from_wide(&buffer))
}

#[cfg(not(windows))]
fn setup_app_path() -> Option<std::path::PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> UpdateInfo {
        UpdateInfo { latest: "0.2.0".into(), current: "0.1.1".into(), html_url: "https://github.com/KIMY0UNGGON/DesignLLMTool/releases/tag/v0.2.0".into() }
    }

    #[test]
    fn a_setup_copy_is_told_to_run_the_newer_setup_and_nothing_about_a_clone() {
        assert_eq!(
            info().notice_text(Install::Setup),
            "DesignLLMTool 0.2.0 is available (this is 0.1.1). To update: run \"DesignLLMTool-0.2.0-setup-win-x64.exe\" from the release page; it installs over this copy. Then restart the AI client. https://github.com/KIMY0UNGGON/DesignLLMTool/releases/tag/v0.2.0"
        );
        assert_eq!(
            info().structured(Install::Setup)["how_to_update"],
            "Run DesignLLMTool-0.2.0-setup-win-x64.exe from the release page; it installs over this copy. Restart the AI client."
        );
    }

    #[test]
    fn a_clone_copy_is_told_the_clone_steps_and_nothing_about_the_setup() {
        let text = info().notice_text(Install::Clone);
        assert!(text.contains("git pull") && text.contains("install.ps1") && !text.contains("setup"), "{text}");
        let how = info().structured(Install::Clone)["how_to_update"].as_str().unwrap().to_string();
        assert!(how.contains("git pull") && !how.contains("setup"), "{how}");
    }

    #[test]
    fn the_app_id_is_the_one_the_setup_script_installs_under() {
        let script = include_str!("../../../packaging/windows/DesignLLMTool.iss");
        let guid = SETUP_APP_ID.trim_start_matches('{').trim_end_matches('}');
        assert!(script.contains(&format!("#define AppGuid \"{guid}\"")), "packaging/windows/DesignLLMTool.iss names another AppId");
    }

    #[cfg(windows)]
    #[test]
    fn a_missing_registry_key_or_value_reads_as_none() {
        assert_eq!(user_registry_text("Software\\DesignLLMTool test key that does not exist", "Inno Setup: App Path"), None);
        assert_eq!(user_registry_text("Software\\Microsoft\\Windows\\CurrentVersion", "DesignLLMTool test value that does not exist"), None);
    }

    #[test]
    fn only_an_executable_inside_the_setup_folder_counts_as_installed_by_it() {
        let root = std::env::temp_dir().join(format!("designllm-update-notice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let app = root.join("DesignLLMTool");
        let other = root.join("DesignLLMTool-0.1.8-mcp-win-x64");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::create_dir_all(app.join("bin")).unwrap();
        let exe = app.join("DesignLLMTool.exe");

        assert!(installed_in(&exe, &app));
        assert!(installed_in(&exe, &root.join("DesignLLMTool").join(".")), "the same folder, written another way");
        assert!(!installed_in(&other.join("DesignLLMTool.exe"), &app), "a copy elsewhere");
        assert!(!installed_in(&app.join("bin").join("DesignLLMTool.exe"), &app), "a subfolder is not the install folder");
        assert!(!installed_in(&exe, &root.join("missing")), "a setup folder that is gone");
        #[cfg(windows)]
        assert!(installed_in(&exe, Path::new(&app.to_string_lossy().to_uppercase())), "Windows paths ignore case");

        let _ = std::fs::remove_dir_all(&root);
    }
}
