//! Sheet geometry for printing: Excel's column and row sizes in points, the print range, paper sizes and A1 references.

use crate::draw;
use designllm_contracts::{RenderProvider, Style, WorkbookCell, WorkbookDrawing, WorkbookPageSetup, Worksheet};
use std::collections::HashMap;

/// Columns past the print range that unwrapped text may run into (see `spill_reach`).
const SPILL_COLUMNS: u32 = 64;

pub use designllm_contracts::workbook_metrics::{self as metrics, DEVICE_PT};
/// Largest column index of a worksheet (`XFD`).
pub const MAX_COLUMN: u32 = 16_384;
/// Largest row index of a worksheet.
pub const MAX_ROW: u32 = 1_048_576;

/// An inclusive, 1-based rectangle of cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub r0: u32,
    pub r1: u32,
    pub c0: u32,
    pub c1: u32,
}

impl Span {
    pub fn union(self, other: Span) -> Span {
        Span {
            r0: self.r0.min(other.r0),
            r1: self.r1.max(other.r1),
            c0: self.c0.min(other.c0),
            c1: self.c1.max(other.c1),
        }
    }
}

/// Column letters to a 1-based index: `A` is 1 and `XFD` is 16384.
pub fn column_index(letters: &str) -> Option<u32> {
    if letters.is_empty() {
        return None;
    }
    let mut n: u32 = 0;
    for ch in letters.chars() {
        if !ch.is_ascii_alphabetic() {
            return None;
        }
        let digit = u32::from(ch.to_ascii_uppercase()) - u32::from('A') + 1;
        n = n.checked_mul(26)?.checked_add(digit)?;
    }
    (n <= MAX_COLUMN).then_some(n)
}

/// `B3` to (row 3, column 2). Dollar signs are ignored.
pub fn parse_cell(address: &str) -> Option<(u32, u32)> {
    let clean: String = address.chars().filter(|c| *c != '$').collect();
    let split = clean.find(|c: char| c.is_ascii_digit())?;
    let (letters, digits) = clean.split_at(split);
    let row: u32 = digits.parse().ok()?;
    let col = column_index(letters)?;
    ((1..=MAX_ROW).contains(&row)).then_some((row, col))
}

/// An A1 range such as `A1:C4` (a single cell is a 1x1 span; a sheet prefix is dropped). Only the first area of a list is used.
pub fn parse_range(text: &str) -> Option<Span> {
    let part = text.rsplit('!').next()?.split(',').next()?.trim();
    let (a, b) = part.split_once(':').unwrap_or((part, part));
    let (r0, c0) = parse_cell(a)?;
    let (r1, c1) = parse_cell(b)?;
    Some(Span { r0: r0.min(r1), r1: r0.max(r1), c0: c0.min(c1), c1: c0.max(c1) })
}

/// Rows of a print-title reference such as `1:2` or `$1:$2`, in order.
pub fn title_rows(text: &str) -> Vec<u32> {
    let clean: String = text.chars().filter(|c| *c != '$').collect();
    let Some((a, b)) = clean.split_once(':') else { return Vec::new() };
    match (a.trim().parse::<u32>(), b.trim().parse::<u32>()) {
        (Ok(x), Ok(y)) => {
            let (x, y) = (x.min(MAX_ROW), y.min(MAX_ROW));
            (x.min(y).max(1)..=x.max(y)).collect()
        }
        _ => Vec::new(),
    }
}

/// The last column that unwrapped text of the print rows runs into. Text in a left-aligned or general cell continues into the
/// empty cells on its right until its measured width is used up; the columns it runs over print too (Excel 16, H05: the
/// print range runs on to the column where the longest overflow ends). A blocked spill (a filled cell) stops the text and
/// adds nothing. Only text is measured: numbers and wrapped text never overflow.
fn spill_reach(
    cells: &HashMap<(u32, u32), &WorkbookCell>,
    print: Span,
    col_pt: &[f64],
    normal_family: &str,
    normal_pt: f64,
    renderer: &dyn RenderProvider,
) -> u32 {
    let filled = |r: u32, c: u32| cells.get(&(r, c)).is_some_and(|cell| !cell.display.is_empty());
    let last = col_pt.len() as u32 - 1;
    let mut reach = print.c1;
    for (&(r, c), cell) in cells {
        if !(print.r0..=print.r1).contains(&r) || c > print.c1 || cell.display.is_empty() || cell.numeric_value.is_some() || cell.wrap {
            continue;
        }
        if !matches!(cell.align.as_str(), "" | "general" | "left") {
            continue;
        }
        let style = Style {
            font_family: if cell.font_family.is_empty() { normal_family.to_string() } else { cell.font_family.clone() },
            font_size: draw::emu(if cell.font_size > 0.0 { cell.font_size } else { normal_pt }),
            bold: cell.bold,
            italic: cell.italic,
            ..Style::default()
        };
        let Ok(shaped) = draw::shape(renderer, &cell.display, &style) else { continue };
        let width = shaped.size.width as f64 / draw::EMU_PT;
        let mut room = col_pt[c as usize];
        let mut col = c;
        while room < width && col < last {
            col += 1;
            if filled(r, col) {
                break;
            }
            room += col_pt[col as usize];
            if room >= width {
                reach = reach.max(col);
            }
        }
    }
    reach
}

