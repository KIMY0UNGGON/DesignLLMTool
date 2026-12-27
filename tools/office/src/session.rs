//! Refuse existing sessions before changing settings. The watchdog owns a process
//! handle for its entire lifetime, so PID reuse cannot redirect cleanup.
use crate::com::Com;
use anyhow::{ensure, Context, Result};
use std::{
    collections::HashMap,
    mem::size_of,
    ops::Deref,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::*,
    System::{Diagnostics::ToolHelp::*, Threading::*},
    UI::WindowsAndMessaging::*,
};

struct Handle(HANDLE);
// SAFETY: process and snapshot handles are valid across threads and have one owner.
unsafe impl Send for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn processes() -> Result<HashMap<u32, String>> {
    let mut out = HashMap::new();
    unsafe {
        let snap = Handle(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?);
        let mut e = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        Process32FirstW(snap.0, &mut e)?;
        loop {
            let end = e
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(e.szExeFile.len());
            out.insert(
                e.th32ProcessID,
                String::from_utf16_lossy(&e.szExeFile[..end]),
            );
            if let Err(err) = Process32NextW(snap.0, &mut e) {
                if err.code() != ERROR_NO_MORE_FILES.to_hresult() {
                    return Err(err.into());
                }
                break;
            }
        }
    }
    Ok(out)
}

impl Handle {
    fn watch(self, done: mpsc::Receiver<()>, timeout: Duration) -> bool {
        let expired = done.recv_timeout(timeout).is_err();
        unsafe {
            match WaitForSingleObject(self.0, if expired { 0 } else { 6000 }) {
                WAIT_OBJECT_0 => return !expired,
                WAIT_TIMEOUT => {
                    let _ = TerminateProcess(self.0, 1);
                    let _ = WaitForSingleObject(self.0, 5000);
                }
                _ => {}
            }
        }
        false
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum App {
    Word,
    Excel,
    Hangul,
}
pub struct Session {
    app: Option<Com>,
    kind: App,
    pub pid: u32,
    stop: mpsc::Sender<()>,
    watchdog: Option<thread::JoinHandle<bool>>,
}
impl Deref for Session {
    type Target = Com;
    fn deref(&self) -> &Com {
        self.app.as_ref().unwrap()
    }
}
impl Session {
    pub(crate) fn start(kind: App, seconds: u64) -> Result<Self> {
        crate::com::with_startup_deadline(Duration::from_secs(seconds.min(30)), || {
            Self::activate(kind, seconds)
        })
    }
    fn activate(kind: App, seconds: u64) -> Result<Self> {
        let start = Instant::now();
        let (prog, exe) = match kind {
            App::Word => ("Word.Application", "WINWORD.EXE"),
            App::Excel => ("Excel.Application", "EXCEL.EXE"),
            App::Hangul => ("HWPFrame.HwpObject", "Hwp.exe"),
        };
        let old = processes()?;
        let app = Com::create(prog)?;

        struct Blank(Com);
        impl Drop for Blank {
            fn drop(&mut self) {
                let _ = self.0.call("Close", &[0.into()]);
            }
        }
        let mut blank = None;
        let raw = match kind {
            App::Word => {
                ensure!(
                    !app.get("Visible")?.bool()? && app.obj("Documents")?.get("Count")?.i32()? == 0,
                    "Word is in use"
                );
                let doc = Blank(app.obj("Documents")?.call("Add", &[])?.object()?);
                let hwnd = doc
                    .0
                    .obj("Windows")?
                    .at("Item", &[1.into()])?
                    .object()?
                    .get("Hwnd")?;
                blank = Some(doc);
                hwnd
            }
            App::Excel => {
                ensure!(
                    !app.get("Visible")?.bool()? && app.obj("Workbooks")?.get("Count")?.i32()? == 0,
                    "Excel is in use"
                );
                app.get("Hwnd")?
            }
            App::Hangul => app
                .obj("XHwpWindows")?
                .at("Item", &[0.into()])?
                .object()?
                .get("WindowHandle")?,
        };
        let hwnd = HWND(raw.i32()? as isize as _);
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        ensure!(
            pid != 0 && !old.contains_key(&pid),
            "refusing existing or unknown {exe} PID {pid}"
        );
        let handle =
            Handle(unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, pid)? });
        ensure!(
            processes()?
                .get(&pid)
                .is_some_and(|s| s.eq_ignore_ascii_case(exe)),
            "unexpected process for {prog}"
        );
        let mut owner = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut owner));
        }
        ensure!(
            owner == pid,
            "automation window owner changed during startup"
        );
        if kind == App::Hangul {
            ensure!(
                !unsafe { IsWindowVisible(hwnd) }.as_bool(),
                "Hangul window is visible"
            );
        }
        let (stop, rx) = mpsc::channel();
        let mut timeout = Duration::from_secs(seconds);
        if kind == App::Hangul {
            timeout = timeout.saturating_sub(start.elapsed());
        }
        let watchdog = Some(thread::spawn(move || handle.watch(rx, timeout)));
        let session = Self {
            app: Some(app),
            kind,
            pid,
            stop,
            watchdog,
        };
        drop(blank);
        if kind != App::Hangul {
            session.set("Visible", false)?;
            if kind == App::Word {
                session.set("DisplayAlerts", 0)?;
            } else {
                session.set("DisplayAlerts", false)?;
            }
            session.set("AutomationSecurity", 3)?;
        }
        Ok(session)
    }
    fn close(&mut self) -> Result<()> {
        let Some(app) = self.app.take() else {
            return Ok(());
        };
        if self.kind == App::Hangul {
            let _ = app.call("Clear", &[1.into()]);
        }
        let quit = if self.kind == App::Word {
            app.call("Quit", &[0.into()])
        } else {
            app.call("Quit", &[])
        };
        drop(app);
        let _ = self.stop.send(());
        let normal = self.watchdog.take().unwrap().join().unwrap_or(false);
        ensure!(
            normal,
            "PID {} timed out or did not exit normally",
            self.pid
        );
        quit.context("Quit")?;
        Ok(())
    }
    pub fn run<T>(kind: App, seconds: u64, f: impl FnOnce(&Session) -> Result<T>) -> Result<T> {
        let mut session = Self::start(kind, seconds)?;
        let result = f(&session)?;
        session.close()?;
        Ok(result)
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        if let Err(e) = self.close() {
            eprintln!("{e:#}")
        }
    }
}
