//! 찾기 및 바꾸기 and 이동 (홈 > 편집 > 찾기 및 선택). 모두 찾기 and 다음 찾기 search the cells the grid holds (formula text
//! or displayed value, with 대/소문자 구분 and 전체 셀 내용 일치). 바꾸기 changes the active cell and 모두 바꾸기 changes the
//! selection (or the sheet when one cell is selected) through the engine's `ReplaceText` edit.


use super::x5g::*;
pub use designllm_contracts::{FindLookIn, FindOptions, FindSearch, OfficeEdit, WorkbookCell};

/// The dialog state. The dialog and the 이동 box are UI state; they are not saved in the file.
#[derive(Clone, Debug, Default)]
pub struct Dialog {
    pub open: bool,
    /// Shows the 바꿀 내용 field and the replace buttons.
    pub replace_mode: bool,
    pub find: String,
    pub replace: String,
    pub match_case: bool,
    pub entire_cell: bool,
    /// Search formula inputs, displayed values, or legacy notes.
    pub look_in: FindLookIn,
    /// Search column by column (true) or row by row (false, 검색: 행).
    pub by_columns: bool,
    /// The results of 모두 찾기: one-based (row, column) of each matching cell, in search order.
    pub results: Vec<(u32, u32)>,
    pub message: String,
    pub goto_open: bool,
    pub goto_text: String,
    /// A 이동 to a range that waited for an entry on the bar (`x5g_select`); see `settle_pending_move`.
    pub pending_move: Option<PendingMove>,
}

/// A 이동 to a range whose entry on the bar had to be applied first: the range is selected once the move has happened.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PendingMove {
    pub sheet: usize,
    pub bounds: ((u32, u32), (u32, u32)),
}

/// What the dialog asked for this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FindAction {
    FindAll,
    FindNext,
    ReplaceOne,
    ReplaceAll,
    Select(usize),
    Goto,
}

fn cell_text(cell: &WorkbookCell, look_in: FindLookIn) -> &str {
    if look_in == FindLookIn::Values {
        &cell.display
    } else {
        &cell.input
    }
}

pub fn hits(text: &str, dialog: &Dialog) -> bool {
    if dialog.find.is_empty() {
        return false;
    }
    let text: Vec<char> = text.chars().collect();
    let find: Vec<char> = dialog.find.chars().collect();
    let matches = |candidate: &[char]| candidate.iter().zip(&find).all(|(a, b)| if dialog.match_case { a == b } else { a.to_lowercase().eq(b.to_lowercase()) });
    if dialog.entire_cell {
        text.len() == find.len() && matches(&text)
    } else {
        text.windows(find.len()).any(matches)
    }
}

/// The matching cells in search order (by rows, or by columns), one-based. `within` limits the search to a range.
pub fn matching_cells(data: &Worksheet, dialog: &Dialog, within: Option<((u32, u32), (u32, u32))>) -> Vec<(u32, u32)> {
    let matching = |address: &String, text: &str| {
            let at = parse_area(address)?.0;
            if within.is_some_and(|bounds| !inside(bounds, at)) {
                return None;
            }
            hits(text, dialog).then_some(at)
        };
    let mut found: Vec<(u32, u32)> = if dialog.look_in == FindLookIn::Notes {
        data.notes.iter().filter(|(address, note)| !data.threads.contains_key(*address) && !note.author.get(..3).is_some_and(|prefix| prefix.eq_ignore_ascii_case("tc=")))
            .filter_map(|(address, note)| matching(address, &note.text)).collect()
    } else {
        data.cells.iter().filter_map(|(address, cell)| matching(address, cell_text(cell, dialog.look_in))).collect()
    };
    if dialog.by_columns {
        found.sort_by_key(|(row, column)| (*column, *row));
    } else {
        found.sort();
    }
    found
}

/// The search order key of a cell: (row, column) when searching by rows, (column, row) when by columns.
pub fn order_key(at: (u32, u32), by_columns: bool) -> (u32, u32) {
    if by_columns {
        (at.1, at.0)
    } else {
        at
    }
}

pub fn options(dialog: &Dialog) -> FindOptions {
    FindOptions {
        match_case: dialog.match_case,
        entire_cell: dialog.entire_cell,
        look_in: dialog.look_in,
        search: if dialog.by_columns { FindSearch::ByColumns } else { FindSearch::ByRows },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog(find: &str) -> Dialog {
        Dialog { find: find.to_owned(), ..Dialog::default() }
    }

    #[test]
    fn x5g_find_text_respects_case_and_whole_cell() {
        assert!(hits("xABy", &dialog("ab")));
        assert!(!hits("xABy", &Dialog { match_case: true, ..dialog("ab") }));
        let whole = Dialog { entire_cell: true, ..dialog("ab") };
        assert!(hits("AB", &whole));
        assert!(!hits("ABC", &whole));
        assert!(!hits("anything", &dialog("")));
        assert!(!hits("İ", &dialog("i\u{307}")), "search and replacement compare the same characters");
    }

    #[test]
    fn x5g_find_order_follows_the_search_direction() {
        assert_eq!(order_key((2, 5), false), (2, 5));
        assert_eq!(order_key((2, 5), true), (5, 2));
    }

    #[test]
    fn x5g_find_options_map_the_dialog_flags() {
        let found = options(&Dialog { look_in: FindLookIn::Values, by_columns: true, match_case: true, entire_cell: true, ..Dialog::default() });
        assert!(found.match_case && found.entire_cell);
        assert!(matches!(found.look_in, FindLookIn::Values));
        assert!(matches!(found.search, FindSearch::ByColumns));
        let default = options(&Dialog::default());
        assert!(matches!(default.look_in, FindLookIn::Formulas));
        assert!(matches!(default.search, FindSearch::ByRows));
    }
}
