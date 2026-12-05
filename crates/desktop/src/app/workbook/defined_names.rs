//! Defined names of a workbook (X5-D): 이름 관리자, 이름 정의 and 선택 영역에서 이름 만들기. The names come from the file
//! (`native.preserved` under `WORKBOOK_NAMES_KEY`); each change sends one `EditOfficeObject`, and the engine keeps the formulas
//! that use a renamed name. The labels are Excel's Korean texts.

use super::conditional::{area_text, range_bounds};
use super::*;
use designllm_contracts::{Artifact, OfficeEdit, Worksheet, WORKBOOK_NAMES_KEY};
use eframe::egui::{self, Id};
use serde_json::{json, Value};

/// Labels of the 이름 관리자, 새 이름, 이름 편집 and 선택 영역에서 이름 만들기 dialogs, as Korean keys (`tr` gives the English).
pub(super) mod labels {
    pub(in crate::app::workbook) const MANAGER_TITLE: &str = "이름 관리자";
    pub(in crate::app::workbook) const HEADERS: [&str; 5] = ["이름", "값", "참조 대상", "범위", "설명"];
    pub(in crate::app::workbook) const NEW_BUTTON: &str = "새로 만들기...";
    pub(in crate::app::workbook) const EDIT_BUTTON: &str = "편집...";
    pub(in crate::app::workbook) const DELETE_BUTTON: &str = "삭제";
    pub(in crate::app::workbook) const CLOSE_BUTTON: &str = "닫기";
    pub(in crate::app::workbook) const NEW_NAME_TITLE: &str = "새 이름";
    pub(in crate::app::workbook) const EDIT_NAME_TITLE: &str = "이름 편집";
    pub(in crate::app::workbook) const NAME_LABEL: &str = "이름:";
    pub(in crate::app::workbook) const SCOPE_LABEL: &str = "범위:";
    pub(in crate::app::workbook) const WORKBOOK_SCOPE: &str = "통합 문서";
    pub(in crate::app::workbook) const COMMENT_LABEL: &str = "설명:";
    pub(in crate::app::workbook) const REFERS_TO_LABEL: &str = "참조 대상:";
    pub(in crate::app::workbook) const OK_LABEL: &str = "확인";
    pub(in crate::app::workbook) const CANCEL_LABEL: &str = "취소";
    pub(in crate::app::workbook) const FROM_SELECTION_TITLE: &str = "선택 영역에서 이름 만들기";
    pub(in crate::app::workbook) const FROM_SELECTION_FLAGS: [&str; 4] = ["첫 행", "왼쪽 열", "끝 행", "오른쪽 열"];
}

/// A name as the file lists it: `scope` is the zero-based sheet index, `None` for the workbook. `value` is the 값 the
/// engine computed for a formula name, when the file's list carries one (see `name_value`).
#[derive(Clone, Debug, PartialEq)]
struct NameRow {
    name: String,
    scope: Option<u32>,
    refers_to: String,
    hidden: bool,
    comment: String,
    value: Option<String>,
}

/// The fields of a name as the 새 이름 and 이름 편집 windows hold them. `refers_to` has no leading `=`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::app) struct NameDraft {
    name: String,
    scope: Option<u32>,
    refers_to: String,
    comment: String,
    hidden: bool,
}

/// The name windows open on the active workbook.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::app) enum NameDialog {
    /// 이름 관리자: `selected` is the row chosen for 편집 or 삭제.
    Manager { selected: Option<usize> },
    /// 새 이름 (`original` None) or 이름 편집 of the name `original` (its name and scope). `from_manager` returns to the manager.
    Edit { original: Option<(String, Option<u32>)>, draft: NameDraft, from_manager: bool },
    /// 선택 영역에서 이름 만들기 for the A1 `range`; `flags` are the top row, the left column, the bottom row and the right column.
    FromSelection { range: String, flags: [bool; 4] },
}

/// The names of the file, in file order.
fn parse_rows(value: Option<&Value>) -> Vec<NameRow> {
    let Some(items) = value.and_then(Value::as_array) else { return Vec::new() };
    items
        .iter()
        .filter_map(|item| {
            Some(NameRow {
                name: item.get("name")?.as_str()?.to_owned(),
                scope: item.get("scope").and_then(Value::as_u64).map(|s| s as u32),
                refers_to: item.get("refers_to").and_then(Value::as_str).unwrap_or("").to_owned(),
                hidden: item.get("hidden").and_then(Value::as_bool).unwrap_or(false),
                comment: item.get("comment").and_then(Value::as_str).unwrap_or("").to_owned(),
                value: item.get("value").and_then(Value::as_str).map(str::to_owned),
            })
        })
        .collect()
}

/// The defined names of the open workbook's file, as the engine listed them into `native.preserved` when it read the file.
fn file_names(artifact: Option<&Artifact>) -> Vec<NameRow> {
    parse_rows(artifact.and_then(|a| a.native.as_ref()).and_then(|n| n.preserved.get(WORKBOOK_NAMES_KEY)))
}

/// The defined names of the file, as the reference trace reads them (`trace.rs`).
pub(super) fn name_refs(value: Option<&Value>) -> Vec<super::trace::NameRef> {
    parse_rows(value)
        .into_iter()
        .map(|row| super::trace::NameRef { name: row.name, scope: row.scope.map(|sheet| sheet as usize), refers_to: row.refers_to })
        .collect()
}

