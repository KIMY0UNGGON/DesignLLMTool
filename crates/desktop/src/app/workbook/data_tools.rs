//! The Data tab tools and the Review tab of a workbook (X5-G part A): Remove Duplicates, Sort on several keys (values, cell colour,
//! font colour, custom lists), Subtotal, Group and Ungroup, Text to Columns, and sheet and workbook protection. A dialog opens with
//! `workbook.data_dialog_open` on the selection; its OK sends one run command, which sends one `EditOfficeObject` to the active sheet.
//! Coordinates are one-based, as the engine's ranges are (`B2:D9`).

use super::conditional::{area_text, range_bounds};
use super::*;
use designllm_contracts::text_to_columns::{parts, TextColumnFormat};
use designllm_contracts::{OfficeEdit, OutlineAxis, SheetAllowances, SortKeySpec, SubtotalFunction, TextSplit, Worksheet};
use eframe::egui::{Align2, Color32, Id};
use serde_json::{json, Value};

/// The subtotal functions in the dialog's order, with the names the commands take (the contract's snake_case).
const FUNCTIONS: [(&str, &str); 11] = [
    ("평균", "average"),
    ("개수", "count"),
    ("숫자 개수", "count_numbers"),
    ("최대", "max"),
    ("최솟값", "min"),
    ("곱", "product"),
    ("표본 표준 편차", "std_dev"),
    ("모집단 표준 편차", "std_dev_p"),
    ("합계", "sum"),
    ("표본 분산", "var"),
    ("모집단 분산", "var_p"),
];

/// The index of "합계" in `FUNCTIONS`, the default function of a subtotal.
const SUM: usize = 8;

/// What a sort key compares, by dialog index: values, cell colour, font colour.
const ON_NAMES: [&str; 3] = ["values", "cell_color", "font_color"];
const ON_LABELS: [&str; 3] = ["값", "셀 색", "글꼴 색"];
const ORDER_LABELS: [&str; 3] = ["오름차순", "내림차순", "사용자 지정 목록"];
const COLOUR_ORDER_LABELS: [&str; 2] = ["위에", "아래에"];

/// The data-tools state of one grid: the open dialog, and the message box that follows a change.
#[derive(Default)]
pub(in crate::app) struct State {
    dialog: Option<Dialog>,
    message: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Dedupe,
    Sort,
    Subtotal,
    Outline { ungroup: bool },
    TextToColumns,
    ProtectSheet,
    UnprotectSheet,
    ProtectWorkbook,
    UnprotectWorkbook,
}

impl Kind {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "dedupe" => Self::Dedupe,
            "sort" => Self::Sort,
            "subtotal" => Self::Subtotal,
            "outline_group" => Self::Outline { ungroup: false },
            "outline_ungroup" => Self::Outline { ungroup: true },
            "text_to_columns" => Self::TextToColumns,
            "protect_sheet" => Self::ProtectSheet,
            "unprotect_sheet" => Self::UnprotectSheet,
            "protect_workbook" => Self::ProtectWorkbook,
            "unprotect_workbook" => Self::UnprotectWorkbook,
            _ => return None,
        })
    }

    fn title(self) -> &'static str {
        match self {
            Self::Dedupe => "중복된 항목 제거",
            Self::Sort => "데이터 정렬",
            Self::Subtotal => "부분합",
            Self::Outline { ungroup: false } => "그룹",
            Self::Outline { ungroup: true } => "그룹 해제",
            Self::TextToColumns => "텍스트 나누기 마법사",
            Self::ProtectSheet => "시트 보호",
            Self::UnprotectSheet => "시트 보호 해제",
            Self::ProtectWorkbook => "통합 문서 보호",
            Self::UnprotectWorkbook => "통합 문서 보호 해제",
        }
    }
}

/// One sort key. `column` is an index into the scope; `on` and `order` index the lists above. Order 2 is the custom list (values only).
#[derive(Clone)]
struct SortKey {
    column: usize,
    on: usize,
    colour: Option<String>,
    order: usize,
    custom: String,
}

/// One open dialog. `scope` is the range, one-based (top, left, bottom, right).
struct Dialog {
    kind: Kind,
    scope: (u32, u32, u32, u32),
    header: bool,
    /// Dedupe: the columns that decide a duplicate. Subtotal: the columns that get a summary.
    checked: Vec<bool>,
    /// Subtotal: the index (into the scope) of the grouped column.
    group: usize,
    function: usize,
    keys: Vec<SortKey>,
    match_case: bool,
    /// Outline: rows (true) or columns.
    rows: bool,
    /// Text to Columns: fixed widths, or delimiters. `delimiters` is tab, semicolon, comma, space.
    fixed: bool,
    delimiters: [bool; 4],
    other: String,
    consecutive: bool,
    /// 0 none, 1 double quote, 2 single quote.
    qualifier: usize,
    breaks: String,
    /// Text to Columns, step 3: the data format of each part (by position) and the part the format choice applies to.
    formats: Vec<TextColumnFormat>,
    selected_part: usize,
    step: usize,
    allow: SheetAllowances,
    password: String,
    confirm: String,
    structure: bool,
    windows: bool,
    error: Option<String>,
}

/// What the dialogs read from the grid: the column titles of the scope, and the fills and font colours below the header, per column.
/// A colour is listed as (the grid's `#RRGGBB`, the engine's `rgb:AARRGGBB`).
#[derive(Default)]
struct Facts {
    titles: Vec<String>,
    fills: Vec<Vec<(String, String)>>,
    fonts: Vec<Vec<(String, String)>>,
    /// Text to Columns: the shown text of each non-empty cell in the first column of the scope, below the header.
    texts: Vec<String>,
}

enum Outcome {
    Open,
    Submit,
    Cancel,
}