/// Columns of a print-title reference such as `A:B`, in order.
pub fn title_columns(text: &str) -> Vec<u32> {
    let clean: String = text.chars().filter(|c| *c != '$').collect();
    let Some((a, b)) = clean.split_once(':') else { return Vec::new() };
    match (column_index(a.trim()), column_index(b.trim())) {
        (Some(x), Some(y)) => (x.min(y)..=x.max(y)).collect(),
        _ => Vec::new(),
    }
}

/// Portrait paper width and height in points for an OOXML `paperSize` code. Unknown codes use A4.
pub fn paper_points(code: u32) -> (f64, f64) {
    match code {
        1 => (612.0, 792.0),
        3 => (792.0, 1224.0),
        5 => (612.0, 1008.0),
        8 => (841.89, 1190.55),
        11 => (419.53, 595.28),
        12 => (728.5, 1031.81),
        13 => (515.9, 728.5),
        _ => (595.28, 841.89),
    }
}

/// The cells, sizes and print range of one worksheet.
pub struct Grid<'a> {
    pub cells: HashMap<(u32, u32), &'a WorkbookCell>,
    /// Merged areas with more than one cell.
    pub merges: Vec<Span>,
    /// Index into `merges` for every cell inside a merged area, anchor included.
    merge_of: HashMap<(u32, u32), usize>,
    /// Column widths in points, indexed by 1-based column (0 when hidden). Covers the print range.
    pub col_pt: Vec<f64>,
    /// Row heights in points, indexed by 1-based row (0 when hidden). Covers the print range.
    pub row_pt: Vec<f64>,
    pub print: Span,
    pub normal_family: String,
    pub normal_pt: f64,
    /// Default row height in points (unscaled). Excel steps wrapped lines of the normal font by this height.
    pub default_row_pt: f64,
    /// Built-in table styles of the sheet's Excel tables (X5-E).
    pub tables: crate::table_look::TableLooks,
    /// Conditional-format overrides of the cells, from the evaluator (X5-E).
    pub cf: std::collections::BTreeMap<(u32, u32), crate::conditional::CfOverride>,
    /// Width of the row-heading column and height of the column-heading row in points, when headings print.
    pub heading_pt: Option<(f64, f64)>,
    /// Drawings of the sheet (X5-E), in file order.
    pub drawings: &'a [WorkbookDrawing],
    /// Width of a column that is not in `col_pt` (beyond the print range), in points.
    pub default_col_pt: f64,
}

/// Column letters of a 1-based column index: 1 is `A`, 27 is `AA`.
pub fn column_letters(column: u32) -> String {
    let mut n = column.max(1);
    let mut out = Vec::new();
    while n > 0 {
        let rem = (n - 1) % 26;
        out.push(char::from(b'A' + rem as u8));
        n = (n - 1) / 26;
    }
    out.iter().rev().collect()
}

/// The cell values of a sheet as the conditional-format evaluator reads them.
struct SheetValues<'a, 'b>(&'a HashMap<(u32, u32), &'b WorkbookCell>);

impl crate::conditional::CfGrid for SheetValues<'_, '_> {
    fn value(&self, row: u32, col: u32) -> crate::conditional::CfValue {
        use crate::conditional::CfValue;
        let Some(cell) = self.0.get(&(row, col)) else { return CfValue::Blank };
        match cell.value_kind.as_deref() {
            Some("number") => cell.numeric_value.map_or(CfValue::Blank, CfValue::Number),
            Some("error") => CfValue::Error(cell.display.clone()),
            _ if cell.display.is_empty() => CfValue::Blank,
            _ => CfValue::Text(cell.display.clone()),
        }
    }
}