/// The scope as the name windows show it: 통합 문서 for the workbook, else the sheet's name.
fn scope_label(scope: Option<u32>, sheet_names: &[String]) -> String {
    match scope {
        None => crate::i18n::tr(labels::WORKBOOK_SCOPE).into_owned(),
        Some(index) => sheet_names.get(index as usize).cloned().unwrap_or_default(),
    }
}

/// The largest range that 이름 관리자 lists element by element, measured (`arrays` in `defined_names_truth.json`). A larger range
/// shows `{...}` here so that the dialog stays quick; Excel above this size is not measured.
const LIST_CELL_LIMIT: u64 = 100_000;

/// A name's 값 as Excel 16 ko-KR draws it (measured, `defined_names_truth.json`). `engine` is the value the engine computed for
/// a formula name, if it did; the text decides everything else:
/// - a text constant (`"hello"`) shows its text, a number constant shows `constant_number`;
/// - a formula with a function call, a parenthesis or a percent sign (`SUM(...)`, `(1+2)`, `50%`) shows `{...}`;
/// - a reference to one cell shows the cell's display text; a range shows an array text: `;` between rows, `,` between
///   columns, every element in quotes, an empty cell as `""` (`{"10";"20";"30"}`, `{"15","17";"0.25",""}`);
/// - a 3-D reference (`Sheet1:Sheet2!$B$2`) shows `{...}`;
/// - any other formula (`TaxRate*100`, `1/0`, `"a"&"b"`) shows the engine's value, blank when there is none.
fn name_value(refers_to: &str, sheets: &[Worksheet], engine: Option<&str>) -> String {
    let text = refers_to.trim();
    if let Some(literal) = text_constant(text) {
        return literal;
    }
    if is_number_literal(text) {
        return constant_number(text).unwrap_or_default();
    }
    if is_array_formula(text) {
        return "{...}".into();
    }
    let from_engine = || engine.unwrap_or_default().to_owned();
    let Some((sheet_part, address)) = text.rsplit_once('!') else { return from_engine() };
    if sheet_part.contains(':') {
        return "{...}".into();
    }
    let sheet = sheet_part.trim_matches('\'').replace("''", "'");
    let Some(((top, left), (bottom, right))) = range_bounds(&address.replace('$', "")) else { return from_engine() };
    let Some(ws) = sheets.iter().find(|ws| ws.name == sheet) else { return from_engine() };
    let display = |row: u32, col: u32| ws.cells.get(&format!("{}{row}", column_name(col))).map_or_else(String::new, |cell| cell.display.clone());
    if top == bottom && left == right {
        return display(top, left);
    }
    let cells = u64::from(bottom - top + 1) * u64::from(right - left + 1);
    if cells > LIST_CELL_LIMIT {
        return "{...}".into();
    }
    let rows: Vec<String> = (top..=bottom).map(|row| (left..=right).map(|col| array_element(&display(row, col))).collect::<Vec<_>>().join(",")).collect();
    format!("{{{}}}", rows.join(";"))
}

/// Whether a refers-to text is a plain number (`6.28318`, `-2`, `1E+3`).
fn is_number_literal(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')) && text.parse::<f64>().is_ok()
}

/// A number constant as 이름 관리자 shows it (measured, `constants` in the truth file): its first 15 significant digits, cut
/// rather than rounded, in plain digits with no exponent and no trailing zeros (`0.1234567890123449` shows
/// `0.123456789012344`, `1E+20` shows `100000000000000000000`, `1.5E-10` shows `0.00000000015`).
fn constant_number(text: &str) -> Option<String> {
    let (negative, unsigned) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
        Some(at) => (&unsigned[..at], unsigned[at + 1..].parse::<i64>().ok()?),
        None => (unsigned, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if (whole.is_empty() && fraction.is_empty()) || !whole.bytes().chain(fraction.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    // The digits, and how many of them come before the decimal point.
    let mut digits = format!("{whole}{fraction}");
    let mut point = whole.len() as i64 + exponent;
    let leading = digits.len() - digits.trim_start_matches('0').len();
    digits.drain(..leading);
    point -= leading as i64;
    if digits.is_empty() {
        return Some("0".into());
    }
    let significant: String = digits.trim_end_matches('0').chars().take(15).collect();
    let plain = if point <= 0 {
        format!("0.{}{significant}", "0".repeat(point.unsigned_abs() as usize))
    } else if point as usize >= significant.len() {
        format!("{significant}{}", "0".repeat(point as usize - significant.len()))
    } else {
        let (whole, fraction) = significant.split_at(point as usize);
        format!("{whole}.{fraction}")
    };
    Some(if negative { format!("-{plain}") } else { plain })
}

/// The text of a text constant, without its quotes; two quotes inside it are one quote. None for any other text.
fn text_constant(text: &str) -> Option<String> {
    let inner = text.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '"' && chars.next() != Some('"') {
            return None;
        }
        out.push(c);
    }
    Some(out)
}

/// Whether a formula has a function call, a parenthesis or a percent sign outside its quoted texts and sheet names. Excel
/// draws such a formula's 값 as `{...}` whatever it computes (measured: `=ABS(-2)+1`, `=(1+2)`, `=-(2*3)`, `=50%`,
/// `=SUM(...)+1`, `=NA()`). A quoted text or a quoted sheet name is one token here; that is not measured in Excel.
fn is_array_formula(text: &str) -> bool {
    let mut quote: Option<char> = None;
    for c in text.chars() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None => match c {
                '"' | '\'' => quote = Some(c),
                '(' | '%' => return true,
                _ => {}
            },
        }
    }
    false
}