impl State {
    /// Whether a dialog or a message box is open.
    pub(in crate::app) fn is_open(&self) -> bool {
        self.dialog.is_some() || self.message.is_some()
    }
}

impl Dialog {
    /// A dialog of `kind` on `scope`. Dedupe starts with every column checked; the others start with none.
    fn open(kind: Kind, scope: (u32, u32, u32, u32), header: bool, width: usize) -> Self {
        Self {
            kind,
            scope,
            header,
            checked: vec![kind == Kind::Dedupe; width],
            group: 0,
            function: SUM,
            keys: vec![SortKey { column: 0, on: 0, colour: None, order: 0, custom: String::new() }],
            match_case: false,
            rows: true,
            fixed: false,
            delimiters: [true, false, false, false],
            other: String::new(),
            consecutive: false,
            qualifier: 1,
            breaks: String::new(),
            formats: Vec::new(),
            selected_part: 0,
            step: 0,
            allow: SheetAllowances::default(),
            password: String::new(),
            confirm: String::new(),
            structure: false,
            windows: false,
            error: None,
        }
    }

    /// The command and arguments that the dialog's OK sends. Columns are one-based sheet columns.
    fn submit(&self) -> Result<(&'static str, Value), String> {
        let (top, left, bottom, right) = self.scope;
        let range = area_text(top, left, bottom, right);
        let checked_columns: Vec<u32> = self.checked.iter().enumerate().filter(|(_, on)| **on).map(|(index, _)| left + index as u32).collect();
        match self.kind {
            Kind::Dedupe => {
                if checked_columns.is_empty() {
                    return Err("중복 값을 찾을 열을 하나 이상 선택해 주세요".into());
                }
                Ok(("workbook.dedupe_run", json!({"range": range, "columns": checked_columns, "header": self.header})))
            }
            Kind::Sort => {
                let mut keys = Vec::new();
                for key in &self.keys {
                    let mut value = json!({"column": left + key.column as u32, "descending": key.order == 1, "on": ON_NAMES[key.on]});
                    if key.on == 0 {
                        if key.order == 2 {
                            let list: Vec<String> = key.custom.split(',').map(str::trim).filter(|item| !item.is_empty()).map(str::to_owned).collect();
                            if list.is_empty() {
                                return Err("사용자 지정 목록을 입력해 주세요".into());
                            }
                            value["custom_order"] = json!(list);
                        }
                    } else if let Some(colour) = &key.colour {
                        value["colour"] = json!(colour);
                    }
                    keys.push(value);
                }
                Ok(("workbook.sort_run", json!({"range": range, "keys": keys, "header": self.header, "match_case": self.match_case})))
            }
            Kind::Subtotal => {
                if checked_columns.is_empty() {
                    return Err("부분합을 추가할 열을 하나 이상 선택해 주세요".into());
                }
                Ok((
                    "workbook.subtotal_run",
                    json!({"range": range, "group_column": left + self.group as u32, "function": FUNCTIONS[self.function].1, "columns": checked_columns, "header": self.header}),
                ))
            }
            Kind::Outline { ungroup } => {
                let axis = if self.rows { "rows" } else { "columns" };
                Ok(("workbook.outline_group", json!({"range": range, "axis": axis, "ungroup": ungroup})))
            }
            Kind::TextToColumns => {
                let split = self.text_split_value()?;
                Ok(("workbook.text_to_columns_run", json!({"range": range, "split": split, "columns": self.formats})))
            }
            Kind::ProtectSheet => Ok(("workbook.protect_sheet_run", json!({"password": self.new_password()?, "allow": self.allow}))),
            Kind::UnprotectSheet => Ok(("workbook.unprotect_sheet_run", json!({"password": optional(&self.password)}))),
            Kind::ProtectWorkbook => Ok((
                "workbook.protect_workbook_run",
                json!({"password": self.new_password()?, "structure": self.structure, "windows": self.windows}),
            )),
            Kind::UnprotectWorkbook => Ok(("workbook.unprotect_workbook_run", json!({"password": optional(&self.password)}))),
        }
    }

    /// The split the wizard's steps 1 and 2 chose, as the `TextSplit` the contract reads.
    fn text_split_value(&self) -> Result<Value, String> {
        if self.fixed {
            let mut breaks = Vec::new();
            for item in self.breaks.split(',').map(str::trim).filter(|item| !item.is_empty()) {
                breaks.push(item.parse::<u32>().map_err(|_| "나눌 위치는 숫자여야 합니다".to_string())?);
            }
            if breaks.is_empty() {
                return Err("나눌 위치를 입력해 주세요".into());
            }
            return Ok(json!({"kind": "fixed", "breaks": breaks}));
        }
        let other = self.other.trim();
        if !self.delimiters.iter().any(|on| *on) && other.is_empty() {
            return Err("구분 기호를 하나 이상 선택해 주세요".into());
        }
        let qualifier = match self.qualifier {
            1 => json!("\""),
            2 => json!("'"),
            _ => Value::Null,
        };
        Ok(json!({
            "kind": "delimited",
            "tab": self.delimiters[0],
            "semicolon": self.delimiters[1],
            "comma": self.delimiters[2],
            "space": self.delimiters[3],
            "other": optional(other),
            "consecutive": self.consecutive,
            "qualifier": qualifier,
        }))
    }

    /// The password of a protect dialog: optional, and typed twice the same way.
    fn new_password(&self) -> Result<Option<&str>, String> {
        if self.password != self.confirm {
            return Err("암호가 일치하지 않습니다.".into());
        }
        Ok(optional(&self.password))
    }
}

fn optional(text: &str) -> Option<&str> {
    (!text.is_empty()).then_some(text)
}

/// The A1 address of a one-based cell.
fn cell_address(row: u32, col: u32) -> String {
    format!("{}{row}", column_name(col))
}

