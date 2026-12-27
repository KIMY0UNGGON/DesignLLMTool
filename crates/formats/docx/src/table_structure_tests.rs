//! The rows and columns of a table (record 487, `table_structure.rs`) against the XML Word 16 wrote for the same command on the same
//! table: docs/office/word-table-edit-select.jsonl and word-table-edit-fill.jsonl (tests/word-oracle/table_edit_select_cases.py,
//! table_edit_fill_cases.py). `DLT_TABLE_OUT=DIR` writes every saved file for the check in Word.

use std::collections::BTreeMap;

use designllm_contracts::{Artifact, EngineAdapter, EngineContext, FlowBlock, OfficeEdit, Operation, PreparedChange, SplitInto, StylePatch, Table, VerticalAlign};
use designllm_package::Package;
use roxmltree::Node;
use serde_json::Value;

use crate::engine::{document_of, DocxEngine};
use crate::template;
use crate::word_axes::{Assets, Product};
use crate::write;

mod cell_format;

const HEAD: &str = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>first</w:t></w:r></w:p>"#;
const TAIL: &str = r#"<w:p><w:r><w:t>last</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#;

/// The styles of the measured documents, with the ids Word gave them.
const STYLES: &str = r#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:eastAsia="맑은 고딕" w:hAnsi="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="259" w:lineRule="auto"/><w:jc w:val="both"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="a"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="1"><w:name w:val="heading 1"/><w:basedOn w:val="a"/><w:pPr><w:keepNext/><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:sz w:val="32"/></w:rPr></w:style><w:style w:type="table" w:default="1" w:styleId="a1"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style><w:style w:type="character" w:styleId="a3"><w:name w:val="Strong"/><w:rPr><w:b/></w:rPr></w:style><w:style w:type="table" w:styleId="a4"><w:name w:val="Table Grid"/><w:basedOn w:val="a1"/><w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="000000"/><w:left w:val="single" w:sz="4" w:space="0" w:color="000000"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="000000"/><w:right w:val="single" w:sz="4" w:space="0" w:color="000000"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="000000"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="000000"/></w:tblBorders></w:tblPr></w:style><w:style w:type="table" w:styleId="BandedTest"><w:name w:val="BandedTest"/><w:basedOn w:val="a4"/><w:tblPr><w:tblStyleRowBandSize w:val="1"/></w:tblPr><w:tblStylePr w:type="firstRow"><w:rPr><w:b/></w:rPr><w:tcPr><w:shd w:val="clear" w:color="auto" w:fill="D9E2F3"/></w:tcPr></w:tblStylePr><w:tblStylePr w:type="band1Horz"><w:tcPr><w:shd w:val="clear" w:color="auto" w:fill="F2F2F2"/></w:tcPr></w:tblStylePr></w:style></w:styles>"#;

fn docx(table: &str, track: bool) -> Vec<u8> {
    let mut package = Package::open(&template::blank_package(None, "Test").unwrap()).unwrap();
    package.set_part("word/styles.xml", STYLES.as_bytes().to_vec()).unwrap();
    package.set_part(write::MAIN_DOCUMENT_PART, format!("{HEAD}{table}{TAIL}").into_bytes()).unwrap();
    if track {
        let settings = r#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:trackRevisions/></w:settings>"#;
        package.set_part("word/settings.xml", settings.as_bytes().to_vec()).unwrap();
    }
    package.encode().unwrap()
}

/// The tables of the document, a nested one after the one it is in.
fn tables(artifact: &Artifact) -> Vec<Table> {
    fn walk(blocks: &[FlowBlock], out: &mut Vec<Table>) {
        for block in blocks {
            if let FlowBlock::Table(table) = block {
                out.push(table.clone());
                table.rows.iter().flatten().for_each(|cell| walk(&cell.blocks, out));
            }
        }
    }
    let mut out = Vec::new();
    document_of(artifact).unwrap().sections.iter().for_each(|s| walk(&s.blocks, &mut out));
    out
}

struct Bench {
    product: Product,
    assets: Assets,
}

impl Bench {
    fn new() -> Self {
        Bench { product: Product::new(), assets: Assets::default() }
    }

    fn change(&self, artifact: &Artifact, table: usize, edit: OfficeEdit) -> Result<PreparedChange, String> {
        let ctx = EngineContext { assets: &self.assets, renderer: &self.product.renderer };
        let object_id = tables(artifact)[table].id.clone();
        DocxEngine.prepare_change(artifact, &[Operation::EditOfficeObject { object_id, edit }], &ctx).map_err(|e| e.message)
    }

    /// The document part after `edit` on table `table` of a document with the table markup `markup`, saved, read back and saved
    /// again; everything outside the table is as it was.
    fn edited(&self, name: &str, markup: &str, table: usize, track: bool, edit: OfficeEdit) -> Result<String, String> {
        self.edited_by(name, markup, table, track, |table| Operation::EditOfficeObject { object_id: table.id.clone(), edit })
    }

