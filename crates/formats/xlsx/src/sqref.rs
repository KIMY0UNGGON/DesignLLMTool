//! A1 rectangles of conditional-format and validation `sqref` lists: parsing, normalizing, and cutting one range out of another.
//! Rows and columns are one-based, as in the A1 notation. Both ends are inclusive.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Rect {
    pub r1: i32,
    pub c1: i32,
    pub r2: i32,
    pub c2: i32,
}

/// Parses one A1 reference (`B2`, `B2:D9`, `$B$2:$D$9`, or `D9:B2`) into a normalized rectangle.
pub(super) fn parse_rect(reference: &str) -> DltResult<Rect> {
    let plain: String = reference.chars().filter(|c| *c != '$').map(|c| c.to_ascii_uppercase()).collect();
    let ((r1, c1), (r2, c2)) = sheet::bounds(&plain)?;
    Ok(Rect { r1: r1.min(r2), c1: c1.min(c2), r2: r1.max(r2), c2: c1.max(c2) })
}

/// Parses a space-separated `sqref` list.
pub(super) fn parse_list(sqref: &str) -> DltResult<Vec<Rect>> {
    sqref.split_whitespace().map(parse_rect).collect()
}

/// Writes one rectangle in Excel's form: `B2` for one cell, `B2:D9` otherwise.
pub(super) fn to_ref(rect: Rect) -> String {
    let top_left = format!("{}{}", column_letters(rect.c1), rect.r1);
    if rect.r1 == rect.r2 && rect.c1 == rect.c2 {
        top_left
    } else {
        format!("{top_left}:{}{}", column_letters(rect.c2), rect.r2)
    }
}

/// Writes a list of rectangles as a space-separated `sqref`.
pub(super) fn to_list(rects: &[Rect]) -> String {
    rects.iter().map(|r| to_ref(*r)).collect::<Vec<_>>().join(" ")
}

/// The top-left cell of the first rectangle: the anchor that relative formula references of a rule are written against.
pub(super) fn anchor(rects: &[Rect]) -> DltResult<String> {
    let first = rects.first().ok_or_else(|| invalid("range is empty"))?;
    Ok(format!("{}{}", column_letters(first.c1), first.r1))
}

/// Whether two rectangles share at least one cell.
pub(super) fn intersects(a: Rect, b: Rect) -> bool {
    a.r1 <= b.r2 && b.r1 <= a.r2 && a.c1 <= b.c2 && b.c1 <= a.c2
}

/// The parts of `rect` that lie outside `cut` (at most four rectangles).
pub(super) fn subtract(rect: Rect, cut: Rect) -> Vec<Rect> {
    if !intersects(rect, cut) {
        return vec![rect];
    }
    let mut parts = Vec::new();
    if rect.r1 < cut.r1 {
        parts.push(Rect { r1: rect.r1, c1: rect.c1, r2: cut.r1 - 1, c2: rect.c2 });
    }
    if rect.r2 > cut.r2 {
        parts.push(Rect { r1: cut.r2 + 1, c1: rect.c1, r2: rect.r2, c2: rect.c2 });
    }
    let (top, bottom) = (rect.r1.max(cut.r1), rect.r2.min(cut.r2));
    if rect.c1 < cut.c1 {
        parts.push(Rect { r1: top, c1: rect.c1, r2: bottom, c2: cut.c1 - 1 });
    }
    if rect.c2 > cut.c2 {
        parts.push(Rect { r1: top, c1: cut.c2 + 1, r2: bottom, c2: rect.c2 });
    }
    parts
}

/// Removes `cut` from every rectangle of `rects`.
pub(super) fn subtract_all(rects: &[Rect], cut: Rect) -> Vec<Rect> {
    rects.iter().flat_map(|r| subtract(*r, cut)).collect()
}

/// Whether any rectangle of `rects` shares a cell with `cut`.
pub(super) fn overlaps(rects: &[Rect], cut: Rect) -> bool {
    rects.iter().any(|r| intersects(*r, cut))
}

/// The column letters of a one-based column number (1 is `A`).
pub(super) fn column_letters(column: i32) -> String {
    let mut n = column;
    let mut letters = Vec::new();
    while n > 0 {
        letters.push(b'A' + ((n - 1) % 26) as u8);
        n = (n - 1) / 26;
    }
    letters.reverse();
    String::from_utf8(letters).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(reference: &str) -> Rect { parse_rect(reference).unwrap() }

    #[test]
    fn normalizes_references_like_excel() {
        assert_eq!(to_list(&parse_list("$b$2:$b$21").unwrap()), "B2:B21");
        assert_eq!(to_list(&parse_list("C3").unwrap()), "C3");
        assert_eq!(to_list(&parse_list("D9:B2 A1").unwrap()), "B2:D9 A1");
        assert_eq!(column_letters(1), "A");
        assert_eq!(column_letters(26), "Z");
        assert_eq!(column_letters(27), "AA");
        assert_eq!(column_letters(16384), "XFD");
    }

    #[test]
    fn subtract_splits_into_the_outside_parts() {
        let parts = subtract(r("A1:C3"), r("B2:B2"));
        let mut refs: Vec<String> = parts.iter().map(|p| to_ref(*p)).collect();
        refs.sort();
        assert_eq!(refs, vec!["A1:C1", "A2", "A3:C3", "C2"]);
        assert!(subtract(r("A1:B2"), r("A1:D4")).is_empty());
        assert_eq!(subtract(r("A1:B2"), r("D4:E5")), vec![r("A1:B2")]);
    }

    #[test]
    fn overlaps_reports_only_real_intersections() {
        assert!(overlaps(&[r("A1:B2")], r("B2")));
        assert!(!overlaps(&[r("A1:B2")], r("C1:C5")));
    }
}