/// The engine's colour for a grid colour (`#RRGGBB`): `rgb:FFRRGGBB`, the form a colour sort key takes.
fn engine_colour(grid: &str) -> Option<String> {
    let hex = grid.strip_prefix('#')?.to_ascii_uppercase();
    (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("rgb:FF{hex}"))
}

fn push_colour(list: &mut Vec<(String, String)>, grid: &str) {
    if let Some(engine) = engine_colour(grid) {
        if !list.iter().any(|(_, value)| *value == engine) {
            list.push((grid.to_owned(), engine));
        }
    }
}

/// Whether the first row of the scope holds headings: text only, with a number below one of them.
fn looks_like_header(ws: Option<&Worksheet>, scope: (u32, u32, u32, u32)) -> bool {
    let Some(ws) = ws else { return false };
    let (top, left, bottom, right) = scope;
    if top >= bottom {
        return false;
    }
    let text = |row: u32, col: u32| ws.cells.get(&cell_address(row, col)).map_or("", |cell| cell.input.as_str());
    let all_text = (left..=right).all(|col| {
        let first = text(top, col);
        first.is_empty() || first.parse::<f64>().is_err()
    });
    all_text && (left..=right).any(|col| !text(top, col).is_empty() && text(top + 1, col).parse::<f64>().is_ok())
}

fn columns_arg(args: &Value) -> Result<Vec<u32>, String> {
    serde_json::from_value(args.get("columns").cloned().unwrap_or(Value::Null)).map_err(|error| format!("columns: {error}"))
}

fn number_arg(args: &Value, name: &str) -> Result<u32, String> {
    args.get(name).and_then(Value::as_u64).and_then(|number| u32::try_from(number).ok()).ok_or_else(|| format!("{name}은(는) 열 번호입니다"))
}

fn password_arg(args: &Value) -> Option<String> {
    args.get("password").and_then(Value::as_str).filter(|text| !text.is_empty()).map(str::to_owned)
}

/// The message box after Remove Duplicates: the values removed and the unique values that remain. The Korean words are Excel 16's
/// (target/agile/x5/dedupe_truth.json, read from its message box).
fn dedupe_message(removed: usize, unique: usize) -> String {
    let english = matches!(crate::i18n::language(), crate::i18n::Language::English);
    match (english, removed) {
        (true, 0) => "No duplicate values found.".to_owned(),
        (true, _) => format!("{removed} duplicate values found and removed; {unique} unique values remain."),
        (false, 0) => "중복된 값이 없습니다.".to_owned(),
        (false, _) => format!("{removed}개의 중복된 값이 검색되어 제거했습니다. {unique}개의 고유한 값은 그대로 유지됩니다."),
    }
}

impl DesktopApp {
    /// Sends one data-tool or protection operation. The change allows the intents of the operation (`Operation::intents`), so the
    /// command and the host agree on what the operation may write.
    fn data_change(&mut self, operation: Operation) -> Result<(), String> {
        let allowed: Vec<Intent> = operation.intents().into_iter().collect();
        self.change(vec![operation], &allowed)
    }

