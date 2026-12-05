//! Page layout commands of the grid (X5-E): the print settings of the active sheet (margins, orientation, paper size, scale
//! or fit-to-page, printed gridlines and headings), its print area and print titles, and manual page breaks. Each command
//! sends one `EditOfficeObject` on the active sheet. `SetPageSetup` replaces the whole setup of the sheet, so a command reads
//! the current setup, changes only its own fields and sends the setup back whole. The print area and titles travel in the
//! same setup, so a command that does not own them passes them on unchanged.

use super::*;
use designllm_contracts::{OfficeEdit, WorkbookPageMargins, WorkbookPageSetup};
use serde_json::Value;

/// Excel's margin presets in inches, as left, right, top, bottom, header, footer.
const MARGIN_PRESETS: [(&str, [f64; 6]); 3] = [
    ("normal", [0.7, 0.7, 0.75, 0.75, 0.3, 0.3]),
    ("wide", [1.0, 1.0, 1.0, 1.0, 0.5, 0.5]),
    ("narrow", [0.25, 0.25, 0.75, 0.75, 0.3, 0.3]),
];

/// The OOXML `paperSize` codes the page commands accept: Letter, Tabloid, Legal, A3, A4, A5, B4 (JIS), B5 (JIS).
pub(super) const PAPER_SIZES: [u32; 8] = [1, 3, 5, 8, 9, 11, 12, 13];

/// The selection a page command works on, with one-based rows and columns: the active cell and the bounds of the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct PageSelection {
    pub(in crate::app) row: u32,
    pub(in crate::app) col: u32,
    pub(in crate::app) top: u32,
    pub(in crate::app) left: u32,
    pub(in crate::app) bottom: u32,
    pub(in crate::app) right: u32,
}

/// The edits of one page command on a sheet whose print settings are `current`. `at` is the selection, `None` when the grid has
/// none. An error is the text the window shows.
pub(in crate::app) fn page_edits(id: &str, args: &Value, current: &WorkbookPageSetup, at: Option<PageSelection>) -> Result<Vec<OfficeEdit>, String> {
    let selection = || at.ok_or_else(|| "셀을 선택해 주세요".to_owned());
    let set = |setup: WorkbookPageSetup| -> Result<Vec<OfficeEdit>, String> { Ok(vec![OfficeEdit::SetPageSetup { setup }]) };
    match id {
        "workbook.page_margins" => {
            let mut next = current.clone();
            let mut changed = false;
            if let Some(name) = args.get("preset").and_then(Value::as_str) {
                let (_, v) = MARGIN_PRESETS.iter().find(|(preset, _)| *preset == name).ok_or("알 수 없는 여백 종류입니다")?;
                next.margins = WorkbookPageMargins { left: v[0], right: v[1], top: v[2], bottom: v[3], header: v[4], footer: v[5] };
                changed = true;
            }
            let margins = &mut next.margins;
            for (name, slot) in [
                ("left", &mut margins.left),
                ("right", &mut margins.right),
                ("top", &mut margins.top),
                ("bottom", &mut margins.bottom),
                ("header", &mut margins.header),
                ("footer", &mut margins.footer),
            ] {
                if let Some(value) = args.get(name) {
                    *slot = value.as_f64().filter(|v| v.is_finite() && (0.0..=10.0).contains(v)).ok_or("여백은 0부터 10인치 사이의 숫자입니다")?;
                    changed = true;
                }
            }
            for (name, slot) in [("center_horizontally", &mut next.center_horizontally), ("center_vertically", &mut next.center_vertically)] {
                if let Some(value) = args.get(name).and_then(Value::as_bool) {
                    *slot = value;
                    changed = true;
                }
            }
            if !changed {
                return Err("여백 종류나 값을 지정하세요".into());
            }
            set(next)
        }
        "workbook.page_orientation" => {
            let orientation = match args.get("orientation").and_then(Value::as_str) {
                Some(value @ ("portrait" | "landscape")) => value,
                _ => return Err("용지 방향은 portrait 또는 landscape입니다".into()),
            };
            set(WorkbookPageSetup { orientation: orientation.to_owned(), ..current.clone() })
        }
        "workbook.page_size" => {
            let code = args
                .get("paper_size")
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .filter(|code| PAPER_SIZES.contains(code))
                .ok_or("지원하지 않는 용지 크기입니다")?;
            set(WorkbookPageSetup { paper_size: code, ..current.clone() })
        }
        "workbook.page_print_area" => {
            let at = selection()?;
            Ok(vec![OfficeEdit::SetPrintArea { range: Some(a1(&at)) }])
        }
        "workbook.page_print_area_clear" => Ok(vec![OfficeEdit::SetPrintArea { range: None }]),
        "workbook.page_print_titles" | "workbook.page_print_titles_clear" => {
            let (rows_on, columns_on) = match args.get("target").and_then(Value::as_str) {
                Some("rows") => (true, false),
                Some("columns") => (false, true),
                Some("both") => (true, true),
                _ => return Err("인쇄 제목 대상은 rows, columns, both 중 하나입니다".into()),
            };
            let (rows, columns) = if id == "workbook.page_print_titles" {
                let at = selection()?;
                let rows = if rows_on { Some(format!("{}:{}", at.top, at.bottom)) } else { current.print_title_rows.clone() };
                let columns = if columns_on { Some(format!("{}:{}", column_name(at.left), column_name(at.right))) } else { current.print_title_columns.clone() };
                (rows, columns)
            } else {
                let rows = if rows_on { None } else { current.print_title_rows.clone() };
                let columns = if columns_on { None } else { current.print_title_columns.clone() };
                (rows, columns)
            };
            Ok(vec![OfficeEdit::SetPrintTitles { rows, columns }])
        }
        "workbook.page_break_insert" | "workbook.page_break_remove" => {
            let at = selection()?;
            let (row, column, index, existing) = match args.get("axis").and_then(Value::as_str) {
                Some("row") => (Some(at.row), None, at.row, &current.row_breaks),
                Some("column") => (None, Some(at.col), at.col, &current.column_breaks),
                _ => return Err("나누기 방향은 row 또는 column입니다".into()),
            };
            if index < 2 {
                return Err("첫 행과 첫 열에는 페이지 나누기를 넣을 수 없습니다".into());
            }
            if id == "workbook.page_break_insert" {
                Ok(vec![OfficeEdit::InsertPageBreak { row, column }])
            } else if existing.contains(&index) {
                Ok(vec![OfficeEdit::RemovePageBreak { row, column }])
            } else {
                Err("이 위치에는 페이지 나누기가 없습니다".into())
            }
        }
        "workbook.page_break_reset" => set(WorkbookPageSetup { row_breaks: Vec::new(), column_breaks: Vec::new(), ..current.clone() }),
        "workbook.page_scale" => {
            let percent = args.get("percent").and_then(Value::as_u64).filter(|p| (10..=400).contains(p)).ok_or("배율은 10부터 400 사이의 정수입니다")?;
            set(WorkbookPageSetup { scale: percent as u32, fit_to_page: false, ..current.clone() })
        }
        "workbook.page_fit" => {
            let width = fit_count(args, "width", 1)?;
            let height = fit_count(args, "height", 0)?;
            if width == 0 && height == 0 {
                return Err("가로나 세로 쪽 수 중 하나는 정하세요".into());
            }
            set(WorkbookPageSetup { fit_to_page: true, fit_to_width: width, fit_to_height: height, ..current.clone() })
        }
        "workbook.page_print_gridlines" => set(WorkbookPageSetup { print_gridlines: flag(args)?, ..current.clone() }),
        "workbook.page_print_headings" => set(WorkbookPageSetup { print_headings: flag(args)?, ..current.clone() }),
        _ => Err(format!("알 수 없는 명령입니다: {id}")),
    }
}