    /// `edited` with the operation that `operation` makes for the table.
    fn edited_by(&self, name: &str, markup: &str, table: usize, track: bool, operation: impl FnOnce(&Table) -> Operation) -> Result<String, String> {
        let bytes = docx(markup, track);
        let artifact = self.product.open(&bytes, &self.assets)?;
        let ctx = EngineContext { assets: &self.assets, renderer: &self.product.renderer };
        let next = DocxEngine.prepare_change(&artifact, &[operation(&tables(&artifact)[table])], &ctx).map_err(|e| e.message)?.artifact;
        let saved = self.product.save(&next, &self.assets)?;
        let again = self.product.save(&self.product.open(&saved, &self.assets)?, &self.assets)?;
        let (old, new, reread) = (Package::open(&bytes).unwrap(), Package::open(&saved).unwrap(), Package::open(&again).unwrap());
        assert_eq!(old.names(), new.names(), "{name}");
        for part in old.names().iter().filter(|p| p.as_str() != write::MAIN_DOCUMENT_PART) {
            assert_eq!(old.part(part).unwrap(), new.part(part).unwrap(), "{name}: {part}");
        }
        let document = String::from_utf8(new.part(write::MAIN_DOCUMENT_PART).unwrap().to_vec()).unwrap();
        assert_eq!(document.as_bytes(), reread.part(write::MAIN_DOCUMENT_PART).unwrap(), "{name}: saved again");
        if let Ok(folder) = std::env::var("DLT_TABLE_OUT") {
            std::fs::write(std::path::Path::new(&folder).join(format!("{name}.docx")), &saved).unwrap();
        }
        let inside = document.strip_prefix(HEAD).and_then(|rest| rest.strip_suffix(TAIL)).unwrap_or_else(|| panic!("{name}: changed outside the table\n{document}"));
        Ok(inside.to_string())
    }
}

/// The markup in one form: attributes in order, without the ids, authors and dates of changes, and without what Word adds that no
/// edit asked for (the `_GoBack` bookmark, and the run spacing it computes anew for a cell with `w:tcFitText`).
fn normal(markup: &str) -> String {
    fn walk(node: Node<'_, '_>, out: &mut String) {
        if node.is_text() {
            out.push_str(node.text().unwrap_or_default());
            return;
        }
        let name = node.tag_name().name();
        let attribute = |key: &str| node.attributes().find(|a| a.name() == key).map(|a| a.value());
        let back = name == "bookmarkStart" && attribute("name") == Some("_GoBack")
            || name == "bookmarkEnd"
                && node.document().descendants().any(|n| n.tag_name().name() == "bookmarkStart" && n.attributes().any(|a| a.name() == "id" && Some(a.value()) == attribute("id")) && n.attributes().any(|a| a.value() == "_GoBack"));
        let fitted = node.ancestors().find(|n| n.tag_name().name() == "tc").is_some_and(|tc| tc.descendants().any(|n| n.tag_name().name() == "tcFitText"));
        if back || fitted && matches!(name, "spacing" | "rPrChange") {
            return;
        }
        if fitted && matches!(name, "r" | "t" | "delText") {
            node.children().for_each(|c| walk(c, out));
            return;
        }
        let mut attributes: Vec<String> = node
            .attributes()
            .filter(|a| !matches!(a.name(), "id" | "author" | "date"))
            .map(|a| format!(" {}={}", a.name(), a.value()))
            .collect();
        attributes.sort();
        let mut inner = String::new();
        node.children().for_each(|c| walk(c, &mut inner));
        if inner.is_empty() && matches!(name, "pPr" | "rPr" | "trPr" | "tblPrEx") {
            return;
        }
        out.push_str(&format!("<{name}{}>{inner}</>", attributes.concat()));
    }
    let document = format!(r#"<x xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:w14="urn:w14">{markup}</x>"#);
    let document = roxmltree::Document::parse(&document).unwrap();
    let mut out = String::new();
    document.root_element().children().for_each(|n| walk(n, &mut out));
    out
}

/// A `normal` table without the widths of its cells and grid columns.
fn without_widths(table: &str) -> String {
    let mut out = String::new();
    for (index, piece) in table.split("<gridCol ").flat_map(|part| part.split("<tcW ")).enumerate() {
        out.push_str(if index == 0 { piece } else { &piece[piece.find('>').unwrap()..] });
    }
    out
}

struct Case {
    name: String,
    input: String,
    command: String,
    track: bool,
    /// The first and last row and column of the selection, zero-based.
    rows: (u32, u32),
    cells: (u32, u32),
    before: String,
    after: String,
}

/// Word's cases of the two data files with one of `commands`.
fn cases(commands: &[&str]) -> Vec<Case> {
    let mut out = Vec::new();
    for file in ["word-table-edit-select.jsonl", "word-table-edit-fill.jsonl"] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/office").join(file);
        let mut before: BTreeMap<String, String> = BTreeMap::new();
        for line in std::fs::read_to_string(path).unwrap().lines() {
            let line: Value = serde_json::from_str(line).unwrap();
            let input = line["input"].as_str().unwrap().to_string();
            if line["kind"] == "before" {
                before.insert(input, line["tbl"][0].as_str().unwrap().to_string());
                continue;
            }
            let command = line["cmd"].as_str().unwrap();
            if !commands.contains(&command) || line["status"] != "ok" {
                continue;
            }
            let number = |value: &Value| value.as_u64().unwrap() as u32;
            let at: Vec<u32> = match line["sel"].as_array() {
                Some(selection) => selection.iter().map(number).collect(),
                None => vec![number(&line["row"]) - 1, number(&line["col"]) - 1],
            };
            let track = line["track"].as_u64() == Some(1);
            let last = if at.len() == 4 { (at[2], at[3]) } else { (at[0], at[1]) };
            out.push(Case {
                name: format!("{input}_{}_{command}_{}", at.iter().map(u32::to_string).collect::<Vec<_>>().join("_"), u32::from(track)),
                command: command.to_string(),
                track,
                rows: (at[0], last.0),
                cells: (at[1], last.1),
                before: before[&input].clone(),
                after: line["after"][0].as_str().unwrap_or_default().to_string(),
                input,
            });
        }
    }
    out
}

