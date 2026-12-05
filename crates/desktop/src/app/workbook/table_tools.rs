//! 표로 서식 지정 (홈 > 스타일) and the table options. The gallery makes a table over the selection (or over the current
//! region of one cell), or changes the style of the table under the cursor. The options change the table's banded rows and
//! columns, its first and last column, and its totals row (SUBTOTAL formulas for each column).

use super::x5g::*;
use super::*;
use designllm_contracts::{OfficeEdit, Operation, TableTotal, WorkbookTable};

/// The 60 built-in table styles in gallery order: Light 1 to 21, Medium 1 to 28, Dark 1 to 11.
pub(in crate::app) fn table_style_names() -> Vec<String> {
    [("TableStyleLight", 21), ("TableStyleMedium", 28), ("TableStyleDark", 11)]
        .into_iter()
        .flat_map(|(prefix, count)| (1..=count).map(move |n| format!("{prefix}{n}")))
        .collect()
}

/// The name of a built-in table style as Korean Excel shows it: `TableStyleMedium2` is `표 스타일 보통 2`. Other names stay as they are.
pub(in crate::app) fn table_style_label(name: &str) -> String {
    let Some(rest) = name.strip_prefix("TableStyle") else { return name.to_owned() };
    let (kind, number) = if let Some(number) = rest.strip_prefix("Light") {
        ("밝게", number)
    } else if let Some(number) = rest.strip_prefix("Medium") {
        ("보통", number)
    } else if let Some(number) = rest.strip_prefix("Dark") {
        ("어둡게", number)
    } else {
        return name.to_owned();
    };
    format!("표 스타일 {kind} {number}")
}

/// The table whose range contains the one-based (row, column) cell.
pub(in crate::app) fn table_at(data: &Worksheet, cell: (u32, u32)) -> Option<&WorkbookTable> {
    data.tables.iter().find(|table| parse_area(&table.range).is_some_and(|bounds| inside(bounds, cell)))
}

/// The table flags as the engine's `SetTableStyle` takes them.
fn style_edit(table: &WorkbookTable, style: String, first: Option<bool>, last: Option<bool>, rows: Option<bool>, columns: Option<bool>) -> OfficeEdit {
    OfficeEdit::SetTableStyle {
        name: table.name.clone(),
        style,
        show_first_column: first.unwrap_or(table.show_first_column),
        show_last_column: last.unwrap_or(table.show_last_column),
        show_row_stripes: rows.unwrap_or(table.show_row_stripes),
        show_column_stripes: columns.unwrap_or(table.show_column_stripes),
    }
}

/// The 표 디자인 edits that change the table's structure, its header row or its filter buttons. `None` for the other table commands.
fn structure_edit(id: &str, args: &Value, table: &WorkbookTable) -> Result<Option<OfficeEdit>, String> {
    let name = table.name.clone();
    let flag = || args.get("on").and_then(Value::as_bool).ok_or_else(|| "on이 필요합니다".to_owned());
    let text = |key: &str| args.get(key).and_then(Value::as_str).map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned);
    Ok(Some(match id {
        "workbook.table_header" => OfficeEdit::SetTableHeaderRow { name, visible: flag()? },
        "workbook.table_filter" => OfficeEdit::SetTableFilterButton { name, visible: flag()? },
        "workbook.table_resize" => OfficeEdit::ResizeTable { name, range: text("range").ok_or("range가 필요합니다")? },
        "workbook.table_to_range" => OfficeEdit::ConvertTableToRange { name },
        "workbook.table_rename" => OfficeEdit::RenameTable { name, new_name: text("name").ok_or("name이 필요합니다")? },
        _ => return Ok(None),
    }))
}

