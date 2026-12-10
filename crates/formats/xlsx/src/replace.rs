//! 찾기 및 바꾸기 > 모두 바꾸기 (X5-G 홈 > 편집). Text cells and formula text are searched; numbers are not (Excel matches
//! their displayed text, which this engine does not reproduce). Options follow Excel: 대/소문자 구분, 전체 셀 내용 일치,
//! 찾는 위치 (수식 or 값). 메모 (notes) replacement is not supported yet.
use crate::{invalid, sheet};
use designllm_contracts::{DltError, DltResult, FindLookIn, FindOptions};
use designllm_package::Package;
use roxmltree::Node;

type Bounds = ((i32, i32), (i32, i32));

/// The text a cell offers to the search: formula text (with `=`) or the stored text of a string cell.
fn searchable(pkg: &Package, cell: Node, look_in: FindLookIn) -> DltResult<Option<String>> {
    let formula = cell.children().find(|n| n.is_element() && n.tag_name().name() == "f").and_then(|f| f.text());
    let kind = cell.attribute("t").unwrap_or("n");
    if let Some(f) = formula {
        return Ok(match look_in {
            FindLookIn::Formulas => Some(format!("={f}")),
            FindLookIn::Values if kind == "str" => cell.children().find(|n| n.tag_name().name() == "v").and_then(|v| v.text()).map(str::to_string),
            _ => None,
        });
    }
    if !matches!(look_in, FindLookIn::Values) {
        return Ok(None);
    }
    let text = match kind {
        "s" => {
            let index: usize = cell.children().find(|n| n.tag_name().name() == "v").and_then(|v| v.text()).unwrap_or("").parse().map_err(invalid)?;
            sheet::shared_string(pkg, index)?
        }
        "inlineStr" => sheet::child(cell, "is").map(sheet::string_item_text).unwrap_or_default(),
        _ => return Ok(None),
    };
    Ok(Some(text))
}

/// Replaces `find` with `replace` in `text`. Returns None when nothing matched.
fn replace_in(text: &str, find: &str, replace: &str, options: &FindOptions) -> Option<String> {
    let same = |a: char, b: char| if options.match_case { a == b } else { a.to_lowercase().eq(b.to_lowercase()) };
    if options.entire_cell {
        let t: Vec<char> = text.chars().collect();
        let f: Vec<char> = find.chars().collect();
        return (t.len() == f.len() && t.iter().zip(&f).all(|(a, b)| same(*a, *b))).then(|| replace.to_string());
    }
    let t: Vec<char> = text.chars().collect();
    let f: Vec<char> = find.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let mut hit = false;
    while i < t.len() {
        if i + f.len() <= t.len() && t[i..i + f.len()].iter().zip(&f).all(|(a, b)| same(*a, *b)) {
            out.push_str(replace);
            i += f.len();
            hit = true;
        } else {
            out.push(t[i]);
            i += 1;
        }
    }
    hit.then_some(out)
}

/// Replaces `find` with `replace` in the cells of `part` (inside `bounds` when given). Returns the number of cells changed.
pub(crate) fn replace(pkg: &mut Package, part: &str, bounds: Option<Bounds>, find: &str, replacement: &str, options: &FindOptions) -> DltResult<usize> {
    if find.is_empty() {
        return Err(invalid("find text is empty"));
    }
    if options.look_in == FindLookIn::Notes {
        return Err(DltError::unsupported("replacing in cell notes is not supported"));
    }
    let edits = {
        let sheet_bytes = pkg.part(part)?.to_vec();
        let d = sheet::document(&sheet_bytes)?;
        let Some(data) = sheet::child(d.root_element(), "sheetData") else { return Ok(0) };
        let mut edits = Vec::new();
        for row in data.children().filter(Node::is_element) {
            for cell in row.children().filter(Node::is_element) {
                if cell.tag_name().name() != "c" {
                    continue;
                }
                let reference = cell.attribute("r").ok_or_else(|| invalid("implicit cell references are not editable"))?;
                let (r, c) = sheet::coordinate(reference)?;
                if let Some(((r1, c1), (r2, c2))) = bounds {
                    if r < r1 || r > r2 || c < c1 || c > c2 {
                        continue;
                    }
                }
                let Some(text) = searchable(pkg, cell, options.look_in)? else { continue };
                let Some(new) = replace_in(&text, find, replacement, options) else { continue };
                edits.push((r, c, new));
            }
        }
        edits
    };
    let count = edits.len();
    for (row, column, input) in edits {
        let address = format!("{}{}", crate::sqref::column_letters(column), row);
        let bytes = sheet::set_cell(pkg, part, &address, row, column, &input)?;
        pkg.set_part(part, bytes)?;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(match_case: bool, entire_cell: bool) -> FindOptions {
        FindOptions { match_case, entire_cell, ..Default::default() }
    }

    #[test]
    fn partial_match_replaces_every_occurrence_ignoring_case() {
        assert_eq!(replace_in("Apple apple", "APPLE", "pear", &options(false, false)).as_deref(), Some("pear pear"));
        assert_eq!(replace_in("Apple apple", "Apple", "pear", &options(true, false)).as_deref(), Some("pear apple"));
    }

    #[test]
    fn entire_cell_needs_the_whole_text() {
        assert_eq!(replace_in("apple pie", "apple", "x", &options(false, true)), None);
        assert_eq!(replace_in("Apple", "apple", "x", &options(false, true)).as_deref(), Some("x"));
    }

    #[test]
    fn no_match_is_none() {
        assert_eq!(replace_in("abc", "zz", "y", &options(false, false)), None);
    }

    /// The searched text is the cell text: rich-text runs are joined and phonetic guide runs (`rPh`) are left out, for
    /// shared and inline strings alike.
    #[test]
    fn phonetic_runs_are_not_part_of_the_searched_text() {
        const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
        let mut pkg = Package::open(&crate::blank().unwrap()).unwrap();
        let strings = format!(
            r#"<sst xmlns="{NS}"><si><t>東京</t><rPh sb="0" eb="2"><t>トウキョウ</t></rPh></si><si><r><t>a</t></r><r><rPr><b/></rPr><t>b</t></r><rPh sb="0" eb="1"><t>x</t></rPh></si></sst>"#
        );
        pkg.set_part("xl/sharedStrings.xml", strings.into_bytes()).unwrap();
        let sheet = format!(
            r#"<worksheet xmlns="{NS}"><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" t="inlineStr"><is><t>大阪</t><rPh sb="0" eb="2"><t>オオサカ</t></rPh></is></c></row></sheetData></worksheet>"#
        );
        let doc = sheet::document(sheet.as_bytes()).unwrap();
        let texts: Vec<Option<String>> = doc.descendants().filter(|n| n.has_tag_name((NS, "c"))).map(|c| searchable(&pkg, c, FindLookIn::Values).unwrap()).collect();
        assert_eq!(texts, [Some("東京".to_owned()), Some("ab".to_owned()), Some("大阪".to_owned())]);
    }
}
