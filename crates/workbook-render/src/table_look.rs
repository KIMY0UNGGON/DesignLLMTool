//! The look a built-in table style gives each cell of an Excel table (X5-E). A cell's own fill, font colour and borders
//! win over the style; the style fills only what the cell leaves empty (see `draw.rs`).

use crate::geometry::{parse_range, Span};
use crate::table_style::{builtin, TableStyleSpec};
use designllm_contracts::WorkbookTable;

/// What a table style gives one cell: a fill, a font colour, bold text, and top or bottom border colours.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Look {
    pub fill: Option<&'static str>,
    pub font_color: Option<&'static str>,
    pub bold: bool,
    pub top: Option<&'static str>,
    pub bottom: Option<&'static str>,
}

/// The tables of a sheet with a built-in style. Tables with an unknown style, or a range that does not parse, give no look.
#[derive(Clone, Debug, Default)]
pub(crate) struct TableLooks {
    entries: Vec<Entry>,
}

#[derive(Clone, Debug)]
struct Entry {
    span: Span,
    spec: &'static TableStyleSpec,
    header: bool,
    totals: bool,
    first_column: bool,
    last_column: bool,
    row_stripes: bool,
    column_stripes: bool,
}

impl TableLooks {
    pub(crate) fn new(tables: &[WorkbookTable]) -> Self {
        let entries = tables
            .iter()
            .filter_map(|t| {
                Some(Entry {
                    span: parse_range(&t.range)?,
                    spec: builtin(&t.style)?,
                    header: t.header_row,
                    totals: t.totals_row,
                    first_column: t.show_first_column,
                    last_column: t.show_last_column,
                    row_stripes: t.show_row_stripes,
                    column_stripes: t.show_column_stripes,
                })
            })
            .collect();
        Self { entries }
    }

    /// The look of the cell at one-based (`r`, `c`); the default look outside every table.
    pub(crate) fn at(&self, r: u32, c: u32) -> Look {
        let Some(e) = self.entries.iter().find(|e| (e.span.r0..=e.span.r1).contains(&r) && (e.span.c0..=e.span.c1).contains(&c)) else {
            return Look::default();
        };
        let s = e.spec;
        if e.header && r == e.span.r0 {
            return Look { fill: s.header_fill, font_color: s.header_font_color, bold: s.header_bold, bottom: s.header_bottom_border, top: None };
        }
        if e.totals && r == e.span.r1 {
            return Look { fill: s.total_fill, font_color: s.total_font_color, bold: s.total_bold, top: s.total_top_border, bottom: None };
        }
        // Body rows. The first body row is band 1. Banding by rows wins over banding by columns.
        let first_body = if e.header { e.span.r0 + 1 } else { e.span.r0 };
        let k = r - first_body;
        let mut fill = if e.row_stripes {
            if k % 2 == 0 { s.band1_fill } else { s.band2_fill }
        } else if e.column_stripes {
            if (c - e.span.c0) % 2 == 0 { s.band1_fill } else { s.band2_fill }
        } else {
            None
        };
        if e.first_column && c == e.span.c0 {
            fill = s.first_column_fill.or(fill);
        }
        if e.last_column && c == e.span.c1 {
            fill = s.last_column_fill.or(fill);
        }
        Look { fill, font_color: s.whole_font_color, bold: false, top: if k > 0 { s.body_horizontal_border } else { None }, bottom: None }
    }
}

#[cfg(test)]
mod tests {
    use super::TableLooks;
    use designllm_contracts::WorkbookTable;

    fn table(range: &str, style: &str) -> WorkbookTable {
        WorkbookTable {
            name: "T".into(),
            range: range.into(),
            header_row: true,
            totals_row: false,
            style: style.into(),
            show_first_column: false,
            show_last_column: false,
            show_row_stripes: true,
            show_column_stripes: false,
            columns: Vec::new(),
            totals: Vec::new(),
        }
    }

    #[test]
    fn header_and_first_body_row_take_the_medium2_colours() {
        let looks = TableLooks::new(&[table("A1:B3", "TableStyleMedium2")]);
        let header = looks.at(1, 1);
        assert_eq!(header.fill, Some("#4472C4"), "header fill");
        assert_eq!(header.font_color, Some("#FFFFFF"), "header font");
        assert!(header.bold, "header bold");
        // Row 2 is the first body row, band 1 (Medium2 band 1 is #D9E1F2). Row 3 is band 2, empty in Medium2.
        assert_eq!(looks.at(2, 1).fill, Some("#D9E1F2"));
        assert_eq!(looks.at(3, 1).fill, None);
    }

    #[test]
    fn unknown_style_bad_range_and_outside_cells_give_no_look() {
        assert_eq!(TableLooks::new(&[table("A1:B3", "MyCustomStyle")]).at(1, 1), Default::default());
        assert_eq!(TableLooks::new(&[table("not a range", "TableStyleMedium2")]).at(1, 1), Default::default());
        assert_eq!(TableLooks::new(&[table("A1:B3", "TableStyleMedium2")]).at(5, 5), Default::default());
    }
}
