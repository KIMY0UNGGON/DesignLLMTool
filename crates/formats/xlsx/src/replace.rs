//! 찾기 및 바꾸기 > 모두 바꾸기 (X5-G 홈 > 편집). Replace formula-bar content or legacy notes.
//! Options follow Excel: 대/소문자 구분, 전체 셀 내용 일치,
//! 찾는 위치 (수식, 값 or 메모).
use crate::{invalid, sheet};
use designllm_contracts::{DltResult, FindLookIn, FindOptions};
use designllm_package::Package;
use ironcalc::base::{cell::CellValue, Model};
use roxmltree::Node;

type Bounds = ((i32, i32), (i32, i32));

/// The text a cell offers to the search: formula text (with `=`) or the stored text of a string cell.
fn searchable(pkg: &Package, strings: &sheet::SharedStrings, cell: Node, look_in: FindLookIn) -> DltResult<Option<String>> {
    if let Some(f) = sheet::child(cell, "f") {
        return Ok(match look_in {
            FindLookIn::Formulas => f.text().map(|text| format!("={text}")),
            _ => None,
        });
    }
    let text = match cell.attribute("t").unwrap_or("n") {
        "s" => {
            let index: usize = cell.children().find(|n| n.tag_name().name() == "v").and_then(|v| v.text()).unwrap_or("").parse().map_err(invalid)?;
            strings.get(pkg, index)?
        }
        "inlineStr" => sheet::child(cell, "is").map(sheet::string_item_text).unwrap_or_default(),
        "str" | "n" => match sheet::child(cell, "v").and_then(|v| v.text()) {
            Some(text) => sheet::decode_xstring(text),
            None => return Ok(None),
        },
        // An error constant such as #N/A is found by its own text, as Excel finds it in the formula bar and in the values.
        "e" => sheet::child(cell, "v").and_then(|v| v.text()).unwrap_or_default().to_owned(),
        "b" => match sheet::child(cell, "v").and_then(|v| v.text()) {
            Some("1") => "TRUE".to_owned(),
            Some("0") => "FALSE".to_owned(),
            _ => return Ok(None),
        },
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

fn parsed_number(parser: &mut Model<'_>, input: &str) -> DltResult<Option<f64>> {
    parser.set_user_input(0, 1, 1, input.to_owned()).map_err(invalid)?;
    Ok(match parser.get_cell_value_by_index(0, 1, 1).map_err(invalid)? { CellValue::Number(value) => Some(value), _ => None })
}

fn formatted_number(parser: &mut Model<'_>, input: &str, display: &str) -> DltResult<Option<f64>> {
    if let Some(value) = parsed_number(parser, input)? { return Ok(Some(value)); }
    let Some(start) = display.find(|c: char| c.is_ascii_digit()) else { return Ok(None) };
    let Some(end) = display.rfind(|c: char| c.is_ascii_digit()) else { return Ok(None) };
    let (prefix, suffix) = (&display[..start], &display[end + 1..]);
    let Some(inner) = input.strip_prefix(prefix).and_then(|s| s.strip_suffix(suffix)) else { return Ok(None) };
    if prefix.is_empty() && suffix.is_empty() { return Ok(None); }
    let value = if prefix.ends_with('(') && suffix.starts_with(')') { format!("-{inner}") } else { inner.to_owned() };
    parsed_number(parser, &value)
}

/// The text of a percent-formatted number as the formula bar shows it: 0.5 is `50%`, 0.125 is `12.5%` (Excel 16).
fn percent_text(value: f64) -> String {
    let digits = format!("{:.10}", value * 100.0);
    format!("{}%", digits.trim_end_matches('0').trim_end_matches('.'))
}

/// What Excel searches in the formula bar of a cell that holds no formula: a percent-formatted number shows its percent sign.
fn formula_bar_text(input: &str, display: &str, numeric: Option<f64>) -> String {
    match numeric {
        Some(value) if display.ends_with('%') => percent_text(value),
        _ => input.to_owned(),
    }
}

/// A plain decimal such as `009`, `-1.5` or `42`: the replaced text of a text cell is read as a number when it is one of these.
fn is_plain_number(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    !whole.is_empty() && whole.bytes().all(|b| b.is_ascii_digit()) && fraction.bytes().all(|b| b.is_ascii_digit())
}

/// Replaces `find` with `replace` in the cells of `part` (inside `bounds` when given). Returns the number of cells changed.
#[cfg(test)]
pub(crate) fn replace(pkg: &mut Package, part: &str, bounds: Option<Bounds>, find: &str, replacement: &str, options: &FindOptions) -> DltResult<usize> {
    Ok(replace_cells(pkg, part, bounds, find, replacement, options)?.len())
}

pub(crate) fn replace_cells(pkg: &mut Package, part: &str, bounds: Option<Bounds>, find: &str, replacement: &str, options: &FindOptions) -> DltResult<Vec<String>> {
    if find.is_empty() {
        return Err(invalid("find text is empty"));
    }
    if options.look_in == FindLookIn::Notes {
        let notes = crate::notes::view(pkg, part)?;
        let threads = crate::threaded_comments::view(pkg, part)?;
        let mut edits = Vec::new();
        for (address, note) in notes {
            if threads.contains_key(&address) || note.author.get(..3).is_some_and(|prefix| prefix.eq_ignore_ascii_case("tc=")) { continue; }
            let (row, col) = sheet::coordinate(&address)?;
            if bounds.is_some_and(|((r1, c1), (r2, c2))| row < r1 || row > r2 || col < c1 || col > c2) { continue; }
            let Some(new) = replace_in(&note.text, find, replacement, options) else { continue };
            if new != note.text { edits.push((address, note.author, new)); }
        }
        let mut changed = Vec::with_capacity(edits.len());
        for (address, author, new) in edits {
            crate::notes::set(pkg, part, &address, &author, &new)?;
            changed.push(address);
        }
        return Ok(changed);
    }
    let index = sheet::parts(pkg)?.iter().position(|name| name == part).ok_or_else(|| invalid("unknown worksheet"))?;
    let (model, _) = crate::read_calc(&pkg.encode()?, Some(&std::collections::BTreeSet::new()))?;
    let sheets = crate::view(&model, pkg)?;
    let worksheet = sheets.get(index).ok_or_else(|| invalid("unknown worksheet"))?;
    let mut parser = Model::new_empty("replace", "en", "UTC", "en").map_err(invalid)?;
    let edits = {
        let strings = sheet::SharedStrings::default();
        let d = sheet::document(pkg.part(part)?)?;
        let Some(data) = sheet::child(d.root_element(), "sheetData") else { return Ok(Vec::new()) };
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
                let formula = sheet::child(cell, "f");
                let has_formula = formula.is_some();
                if options.look_in == FindLookIn::Values && formula.is_some_and(|f| f.attribute("t").is_some()) { continue; }
                if !has_formula && searchable(pkg, &strings, cell, options.look_in)?.is_none() { continue; }
                let Some(shown) = worksheet.cells.get(reference) else { continue };
                // Range.Replace searches the formula bar even after a Find in values.
                let text = if has_formula { shown.input.clone() } else { formula_bar_text(&shown.input, &shown.display, shown.numeric_value) };
                let new = match replace_in(&text, find, replacement, options) {
                    Some(new) => new,
                    // Keep whole-value numeric edits in the grid's displayed format.
                    None if options.look_in == FindLookIn::Values && options.entire_cell && !has_formula && shown.numeric_value.is_some()
                        && replace_in(&shown.display, find, replacement, options).is_some()
                        && formatted_number(&mut parser, replacement, &shown.display)?.is_some() => replacement.to_string(),
                    None => continue,
                };
                if new == text { continue; }
                let literal = !has_formula && matches!(cell.attribute("t"), Some("s" | "inlineStr" | "str"));
                // A text-formatted (@) cell takes the replaced text as a number when it is one: `001` with 1 replaced by 9 is 9 (Excel 16).
                // The same change in a General text cell is not measured, so that cell keeps the text.
                let (new, literal) = if literal && shown.number_format == "@" && is_plain_number(&new) {
                    match parsed_number(&mut parser, &new)? {
                        Some(value) => (value.to_string(), false),
                        None => (new, literal),
                    }
                } else {
                    (new, literal)
                };
                let numeric = !has_formula && cell.attribute("t").unwrap_or("n") == "n";
                let new = if numeric && !new.is_empty() && !new.starts_with('=') {
                    // shortcut: unrecognized formatted numbers become text; use format-aware parsing when available.
                    if let Some(value) = formatted_number(&mut parser, &new, &shown.display)? {
                        if shown.numeric_value == Some(value) { continue; }
                        value.to_string()
                    } else { new }
                } else { new };
                edits.push((r, c, new, literal));
            }
        }
        edits
    };
    let mut changed = Vec::with_capacity(edits.len());
    let has_tables = !edits.is_empty() && !crate::table_create::sheet_tables(pkg, part)?.is_empty();
    for (row, column, input, literal) in edits {
        let address = format!("{}{}", crate::sqref::column_letters(column), row);
        if has_tables {
            crate::table_create::write_cell_text_with_mode(pkg, part, &address, row, column, &input, literal)?;
        } else {
            let bytes = sheet::set_cell_with_mode(pkg, part, &address, row, column, &input, literal)?;
            pkg.set_part(part, bytes)?;
        }
        changed.push(address);
    }
    Ok(changed)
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
        let shared = sheet::SharedStrings::default();
        let texts: Vec<Option<String>> = doc.descendants().filter(|n| n.has_tag_name((NS, "c"))).map(|c| searchable(&pkg, &shared, c, FindLookIn::Values).unwrap()).collect();
        assert_eq!(texts, [Some("東京".to_owned()), Some("ab".to_owned()), Some("大阪".to_owned())]);
    }

    /// Excel 16 (COM): an error constant `#N/A` is found by its text, in the formula bar and in the values.
    #[test]
    fn an_error_constant_is_searched_by_its_text() {
        const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
        let pkg = Package::open(&crate::blank().unwrap()).unwrap();
        let sheet = format!(r#"<worksheet xmlns="{NS}"><sheetData><row r="14"><c r="A14" t="e"><v>#N/A</v></c></row></sheetData></worksheet>"#);
        let doc = sheet::document(sheet.as_bytes()).unwrap();
        let cell = doc.descendants().find(|n| n.has_tag_name((NS, "c"))).unwrap();
        let shared = sheet::SharedStrings::default();
        assert_eq!(searchable(&pkg, &shared, cell, FindLookIn::Formulas).unwrap(), Some("#N/A".to_owned()));
        assert_eq!(searchable(&pkg, &shared, cell, FindLookIn::Values).unwrap(), Some("#N/A".to_owned()));
    }

    /// Excel 16 (COM): a percent-formatted 0.5 is found as `50%` in the formula bar; a thousands-formatted 1234 is found as 1234.
    #[test]
    fn a_percent_number_is_searched_as_its_formula_bar_text() {
        assert_eq!(formula_bar_text("0.5", "50%", Some(0.5)), "50%");
        assert_eq!(formula_bar_text("0.125", "13%", Some(0.125)), "12.5%");
        assert_eq!(formula_bar_text("1234", "1,234", Some(1234.0)), "1234");
    }

    /// A text cell that takes a replaced plain number reads it as a number (`009` is 9), while `1,234` and `1e3` stay text.
    #[test]
    fn only_plain_decimals_are_read_as_numbers_after_a_replace() {
        assert!(is_plain_number("009"));
        assert!(is_plain_number("-1.5"));
        assert!(!is_plain_number("1,234"));
        assert!(!is_plain_number("1e3"));
        assert!(!is_plain_number("-"));
    }
}
