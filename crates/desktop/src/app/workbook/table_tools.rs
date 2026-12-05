//! 표로 서식 지정 (홈 > 스타일) and the table options. The gallery makes a table over the selection (or over the current
//! region of one cell), or changes the style of the table under the cursor. The options change the table's banded rows and
//! columns, its first and last column, and its totals row (SUBTOTAL formulas for each column).
pub use designllm_workbook_ui::table_tools::*;


use super::x5g::*;
use super::*;
use designllm_contracts::{OfficeEdit, TableTotal};

impl DesktopApp {
    /// 표로 서식 지정 and the table options (요약 행, 요약 행 계산, 가로 띠 행, 세로 띠 열, 첫 열, 마지막 열).
    pub(in crate::app) fn table_command(&mut self, id: &str, args: &Value) -> Result<(), String> {
        let (object_id, table, region) = {
            let sheet = self.x5g_sheet()?;
            let table = table_at(sheet.data, sheet.active).cloned();
            let selection = sheet.selection;
            let region = if selection.0 == selection.1 { super::filter::current_region(sheet.data, sheet.active.0, sheet.active.1) } else { selection };
            (sheet.object_id.clone(), table, region)
        };
        if id == "workbook.table_style" {
            let style = args.get("style").and_then(Value::as_str).filter(|style| !style.is_empty()).ok_or("표 스타일 이름이 필요합니다")?.to_owned();
            let edit = match table {
                Some(table) => style_edit(&table, style, None, None, None, None),
                None => OfficeEdit::CreateTable { range: a1_range(region), name: None, header: true, style: Some(style) },
            };
            let intents = edit_intents(&object_id, &edit, true);
            return self.x5g_send(&object_id, vec![edit], &intents);
        }
        let table = table.ok_or("표 안의 셀을 선택해 주세요")?;
        if let Some(edit) = structure_edit(id, args, &table)? {
            let intents = edit_intents(&object_id, &edit, false);
            return self.x5g_send(&object_id, vec![edit], &intents);
        }
        let on = args.get("on").and_then(Value::as_bool);
        let edit = match id {
            "workbook.table_totals" => OfficeEdit::SetTableTotalsRow { name: table.name.clone(), visible: on.ok_or("on이 필요합니다")? },
            "workbook.table_total_function" => {
                let column = args.get("column").and_then(Value::as_u64).ok_or("column이 필요합니다")? as u32;
                let function: TableTotal = serde_json::from_value(args.get("function").cloned().unwrap_or(Value::Null)).map_err(|e| format!("function: {e}"))?;
                OfficeEdit::SetTableTotal { name: table.name.clone(), column, function }
            }
            _ => {
                let on = Some(on.ok_or("on이 필요합니다")?);
                let style = table.style.clone();
                match id {
                    "workbook.table_banded_rows" => style_edit(&table, style, None, None, on, None),
                    "workbook.table_banded_columns" => style_edit(&table, style, None, None, None, on),
                    "workbook.table_first_column" => style_edit(&table, style, on, None, None, None),
                    _ => style_edit(&table, style, None, on, None, None),
                }
            }
        };
        let intents = edit_intents(&object_id, &edit, false);
        self.x5g_send(&object_id, vec![edit], &intents)
    }
}