/// An element of an array value: its text in quotes, with a quote inside doubled.
fn array_element(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

/// The names 이름 관리자 lists, in Excel's order: hidden names are left out (Excel does not list them), the rest sort by
/// name without case, and a sheet name comes before a workbook name of the same name (measured: `TaxRate` on Sheet2 is
/// listed before `TaxRate` of the workbook, whatever the file's order).
fn listed_names(rows: &[NameRow]) -> Vec<NameRow> {
    let mut listed: Vec<NameRow> = rows.iter().filter(|row| !row.hidden).cloned().collect();
    listed.sort_by(|a, b| {
        a.name.to_lowercase().cmp(&b.name.to_lowercase()).then((a.scope.is_none()).cmp(&b.scope.is_none())).then(a.scope.cmp(&b.scope))
    });
    listed
}

/// The absolute reference of a range on a sheet, written as the Refers To box shows it: `Sheet1!$A$1:$B$2`.
fn absolute_reference(sheet: &str, (top, left): (u32, u32), (bottom, right): (u32, u32)) -> String {
    let quoted = if !sheet.is_empty() && sheet.chars().all(|c| c.is_alphanumeric() || c == '_') {
        sheet.to_owned()
    } else {
        format!("'{}'", sheet.replace('\'', "''"))
    };
    let cell = |row: u32, col: u32| format!("${}${row}", column_name(col));
    if top == bottom && left == right {
        format!("{quoted}!{}", cell(top, left))
    } else {
        format!("{quoted}!{}:{}", cell(top, left), cell(bottom, right))
    }
}

fn text_arg(args: &Value, key: &str) -> Result<String, String> {
    args.get(key).and_then(Value::as_str).map(str::to_owned).ok_or_else(|| format!("{key}가 필요합니다"))
}

fn scope_arg(args: &Value, key: &str) -> Option<u32> {
    args.get(key).and_then(Value::as_u64).map(|s| s as u32)
}

fn optional_text_arg(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
}

impl DesktopApp {
    /// The active sheet index, its name, and the selection of the active grid.
    fn names_selection(&self) -> Result<(usize, String, ((u32, u32), (u32, u32))), String> {
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?;
        let grid = self.workbook_grids.get(&active.id).ok_or("셀을 선택해 주세요")?;
        let ArtifactBody::Workbook(sheets) = &self.artifact.as_ref().filter(|a| a.id == active.id && a.revision == active.revision).ok_or("작업물을 아직 읽는 중입니다")?.body else {
            return Err("통합 문서가 아닙니다".into());
        };
        let sheet = sheets.get(grid.sheet).ok_or("시트를 찾을 수 없습니다")?;
        Ok((grid.sheet, sheet.name.clone(), grid.selection_bounds()))
    }

    /// The name commands. The three windows open on the selection; the edits send one `EditOfficeObject` each.
    pub(in crate::app) fn workbook_names_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        match id {
            "workbook.name_manage" => return self.open_name_dialog(NameDialog::Manager { selected: None }),
            "workbook.name_new" => {
                let (_, sheet, ((top, left), (bottom, right))) = self.names_selection()?;
                let draft = NameDraft { refers_to: absolute_reference(&sheet, (top, left), (bottom, right)), ..NameDraft::default() };
                return self.open_name_dialog(NameDialog::Edit { original: None, draft, from_manager: false });
            }
            "workbook.name_from_selection" => {
                let (_, _, ((top, left), (bottom, right))) = self.names_selection()?;
                let range = area_text(top, left, bottom, right);
                return self.open_name_dialog(NameDialog::FromSelection { range, flags: [true, true, false, false] });
            }
            "workbook.name_add" | "workbook.name_edit" | "workbook.name_delete" | "workbook.name_create" => {}
            _ => return Err(format!("알 수 없는 이름 명령입니다: {id}")),
        }
        let (sheet, _, selection) = self.names_selection()?;
        let edit = match id {
            "workbook.name_add" => OfficeEdit::AddDefinedName {
                name: text_arg(args, "name")?,
                scope: scope_arg(args, "scope"),
                refers_to: text_arg(args, "refers_to")?,
                hidden: false,
                comment: optional_text_arg(args, "comment"),
            },
            "workbook.name_edit" => OfficeEdit::EditDefinedName {
                name: text_arg(args, "name")?,
                scope: scope_arg(args, "scope"),
                new_name: text_arg(args, "new_name")?,
                new_scope: scope_arg(args, "new_scope"),
                refers_to: text_arg(args, "refers_to")?,
                hidden: args.get("hidden").and_then(Value::as_bool).unwrap_or(false),
                comment: optional_text_arg(args, "comment"),
            },
            "workbook.name_delete" => OfficeEdit::DeleteDefinedName { name: text_arg(args, "name")?, scope: scope_arg(args, "scope") },
            _ => {
                let range = match args.get("range").and_then(Value::as_str) {
                    Some(text) => {
                        range_bounds(text).ok_or("범위를 읽을 수 없습니다")?;
                        text.to_owned()
                    }
                    None => {
                        let ((top, left), (bottom, right)) = selection;
                        area_text(top, left, bottom, right)
                    }
                };
                let flag = |key: &str| args.get(key).and_then(Value::as_bool).unwrap_or(false);
                OfficeEdit::CreateNamesFromSelection { range, top: flag("top"), left: flag("left"), bottom: flag("bottom"), right: flag("right") }
            }
        };
        let object_id = (sheet + 1).to_string();
        self.change_needed(vec![Operation::EditOfficeObject { object_id, edit }])
    }

    fn open_name_dialog(&mut self, dialog: NameDialog) -> Result<(), String> {
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?.id.clone();
        let grid = self.workbook_grids.get_mut(&active).ok_or("셀을 선택해 주세요")?;
        grid.name_dialog = Some(dialog);
        Ok(())
    }

    /// Draws the name windows of the active workbook and sends what they ask for.
    pub(in crate::app) fn draw_name_dialog(&mut self, ctx: &egui::Context) {
        let Some(active) = self.active.as_ref().filter(|a| a.kind.is_workbook()).map(|a| a.id.clone()) else { return };
        let Some(ArtifactBody::Workbook(sheets)) = self.artifact.as_ref().filter(|a| a.id == active).map(|a| &a.body) else { return };
        let sheet_names: Vec<String> = sheets.iter().map(|ws| ws.name.clone()).collect();
        let rows = listed_names(&file_names(self.artifact.as_ref()));
        let values: Vec<String> = rows.iter().map(|row| name_value(&row.refers_to, sheets, row.value.as_deref())).collect();
        let Some(grid) = self.workbook_grids.get_mut(&active) else { return };
        let Some(dialog) = grid.name_dialog.take() else { return };
        let selection = grid.selection_bounds();
        let sheet_name = sheet_names.get(grid.sheet).cloned().unwrap_or_default();
        let mut keep: Option<NameDialog> = None;
        let mut actions: Vec<(&'static str, Value)> = Vec::new();
        match dialog {
            NameDialog::Manager { selected } => {
                let mut open = true;
                let mut chosen = selected;
                let mut command: Option<&'static str> = None;
                egui::Window::new(crate::i18n::tr(labels::MANAGER_TITLE).as_ref()).id(Id::new("workbook-name-manager")).open(&mut open).collapsible(false).default_width(680.0).show(ctx, |ui| {
                    egui::Grid::new("workbook-name-list").striped(true).min_col_width(70.0).show(ui, |ui| {
                        for header in labels::HEADERS {
                            ui.strong(crate::i18n::tr(header).as_ref());
                        }
                        ui.end_row();
                        for (index, row) in rows.iter().enumerate() {
                            if ui.selectable_label(chosen == Some(index), row.name.as_str()).clicked() {
                                chosen = Some(index);
                            }
                            ui.label(values[index].as_str());
                            ui.label(format!("={}", row.refers_to));
                            ui.label(scope_label(row.scope, &sheet_names));
                            ui.label(row.comment.as_str());
                            ui.end_row();
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.button(crate::i18n::tr(labels::NEW_BUTTON).as_ref()).clicked() {
                            command = Some("new");
                        }
                        if ui.add_enabled(chosen.is_some(), egui::Button::new(crate::i18n::tr(labels::EDIT_BUTTON).as_ref())).clicked() {
                            command = Some("edit");
                        }
                        if ui.add_enabled(chosen.is_some(), egui::Button::new(crate::i18n::tr(labels::DELETE_BUTTON).as_ref())).clicked() {
                            command = Some("delete");
                        }
                        if ui.button(crate::i18n::tr(labels::CLOSE_BUTTON).as_ref()).clicked() {
                            command = Some("close");
                        }
                    });
                });
                let row = chosen.and_then(|index| rows.get(index));
                match command {
                    Some("new") => {
                        let draft = NameDraft { refers_to: absolute_reference(&sheet_name, selection.0, selection.1), ..NameDraft::default() };
                        keep = Some(NameDialog::Edit { original: None, draft, from_manager: true });
                    }
                    Some("edit") => {
                        if let Some(row) = row {
                            let draft = NameDraft { name: row.name.clone(), scope: row.scope, refers_to: row.refers_to.clone(), comment: row.comment.clone(), hidden: row.hidden };
                            keep = Some(NameDialog::Edit { original: Some((row.name.clone(), row.scope)), draft, from_manager: true });
                        }
                    }
                    Some("delete") => {
                        if let Some(row) = row {
                            actions.push(("workbook.name_delete", json!({ "name": row.name, "scope": row.scope })));
                        }
                        keep = Some(NameDialog::Manager { selected: None });
                    }
                    Some(_) => {}
                    None if open => keep = Some(NameDialog::Manager { selected: chosen }),
                    None => {}
                }
            }
            NameDialog::Edit { original, mut draft, from_manager } => {
                let mut open = true;
                let mut submit = false;
                let mut cancel = false;
                let title = if original.is_some() { labels::EDIT_NAME_TITLE } else { labels::NEW_NAME_TITLE };
                egui::Window::new(crate::i18n::tr(title).as_ref()).id(Id::new("workbook-name-edit")).open(&mut open).collapsible(false).resizable(false).default_width(440.0).show(ctx, |ui| {
                    egui::Grid::new("workbook-name-form").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                        ui.label(crate::i18n::tr(labels::NAME_LABEL).as_ref());
                        ui.add(egui::TextEdit::singleline(&mut draft.name).desired_width(300.0));
                        ui.end_row();
                        ui.label(crate::i18n::tr(labels::SCOPE_LABEL).as_ref());
                        egui::ComboBox::from_id_salt("workbook-name-scope").selected_text(scope_label(draft.scope, &sheet_names)).width(300.0).show_ui(ui, |ui| {
                            ui.selectable_value(&mut draft.scope, None, crate::i18n::tr(labels::WORKBOOK_SCOPE).as_ref());
                            for (index, name) in sheet_names.iter().enumerate() {
                                ui.selectable_value(&mut draft.scope, Some(index as u32), name.as_str());
                            }
                        });
                        ui.end_row();
                        ui.label(crate::i18n::tr(labels::COMMENT_LABEL).as_ref());
                        ui.add(egui::TextEdit::singleline(&mut draft.comment).desired_width(300.0));
                        ui.end_row();
                        ui.label(crate::i18n::tr(labels::REFERS_TO_LABEL).as_ref());
                        ui.add(egui::TextEdit::singleline(&mut draft.refers_to).desired_width(300.0));
                        ui.end_row();
                    });
                    ui.horizontal(|ui| {
                        let ready = !draft.name.trim().is_empty() && !draft.refers_to.trim().is_empty();
                        if ui.add_enabled(ready, egui::Button::new(crate::i18n::tr(labels::OK_LABEL).as_ref())).clicked() {
                            submit = true;
                        }
                        if ui.button(crate::i18n::tr(labels::CANCEL_LABEL).as_ref()).clicked() {
                            cancel = true;
                        }
                    });
                });
                if submit {
                    let refers_to = draft.refers_to.trim().trim_start_matches('=').trim().to_owned();
                    let comment = match draft.comment.trim() {
                        "" => Value::Null,
                        text => Value::String(text.to_owned()),
                    };
                    let name = draft.name.trim().to_owned();
                    match &original {
                        None => actions.push(("workbook.name_add", json!({ "name": name, "scope": draft.scope, "refers_to": refers_to, "comment": comment }))),
                        Some((old, old_scope)) => actions.push((
                            "workbook.name_edit",
                            json!({ "name": old, "scope": old_scope, "new_name": name, "new_scope": draft.scope, "refers_to": refers_to, "hidden": draft.hidden, "comment": comment }),
                        )),
                    }
                    keep = from_manager.then_some(NameDialog::Manager { selected: None });
                } else if cancel || !open {
                    keep = from_manager.then_some(NameDialog::Manager { selected: None });
                } else {
                    keep = Some(NameDialog::Edit { original, draft, from_manager });
                }
            }
            NameDialog::FromSelection { range, mut flags } => {
                let mut open = true;
                let mut submit = false;
                let mut cancel = false;
                egui::Window::new(crate::i18n::tr(labels::FROM_SELECTION_TITLE).as_ref()).id(Id::new("workbook-name-from-selection")).open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
                    for (flag, label) in flags.iter_mut().zip(labels::FROM_SELECTION_FLAGS) {
                        ui.checkbox(flag, crate::i18n::tr(label).as_ref());
                    }
                    ui.horizontal(|ui| {
                        if ui.button(crate::i18n::tr(labels::OK_LABEL).as_ref()).clicked() {
                            submit = true;
                        }
                        if ui.button(crate::i18n::tr(labels::CANCEL_LABEL).as_ref()).clicked() {
                            cancel = true;
                        }
                    });
                });
                if submit {
                    actions.push(("workbook.name_create", json!({ "range": range, "top": flags[0], "left": flags[1], "bottom": flags[2], "right": flags[3] })));
                } else if open && !cancel {
                    keep = Some(NameDialog::FromSelection { range, flags });
                }
            }
        }
        if let Some(grid) = self.workbook_grids.get_mut(&active) {
            grid.name_dialog = keep;
        }
        for (command, args) in actions {
            self.invoke_ui(command, args);
        }
    }
}