/// Word divides the *laid-out* row height. When the reference fonts are missing, measure
/// the original row locally and adjust only the expected height of its new rows.
fn expected_split(bench: &Bench, before: &str, after: &str, table: usize, track: bool, edit: &OfficeEdit) -> String {
    use crate::tree::{is_w, w_attr};
    let OfficeEdit::Split { row, into: Some(parts), .. } = edit else { return normal(after) };
    if parts.rows <= 1 || bench.product.layout_fonts {
        return normal(after);
    }
    let (start, count) = (*row as usize, parts.rows as usize);
    let input = docx(before, track);
    let book = bench.product.open(&input, &bench.assets).unwrap();
    let original = crate::engine::load_original(&bench.assets, &crate::engine::native_of(&book).unwrap().asset).unwrap();
    let xml = format!("{HEAD}{before}{TAIL}");
    let source = roxmltree::Document::parse(&xml).unwrap();
    let tbl = source.descendants().filter(|n| is_w(*n, "tbl")).nth(table).unwrap();
    let rows: Vec<_> = tbl.children().filter(|n| is_w(*n, "tr")).collect();
    fn height<'a, 'i>(row: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
        row.children().filter(|n| is_w(*n, "trPr")).flat_map(|n| n.children()).find(|n| is_w(*n, "trHeight"))
    }
    let expected = format!("{HEAD}{after}{TAIL}");
    let doc = roxmltree::Document::parse(&expected).unwrap();
    let tbl_after = doc.descendants().filter(|n| is_w(*n, "tbl")).nth(table).unwrap();
    let split: Vec<_> = tbl_after.children().filter(|n| is_w(*n, "tr")).collect();
    if split.len() == rows.len() || height(rows[start]).and_then(|h| w_attr(h, "hRule")) == Some("exact") {
        return normal(after);
    }
    assert_eq!(split.len(), rows.len() + count - 1);
    let tables = tables(&book);
    let cells = &tables[table].rows[start];
    let id = &cells.iter().find(|c| c.row_span == 1).unwrap().id;
    let scene = bench.product.layout(&book, &bench.assets).unwrap();
    let total: i64 = scene.pages.iter().flat_map(|p| &p.source_map).filter(|r| &r.node_id == id).map(|r| r.bounds.height).sum();
    let top = cells.iter().filter_map(|c| c.padding.top).max().unwrap_or(0);
    let bottom = cells.iter().filter(|c| c.row_span == 1).filter_map(|c| c.padding.bottom).max().unwrap_or(0);
    let lines = crate::table_rows::table_flags(tbl, &original.styles).lines;
    let inside = total - top - bottom - lines[start] / 2 - (lines[start + 1] + 1) / 2;
    assert!(inside > 0);
    let twips = (inside as f64 / (10 * designllm_contracts::EMU_PER_TWIP) as f64).round_ties_even() as usize * 10;
    let mut adjusted = after.to_owned();
    for (i, row) in split[start..start + count].iter().enumerate().rev() {
        let value = height(*row).unwrap().attributes().find(|attr| attr.name() == "val").unwrap().range_value();
        let share = (twips + count - 1 - i) / count;
        adjusted.replace_range(value.start - HEAD.len()..value.end - HEAD.len(), &share.to_string());
    }
    normal(&adjusted)
}

/// Runs `cases` through `edit_of` and compares the tables; returns how many are the same and the names of those that differ.
fn compare(bench: &Bench, cases: &[Case], edit_of: impl Fn(&Case) -> OfficeEdit) -> (usize, Vec<String>) {
    let (mut same, mut other) = (0, Vec::new());
    for case in cases {
        // The selection of the nested input is in the table inside the first cell.
        let table = usize::from(case.input == "nested");
        let got = match bench.edited(&case.name, &case.before, table, case.track, edit_of(case)) {
            Ok(got) => got,
            Err(error) => {
                other.push(format!("{}: refused: {error}", case.name));
                continue;
            }
        };
        let (mut got, mut word) = (normal(&got), expected_split(bench, &case.before, &case.after, table, case.track, &edit_of(case)));
        if case.input == "tblw_pct" {
            // §8.7: Word also writes the widths it laid out into the cells and the grid of a table with a width in percent.
            (got, word) = (without_widths(&got), without_widths(&word));
        }
        if got == word {
            same += 1;
        } else {
            let at = got.bytes().zip(word.bytes()).take_while(|(a, b)| a == b).count();
            let part = |s: &str| String::from_utf8_lossy(&s.as_bytes()[at.saturating_sub(60)..(at + 160).min(s.len())]).into_owned();
            other.push(format!("{}\n  product {}\n  Word    {}", case.name, part(&got), part(&word)));
        }
    }
    (same, other)
}

fn row_edit(case: &Case) -> OfficeEdit {
    let (first, last) = case.rows;
    let count = match case.command.as_str() {
        "ins_above_2" | "ins_below_2" => 2,
        _ => last - first + 1,
    };
    match case.command.as_str() {
        "ins_above" | "ins_above_2" | "ins_above_sel" => OfficeEdit::InsertRows { row: first, count, above: true },
        "ins_below" | "ins_below_2" | "ins_below_sel" => OfficeEdit::InsertRows { row: last + 1, count, above: false },
        _ => OfficeEdit::DeleteRows { row: first, count },
    }
}

/// §8.1, §8.2 and §8.6: every row command measured in Word, with and without Track Changes.
#[test]
fn rows_are_inserted_and_deleted_as_word_writes_them() {
    let bench = Bench::new();
    let cases = cases(&["ins_above", "ins_below", "ins_above_2", "ins_below_2", "ins_above_sel", "ins_below_sel", "del_row"]);
    let (same, other) = compare(&bench, &cases, row_edit);
    println!("{same} of {} as Word writes them\n{}", cases.len(), other.join("\n"));
    assert!(other.is_empty(), "{} of {} differ", other.len(), cases.len());
}

