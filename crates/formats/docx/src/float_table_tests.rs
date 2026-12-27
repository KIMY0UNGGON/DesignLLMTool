//! Word 16 floating tables (`w:tblpPr`, word-layout-model.md §4.40, record 421, tests/word-oracle/float_table_cases.py): where the
//! table stands for each vertical anchor, and how the body's lines go around it (above, below, beside a narrow table, the lines before
//! a page-anchored table that meet it). The values are Word's PDF baselines and x in pt.
use designllm_contracts::{Point, Primitive, RenderScene, EMU_PER_PT};
use designllm_package::Package;

use crate::word_axes::{Assets, Product};
use crate::engine::DocxEngine;

const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;

fn para(text: &str, after: u32) -> String {
    let spacing = if after > 0 { format!(r#"<w:spacing w:after="{after}"/>"#) } else { String::new() };
    format!(r#"<w:p><w:pPr>{spacing}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#)
}

/// The document of a case of float_table_cases.py: `before` paragraphs "A1".., the three-row table with `tblp` (None: in the flow)
/// and width `width` twips, then "B1".."B12". Letter, 1 in margins, TNR 12, no space after, widow control off.
fn document(before: usize, tblp: Option<&str>, width: u32) -> Vec<u8> {
    document_with(before, tblp, width, "")
}

/// [`document`] with `east_asia` added to the default `w:rFonts` (a Korean form names its Hangul face, record 422).
fn document_with(before: usize, tblp: Option<&str>, width: u32, east_asia: &str) -> Vec<u8> {
    let border: String = ["top", "left", "bottom", "right", "insideH", "insideV"]
        .iter()
        .map(|s| format!(r#"<w:{s} w:val="single" w:sz="4" w:space="0" w:color="000000"/>"#))
        .collect();
    let rows: String = (1..=3).map(|r| format!(r#"<w:tr><w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/></w:tcPr>{}</w:tc></w:tr>"#, para(&format!("r{r}"), 0))).collect();
    let tblpr = tblp.map_or(String::new(), |attrs| format!("<w:tblpPr {attrs}/>"));
    let table = format!(
        r#"<w:tbl><w:tblPr>{tblpr}<w:tblW w:w="{width}" w:type="dxa"/><w:tblLayout w:type="fixed"/><w:tblBorders>{border}</w:tblBorders><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="100" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="100" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid><w:gridCol w:w="{width}"/></w:tblGrid>{rows}</w:tbl>"#
    );
    let a: String = (1..=before).map(|i| para(&format!("A{i}"), 0)).collect();
    let b: String = (1..=12).map(|i| para(&format!("B{i}"), 0)).collect();
    let body = format!(
        r#"<w:document {W}><w:body>{a}{table}{b}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:cs="Times New Roman"{east_asia}/><w:sz w:val="24"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:widowControl w:val="0"/><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings {W}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#);
    let mut package = Package::open(&crate::template::blank_package(None, "Float").unwrap()).unwrap();
    package.set_part("word/document.xml", body.into_bytes()).unwrap();
    package.set_part("word/styles.xml", styles.into_bytes()).unwrap();
    package.set_part("word/settings.xml", settings.into_bytes()).unwrap();
    package.encode().unwrap()
}

/// (page, baseline, x) in pt of the line whose text is `text`.
fn line(scene: &RenderScene, text: &str) -> Option<(usize, f64, f64)> {
    let pt = |v: i64| v as f64 / EMU_PER_PT as f64;
    scene.pages.iter().enumerate().find_map(|(page, p)| {
        p.primitives.iter().find_map(|primitive| match primitive {
            Primitive::Text { origin, bounds, text: t, .. } if t.trim() == text => Some((page + 1, pt(origin.y), pt(bounds.x))),
            _ => None,
        })
    })
}

#[test]
fn word_16_floating_tables_stand_at_their_anchor_and_the_lines_go_around_them() {
    let product = Product::new();
    if !product.layout_fonts {
        eprintln!("skipped: Times New Roman is not installed");
        return;
    }
    let page = r#"w:vertAnchor="page" w:horzAnchor="margin""#;
    // name, paragraphs before, tblpPr, width, Word lines (text, baseline, x).
    type AnchorCase<'a> = (&'a str, usize, String, u32, &'a [(&'a str, f64, f64)]);
    let cases: [AnchorCase<'_>; 7] = [
        ("page_y", 1, format!(r#"{page} w:tblpY="2880""#), 9360, &[("A1", 83.18, 72.0), ("B1", 96.98, 72.0), ("B4", 138.38, 72.0), ("B5", 198.5, 72.0), ("r1", 155.66, 77.3)]),
        ("margin_y", 1, r#"w:vertAnchor="margin" w:horzAnchor="margin" w:tblpY="1440""#.to_string(), 9360, &[("B4", 138.38, 72.0), ("B5", 198.5, 72.0), ("r1", 155.66, 77.3)]),
        ("text_y", 1, r#"w:vertAnchor="text" w:horzAnchor="margin" w:tblpY="1032""#.to_string(), 9360, &[("B3", 124.58, 72.0), ("B4", 192.02, 72.0), ("r1", 149.06, 77.3)]),
        ("text_y_first", 0, r#"w:vertAnchor="text" w:horzAnchor="margin" w:tblpY="1032""#.to_string(), 9360, &[("B1", 83.18, 72.0), ("B4", 178.22, 72.0), ("r1", 135.26, 77.3)]),
        ("page_y_dist", 1, format!(r#"{page} w:tblpY="2880" w:topFromText="288" w:bottomFromText="288""#), 9360, &[("B3", 124.58, 72.0), ("B4", 212.9, 72.0)]),
        // The lines before the table that meet it move below it; "A1" above it stays.
        ("page_y_over_part", 3, format!(r#"{page} w:tblpY="1800""#), 9360, &[("A1", 83.18, 72.0), ("A2", 144.5, 72.0), ("A3", 158.3, 72.0), ("r2", 115.94, 77.3)]),
        // Beside a narrow table.
        ("page_y_narrow", 1, format!(r#"{page} w:tblpY="2880" w:leftFromText="180" w:rightFromText="180""#), 4500, &[("B4", 138.38, 72.0), ("B5", 152.18, 306.55), ("B8", 193.58, 306.55), ("B9", 207.38, 72.0)]),
    ];
    let mut failures = Vec::new();
    let mut over_part = None;
    for (name, before, tblp, width, word) in &cases {
        let assets = Assets::default();
        let artifact = product.open(&document(*before, Some(tblp), *width), &assets).unwrap();
        let scene = product.layout(&artifact, &assets).unwrap();
        for &(text, baseline, x) in *word {
            match line(&scene, text) {
                Some((1, y, px)) if (y - baseline).abs() <= 0.5 && (px - x).abs() <= 0.6 => {}
                got => failures.push(format!("{name} {text}: Word page 1 at {baseline}, x {x}; product {got:?}")),
            }
        }
        if *name == "page_y_over_part" {
            over_part = Some(scene);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // A click in a cell of the floating table lands on its text.
    let scene = over_part.unwrap();
    let at = Point { x: 80 * EMU_PER_PT, y: 112 * EMU_PER_PT };
    let hit = designllm_render::hit_test(&scene.pages[0], at).unwrap().expect("the click in cell r2 is hit");
    let r2 = scene.pages[0]
        .primitives
        .iter()
        .find_map(|p| match p {
            Primitive::Text { node_id, text, .. } if text.trim() == "r2" => Some(node_id.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(hit.node_id, r2, "the click lands in r2's paragraph: {hit:?}");
    assert!(hit.position.is_some(), "the click gives a text position: {hit:?}");
}

/// The cases of `floating_table_edits`: name, paragraphs before, `w:tblpPr`, width.
fn edit_cases() -> Vec<(&'static str, usize, String, u32, &'static str)> {
    let page = r#"w:vertAnchor="page" w:horzAnchor="margin""#;
    vec![
        ("inline", 1, String::new(), 9360, ""),
        ("over", 3, format!(r#"{page} w:tblpY="1800""#), 9360, ""),
        ("text", 1, r#"w:vertAnchor="text" w:horzAnchor="margin" w:tblpY="1032""#.to_string(), 9360, ""),
        ("narrow", 1, format!(r#"{page} w:tblpY="2880" w:leftFromText="180" w:rightFromText="180""#), 4500, ""),
        ("ko_over", 3, format!(r#"{page} w:tblpY="1800""#), 9360, KO),
        ("ko_text", 1, r#"w:vertAnchor="text" w:horzAnchor="margin" w:tblpY="1032""#.to_string(), 9360, KO),
        ("ko_narrow", 1, format!(r#"{page} w:tblpY="2880" w:leftFromText="180" w:rightFromText="180""#), 4500, KO),
    ]
}

/// The Hangul face of a Korean form.
const KO: &str = r#" w:eastAsia="맑은 고딕""#;

const GROW_LATIN: &str = " the applicant writes a long answer that runs past the width of the cell onto more lines so that the table grows";
const GROW: &str = " 신청인이 적는 긴 글이 칸 폭을 넘어 여러 줄로 이어지면 표가 아래로 커지고 표 뒤의 글도 그만큼 내려간다";

/// The edits of a cell of a floating table (record 422): typing at the end of r2, typing that wraps r2 onto more lines, and Enter
/// at the end of r2 followed by typing in the new paragraph. Returns (edit name, operations) for the document `artifact`.
fn cell_edits(artifact: &designllm_contracts::Artifact) -> Vec<(&'static str, Vec<designllm_contracts::Operation>)> {
    use designllm_contracts::{FlowBlock, Operation, TextRange};
    let document = crate::engine::document_of(artifact).unwrap();
    let r2 = document.sections[0]
        .blocks
        .iter()
        .find_map(|b| match b {
            FlowBlock::Table(t) => t.rows.iter().flatten().flat_map(|c| &c.blocks).find_map(|b| match b {
                FlowBlock::Paragraph(p) if p.runs.iter().map(|r| r.text.as_str()).collect::<String>() == "r2" => Some(p.id.clone()),
                _ => None,
            }),
            _ => None,
        })
        .expect("r2 in the table");
    let at_end = |text: &str| Operation::ReplaceText { range: TextRange { paragraph_id: r2.clone(), start: 2, end: 2 }, text: text.into() };
    let new_id = designllm_contracts::new_id();
    vec![
        ("type", vec![at_end("가나다")]),
        ("grow", vec![at_end(GROW)]),
        ("typel", vec![at_end("abc")]),
        ("growl", vec![at_end(GROW_LATIN)]),
        (
            "enter",
            vec![
                Operation::SplitParagraph { paragraph_id: r2.clone(), offset: 2, new_paragraph_id: new_id.clone() },
                Operation::ReplaceText { range: TextRange { paragraph_id: new_id, start: 0, end: 0 }, text: "새 줄".into() },
            ],
        ),
    ]
}

/// Writes the floating-table cell edits for Word (record 422): `<case>_<edit>.docx` (the saved file) and `<case>_<edit>.json` (the
/// product's lines of the edited document and of the saved file reopened). `DLT_FLOAT_EDIT_OUT` names the folder.
#[test]
#[ignore = "writes floating-table edits for tests/word-oracle/float_table_cases.py pdf; needs DLT_FLOAT_EDIT_OUT"]
fn floating_table_edits() {
    use designllm_contracts::{EngineAdapter, EngineContext};
    let Some(out) = std::env::var_os("DLT_FLOAT_EDIT_OUT") else { return };
    let out = std::path::PathBuf::from(out);
    std::fs::create_dir_all(&out).unwrap();
    let product = Product::new();
    for (case, before, tblp, width, east_asia) in edit_cases() {
        let assets = Assets::default();
        let artifact = product.open(&document_with(before, (!tblp.is_empty()).then_some(tblp.as_str()), width, east_asia), &assets).unwrap();
        for (edit, ops) in cell_edits(&artifact) {
            let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
            let edited = DocxEngine.prepare_change(&artifact, &ops, &ctx).map_err(|e| e.message).unwrap().artifact;
            let scene = product.layout(&edited, &assets).unwrap();
            let bytes = product.save(&edited, &assets).unwrap();
            let again = Assets::default();
            let reopened = product.open(&bytes, &again).unwrap();
            let scene2 = product.layout(&reopened, &again).unwrap();
            let name = format!("{case}_{edit}");
            std::fs::write(out.join(format!("{name}.docx")), &bytes).unwrap();
            let record = serde_json::json!({ "page_items": crate::created_docs::page_items(&scene), "reopened": crate::created_docs::page_items(&scene2) });
            std::fs::write(out.join(format!("{name}.json")), serde_json::to_string(&record).unwrap()).unwrap();
        }
    }
}

#[test]
fn word_16_lays_out_a_floating_table_after_its_cells_are_edited_and_its_saved_file_keeps_the_tblppr() {
    use designllm_contracts::{EngineAdapter, EngineContext};
    // Word 16 drew the product's saved files (float_table_cases.py pdf, record 422) and opened them without repairing them.
    // case, edit, Word lines (text, baseline, x).
    type EditCase<'a> = (&'a str, &'a str, &'a [(&'a str, f64, f64)]);
    let expected: [EditCase<'_>; 4] = [
        // The table grows by two lines: the lines before it that meet it and those after it go lower.
        ("ko_over", "grow", &[("A1", 83.18, 72.0), ("A2", 172.22, 72.0), ("B1", 199.82, 72.0), ("B12", 351.65, 72.0), ("r3", 157.94, 77.3)]),
        // Enter adds a paragraph to the cell of a table placed from its place in the flow.
        ("ko_text", "enter", &[("B3", 124.58, 72.0), ("B4", 212.78, 72.0), ("새 줄", 181.46, 77.3), ("r3", 198.38, 77.3)]),
        // Hangul typed into a cell of a narrow table, the lines beside it.
        ("ko_narrow", "type", &[("B5", 152.18, 306.55), ("B8", 193.58, 306.55), ("B9", 207.38, 72.0), ("r3", 191.18, 77.3)]),
        // The taller narrow table keeps more lines beside it.
        ("ko_narrow", "grow", &[("B11", 235.01, 306.55), ("B12", 248.81, 72.0), ("r3", 232.73, 77.3)]),
    ];
    let product = Product::new();
    if !product.layout_fonts {
        eprintln!("skipped: Times New Roman or Malgun Gothic is not installed");
        return;
    }
    let mut failures = Vec::new();
    for (case, edit, word) in expected {
        let (_, before, tblp, width, east_asia) = edit_cases().into_iter().find(|c| c.0 == case).unwrap();
        let assets = Assets::default();
        let artifact = product.open(&document_with(before, Some(&tblp), width, east_asia), &assets).unwrap();
        let ops = cell_edits(&artifact).into_iter().find(|(name, _)| *name == edit).unwrap().1;
        let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
        let edited = DocxEngine.prepare_change(&artifact, &ops, &ctx).map_err(|e| e.message).unwrap().artifact;
        let scene = product.layout(&edited, &assets).unwrap();
        for &(text, baseline, x) in word {
            match line(&scene, text) {
                Some((1, y, px)) if (y - baseline).abs() <= 0.5 && (px - x).abs() <= 0.6 => {}
                got => failures.push(format!("{case} {edit} {text}: Word page 1 at {baseline}, x {x}; product {got:?}")),
            }
        }
        // The saved file keeps the table's `w:tblpPr` as it was, and reopens to the same layout.
        let bytes = product.save(&edited, &assets).unwrap();
        let xml = String::from_utf8(Package::open(&bytes).unwrap().part("word/document.xml").unwrap().to_vec()).unwrap();
        let kept = format!("<w:tblpPr {tblp}/>");
        if xml.matches(&kept).count() != 1 {
            failures.push(format!("{case} {edit}: the saved file lost {kept}"));
        }
        let again = Assets::default();
        let reopened = product.layout(&product.open(&bytes, &again).unwrap(), &again).unwrap();
        // Without the node ids, which a reopened file gives anew.
        let lines = |scene: &RenderScene| -> Vec<Vec<serde_json::Value>> {
            crate::created_docs::page_items(scene).into_iter().flatten().map(|mut item| {
                item.as_array_mut().unwrap().remove(3);
                item
            }).map(|item| item.as_array().unwrap().clone()).collect()
        };
        if lines(&reopened) != lines(&scene) {
            failures.push(format!("{case} {edit}: the reopened file lays out otherwise"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
