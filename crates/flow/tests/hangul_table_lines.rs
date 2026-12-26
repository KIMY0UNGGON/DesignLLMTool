//! The lines of Hangul tables (docs/office/hangul-table-model.md §8). The values are those of files that Hangul 11.0.0.9083 saved.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use designllm_contracts::{AssetRef, AssetStore, DltError, DltResult, EngineContext, ErrorCode, FlowBlock, FlowDocument, PageSetup, Paragraph, ParagraphFormat, Rect, RenderScene, Section, Style, Table, TableCell, TextRun};
use designllm_flow::{layout_flow_with_options, HangulLayout, LayoutOptions, ObjectLine, TableInsets};
use designllm_render::Renderer;

/// One HWPUNIT.
const HU: i64 = 127;

struct NoAssets;
impl AssetStore for NoAssets {
    fn put(&self, _bytes: &[u8], _mime: &str) -> DltResult<AssetRef> { Err(DltError::new(ErrorCode::NotFound, "no asset")) }
    fn read(&self, _asset: &AssetRef) -> DltResult<Vec<u8>> { Err(DltError::new(ErrorCode::NotFound, "no asset")) }
    fn lookup(&self, _hash: &str) -> DltResult<AssetRef> { Err(DltError::new(ErrorCode::NotFound, "no asset")) }
}

/// A paragraph of 10 pt text at 160 %, as Hangul's 바탕글.
fn paragraph(id: &str, text: &str, format: ParagraphFormat) -> FlowBlock {
    let format = ParagraphFormat { line_spacing: 1600 * HU, line_spacing_percent: Some(160), space_after: 0, ..format };
    let style = Style { font_size: 1000 * HU, ..Style::default() };
    let runs = if text.is_empty() { vec![] } else { vec![TextRun { style, ..TextRun::new(format!("{id}-r"), text) }] };
    FlowBlock::Paragraph(Paragraph { id: id.into(), runs, style_ref: None, format })
}

fn table(id: &str, rows: Vec<Vec<FlowBlock>>) -> FlowBlock {
    let rows = rows.into_iter().enumerate().map(|(r, blocks)| vec![TableCell { id: format!("{id}-{r}"), blocks, column_span: 1, row_span: 1, fill: None, vertical_align: None, ..serde_json::from_value(serde_json::json!({"id": "", "blocks": [], "column_span": 1, "row_span": 1})).unwrap() }]).collect();
    FlowBlock::Table(Table { id: id.into(), column_widths: vec![40000 * HU], rows, style: Style::default() })
}

