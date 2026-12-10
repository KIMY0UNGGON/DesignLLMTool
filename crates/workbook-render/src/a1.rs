//! A1 references: column letters, cell addresses and rectangular areas. Rows and columns are one-based, as in Excel, and
//! every parser stays inside the sheet (`XFD1048576`).

/// Largest column index of a worksheet (`XFD`).
pub const MAX_COLUMN: u32 = 16_384;
/// Largest row index of a worksheet.
pub const MAX_ROW: u32 = 1_048_576;

/// Column letters to a 1-based index: `A` is 1 and `XFD` is 16384, in either case. `None` past `XFD` or for anything else.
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

/// Letters of a 1-based column: 1 is `A`, 27 is `AA`. Column 0 has no letters.
pub fn column_letters(column: u32) -> String {
    let mut n = column;
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(char::from(b'A' + (n % 26) as u8));
        n /= 26;
    }
    out.iter().rev().collect()
}

/// A cell address such as `B3`, `$B$3` or ` b3 ` as (row 3, column 2): letters, then digits. Dollar signs and the space around
/// the address are ignored. `None` for anything else, and for a cell outside the sheet.
pub fn parse_cell(address: &str) -> Option<(u32, u32)> {
    let clean: String = address.trim().chars().filter(|c| *c != '$').collect();
    let split = clean.find(|c: char| !c.is_ascii_alphabetic())?;
    let (letters, digits) = clean.split_at(split);
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let col = column_index(letters)?;
    let row: u32 = digits.parse().ok()?;
    (1..=MAX_ROW).contains(&row).then_some((row, col))
}

/// The address of a cell: (3, 2) is `B3`.
pub fn cell_text(row: u32, col: u32) -> String {
    format!("{}{row}", column_letters(col))
}

/// The two corners of an area as written: `D4:B2` gives (D4, B2), and one cell such as `B2` gives that cell twice.
pub fn parse_corners(text: &str) -> Option<((u32, u32), (u32, u32))> {
    let (a, b) = text.split_once(':').unwrap_or((text, text));
    Some((parse_cell(a)?, parse_cell(b)?))
}

/// An area such as `B2:D4` or `D4:B2`, or one cell such as `B2`, as ((top, left), (bottom, right)).
pub fn parse_area(text: &str) -> Option<((u32, u32), (u32, u32))> {
    let (a, b) = parse_corners(text)?;
    Some(((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1))))
}

/// The text of an area: `B2:D4`, and `B2` for one cell.
pub fn area_text(top: u32, left: u32, bottom: u32, right: u32) -> String {
    if (top, left) == (bottom, right) {
        cell_text(top, left)
    } else {
        range_text(top, left, bottom, right)
    }
}

/// The text of an area with both corners, also for one cell: `B2:D4`, `B2:B2`.
pub fn range_text(top: u32, left: u32, bottom: u32, right: u32) -> String {
    format!("{}:{}", cell_text(top, left), cell_text(bottom, right))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_convert_both_ways_within_the_sheet() {
        assert_eq!(column_index("A"), Some(1));
        assert_eq!(column_index("az"), Some(52));
        assert_eq!(column_index("XFD"), Some(MAX_COLUMN));
        assert_eq!(column_index("XFE"), None);
        assert_eq!(column_index("AAAAAAAAAAAAAAAA"), None, "no overflow");
        assert_eq!(column_index(""), None);
        assert_eq!(column_letters(0), "");
        assert_eq!(column_letters(1), "A");
        assert_eq!(column_letters(28), "AB");
        assert_eq!(column_letters(MAX_COLUMN), "XFD");
    }

    #[test]
    fn cells_parse_with_dollars_and_space_and_stay_inside_the_sheet() {
        assert_eq!(parse_cell("B3"), Some((3, 2)));
        assert_eq!(parse_cell(" $b$3 "), Some((3, 2)));
        assert_eq!(parse_cell("XFD1048576"), Some((MAX_ROW, MAX_COLUMN)));
        for bad in ["", "B", "3", "B0", "A1048577", "XFE1", "AAAAAAAA1", "A99999999", "A99999999999", "A+1", "A1B", "1A", "A 1"] {
            assert_eq!(parse_cell(bad), None, "{bad}");
        }
        assert_eq!(cell_text(10, 28), "AB10");
    }

    #[test]
    fn areas_parse_in_either_order_and_print_one_or_two_corners() {
        assert_eq!(parse_corners("D4:B2"), Some(((4, 4), (2, 2))));
        assert_eq!(parse_area("D4:B2"), Some(((2, 2), (4, 4))));
        assert_eq!(parse_area("$B$2"), Some(((2, 2), (2, 2))));
        assert_eq!(parse_area("B2:"), None);
        assert_eq!(area_text(2, 2, 2, 2), "B2");
        assert_eq!(area_text(2, 2, 4, 4), "B2:D4");
        assert_eq!(range_text(2, 2, 2, 2), "B2:B2");
    }
}