impl<'a> Grid<'a> {
    /// `None` when the sheet has no cell to print. The print range also takes the columns that unwrapped text overflows into,
    /// measured with `renderer`.
    pub fn new_measured(sheet: &'a Worksheet, setup: &WorkbookPageSetup, renderer: &dyn RenderProvider) -> Option<Grid<'a>> {
        Self::build(sheet, setup, Some(renderer))
    }

    fn build(sheet: &'a Worksheet, setup: &WorkbookPageSetup, renderer: Option<&dyn RenderProvider>) -> Option<Grid<'a>> {
        let mut cells = HashMap::new();
        for (key, cell) in &sheet.cells {
            if let Some(rc) = parse_cell(key) {
                cells.insert(rc, cell);
            }
        }
        let merges: Vec<Span> = sheet
            .merges
            .iter()
            .filter_map(|m| parse_range(m))
            .filter(|s| s.r0 < s.r1 || s.c0 < s.c1)
            .collect();
        let mut merge_of = HashMap::new();
        for (i, m) in merges.iter().enumerate() {
            for r in m.r0..=m.r1 {
                for c in m.c0..=m.c1 {
                    merge_of.insert((r, c), i);
                }
            }
        }
        // Excel prints from A1 through the last used cell, so empty leading rows and columns print as well (cal_clip,
        // Excel 16: row 1 empty but 16.68 pt tall before the first text).
        // Drawings count too: the cells their two corners sit in are printed, as Excel prints shapes past the cells.
        let drawn = sheet.drawings.iter().flat_map(|d| {
            let from = Span { r0: d.from.row + 1, r1: d.from.row + 1, c0: d.from.col + 1, c1: d.from.col + 1 };
            let to = d.to.map(|t| Span { r0: t.row + 1, r1: t.row + 1, c0: t.col + 1, c1: t.col + 1 });
            std::iter::once(from).chain(to)
        });
        let used = cells
            .keys()
            .map(|&(r, c)| Span { r0: r, r1: r, c0: c, c1: c })
            .chain(merges.iter().copied())
            .chain(drawn)
            .reduce(Span::union)
            .map(|s| Span { r0: 1, c0: 1, ..s });
        let mut print = setup.print_area.as_deref().and_then(parse_range).or(used)?;
        // A defined print area is fixed; otherwise overflowing text can extend the range (see `spill_reach`).
        let spill = renderer.filter(|_| setup.print_area.is_none());

        let normal_pt = sheet.normal_font_size.unwrap_or(11.0);
        let normal_family = sheet.normal_font_family.clone().unwrap_or_else(|| "Calibri".into());
        let font = metrics::print_metrics(&normal_family, normal_pt, sheet.default_row_height);
        // Columns and rows are whole device pixels of the 600 dpi print grid (see `designllm_contracts::workbook_metrics`).
        let default_col = match sheet.default_column_width {
            Some(model) => metrics::column_device_px(model, &font) * DEVICE_PT,
            None => metrics::column_device_px(font.default_width, &font) * DEVICE_PT,
        };
        // Columns up to SPILL_COLUMNS past the print range are sized as well, for the overflow.
        let last_col = if spill.is_some() { (print.c1 + SPILL_COLUMNS).min(MAX_COLUMN) } else { print.c1 };
        let mut col_pt = vec![default_col; (last_col + 1) as usize];
        col_pt[0] = 0.0;
        for w in &sheet.column_widths {
            let hi = w.max.min(last_col);
            for c in w.min.max(1)..=hi {
                col_pt[c as usize] = if w.hidden { 0.0 } else { metrics::column_device_px(w.width, &font) * DEVICE_PT };
            }
        }

        let default_row = font.default_row_px * DEVICE_PT;
        let mut row_pt = vec![default_row; (print.r1 + 1) as usize];
        row_pt[0] = 0.0;
        for (key, height) in &sheet.row_heights {
            if let Ok(r) = key.parse::<u32>() {
                if (1..=print.r1).contains(&r) {
                    row_pt[r as usize] = metrics::row_device_px(*height, &font) * DEVICE_PT;
                }
            }
        }
        for &r in &sheet.hidden_rows {
            if (1..=print.r1).contains(&r) {
                row_pt[r as usize] = 0.0;
            }
        }

        if let Some(renderer) = spill {
            print.c1 = spill_reach(&cells, print, &col_pt, &normal_family, normal_pt, renderer);
        }
        let cf = crate::conditional::evaluate(&sheet.conditional_formats, &SheetValues(&cells), print.r1, print.c1);
        let heading_pt = setup.print_headings.then(|| {
            (metrics::row_heading_device_px(print.r1, &font) * DEVICE_PT, default_row)
        });
        Some(Grid {
            cells,
            cf,
            heading_pt,
            drawings: &sheet.drawings,
            default_col_pt: default_col,
            merges,
            merge_of,
            col_pt,
            row_pt,
            print,
            normal_family,
            normal_pt,
            default_row_pt: default_row,
            tables: crate::table_look::TableLooks::new(&sheet.tables),
        })
    }

    pub fn cell(&self, row: u32, col: u32) -> Option<&'a WorkbookCell> {
        self.cells.get(&(row, col)).copied()
    }

    /// The merged area that contains the cell (the anchor and the covered cells alike).
    pub fn merge_at(&self, row: u32, col: u32) -> Option<Span> {
        self.merge_of.get(&(row, col)).map(|&i| self.merges[i])
    }

    /// True for a cell inside a merged area that is not the area's top-left anchor.
    pub fn is_covered(&self, row: u32, col: u32) -> bool {
        self.merge_at(row, col).is_some_and(|m| (m.r0, m.c0) != (row, col))
    }

    /// True when the cell shows nothing and is not part of a merge, so text may spill into it.
    pub fn is_blank(&self, row: u32, col: u32) -> bool {
        self.merge_at(row, col).is_none() && self.cell(row, col).is_none_or(|c| c.display.is_empty())
    }
}