    /// The data-tools commands. A dialog opens on the selection, or on the range the arguments give. A run command sends its edit to
    /// the active sheet; a dedupe run also sets the message box with the count of values it removed.
    pub(in crate::app) fn data_tools_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        if !self.x5g_cells_ready() {
            return Err("셀 편집을 먼저 완료해 주세요".into());
        }
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?.id.clone();
        let (sheet, selection) = {
            let grid = self.workbook_grids.get(&active).ok_or("셀을 선택해 주세요")?;
            let ((top, left), (bottom, right)) = grid.selection_bounds();
            (grid.sheet, (top, left, bottom, right))
        };
        let scope = match args.get("range").and_then(Value::as_str) {
            Some(text) => {
                let ((top, left), (bottom, right)) = range_bounds(text).ok_or("범위를 읽을 수 없습니다")?;
                (top, left, bottom, right)
            }
            None => selection,
        };
        let range = area_text(scope.0, scope.1, scope.2, scope.3);
        let object = (sheet + 1).to_string();
        let flag = |name: &str| args.get(name).and_then(Value::as_bool).unwrap_or(false);
        let axis = || -> Result<OutlineAxis, String> {
            serde_json::from_value(args.get("axis").cloned().unwrap_or(Value::Null)).map_err(|error| format!("axis: {error}"))
        };
        let edit = match id {
            "workbook.data_dialog_open" => {
                let name = args.get("dialog").and_then(Value::as_str).ok_or("dialog 값이 필요합니다")?;
                let kind = Kind::parse(name).ok_or_else(|| format!("알 수 없는 대화 상자입니다: {name}"))?;
                let header = match self.artifact.as_ref().filter(|a| a.id == active).map(|a| &a.body) {
                    Some(ArtifactBody::Workbook(sheets)) => looks_like_header(sheets.get(sheet), scope),
                    _ => false,
                };
                let width = (scope.3 - scope.1 + 1) as usize;
                let dialog = Dialog::open(kind, scope, header, width);
                if let Some(grid) = self.workbook_grids.get_mut(&active) {
                    grid.data_tools.dialog = Some(dialog);
                }
                return Ok(());
            }
            "workbook.dedupe_run" => {
                let columns = columns_arg(args)?;
                let header = flag("header");
                let before = self.data_rows(sheet, scope, &columns, header);
                let edit = OfficeEdit::RemoveDuplicates { range, columns: columns.clone(), header };
                self.data_change(Operation::EditOfficeObject { object_id: object, edit })?;
                let after = self.data_rows(sheet, scope, &columns, header);
                let message = dedupe_message(before.saturating_sub(after), after);
                if let Some(grid) = self.workbook_grids.get_mut(&active) {
                    grid.data_tools.message = Some(message);
                }
                return Ok(());
            }
            "workbook.sort_run" => {
                let keys: Vec<SortKeySpec> = serde_json::from_value(args.get("keys").cloned().unwrap_or(Value::Null)).map_err(|error| format!("keys: {error}"))?;
                OfficeEdit::SortRangeKeys { range, keys, header: flag("header"), match_case: flag("match_case") }
            }
            "workbook.subtotal_run" => {
                let function: SubtotalFunction = serde_json::from_value(args.get("function").cloned().unwrap_or(Value::Null)).map_err(|error| format!("function: {error}"))?;
                OfficeEdit::Subtotal { range, group_column: number_arg(args, "group_column")?, function, columns: columns_arg(args)?, header: flag("header") }
            }
            "workbook.text_to_columns_run" => {
                let split: TextSplit = serde_json::from_value(args.get("split").cloned().unwrap_or(Value::Null)).map_err(|error| format!("split: {error}"))?;
                let columns: Vec<TextColumnFormat> = serde_json::from_value(args.get("columns").cloned().unwrap_or_else(|| json!([]))).map_err(|error| format!("columns: {error}"))?;
                OfficeEdit::TextToColumns { range, split, columns }
            }
            "workbook.outline_group" => OfficeEdit::OutlineGroup { range, axis: axis()?, ungroup: flag("ungroup") },
            "workbook.outline_levels" => {
                let level = args.get("level").and_then(Value::as_u64).filter(|level| (1..=8).contains(level)).ok_or("level은 1부터 8까지입니다")?;
                OfficeEdit::OutlineShowLevels { axis: axis()?, level: level as u8 }
            }
            "workbook.protect_sheet_run" => {
                let allow = serde_json::from_value(args.get("allow").cloned().unwrap_or_else(|| json!({}))).map_err(|error| format!("allow: {error}"))?;
                OfficeEdit::ProtectSheet { password: password_arg(args), allow }
            }
            "workbook.unprotect_sheet_run" => OfficeEdit::UnprotectSheet { password: password_arg(args) },
            "workbook.protect_workbook_run" => OfficeEdit::ProtectWorkbook { password: password_arg(args), structure: flag("structure"), windows: flag("windows") },
            "workbook.unprotect_workbook_run" => OfficeEdit::UnprotectWorkbook { password: password_arg(args) },
            _ => return Err(format!("알 수 없는 명령입니다: {id}")),
        };
        self.data_change(Operation::EditOfficeObject { object_id: object, edit })
    }

    /// The rows under the header that hold a value in one of `columns`: the rows a Remove Duplicates run leaves behind.
    fn data_rows(&self, sheet: usize, scope: (u32, u32, u32, u32), columns: &[u32], header: bool) -> usize {
        let Some(ArtifactBody::Workbook(sheets)) = self.artifact.as_ref().map(|a| &a.body) else { return 0 };
        let Some(ws) = sheets.get(sheet) else { return 0 };
        let (top, _, bottom, _) = scope;
        ((top + u32::from(header))..=bottom)
            .filter(|row| columns.iter().any(|col| ws.cells.get(&cell_address(*row, *col)).is_some_and(|cell| !cell.input.is_empty())))
            .count()
    }

    /// The column titles of the scope, and the fills and font colours below its header, read from the grid.
    fn facts(&self, sheet: usize, scope: (u32, u32, u32, u32), header: bool) -> Facts {
        let (top, left, bottom, right) = scope;
        let ws = match self.artifact.as_ref().map(|a| &a.body) {
            Some(ArtifactBody::Workbook(sheets)) => sheets.get(sheet),
            _ => None,
        };
        let first = top + u32::from(header);
        let mut facts = Facts::default();
        for col in left..=right {
            let title = if header { ws.and_then(|w| w.cells.get(&cell_address(top, col))).map(|cell| cell.display.clone()).filter(|text| !text.is_empty()) } else { None };
            facts.titles.push(title.unwrap_or_else(|| column_name(col)));
            let (mut fills, mut fonts) = (Vec::new(), Vec::new());
            for row in first..=bottom {
                let Some(cell) = ws.and_then(|w| w.cells.get(&cell_address(row, col))) else { continue };
                if let Some(grid) = &cell.fill {
                    push_colour(&mut fills, grid);
                }
                if let Some(grid) = &cell.color {
                    push_colour(&mut fonts, grid);
                }
            }
            facts.fills.push(fills);
            facts.fonts.push(fonts);
        }
        facts.texts = (first..=bottom).filter_map(|row| ws.and_then(|w| w.cells.get(&cell_address(row, left)))).map(|cell| cell.display.clone()).filter(|text| !text.is_empty()).collect();
        facts
    }

    /// Draws the message box of the last change, then the open dialog. OK sends the dialog's run command and closes the dialog.
    pub(in crate::app) fn draw_data_dialogs(&mut self, ctx: &egui::Context) {
        let Some(active) = self.active.as_ref().filter(|a| a.kind.is_workbook()).map(|a| a.id.clone()) else { return };
        if let Some(text) = self.workbook_grids.get(&active).and_then(|grid| grid.data_tools.message.clone()) {
            let mut open = true;
            let mut ok = false;
            egui::Window::new(crate::i18n::tr("데이터 도구"))
                .id(Id::new("workbook-data-message"))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.label(text.as_str());
                    ui.add_space(8.0);
                    ui.vertical_centered(|ui| {
                        ok = ui.button(crate::i18n::tr("확인")).clicked();
                    });
                });
            if ok || !open {
                if let Some(grid) = self.workbook_grids.get_mut(&active) {
                    grid.data_tools.message = None;
                }
            }
            return;
        }
        let Some(sheet) = self.workbook_grids.get(&active).map(|grid| grid.sheet) else { return };
        let Some(mut dialog) = self.workbook_grids.get_mut(&active).and_then(|grid| grid.data_tools.dialog.take()) else { return };
        let facts = self.facts(sheet, dialog.scope, dialog.header);
        let mut open = true;
        let mut outcome = Outcome::Open;
        let title = crate::i18n::tr(dialog.kind.title()).into_owned();
        egui::Window::new(title)
            .id(Id::new("workbook-data-tools"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .default_width(440.0)
            .show(ctx, |ui| {
                body(ui, &mut dialog, &facts);
                if let Some(error) = &dialog.error {
                    ui.colored_label(Color32::from_rgb(0xB0, 0x30, 0x30), crate::i18n::tr(error).as_ref());
                }
                ui.separator();
                ui.horizontal(|ui| {
                    let wizard = dialog.kind == Kind::TextToColumns;
                    if wizard && dialog.step > 0 && ui.button(crate::i18n::tr("돌아가기")).clicked() {
                        dialog.step -= 1;
                    }
                    if wizard && dialog.step < 2 {
                        if ui.button(crate::i18n::tr("다음")).clicked() {
                            dialog.step += 1;
                        }
                    } else if ui.button(crate::i18n::tr("확인")).clicked() {
                        outcome = Outcome::Submit;
                    }
                    if ui.button(crate::i18n::tr("취소")).clicked() {
                        outcome = Outcome::Cancel;
                    }
                });
            });
        let keep = match outcome {
            Outcome::Submit => match dialog.submit() {
                Ok((command, args)) => {
                    self.invoke_ui(command, args);
                    false
                }
                Err(message) => {
                    dialog.error = Some(message);
                    true
                }
            },
            Outcome::Cancel => false,
            Outcome::Open => open,
        };
        if keep {
            if let Some(grid) = self.workbook_grids.get_mut(&active) {
                grid.data_tools.dialog = Some(dialog);
            }
        }
    }
}

