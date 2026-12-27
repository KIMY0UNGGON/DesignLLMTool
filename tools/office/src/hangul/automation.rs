//! A single lock coordinates these commands with the existing Hangul measurements.
use crate::{
    args,
    com::Com,
    session::{App, Session},
};
use anyhow::{bail, ensure, Context, Result};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows::{
    core::{w, PWSTR},
    Win32::{Foundation::ERROR_NO_MORE_ITEMS, System::Registry::*},
};

pub(super) struct Lock(PathBuf);
impl Lock {
    pub fn acquire() -> Result<Self> {
        let path = std::env::var_os("DLT_HANGUL_LOCK")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("dlt-hangul.lock"));
        let start = Instant::now();
        loop {
            match fs::create_dir(&path) {
                Ok(()) => {
                    let lock = Self(path);
                    fs::write(
                        lock.0.join("owner.txt"),
                        format!("office pid {}\n", std::process::id()),
                    )?;
                    return Ok(lock);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    ensure!(
                        start.elapsed() < Duration::from_secs(2400),
                        "Hangul lock held at {}",
                        path.display()
                    );
                    std::thread::sleep(Duration::from_secs(2));
                }
                Err(e) => return Err(e.into()),
            }
        }
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join("owner.txt"));
        let _ = fs::remove_dir(&self.0);
    }
}

fn modules() -> Result<Vec<String>> {
    let mut key = HKEY::default();
    let mut names = vec!["FilePathCheckerModule".to_owned()];
    // SAFETY: the value-name buffer is writable for the supplied capacity. The handle
    // is closed before returning on success or error. Only registered names are read.
    unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!(r"Software\HNC\HwpAutomation\Modules"),
            None,
            KEY_QUERY_VALUE,
            &mut key,
        )
        .ok()
        .context("no registered Hangul file path checker")?;
        let mut buffer = [0u16; 16384];
        for i in 0.. {
            let mut len = buffer.len() as u32;
            let status = RegEnumValueW(
                key,
                i,
                Some(PWSTR(buffer.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            );
            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            if let Err(error) = status.ok() {
                let _ = RegCloseKey(key);
                return Err(error.into());
            }
            let name = String::from_utf16_lossy(&buffer[..len as usize]);
            if name != "FilePathCheckerModule" {
                names.push(name);
            }
        }
        RegCloseKey(key).ok()?;
    }
    Ok(names)
}

pub(super) fn run<T>(seconds: u64, f: impl FnOnce(&Com) -> Result<T>) -> Result<T> {
    let names = modules()?;
    Session::run(App::Hangul, seconds, |session| {
        session
            .obj("XHwpWindows")?
            .at("Item", args![0])?
            .object()?
            .set("Visible", false)?;
        let version = session.get("Version")?.string()?;
        eprintln!("Hangul {version}, PID {}", session.pid);
        for name in names {
            if session
                .call("RegisterModule", args!["FilePathCheckDLL", name])?
                .bool()?
            {
                return f(session);
            }
        }
        bail!("no registered Hangul file path checker worked")
    })
}

pub(super) fn open(h: &Com, path: &Path) -> Result<()> {
    ensure!(path.is_file(), "missing input {}", path.display());
    let format = if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("hwpx"))
    {
        "HWPX"
    } else {
        "HWP"
    };
    h.call("Clear", args![1])?;
    ensure!(
        h.obj("XHwpDocuments")?.get("Count")?.i32()? == 1,
        "unexpected document count"
    );
    ensure!(
        h.call(
            "Open",
            args![
                std::path::absolute(path)?.to_string_lossy().as_ref(),
                format,
                "forceopen:true"
            ]
        )?
        .bool()?,
        "open failed: {}",
        path.display()
    );
    Ok(())
}
pub(super) fn save(h: &Com, path: &Path, format: &str) -> Result<()> {
    ensure!(
        h.call(
            "SaveAs",
            args![
                std::path::absolute(path)?.to_string_lossy().as_ref(),
                format,
                ""
            ]
        )
        .with_context(|| format!("save {}", path.display()))?
        .bool()?,
        "save failed: {}",
        path.display()
    );
    Ok(())
}

pub(super) fn controls(h: &Com) -> Result<Vec<(String, Com)>> {
    let mut item = h.get("HeadCtrl")?;
    let mut result = Vec::new();
    while !item.is_empty() {
        let ctrl = item.object()?;
        item = ctrl.get("Next")?;
        result.push((ctrl.get("CtrlID")?.string()?.trim().to_string(), ctrl));
    }
    Ok(result)
}
pub(super) fn action(h: &Com, name: &str) -> Result<()> {
    h.obj("HAction")?.call("Run", args![name])?;
    Ok(())
}
pub(super) fn item(obj: &Com, name: &str) -> Result<i32> {
    obj.at("Item", args![name])?.i32()
}

/// Native-edit observations are pinned to the build used for both axis fixtures.
pub(super) fn native_session<T>(f: impl FnOnce(&Com) -> Result<T>) -> Result<T> {
    run(18, |h| {
        let version = h.get("Version")?.string()?;
        ensure!(
            version.replace(' ', "") == "11,0,0,9083",
            "unexpected Hangul version {version}"
        );
        h.call("SetMessageBoxMode", args![0x10])?;
        f(h)
    })
}