/// The `on` argument of a switch.
fn flag(args: &Value) -> Result<bool, String> {
    args.get("on").and_then(Value::as_bool).ok_or_else(|| "켜기 또는 끄기를 지정하세요".to_owned())
}

/// A fit-to-page count (`width` or `height`): a whole number from 0 to 999, where 0 means no limit in that direction.
fn fit_count(args: &Value, name: &str, default: u32) -> Result<u32, String> {
    match args.get(name) {
        None => Ok(default),
        Some(value) => value
            .as_u64()
            .filter(|count| *count <= 999)
            .map(|count| count as u32)
            .ok_or_else(|| "쪽 수는 0부터 999 사이의 정수입니다".to_owned()),
    }
}

/// `B2`, or `B2:D9` for a range: the A1 reference of the selection.
fn a1(at: &PageSelection) -> String {
    let first = format!("{}{}", column_name(at.left), at.top);
    if (at.top, at.left) == (at.bottom, at.right) {
        first
    } else {
        format!("{first}:{}{}", column_name(at.right), at.bottom)
    }
}

impl DesktopApp {
    /// A page layout command of the active workbook sheet. The change is one design change set on that sheet.
    pub(in crate::app) fn workbook_page_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        if !self.x5g_cells_ready() {
            return Err("셀 편집을 먼저 완료해 주세요".into());
        }
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?;
        let grid = self.workbook_grids.get(&active.id).ok_or("셀을 선택해 주세요")?;
        let ArtifactBody::Workbook(sheets) = &self.artifact.as_ref().filter(|a| a.id == active.id && a.revision == active.revision).ok_or("작업물을 아직 읽는 중입니다")?.body else {
            return Err("통합 문서가 아닙니다".into());
        };
        let ws = sheets.get(grid.sheet).ok_or("시트를 찾을 수 없습니다")?;
        let current = ws.page_setup.clone().unwrap_or_default();
        let ((top, left), (bottom, right)) = grid.selection_bounds();
        let at = (top > 0 && left > 0).then_some(PageSelection { row: grid.row, col: grid.col, top, left, bottom, right });
        let edits = page_edits(id, args, &current, at)?;
        let sheet = (grid.sheet + 1).to_string();
        let operations = edits.into_iter().map(|edit| Operation::EditOfficeObject { object_id: sheet.clone(), edit }).collect();
        self.change_needed(operations)
    }
}

#[cfg(test)]
mod tests {
    use crate::app::test_support::{Host, Window};
    use serde_json::json;

    #[test]
    fn a_page_command_is_accepted_right_after_a_sheet_rename_without_a_redraw() {
        let mut host = Host::start();
        let id = host.create("xlsx", "시트");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).expect("the workbook has a grid").destination_for_test((2, 2), (2, 2));
        window.step(&mut host, "workbook.rename_sheet", json!({"name": "이름"})).expect("the sheet is renamed");
        // No draw here: the window has not drawn the renamed sheet yet.
        let mark = window.calls.len();
        window.step(&mut host, "workbook.page_orientation", json!({"orientation": "landscape"})).expect("the command is accepted right after the rename");
        assert!(window.calls[mark..].iter().any(|(method, _, answer)| method == "changes.apply" && !answer.is_null()), "the host accepts the change");
    }
}
