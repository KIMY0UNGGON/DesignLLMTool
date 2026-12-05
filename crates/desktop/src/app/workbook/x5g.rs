//! X5-G workbook tools: 서식 복사, 셀 스타일, 표로 서식 지정, 찾기 및 선택, 보기 탭 (눈금선, 머리글, 수식 입력줄,
//! 확대/축소, 나누기). Each command sends the edits the Excel command maps to; the engine writes the file. The UI state
//! (painter, dialog, formula bar, split drag) lives in `State` on the grid of the sheet and is not saved in the file.

use super::*;
use designllm_contracts::{OfficeEdit, Worksheet};
use serde_json::Value;

/// Every command this module runs. The router in `workbook_x5g_command` and the dispatcher both read this list.
const IDS: &[&str] = &[
    "workbook.format_painter",
    "workbook.cell_style_apply",
    "workbook.cell_style_new",
    "workbook.cell_style_modify",
    "workbook.cell_style_delete",
    "workbook.table_style",
    "workbook.table_totals",
    "workbook.table_total_function",
    "workbook.table_banded_rows",
    "workbook.table_banded_columns",
    "workbook.table_first_column",
    "workbook.table_last_column",
    "workbook.find",
    "workbook.replace",
    "workbook.goto",
    "workbook.view_gridlines",
    "workbook.view_headings",
    "workbook.view_formula_bar",
    "workbook.zoom_100",
    "workbook.zoom_selection",
    "workbook.split",
    "workbook.cell_style_dialog",
    "workbook.cell_style_duplicate",
    "workbook.table_header",
    "workbook.table_filter",
    "workbook.table_resize",
    "workbook.table_to_range",
    "workbook.table_rename",
];

/// Whether this module runs `id`.
pub(in crate::app) fn handles(id: &str) -> bool {
    IDS.contains(&id)
}

/// UI state of one grid for the X5-G tools. The fields that the drawing code reads are set there, the rest by the commands.
#[derive(Default)]
pub(in crate::app) struct State {
    /// The armed format painter, if any.
    pub(in crate::app) painter: Option<format_painter::Painter>,
    /// The find and replace dialog (찾기 및 바꾸기), and the 이동 dialog.
    pub(in crate::app) find: find::Dialog,
    /// Whether the formula bar is hidden (보기 > 수식 입력줄). UI only.
    pub(in crate::app) formula_bar_hidden: bool,
    /// Width of the grid area in points, set while drawing. Zoom to selection uses it.
    pub(in crate::app) viewport_width: f32,
    /// The scroll offsets of the split panes (보기 > 나누기), kept in step with the file.
    pub(in crate::app) split: split::Scroll,
    /// The 스타일 dialog (셀 스타일 새로 만들기 and 수정), while it is open.
    pub(in crate::app) style_dialog: Option<styles::Dialog>,
    /// The 필터 단추 state that the desktop last set for each table, by table name. The file does not report the state.
    pub(in crate::app) table_filters: std::collections::HashMap<String, bool>,
}

/// The sheet the grid is on. Rows and columns are one-based, as the grid keeps them.
pub(in crate::app) struct Sheet<'a> {
    pub(in crate::app) index: usize,
    /// The one-based sheet number that `object_id` takes.
    pub(in crate::app) object_id: String,
    pub(in crate::app) data: &'a Worksheet,
    pub(in crate::app) active: (u32, u32),
    pub(in crate::app) selection: ((u32, u32), (u32, u32)),
}

/// Parses an A1 cell or range (`B2`, `$B$2:C5`) into one-based (row, column) bounds.
pub(in crate::app) fn parse_area(text: &str) -> Option<((u32, u32), (u32, u32))> {
    let (first, last) = text.split_once(':').unwrap_or((text, text));
    let (r1, c1) = parse_cell(first)?;
    let (r2, c2) = parse_cell(last)?;
    Some(((r1.min(r2), c1.min(c2)), (r1.max(r2), c1.max(c2))))
}

fn parse_cell(text: &str) -> Option<(u32, u32)> {
    let text: String = text.trim().chars().filter(|c| *c != '$').collect();
    let letters: String = text.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    let digits = &text[letters.len()..];
    if letters.is_empty() || digits.is_empty() {
        return None;
    }
    let column = letters.to_ascii_uppercase().bytes().fold(0u32, |acc, b| acc * 26 + u32::from(b - b'A' + 1));
    let row: u32 = digits.parse().ok()?;
    (row >= 1).then_some((row, column))
}

pub(in crate::app) fn inside(bounds: ((u32, u32), (u32, u32)), (row, col): (u32, u32)) -> bool {
    let ((top, left), (bottom, right)) = bounds;
    (top..=bottom).contains(&row) && (left..=right).contains(&col)
}

/// The A1 address of a one-based (row, column) cell.
pub(in crate::app) fn a1(row: u32, column: u32) -> String {
    format!("{}{}", column_name(column), row)
}

/// The A1 text of one-based bounds, such as `B2:C5`; a single cell gives `B2:B2`.
pub(in crate::app) fn a1_range(bounds: ((u32, u32), (u32, u32))) -> String {
    let ((top, left), (bottom, right)) = bounds;
    format!("{}:{}", a1(top, left), a1(bottom, right))
}

impl DesktopApp {
    /// The grid of the open workbook, read-only.
    pub(in crate::app) fn x5g_grid(&self) -> Result<&GridState, String> {
        let id = self.active.as_ref().map(|active| active.id.clone()).ok_or("통합 문서가 아닙니다")?;
        self.workbook_grids.get(&id).ok_or_else(|| "셀을 선택해 주세요".to_owned())
    }