/// The dialog body of `dialog.kind`.
fn body(ui: &mut Ui, dialog: &mut Dialog, facts: &Facts) {
    match dialog.kind {
        Kind::Dedupe => {
            ui.checkbox(&mut dialog.header, crate::i18n::tr("데이터에 머리글 포함"));
            ui.label(crate::i18n::tr("중복 값을 판단할 열"));
            checkboxes(ui, &mut dialog.checked, &facts.titles);
        }
        Kind::Sort => sort_body(ui, dialog, facts),
        Kind::Subtotal => {
            ui.checkbox(&mut dialog.header, crate::i18n::tr("데이터에 머리글 포함"));
            ui.horizontal(|ui| {
                ui.label(crate::i18n::tr("그룹화할 열"));
                combo(ui, ("subtotal-group", 0), &mut dialog.group, &facts.titles);
            });
            ui.horizontal(|ui| {
                ui.label(crate::i18n::tr("사용할 함수"));
                let labels: Vec<&str> = FUNCTIONS.iter().map(|pair| pair.0).collect();
                combo(ui, ("subtotal-function", 0), &mut dialog.function, &labels_of(&labels));
            });
            ui.label(crate::i18n::tr("각 그룹에 부분합을 추가할 열"));
            checkboxes(ui, &mut dialog.checked, &facts.titles);
        }
        Kind::Outline { ungroup } => {
            ui.label(crate::i18n::tr(if ungroup { "그룹을 해제할 방향" } else { "그룹을 만들 방향" }));
            ui.radio_value(&mut dialog.rows, true, crate::i18n::tr("행"));
            ui.radio_value(&mut dialog.rows, false, crate::i18n::tr("열"));
        }
        Kind::TextToColumns => text_body(ui, dialog, facts),
        Kind::ProtectSheet => {
            password_rows(ui, &mut dialog.password, &mut dialog.confirm);
            ui.label(crate::i18n::tr("이 시트에서 사용자가 할 수 있는 작업"));
            allowance_rows(ui, &mut dialog.allow);
        }
        Kind::UnprotectSheet | Kind::UnprotectWorkbook => password_once(ui, &mut dialog.password),
        Kind::ProtectWorkbook => {
            password_rows(ui, &mut dialog.password, &mut dialog.confirm);
            ui.checkbox(&mut dialog.structure, crate::i18n::tr("구조"));
            ui.checkbox(&mut dialog.windows, crate::i18n::tr("창"));
        }
    }
}

fn sort_body(ui: &mut Ui, dialog: &mut Dialog, facts: &Facts) {
    ui.checkbox(&mut dialog.header, crate::i18n::tr("데이터에 머리글 포함"));
    ui.checkbox(&mut dialog.match_case, crate::i18n::tr("대/소문자 구분"));
    let keys = dialog.keys.len();
    let mut remove = None;
    for (index, key) in dialog.keys.iter_mut().enumerate() {
        ui.separator();
        // A colour key orders by "위에" or "아래에" only, so the custom list falls back to ascending.
        if key.on != 0 && key.order == 2 {
            key.order = 0;
        }
        ui.horizontal(|ui| {
            ui.label(crate::i18n::tr("정렬 기준"));
            combo(ui, ("sort-column", index), &mut key.column, &facts.titles);
            combo(ui, ("sort-on", index), &mut key.on, &labels_of(&ON_LABELS));
            if key.on != 0 {
                let options = if key.on == 1 { facts.fills.get(key.column) } else { facts.fonts.get(key.column) };
                let options = options.cloned().unwrap_or_default();
                colour_combo(ui, ("sort-colour", index), &mut key.colour, &options);
            }
        });
        ui.horizontal(|ui| {
            ui.label(crate::i18n::tr("순서"));
            let order_labels = if key.on == 0 { labels_of(&ORDER_LABELS) } else { labels_of(&COLOUR_ORDER_LABELS) };
            combo(ui, ("sort-order", index), &mut key.order, &order_labels);
            if key.on == 0 && key.order == 2 {
                ui.text_edit_singleline(&mut key.custom);
            }
            if keys > 1 && ui.button(crate::i18n::tr("기준 삭제")).clicked() {
                remove = Some(index);
            }
        });
    }
    if let Some(index) = remove {
        dialog.keys.remove(index);
    }
    if ui.button(crate::i18n::tr("기준 추가")).clicked() {
        dialog.keys.push(SortKey { column: 0, on: 0, colour: None, order: 0, custom: String::new() });
    }
}