impl DesktopApp {
    /// The defined names of the workbook for 수식에서 사용: sorted by name, each once. Hidden names are left out, as
    /// 이름 관리자 leaves them out (`listed_names`).
    pub(in crate::app) fn formula_name_list(&self) -> Vec<String> {
        let mut names: Vec<String> = file_names(self.artifact.as_ref()).into_iter().filter(|row| !row.hidden).map(|row| row.name).collect();
        names.sort_by_key(|name| name.to_lowercase());
        names.dedup();
        names
    }

    /// `workbook.name_use` puts the defined name `name` on the formula bar, at the cursor. A name the workbook does not
    /// define is refused.
    pub(in crate::app) fn workbook_name_use_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        if id != "workbook.name_use" {
            return Err(format!("알 수 없는 이름 명령입니다: {id}"));
        }
        let name = args["name"].as_str().ok_or("이름을 지정해 주세요")?.to_owned();
        if !self.formula_name_list().contains(&name) {
            return Err(format!("통합 문서에 없는 이름입니다: {name}"));
        }
        let active = self.active.as_ref().filter(|a| a.kind.is_workbook()).ok_or("통합 문서가 아닙니다")?;
        let grid = self.workbook_grids.get_mut(&active.id).ok_or("셀을 선택해 주세요")?;
        let caret = name.chars().count();
        super::functions::insert_at_cursor(grid, &name, caret);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_references_follow_excel_quoting() {
        assert_eq!(absolute_reference("Sheet1", (1, 1), (1, 1)), "Sheet1!$A$1");
        assert_eq!(absolute_reference("Sheet1", (1, 1), (2, 2)), "Sheet1!$A$1:$B$2");
        assert_eq!(absolute_reference("My Sales", (3, 2), (3, 2)), "'My Sales'!$B$3");
        assert_eq!(absolute_reference("It's", (1, 1), (1, 1)), "'It''s'!$A$1");
    }