    /// The grid of the open workbook, for changing its UI state.
    pub(in crate::app) fn x5g_grid_mut(&mut self) -> Result<&mut GridState, String> {
        let id = self.active.as_ref().map(|active| active.id.clone()).ok_or("통합 문서가 아닙니다")?;
        self.workbook_grids.get_mut(&id).ok_or_else(|| "셀을 선택해 주세요".to_owned())
    }

    /// The sheet under the grid. Errors when no workbook or grid is open.
    pub(in crate::app) fn x5g_sheet(&self) -> Result<Sheet<'_>, String> {
        let active = self.active.as_ref().ok_or("통합 문서가 아닙니다")?;
        let grid = self.workbook_grids.get(&active.id).ok_or("셀을 선택해 주세요")?;
        let ArtifactBody::Workbook(sheets) = &self.artifact.as_ref().filter(|a| a.id == active.id && a.revision == active.revision).ok_or("작업물을 아직 읽는 중입니다")?.body
        else {
            return Err("통합 문서가 아닙니다".into());
        };
        let data = sheets.get(grid.sheet).ok_or("시트를 찾을 수 없습니다")?;
        Ok(Sheet { index: grid.sheet, object_id: (grid.sheet + 1).to_string(), data, active: (grid.row, grid.col), selection: grid.selection_bounds() })
    }

    /// Sends `edits` to the sheet `object_id` as one change.
    pub(in crate::app) fn x5g_send(&mut self, object_id: &str, edits: Vec<OfficeEdit>, intents: &[Intent]) -> Result<(), String> {
        let ops = edits.into_iter().map(|edit| Operation::EditOfficeObject { object_id: object_id.to_owned(), edit }).collect();
        self.change(ops, intents)
    }

    /// Sends `operations` as one change that allows the intents they need (`Operation::intents`). A command names no intent
    /// list of its own; a list that differs from these would be refused or would allow more than the change needs.
    pub(in crate::app) fn change_needed(&mut self, operations: Vec<Operation>) -> Result<(), String> {
        let allowed: Vec<Intent> = crate::app::kind_commands::intents_of(&operations).into_iter().collect();
        self.change(operations, &allowed)
    }

    /// Sends `edits` to the sheet `object_id` as one change that allows the intents they need (`change_needed`).
    pub(in crate::app) fn x5g_send_needed(&mut self, object_id: &str, edits: Vec<OfficeEdit>) -> Result<(), String> {
        let operations = edits.into_iter().map(|edit| Operation::EditOfficeObject { object_id: object_id.to_owned(), edit }).collect();
        self.change_needed(operations)
    }

    /// Whether an X5-G command may run now. A change the window has sent but not drawn yet (`confirmed`) is in the artifact once
    /// the artifact reaches its revision. The grid's sheet and cells are the ones that change left, so the command runs without
    /// waiting for the redraw. An entry still being typed blocks it.
    pub(crate) fn x5g_cells_ready(&self) -> bool {
        self.active.as_ref().and_then(|a| self.workbook_grids.get(&a.id).map(|g| (a, g))).is_some_and(|(a, g)| {
            let settled = match g.confirmed {
                Some(revision) => a.revision >= revision,
                None => g.revision == a.revision,
            };
            self.workbook_selection_key().is_some() && !g.has_edits() && settled
        })
    }

    /// Runs one X5-G command. The dispatcher sends only the ids in `IDS` here.
    pub(in crate::app) fn workbook_x5g_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        if !self.x5g_cells_ready() {
            return Err("셀 편집을 먼저 완료해 주세요".into());
        }
        match id {
            "workbook.format_painter" => self.paint_arm(args),
            "workbook.cell_style_apply" | "workbook.cell_style_new" | "workbook.cell_style_modify" | "workbook.cell_style_delete" => {
                self.cell_style_command(id, args)
            }
            "workbook.table_style"
            | "workbook.table_totals"
            | "workbook.table_total_function"
            | "workbook.table_banded_rows"
            | "workbook.table_banded_columns"
            | "workbook.table_first_column"
            | "workbook.table_last_column"
            | "workbook.table_header"
            | "workbook.table_filter"
            | "workbook.table_resize"
            | "workbook.table_to_range"
            | "workbook.table_rename" => self.table_command(id, args),
            "workbook.cell_style_dialog" => self.cell_style_dialog_command(args),
            "workbook.cell_style_duplicate" => self.cell_style_duplicate_command(args),
            "workbook.find" | "workbook.replace" => self.find_open(id == "workbook.replace"),
            "workbook.goto" => self.goto_command(args),
            "workbook.view_formula_bar" => self.formula_bar_toggle(),
            "workbook.view_gridlines" | "workbook.view_headings" | "workbook.zoom_100" | "workbook.zoom_selection" | "workbook.split" => {
                self.view_command(id)
            }
            _ => Err(format!("알 수 없는 명령입니다: {id}")),
        }
    }
}

#[cfg(test)]
mod acceptance_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x5g_handles_only_the_x5g_commands() {
        for id in IDS {
            assert!(handles(id), "{id}");
        }
        assert!(!handles("workbook.freeze_panes"));
        assert!(!handles("view.zoom_in"));
    }

    #[test]
    fn x5g_addresses_convert_both_ways() {
        assert_eq!(a1(1, 1), "A1");
        assert_eq!(a1(10, 28), "AB10");
        assert_eq!(a1_range(((1, 1), (2, 3))), "A1:C2");
        assert_eq!(parse_area("B2:C3"), Some(((2, 2), (3, 3))));
        assert!(inside(((2, 2), (3, 3)), (3, 3)));
        assert!(!inside(((2, 2), (3, 3)), (4, 3)));
    }
}