fn text_body(ui: &mut Ui, dialog: &mut Dialog, facts: &Facts) {
    match dialog.step {
        0 => {
            ui.label(crate::i18n::tr("원본 데이터 유형을 선택하십시오."));
            ui.radio_value(&mut dialog.fixed, false, crate::i18n::tr("구분 기호에 의해 분리됨"));
            ui.radio_value(&mut dialog.fixed, true, crate::i18n::tr("각 필드의 너비가 일정함"));
        }
        1 if dialog.fixed => {
            ui.label(crate::i18n::tr("나눌 위치를 쉼표로 구분해 입력하십시오. 예: 3,5 (3번째 문자 뒤에서 나눔)"));
            ui.text_edit_singleline(&mut dialog.breaks);
        }
        1 => {
            ui.label(crate::i18n::tr("구분 기호"));
            for (flag, label) in dialog.delimiters.iter_mut().zip(["탭", "세미콜론", "쉼표", "공백"]) {
                ui.checkbox(flag, crate::i18n::tr(label));
            }
            ui.horizontal(|ui| {
                ui.label(crate::i18n::tr("기타"));
                ui.text_edit_singleline(&mut dialog.other);
            });
            ui.checkbox(&mut dialog.consecutive, crate::i18n::tr("연속된 구분 기호를 하나로 처리"));
            ui.horizontal(|ui| {
                ui.label(crate::i18n::tr("텍스트 한정자"));
                combo(ui, ("text-qualifier", 0), &mut dialog.qualifier, &labels_of(&["(없음)", "\"", "'"]));
            });
        }
        _ => text_format_body(ui, dialog, facts),
    }
}

/// Text to Columns, step 3, laid out as Excel's wizard page: the preview of the first rows, whose column headers show each
/// column's data format (a click selects the column), and the radio group for the selected column. 날짜 takes its date order
/// from the drop-down beside it, which starts at 년월일 as in Excel.
fn text_format_body(ui: &mut Ui, dialog: &mut Dialog, facts: &Facts) {
    let split = dialog.text_split_value().ok().and_then(|value| serde_json::from_value::<TextSplit>(value).ok());
    let rows: Vec<Vec<String>> = facts
        .texts
        .iter()
        .take(PREVIEW_ROWS)
        .map(|text| match &split {
            Some(split) => parts(text, split),
            None => vec![text.clone()],
        })
        .collect();
    let width = rows.iter().map(Vec::len).max().unwrap_or(0).max(1);
    dialog.formats.resize(width, TextColumnFormat::General);
    dialog.selected_part = dialog.selected_part.min(width - 1);
    egui::Grid::new("text-wizard-preview").striped(true).show(ui, |ui| {
        for part in 0..width {
            let header = crate::i18n::tr(format_label(dialog.formats[part]));
            if ui.selectable_label(dialog.selected_part == part, header).clicked() {
                dialog.selected_part = part;
            }
        }
        ui.end_row();
        for row in &rows {
            for part in 0..width {
                ui.label(row.get(part).map(String::as_str).unwrap_or(""));
            }
            ui.end_row();
        }
    });
    let part = dialog.selected_part;
    let current = dialog.formats[part];
    let is_date = DATE_ORDERS.iter().any(|(_, format)| *format == current);
    let default_date = DATE_ORDERS.iter().position(|(_, format)| *format == TextColumnFormat::Ymd).unwrap_or(0);
    let mut date_index = DATE_ORDERS.iter().position(|(_, format)| *format == current).unwrap_or(default_date);
    let mut next = current;
    ui.group(|ui| {
        ui.label(crate::i18n::tr("열 데이터 서식"));
        if ui.radio(current == TextColumnFormat::General, crate::i18n::tr("일반")).clicked() {
            next = TextColumnFormat::General;
        }
        if ui.radio(current == TextColumnFormat::Text, crate::i18n::tr("텍스트")).clicked() {
            next = TextColumnFormat::Text;
        }
        ui.horizontal(|ui| {
            if ui.radio(is_date, crate::i18n::tr("날짜")).clicked() {
                next = DATE_ORDERS[date_index].1;
            }
            let before = date_index;
            let labels: Vec<String> = DATE_ORDERS.iter().map(|(label, _)| crate::i18n::tr(label).into_owned()).collect();
            combo(ui, ("text-date-order", part), &mut date_index, &labels);
            if date_index != before {
                next = DATE_ORDERS[date_index].1;
            }
        });
        if ui.radio(current == TextColumnFormat::Skip, crate::i18n::tr(format_label(TextColumnFormat::Skip))).clicked() {
            next = TextColumnFormat::Skip;
        }
    });
    dialog.formats[part] = next;
}

/// The label of a data format, in the preview header and the radio group of the wizard.
fn format_label(format: TextColumnFormat) -> &'static str {
    match format {
        TextColumnFormat::General => "일반",
        TextColumnFormat::Text => "텍스트",
        TextColumnFormat::Skip => "열 가져오지 않음(건너뜀)",
        other => DATE_ORDERS.iter().find(|(_, date)| *date == other).map_or("일반", |(label, _)| *label),
    }
}