    #[test]
    fn names_are_read_from_the_file_list() {
        let list = serde_json::json!([
            {"name": "Sales", "scope": null, "refers_to": "Sheet1!$A$1", "hidden": false, "comment": null},
            {"name": "Tax", "scope": 1, "refers_to": "Other!$B$2:$B$5", "hidden": true, "comment": "rate"},
        ]);
        let rows = parse_rows(Some(&list));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].scope, None);
        assert_eq!(rows[1].scope, Some(1));
        assert!(rows[1].hidden);
        assert_eq!(rows[1].comment, "rate");
        assert!(parse_rows(None).is_empty());
    }

    #[test]
    fn the_name_manager_lists_the_names_of_an_opened_file() {
        use crate::app::test_support::{repository_root, Host, Window};
        use designllm_contracts::new_id;
        let mut host = Host::start();
        let path = repository_root().join("crates/formats/xlsx/testdata/05_defined_names.xlsx");
        let opened = host.call("artifact.open", json!({ "actor": "test", "request_id": new_id(), "path": path })).unwrap();
        let window = Window::open(&mut host, opened["id"].as_str().unwrap());
        let names: Vec<String> = file_names(window.app.artifact.as_ref()).into_iter().map(|row| row.name).collect();
        assert_eq!(names.len(), 9, "the fixture defines nine names");
        assert!(names.contains(&"세율".to_owned()));
    }

    /// The Excel truth of `defined_names_truth.json` (measured in Excel 16 ko-KR, see the file's `about`).
    fn truth() -> Value {
        serde_json::from_str(include_str!("defined_names_truth.json")).expect("the truth file is valid JSON")
    }

    /// The probe's sheets from the truth file's cell texts, in the order Sheet1, Sheet2.
    fn probe_sheets(probe: &Value) -> Vec<Worksheet> {
        ["Sheet1", "Sheet2"]
            .iter()
            .map(|name| {
                let cells: serde_json::Map<String, Value> = probe["cells"][*name]
                    .as_object()
                    .expect("the probe has the sheet")
                    .iter()
                    .map(|(address, text)| (address.clone(), json!({ "input": text, "display": text, "bold": false, "italic": false })))
                    .collect();
                serde_json::from_value(json!({ "name": name, "visible": true, "rows": 100, "columns": 26, "cells": cells })).expect("a sheet")
            })
            .collect()
    }

    /// The sheet index of a truth scope (`null` for the workbook): Sheet1 is 0, Sheet2 is 1.
    fn scope_index(scope: &Value) -> Option<u32> {
        match scope.as_str() {
            None => None,
            Some("Sheet1") => Some(0),
            Some("Sheet2") => Some(1),
            Some(other) => panic!("the probe has no sheet {other}"),
        }
    }

    /// One truth row (`refers_to`, `value`, `gap`): the text gives the 값, except that a `gap` row needs the engine's value.
    fn assert_value(row: &Value, sheets: &[Worksheet]) {
        let refers_to = row["refers_to"].as_str().expect("refers to").trim_start_matches('=');
        let excel = row["value"].as_str().expect("the Excel value");
        if row["gap"] == json!(true) {
            assert_eq!(name_value(refers_to, sheets, None), "", "{refers_to} needs the engine (Excel shows {excel})");
            assert_eq!(name_value(refers_to, sheets, Some(excel)), excel, "the engine's value of {refers_to}");
        } else {
            assert_eq!(name_value(refers_to, sheets, None), excel, "the 값 of {refers_to}");
        }
    }

    #[test]
    fn name_values_follow_excel_for_each_kind_of_name() {
        let truth = truth();
        let sheets = probe_sheets(&truth["probe"]);
        for row in truth["probe"]["listed"].as_array().expect("the probe lists names") {
            assert_value(row, &sheets);
        }
    }

    #[test]
    fn empty_cells_text_ranges_and_same_names_follow_excel() {
        let truth = truth();
        let sheets = probe_sheets(&truth["probe"]);
        let m1 = &truth["m1"];
        for row in m1["listed"].as_array().expect("m1 lists names") {
            assert_value(row, &sheets);
        }
        // Excel's list does not depend on the file's order: the reversed file gives the same list.
        let mut file: Vec<NameRow> = m1["file_order"]
            .as_array()
            .expect("the m1 file order")
            .iter()
            .map(|row| NameRow {
                name: row["name"].as_str().expect("name").to_owned(),
                scope: scope_index(&row["scope"]),
                refers_to: row["refers_to"].as_str().expect("refers to").to_owned(),
                hidden: false,
                comment: String::new(),
                value: None,
            })
            .collect();
        file.reverse();
        let ours: Vec<(String, Option<u32>)> = listed_names(&file).into_iter().map(|row| (row.name, row.scope)).collect();
        let excel: Vec<(String, Option<u32>)> =
            m1["listed"].as_array().expect("m1 lists names").iter().map(|row| (row["name"].as_str().expect("name").to_owned(), scope_index(&row["scope"]))).collect();
        assert_eq!(ours, excel, "the order of the m1 list");
    }

    /// Excel's values for the one-line formulas of books m2 and m4: a function, a parenthesis or a percent sign shows `{...}`,
    /// an operator formula shows the engine's value, and a reference shows its cell.
    #[test]
    fn formula_values_follow_excel_for_functions_operators_and_references() {
        let truth = truth();
        let sheets = probe_sheets(&truth["probe"]);
        for section in ["m2", "m4"] {
            for row in truth[section]["listed"].as_array().expect("the section lists names") {
                assert_value(row, &sheets);
            }
        }
    }

    /// Excel's values for the number constants of book m6: 15 significant digits, cut, in plain digits.
    #[test]
    fn number_constants_show_fifteen_digits_cut_as_excel_shows_them() {
        let truth = truth();
        for row in truth["constants"]["listed"].as_array().expect("the constants") {
            let value = row["value"].as_str().expect("the value");
            let typed = row["typed"].as_str().expect("the typed text");
            let stored = row["refers_to"].as_str().expect("the stored text").trim_start_matches('=');
            assert_eq!(name_value(typed, &[], None), value, "the typed {}", row["name"]);
            assert_eq!(name_value(stored, &[], None), value, "the stored {}", row["name"]);
        }
    }

    /// The ranges Excel listed element by element (`arrays` in the truth file): up to 100000 cells, and text ranges too.
    #[test]
    fn ranges_are_listed_element_by_element_up_to_100000_cells() {
        let cell = |text: String| json!({ "input": text, "display": text, "bold": false, "italic": false });
        let mut cells = serde_json::Map::new();
        for row in 1..=100_000u32 {
            cells.insert(format!("A{row}"), cell(row.to_string()));
        }
        for row in 1..=500u32 {
            cells.insert(format!("E{row}"), cell(format!("{row:03}{}", "x".repeat(97))));
        }
        let sheet: Worksheet = serde_json::from_value(json!({ "name": "Sheet3", "visible": true, "rows": 100_000, "columns": 26, "cells": cells })).expect("a sheet");
        let sheets = std::slice::from_ref(&sheet);
        for size in [6_000usize, 10_000, 100_000] {
            let value = name_value(&format!("Sheet3!$A$1:$A${size}"), sheets, None);
            assert!(value.starts_with("{\"1\";\"2\";\"3\";\"4\";\"5\";\"6\";\"7\";\"8\";\"9\";"), "{size} cells: {}", &value[..40]);
            assert_eq!(value.matches(';').count(), size - 1, "one element per cell, {size} cells");
        }
        let texts = name_value("Sheet3!$E$1:$E$500", sheets, None);
        assert!(texts.starts_with("{\"001xxx"), "the 100-character texts are listed: {}", &texts[..20]);
        assert_eq!(texts.matches(';').count(), 499, "one element per row");
    }

    /// The engine's value fills in only what the text cannot give: a function formula stays `{...}`, a reference stays its cell.
    #[test]
    fn engine_values_fill_only_what_the_text_cannot_give() {
        let truth = truth();
        let sheets = probe_sheets(&truth["probe"]);
        assert_eq!(name_value("TaxRate*100", &sheets, Some("10")), "10");
        assert_eq!(name_value("1/0", &sheets, Some("#DIV/0!")), "#DIV/0!");
        assert_eq!(name_value("SUM(Sheet1!$B$3:$B$5)", &sheets, Some("60")), "{...}", "a function formula is {{...}} whatever the engine computed");
        assert_eq!(name_value("Sheet1!$B$2", &sheets, Some("zzz")), "0.1", "a reference shows its cell");
        assert_eq!(name_value("\"hi\"", &sheets, Some("zzz")), "hi", "a text constant shows its text");
        // The engine's value reaches the dialog through the file's name list (`value`, read by `parse_rows`).
        let filled = parse_rows(Some(&json!([{ "name": "NetPrice", "scope": null, "refers_to": "TaxRate*100", "value": "10" }])));
        assert_eq!(name_value(&filled[0].refers_to, &sheets, filled[0].value.as_deref()), "10", "NetPrice shows the engine's 10");
        let unfilled = parse_rows(Some(&json!([{ "name": "NetPrice", "scope": null, "refers_to": "TaxRate*100" }])));
        assert_eq!(name_value(&unfilled[0].refers_to, &sheets, unfilled[0].value.as_deref()), "", "a formula name without a value is blank");
    }

    #[test]
    fn quoted_texts_and_sheet_names_are_not_parentheses() {
        assert!(is_array_formula("SUM(A1)"));
        assert!(is_array_formula("(1+2)"));
        assert!(is_array_formula("50%"));
        assert!(!is_array_formula("TaxRate*100"));
        assert!(!is_array_formula("\"a(b\"&\"c\""));
        assert!(!is_array_formula("'Sales (2025)'!$A$1"));
        assert_eq!(text_constant("\"a\"\"b\""), Some("a\"b".to_owned()));
        assert_eq!(text_constant("\"a\"&\"b\""), None);
        assert_eq!(constant_number("-0.5").as_deref(), Some("-0.5"));
    }

    #[test]
    fn the_name_list_follows_excel_order_and_hides_hidden_names() {
        let truth = truth();
        let probe = &truth["probe"];
        let file_rows: Vec<NameRow> = probe["file_order"]
            .as_array()
            .expect("the file order")
            .iter()
            .map(|row| NameRow {
                name: row["name"].as_str().expect("name").to_owned(),
                scope: scope_index(&row["scope"]),
                refers_to: row["refers_to"].as_str().expect("refers to").to_owned(),
                hidden: row["hidden"] == json!(true),
                comment: String::new(),
                value: None,
            })
            .collect();
        let ours: Vec<(String, Option<u32>)> = listed_names(&file_rows).into_iter().map(|row| (row.name, row.scope)).collect();
        let excel: Vec<(String, Option<u32>)> = probe["listed"]
            .as_array()
            .expect("the probe lists names")
            .iter()
            .map(|row| (row["name"].as_str().expect("name").to_owned(), scope_index(&row["scope"])))
            .collect();
        assert_eq!(ours, excel, "the order of the name list");
        assert!(!ours.iter().any(|(name, _)| name == "Secret_Hidden"), "a hidden name is not listed");
    }

    #[test]
    fn the_name_manager_matches_excel_on_the_fixture() {
        use crate::app::test_support::{repository_root, Host, Window};
        use designllm_contracts::new_id;
        let truth = truth();
        let fixture = &truth["fixture"];
        let mut host = Host::start();
        let path = repository_root().join("crates/formats/xlsx/testdata/05_defined_names.xlsx");
        let opened = host.call("artifact.open", json!({ "actor": "test", "request_id": new_id(), "path": path })).unwrap();
        let window = Window::open(&mut host, opened["id"].as_str().unwrap());
        let artifact = window.app.artifact.as_ref().expect("the workbook is open");
        let ArtifactBody::Workbook(sheets) = &artifact.body else { panic!("the fixture is a workbook") };
        let file = file_names(Some(artifact));
        let hidden: Vec<&str> = file.iter().filter(|row| row.hidden).map(|row| row.name.as_str()).collect();
        assert_eq!(hidden, ["Secret_Hidden"], "the file's hidden names");
        let listed = listed_names(&file);
        let excel = fixture["listed"].as_array().expect("the fixture lists names");
        assert_eq!(listed.len(), excel.len(), "the number of listed names");
        for (row, truth) in listed.iter().zip(excel) {
            let scope = row.scope.map(|index| sheets[index as usize].name.clone());
            assert_eq!(row.name, truth["name"].as_str().unwrap(), "the name");
            assert_eq!(scope.as_deref(), truth["scope"].as_str(), "the 범위 of {}", row.name);
            assert_eq!(format!("={}", row.refers_to), truth["refers_to"].as_str().unwrap(), "the 참조 대상 of {}", row.name);
            assert_eq!(row.comment, truth["comment"].as_str().unwrap(), "the 설명 of {}", row.name);
            let excel_value = truth["value"].as_str().unwrap();
            if truth["gap"] == json!(true) {
                assert!(row.value.is_some(), "{} gets its value from the engine (Excel shows {excel_value})", row.name);
            }
            assert_eq!(name_value(&row.refers_to, sheets, row.value.as_deref()), excel_value, "the 값 of {}", row.name);
        }
        assert!(fixture["not_listed"].as_array().unwrap().iter().all(|name| !listed.iter().any(|row| row.name == name.as_str().unwrap())));
    }

    #[test]
    fn the_use_in_formula_list_leaves_out_hidden_names() {
        use crate::app::test_support::{repository_root, Host, Window};
        use designllm_contracts::new_id;
        let mut host = Host::start();
        let path = repository_root().join("crates/formats/xlsx/testdata/05_defined_names.xlsx");
        let opened = host.call("artifact.open", json!({ "actor": "test", "request_id": new_id(), "path": path })).unwrap();
        let window = Window::open(&mut host, opened["id"].as_str().unwrap());
        let list = window.app.formula_name_list();
        assert!(!list.iter().any(|name| name == "Secret_Hidden"), "a hidden name is not offered: {list:?}");
        assert!(list.iter().any(|name| name == "NetPrice"), "a visible name is offered: {list:?}");
        assert_eq!(list.len(), 7, "seven names, TaxRate once: {list:?}");
    }
}