/// The layout of `blocks` on one kind of page, with the row heights and the outer margin (above and below, HWPUNIT) of each table.
fn lay_out(blocks: Vec<FlowBlock>, tables: &[(&str, Vec<i64>, i64)], line: ObjectLine, hosts: &[&str]) -> RenderScene {
    let renderer = Renderer::bundled_only(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts")).unwrap();
    let mut hangul = HangulLayout { object_hosts: hosts.iter().map(|id| id.to_string()).collect::<BTreeSet<_>>(), ..Default::default() };
    let mut insets = BTreeMap::new();
    for (id, heights, margin) in tables {
        hangul.row_heights.insert(id.to_string(), heights.iter().map(|height| height * HU).collect());
        hangul.whole_tables.insert(id.to_string());
        hangul.object_lines.insert(id.to_string(), line);
        insets.insert(id.to_string(), TableInsets { cell_padding: [141 * HU; 4], outside_left: 0, outside_top: margin * HU, outside_bottom: margin * HU });
    }
    let document = FlowDocument { sections: vec![Section { id: "s".into(), setup: PageSetup::default(), blocks }], styles: Default::default() };
    let options = LayoutOptions { hangul_lines: true, table_insets: Some(&insets), hangul: Some(&hangul), ..Default::default() };
    layout_flow_with_options(&document, &[], options, &EngineContext { assets: &NoAssets, renderer: &renderer }).expect("laid out")
}

/// The page and the bounds of the node.
fn place(scene: &RenderScene, id: &str) -> (usize, Rect) {
    scene.pages.iter().enumerate().find_map(|(page, p)| p.source_map.iter().find(|region| region.node_id == id).map(|region| (page, region.bounds))).unwrap_or_else(|| panic!("{id} is drawn"))
}

fn body_top() -> i64 { PageSetup::default().margin_top }

/// 15 pt at 160 %.
fn line() -> ObjectLine { ObjectLine { spacing: ObjectLine::percent_spacing(1500 * HU, 160), ..Default::default() } }

/// A heading table of 27.31 pt with outer margins of 1.4 pt, a page break on its paragraph: Hangul's next line is 39.11 pt below the
/// page top (30.11 for the table, 9.00 for the spacing). The paragraph that carries the break takes no line of its own.
#[test]
fn a_table_line_is_the_table_with_its_margins_and_the_spacing_of_its_font() {
    let starts = ParagraphFormat { page_break_before: true, ..Default::default() };
    let blocks = vec![paragraph("before", "가", Default::default()), paragraph("host", "", starts), table("t", vec![vec![paragraph("cell", "나", Default::default())]]), paragraph("after", "다", Default::default())];
    let scene = lay_out(blocks, &[("t", vec![2731], 140)], line(), &["host"]);
    let (page, after) = place(&scene, "after");
    assert_eq!(page, 1);
    assert_eq!(after.y - body_top(), 3911 * HU);
}

/// A paragraph that has blanks beside its table takes no line, before or after the table; with text it does.
#[test]
fn blanks_beside_a_table_take_no_line() {
    let after = |host: &str, first: bool| {
        let (host, t) = (paragraph("host", host, Default::default()), table("t", vec![vec![paragraph("cell", "나", Default::default())]]));
        let mut blocks = if first { vec![host, t] } else { vec![t, host] };
        blocks.push(paragraph("after", "다", Default::default()));
        place(&lay_out(blocks, &[("t", vec![2731], 140)], line(), &["host"]), "after").1.y - body_top()
    };
    assert_eq!(after("  ", true), 3911 * HU);
    assert_eq!(after(" ", false), 3911 * HU);
    assert!(after("글", true) > 3911 * HU);
}

/// 45 rows of 12.82 pt are 576.9 pt: the cell heights with their margins, no border width added (`made08_bookmark_link.hwpx`). A
/// row whose text needs more is taller.
#[test]
fn a_row_is_as_high_as_its_cell_or_its_text() {
    let rows = |n: usize| (0..n).map(|r| vec![paragraph(&format!("c{r}"), "가", Default::default())]).collect::<Vec<_>>();
    let after = |rows: Vec<Vec<FlowBlock>>, heights: Vec<i64>| place(&lay_out(vec![table("t", rows), paragraph("after", "다", Default::default())], &[("t", heights, 283)], ObjectLine::default(), &[]), "after").1.y - body_top();
    assert_eq!(after(rows(45), vec![1282; 45]), (57690 + 566) * HU);
    // One line of 10 pt text with margins of 1.41 pt above and below.
    assert_eq!(after(rows(1), vec![282]), (1000 + 282 + 566) * HU);
}

/// Hangul never splits a table that is treated as a character: it moves whole to the next page, and one taller than the page starts at
/// the page top and runs over its bottom.
#[test]
fn a_table_treated_as_a_character_is_not_split() {
    let rows = |n: usize| (0..n).map(|r| vec![paragraph(&format!("c{r}"), "가", Default::default())]).collect::<Vec<_>>();
    let filler = |n: usize| (0..n).map(|i| paragraph(&format!("f{i}"), "가", Default::default())).collect::<Vec<_>>();
    let pages = |scene: &RenderScene, n: usize| (0..n).map(|r| place(scene, &format!("c{r}")).0).collect::<BTreeSet<_>>();

    let blocks = [filler(20), vec![table("t", rows(40))]].concat();
    let scene = lay_out(blocks, &[("t", vec![1500; 40], 0)], line(), &[]);
    assert_eq!(pages(&scene, 40), BTreeSet::from([1]), "the table moves whole");

    let blocks = [filler(1), vec![table("t", rows(80))], vec![paragraph("after", "다", Default::default())]].concat();
    let scene = lay_out(blocks, &[("t", vec![1500; 80], 0)], line(), &[]);
    assert_eq!(pages(&scene, 80), BTreeSet::from([1]), "a taller table stays on the page it starts");
    assert_eq!(place(&scene, "after").0, 2);
}

/// A cell that ends with a table counts the table's line without the spacing below it (`test.hwpx`: 65670 for both).
#[test]
fn a_cell_that_ends_with_a_table_has_no_spacing_below_it() {
    let inner = table("inner", vec![vec![paragraph("cell", "나", Default::default())]]);
    let blocks = vec![table("outer", vec![vec![inner]]), paragraph("after", "다", Default::default())];
    let scene = lay_out(blocks, &[("inner", vec![5000], 0), ("outer", vec![282], 0)], line(), &[]);
    assert_eq!(place(&scene, "after").1.y - body_top(), (5000 + 282 + 900) * HU);
}