/// The rows of the Text to Columns preview.
const PREVIEW_ROWS: usize = 5;

/// The date orders of 날짜 in the wizard, in Excel's drop-down order.
const DATE_ORDERS: [(&str, TextColumnFormat); 6] = [
    ("월일년", TextColumnFormat::Mdy),
    ("일월년", TextColumnFormat::Dmy),
    ("년월일", TextColumnFormat::Ymd),
    ("월년일", TextColumnFormat::Myd),
    ("일년월", TextColumnFormat::Dym),
    ("년일월", TextColumnFormat::Ydm),
];

fn allowance_rows(ui: &mut Ui, allow: &mut SheetAllowances) {
    let SheetAllowances {
        select_locked_cells,
        select_unlocked_cells,
        format_cells,
        format_columns,
        format_rows,
        insert_columns,
        insert_rows,
        insert_hyperlinks,
        delete_columns,
        delete_rows,
        sort,
        autofilter,
        pivot_tables,
        edit_objects,
        edit_scenarios,
    } = allow;
    let rows: [(&str, &mut bool); 15] = [
        ("잠긴 셀 선택", select_locked_cells),
        ("잠금 해제된 셀 선택", select_unlocked_cells),
        (if crate::i18n::language() == crate::i18n::Language::English { "Format cells" } else { "셀 서식" }, format_cells),
        ("열 서식", format_columns),
        ("행 서식", format_rows),
        ("열 삽입", insert_columns),
        ("행 삽입", insert_rows),
        ("하이퍼링크 삽입", insert_hyperlinks),
        ("열 삭제 작업", delete_columns),
        ("행 삭제 작업", delete_rows),
        ("정렬 작업", sort),
        ("자동 필터 사용", autofilter),
        ("피벗 테이블 및 피벗 차트 사용", pivot_tables),
        ("개체 편집", edit_objects),
        ("시나리오 편집", edit_scenarios),
    ];
    for (label, flag) in rows {
        ui.checkbox(flag, crate::i18n::tr(label));
    }
}

fn password_rows(ui: &mut Ui, password: &mut String, confirm: &mut String) {
    ui.horizontal(|ui| {
        ui.label(crate::i18n::tr("암호 (선택 사항)"));
        ui.add(egui::TextEdit::singleline(password).password(true));
    });
    ui.horizontal(|ui| {
        ui.label(crate::i18n::tr("암호 다시 입력"));
        ui.add(egui::TextEdit::singleline(confirm).password(true));
    });
}

fn password_once(ui: &mut Ui, password: &mut String) {
    ui.horizontal(|ui| {
        ui.label(crate::i18n::tr("암호"));
        ui.add(egui::TextEdit::singleline(password).password(true));
    });
}

fn checkboxes(ui: &mut Ui, checked: &mut [bool], titles: &[String]) {
    for (flag, title) in checked.iter_mut().zip(titles) {
        ui.checkbox(flag, title.as_str());
    }
}

fn labels_of(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| crate::i18n::tr(item).into_owned()).collect()
}