/// The first grid column of the selected cells of a case and the one after them.
fn grid_columns(case: &Case) -> (u32, u32) {
    let markup = format!(r#"<x xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">{}</x>"#, case.before);
    let document = roxmltree::Document::parse(&markup).unwrap();
    let named = |node: Node<'_, '_>, name: &str| node.tag_name().name() == name;
    let table = document.descendants().filter(|n| named(*n, "tbl")).nth(usize::from(case.input == "nested")).unwrap();
    let row = table.children().filter(|n| named(*n, "tr")).nth(case.rows.0 as usize).unwrap();
    let number = |node: Node<'_, '_>, name: &str| node.children().flat_map(|p| p.children()).find(|n| named(*n, name)).map(|n| n.attributes().next().unwrap().value().parse::<u32>().unwrap());
    let mut edges = vec![number(row, "gridBefore").unwrap_or(0)];
    for cell in row.children().filter(|n| named(*n, "tc")) {
        edges.push(edges[edges.len() - 1] + number(cell, "gridSpan").unwrap_or(1));
    }
    (edges[case.cells.0 as usize], edges[case.cells.1 as usize + 1])
}

fn column_edit(case: &Case) -> OfficeEdit {
    let (start, end) = grid_columns(case);
    match case.command.as_str() {
        "ins_left" => OfficeEdit::InsertColumns { column: start, count: end - start },
        "ins_right" => OfficeEdit::InsertColumns { column: end, count: end - start },
        _ => OfficeEdit::DeleteColumns { column: start, count: end - start },
    }
}

/// §8.3, §8.4 and §8.6: every column command measured in Word, with and without Track Changes.
#[test]
fn columns_are_inserted_and_deleted_as_word_writes_them() {
    let bench = Bench::new();
    let cases = cases(&["ins_left", "ins_right", "del_col"]);
    let (same, mut other) = compare(&bench, &cases, column_edit);
    println!("{same} of {} as Word writes them\n{}", cases.len(), other.join("\n"));
    let refused = other.iter().filter(|case| case.starts_with("skip_") && case.contains("refused: row 1 does not cover every column")).count();
    assert_eq!(refused, cases.iter().filter(|case| case.input == "skip").count(), "the rows with skipped grid columns are refused");
    // §8.7: Word moves a table whose new first cells have another left margin, and with the caret in a cell with fitted text it
    // leaves the spacing it computed for that text in the new cell.
    let known = ["edges3_0_0_del_col_", "edges3_1_0_del_col_", "edges3_2_0_del_col_", "edges3_1_0_ins_left_0", "edges3_2_2_ins_left_", "edges3_2_2_ins_right_"];
    other.retain(|case| !case.starts_with("skip_") && !known.iter().any(|name| case.starts_with(name)));
    assert!(other.is_empty(), "{} of {} differ", other.len(), cases.len());
}

fn split_edit(case: &Case) -> OfficeEdit {
    let (rows, columns) = case.command.strip_prefix("split_").and_then(|size| size.split_once('x')).unwrap();
    OfficeEdit::Split { row: case.rows.0, column: grid_columns(case).0, into: Some(SplitInto { rows: rows.parse().unwrap(), columns: columns.parse().unwrap() }) }
}

/// §8.9: every split of a cell that is not merged.
#[test]
fn a_cell_is_split_as_word_writes_it() {
    let bench = Bench::new();
    let names: Vec<String> = (1..=3).flat_map(|r| (1..=5).map(move |c| format!("split_{r}x{c}"))).collect();
    let cases = cases(&names.iter().map(String::as_str).collect::<Vec<_>>());
    let (same, mut other) = compare(&bench, &cases, split_edit);
    println!("{same} of {} as Word writes them\n{}", cases.len(), other.join("\n"));
    // §8.7: the columns of an automatic table have the widths Word laid out anew.
    other.retain(|case| !case.starts_with("split_auto_1_1_split_1x3_"));
    assert!(other.is_empty(), "{} of {} differ", other.len(), cases.len());
}

/// Word's cases of the first matrix (docs/office/word-table-edit-model.jsonl) with the command `command`: the input, whether Track
/// Changes was on, and the table before and after.
fn first_matrix(command: &str) -> Vec<(String, bool, String, String)> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/office/word-table-edit-model.jsonl");
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|line| line["cmd"] == command && line["error"].is_null())
        .map(|line| {
            let table = |key: &str| line[key][0].as_str().unwrap().to_string();
            (line["input"].as_str().unwrap().to_string(), line["track"] == 1, table("before"), table("after"))
        })
        .collect()
}

/// §3: the height of the second row and the vertical alignment of the cell in its middle, with and without Track Changes.
#[test]
fn row_heights_and_cell_alignment_are_written_as_word_writes_them() {
    let bench = Bench::new();
    let mut count = 0;
    for (command, align) in [("height_atleast", None), ("valign_center", Some(VerticalAlign::Middle)), ("valign_bottom", Some(VerticalAlign::Bottom))] {
        for (input, track, before, after) in first_matrix(command) {
            let name = format!("{input}_{command}_{}", u32::from(track));
            let operation = |table: &Table| match align {
                None => Operation::EditOfficeObject { object_id: table.id.clone(), edit: OfficeEdit::RowHeight { row: 1, height: 36.0 } },
                Some(align) => {
                    // The second cell of the row in the file: the model's row has none for a cell that goes on from the row above.
                    let place = if matches!(input.as_str(), "vmerge" | "both4") { usize::from(input == "both4") } else { 1 };
                    let patch = StylePatch { vertical_align: Some(align), ..StylePatch::default() };
                    Operation::SetStyle { node_ids: vec![table.rows[1][place].id.clone()], patch }
                }
            };
            let got = bench.edited_by(&name, &before, 0, track, operation).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(normal(&got), normal(&after), "{name}");
            count += 1;
        }
    }
    assert_eq!(count, 13 + 1 + 2 * (15 + 1));
}