/// The intents a table edit's change sends, sorted: the intents the contract needs for the edit (`Operation::intents`), and
/// Design too when the table style comes with it.
fn edit_intents(object_id: &str, edit: &OfficeEdit, design: bool) -> Vec<Intent> {
    let mut intents = Operation::EditOfficeObject { object_id: object_id.to_owned(), edit: edit.clone() }.intents();
    if design {
        intents.insert(Intent::Design);
    }
    intents.into_iter().collect()
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x5g_table_gallery_has_the_sixty_styles_in_order() {
        let names = table_style_names();
        assert_eq!(names.len(), 60);
        assert_eq!(names[0], "TableStyleLight1");
        assert_eq!(names[20], "TableStyleLight21");
        assert_eq!(names[21], "TableStyleMedium1");
        assert_eq!(names[59], "TableStyleDark11");
    }

    #[test]
    fn x5g_table_style_labels_match_excel_korean_names() {
        assert_eq!(table_style_label("TableStyleLight1"), "표 스타일 밝게 1");
        assert_eq!(table_style_label("TableStyleMedium28"), "표 스타일 보통 28");
        assert_eq!(table_style_label("TableStyleDark11"), "표 스타일 어둡게 11");
        assert_eq!(table_style_label("Custom"), "Custom");
    }

    #[test]
    fn x5g_table_structure_edits_take_their_flag_or_range() {
        let table = WorkbookTable { name: "T1".into(), range: "A1:C4".into(), ..WorkbookTable::default() };
        let on = serde_json::json!({"on": true});
        assert!(matches!(structure_edit("workbook.table_header", &on, &table), Ok(Some(OfficeEdit::SetTableHeaderRow { visible: true, .. }))));
        assert!(matches!(structure_edit("workbook.table_filter", &on, &table), Ok(Some(OfficeEdit::SetTableFilterButton { visible: true, .. }))));
        match structure_edit("workbook.table_resize", &serde_json::json!({"range": "A1:D9"}), &table) {
            Ok(Some(OfficeEdit::ResizeTable { name, range })) => assert_eq!((name.as_str(), range.as_str()), ("T1", "A1:D9")),
            _ => panic!("the resize edit keeps the table name and takes the range"),
        }
        assert!(matches!(structure_edit("workbook.table_to_range", &serde_json::json!({}), &table), Ok(Some(OfficeEdit::ConvertTableToRange { .. }))));
        assert!(structure_edit("workbook.table_header", &serde_json::json!({}), &table).is_err(), "the flag is required");
        assert!(matches!(structure_edit("workbook.table_totals", &on, &table), Ok(None)));
    }

    #[test]
    fn x5g_table_edits_send_the_intents_the_contract_needs() {
        let table = WorkbookTable { name: "T1".into(), range: "A1:C4".into(), ..WorkbookTable::default() };
        let sent = |id: &str, args: Value| {
            let edit = structure_edit(id, &args, &table).expect("the flag or range").expect("a structure edit");
            edit_intents("1", &edit, false)
        };
        // Sorted as the set orders them: Design, Content, Data.
        assert_eq!(sent("workbook.table_header", serde_json::json!({"on": false})), vec![Intent::Design, Intent::Content]);
        assert_eq!(sent("workbook.table_filter", serde_json::json!({"on": true})), vec![Intent::Design, Intent::Content]);
        assert_eq!(sent("workbook.table_filter", serde_json::json!({"on": false})), vec![Intent::Design]);
        assert_eq!(sent("workbook.table_to_range", serde_json::json!({})), vec![Intent::Content, Intent::Data]);
        assert_eq!(sent("workbook.table_rename", serde_json::json!({"name": "판매"})), vec![Intent::Content, Intent::Data]);
    }

    #[test]
    fn x5g_style_edit_changes_only_the_given_flags() {
        let table = WorkbookTable { name: "T1".into(), range: "A1:B3".into(), style: "TableStyleLight1".into(), show_first_column: true, show_row_stripes: true, ..WorkbookTable::default() };
        match style_edit(&table, "TableStyleDark1".into(), None, Some(true), None, Some(false)) {
            OfficeEdit::SetTableStyle { name, style, show_first_column, show_last_column, show_row_stripes, show_column_stripes } => {
                assert_eq!(name, "T1");
                assert_eq!(style, "TableStyleDark1");
                assert!(show_first_column && show_last_column && show_row_stripes && !show_column_stripes);
            }
            other => panic!("expected SetTableStyle, got {other:?}"),
        }
    }
}