fn combo(ui: &mut Ui, salt: (&'static str, usize), selected: &mut usize, items: &[String]) {
    let text = items.get(*selected).cloned().unwrap_or_default();
    egui::ComboBox::from_id_salt(salt).selected_text(text).show_ui(ui, |ui| {
        for (index, item) in items.iter().enumerate() {
            ui.selectable_value(selected, index, item.as_str());
        }
    });
}

fn colour_combo(ui: &mut Ui, salt: (&'static str, usize), selected: &mut Option<String>, options: &[(String, String)]) {
    let text = options
        .iter()
        .find(|(_, value)| Some(value) == selected.as_ref())
        .map_or_else(|| crate::i18n::tr("색 없음").into_owned(), |(grid, _)| grid.clone());
    egui::ComboBox::from_id_salt(salt).selected_text(text).show_ui(ui, |ui| {
        ui.selectable_value(selected, None, crate::i18n::tr("색 없음"));
        for (grid, value) in options {
            ui.selectable_value(selected, Some(value.clone()), grid.as_str());
        }
    });
}

#[cfg(test)]
mod acceptance_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dedupe_dialog_sends_its_checked_columns_one_based() {
        let mut dialog = Dialog::open(Kind::Dedupe, (2, 1, 10, 3), true, 3);
        dialog.checked = vec![true, false, true];
        let (command, args) = dialog.submit().unwrap();
        assert_eq!(command, "workbook.dedupe_run");
        assert_eq!(args, json!({"range": "A2:C10", "columns": [1, 3], "header": true}));
    }

    #[test]
    fn a_colour_key_sends_the_engine_colour_and_the_chosen_order() {
        let mut dialog = Dialog::open(Kind::Sort, (1, 1, 9, 2), true, 2);
        dialog.keys = vec![SortKey { column: 1, on: 1, colour: engine_colour("#FF0000"), order: 0, custom: String::new() }];
        let (command, args) = dialog.submit().unwrap();
        assert_eq!(command, "workbook.sort_run");
        assert_eq!(args["keys"], json!([{"column": 2, "descending": false, "on": "cell_color", "colour": "rgb:FFFF0000"}]));
        assert_eq!(args["header"], json!(true));
    }

    #[test]
    fn a_custom_list_sends_its_items_in_order_and_ascending() {
        let mut dialog = Dialog::open(Kind::Sort, (1, 1, 9, 1), false, 1);
        dialog.keys[0].order = 2;
        dialog.keys[0].custom = "Sun, Mon, Tue".into();
        let (_, args) = dialog.submit().unwrap();
        assert_eq!(args["keys"][0]["custom_order"], json!(["Sun", "Mon", "Tue"]));
        assert_eq!(args["keys"][0]["descending"], json!(false));
    }

    #[test]
    fn the_subtotal_dialog_sends_the_function_name_the_contract_reads() {
        let mut dialog = Dialog::open(Kind::Subtotal, (1, 1, 9, 3), true, 3);
        dialog.checked = vec![false, true, true];
        dialog.function = 2;
        let (command, args) = dialog.submit().unwrap();
        assert_eq!(command, "workbook.subtotal_run");
        assert_eq!(args["group_column"], json!(1));
        assert_eq!(args["columns"], json!([2, 3]));
        let function: SubtotalFunction = serde_json::from_value(args["function"].clone()).unwrap();
        assert_eq!(function, SubtotalFunction::CountNumbers);
    }

    #[test]
    fn the_outline_dialog_sends_its_axis_and_the_ungroup_flag() {
        let dialog = Dialog::open(Kind::Outline { ungroup: true }, (3, 1, 5, 1), false, 1);
        let (command, args) = dialog.submit().unwrap();
        assert_eq!(command, "workbook.outline_group");
        assert_eq!(args, json!({"range": "A3:A5", "axis": "rows", "ungroup": true}));
    }

    #[test]
    fn the_text_wizard_sends_a_split_the_contract_reads() {
        let mut dialog = Dialog::open(Kind::TextToColumns, (1, 1, 9, 1), false, 1);
        dialog.delimiters = [false, false, true, false];
        let (command, args) = dialog.submit().unwrap();
        assert_eq!(command, "workbook.text_to_columns_run");
        let split: TextSplit = serde_json::from_value(args["split"].clone()).unwrap();
        assert_eq!(
            split,
            TextSplit::Delimited { tab: false, semicolon: false, comma: true, space: false, other: None, consecutive: false, qualifier: Some("\"".into()) }
        );
        dialog.fixed = true;
        dialog.breaks = "3, 5".into();
        let (_, args) = dialog.submit().unwrap();
        let split: TextSplit = serde_json::from_value(args["split"].clone()).unwrap();
        assert_eq!(split, TextSplit::Fixed { breaks: vec![3, 5] });
    }

    #[test]
    fn the_text_wizard_sends_the_data_format_of_each_part_in_order() {
        let mut dialog = Dialog::open(Kind::TextToColumns, (1, 1, 9, 1), false, 1);
        dialog.formats = vec![TextColumnFormat::Mdy, TextColumnFormat::Skip, TextColumnFormat::General];
        let (command, args) = dialog.submit().unwrap();
        assert_eq!(command, "workbook.text_to_columns_run");
        assert_eq!(args["columns"], json!(["mdy", "skip", "general"]));
        let format: TextColumnFormat = serde_json::from_value(json!("ydm")).unwrap();
        assert_eq!(format, TextColumnFormat::Ydm);
    }

    #[test]
    fn a_protect_dialog_needs_the_same_password_twice_and_sends_its_allowances() {
        let mut dialog = Dialog::open(Kind::ProtectSheet, (1, 1, 1, 1), false, 1);
        dialog.password = "pw".into();
        dialog.confirm = "pv".into();
        assert!(dialog.submit().is_err());
        dialog.confirm = "pw".into();
        dialog.allow.format_cells = true;
        let (command, args) = dialog.submit().unwrap();
        assert_eq!(command, "workbook.protect_sheet_run");
        assert_eq!(args["password"], json!("pw"));
        assert_eq!(args["allow"]["format_cells"], json!(true));
        assert_eq!(args["allow"]["select_locked_cells"], json!(true));
    }

    #[test]
    fn an_empty_password_is_sent_as_null() {
        let dialog = Dialog::open(Kind::UnprotectSheet, (1, 1, 1, 1), false, 1);
        let (command, args) = dialog.submit().unwrap();
        assert_eq!(command, "workbook.unprotect_sheet_run");
        assert_eq!(args, json!({"password": null}));
    }

    #[test]
    fn grid_colours_map_to_the_engine_form_only_when_they_are_rgb() {
        assert_eq!(engine_colour("#ff0000").as_deref(), Some("rgb:FFFF0000"));
        assert_eq!(engine_colour("#FF000080"), None);
        assert_eq!(engine_colour("red"), None);
    }

    #[test]
    fn the_dedupe_message_is_excels_korean_text_with_the_counts() {
        // Excel 16 (Korean) message boxes: six rows with three distinct values and a header; no duplicates; two repeats of one
        // value among five rows without a header; six repeats among ten rows with four distinct values.
        assert_eq!(dedupe_message(0, 3), "중복된 값이 없습니다.");
        assert_eq!(dedupe_message(3, 3), "3개의 중복된 값이 검색되어 제거했습니다. 3개의 고유한 값은 그대로 유지됩니다.");
        assert_eq!(dedupe_message(2, 3), "2개의 중복된 값이 검색되어 제거했습니다. 3개의 고유한 값은 그대로 유지됩니다.");
        assert_eq!(dedupe_message(6, 4), "6개의 중복된 값이 검색되어 제거했습니다. 4개의 고유한 값은 그대로 유지됩니다.");
    }

    #[test]
    fn a_data_tool_dialog_opens_right_after_a_sheet_rename_without_a_redraw() {
        use crate::app::test_support::{Host, Window};
        let mut host = Host::start();
        let id = host.create("xlsx", "시트");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).expect("the workbook has a grid").destination_for_test((2, 2), (2, 2));
        window.step(&mut host, "workbook.rename_sheet", json!({"name": "이름"})).expect("the sheet is renamed");
        // No draw here: the window has not drawn the renamed sheet yet. A dialog sends no change. The run commands are left out:
        // the host refuses the outline change, because the command's Data intent does not cover the Content intent its edit needs.
        window.step(&mut host, "workbook.data_dialog_open", json!({"dialog": "outline_group"})).expect("the dialog opens right after the rename");
    }
}