/// §3: the merged cells that Word was measured to split.
#[test]
fn a_merged_cell_is_split_as_word_writes_it() {
    let bench = Bench::new();
    let mut names = Vec::new();
    for (command, row, rows, columns) in [("split_1_1_h", 0, 1, 2), ("split_2_1_v", 1, 2, 1)] {
        for (input, track, before, after) in first_matrix(command) {
            if !matches!(input.as_str(), "hspan" | "vmerge" | "both4") {
                continue;
            }
            let edit = OfficeEdit::Split { row, column: 0, into: Some(SplitInto { rows, columns }) };
            let expected = expected_split(&bench, &before, &after, 0, track, &edit);
            let got = bench.edited(&format!("{input}_{command}"), &before, 0, track, edit).unwrap_or_else(|e| panic!("{input} {command}: {e}"));
            assert_eq!(normal(&got), expected, "{input} {command}");
            names.push(format!("{input} {command}"));
        }
    }
    assert_eq!(names, ["hspan split_1_1_h", "vmerge split_1_1_h", "both4 split_1_1_h", "hspan split_2_1_v", "both4 split_2_1_v"]);
}

/// A row of an exact height keeps its rule, and an earlier tracked change its older state. One operation aligns cells of several
/// rows; the ids stay.
#[test]
fn a_height_keeps_the_rule_of_its_row_and_cells_of_several_rows_are_aligned() {
    let bench = Bench::new();
    let exact = table_of(&plain_rows()).replacen("<w:tr>", r#"<w:tr><w:trPr><w:trHeight w:val="400" w:hRule="exact"/></w:trPr>"#, 1);
    let height = |row, height| OfficeEdit::RowHeight { row, height };
    let got = bench.edited("exact", &exact, 0, true, height(0, 30.0)).unwrap();
    assert!(got.contains(r#"<w:trHeight w:val="600" w:hRule="exact"/><w:trPrChange "#), "{got}");
    assert!(got.contains(r#"<w:trPr><w:trHeight w:val="400" w:hRule="exact"/></w:trPr></w:trPrChange>"#), "{got}");

    let ctx = EngineContext { assets: &bench.assets, renderer: &bench.product.renderer };
    let artifact = bench.product.open(&docx(&table_of(&plain_rows()), false), &bench.assets).unwrap();
    let old = tables(&artifact)[0].clone();
    let align = |ids: &[&str], align| Operation::SetStyle {
        node_ids: ids.iter().map(|id| id.to_string()).collect(),
        patch: StylePatch { vertical_align: Some(align), ..StylePatch::default() },
    };
    let chosen = [old.rows[0][0].id.as_str(), old.rows[2][1].id.as_str()];
    let change = DocxEngine.prepare_change(&artifact, &[align(&chosen, VerticalAlign::Bottom)], &ctx).unwrap();
    assert_eq!(change.changed_ids, chosen);
    let new = tables(&change.artifact)[0].clone();
    let aligned: Vec<_> = new.rows.iter().flatten().filter(|c| c.vertical_align.as_deref() == Some("bottom")).map(|c| c.id.as_str()).collect();
    assert_eq!(aligned, chosen);

    let paragraph = match &old.rows[0][0].blocks[0] { FlowBlock::Paragraph(p) => p.id.clone(), _ => panic!("no paragraph") };
    let error = |operation| DocxEngine.prepare_change(&artifact, &[operation], &ctx).unwrap_err().message;
    assert!(error(align(&[&paragraph], VerticalAlign::Top)).contains("table cells"));
    let mut mixed = align(&chosen, VerticalAlign::Top);
    if let Operation::SetStyle { patch, .. } = &mut mixed {
        patch.bold = Some(true);
    }
    assert!(error(mixed).contains("goes alone"));
}

fn cell(text: &str) -> String {
    format!(r#"<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>"#)
}

fn table_of(rows: &[String]) -> String {
    let rows: String = rows.iter().map(|r| format!("<w:tr>{r}</w:tr>")).collect();
    format!(r#"<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>{rows}</w:tbl>"#)
}

fn plain_rows() -> Vec<String> {
    ["a", "b", "c"].iter().map(|r| format!("{}{}", cell(&format!("{r}1")), cell(&format!("{r}2")))).collect()
}

fn texts(table: &Table) -> Vec<Vec<String>> {
    let text = |blocks: &[FlowBlock]| blocks.iter().map(|b| if let FlowBlock::Paragraph(p) = b { p.runs.iter().map(|r| r.text.as_str()).collect() } else { String::new() }).collect();
    table.rows.iter().map(|row| row.iter().map(|c| text(&c.blocks)).collect()).collect()
}

/// The cells that stay keep their ids, also with an unsaved text edit before; the document is valid after each edit.
#[test]
fn the_other_cells_keep_their_ids_and_unsaved_edits() {
    let bench = Bench::new();
    let ctx = EngineContext { assets: &bench.assets, renderer: &bench.product.renderer };
    let artifact = bench.product.open(&docx(&table_of(&plain_rows()), false), &bench.assets).unwrap();
    let FlowBlock::Paragraph(first) = &tables(&artifact)[0].rows[2][1].blocks[0] else { panic!("no paragraph") };
    let range = designllm_contracts::TextRange { paragraph_id: first.id.clone(), start: 0, end: 2 };
    let typed = DocxEngine.prepare_change(&artifact, &[Operation::ReplaceText { range, text: "typed".into() }], &ctx).unwrap().artifact;
    let old = tables(&typed)[0].clone();

    let change = bench.change(&typed, 0, OfficeEdit::InsertRows { row: 1, count: 2, above: false }).unwrap();
    assert_eq!(change.changed_ids, vec![old.id.clone()]);
    let inserted = tables(&change.artifact)[0].clone();
    assert_eq!(texts(&inserted), [["a1", "a2"], ["", ""], ["", ""], ["b1", "b2"], ["c1", "typed"]]);
    let ids = |table: &Table, row: usize| table.rows[row].iter().map(|c| c.id.clone()).collect::<Vec<_>>();
    assert_eq!((ids(&inserted, 0), ids(&inserted, 3), ids(&inserted, 4)), (ids(&old, 0), ids(&old, 1), ids(&old, 2)));

    let deleted = bench.change(&change.artifact, 0, OfficeEdit::DeleteRows { row: 0, count: 3 }).unwrap().artifact;
    let left = tables(&deleted)[0].clone();
    assert_eq!(texts(&left), [["b1", "b2"], ["c1", "typed"]]);
    assert_eq!((ids(&left, 0), ids(&left, 1)), (ids(&old, 1), ids(&old, 2)));
    for artifact in [&change.artifact, &deleted] {
        let blocking: Vec<_> = DocxEngine.validate(artifact, &ctx).into_iter().filter(|d| d.blocking).collect();
        assert!(blocking.is_empty(), "{blocking:?}");
    }
}

/// A range mark whose other end stays goes between the rows; a comment, a footnote and a bookmark inside the row go with it.
#[test]
fn a_deleted_row_takes_its_references_and_leaves_open_marks() {
    let bench = Bench::new();
    let mut rows = plain_rows();
    rows[1] = rows[1].replacen("<w:p>", r#"<w:p><w:bookmarkStart w:id="7" w:name="open"/><w:bookmarkStart w:id="8" w:name="inside"/><w:bookmarkEnd w:id="8"/>"#, 1);
    rows[2] = rows[2].replacen("</w:p>", r#"<w:bookmarkEnd w:id="7"/></w:p>"#, 1);
    let edited = bench.edited("marks", &table_of(&rows), 0, false, OfficeEdit::DeleteRows { row: 1, count: 1 }).unwrap();
    let kept = edited.replacen(r#"</w:tr><w:bookmarkStart w:id="7" w:name="open"/><w:tr>"#, "</w:tr><w:tr>", 1);
    assert_eq!(kept, table_of(&[rows[0].clone(), rows[2].clone()]), "{edited}");
    assert_ne!(kept, edited);

    let ctx = EngineContext { assets: &bench.assets, renderer: &bench.product.renderer };
    let artifact = bench.product.open(&docx(&table_of(&plain_rows()), false), &bench.assets).unwrap();
    let paragraph = |artifact: &Artifact, row: usize| match &tables(artifact)[0].rows[row][0].blocks[0] {
        FlowBlock::Paragraph(p) => p.id.clone(),
        other => panic!("{other:?}"),
    };
    let note = |row, text: &str| Operation::InsertFootnote { paragraph_id: paragraph(&artifact, row), offset: 1, text: text.into() };
    let noted = DocxEngine.prepare_change(&artifact, &[note(1, "gone"), note(2, "stays")], &ctx).unwrap().artifact;
    let range = designllm_contracts::TextRange { paragraph_id: paragraph(&noted, 1), start: 0, end: 1 };
    let commented = DocxEngine.prepare_change(&noted, &[Operation::InsertComment { range, text: "remark".into(), author: None, initials: None }], &ctx).unwrap().artifact;
    let next = bench.change(&commented, 0, OfficeEdit::DeleteRows { row: 1, count: 1 }).unwrap().artifact;
    let package = Package::open(&bench.product.save(&next, &bench.assets).unwrap()).unwrap();
    let part = |name: &str| String::from_utf8(package.part(name).unwrap().to_vec()).unwrap();
    assert!(part("word/footnotes.xml").contains("stays") && !part("word/footnotes.xml").contains("gone"));
    assert!(!part("word/comments.xml").contains("remark") && !part("word/document.xml").contains("comment"));
}

/// The cells beside a deleted column keep their ids, a range mark whose other end stays keeps its place in its row, and with Track
/// Changes on the answer says that the cells went without a tracked change.
#[test]
fn a_deleted_column_leaves_the_other_cells_and_open_marks() {
    let bench = Bench::new();
    let mut rows = plain_rows();
    rows[0] = rows[0].replacen("<w:p>", r#"<w:p><w:bookmarkStart w:id="7" w:name="open"/>"#, 1);
    rows[2] = rows[2].replacen("</w:p></w:tc>", "</w:p></w:tc>#", 2).replacen("</w:p></w:tc>#", "</w:p></w:tc>", 1).replacen("</w:p></w:tc>#", r#"<w:bookmarkEnd w:id="7"/></w:p></w:tc>"#, 1);
    let markup = table_of(&rows);
    let saved = bench.edited("column_marks", &markup, 0, false, OfficeEdit::DeleteColumns { column: 0, count: 1 }).unwrap();
    assert!(saved.contains(r#"<w:tr><w:bookmarkStart w:id="7" w:name="open"/><w:tc>"#), "{saved}");
    assert!(saved.matches("<w:bookmark").count() == 2 && !saved.contains("a1") && saved.contains("a2"), "{saved}");

    let artifact = bench.product.open(&docx(&markup, true), &bench.assets).unwrap();
    let old = tables(&artifact)[0].clone();
    let change = bench.change(&artifact, 0, OfficeEdit::DeleteColumns { column: 0, count: 1 }).unwrap();
    let left = tables(&change.artifact)[0].clone();
    assert_eq!(left.rows.iter().map(|r| r[0].id.clone()).collect::<Vec<_>>(), old.rows.iter().map(|r| r[1].id.clone()).collect::<Vec<_>>());
    assert!(change.diagnostics.iter().any(|d| d.code == "docx.table_deleted_untracked"), "{:?}", change.diagnostics);
    let wider = bench.change(&change.artifact, 0, OfficeEdit::InsertColumns { column: 1, count: 2 }).unwrap();
    assert_eq!(texts(&tables(&wider.artifact)[0]), [["a2", "", ""], ["b2", "", ""], ["c2", "", ""]]);
    let ctx = EngineContext { assets: &bench.assets, renderer: &bench.product.renderer };
    let blocking: Vec<_> = DocxEngine.validate(&wider.artifact, &ctx).into_iter().filter(|d| d.blocking).collect();
    assert!(blocking.is_empty(), "{blocking:?}");
}

/// A split with Track Changes on writes no tracked change, as in Word; the cell keeps its id and the other cells theirs, and a cell
/// with a nested table can still be split into rows.
#[test]
fn a_split_is_not_tracked_and_keeps_the_ids() {
    let bench = Bench::new();
    let ctx = EngineContext { assets: &bench.assets, renderer: &bench.product.renderer };
    let split = |row, column, rows, columns| OfficeEdit::Split { row, column, into: Some(SplitInto { rows, columns }) };
    let artifact = bench.product.open(&docx(&table_of(&plain_rows()), true), &bench.assets).unwrap();
    let old = tables(&artifact)[0].clone();
    let change = bench.change(&artifact, 0, split(1, 1, 2, 2)).unwrap();
    let new = tables(&change.artifact)[0].clone();
    assert_eq!(texts(&new), [vec!["a1", "a2"], vec!["b1", "b2", ""], vec!["", ""], vec!["c1", "c2"]]);
    assert_eq!(new.rows[1].iter().map(|c| c.row_span).collect::<Vec<_>>(), [2, 1, 1]);
    assert_eq!((&new.rows[1][0].id, &new.rows[1][1].id, &new.rows[3][1].id), (&old.rows[1][0].id, &old.rows[1][1].id, &old.rows[2][1].id));
    let saved = Package::open(&bench.product.save(&change.artifact, &bench.assets).unwrap()).unwrap();
    let document = String::from_utf8(saved.part(write::MAIN_DOCUMENT_PART).unwrap().to_vec()).unwrap();
    assert!(!document.contains("<w:ins") && !document.contains("Change"), "{document}");
    let blocking: Vec<_> = DocxEngine.validate(&change.artifact, &ctx).into_iter().filter(|d| d.blocking).collect();
    assert!(blocking.is_empty(), "{blocking:?}");

    let mut rows = plain_rows();
    rows[0] = rows[0].replacen("<w:p>", &format!("{}<w:p>", table_of(&plain_rows())), 1);
    let nested = bench.edited("split_nested", &table_of(&rows), 0, false, split(0, 0, 3, 1)).unwrap();
    assert!(nested.matches("<w:tr>").count() == 8 && nested.matches("<w:vMerge").count() == 3, "{nested}");
}

/// Every refusal names its reason, and the artifact is not changed (an error returns none).
#[test]
fn edits_that_cannot_be_written_as_word_does_are_refused() {
    let bench = Bench::new();
    let plain = table_of(&plain_rows());
    let first = &plain_rows()[0];
    let with = |from: &str, to: &str| table_of(&[first.replacen(from, to, 1), plain_rows()[1].clone()]);
    let insert = |row, count, above| OfficeEdit::InsertRows { row, count, above };
    let delete = |row, count| OfficeEdit::DeleteRows { row, count };
    let merged = table_of(&[
        first.replacen("</w:tcPr>", r#"<w:vMerge w:val="restart"/></w:tcPr>"#, 1),
        plain_rows()[1].replacen("</w:tcPr>", "<w:vMerge/></w:tcPr>", 1),
        plain_rows()[2].clone(),
    ]);
    let run = "<w:r><w:t>a1</w:t></w:r>";
    let columns = |column, count| OfficeEdit::InsertColumns { column, count };
    let split = |row, column, rows, columns| OfficeEdit::Split { row, column, into: Some(SplitInto { rows, columns }) };
    let delete_columns = |column, count| OfficeEdit::DeleteColumns { column, count };
    // The first row's cells are 4000 and 1000 wide, the second row's 2000, 2000 and 1000: one more cell in each moves the last ones,
    // which are merged, by different widths.
    let wide = |text: &str, width: u32, more: &str| cell(text).replacen(r#"w:w="2000""#, &format!(r#"w:w="{width}""#), 1).replacen("</w:tcPr>", &format!("{more}</w:tcPr>"), 1);
    let uneven = table_of(&[
        format!("{}{}", wide("a", 4000, r#"<w:gridSpan w:val="2"/>"#), wide("b", 1000, r#"<w:vMerge w:val="restart"/>"#)),
        format!("{}{}{}", wide("c", 2000, ""), wide("d", 2000, ""), wide("", 1000, "<w:vMerge/>")),
    ])
    .replacen("</w:tblGrid>", r#"<w:gridCol w:w="1000"/></w:tblGrid>"#, 1);
    let spanning = table_of(&[plain_rows()[0].clone(), wide("a", 4000, r#"<w:gridSpan w:val="2"/>"#)]);
    let cases = [
        (plain.clone(), false, insert(4, 1, false), "outside the table"),
        (plain.clone(), false, insert(3, 1, true), "outside the table"),
        (plain.clone(), false, insert(0, 0, false), "number of new rows"),
        (plain.clone(), false, delete(2, 2), "outside the table"),
        (plain.clone(), false, delete(0, 3), "delete the table instead"),
        (plain.replacen("<w:tr>", "<w:sdt><w:sdtContent><w:tr>", 1).replacen("</w:tr>", "</w:tr></w:sdtContent></w:sdt>", 1), false, delete(1, 1), "around its rows"),
        (with("<w:tc>", "<w:sdt><w:sdtContent><w:tc>").replacen("</w:tc>", "</w:tc></w:sdtContent></w:sdt>", 1), false, insert(1, 1, false), "around its cells"),
        (with("</w:tcPr>", r#"<w:hMerge w:val="restart"/></w:tcPr>"#), false, insert(1, 1, false), "w:hMerge"),
        (with(run, r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r>"#), false, delete(0, 1), "a field starts or ends"),
        (merged.clone(), true, delete(0, 2), "one at a time"),
        (with(run, &format!(r#"<w:hyperlink w:anchor="x">{run}</w:hyperlink>"#)), true, delete(0, 1), "a link"),
        (with(run, &format!(r#"<w:ins w:id="1" w:author="A" w:date="2026-01-01T00:00:00Z">{run}</w:ins>"#)), true, delete(0, 1), "a tracked insertion"),
        (with("<w:p>", &format!("{plain}<w:p>")), true, delete(0, 1), "a nested table"),
        (plain.clone(), false, columns(3, 1), "outside the table"),
        (plain.clone(), false, columns(0, 0), "number of new columns"),
        (plain.clone(), false, columns(1, 62), "at most 63"),
        (plain.clone(), false, delete_columns(1, 2), "outside the table"),
        (plain.clone(), false, delete_columns(0, 2), "delete the table instead"),
        (plain.replacen(r#"<w:gridCol w:w="2000"/>"#, "", 2), false, columns(0, 1), "no column widths"),
        (uneven, false, columns(1, 1), "would come apart"),
        (spanning.clone(), false, delete_columns(0, 1), "row 1 would lose all its cells"),
        (plain.clone(), false, split(0, 0, 1, 1), "at least two cells"),
        (plain.clone(), false, split(0, 0, 64, 1), "1 to 63 rows"),
        (plain.clone(), false, split(0, 2, 1, 2), "no cell starts at row 0, column 2"),
        (plain.clone(), false, split(3, 0, 1, 2), "no cell starts at row 3, column 0"),
        (plain.clone(), false, split(0, 0, 1, 63), "at most 63"),
        (plain.clone(), false, OfficeEdit::Split { row: 0, column: 0, into: None }, "undoes a merge"),
        (spanning.clone(), false, split(1, 0, 1, 3), "do not fall on the columns it covers"),
        (spanning, false, split(1, 0, 2, 1), "only as the 1 rows it covers"),
        (merged.clone(), false, split(0, 0, 3, 1), "only as the 2 rows it covers"),
        (merged.clone(), false, split(0, 0, 2, 2), "only as the 2 rows it covers"),
        (merged, false, split(1, 0, 1, 2), "this row is not its first"),
        (plain.clone(), false, OfficeEdit::RowHeight { row: 3, height: 20.0 }, "outside the table"),
        (plain.clone(), false, OfficeEdit::RowHeight { row: 0, height: 0.0 }, "above 0"),
        (plain.clone(), false, OfficeEdit::RowHeight { row: 0, height: 1584.1 }, "at most 1584 points"),
        (with("<w:p>", &format!("{plain}<w:p>")), false, split(0, 0, 1, 2), "into rows but not into columns"),
    ];
    for (index, (markup, track, edit, reason)) in cases.into_iter().enumerate() {
        let error = bench.edited(&format!("refused_{index}"), &markup, 0, track, edit).expect_err(reason);
        assert!(error.contains(reason), "{index}: {error}");
    }
}

/// A table whose columns Word changed with Track Changes on (`w:tblGridChange` in its grid) is read as a table, and the former grid
/// stays through a save and a change of the column widths.
#[test]
fn a_table_with_a_tracked_grid_is_read_and_keeps_the_former_grid() {
    let bench = Bench::new();
    let change = r#"<w:tblGridChange w:id="4"><w:tblGrid><w:gridCol w:w="1000"/><w:gridCol w:w="3000"/></w:tblGrid></w:tblGridChange>"#;
    let markup = table_of(&plain_rows()).replacen("</w:tblGrid>", &format!("{change}</w:tblGrid>"), 1);
    let artifact = bench.product.open(&docx(&markup, false), &bench.assets).unwrap();
    let table = tables(&artifact).first().expect("the table is read").clone();
    assert_eq!(table.column_widths.len(), 2);
    let ctx = EngineContext { assets: &bench.assets, renderer: &bench.product.renderer };
    let widths = Operation::SetTableDimensions { table_id: table.id, column_widths: vec![635_000, 1_905_000] };
    let next = DocxEngine.prepare_change(&artifact, &[widths], &ctx).unwrap().artifact;
    let saved = Package::open(&bench.product.save(&next, &bench.assets).unwrap()).unwrap();
    let document = String::from_utf8(saved.part(write::MAIN_DOCUMENT_PART).unwrap().to_vec()).unwrap();
    assert!(document.contains(&format!(r#"<w:tblGrid><w:gridCol w:w="1000"/><w:gridCol w:w="3000"/>{change}</w:tblGrid>"#)), "{document}");
}
