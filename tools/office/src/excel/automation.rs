use crate::{
    args,
    com::{Com, V},
    session::{App, Session},
};
use anyhow::{bail, ensure, Result};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs,
    path::{absolute, Path, PathBuf},
    sync::mpsc,
    thread,
    time::Duration,
};
use windows::{
    core::BOOL,
    Win32::{Foundation::*, UI::WindowsAndMessaging::*},
};

struct Dialogs {
    pid: u32,
    titles: Vec<String>,
}
unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
    // EnumWindows invokes this synchronously with the pointer supplied by monitor.
    let dialogs = &mut *(data.0 as *mut Dialogs);
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    let mut buf = [0; 512];
    if pid == dialogs.pid && IsWindowVisible(hwnd).as_bool() {
        let n = GetClassNameW(hwnd, &mut buf);
        if String::from_utf16_lossy(&buf[..n as usize]) == "#32770" {
            let n = GetWindowTextW(hwnd, &mut buf);
            dialogs
                .titles
                .push(String::from_utf16_lossy(&buf[..n as usize]));
        }
    }
    true.into()
}
fn monitor(pid: u32, stop: mpsc::Receiver<()>) -> Result<Vec<String>> {
    let mut dialogs = Dialogs {
        pid,
        titles: vec![],
    };
    loop {
        unsafe {
            EnumWindows(Some(visit), LPARAM(&mut dialogs as *mut _ as isize))?;
        }
        if !matches!(
            stop.recv_timeout(Duration::from_millis(50)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            return Ok(dialogs.titles);
        }
    }
}
fn logs() -> Result<BTreeSet<PathBuf>> {
    let mut result = BTreeSet::new();
    for entry in fs::read_dir(std::env::temp_dir())? {
        let path = entry?.path();
        let name = path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_ascii_lowercase();
        if name.starts_with("error") && name.ends_with(".xml") {
            result.insert(path);
        }
    }
    Ok(result)
}

struct Workbook(Com);
impl Drop for Workbook {
    fn drop(&mut self) {
        let _ = self.0.call("Close", args![false]);
    }
}
fn cell(ws: &Com, row: usize, col: i32) -> Result<Com> {
    ws.at("Cells", args![row, col])?.object()
}
fn iteration(xl: &Session) -> Result<Value> {
    let book = Workbook(xl.obj("Workbooks")?.call("Add", &[])?.object()?);
    let sheet = book.0.at("Worksheets", args![1])?.object()?;
    let mut rows = vec![];
    for (i, formula) in super::formulas().iter().enumerate() {
        let cell = cell(&sheet, i + 1, 1)?;
        cell.set("Formula", formula)?;
        rows.push(json!({"formula":formula,"value2":cell.get("Value2")?.json()?}));
    }
    Ok(
        json!({"excel":xl.get("Version")?.json()?,"build":xl.get("Build")?.json()?,"pid":xl.pid,"cases":rows}),
    )
}

fn make(books: &Com, input: &Path) -> Result<Value> {
    let book = Workbook(books.call("Add", &[])?.object()?);
    let sheet = book.0.at("Worksheets", args![1])?.object()?;
    sheet.set("Name", "Main")?;
    for (i, n) in [1, 2, 2, 3, 3, 4].into_iter().enumerate() {
        cell(&sheet, i + 1, 3)?.set("Value", n)?;
    }
    for (i, n) in [0.2, 0.3, 0.5].into_iter().enumerate() {
        cell(&sheet, i + 1, 4)?.set("Value", n)?;
    }
    for (i, f) in include_str!("reopen.txt").lines().enumerate() {
        cell(&sheet, i + 1, 1)?.set("Formula", f)?;
    }
    for (range, f) in [
        ("A18:A20", "=FREQUENCY(C1:C6,{2;3})"),
        ("A21:A23", "=MODE.MULT(C1:C6)"),
    ] {
        sheet
            .at("Range", args![range])?
            .object()?
            .set("FormulaArray", f)?;
    }
    book.0
        .call("SaveAs", args![input.to_string_lossy().as_ref(), 51])?;
    Ok(json!({"input":input}))
}

fn check(xl: &Session, books: &Com, output: &Path) -> Result<Value> {
    let before = logs()?;
    let _holder = Workbook(books.call("Add", &[])?.object()?);
    xl.set("Calculation", -4135)?;
    // Excel 16 rejects VT_EMPTY here. Omitted optional arguments must be
    // VT_ERROR/DISP_E_PARAMNOTFOUND for a late-bound Workbooks.Open.
    let book = Workbook(
        books
            .call(
                "Open",
                args![
                    output.to_string_lossy().as_ref(),
                    0,
                    true,
                    V::Missing,
                    V::Missing,
                    V::Missing,
                    true,
                    V::Missing,
                    V::Missing,
                    false,
                    false,
                    V::Missing,
                    false,
                    V::Missing,
                    0
                ],
            )?
            .object()?,
    );
    let sheet = book.0.at("Worksheets", args!["Main"])?.object()?;
    let values = || {
        (1..=23)
            .map(|i| cell(&sheet, i, 1)?.get("Value2")?.json())
            .collect::<Result<Vec<_>>>()
    };
    let stored = values()?;
    xl.call("CalculateFull", &[])?;
    let mut diff = vec![];
    for (i, (a, b)) in stored.iter().zip(values()?).enumerate() {
        if !super::same(a, &b) {
            diff.push(json!({"cell":format!("A{}",i+1),"stored":a,"excel":b}));
        }
    }
    Ok(
        json!({"compared":stored.len(),"matched":stored.len()-diff.len(),"differences":diff,"new_recovery_logs":logs()?.difference(&before).collect::<Vec<_>>()}),
    )
}

pub fn run(command: &str, args: &[String]) -> Result<()> {
    let report = if command == "financial_iteration_probe" {
        ensure!(args.is_empty(), "unexpected arguments");
        Session::run(App::Excel, 120, iteration)?
    } else {
        let [mode, dir] = args else {
            bail!("expected make|check DIR")
        };
        let dir = absolute(dir)?;
        let (input, output) = (dir.join("input.xlsx"), dir.join("output.xlsx"));
        match mode.as_str() {
            "make" => {
                fs::create_dir_all(dir)?;
                ensure!(
                    !input.try_exists()? && !output.try_exists()?,
                    "scratch workbook already exists"
                );
            }
            "check" => ensure!(output.is_file(), "no output.xlsx"),
            _ => bail!("expected make or check"),
        }
        Session::run(App::Excel, 120, |xl| {
            let (tx, rx) = mpsc::channel();
            let pid = xl.pid;
            let watcher = thread::spawn(move || monitor(pid, rx));
            xl.set("EnableEvents", false)?;
            xl.set("AskToUpdateLinks", false)?;
            let books = xl.obj("Workbooks")?;
            let mut result = if mode == "make" {
                make(&books, &input)?
            } else {
                check(xl, &books, &output)?
            };
            drop(tx);
            result["dialogs"] = json!(watcher
                .join()
                .map_err(|_| anyhow::anyhow!("dialog monitor failed"))??);
            result["pid"] = json!(pid);
            result["version"] = xl.get("Version")?.json()?;
            result["build"] = xl.get("Build")?.json()?;
            Ok(result)
        })?
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
