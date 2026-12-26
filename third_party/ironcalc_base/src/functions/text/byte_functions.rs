use crate::{
    calc_result::CalcResult,
    expressions::{parser::Node, types::CellReferenceIndex},
    model::Model,
};

// The XML reader retains ST_Xstring escapes for control characters.
// Decode only those positions while counting and restore on output.
pub(super) fn control_units(mut text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    while let Some(i) = text.find("_x00") {
        out.push_str(&text[..i]);
        text = &text[i..];
        if let Some(unit) = text
            .get(4..6)
            .and_then(|s| u8::from_str_radix(s, 16).ok())
            .filter(|v| *v < 32 && text.as_bytes().get(6) == Some(&b'_'))
        {
            out.push(unit as char);
            text = &text[7..];
        } else {
            out.push('_');
            text = &text[1..];
        }
    }
    out.push_str(text);
    out
}

pub(super) fn xml_control(ch: char) -> bool {
    ch < ' ' && !matches!(ch, '\n' | '\r' | '\t')
}

// Excel 16 ko-KR measures LENB in UTF-8. Position functions use two
// slots for non-ASCII BMP characters. LEFTB/RIGHTB keep pairs together.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Units {
    Utf16,
    Dbcs,
    DbcsEdge,
}

impl Units {
    pub(super) fn width(self, ch: char) -> usize {
        match self {
            Self::Utf16 => ch.len_utf16(),
            Self::DbcsEdge if ch.len_utf16() == 2 => 1,
            _ => {
                if ch.is_ascii() {
                    1
                } else {
                    2
                }
            }
        }
    }

    pub(super) fn len(self, text: &str) -> usize {
        text.chars().map(|ch| self.width(ch)).sum()
    }

    pub(super) fn slice(self, text: &str, start: usize, end: usize) -> String {
        let mut pos = 0;
        let mut out = String::new();
        for ch in text.chars() {
            if pos >= end || start >= end {
                break;
            }
            let next = pos + self.width(ch);
            if next > start {
                if pos >= start && next <= end {
                    out.push(ch);
                } else if ch.len_utf16() == 2 {
                    // ST_Xstring can carry a single surrogate where Rust str cannot.
                    let unit = ch.encode_utf16(&mut [0; 2])[usize::from(pos < start)];
                    out.push_str(&format!("_x{unit:04X}_"));
                } else {
                    out.push(' ');
                }
            }
            pos = next;
        }
        out
    }
}

impl<'a> Model<'a> {
    fn byte_units(&self, edge: bool) -> Units {
        if !self.evaluation.korean_text_format {
            Units::Utf16
        } else if edge {
            Units::DbcsEdge
        } else {
            Units::Dbcs
        }
    }

    pub(crate) fn fn_findb(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        self.find_or_search(args, cell, false, self.byte_units(false))
    }

    pub(crate) fn fn_leftb(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        self.edge_text(args, cell, false, self.byte_units(true))
    }

    pub(crate) fn fn_lenb(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        self.text_len(args, cell, self.evaluation.korean_text_format)
    }

    pub(crate) fn fn_midb(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        self.mid_text(args, cell, self.byte_units(false))
    }

    pub(crate) fn fn_replaceb(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        self.replace_text(args, cell, self.byte_units(false))
    }

    pub(crate) fn fn_rightb(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        self.edge_text(args, cell, true, self.byte_units(true))
    }

    pub(crate) fn fn_searchb(&mut self, args: &[Node], cell: CellReferenceIndex) -> CalcResult {
        self.find_or_search(args, cell, true, self.byte_units(false))
    }
}
