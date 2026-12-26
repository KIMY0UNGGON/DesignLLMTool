//! Word 16 measurements of DOCX line and table-row layout as unit expectations: the values of
//! docs/office/word-layout-model.jsonl (measured by tests/word-oracle/layout_model_cases.py, Word 16.0 build 10417).
//!
//! Every expected value is Word's PDF baseline in pt, copied from the recorded line. The documents are the ones the
//! script builds (A4, 1 in margins, no paragraph spacing unless the case says so).
//!
//! A test that the product does not pass yet carries `#[ignore = "step N"]`, where N is the step of
//! docs/office/word-layout-model.md §8 that removes the ignore. Pitch checks compare the distance between lines of one
//! paragraph, so they do not depend on where the baseline sits in the line; baseline checks compare absolute values.
//! Without Times New Roman and Malgun Gothic the product's layout is not the one Word measured, and the checks return early.
use std::collections::BTreeMap;

use designllm_contracts::{Primitive, Rect, RenderProfile, RenderScene, EMU_PER_PT};
use designllm_package::Package;

use crate::word_axes::{Assets, Product};

mod nts_composite;

/// Tolerance of a line measurement (pt). Word's PDF baselines are read to 0.01 pt; the model's residuals are below 0.02.
const TOL: f64 = 0.05;
/// Tolerance of a table row measurement (pt). Word's table tails vary by about 0.1 pt between cases.
const TOL_TABLE: f64 = 0.1;
/// Allowed difference of a line-to-line distance per line between the two lines (pt).
const TOL_PER_LINE: f64 = 0.01;
const TNR: &str = "Times New Roman";
const CALIBRI: &str = "Calibri";
const XML_HEAD: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
const SAMPLE: &str = "sample line text";

// ---------------------------------------------------------------- the documents of the script

fn half(pt: u32) -> u32 {
    pt * 2
}

/// A run of `text` in `font` at `size` pt. `position` is `w:position` in half-points (raise when positive).
fn run(font: &str, size: u32, text: &str, position: Option<i32>) -> String {
    let pos = position.map(|p| format!(r#"<w:position w:val="{p}"/>"#)).unwrap_or_default();
    let sz = half(size);
    format!(
        r#"<w:r><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:eastAsia="{font}" w:cs="{font}"/>{pos}<w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/></w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#
    )
}

const LINE_BREAK: &str = "<w:r><w:br/></w:r>";

/// A paragraph with the given spacing attributes and runs.
fn paragraph(spacing: &str, runs: &str) -> String {
    format!("<w:p><w:pPr><w:spacing {spacing}/></w:pPr>{runs}</w:p>")
}

/// One paragraph of `lines` lines joined by line breaks, each line a run list.
fn lines_paragraph(rule: &str, line: u32, lines: &[String]) -> String {
    let runs = lines.join(LINE_BREAK);
    paragraph(&format!(r#"w:before="0" w:after="0" w:line="{line}" w:lineRule="{rule}""#), &runs)
}

/// The DOCX package for one document body, with the document defaults the script writes (TNR or Calibri, `size` pt, single
/// spacing, no paragraph spacing) and its settings (compatibility mode 15).
fn package(body: &str, font: &str, size: u32) -> Vec<u8> {
    package_styled(body, font, size, "")
}

/// [`package`] with the styles `styles_extra` after the script's own (`styles_xml(..., extra)`).
fn package_styled(body: &str, font: &str, size: u32, styles_extra: &str) -> Vec<u8> {
    package_compat(body, font, size, styles_extra, Some(15))
}

/// [`package_styled`] whose settings part gives the compatibility mode `compat` (the script's `settings_xml`); `None` writes no
/// settings part.
fn package_compat(body: &str, font: &str, size: u32, styles_extra: &str, compat: Option<u32>) -> Vec<u8> {
    let sect = r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>"#;
    let document = format!("{XML_HEAD}<w:document {W}><w:body>{body}{sect}</w:body></w:document>");
    let sz = half(size);
    let styles = format!(
        r#"{XML_HEAD}<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:eastAsia="{font}" w:cs="{font}"/><w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/><w:lang w:val="en-US" w:eastAsia="ko-KR"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>{styles_extra}</w:styles>"#
    );
    let (settings_type, settings_rel) = match compat {
        Some(_) => (
            r#"<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>"#,
            r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>"#,
        ),
        None => ("", ""),
    };
    let mut parts: Vec<(&str, String)> = vec![
        ("[Content_Types].xml", format!(r#"{XML_HEAD}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>{settings_type}</Types>"#)),
        ("_rels/.rels", format!(r#"{XML_HEAD}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#)),
        ("word/_rels/document.xml.rels", format!(r#"{XML_HEAD}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>{settings_rel}</Relationships>"#)),
        ("word/document.xml", document),
        ("word/styles.xml", styles),
    ];
    if let Some(mode) = compat {
        let settings = format!(
            r#"{XML_HEAD}<w:settings {W}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="{mode}"/></w:compat></w:settings>"#
        );
        parts.push(("word/settings.xml", settings));
    }
    let mut package = Package::new();
    for (name, xml) in parts {
        package.set_part(name, xml.into_bytes()).unwrap();
    }
    package.encode().unwrap()
}

/// The 40-line paragraph of the LINE and POS families: line `i` reads `L{i:03} sample line text`. `extra` adds runs to
/// line 21 (POS), `None` for the plain paragraph.
fn forty_lines(font: &str, size: u32, rule: &str, line: u32, extra: Option<String>) -> Vec<u8> {
    let lines: Vec<String> = (1..=40)
        .map(|i| {
            let mut runs = run(font, size, &format!("L{i:03} {SAMPLE}"), None);
            if i == 21 {
                if let Some(extra) = &extra {
                    runs.push_str(extra);
                }
            }
            runs
        })
        .collect();
    package(&lines_paragraph(rule, line, &lines), font, size)
}

/// Table rows of the TROW2 family: a paragraph `B001` with 160 twips after it, eight one-cell rows `R{r:02}C1`, and the
/// paragraph `AFTER`. The cell top and bottom margins are `top` and `bottom` twips; the rows follow `trpr`; no borders.
fn table_rows(top: u32, bottom: u32, trpr: &str) -> Vec<u8> {
    let cell = |text: &str| paragraph(r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#, &run(TNR, 12, &format!("{text} {SAMPLE}"), None));
    let nil = ["top", "left", "bottom", "right", "insideH", "insideV"].map(|e| format!(r#"<w:{e} w:val="nil"/>"#)).concat();
    let rows: String = (1..=8)
        .map(|r| format!(r#"<w:tr>{trpr}<w:tc><w:tcPr><w:tcW w:w="9000" w:type="dxa"/></w:tcPr>{}</w:tc></w:tr>"#, cell(&format!("R{r:02}C1"))))
        .collect();
    let table = format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="9000" w:type="dxa"/><w:tblInd w:w="0" w:type="dxa"/><w:tblBorders>{nil}</w:tblBorders><w:tblLayout w:type="fixed"/><w:tblCellMar><w:top w:w="{top}" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="{bottom}" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid><w:gridCol w:w="9000"/></w:tblGrid>{rows}</w:tbl>"#
    );
    let before = paragraph(r#"w:before="0" w:after="160" w:line="240" w:lineRule="auto""#, &run(TNR, 12, "B001 before the table", None));
    let after = paragraph(r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#, &run(TNR, 12, "AFTER line", None));
    package(&format!("{before}{table}{after}"), TNR, 12)
}

// ---------------------------------------------------------------- reading Word's positions from the product

/// The product's line baselines (pt) on each page: the first word of each text primitive maps to (page, baseline). The
/// first primitive of a word is used. `None` when the fonts the measurement used are not installed.
fn product_baselines(bytes: &[u8]) -> Option<BTreeMap<String, (u32, f64)>> {
    let scene = product_scene(bytes)?;
    let mut out = BTreeMap::new();
    for (index, page) in scene.pages.iter().enumerate() {
        for primitive in &page.primitives {
            if let Primitive::Text { text, origin, .. } = primitive {
                if let Some(word) = text.split_whitespace().next() {
                    out.entry(word.to_owned()).or_insert((index as u32 + 1, origin.y as f64 / EMU_PER_PT as f64));
                }
            }
        }
    }
    Some(out)
}

/// The product's scene of a document, `None` when the fonts the measurement used are not installed. Every clip in it meets
/// its node: each primitive of a clipped node on the page overlaps the clip (record 199, risk 1: a node drawn outside its cell
/// under the same id would vanish). A text line beside the clip, level with it, is the cell's own line that its indent moved
/// out of the cell, and Word hides it too (`ind/cell2/L-720`: the last line, x 191.45 to 216.41 pt, has no ink). A node of a text
/// box's text (`{anchor run}#text#n`) may lie wholly below its clip: Word clips the box's whole text to the box and hides what
/// lies below it (`tbx/small`, record 207).
fn product_scene(bytes: &[u8]) -> Option<RenderScene> {
    let product = Product::new();
    if !product.layout_fonts {
        eprintln!("layout_model_tests: Times New Roman and Malgun Gothic are not installed; the check is skipped");
        return None;
    }
    let assets = Assets::default();
    let artifact = product.open(bytes, &assets).expect("the product opens the measured document");
    let scene = product.layout(&artifact, &assets).expect("the product lays out the measured document");
    for page in &scene.pages {
        for clip in &page.node_clips {
            let in_text_box = clip.node_id.contains("#text#");
            let boxes: Vec<(Rect, bool)> = page
                .primitives
                .iter()
                .filter_map(|p| node_box(p, &clip.node_id).map(|b| (b, matches!(p, Primitive::Text { .. }))))
                .collect();
            assert!(!boxes.is_empty(), "clip of {} on {}: the page has no primitive of the node", clip.node_id, page.id);
            for (b, text) in boxes {
                let level = b.y < clip.rect.y + clip.rect.height && clip.rect.y < b.y + b.height;
                let meets = level && b.x < clip.rect.x + clip.rect.width && clip.rect.x < b.x + b.width;
                let below_box = in_text_box && b.y >= clip.rect.y + clip.rect.height;
                assert!(meets || (text && level) || below_box, "clip {:?} of {} misses its primitive {b:?}", clip.rect, clip.node_id);
            }
        }
    }
    Some(scene)
}

/// The box of a primitive of node `id`.
fn node_box(primitive: &Primitive, id: &str) -> Option<Rect> {
    match primitive {
        Primitive::Text { node_id, bounds, .. } | Primitive::Shape { node_id, bounds, .. } | Primitive::Image { node_id, bounds, .. } | Primitive::Path { node_id, bounds, .. } if node_id.as_str() == id => Some(*bounds),
        Primitive::Line { node_id, from, to, .. } if node_id.as_str() == id => Some(Rect { x: from.x.min(to.x), y: from.y.min(to.y), width: (from.x - to.x).abs().max(1), height: (from.y - to.y).abs().max(1) }),
        _ => None,
    }
}

/// The clips (page EMU) of the node of the first text primitive whose first word is `word`.
fn clips_of(scene: &RenderScene, word: &str) -> Vec<Rect> {
    for page in &scene.pages {
        let node = page.primitives.iter().find_map(|p| match p {
            Primitive::Text { node_id, text, .. } if text.split_whitespace().next() == Some(word) => Some(node_id),
            _ => None,
        });
        if let Some(node) = node {
            return page.node_clips.iter().filter(|c| &c.node_id == node).map(|c| c.rect).collect();
        }
    }
    panic!("the product has no line starting with {word}")
}

/// EMU in pt.
fn pt(emu: i64) -> f64 {
    emu as f64 / EMU_PER_PT as f64
}

/// Each word's baseline (pt) and page, against Word's: the distance from the first word to every other word must match.
/// `word` lists (first word, page, Word's baseline pt); the first entry is the reference. Between two lines `Lnnn` the
/// tolerance is at least `TOL_PER_LINE` for each line between them, since Word's pitch carries a residual of about 0.007 pt
/// per line (word-layout-model.md §5).
fn check_relative(bytes: &[u8], word: &[(&str, u32, f64)], tol: f64) {
    let Some(got) = product_baselines(bytes) else { return };
    let (reference, _, word_reference) = word[0];
    let product_reference = got.get(reference).unwrap_or_else(|| panic!("the product has no line starting with {reference}")).1;
    for &(key, page, value) in &word[1..] {
        let (product_page, product_y) = *got.get(key).unwrap_or_else(|| panic!("the product has no line starting with {key}"));
        assert_eq!(product_page, page, "{key}: page (Word {page}, product {product_page})");
        let (product_d, word_d) = (product_y - product_reference, value - word_reference);
        let allowed = match (line_number(reference), line_number(key)) {
            (Some(a), Some(b)) => tol.max(TOL_PER_LINE * f64::from(a.abs_diff(b))),
            _ => tol,
        };
        assert!((product_d - word_d).abs() <= allowed, "{key} - {reference}: product {product_d:.2} pt, Word {word_d:.2} pt");
    }
}

/// `n` of a line word `Lnnn`.
fn line_number(word: &str) -> Option<u32> {
    word.strip_prefix('L')?.parse().ok()
}

/// The baseline of one word on its page, against Word's (absolute, pt).
fn check_absolute(bytes: &[u8], key: &str, page: u32, value: f64, tol: f64) {
    let Some(got) = product_baselines(bytes) else { return };
    let (product_page, product_y) = *got.get(key).unwrap_or_else(|| panic!("the product has no line starting with {key}"));
    assert_eq!(product_page, page, "{key}: page");
    assert!((product_y - value).abs() <= tol, "{key}: product baseline {product_y:.2} pt, Word {value:.2} pt");
}

// ---------------------------------------------------------------- LINE: 40 lines of TNR 12 pt, Word 16

/// A LINE case: the rule and value of `w:line`, and Word's (page, baseline) of L001 (`first`), the baseline of L002
/// (`second`) and of L040 (`last`).
struct LineCase {
    rule: &'static str,
    line: u32,
    first: (u32, f64),
    second: f64,
    last: (u32, f64),
}

/// `line/tnr12/<rule>/c15` in docs/office/word-layout-model.jsonl.
const LINE_TNR12: [LineCase; 10] = [
    LineCase { rule: "auto", line: 240, first: (1, 83.16), second: 96.98, last: (1, 621.43) },
    LineCase { rule: "auto", line: 276, first: (1, 83.16), second: 99.02, last: (1, 702.1) },
    LineCase { rule: "auto", line: 360, first: (1, 83.16), second: 103.82, last: (2, 186.62) },
    LineCase { rule: "auto", line: 480, first: (1, 83.16), second: 110.78, last: (2, 469.63) },
    LineCase { rule: "exact", line: 300, first: (1, 84.0), second: 99.02, last: (1, 669.1) },
    LineCase { rule: "exact", line: 480, first: (1, 91.22), second: 115.22, last: (2, 331.25) },
    LineCase { rule: "exact", line: 200, first: (1, 80.04), second: 90.02, last: (1, 470.11) },
    LineCase { rule: "atLeast", line: 300, first: (1, 84.36), second: 99.38, last: (1, 669.46) },
    LineCase { rule: "atLeast", line: 480, first: (1, 93.38), second: 117.38, last: (2, 333.41) },
    LineCase { rule: "atLeast", line: 200, first: (1, 83.16), second: 96.98, last: (1, 621.43) },
];

/// The pitch of a LINE case: L002 below L001 and L040 below L001 (page and distance).
fn check_line_pitch(case: &LineCase) {
    let bytes = forty_lines(TNR, 12, case.rule, case.line, None);
    let word = [("L001", case.first.0, case.first.1), ("L002", case.first.0, case.second), ("L040", case.last.0, case.last.1)];
    check_relative(&bytes, &word, TOL);
}

/// The first baseline of a LINE case, absolute.
fn check_line_baseline(case: &LineCase) {
    let bytes = forty_lines(TNR, 12, case.rule, case.line, None);
    check_absolute(&bytes, "L001", case.first.0, case.first.1, TOL);
}

macro_rules! line_test {
    ($(#[$attr:meta])* $name:ident, $check:ident, $index:expr) => {
        $(#[$attr])*
        #[test]
        fn $name() {
            $check(&LINE_TNR12[$index]);
        }
    };
}

// Pitch: all rules match Word except at-least below the single height (10 pt): Word keeps the single pitch, the product the value.
line_test!(word_16_line_single_pitch, check_line_pitch, 0);
line_test!(word_16_line_multiple_1_15_pitch, check_line_pitch, 1);
line_test!(word_16_line_multiple_1_5_pitch, check_line_pitch, 2);
line_test!(word_16_line_multiple_2_pitch, check_line_pitch, 3);
line_test!(word_16_line_exact_15_pitch, check_line_pitch, 4);
line_test!(word_16_line_exact_24_pitch, check_line_pitch, 5);
line_test!(word_16_line_exact_10_pitch, check_line_pitch, 6);
line_test!(word_16_line_at_least_15_pitch, check_line_pitch, 7);
line_test!(word_16_line_at_least_24_pitch, check_line_pitch, 8);
line_test!(word_16_line_at_least_10_pitch, check_line_pitch, 9);

// Baseline: the DOCX baseline rule (step 3) moves every line, including the single and multiple ones.
line_test!(word_16_line_single_baseline, check_line_baseline, 0);
line_test!(word_16_line_multiple_1_15_baseline, check_line_baseline, 1);
line_test!(word_16_line_multiple_1_5_baseline, check_line_baseline, 2);
line_test!(word_16_line_multiple_2_baseline, check_line_baseline, 3);
line_test!(word_16_line_exact_15_baseline, check_line_baseline, 4);
line_test!(word_16_line_exact_24_baseline, check_line_baseline, 5);
line_test!(word_16_line_exact_10_baseline, check_line_baseline, 6);
line_test!(word_16_line_at_least_15_baseline, check_line_baseline, 7);
line_test!(word_16_line_at_least_24_baseline, check_line_baseline, 8);
line_test!(word_16_line_at_least_10_baseline, check_line_baseline, 9);

// ---------------------------------------------------------------- POS: w:position and large runs on line 21

/// `pos/<font>/<variant>`: Word's baselines of L001, L020, L021, L022 and L040 (pt, page 1 for all of them).
fn check_pos(extra: Option<String>, font: &str, size: u32, values: [f64; 5]) {
    let bytes = forty_lines(font, size, "auto", 240, extra);
    let word = [("L001", 1, values[0]), ("L020", 1, values[1]), ("L021", 1, values[2]), ("L022", 1, values[3]), ("L040", 1, values[4])];
    check_relative(&bytes, &word, TOL);
}

/// `w:position` of 6 pt (12 half-points) raises the run; the line grows above its baseline by 6 pt.
#[test]
fn word_16_position_up_6pt_grows_the_line_above() {
    let up = Some(run(TNR, 12, " up", Some(12)));
    check_pos(up, TNR, 12, [83.16, 345.41, 365.21, 379.01, 627.43]);
}

/// `w:position` of -6 pt lowers the run; the line grows below its baseline, so the next line moves by 6 pt.
#[test]
fn word_16_position_down_6pt_grows_the_line_below() {
    let down = Some(run(TNR, 12, " down", Some(-12)));
    check_pos(down, TNR, 12, [83.16, 345.41, 359.21, 379.01, 627.43]);
}

/// The same 6 pt raise on Calibri 11 pt.
#[test]
fn word_16_position_up_6pt_calibri_11pt() {
    let up = Some(run(CALIBRI, 11, " up", Some(12)));
    check_pos(up, CALIBRI, 11, [82.44, 337.61, 357.05, 370.49, 612.19]);
}

/// A 24 pt run on line 21 (no `w:position`): the line is as tall as its ascent and the 12 pt descent.
#[test]
fn word_16_large_run_line_grows_both_ways() {
    let big = Some(run(TNR, 24, " big", None));
    check_pos(big, TNR, 12, [83.16, 345.41, 370.49, 386.81, 635.23]);
}

// ---------------------------------------------------------------- TROW2: table rows with separate top and bottom margins

/// One TROW2 case: Word's baselines of B001, R01C1, R08C1 and AFTER (pt), for `tblCellMar` top and bottom in twips and the
/// row rule. The checks compare the distances between them, which do not depend on the baseline rule of step 3.
fn check_rows(top: u32, bottom: u32, trpr: &str, word: [f64; 4]) {
    let bytes = table_rows(top, bottom, trpr);
    let [before, first, last, after] = word;
    let word = [("B001", 1, before), ("R01C1", 1, first), ("R08C1", 1, last), ("AFTER", 1, after)];
    check_relative(&bytes, &word, TOL_TABLE);
}

const AUTO: &str = "";
const ATLEAST_600: &str = r#"<w:trPr><w:trHeight w:val="600" w:hRule="atLeast"/></w:trPr>"#;
const EXACT_600: &str = r#"<w:trPr><w:trHeight w:val="600" w:hRule="exact"/></w:trPr>"#;

macro_rules! row_test {
    ($(#[$attr:meta])* $name:ident, $top:expr, $bottom:expr, $trpr:expr, $word:expr) => {
        $(#[$attr])*
        #[test]
        fn $name() {
            check_rows($top, $bottom, $trpr, $word);
        }
    };
}

// Automatic rows: the cell margins add to the content height, so they match Word already.
row_test!(word_16_rows_margin_0_0_auto, 0, 0, AUTO, [83.16, 105.02, 201.62, 215.42]);
row_test!(word_16_rows_margin_top_5pt_auto, 100, 0, AUTO, [83.16, 109.94, 241.58, 255.38]);
row_test!(word_16_rows_margin_bottom_5pt_auto, 0, 100, AUTO, [83.16, 105.02, 236.54, 255.38]);
row_test!(word_16_rows_margin_5_5_auto, 100, 100, AUTO, [83.16, 109.94, 276.65, 295.37]);
// At-least rows (600 twips = 30 pt): the margins are added outside the row value.
row_test!(word_16_rows_margin_0_0_at_least_30pt, 0, 0, ATLEAST_600, [83.16, 105.02, 315.05, 345.05]);
row_test!(word_16_rows_margin_top_5pt_at_least_30pt, 100, 0, ATLEAST_600, [83.16, 109.94, 355.01, 385.01]);
row_test!(word_16_rows_margin_bottom_5pt_at_least_30pt, 0, 100, ATLEAST_600, [83.16, 105.02, 349.97, 385.01]);
row_test!(word_16_rows_margin_5_5_at_least_30pt, 100, 100, ATLEAST_600, [83.16, 109.94, 390.05, 424.97]);
// Exact rows (30 pt): the top margin is inside the row value.
row_test!(word_16_rows_margin_0_0_exact_30pt, 0, 0, EXACT_600, [83.16, 105.02, 315.05, 345.05]);
row_test!(word_16_rows_margin_top_5pt_exact_30pt, 100, 0, EXACT_600, [83.16, 109.94, 319.97, 345.05]);
row_test!(word_16_rows_margin_bottom_5pt_exact_30pt, 0, 100, EXACT_600, [83.16, 105.02, 349.97, 385.01]);
row_test!(word_16_rows_margin_5_5_exact_30pt, 100, 100, EXACT_600, [83.16, 109.94, 355.01, 385.01]);

// ---------------------------------------------------------------- TROW: border edges of different widths

/// `tblBorders` of the TROW family (`border_xml` of the script): `tb4` top and bottom 0.5 pt, `ih4` inside horizontal 0.5 pt,
/// `allN` every edge N/8 pt; the other edges nil.
fn border_xml(mode: &str) -> String {
    let names = ["top", "left", "bottom", "right", "insideH", "insideV"];
    let size = |name: &str| match mode {
        "tb4" => matches!(name, "top" | "bottom").then_some(4),
        "ih4" => (name == "insideH").then_some(4),
        _ => mode.strip_prefix("all").and_then(|n| n.parse::<u32>().ok()),
    };
    let edges: String = names
        .iter()
        .map(|name| match size(name) {
            Some(sz) => format!(r#"<w:{name} w:val="single" w:sz="{sz}" w:space="0" w:color="auto"/>"#),
            None => format!(r#"<w:{name} w:val="nil"/>"#),
        })
        .collect();
    format!("<w:tblBorders>{edges}</w:tblBorders>")
}

/// The TROW document: `B001` with 160 twips after it, a table of 20 rows of two cells `R{r:02}C1` and `R{r:02}C2` (4500 twips
/// each) with the borders `mode`, top and bottom cell margins `margin` twips and the rows `trpr`, then `AFTER`.
fn trow_rows(mode: &str, margin: u32, trpr: &str) -> Vec<u8> {
    let cell = |text: String| {
        let p = paragraph(r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#, &run(TNR, 12, &format!("{text} {SAMPLE}"), None));
        format!(r#"<w:tc><w:tcPr><w:tcW w:w="4500" w:type="dxa"/></w:tcPr>{p}</w:tc>"#)
    };
    let rows: String = (1..=20).map(|r| format!("<w:tr>{trpr}{}{}</w:tr>", cell(format!("R{r:02}C1")), cell(format!("R{r:02}C2")))).collect();
    let borders = border_xml(mode);
    let table = format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="9000" w:type="dxa"/><w:tblInd w:w="0" w:type="dxa"/>{borders}<w:tblLayout w:type="fixed"/><w:tblCellMar><w:top w:w="{margin}" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="{margin}" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid><w:gridCol w:w="4500"/><w:gridCol w:w="4500"/></w:tblGrid>{rows}</w:tbl>"#
    );
    let before = paragraph(r#"w:before="0" w:after="160" w:line="240" w:lineRule="auto""#, &run(TNR, 12, "B001 before the table", None));
    let after = paragraph(r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#, &run(TNR, 12, "AFTER line", None));
    package(&format!("{before}{table}{after}"), TNR, 12)
}

/// `trow/la/<mode>/mar<margin>/<rule>`: Word's baselines of B001, R01C1, R20C1 and AFTER (pt, page 1). R01C1 is checked against
/// B001 (the table top); R20C1 and AFTER against R01C1, with `TOL_PER_LINE` for each of the 19 rows between them, as Word's row
/// pitch carries a residual of a few thousandths of a point per row (word-layout-model.md §5, TROW pitch).
fn check_trow(mode: &str, margin: u32, trpr: &str, word: [f64; 4]) {
    let bytes = trow_rows(mode, margin, trpr);
    let [before, first, last, after] = word;
    check_relative(&bytes, &[("B001", 1, before), ("R01C1", 1, first)], TOL_TABLE);
    check_relative(&bytes, &[("R01C1", 1, first), ("R20C1", 1, last), ("AFTER", 1, after)], TOL_TABLE.max(19.0 * TOL_PER_LINE));
}

macro_rules! trow_test {
    ($name:ident, $mode:expr, $margin:expr, $trpr:expr, $word:expr) => {
        #[test]
        fn $name() {
            check_trow($mode, $margin, $trpr, $word);
        }
    };
}

// The top edge lies above the first row, the inside edge between the rows, the bottom edge below the last row.
trow_test!(word_16_trow_top_bottom_border_auto, "tb4", 0, AUTO, [83.16, 105.5, 367.73, 382.01]);
trow_test!(word_16_trow_inside_border_auto, "ih4", 0, AUTO, [83.16, 105.02, 376.73, 390.53]);
trow_test!(word_16_trow_inside_border_at_least_30pt, "ih4", 0, ATLEAST_600, [83.16, 105.02, 684.58, 714.58]);
trow_test!(word_16_trow_all_1pt_margin_5pt_auto, "all8", 100, AUTO, [83.16, 111.02, 582.19, 601.99]);
// An exact row holds the line above it: the first row is 30 pt from the table top whatever its top edge, and the rows after it
// start 30 pt apart. The text sits below the line above its row.
trow_test!(word_16_trow_top_bottom_border_exact_30pt, "tb4", 0, EXACT_600, [83.16, 105.5, 675.1, 705.58]);
trow_test!(word_16_trow_inside_border_exact_30pt, "ih4", 0, EXACT_600, [83.16, 105.02, 675.58, 705.1]);
trow_test!(word_16_trow_all_border_exact_30pt, "all4", 0, EXACT_600, [83.16, 105.5, 675.58, 705.58]);

// ---------------------------------------------------------------- EXACT, EXACT2: content taller than an exact row

/// The EXACT documents (`fam_exact2`, `fam_exact3` of the script), the table at the top of the page: row 1 exact `v` pt with
/// `lines` one-line paragraphs `E01L{j:03}` (shaded), row 2 exact 30 pt and empty, row 3 automatic `R03C1`, then `AFTER`. One
/// 9000-twip column, cell margins 0, every border edge 0.5 pt (`bordered`) or nil.
fn exact_rows(v: u32, lines: u32, bordered: bool) -> Vec<u8> {
    let line = |text: &str| paragraph(r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#, &run(TNR, 12, text, None));
    let exact = |v: u32| format!(r#"<w:trPr><w:trHeight w:val="{}" w:hRule="exact"/></w:trPr>"#, v * 20);
    let shade = r#"<w:shd w:val="clear" w:color="auto" w:fill="E0E0E0"/>"#;
    let first: String = (1..=lines).map(|j| line(&format!("E01L{j:03} exact row"))).collect();
    let rows = [(exact(v), first, shade), (exact(30), "<w:p/>".to_owned(), ""), (String::new(), line("R03C1 after"), "")];
    let rows: String = rows
        .iter()
        .map(|(trpr, paras, shd)| format!(r#"<w:tr>{trpr}<w:tc><w:tcPr><w:tcW w:w="9000" w:type="dxa"/>{shd}</w:tcPr>{paras}</w:tc></w:tr>"#))
        .collect();
    let borders = border_xml(if bordered { "all4" } else { "none" });
    let table = format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="9000" w:type="dxa"/><w:tblInd w:w="0" w:type="dxa"/>{borders}<w:tblLayout w:type="fixed"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid><w:gridCol w:w="9000"/></w:tblGrid>{rows}</w:tbl>"#
    );
    package(&format!("{table}{}", line("AFTER line")), TNR, 12)
}

/// An EXACT case: Word's baselines (first word, pt, page 1) relative to the first. Word writes every line of the row and clips
/// the cell (§4.2 clip): the lines `clipped` reach below the row's height and are clipped at the row top (72 pt, the table
/// at the top of the page) + `v`.
fn check_exact(v: u32, lines: u32, bordered: bool, word: &[(&str, u32, f64)], clipped: &[&str]) {
    let bytes = exact_rows(v, lines, bordered);
    check_relative(&bytes, word, TOL_TABLE);
    let Some(scene) = product_scene(&bytes) else { return };
    for key in clipped {
        let clips = clips_of(&scene, key);
        assert_eq!(clips.len(), 1, "{key}: one clip, the product has {clips:?}");
        let bottom = pt(clips[0].y + clips[0].height);
        assert!((bottom - (72.0 + f64::from(v))).abs() <= TOL_TABLE, "{key}: the clip ends at {bottom:.2} pt, Word at the row top + {v}");
    }
}

/// `exact/k1/b0`: one line in a 30 pt row; the next rows start 30 pt below.
#[test]
fn word_16_exact_30pt_one_line() {
    check_exact(30, 1, false, &[("E01L001", 1, 83.16), ("R03C1", 1, 143.18), ("AFTER", 1, 156.98)], &[]);
}

/// `exact/k3/b0`: the third line's baseline (38.78 pt below the row top) is below 30 pt. Word writes the line and clips it at
/// 30 pt (3rd measurement: `val/exact/V30/k3/top` has the line, §4.2 clip; round 2 read it as missing through PyMuPDF's
/// TEXT_CLIP). Its baseline is the one of `exact2/V40/k3`, whose first row holds the same lines.
#[test]
fn word_16_exact_30pt_third_line_drawn_and_clipped() {
    let word = [("E01L001", 1, 83.16), ("E01L002", 1, 96.98), ("E01L003", 1, 110.78), ("R03C1", 1, 143.18), ("AFTER", 1, 156.98)];
    check_exact(30, 3, false, &word, &["E01L003"]);
}

/// `exact/k3/b4`: the same with 0.5 pt borders; the rows keep their 30 pt and the third line is clipped at the row top + 30.
#[test]
fn word_16_exact_30pt_third_line_drawn_and_clipped_bordered() {
    let word = [("E01L001", 1, 83.64), ("E01L002", 1, 97.46), ("R03C1", 1, 143.66), ("AFTER", 1, 157.94)];
    check_exact(30, 3, true, &word, &["E01L003"]);
}

/// `exact2/V26/k2`: the second line's baseline (24.98 pt) is within 26 pt, so it is printed; the row stays 26 pt
/// (R03C1 = 26 + 30 + 11.2 below the table top). Its descent box reaches below 26 pt, so it is clipped there.
#[test]
fn word_16_exact_26pt_second_line_printed() {
    let word = [("E01L001", 1, 83.16), ("E01L002", 1, 96.98), ("R03C1", 1, 139.22), ("AFTER", 1, 153.02)];
    check_exact(26, 2, false, &word, &["E01L002"]);
}

/// `exact2/V40/k3`: the third line (baseline 38.78 pt) is within 40 pt, so it is printed.
#[test]
fn word_16_exact_40pt_third_line_printed() {
    let word = [("E01L001", 1, 83.16), ("E01L002", 1, 96.98), ("E01L003", 1, 110.78), ("R03C1", 1, 153.14), ("AFTER", 1, 166.94)];
    check_exact(40, 3, false, &word, &["E01L003"]);
}

// ---------------------------------------------------------------- 3rd measurement: STYLE, TCB, PREX, TSTY (word-layout-model-3.jsonl)

/// A border edge of the script's `bedge`: None is nil, `Some((val, sz))` a line of type `val` and `w:sz` `sz`, automatic colour.
type Edge = Option<(&'static str, u32)>;

fn single(sz: u32) -> Edge {
    Some(("single", sz))
}

/// The border element `tag` with the edges `edges` names, in the script's order (`borders3`).
fn borders3(tag: &str, edges: &[(&str, Edge)]) -> String {
    let body: String = ["top", "left", "bottom", "right", "insideH", "insideV"]
        .iter()
        .filter_map(|name| edges.iter().find(|(n, _)| n == name))
        .map(|(name, spec)| match spec {
            None => format!(r#"<w:{name} w:val="nil"/>"#),
            Some((val, sz)) => format!(r#"<w:{name} w:val="{val}" w:sz="{sz}" w:space="0" w:color="auto"/>"#),
        })
        .collect();
    format!("<w:{tag}>{body}</w:{tag}>")
}

/// The table edges of the script's `hedges`: top, insideH and bottom as given, the vertical edges nil.
fn hedges(top: Edge, inside_h: Edge, bottom: Edge) -> Vec<(&'static str, Edge)> {
    vec![("top", top), ("left", None), ("bottom", bottom), ("right", None), ("insideH", inside_h), ("insideV", None)]
}

/// A cell of the script's `tc3`: its paragraphs, its `w:tcBorders` edges (none written when empty) and the cell properties `pr`
/// written after them (shading, `w:tcMar`, `w:vAlign`, in the script's order).
struct Cell3 {
    paras: String,
    borders: Vec<(&'static str, Edge)>,
    pr: String,
}

impl Cell3 {
    fn new(paras: String) -> Self {
        Cell3 { paras, borders: Vec::new(), pr: String::new() }
    }
}

/// A row of the script's `table3`: its `w:trPr`, its `w:tblPrEx` edges (none written when empty) and its cells.
struct Row3 {
    trpr: String,
    prex: Vec<(&'static str, Edge)>,
    cells: Vec<Cell3>,
}

/// A one-line paragraph of TNR 12 pt with no spacing (the script's `para`).
fn line_para(text: &str) -> String {
    paragraph(r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#, &run(TNR, 12, text, None))
}

/// `n` rows of one-line cells `R{r:02}C{c} sample line text` (the script's `rows_table`).
fn rows3(n: usize, trpr: &str, cols: usize) -> Vec<Row3> {
    (1..=n)
        .map(|r| Row3 {
            trpr: trpr.to_owned(),
            prex: Vec::new(),
            cells: (1..=cols).map(|c| Cell3::new(line_para(&format!("R{r:02}C{c} {SAMPLE}")))).collect(),
        })
        .collect()
}

/// The script's `table3`: fixed layout, cell margins 0 top and bottom and 108 twips on the sides, the table edges `edges`, the
/// table style `style` and the `w:tblLook` element `look`.
fn table3(rows: &[Row3], widths: &[u32], edges: &[(&str, Edge)], style: Option<&str>, look: &str) -> String {
    let style = style.map(|s| format!(r#"<w:tblStyle w:val="{s}"/>"#)).unwrap_or_default();
    let total: u32 = widths.iter().sum();
    let borders = borders3("tblBorders", edges);
    let grid: String = widths.iter().map(|w| format!(r#"<w:gridCol w:w="{w}"/>"#)).collect();
    let body: String = rows
        .iter()
        .map(|row| {
            let prex = if row.prex.is_empty() { String::new() } else { format!("<w:tblPrEx>{}</w:tblPrEx>", borders3("tblBorders", &row.prex)) };
            let cells: String = widths
                .iter()
                .zip(&row.cells)
                .map(|(w, cell)| {
                    let borders = if cell.borders.is_empty() { String::new() } else { borders3("tcBorders", &cell.borders) };
                    let paras = if cell.paras.is_empty() { "<w:p/>" } else { cell.paras.as_str() };
                    format!(r#"<w:tc><w:tcPr><w:tcW w:w="{w}" w:type="dxa"/>{borders}{}</w:tcPr>{paras}</w:tc>"#, cell.pr)
                })
                .collect();
            format!("<w:tr>{prex}{}{cells}</w:tr>", row.trpr)
        })
        .collect();
    format!(
        r#"<w:tbl><w:tblPr>{style}<w:tblW w:w="{total}" w:type="dxa"/><w:tblInd w:w="0" w:type="dxa"/>{borders}<w:tblLayout w:type="fixed"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar>{look}</w:tblPr><w:tblGrid>{grid}</w:tblGrid>{body}</w:tbl>"#
    )
}

/// The script's `framed`: `B001` with 160 twips after it, the table, and `AFTER`; `styles` added to the styles part.
fn framed(table: &str, styles: &str) -> Vec<u8> {
    let before = paragraph(r#"w:before="0" w:after="160" w:line="240" w:lineRule="auto""#, &run(TNR, 12, "B001 before the table", None));
    package_styled(&format!("{before}{table}{}", line_para("AFTER line")), TNR, 12, styles)
}

/// A framed table of the third measurement: Word's baseline of R01C1 against B001 (83.16 pt, the table top), and of the words
/// `rest` (page 1) against R01C1.
fn check_table3(bytes: &[u8], first: f64, rest: &[(&str, f64)]) {
    check_relative(bytes, &[("B001", 1, 83.16), ("R01C1", 1, first)], TOL_TABLE);
    let mut word = vec![("R01C1", 1, first)];
    word.extend(rest.iter().map(|&(key, value)| (key, 1, value)));
    check_relative(bytes, &word, TOL_TABLE);
}

// STYLE (§4.2 line width by type): six one-column rows, every horizontal edge of type `val` and `w:sz` `sz`.

/// `style/<val>/sz<sz>/<rule>`.
fn style3(val: &'static str, sz: u32, trpr: &str) -> Vec<u8> {
    let spec = Some((val, sz));
    framed(&table3(&rows3(6, trpr, 1), &[9000], &hedges(spec, spec, spec), None, ""), "")
}

/// A double line takes three widths in the row layout: 4.5 pt at sz12 (R01C1 − B001 26.30, R06C1 − R01C1 91.56, AFTER − R06C1 18.24).
#[test]
fn word_16_border_double_sz12_auto() {
    check_table3(&style3("double", 12, AUTO), 109.46, &[("R06C1", 201.02), ("AFTER", 219.26)]);
}

/// Double at sz4: 1.5 pt (23.30, 76.56, 15.24).
#[test]
fn word_16_border_double_sz4_auto() {
    check_table3(&style3("double", 4, AUTO), 106.46, &[("R06C1", 183.02), ("AFTER", 198.26)]);
}

/// thinThickSmallGap takes the width and 1.5 pt: 2.0 pt at sz4 (23.78, 79.08, 15.72).
#[test]
fn word_16_border_thin_thick_small_gap_sz4_auto() {
    check_table3(&style3("thinThickSmallGap", 4, AUTO), 106.94, &[("R06C1", 186.02), ("AFTER", 201.74)]);
}

/// thinThickSmallGap at sz12: 3.0 pt (24.86, 84.00, 16.80).
#[test]
fn word_16_border_thin_thick_small_gap_sz12_auto() {
    check_table3(&style3("thinThickSmallGap", 12, AUTO), 108.02, &[("R06C1", 192.02), ("AFTER", 208.82)]);
}

/// Exact 30 pt rows with double sz12 lines: the rows stay 30 pt apart, AFTER − R06C1 30.03.
#[test]
fn word_16_border_double_sz12_exact_30pt() {
    check_table3(&style3("double", 12, EXACT_600), 109.46, &[("R02C1", 139.46), ("R06C1", 259.46), ("AFTER", 289.49)]);
}

// TCB (§4.2 cell borders): four rows of two 4500-twip cells, table top and bottom sz4, the cell borders `cells` ((row, column)
// from 1, edges).

/// `tcb/<variant>/<rule>`.
fn tcb3(inside_h: Edge, cells: &[((usize, usize), &[(&'static str, Edge)])], trpr: &str) -> Vec<u8> {
    let mut rows = rows3(4, trpr, 2);
    for &((r, c), edges) in cells {
        rows[r - 1].cells[c - 1].borders = edges.to_vec();
    }
    framed(&table3(&rows, &[4500, 4500], &hedges(single(4), inside_h, single(4)), None, ""), "")
}

const R2C1_B24: &[((usize, usize), &[(&str, Edge)])] = &[((2, 1), &[("bottom", Some(("single", 24)))])];

/// One cell's sz24 bottom moves both columns: the boundary takes its widest column (C2 has the same baselines as C1).
#[test]
fn word_16_cell_border_r2c1_bottom_24_auto() {
    let word = [("R02C1", 119.78), ("R03C1", 136.58), ("R04C1", 150.86), ("AFTER", 165.14), ("R01C2", 105.5), ("R02C2", 119.78), ("R03C2", 136.58), ("R04C2", 150.86)];
    check_table3(&tcb3(single(4), R2C1_B24, AUTO), 105.5, &word);
}

/// The same in exact 30 pt rows: 30.00, 32.52, 27.48.
#[test]
fn word_16_cell_border_r2c1_bottom_24_exact_30pt() {
    let word = [("R02C1", 135.5), ("R03C1", 168.02), ("R04C1", 195.5), ("AFTER", 225.5), ("R03C2", 168.02)];
    check_table3(&tcb3(single(4), R2C1_B24, EXACT_600), 105.5, &word);
}

/// A nil cell bottom is 0 against the table's sz4 insideH, which stays: 14.28 three times.
#[test]
fn word_16_cell_border_r2c1_bottom_nil_auto() {
    let nil: &[((usize, usize), &[(&str, Edge)])] = &[((2, 1), &[("bottom", None)])];
    check_table3(&tcb3(single(4), nil, AUTO), 105.5, &[("R02C1", 119.78), ("R03C1", 134.06), ("R04C1", 148.34), ("AFTER", 162.62)]);
}

/// The first row's cell tops replace the table's top edge: R01C1 108.02 (21.86 + 3.0).
#[test]
fn word_16_cell_border_r1_top_24_auto() {
    let top: &[((usize, usize), &[(&str, Edge)])] = &[((1, 1), &[("top", Some(("single", 24)))]), ((1, 2), &[("top", Some(("single", 24)))])];
    check_table3(&tcb3(single(4), top, AUTO), 108.02, &[("R02C1", 122.3), ("AFTER", 165.14)]);
}

// PREX (§4.2 row exceptions): four one-column rows, every horizontal table edge sz4, row 3 carrying `w:tblPrEx` edges.

/// `prex/<variant>/<rule>`.
fn prex3(edges: &[(&'static str, Edge)], trpr: &str) -> Vec<u8> {
    let mut rows = rows3(4, trpr, 1);
    rows[2].prex = edges.to_vec();
    framed(&table3(&rows, &[9000], &hedges(single(4), single(4), single(4)), None, ""), "")
}

const PREX_ALL24: &[(&str, Edge)] = &[("top", Some(("single", 24))), ("bottom", Some(("single", 24))), ("insideH", Some(("single", 24)))];

/// The exception's insideH lies on both boundaries of its row: 14.28, 16.80, 16.80.
#[test]
fn word_16_row_exception_all_24_auto() {
    check_table3(&prex3(PREX_ALL24, AUTO), 105.5, &[("R02C1", 119.78), ("R03C1", 136.58), ("R04C1", 153.38), ("AFTER", 167.66)]);
}

/// The same in exact 30 pt rows.
#[test]
fn word_16_row_exception_all_24_exact_30pt() {
    check_table3(&prex3(PREX_ALL24, EXACT_600), 105.5, &[("R02C1", 135.5), ("R03C1", 168.02), ("R04C1", 198.02), ("AFTER", 225.5)]);
}

/// An exception's top edge does nothing in a middle row.
#[test]
fn word_16_row_exception_top_24_auto() {
    let top: &[(&str, Edge)] = &[("top", Some(("single", 24)))];
    check_table3(&prex3(top, AUTO), 105.5, &[("R02C1", 119.78), ("R03C1", 134.06), ("R04C1", 148.34), ("AFTER", 162.62)]);
}

// TSTY (§4.2 row properties of a table style): table style T3 based on TableNormal, all table edges nil.

const LOOK_ON: &str = r#"<w:tblLook w:val="0020" w:firstRow="1" w:lastRow="0" w:firstColumn="0" w:lastColumn="0" w:noHBand="1" w:noVBand="1"/>"#;
const LOOK_OFF: &str = r#"<w:tblLook w:val="0600" w:firstRow="0" w:lastRow="0" w:firstColumn="0" w:lastColumn="0" w:noHBand="1" w:noVBand="1"/>"#;
const FIRST_ROW_EXACT_600: &str = r#"<w:tblStylePr w:type="firstRow"><w:trPr><w:trHeight w:val="600" w:hRule="exact"/></w:trPr></w:tblStylePr>"#;

/// The script's `tstyle`: the table style T3 with the row properties `trpr` and the conditional formats `cond`.
fn tstyle(trpr: &str, cond: &str) -> String {
    format!(r#"<w:style w:type="table" w:styleId="T3"><w:name w:val="T3"/><w:basedOn w:val="TableNormal"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/></w:tblPr>{trpr}{cond}</w:style>"#)
}

/// `tsty/<variant>` of six one-line rows; row 2 has the row properties `own` (empty for none).
fn tsty3(style: &str, look: &str, own: &str) -> Vec<u8> {
    let mut rows = rows3(6, AUTO, 1);
    rows[1].trpr = own.to_owned();
    let nil = hedges(None, None, None);
    framed(&table3(&rows, &[9000], &nil, Some("T3"), look), style)
}

const TSTY_SINGLE: [(&str, f64); 3] = [("R02C1", 118.82), ("R06C1", 174.02), ("AFTER", 187.82)];

/// The style's exact row height is not used: the rows stay 13.80 apart.
#[test]
fn word_16_table_style_exact_height_not_used() {
    check_table3(&tsty3(&tstyle(EXACT_600, ""), LOOK_OFF, ""), 105.02, &TSTY_SINGLE);
}

/// The style's at-least row height is not used either.
#[test]
fn word_16_table_style_at_least_height_not_used() {
    check_table3(&tsty3(&tstyle(ATLEAST_600, ""), LOOK_OFF, ""), 105.02, &TSTY_SINGLE);
}

/// The firstRow height of the style applies to the first row when the table look turns the first row on: R02C1 − R01C1 30.00.
#[test]
fn word_16_table_style_first_row_height_on() {
    let word = [("R02C1", 135.02), ("R03C1", 148.82), ("R06C1", 190.22), ("AFTER", 204.02)];
    check_table3(&tsty3(&tstyle("", FIRST_ROW_EXACT_600), LOOK_ON, ""), 105.02, &word);
}

/// With the first row look off, the firstRow height is not used.
#[test]
fn word_16_table_style_first_row_height_off() {
    check_table3(&tsty3(&tstyle("", FIRST_ROW_EXACT_600), LOOK_OFF, ""), 105.02, &TSTY_SINGLE);
}

/// A row's own at-least 20 pt height applies over the style's exact one: R03C1 − R02C1 19.92.
#[test]
fn word_16_table_style_own_row_height_wins() {
    let own = r#"<w:trPr><w:trHeight w:val="400" w:hRule="atLeast"/></w:trPr>"#;
    check_table3(&tsty3(&tstyle(EXACT_600, ""), LOOK_OFF, own), 105.02, &[("R02C1", 118.82), ("R03C1", 138.74), ("AFTER", 193.94)]);
}

/// `tsty/cant_style`, `tsty/cant_none`: a 600 pt exact filler line, then a table of a 60-line row and the row `R02C1 after`.
fn tsty_cant(style: &str) -> Vec<u8> {
    let filler = paragraph(r#"w:before="0" w:after="0" w:line="12000" w:lineRule="exact""#, &run(TNR, 12, "filler", None));
    let tall = Row3 {
        trpr: String::new(),
        prex: Vec::new(),
        cells: vec![Cell3::new((1..=60).map(|k| line_para(&format!("R01L{k:03} body {SAMPLE}"))).collect())],
    };
    let after = Row3 { trpr: String::new(), prex: Vec::new(), cells: vec![Cell3::new(line_para("R02C1 after"))] };
    let table = table3(&[tall, after], &[9000], &hedges(None, None, None), Some("T3"), LOOK_OFF);
    package_styled(&format!("{filler}{table}{}", line_para("AFTER line")), TNR, 12, style)
}

/// The style's cantSplit applies to every row: the 60-line row does not start in the 26 pt left on page 1; it starts at the top of
/// page 2 and continues on page 3.
#[test]
fn word_16_table_style_cant_split() {
    let bytes = tsty_cant(&tstyle("<w:trPr><w:cantSplit/></w:trPr>", ""));
    check_absolute(&bytes, "R01L001", 2, 83.16, TOL_TABLE);
    check_absolute(&bytes, "R02C1", 3, 221.18, TOL_TABLE);
}

/// Without the style's cantSplit the row starts on page 1.
#[test]
fn word_16_table_style_without_cant_split() {
    check_absolute(&tsty_cant(&tstyle("", "")), "R01L001", 1, 683.26, TOL_TABLE);
}

/// The style's tblHeader makes every row a header row: the 80-row table starts at the top of page 2 and its first row does not
/// repeat on page 3 (§4.3 (b)): a header block taller than the page body starts at a page top (step 6 (c)).
#[test]
fn word_16_table_style_header_rows() {
    let bytes = framed(&table3(&rows3(80, AUTO, 1), &[9000], &hedges(None, None, None), Some("T3"), LOOK_OFF), &tstyle("<w:trPr><w:tblHeader/></w:trPr>", ""));
    check_absolute(&bytes, "R01C1", 2, 83.16, TOL_TABLE);
    check_absolute(&bytes, "R80C1", 3, 483.43, TOL_TABLE);
}

// MAR (§4.2 cell margins per cell): four rows of two 4500-twip cells, all table edges nil; cell 1 and cell 2 have the `w:tcMar`
// top and bottom margins (twips) `c1` and `c2`.

/// The script's `w:tcMar` of one cell (top and bottom, twips).
fn tc_mar((top, bottom): (u32, u32)) -> String {
    format!(r#"<w:tcMar><w:top w:w="{top}" w:type="dxa"/><w:bottom w:w="{bottom}" w:type="dxa"/></w:tcMar>"#)
}

/// `mar/<variant>/<rule>`.
fn mar3(c1: (u32, u32), c2: (u32, u32), trpr: &str) -> Vec<u8> {
    let mut rows = rows3(4, trpr, 2);
    for row in &mut rows {
        row.cells[0].pr = tc_mar(c1);
        row.cells[1].pr = tc_mar(c2);
    }
    framed(&table3(&rows, &[4500, 4500], &hedges(None, None, None), None, ""), "")
}

/// The row's top margin is the largest of its cells: both cells' first baselines sit 10 pt lower (lead 31.82 = 21.86 + 9.96).
#[test]
fn word_16_cell_margins_top_0_and_200_auto() {
    let word = [("R01C2", 114.98), ("R02C1", 138.74), ("R02C2", 138.74), ("R04C1", 186.38), ("AFTER", 200.18)];
    check_table3(&mar3((0, 0), (200, 0), AUTO), 114.98, &word);
}

/// Cell 1 top 10 pt, cell 2 bottom 10 pt: the row takes both, H + 10 + 10.
#[test]
fn word_16_cell_margins_top_200_bottom_200_auto() {
    let word = [("R01C2", 114.98), ("R02C1", 148.82), ("R04C1", 216.38), ("R04C2", 216.38), ("AFTER", 240.14)];
    check_table3(&mar3((200, 0), (0, 200), AUTO), 114.98, &word);
}

/// Exact 30 pt rows: the rows are V + the largest bottom margin apart (39.96).
#[test]
fn word_16_cell_margins_bottom_0_and_200_exact_30pt() {
    let word = [("R02C1", 144.98), ("R03C1", 184.94), ("R04C1", 225.02), ("AFTER", 264.98)];
    check_table3(&mar3((0, 0), (0, 200), EXACT_600), 105.02, &word);
}

/// Exact 30 pt rows with the largest top margin 10 pt: the rows stay 30 pt apart, the tail is V − max t (20.04).
#[test]
fn word_16_cell_margins_top_0_and_200_exact_30pt() {
    let word = [("R01C2", 114.98), ("R02C1", 144.98), ("R03C1", 174.98), ("R04C1", 204.98), ("AFTER", 225.02)];
    check_table3(&mar3((0, 0), (200, 0), EXACT_600), 114.98, &word);
}

/// A side that neither the cell nor the table of a file gives comes from the table style (record 265, `M_*` of
/// tests/word-oracle/table_cell_widow_cases.py): the cell's padding and the first margin, which places the table, both read it.
#[test]
fn a_files_table_takes_the_missing_cell_margins_from_its_table_style() {
    use designllm_contracts::{CellPadding, FlowBlock};
    const TWIP: i64 = 635;
    let sides = |top: i64, right: i64, bottom: i64, left: i64| CellPadding { top: Some(top * TWIP), right: Some(right * TWIP), bottom: Some(bottom * TWIP), left: Some(left * TWIP) };
    let mar = |name: &str, inner: &str| format!("<w:{name}>{inner}</w:{name}>");
    let side = |name: &str, w: u32| format!(r#"<w:{name} w:w="{w}" w:type="dxa"/>"#);
    let style = |inner: String| format!(r#"<w:style w:type="table" w:styleId="T3"><w:name w:val="Grid 300"/><w:tblPr>{}</w:tblPr></w:style>"#, mar("tblCellMar", &inner));
    let wide = style(side("left", 300) + &side("right", 300));
    let tall = style(side("top", 200) + &side("bottom", 200));
    let (named, none) = (r#"<w:tblStyle w:val="T3"/>"#, "");
    for (case, styles, tblpr, tcpr, want) in [
        ("M_normal108", none, none.to_string(), String::new(), sides(0, 108, 0, 108)),
        ("M_explicit300_normal108", wide.as_str(), named.to_string(), String::new(), sides(0, 300, 0, 300)),
        ("M_explicit_tb200", tall.as_str(), named.to_string(), String::new(), sides(200, 0, 200, 0)),
        ("the table's own left", wide.as_str(), named.to_string() + &mar("tblCellMar", &side("left", 50)), String::new(), sides(0, 300, 0, 50)),
        ("the cell's own left", wide.as_str(), named.to_string(), mar("tcMar", &side("left", 70)), sides(0, 300, 0, 70)),
    ] {
        let table = format!("<w:tbl><w:tblPr>{tblpr}</w:tblPr><w:tblGrid><w:gridCol w:w=\"9000\"/></w:tblGrid><w:tr><w:tc><w:tcPr>{tcpr}</w:tcPr>{}</w:tc></w:tr></w:tbl>", line_para("R01C1"));
        let bytes = package_styled(&(table + &line_para("AFTER")), TNR, 12, styles);
        let document = crate::verify::read_written(&bytes).unwrap().document;
        let table = document.sections.iter().flat_map(|s| &s.blocks).find_map(|b| if let FlowBlock::Table(t) = b { Some(t) } else { None }).expect(case);
        assert_eq!(table.rows[0][0].padding, want, "{case}");
        let package = Package::open(&bytes).unwrap();
        let tree = crate::tree::Tree::parse(package.part("word/document.xml").unwrap()).unwrap();
        let node = tree.root().descendants().find(|n| crate::tree::is_w(*n, "tbl")).unwrap();
        let styles = crate::styles::StyleTable::parse(Some(package.part("word/styles.xml").unwrap())).unwrap();
        assert_eq!(Some(crate::table_rows::table_frame(node, &styles).first_margin), want.left, "{case}");
    }
}

// PGB (§4.2 page boundary): a filler line of `d` pt (exact) leaving `r` pt on page 1, then a table of three one-column rows, all
// edges nil: `R01C1 first row`, the shaded test row of `rule` V pt with k one-line paragraphs `P02L{j:03}`, and `R03C1 after`.

/// The ink text of the third measurement's pixel cases (`INK_TEXT`).
const INK_TEXT: &str = "gypsy jpq";

/// `pgb/<rule>/V<V>/...`: `filler` is the filler line in twips (0 for none), `lines` the test row's paragraphs.
fn pgb3(rule: &str, v: u32, lines: u32, filler: u32) -> Vec<u8> {
    let shade = r#"<w:shd w:val="clear" w:color="auto" w:fill="E0E0E0"/>"#;
    let row = |trpr: String, cell: Cell3| Row3 { trpr, prex: Vec::new(), cells: vec![cell] };
    let mut test = Cell3::new((1..=lines).map(|j| line_para(&format!("P02L{j:03} {INK_TEXT}"))).collect());
    test.pr = shade.to_owned();
    let trpr = format!(r#"<w:trPr><w:trHeight w:val="{}" w:hRule="{rule}"/></w:trPr>"#, v * 20);
    let rows = [row(String::new(), Cell3::new(line_para("R01C1 first row"))), row(trpr, test), row(String::new(), Cell3::new(line_para("R03C1 after")))];
    let filler = if filler > 0 {
        paragraph(&format!(r#"w:before="0" w:after="0" w:line="{filler}" w:lineRule="exact""#), &run(TNR, 12, "filler", None))
    } else {
        String::new()
    };
    let table = table3(&rows, &[9000], &hedges(None, None, None), None, "");
    package(&format!("{filler}{table}{}", line_para("AFTER line")), TNR, 12)
}

/// An exact 100 pt row with 90 pt left on page 1 is not split: it starts at the top of page 2.
#[test]
fn word_16_page_boundary_exact_100pt_room_90() {
    let bytes = pgb3("exact", 100, 7, 11_882);
    check_absolute(&bytes, "P02L001", 2, 83.16, TOL_TABLE);
    check_absolute(&bytes, "R03C1", 2, 183.14, TOL_TABLE);
}

/// With 110 pt left the exact 100 pt row stays on page 1; the next row starts page 2.
#[test]
fn word_16_page_boundary_exact_100pt_room_110() {
    let bytes = pgb3("exact", 100, 7, 11_482);
    check_relative(&bytes, &[("R01C1", 1, 657.34), ("P02L001", 1, 671.14)], TOL_TABLE);
    check_absolute(&bytes, "R03C1", 2, 83.16, TOL_TABLE);
}

/// An at-least 300 pt row whose 21 lines (289.8 pt) are within it moves whole like an exact row: 150 pt left on page 1.
#[test]
fn word_16_page_boundary_at_least_300pt_room_150() {
    let bytes = pgb3("atLeast", 300, 21, 10_682);
    check_absolute(&bytes, "P02L001", 2, 83.16, TOL_TABLE);
    check_absolute(&bytes, "R03C1", 2, 383.21, TOL_TABLE);
}

/// An exact 750 pt row, taller than the page body (697.9 pt), is not split: it starts at the top of page 2 and its 54 lines all
/// stay there, below the body into the bottom margin; the next row starts page 3.
#[test]
fn word_16_page_boundary_exact_750pt_taller_than_the_body() {
    let bytes = pgb3("exact", 750, 54, 0);
    let Some(got) = product_baselines(&bytes) else { return };
    for j in 1..=54 {
        let key = format!("P02L{j:03}");
        let page = got.get(&key).unwrap_or_else(|| panic!("the product has no line starting with {key}")).0;
        assert_eq!(page, 2, "{key}: page (Word 2, product {page})");
    }
    check_absolute(&bytes, "P02L001", 2, 83.16, TOL_TABLE);
    check_absolute(&bytes, "P02L054", 2, 814.54, TOL_TABLE);
    check_absolute(&bytes, "R03C1", 3, 83.16, TOL_TABLE);
    // The row is placed whole past the page body, and the layout says so.
    let (product, assets) = (Product::new(), Assets::default());
    let scene = product.layout(&product.open(&bytes, &assets).unwrap(), &assets).unwrap();
    assert!(scene.diagnostics.iter().any(|d| d.code == "content_overflow"), "no content_overflow diagnostic for the 750 pt exact row");
}

// VAL (§4.2 vertical alignment, no code change expected): an empty exact 30 pt row, the shaded test row (`rule` V pt, k one-line
// paragraphs `V02L{j:03}`, `w:vAlign`), an empty exact 30 pt row and `R04C1 after`; cell margins 0, all edges nil.

/// `val/<rule>/V<V>/k<k>/<valign>` (the script's `pixel_rows`).
fn val3(rule: &str, v: u32, lines: u32, valign: &str) -> Vec<u8> {
    let row = |trpr: &str, cell: Cell3| Row3 { trpr: trpr.to_owned(), prex: Vec::new(), cells: vec![cell] };
    let mut test = Cell3::new((1..=lines).map(|j| line_para(&format!("V02L{j:03} {INK_TEXT}"))).collect());
    test.pr = format!(r#"<w:shd w:val="clear" w:color="auto" w:fill="E0E0E0"/><w:vAlign w:val="{valign}"/>"#);
    let trpr = format!(r#"<w:trPr><w:trHeight w:val="{}" w:hRule="{rule}"/></w:trPr>"#, v * 20);
    let rows = [row(EXACT_600, Cell3::new(String::new())), row(&trpr, test), row(EXACT_600, Cell3::new(String::new())), row(AUTO, Cell3::new(line_para("R04C1 after")))];
    let table = table3(&rows, &[9000], &hedges(None, None, None), None, "");
    package(&format!("{table}{}", line_para("AFTER line")), TNR, 12)
}

/// One line in an exact 30 pt row: top, centred ((V − content) / 2 lower) and at the bottom (V − content lower).
#[test]
fn word_16_valign_exact_30pt_one_line() {
    for (valign, word) in [("top", 113.18), ("center", 121.22), ("bottom", 129.38)] {
        let bytes = val3("exact", 30, 1, valign);
        check_absolute(&bytes, "V02L001", 1, word, TOL_TABLE);
        check_absolute(&bytes, "R04C1", 1, 173.18, TOL_TABLE);
    }
}

/// Three lines (41.4 pt) in an exact 30 pt row: centre and bottom keep the content at the top.
#[test]
fn word_16_valign_exact_30pt_content_taller() {
    for valign in ["center", "bottom"] {
        check_absolute(&val3("exact", 30, 3, valign), "V02L001", 1, 113.18, TOL_TABLE);
    }
}

// CLIP, CLIPX (§4.2 clip, step 5b (f), record 199 S3): Word writes every line of a cell and clips the cell's content to its box,
// x from column edge to column edge, y from the row top + the line above + the top margin to the row top + V (exact rows) or
// the end of the content (automatic rows). The product gives the nodes that reach outside the box a clip (`node_clips`).

/// Tolerance of a column edge (pt). Word draws a 9000-twip column from 72.024 to 522.124 pt (its shading and its clip), 0.10 pt
/// wider than the 450 pt the product's column has; that is the table's width, not the clip.
const TOL_COLUMN: f64 = 0.15;

/// A clip (page EMU) against Word's PDF clip box `[x0, y0, x1, y1]` (pt).
fn check_clip(key: &str, clips: &[Rect], word: [f64; 4]) {
    assert_eq!(clips.len(), 1, "{key}: one clip, the product has {clips:?}");
    let c = clips[0];
    let got = [pt(c.x), pt(c.y), pt(c.x + c.width), pt(c.y + c.height)];
    for (side, (g, w)) in ["x0", "y0", "x1", "y1"].iter().zip(got.iter().zip(word)) {
        let tol = if side.starts_with('x') { TOL_COLUMN } else { TOL_TABLE };
        assert!((g - w).abs() <= tol, "{key}: clip {side} {g:.2} pt, Word {w:.2} pt (product {got:?})");
    }
}

/// `clip/<font>/d<delta>/t0b0` for TNR 12 (the script's `fam_clip3`): an exact row of `twips` holding the shaded lines
/// `E01L001` and `E01L002` (`INK_TEXT`), an exact 30 pt empty row and `R04C1 after`; cell margins 0, all edges nil.
fn clip3(twips: u32) -> Vec<u8> {
    let row = |trpr: String, cell: Cell3| Row3 { trpr, prex: Vec::new(), cells: vec![cell] };
    let mut test = Cell3::new((1..=2).map(|j| line_para(&format!("E01L{j:03} {INK_TEXT}"))).collect());
    test.pr = r#"<w:shd w:val="clear" w:color="auto" w:fill="E0E0E0"/>"#.to_owned();
    let trpr = format!(r#"<w:trPr><w:trHeight w:val="{twips}" w:hRule="exact"/></w:trPr>"#);
    let rows = [row(trpr, test), row(EXACT_600.to_owned(), Cell3::new(String::new())), row(AUTO.to_owned(), Cell3::new(line_para("R04C1 after")))];
    let table = table3(&rows, &[9000], &hedges(None, None, None), None, "");
    package(&format!("{table}{}", line_para("AFTER line")), TNR, 12)
}

/// `val/exact/V30/k3/top`: the third line (baseline 38.76 pt below the row top, below V) is written, and clipped at the row
/// top + 30 (Word's clip box 72.02, 102.02, 522.12, 132.02). Step 5 hid it.
#[test]
fn word_16_clip_exact_30pt_third_line_is_written() {
    let bytes = val3("exact", 30, 3, "top");
    check_absolute(&bytes, "V02L003", 1, 140.78, TOL_TABLE);
    let Some(scene) = product_scene(&bytes) else { return };
    check_clip("V02L003", &clips_of(&scene, "V02L003"), [72.02, 102.02, 522.12, 132.02]);
}

/// `clip/tnr12/d-5.00/t0b0`: V 19.95 pt is above line 2's baseline (24.98 pt below the row top), and Word still writes the
/// line: its top shows down to V (ink 89.0 to 92.25 pt). Clip box 72.02, 72.0, 522.12, 91.94; line 1 lies inside it.
#[test]
fn word_16_clip_line_with_its_baseline_below_v_is_written() {
    let bytes = clip3(399);
    check_absolute(&bytes, "E01L001", 1, 83.16, TOL_TABLE);
    check_absolute(&bytes, "E01L002", 1, 96.98, TOL_TABLE);
    check_absolute(&bytes, "R04C1", 1, 133.1, TOL_TABLE);
    let Some(scene) = product_scene(&bytes) else { return };
    check_clip("E01L002", &clips_of(&scene, "E01L002"), [72.02, 72.0, 522.12, 91.94]);
    assert!(clips_of(&scene, "E01L001").is_empty(), "E01L001 lies inside the cell and has no clip");
}

/// Record 199 S3, the measured document `exact2/V26/k2`: only line 2 (its descent box below 26 pt) is clipped, at the row top
/// + 26 pt over the cell's column (Word's clip box in `clipx/m1/plain/b0`, the same row: 72.02, 72.0, 522.12, 98.06).
#[test]
fn word_16_clip_exact_26pt_clips_line_2_at_v() {
    let Some(scene) = product_scene(&exact_rows(26, 2, false)) else { return };
    check_clip("E01L002", &clips_of(&scene, "E01L002"), [72.02, 72.0, 522.12, 98.06]);
    assert!(clips_of(&scene, "E01L001").is_empty(), "E01L001 lies inside the cell and has no clip");
    let cell = scene.pages[0].primitives.iter().find_map(|p| match p {
        Primitive::Shape { bounds, style, .. } if style.fill.eq_ignore_ascii_case("#E0E0E0") => Some(*bounds),
        _ => None,
    });
    let cell = cell.expect("the shaded cell of row 1");
    let clip = clips_of(&scene, "E01L002")[0];
    assert!((pt(clip.y + clip.height) - pt(cell.y) - 26.0).abs() <= TOL_TABLE, "the clip ends at the cell top + 26 pt");
}

/// The `DOC_CONTENT_CLIPPED` reports of one opened document (owner decision D2, record 212)
struct Clipped {
    /// The product's scene of the document.
    scene: RenderScene,
    /// The reports in the scene's diagnostics (render_get).
    reports: Vec<designllm_contracts::Diagnostic>,
    /// The reports of `validate` (artifact_validate).
    validated: Vec<designllm_contracts::Diagnostic>,
}

/// [`Clipped`] of a document, `None` when the measurement's fonts are not installed. The scene and `validate` see the same
/// opened artifact, so their node ids agree.
fn clipped_reports(bytes: &[u8]) -> Option<Clipped> {
    use designllm_contracts::{EngineAdapter, EngineContext};
    let product = Product::new();
    if !product.layout_fonts {
        eprintln!("layout_model_tests: Times New Roman and Malgun Gothic are not installed; the check is skipped");
        return None;
    }
    let assets = Assets::default();
    let artifact = product.open(bytes, &assets).expect("the product opens the document");
    let scene = product.layout(&artifact, &assets).expect("the product lays out the document");
    let validated = crate::engine::DocxEngine.validate(&artifact, &EngineContext { assets: &assets, renderer: &product.renderer });
    let of = |list: &[designllm_contracts::Diagnostic]| list.iter().filter(|d| d.code == designllm_quality::DOC_CONTENT_CLIPPED).cloned().collect::<Vec<_>>();
    let reports = of(&scene.diagnostics);
    Some(Clipped { reports, validated: of(&validated), scene })
}

/// A number param of a diagnostic.
fn param(d: &designllm_contracts::Diagnostic, key: &str) -> f64 {
    d.params.get(key).and_then(serde_json::Value::as_f64).unwrap_or_else(|| panic!("{} has no {key}: {:?}", d.code, d.params))
}

/// D2 (record 212), product only: `exact2/V26/k2` cuts line 2 at the row's 26 pt (Word: line 2's box ends at 99.6 pt, the clip at
/// 98.06 pt), so the layout reports the row's cell once, as a non-blocking warning, in the scene and in `validate`: row 1, 1 of 2
/// lines cut, about 1.5 pt below. The flow code is the quality crate's code.
#[test]
fn product_an_exact_row_that_hides_its_text_is_reported_once() {
    assert_eq!(designllm_flow::DOC_CONTENT_CLIPPED, designllm_quality::DOC_CONTENT_CLIPPED);
    let Some(Clipped { scene: product, reports: scene, validated }) = clipped_reports(&exact_rows(26, 2, false)) else { return };
    assert_eq!(scene.len(), 1, "one report for the row's cell: {scene:?}");
    let d = &scene[0];
    assert!(!d.blocking && designllm_quality::severity_of(d) == designllm_quality::QualitySeverity::Warning, "{d:?}");
    assert_eq!((param(d, "row"), param(d, "row_height_pt"), param(d, "lines"), param(d, "cut_lines"), param(d, "hidden_lines")), (1.0, 26.0, 2.0, 1.0, 0.0), "{d:?}");
    let below = param(d, "below_pt");
    assert!((1.0..=2.5).contains(&below), "line 2 reaches {below} pt below the row (Word 99.6 - 98.06 = 1.54 pt)");
    assert!(d.message.contains("exact row height of 26 pt") && d.message.contains("atLeast"), "{}", d.message);
    let cell = d.node_id.as_deref().expect("the report names the cell");
    assert!(product.pages[0].source_map.iter().any(|r| r.node_id == cell && r.logical_range.is_none()), "{cell} is a cell of the page");
    assert_eq!(validated.len(), 1, "validate reports it too: {validated:?}");
    assert_eq!((validated[0].node_id.as_deref(), &validated[0].message), (Some(cell), &d.message));
}

/// D2, product only: rows whose text fits report nothing. Two lines (27.6 pt) fit the 40 pt exact row, and the 26 pt row of
/// one line; the automatic third row never hides anything.
#[test]
fn product_an_exact_row_that_holds_its_text_is_not_reported() {
    for (v, lines) in [(40, 2), (26, 1)] {
        let Some(Clipped { reports, validated, .. }) = clipped_reports(&exact_rows(v, lines, false)) else { return };
        assert!(reports.is_empty() && validated.is_empty(), "V {v} pt, {lines} lines: {reports:?} {validated:?}");
    }
}

/// The dark pixels (luma below 128) of the first page of `scene`, drawn by the product renderer at 288 dpi (4 px per pt) in
/// the page area `region` (pt: x, y, width, height), by pixel row.
fn dark_rows(scene: &RenderScene, region: [f64; 4]) -> Vec<usize> {
    let product = Product::new();
    let mut one = scene.clone();
    one.pages.truncate(1);
    let emu = |v: f64| (v * EMU_PER_PT as f64).round() as i64;
    let area = Rect { x: emu(region[0]), y: emu(region[1]), width: emu(region[2]), height: emu(region[3]) };
    let pixels = product.renderer.raster_region(&one, &RenderProfile { dpi: 288, transparent: false }, Some(area), &Assets::default()).expect("the page draws");
    let width = pixels.width as usize;
    (0..pixels.height as usize)
        .map(|y| {
            (0..width)
                .filter(|x| {
                    let p = &pixels.rgba_premultiplied[(y * width + x) * 4..][..3];
                    0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2]) < 128.0
                })
                .count()
        })
        .collect()
}

/// Record 199 S3, product only (not a Word value): the V 26 pt row of `exact2/V26/k2` with descenders on line 2
/// (`E01L002 gjpqy`, baseline 24.98 pt, TNR descent about 2.6 pt), alone in its table and followed by an empty paragraph. Over
/// the cell's width nothing is dark from one pixel below the row top + V to 3 pt below it, while line 2 above V is. Without
/// the clip the descenders are drawn there. (Until step 5c (b) the product filled the next row's unshaded cell of the measured
/// three-row document with white, which covered them; this one-row table shows a missing clip whatever the next cell paints.)
#[test]
fn product_clip_cuts_descenders_at_v() {
    let line = |text: &str| paragraph(r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#, &run(TNR, 12, text, None));
    let mut cell = Cell3::new(format!("{}{}", line("E01L001 exact row"), line("E01L002 gjpqy")));
    cell.pr = r#"<w:shd w:val="clear" w:color="auto" w:fill="E0E0E0"/>"#.to_owned();
    let row = Row3 { trpr: r#"<w:trPr><w:trHeight w:val="520" w:hRule="exact"/></w:trPr>"#.to_owned(), prex: Vec::new(), cells: vec![cell] };
    let bytes = package(&format!("{}<w:p/>", table3(&[row], &[9000], &hedges(None, None, None), None, "")), TNR, 12);
    let Some(mut scene) = product_scene(&bytes) else { return };
    assert_eq!(clips_of(&scene, "E01L002").len(), 1, "line 2 is clipped");
    // The row top is the page's top margin (72 pt); the area is the cell's column.
    let region = [72.0, 72.0, 450.0, 40.0];
    let rows = dark_rows(&scene, region);
    let below: usize = rows[26 * 4 + 1..29 * 4].iter().sum();
    let line_2: usize = rows[(13.8 * 4.0) as usize..26 * 4].iter().sum();
    assert_eq!(below, 0, "dark pixels below the row top + V");
    assert!(line_2 > 0, "line 2 above V is drawn");
    scene.pages[0].node_clips.clear();
    let unclipped: usize = dark_rows(&scene, region)[26 * 4 + 1..29 * 4].iter().sum();
    assert!(unclipped > 0, "without the clip the descenders reach below V (the check would not see a missing clip)");
}

/// `clipx/m3/negindent/auto` (the script's `fam_clipx3`): a paragraph indented −36 pt in the first cell (150 pt) of an
/// automatic row. Word places its line at x 41.4 pt and shows no ink left of the cell's left edge (72.0 pt). The product starts
/// the line there too (step 5c (a)) and the cell clip cuts what lies left of the cell.
#[test]
fn word_16_clip_negative_indent_shows_no_ink_left_of_the_cell() {
    let neg = format!(
        r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/><w:ind w:left="-720"/></w:pPr>{}</w:p>"#,
        run(TNR, 12, "E01L001 gjpqy gjpqy negative indent", None)
    );
    let mut first = Cell3::new(neg);
    first.pr = r#"<w:shd w:val="clear" w:color="auto" w:fill="E0E0E0"/>"#.to_owned();
    let rows = [
        Row3 { trpr: AUTO.to_owned(), prex: Vec::new(), cells: vec![first, Cell3::new(String::new())] },
        Row3 { trpr: AUTO.to_owned(), prex: Vec::new(), cells: vec![Cell3::new(line_para("R02C1 after")), Cell3::new(String::new())] },
    ];
    let bytes = framed(&table3(&rows, &[3000, 6000], &hedges(None, None, None), None, ""), "");
    let Some(scene) = product_scene(&bytes) else { return };
    let cell = scene.pages[0].primitives.iter().find_map(|p| match p {
        Primitive::Shape { bounds, style, .. } if style.fill.eq_ignore_ascii_case("#E0E0E0") => Some(*bounds),
        _ => None,
    });
    let cell = cell.expect("the shaded cell");
    let left = pt(cell.x);
    assert!((left - 72.02).abs() <= TOL_TABLE, "the cell's left edge {left:.2} pt, Word 72.02 pt");
    let dark: usize = dark_rows(&scene, [0.0, pt(cell.y), left - 0.25, pt(cell.height)]).iter().sum();
    assert_eq!(dark, 0, "dark pixels left of the cell");
    let x = product_line_x(&bytes).expect("the fonts were checked")["E01L001"].1;
    assert!(x < left, "the line starts left of the cell ({x:.2} pt), where the clip cuts it");
    assert_eq!(clips_of(&scene, "E01L001").len(), 1, "the line has the cell's clip");
}

// ---------------------------------------------------------------- 4th measurement: IND (word-layout-model-4.jsonl, §4.6)

/// The paragraph of the script's `ind_para`: TNR 12 pt, no spacing, `w:ind` from `ind` (attribute, twips) and `w:jc` `jc`.
fn ind_para(ind: &[(&str, i32)], jc: Option<&str>, text: &str) -> String {
    let attrs: String = ind.iter().map(|(k, v)| format!(r#" w:{k}="{v}""#)).collect();
    let ind = if attrs.is_empty() { String::new() } else { format!("<w:ind{attrs}/>") };
    let jc = jc.map(|j| format!(r#"<w:jc w:val="{j}"/>"#)).unwrap_or_default();
    format!(r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>{ind}{jc}</w:pPr>{}</w:p>"#, run(TNR, 12, text, None))
}

/// The script's `IND_VARIANTS`: the paragraph of the variant `name`.
fn ind_variant(name: &str) -> String {
    let words: String = (1..=40).map(|k| format!("I{k:03}")).collect::<Vec<_>>().join(" ");
    let three = "I001 I002 I003";
    match name {
        "L-720" => ind_para(&[("left", -720)], None, &words),
        "L-720H360" => ind_para(&[("left", -720), ("hanging", 360)], None, &words),
        "L0H720" => ind_para(&[("left", 0), ("hanging", 720)], None, &words),
        "L-720F360" => ind_para(&[("left", -720), ("firstLine", 360)], None, &words),
        "R-720right" => ind_para(&[("right", -720)], Some("right"), three),
        "R-720both" => ind_para(&[("right", -720)], Some("both"), &words),
        "L-2160" => ind_para(&[("left", -2160)], None, "I001 I002 I003 I004 I005 I006"),
        "L720" => ind_para(&[("left", 720)], None, &words),
        "R720right" => ind_para(&[("right", 720)], Some("right"), three),
        _ => panic!("no IND variant {name}"),
    }
}

/// `ind/<where>/<variant>` of the script's `fam_ind4`: `B001` with 160 twips after it, the variant's paragraph in the body
/// (`body`) or in column 1 or 2 (`cell1`, `cell2`) of a 3000 + 6000 twip one-row table whose cells are shaded E0E0E0 and
/// whose edges are nil (the other cell reads `R01C<n> other cell`), and `AFTER line`.
fn ind4(place: &str, variant: &str) -> Vec<u8> {
    let test = ind_variant(variant);
    let body = match place {
        "body" => test,
        "cell1" | "cell2" => {
            let other = format!("R01C{} other cell", if place == "cell1" { 2 } else { 1 });
            let mine = Cell3 { pr: SHD_E0.to_owned(), ..Cell3::new(test) };
            let other = Cell3 { pr: SHD_E0.to_owned(), ..Cell3::new(line_para(&other)) };
            let cells = if place == "cell1" { vec![mine, other] } else { vec![other, mine] };
            table3(&[Row3 { trpr: String::new(), prex: Vec::new(), cells }], &[3000, 6000], &hedges(None, None, None), None, "")
        }
        _ => panic!("no IND place {place}"),
    };
    let before = paragraph(r#"w:before="0" w:after="160" w:line="240" w:lineRule="auto""#, &run(TNR, 12, "B001 before", None));
    package(&format!("{before}{body}{}", line_para("AFTER line")), TNR, 12)
}

/// The product's line starts: the first word of each text primitive maps to (page, x pt of its origin, baseline pt), the
/// first primitive of a word. `None` when the fonts the measurement used are not installed.
fn product_line_x(bytes: &[u8]) -> Option<BTreeMap<String, (u32, f64, f64)>> {
    let scene = product_scene(bytes)?;
    let mut out = BTreeMap::new();
    for (index, page) in scene.pages.iter().enumerate() {
        for primitive in &page.primitives {
            if let Primitive::Text { text, origin, .. } = primitive {
                if let Some(word) = text.split_whitespace().next() {
                    out.entry(word.to_owned()).or_insert((index as u32 + 1, pt(origin.x), pt(origin.y)));
                }
            }
        }
    }
    Some(out)
}

/// Word's x of `B001`, the body's first character (pt). Word's x carry +0.024 pt (§4.6); x are compared against it.
const WORD_B001_X: f64 = 72.024;

/// An IND case: Word's line starts (first word, x0 pt) of the test paragraph, top to bottom, and the baseline of `AFTER`.
struct IndCase {
    id: &'static str,
    lines: &'static [(&'static str, f64)],
    after: f64,
}

/// `ind/*` in word-layout-model-4.jsonl (`lines`: first word and x0, `AFTER` baseline). The `L-2160` lines of the body and
/// column 1 start off the page, where PyMuPDF reads no line: their x are §4.6's values from the glyph origins.
const IND_CASES: &[IndCase] = &[
    IndCase { id: "ind/body/L-720", lines: &[("I001", 36.0), ("I020", 36.0), ("I039", 36.0)], after: 146.42 },
    IndCase { id: "ind/cell1/L-720", lines: &[("I001", 41.4), ("I008", 41.4), ("I015", 41.4), ("I022", 41.4), ("I029", 41.4), ("I036", 41.4)], after: 187.82 },
    IndCase { id: "ind/cell2/L-720", lines: &[("I001", 191.45), ("I014", 191.45), ("I027", 191.45), ("I040", 191.45)], after: 160.22 },
    IndCase { id: "ind/body/L-720H360", lines: &[("I001", 18.0), ("I021", 36.0), ("I040", 36.0)], after: 146.42 },
    IndCase { id: "ind/cell1/L-720H360", lines: &[("I001", 23.4), ("I008", 41.4), ("I015", 41.4), ("I022", 41.4), ("I029", 41.4), ("I036", 41.4)], after: 187.82 },
    IndCase { id: "ind/cell2/L-720H360", lines: &[("I001", 173.45), ("I014", 191.45), ("I027", 191.45), ("I040", 191.45)], after: 160.22 },
    IndCase { id: "ind/body/L0H720", lines: &[("I001", 36.0), ("I020", 72.024), ("I038", 72.024)], after: 146.42 },
    IndCase {
        id: "ind/cell1/L0H720",
        lines: &[("I001", 41.4), ("I008", 77.424), ("I013", 77.424), ("I018", 77.424), ("I023", 77.424), ("I028", 77.424), ("I033", 77.424), ("I038", 77.424)],
        after: 215.42,
    },
    IndCase { id: "ind/cell2/L0H720", lines: &[("I001", 191.45), ("I014", 227.45), ("I025", 227.45), ("I036", 227.45)], after: 160.22 },
    IndCase { id: "ind/body/L-720F360", lines: &[("I001", 54.024), ("I019", 36.0), ("I038", 36.0)], after: 146.42 },
    IndCase { id: "ind/cell1/L-720F360", lines: &[("I001", 59.424), ("I007", 41.4), ("I014", 41.4), ("I021", 41.4), ("I028", 41.4), ("I035", 41.4)], after: 187.82 },
    IndCase { id: "ind/cell2/L-720F360", lines: &[("I001", 209.45), ("I013", 191.45), ("I026", 191.45), ("I039", 191.45)], after: 160.22 },
    IndCase { id: "ind/body/R-720both", lines: &[("I001", 72.024), ("I020", 72.024), ("I039", 72.024)], after: 146.42 },
    IndCase { id: "ind/cell1/R-720both", lines: &[("I001", 77.424), ("I008", 77.424), ("I015", 77.424), ("I022", 77.424), ("I029", 77.424), ("I036", 77.424)], after: 187.82 },
    IndCase { id: "ind/cell2/R-720both", lines: &[("I001", 227.45), ("I014", 227.45), ("I027", 227.45), ("I040", 227.45)], after: 160.22 },
    IndCase { id: "ind/body/L-2160", lines: &[("I001", -36.0)], after: 118.82 },
    IndCase { id: "ind/cell1/L-2160", lines: &[("I001", -30.6)], after: 118.82 },
    IndCase { id: "ind/cell2/L-2160", lines: &[("I001", 119.42)], after: 118.82 },
    IndCase { id: "ind/body/L720", lines: &[("I001", 108.02), ("I017", 108.02), ("I033", 108.02)], after: 146.42 },
    IndCase {
        id: "ind/cell1/L720",
        lines: &[("I001", 113.42), ("I005", 113.42), ("I009", 113.42), ("I013", 113.42), ("I017", 113.42), ("I021", 113.42), ("I025", 113.42), ("I029", 113.42), ("I033", 113.42), ("I037", 113.42)],
        after: 243.02,
    },
    IndCase { id: "ind/cell2/L720", lines: &[("I001", 263.45), ("I011", 263.45), ("I021", 263.45), ("I031", 263.45)], after: 160.22 },
];

/// One IND case: the test paragraph's lines start with Word's first words (the line breaks), each at Word's x against `B001`
/// (`TOL`), and `AFTER` lies where Word's does against `B001` (`TOL_TABLE`, the line count).
fn check_ind(case: &IndCase) {
    let mut parts = case.id.split('/').skip(1);
    let (place, variant) = (parts.next().unwrap(), parts.next().unwrap());
    let bytes = ind4(place, variant);
    let Some(got) = product_line_x(&bytes) else { return };
    let b001 = got["B001"];
    let mut starts: Vec<(&String, &(u32, f64, f64))> = got.iter().filter(|(word, _)| word.starts_with('I')).collect();
    starts.sort_by(|a, b| a.1 .2.total_cmp(&b.1 .2));
    let words: Vec<&str> = starts.iter().map(|(word, _)| word.as_str()).collect();
    let expected: Vec<&str> = case.lines.iter().map(|(word, _)| *word).collect();
    assert_eq!(words, expected, "{}: the first words of the lines", case.id);
    for &(word, x) in case.lines {
        let (product, measured) = (got[word].1 - b001.1, x - WORD_B001_X);
        assert!((product - measured).abs() <= TOL, "{} {word} - B001: product x {product:.2} pt, Word {measured:.2} pt", case.id);
    }
    let after = got["AFTER"].2 - b001.2;
    assert!((after - (case.after - 83.16)).abs() <= TOL_TABLE, "{} AFTER - B001: product {after:.2} pt, Word {:.2} pt", case.id, case.after - 83.16);
}

/// Negative left, hanging and first-line indents in the body and in both columns: Word never clamps them (§4.6), and the line
/// is as much wider as the indent is negative, which changes the line breaks (column 1 `L-720`: 7 words in 175.2 pt).
#[test]
fn word_16_negative_indents_start_lines_left_of_the_margin() {
    for case in IND_CASES {
        check_ind(case);
    }
}

/// The cell lines that start left of the cell get the cell's clip: column 1 from the column's left edge (Word's clip box
/// 72.024, `ind/cell1/L-720`), column 2 from its left edge (222.05, `ind/cell2/L-720`). A body line has no clip.
#[test]
fn word_16_negative_indent_cell_lines_are_clipped_at_the_cell() {
    for (place, x0) in [("cell1", 72.024), ("cell2", 222.05)] {
        let Some(scene) = product_scene(&ind4(place, "L-720")) else { return };
        let clips = clips_of(&scene, "I001");
        assert_eq!(clips.len(), 1, "ind/{place}/L-720: one clip, the product has {clips:?}");
        assert!((pt(clips[0].x) - x0).abs() <= TOL_COLUMN, "ind/{place}/L-720: clip x0 {:.2} pt, Word {x0:.2} pt", pt(clips[0].x));
    }
    let Some(scene) = product_scene(&ind4("body", "L-720")) else { return };
    assert!(scene.pages.iter().all(|page| page.node_clips.is_empty()), "a body line is not clipped");
}

/// `ind/body/L-720` (ink 36.25 pt) and `L-2160` (line start −36.0 pt, off the page): the body is not clipped, so the line's ink
/// lies in the left page margin. The page draws with a line that starts left of the page.
#[test]
fn word_16_negative_indent_body_ink_in_the_margin() {
    let Some(scene) = product_scene(&ind4("body", "L-720")) else { return };
    let dark: usize = dark_rows(&scene, [36.0, 95.0, 35.5, 14.0]).iter().sum();
    assert!(dark > 0, "ind/body/L-720: ink left of the margin");
    let Some(scene) = product_scene(&ind4("body", "L-2160")) else { return };
    let dark: usize = dark_rows(&scene, [0.0, 95.0, 36.0, 14.0]).iter().sum();
    assert!(dark > 0, "ind/body/L-2160: the part of the line on the page is drawn");
}

/// Right indents with right alignment: Word ends the line 36 pt right of the text area for −720 and 36 pt left of it for 720, so
/// the two starts are 72.00 pt apart in the body and in both columns (`ind/*/R-720right`, `R720right`). Against `B001`: body
/// 415.40 and 343.40, column 1 108.63 and 36.60, column 2 408.68 and 336.68. The difference is held to `TOL`; each start to
/// `TOL_TABLE`, since the product's width of `I001 I002 I003` differs from Word's by up to 0.08 pt with either indent (body
/// 415.31 and 343.31). In column 1 the line reaches past the cell, which clips it at the column's right edge (Word 222.04).
#[test]
fn word_16_negative_right_indent_ends_lines_right_of_the_margin() {
    for (place, wide, narrow) in [("body", 487.42, 415.42), ("cell1", 180.65, 108.62), ("cell2", 480.7, 408.7)] {
        let Some(got) = product_line_x(&ind4(place, "R-720right")) else { return };
        let control = product_line_x(&ind4(place, "R720right")).expect("the fonts were checked");
        let (x, x_control) = (got["I001"].1 - got["B001"].1, control["I001"].1 - control["B001"].1);
        assert!((x - x_control - (wide - narrow)).abs() <= TOL, "{place}: R-720 - R720 {:.2} pt, Word {:.2} pt", x - x_control, wide - narrow);
        assert!((x - (wide - WORD_B001_X)).abs() <= TOL_TABLE, "{place} R-720right I001 - B001: product {x:.2} pt, Word {:.2} pt", wide - WORD_B001_X);
        assert!((x_control - (narrow - WORD_B001_X)).abs() <= TOL_TABLE, "{place} R720right I001 - B001: product {x_control:.2} pt, Word {:.2} pt", narrow - WORD_B001_X);
    }
    let Some(scene) = product_scene(&ind4("cell1", "R-720right")) else { return };
    let clips = clips_of(&scene, "I001");
    assert_eq!(clips.len(), 1, "ind/cell1/R-720right: one clip, the product has {clips:?}");
    let x1 = pt(clips[0].x + clips[0].width);
    assert!((x1 - 222.04).abs() <= TOL_COLUMN, "ind/cell1/R-720right: clip x1 {x1:.2} pt, Word 222.04 pt");
}

// ---------------------------------------------------------------- 4th measurement: FILL (word-layout-model-4.jsonl, §4.6)

/// The cell shadings of the script's `FILL_SHD` (no `w:shd` is the empty string) and the outer cell's `SHADE4`.
const SHD_AUTO: &str = r#"<w:shd w:val="clear" w:color="auto" w:fill="auto"/>"#;
const SHD_WHITE: &str = r#"<w:shd w:val="clear" w:color="auto" w:fill="FFFFFF"/>"#;
const SHD_NIL: &str = r#"<w:shd w:val="nil"/>"#;
const SHD_E0: &str = r#"<w:shd w:val="clear" w:color="auto" w:fill="E0E0E0"/>"#;

/// `fill/pic/<cell>` of the script's `fam_fill4` without its picture (the test package has no image part): `B001` with 160 twips
/// after it, a 2 x 2 table of 4500 twip columns and exact 40 pt rows whose cells carry `shd`, every edge nil, and `AFTER`.
/// `table_fill` adds the table's own `w:tblPr/w:shd` (`fill/pic/tblshd`).
fn fill4(shd: &str, table_fill: Option<&str>) -> Vec<u8> {
    let trpr = r#"<w:trPr><w:trHeight w:val="800" w:hRule="exact"/></w:trPr>"#;
    let cell = |paras: String| Cell3 { pr: shd.to_owned(), ..Cell3::new(paras) };
    let rows = [
        Row3 { trpr: trpr.to_owned(), prex: Vec::new(), cells: vec![cell(line_para("R01C1 token")), cell(String::new())] },
        Row3 { trpr: trpr.to_owned(), prex: Vec::new(), cells: vec![cell(String::new()), cell(String::new())] },
    ];
    let mut table = table3(&rows, &[4500, 4500], &hedges(None, None, None), None, "");
    if let Some(fill) = table_fill {
        table = table.replacen("<w:tblLayout", &format!(r#"<w:shd w:val="clear" w:color="auto" w:fill="{fill}"/><w:tblLayout"#), 1);
    }
    framed(&table, "")
}

/// `fill/nested/<cell>`: an exact 100 pt row of one 9000 twip cell shaded E0E0E0 holding a 4000 twip table of two one-line rows
/// `N{r:02}C1 inner` whose cells carry `shd`, then an empty paragraph; every edge nil.
fn nested4(shd: &str) -> Vec<u8> {
    let inner_rows: Vec<Row3> = (1..=2)
        .map(|r| Row3 { trpr: String::new(), prex: Vec::new(), cells: vec![Cell3 { pr: shd.to_owned(), ..Cell3::new(line_para(&format!("N{r:02}C1 inner"))) }] })
        .collect();
    let inner = table3(&inner_rows, &[4000], &hedges(None, None, None), None, "");
    let outer_cell = Cell3 { pr: SHD_E0.to_owned(), ..Cell3::new(format!("{inner}<w:p/>")) };
    let trpr = r#"<w:trPr><w:trHeight w:val="2000" w:hRule="exact"/></w:trPr>"#.to_owned();
    framed(&table3(&[Row3 { trpr, prex: Vec::new(), cells: vec![outer_cell] }], &[9000], &hedges(None, None, None), None, ""), "")
}

/// The styles of the `Shape` primitives on the first page: the cell rectangles (the documents of these tests draw no other shape).
fn cell_styles(scene: &RenderScene) -> Vec<designllm_contracts::Style> {
    scene.pages[0].primitives.iter().filter_map(|p| match p {
        Primitive::Shape { style, .. } => Some(style.clone()),
        _ => None,
    }).collect()
}

/// The mean grey (luma, 0 to 255) of the first page of `scene` drawn by the product renderer at 288 dpi in the page area `region`
/// (pt: x, y, width, height), as the script reads the area's mean grey from Word's PDF.
fn mean_grey(scene: &RenderScene, region: [f64; 4]) -> f64 {
    let product = Product::new();
    let mut one = scene.clone();
    one.pages.truncate(1);
    let emu = |v: f64| (v * EMU_PER_PT as f64).round() as i64;
    let area = Rect { x: emu(region[0]), y: emu(region[1]), width: emu(region[2]), height: emu(region[3]) };
    let pixels = product.renderer.raster_region(&one, &RenderProfile { dpi: 288, transparent: false }, Some(area), &Assets::default()).expect("the page draws");
    let lumas: Vec<f64> = pixels.rgba_premultiplied.chunks_exact(4).map(|p| 0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2])).collect();
    lumas.iter().sum::<f64>() / lumas.len().max(1) as f64
}

/// `fill/pic/none`, `auto`, `nil`: Word paints nothing in a cell without `w:shd`, with `w:fill="auto"` or with `w:val="nil"`
/// (the picture behind the table shows in every cell, grey 32.0, and the PDF holds no coloured rectangle). The product keeps
/// each cell's rectangle with no fill.
#[test]
fn word_16_fill_cells_without_shading_paint_nothing() {
    for (name, shd) in [("none", ""), ("auto", SHD_AUTO), ("nil", SHD_NIL)] {
        let Some(scene) = product_scene(&fill4(shd, None)) else { return };
        let cells = cell_styles(&scene);
        assert_eq!(cells.len(), 4, "fill/pic/{name}: one rectangle per cell");
        assert!(cells.iter().all(|s| s.fill == "none"), "fill/pic/{name}: cell fills {:?}", cells.iter().map(|s| &s.fill).collect::<Vec<_>>());
    }
}

/// `fill/pic/white`: `w:fill="FFFFFF"` paints each cell white over the picture (255.0, a white rectangle per cell).
#[test]
fn word_16_fill_white_cells_paint_white() {
    let Some(scene) = product_scene(&fill4(SHD_WHITE, None)) else { return };
    let cells = cell_styles(&scene);
    assert_eq!(cells.len(), 4, "one rectangle per cell");
    assert!(cells.iter().all(|s| s.fill.eq_ignore_ascii_case("#FFFFFF")), "cell fills {:?}", cells.iter().map(|s| &s.fill).collect::<Vec<_>>());
}

/// `fill/pic/tblshd`: Word does not paint a table's own `w:tblPr/w:shd` (D9D9D9) in its cells (the picture shows, 32.0).
#[test]
fn word_16_fill_table_shading_is_not_painted() {
    let Some(scene) = product_scene(&fill4("", Some("D9D9D9"))) else { return };
    let cells = cell_styles(&scene);
    assert_eq!(cells.len(), 4, "one rectangle per cell");
    assert!(cells.iter().all(|s| s.fill == "none"), "cell fills {:?}", cells.iter().map(|s| &s.fill).collect::<Vec<_>>());
}

/// Product check (not a Word value): the cells of an unshaded table with single sz 4 borders on every edge keep their rectangles,
/// which draw the border (stroke 0.5 pt) and no fill, and the border's pixels are dark.
#[test]
fn product_fill_unshaded_cells_keep_their_borders() {
    let all = [("top", single(4)), ("left", single(4)), ("bottom", single(4)), ("right", single(4)), ("insideH", single(4)), ("insideV", single(4))];
    let Some(scene) = product_scene(&framed(&table3(&rows3(2, AUTO, 2), &[4500, 4500], &all, None, ""), "")) else { return };
    let cells: Vec<(Rect, designllm_contracts::Style)> = scene.pages[0].primitives.iter().filter_map(|p| match p {
        Primitive::Shape { bounds, style, .. } => Some((*bounds, style.clone())),
        _ => None,
    }).collect();
    assert_eq!(cells.len(), 4, "one rectangle per cell");
    for (_, style) in &cells {
        assert_eq!(style.fill, "none", "cell fill");
        assert!(style.stroke != "none" && style.stroke_width == EMU_PER_PT / 2, "cell border {} {}", style.stroke, style.stroke_width);
    }
    let first = cells[0].0;
    let dark: usize = dark_rows(&scene, [pt(first.x) + 20.0, pt(first.y) - 1.0, 100.0, 2.0]).iter().sum();
    assert!(dark > 0, "the table's top border is drawn");
}

/// `fill/nested/none`: an unshaded nested table shows the outer cell's E0E0E0 (Word's inner area 223.0, the outer cell 223.0).
#[test]
fn word_16_fill_unshaded_nested_table_shows_the_outer_shading() {
    let Some(scene) = product_scene(&nested4("")) else { return };
    let inner = mean_grey(&scene, [200.0, 96.0, 70.0, 24.0]);
    let outer = mean_grey(&scene, [300.0, 96.0, 210.0, 84.0]);
    assert!((inner - 224.0).abs() <= 3.0, "inner cell area grey {inner:.1}, Word 223.0");
    assert!((outer - 224.0).abs() <= 3.0, "outer cell area grey {outer:.1}, Word 223.0");
}

/// `fill/nested/white`: a nested table shaded FFFFFF covers the outer cell's shading (Word's inner area 255.0).
#[test]
fn word_16_fill_white_nested_table_covers_the_outer_shading() {
    let Some(scene) = product_scene(&nested4(SHD_WHITE)) else { return };
    let inner = mean_grey(&scene, [200.0, 96.0, 70.0, 24.0]);
    assert!((inner - 255.0).abs() <= 3.0, "inner cell area grey {inner:.1}, Word 255.0");
}

// ---------------------------------------------------------------- 4th measurement: XCOL (word-layout-model-4.jsonl, §4.6)

/// The rows of the script's `xcol_rows`: `R01C<c> left` and `R02C<c> right` (right aligned) in every column, each cell shaded
/// E0E0E0.
fn xcol_rows(cols: usize) -> Vec<Row3> {
    let row = |r: usize, word: &str, jc: Option<&str>| Row3 {
        trpr: String::new(),
        prex: Vec::new(),
        cells: (1..=cols).map(|c| Cell3 { pr: SHD_E0.to_owned(), ..Cell3::new(ind_para(&[], jc, &format!("R{r:02}C{c} {word}"))) }).collect(),
    };
    vec![row(1, "left", None), row(2, "right", Some("right"))]
}

/// The table edges of an XCOL case: the left and right edges single `sz` (nil when 0), the others nil (`hedges`).
fn xcol_sides(sz: u32) -> Vec<(&'static str, Edge)> {
    let side = (sz > 0).then_some(("single", sz));
    vec![("top", None), ("left", side), ("bottom", None), ("right", side), ("insideH", None), ("insideV", None)]
}

/// `xcol/*` of the script's `fam_xcol4`: `B001` with 160 twips after it, a table of `widths` twip columns with the edges `edges`
/// and the indent `ind` twips, and `AFTER`; the settings give the compatibility mode `compat` (`None`: no settings part).
fn xcol4(widths: &[u32], edges: &[(&str, Edge)], ind: i32, compat: Option<u32>) -> Vec<u8> {
    let table = table3(&xcol_rows(widths.len()), widths, edges, None, "").replacen(r#"<w:tblInd w:w="0""#, &format!(r#"<w:tblInd w:w="{ind}""#), 1);
    let before = paragraph(r#"w:before="0" w:after="160" w:line="240" w:lineRule="auto""#, &run(TNR, 12, "B001 before", None));
    package_compat(&format!("{before}{table}{}", line_para("AFTER line")), TNR, 12, "", compat)
}

/// The product's x of the first words `words` against `B001` (pt), `None` when the fonts are missing.
fn x_from_b001(bytes: &[u8], words: &[&str]) -> Option<Vec<f64>> {
    let got = product_line_x(bytes)?;
    let b001 = got["B001"].1;
    Some(words.iter().map(|word| got.get(*word).unwrap_or_else(|| panic!("the product has no line starting with {word}")).1 - b001).collect())
}

/// An XCOL case: Word's x of the first words of the table against `B001` (pt), `TOL_TABLE` each.
fn check_xcol(id: &str, bytes: &[u8], word: &[(&str, f64)]) {
    let words: Vec<&str> = word.iter().map(|(w, _)| *w).collect();
    let Some(got) = x_from_b001(bytes, &words) else { return };
    for (&(key, x), product) in word.iter().zip(got) {
        let measured = x - WORD_B001_X;
        assert!((product - measured).abs() <= TOL_TABLE, "{id} {key} - B001: product {product:.2} pt, Word {measured:.2} pt");
    }
}

/// `xcol/w9000`, `xcol/lr04`, `lr12`, `lr24` (compatibility mode 15): the grid lies half the left border right of the margin, so
/// the text moves by sz4 0.24, sz12 0.72, sz24 1.44 pt (Word's 0.12 pt grid; the product's 1.50 is 0.06 pt off, §6 U23).
#[test]
fn word_16_xcol_left_border_moves_the_grid_by_half_its_width() {
    for (sz, x) in [(0, 77.424), (4, 77.664), (12, 78.144), (24, 78.864)] {
        check_xcol(&format!("xcol/lr{sz:02}"), &xcol4(&[9000], &xcol_sides(sz), 0, Some(15)), &[("R01C1", x)]);
    }
}

/// `xcol/2col/iv12`: an inside vertical line alone does not move the text (R01C2 302.47, the column is Word's 225.05 pt wide, the
/// product's 225.00, §6 U24). `xcol/2col/all12`: every edge sz12 moves both columns by 0.72 pt.
#[test]
fn word_16_xcol_two_columns() {
    let mut iv12 = vec![("top", None), ("left", None), ("bottom", None), ("right", None), ("insideH", None), ("insideV", single(12))];
    check_xcol("xcol/2col/iv12", &xcol4(&[4500, 4500], &iv12, 0, Some(15)), &[("R01C1", 77.424), ("R01C2", 302.47)]);
    iv12.iter_mut().for_each(|edge| edge.1 = single(12));
    check_xcol("xcol/2col/all12", &xcol4(&[4500, 4500], &iv12, 0, Some(15)), &[("R01C1", 78.144), ("R01C2", 303.19)]);
}

/// `xcol/ind+360`, `xcol/ind-360`: `w:tblInd` moves the table by its value (±18 pt); a negative indent puts it in the margin.
#[test]
fn word_16_xcol_table_indent() {
    check_xcol("xcol/ind+360", &xcol4(&[4500], &xcol_sides(0), 360, Some(15)), &[("R01C1", 95.424)]);
    check_xcol("xcol/ind-360", &xcol4(&[4500], &xcol_sides(0), -360, Some(15)), &[("R01C1", 59.424)]);
}

/// `xcol/c14/lr00`, `lr12`: in compatibility mode 14 the table moves left by its first cell's left margin, so the text lines up
/// with the body (72.024) with or without a left border.
#[test]
fn word_16_xcol_compatibility_mode_14_lines_text_up_with_the_body() {
    for sz in [0, 12] {
        check_xcol(&format!("xcol/c14/lr{sz:02}"), &xcol4(&[9000], &xcol_sides(sz), 0, Some(14)), &[("R01C1", 72.024)]);
    }
}

/// Product rule, not measured (§6 U28): a document whose settings give no compatibility mode, or that has no settings part, is
/// laid out as compatibility mode 14 (Word opens it in compatibility mode).
#[test]
fn product_xcol_without_compatibility_mode_is_mode_14() {
    let Some(got) = x_from_b001(&xcol4(&[9000], &xcol_sides(12), 0, None), &["R01C1"]) else { return };
    assert!(got[0].abs() <= TOL, "no settings: R01C1 - B001 product {:.2} pt, mode 14 0.00 pt", got[0]);
}

/// Round 1 `trow/la/all2`, `all4`, `all8` (every edge sz 2, 4, 8, two 4500 twip columns): both columns move by half the left
/// border (R01C1 77.544, 77.664, 77.904; R01C2 302.59, 302.71, 302.95).
#[test]
fn word_16_trow_all_borders_move_the_columns() {
    for (mode, c1, c2) in [("all2", 77.544, 302.59), ("all4", 77.664, 302.71), ("all8", 77.904, 302.95)] {
        check_xcol(&format!("trow/la/{mode}/mar0/auto"), &trow_rows(mode, 0, AUTO), &[("R01C1", c1), ("R01C2", c2)]);
    }
}

/// The table frames reach a table laid out on its own (a nested table, §4.6 `clipx/m4/nested4`): an inner table with a left
/// border sz12 and an indent of 360 twips starts 18.75 pt right of the outer cell's text (product check of Word's body rule; Word's
/// 0.12 pt grid would give 18.72, §6 U23).
#[test]
fn product_xcol_nested_table_takes_its_frame() {
    let inner = table3(&[Row3 { trpr: String::new(), prex: Vec::new(), cells: vec![Cell3::new(line_para("N01C1 inner"))] }], &[4000], &xcol_sides(12), None, "")
        .replacen(r#"<w:tblInd w:w="0""#, r#"<w:tblInd w:w="360""#, 1);
    let outer = Cell3::new(format!("{}{inner}<w:p/>", line_para("O01C1 outer")));
    let bytes = framed(&table3(&[Row3 { trpr: String::new(), prex: Vec::new(), cells: vec![outer] }], &[9000], &hedges(None, None, None), None, ""), "");
    let Some(got) = x_from_b001(&bytes, &["O01C1", "N01C1"]) else { return };
    assert!((got[0] - 5.40).abs() <= TOL, "outer cell text {:.2} pt, Word 5.40 pt", got[0]);
    assert!((got[1] - got[0] - (18.0 + 0.75 + 5.40)).abs() <= TOL, "inner cell text {:.2} pt right of the outer, expected 24.15", got[1] - got[0]);
}

// ---------------------------------------------------------------- 5th measurement: STORY, HHT (word-layout-model-5.jsonl)
//
// docs/office/word-table-stories.md: the same table in a header, a footer, a footnote, an endnote and a text box follows the body's
// row rules (record 203). The documents are the script's `write_docx5` ones.

/// The root namespaces of the script's fifth matrix (`NS5`).
const NS5: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office""#;
/// Tolerance of a value measured from the page's foot (footer, footnote): Word's 0.12 pt position grid falls in another phase
/// there (word-table-stories.md §3.1, five differences of 0.12).
const TOL_FOOT: f64 = 0.15;
const SHADE5: &str = "E0E0E0";

/// The script's `story_table`: R01C1 (one line), R02L001..R02L003 (three lines, shaded E0E0E0), R03C1 (one line), every row the
/// rule `rule` (`auto`, `atleast` or `exact` 30 pt), the horizontal edges `edges` (`nil`, `b4` sz4 each, `mix` sz12 top and bottom
/// and sz4 inside), no vertical edges, cell margins 0, one column of `width` twips.
fn story_table(rule: &str, edges: &str, width: u32) -> String {
    let trpr = match rule {
        "auto" => AUTO,
        "atleast" => ATLEAST_600,
        "exact" => EXACT_600,
        other => panic!("rule {other}"),
    };
    let (top, inside, bottom) = match edges {
        "nil" => (None, None, None),
        "b4" => (single(4), single(4), single(4)),
        "mix" => (single(12), single(4), single(12)),
        other => panic!("edges {other}"),
    };
    let ink = |word: &str| line_para(&format!("{word} {INK_TEXT}"));
    let row = |cell: Cell3| Row3 { trpr: trpr.to_owned(), prex: Vec::new(), cells: vec![cell] };
    let shaded = Cell3 { pr: SHD_E0.to_owned(), ..Cell3::new((1..=3).map(|j| ink(&format!("R02L{j:03}"))).collect()) };
    let rows = [row(Cell3::new(ink("R01C1"))), row(shaded), row(Cell3::new(ink("R03C1")))];
    table3(&rows, &[width], &hedges(top, inside, bottom), None, "")
}

/// The script's `story_framed`: S001 (8 pt after it, its runs `first` before its text), the table, SAFTER.
fn story_framed(table: &str, first: &str) -> String {
    let s001 = paragraph(r#"w:before="0" w:after="160" w:line="240" w:lineRule="auto""#, &format!("{first}{}", run(TNR, 12, "S001 before the table", None)));
    format!("{s001}{table}{}", line_para("SAFTER line"))
}

/// A story of the script's `place5`.
#[derive(Clone, Copy, PartialEq)]
enum Story {
    Header,
    Footer,
    Footnote,
    Endnote,
    TextBox,
}

/// The script's `filler5`: 400 paragraphs P001.. of 1.5 pt text on exact 2 pt lines.
fn filler5() -> String {
    (1..=400)
        .map(|k| format!(r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="40" w:lineRule="exact"/></w:pPr><w:r><w:rPr><w:rFonts w:ascii="{TNR}" w:hAnsi="{TNR}" w:eastAsia="{TNR}" w:cs="{TNR}"/><w:sz w:val="3"/><w:szCs w:val="3"/></w:rPr><w:t xml:space="preserve">P{k:03} f</w:t></w:r></w:p>"#))
        .collect()
}

/// The script's `text_box5`: a wps text box at (`x`, `y`) pt from the page's top left corner, `w` × `h` pt, red 0.75 pt outline,
/// no fill, default insets, holding `content`.
fn text_box5(content: &str, (x, y, w, h): (i64, i64, i64, i64)) -> String {
    let [px, py, cx, cy] = [x, y, w, h].map(|v| v * EMU_PER_PT);
    format!(
        r#"<w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="2" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="page"><wp:posOffset>{px}</wp:posOffset></wp:positionH><wp:positionV relativeFrom="page"><wp:posOffset>{py}</wp:posOffset></wp:positionV><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapNone/><wp:docPr id="1" name="Text Box 1"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/><a:ln w="9525"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></a:ln></wps:spPr><wps:txbx><w:txbxContent>{content}</w:txbxContent></wps:txbx><wps:bodyPr rot="0" vert="horz" wrap="square" lIns="91440" tIns="45720" rIns="91440" bIns="45720" anchor="t" anchorCtr="0"><a:noAutofit/></wps:bodyPr></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice></mc:AlternateContent></w:r>"#
    )
}

/// The package of the script's `write_docx5`: the body `body`, the header and footer parts `header`, `footer`, the note
/// (`footnote` or `endnote`, its blocks) `note` with Word's separator notes, the settings with `w:footnotePr` or `w:endnotePr`
/// and compatibility mode 15; A4, 1 in margins, header and footer 708 twips.
fn package5(body: &str, header: Option<&str>, footer: Option<&str>, note: Option<(&str, &str)>) -> Vec<u8> {
    use crate::composer_clip_tests::{package_with_parts, word_content_type, Part};
    let mut parts = Vec::new();
    let mut refs = String::new();
    for (kind, tag, rel_id, name, content) in [("header", "hdr", "rIdH", "word/header1.xml", header), ("footer", "ftr", "rIdF", "word/footer1.xml", footer)] {
        if let Some(content) = content {
            parts.push(Part { name, content_type: word_content_type(kind), rel_type: kind, rel_id, xml: format!("{XML_HEAD}<w:{tag} {NS5}>{content}</w:{tag}>") });
            refs.push_str(&format!(r#"<w:{kind}Reference w:type="default" r:id="{rel_id}"/>"#));
        }
    }
    let mut note_pr = String::new();
    if let Some((kind, content)) = note {
        let spacing = r#"<w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>"#;
        let separators = format!(
            r#"<w:{kind} w:type="separator" w:id="-1"><w:p>{spacing}<w:r><w:separator/></w:r></w:p></w:{kind}><w:{kind} w:type="continuationSeparator" w:id="0"><w:p>{spacing}<w:r><w:continuationSeparator/></w:r></w:p></w:{kind}>"#
        );
        let (name, rel_id) = if kind == "footnote" { ("word/footnotes.xml", "rIdFn") } else { ("word/endnotes.xml", "rIdEn") };
        let xml = format!(r#"{XML_HEAD}<w:{kind}s {NS5}>{separators}<w:{kind} w:id="1">{content}</w:{kind}></w:{kind}s>"#);
        parts.push(Part { name, content_type: word_content_type(&format!("{kind}s")), rel_type: if kind == "footnote" { "footnotes" } else { "endnotes" }, rel_id, xml });
        note_pr = format!(r#"<w:{kind}Pr><w:{kind} w:id="-1"/><w:{kind} w:id="0"/></w:{kind}Pr>"#);
    }
    let sect = format!(
        r#"<w:sectPr>{refs}<w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>"#
    );
    let document = format!("{XML_HEAD}<w:document {NS5}><w:body>{body}{sect}</w:body></w:document>");
    let settings = format!(
        r#"{XML_HEAD}<w:settings {W}>{note_pr}<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#
    );
    package_with_parts(&package("", TNR, 12), &document, &parts, Some(&settings))
}

/// `story/<story>/<rule>/<edges>` of the script's `fam_story5` (`place5`): the framed table in `story`. A header's or note's body
/// is `B001 body` and `B002 body` (the first with the note's reference), a footer's the 400 filler lines, a text box's
/// `B001 anchor` holding a 300 × 250 pt box at (72, 300) pt whose table is 5400 twips wide.
fn story5(story: Story, rule: &str, edges: &str) -> Vec<u8> {
    let width = if story == Story::TextBox { 5400 } else { 9000 };
    story5_table(story, &story_table(rule, edges, width))
}

/// [`story5`] with the table `table` in `story`.
fn story5_table(story: Story, table: &str) -> Vec<u8> {
    let body = |reference: &str| format!("{}{}", paragraph(r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#, &format!("{}{reference}", run(TNR, 12, "B001 body", None))), line_para("B002 body"));
    match story {
        Story::Header => package5(&body(""), Some(&story_framed(table, "")), None, None),
        Story::Footer => package5(&filler5(), None, Some(&story_framed(table, "")), None),
        Story::Footnote | Story::Endnote => {
            let kind = if story == Story::Footnote { "footnote" } else { "endnote" };
            let mark = format!(r#"<w:r><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:vertAlign w:val="superscript"/></w:rPr><w:{kind}Ref/></w:r>"#);
            let reference = format!(r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:{kind}Reference w:id="1"/></w:r>"#);
            package5(&body(&reference), None, None, Some((kind, &story_framed(table, &mark))))
        }
        Story::TextBox => text_box_doc5(table, 250, false),
    }
}

/// The text box document of [`story5`] with the box `height` pt tall, `autofit` with `a:spAutoFit` (the script's `fam_tbx5` wps
/// boxes: `tbx/small` 40 pt, `tbx/autofit` 40 pt and `a:spAutoFit`).
fn text_box_doc5(table: &str, height: i64, autofit: bool) -> Vec<u8> {
    let mut box_xml = text_box5(&story_framed(table, ""), (72, 300, 300, height));
    if autofit {
        box_xml = box_xml.replacen("<a:noAutofit/>", "<a:spAutoFit/>", 1);
    }
    let anchor = paragraph(r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#, &format!("{}{box_xml}", run(TNR, 12, "B001 anchor", None)));
    package5(&anchor, None, None, None)
}

/// `hht/<edge>/...` of the script's `fam_hht5`: a header (or footer) that is one row of the rule `rule` (`exact`, `atLeast` or
/// `auto`) of `v` pt with the edges `edges`, holding `lines` shaded lines `R01L001`.., then the paragraph `last`; the body is
/// `B001 body`, `B002 body` (header) or the 400 filler lines (footer).
fn hht5(footer: bool, rule: &str, v: u32, edges: &str, lines: u32, last: &str) -> Vec<u8> {
    let trpr = if rule == "auto" { String::new() } else { format!(r#"<w:trPr><w:trHeight w:val="{}" w:hRule="{rule}"/></w:trPr>"#, v * 20) };
    let (top, inside, bottom) = match edges {
        "nil" => (None, None, None),
        "b4" => (single(4), single(4), single(4)),
        "mix" => (single(12), single(4), single(12)),
        other => panic!("edges {other}"),
    };
    let cell = Cell3 { pr: SHD_E0.to_owned(), ..Cell3::new((1..=lines).map(|j| line_para(&format!("R01L{j:03} {INK_TEXT}"))).collect()) };
    let part = format!("{}{last}", table3(&[Row3 { trpr, prex: Vec::new(), cells: vec![cell] }], &[9000], &hedges(top, inside, bottom), None, ""));
    if footer {
        package5(&filler5(), None, Some(&part), None)
    } else {
        package5(&format!("{}{}", line_para("B001 body"), line_para("B002 body")), Some(&part), None, None)
    }
}

/// The last paragraph of an HHT part: empty (`empty`) or empty on an exact 2 pt line (`exact2pt`).
const HHT_EMPTY: &str = "<w:p/>";
const HHT_TINY: &str = r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="40" w:lineRule="exact"/></w:pPr></w:p>"#;

/// The baselines of `word` (first word, Word's baseline pt on page 1): each one below the one before it by Word's distance.
fn check_steps(bytes: &[u8], word: &[(&str, f64)], tol: f64) {
    let Some(got) = product_baselines(bytes) else { return };
    for pair in word.windows(2) {
        let [(a, wa), (b, wb)] = [pair[0], pair[1]];
        let at = |key: &str| {
            let (page, y) = *got.get(key).unwrap_or_else(|| panic!("the product has no line starting with {key}"));
            assert_eq!(page, 1, "{key}: page");
            y
        };
        let (product_d, word_d) = (at(b) - at(a), wb - wa);
        assert!((product_d - word_d).abs() <= tol, "{b} - {a}: product {product_d:.2} pt, Word {word_d:.2} pt");
    }
}

/// The clip of the third line of an exact row 2 (`R02L003`, below V): one clip, `height` pt tall, over the shaded cell's column
/// and inside the cell's rectangle. Without lines (`nil`) it starts at the cell's top (record 199 S4, `assert_clip_on_cell`); with
/// lines the product's cell rectangle starts half the line above (its border is drawn centred on the line) and the clip below
/// the line, as Word's (`[row top + w_in, row top + V]`). Returns its end (pt).
fn check_story_clip(scene: &RenderScene, height: f64, lines: bool) -> f64 {
    let index = scene
        .pages
        .iter()
        .position(|p| p.primitives.iter().any(|q| matches!(q, Primitive::Text { text, .. } if text.starts_with("R02L003"))))
        .expect("the product has the line R02L003");
    let page = &scene.pages[index];
    if lines {
        let cell = page.primitives.iter().find_map(|p| match p {
            Primitive::Shape { bounds, style, .. } if style.fill.eq_ignore_ascii_case(&format!("#{SHADE5}")) => Some(*bounds),
            _ => None,
        });
        let cell = cell.expect("the shaded cell of row 2");
        for clip in clips_of(scene, "R02L003") {
            assert_eq!((clip.x, clip.width), (cell.x, cell.width), "R02L003: clip over the cell's column");
            assert!(clip.y >= cell.y && clip.y + clip.height <= cell.y + cell.height, "R02L003: clip {clip:?} inside the cell {cell:?}");
        }
    } else {
        crate::composer_clip_tests::assert_clip_on_cell(page, "R02L003", SHADE5);
    }
    let clips = clips_of(scene, "R02L003");
    assert_eq!(clips.len(), 1, "R02L003: one clip, the product has {clips:?}");
    assert!((pt(clips[0].height) - height).abs() <= TOL_TABLE, "R02L003: clip height {:.2} pt, Word {height:.2} pt", pt(clips[0].height));
    pt(clips[0].y + clips[0].height)
}

/// `story/header/exact/nil`: the header's exact rows are 30 pt apart (R02L001 98.42, R03C1 128.42, SAFTER 158.42), the body starts
/// below SAFTER's line (B001 172.22), and the third line of row 2 is written and clipped at the row top + 30 (Word's clip 87.26 to
/// 117.26: R02L001 + 18.84).
#[test]
fn word_16_story_header_exact_rows() {
    let bytes = story5(Story::Header, "exact", "nil");
    check_absolute(&bytes, "S001", 1, 46.56, TOL_TABLE);
    check_steps(&bytes, &[("S001", 46.56), ("R01C1", 68.40), ("R02L001", 98.42), ("R03C1", 128.42), ("SAFTER", 158.42), ("B001", 172.22)], TOL_TABLE);
    let Some(scene) = product_scene(&bytes) else { return };
    let end = check_story_clip(&scene, 30.0, false);
    let r02 = product_baselines(&bytes).unwrap()["R02L001"].1;
    assert!((end - r02 - 18.84).abs() <= TOL_TABLE, "R02 clip end - R02L001: product {:.2} pt, Word 18.84 pt", end - r02);
}

/// `story/header/atleast/nil`: at-least rows of 30 pt; row 2's three lines (41.40 pt) are taller. The body starts at 172.46.
#[test]
fn word_16_story_header_at_least_rows() {
    let bytes = story5(Story::Header, "atleast", "nil");
    check_steps(&bytes, &[("S001", 46.56), ("R01C1", 68.40), ("R02L001", 98.42), ("R03C1", 139.82), ("SAFTER", 169.82)], TOL_TABLE);
    check_absolute(&bytes, "B001", 1, 183.62, TOL_TABLE);
}

/// `story/header/exact/mix`: sz12 top and bottom, sz4 inside. The first exact step is V + inside − top (29.06), the tail V + bottom
/// − inside (30.96); the bottom line is in the header block (B001 173.66).
#[test]
fn word_16_story_header_exact_rows_mixed_lines() {
    let bytes = story5(Story::Header, "exact", "mix");
    check_steps(&bytes, &[("S001", 46.56), ("R01C1", 69.84), ("R02L001", 98.90), ("R03C1", 128.90), ("SAFTER", 159.86)], TOL_TABLE);
    check_absolute(&bytes, "B001", 1, 173.66, TOL_TABLE);
    let Some(scene) = product_scene(&bytes) else { return };
    check_story_clip(&scene, 29.52, true);
}

/// The HHT headers of one row and a last paragraph, with Word's B001 (pt): the body starts at max(72, 35.40 + row + last
/// paragraph + bottom line). `exact20` and an exact 2 pt last paragraph keep the top margin.
const HHT_HEADERS: [(&str, u32, &str, u32, &str, f64); 8] = [
    ("exact", 20, "nil", 1, HHT_EMPTY, 83.16),
    ("exact", 24, "nil", 1, HHT_EMPTY, 84.36),
    ("exact", 30, "nil", 1, HHT_EMPTY, 90.38),
    ("exact", 30, "b4", 1, HHT_EMPTY, 90.86),
    ("exact", 30, "mix", 1, HHT_EMPTY, 91.82),
    ("atLeast", 30, "nil", 1, HHT_EMPTY, 90.38),
    ("exact", 30, "nil", 3, HHT_EMPTY, 90.38),
    ("exact", 30, "nil", 1, HHT_TINY, 83.16),
];

/// The product's B001 (pt, page 1) of each of [`HHT_HEADERS`], `None` without the measurement's fonts.
fn hht_header_b001() -> Option<Vec<f64>> {
    HHT_HEADERS
        .iter()
        .map(|&(rule, v, edges, lines, last, _)| {
            let got = product_baselines(&hht5(false, rule, v, edges, lines, last))?;
            let (page, y) = got["B001"];
            assert_eq!(page, 1, "hht/header/{rule}{v}/{edges}: B001 on page 1");
            Some(y)
        })
        .collect()
}

/// HHT: the header's row height and bottom line move the body's top as Word's do. Against `exact24` (Word 84.36): `exact30`
/// +6.02, with a sz4 bottom line +6.50 and a sz12 one +7.46, `atLeast30` and three clipped lines in `exact30` +6.02. `exact20`
/// and an exact 2 pt last paragraph keep the top margin (83.16). The absolute values are in
/// [`word_16_header_block_absolute`].
#[test]
fn word_16_header_height_follows_its_table_row() {
    let Some(got) = hht_header_b001() else { return };
    let reference = (got[1], HHT_HEADERS[1].5);
    for (k, &(rule, v, edges, lines, _, word)) in HHT_HEADERS.iter().enumerate() {
        let (product_d, word_d) = if word <= 83.16 { (got[k], word) } else { (got[k] - reference.0, word - reference.1) };
        assert!((product_d - word_d).abs() <= TOL_TABLE, "hht/header/{rule}{v}/{edges}/k{lines}: B001 product {product_d:.2} pt, Word {word_d:.2} pt");
    }
}

/// HHT, absolute: B001 = 35.40 + row + 13.80 (the empty last paragraph, a line of its mark's font: TNR 12 pt from the document
/// defaults) + bottom line + 11.16 (record 206; before it the empty paragraph took `Style::default()`, 14.31 pt, and every block
/// taller than the margin ended about 0.5 pt lower than Word's).
#[test]
fn word_16_header_block_absolute() {
    let Some(got) = hht_header_b001() else { return };
    for (k, &(rule, v, edges, lines, _, word)) in HHT_HEADERS.iter().enumerate() {
        assert!((got[k] - word).abs() <= TOL_TABLE, "hht/header/{rule}{v}/{edges}/k{lines}: B001 product {:.2} pt, Word {word:.2} pt", got[k]);
    }
}

/// `hht/header/exact30/nil/empty/k3`: three lines in the header's exact 30 pt row. The third (74.16) is written and clipped at
/// 65.40 (35.40 + 30).
#[test]
fn word_16_header_exact_row_third_line_clipped() {
    let bytes = hht5(false, "exact", 30, "nil", 3, HHT_EMPTY);
    check_absolute(&bytes, "R01L001", 1, 46.56, TOL_TABLE);
    check_absolute(&bytes, "R01L003", 1, 74.16, TOL_TABLE);
    let Some(scene) = product_scene(&bytes) else { return };
    check_clip("R01L003", &clips_of(&scene, "R01L003"), [72.02, 35.40, 522.12, 65.40]);
}

/// `story/footer/exact/nil`: the footer's exact rows are 30 pt apart and its block ends 35.40 pt above the page's foot (SAFTER
/// 803.98).
#[test]
fn word_16_story_footer_exact_rows() {
    let bytes = story5(Story::Footer, "exact", "nil");
    check_steps(&bytes, &[("S001", 692.14), ("R01C1", 713.98), ("R02L001", 743.98), ("R03C1", 773.98), ("SAFTER", 803.98)], TOL_FOOT);
    check_absolute(&bytes, "SAFTER", 1, 803.98, TOL_FOOT);
    let Some(scene) = product_scene(&bytes) else { return };
    check_story_clip(&scene, 30.0, false);
}

/// HHT footers: an exact 40 pt row and an empty paragraph end the body above the block (page 1 ends with P340); an exact 10 pt one
/// lies within the bottom margin, so the body keeps its margin (page 1 ends with P348).
#[test]
fn word_16_footer_height_follows_its_table_row() {
    for (v, last) in [(40, 340), (10, 348)] {
        let bytes = hht5(true, "exact", v, "nil", 1, HHT_EMPTY);
        let Some(got) = product_baselines(&bytes) else { return };
        let (last_key, next_key) = (format!("P{last:03}"), format!("P{:03}", last + 1));
        assert_eq!(got[&last_key].0, 1, "hht/footer/exact{v}: {last_key} on page 1");
        assert_eq!(got[&next_key].0, 2, "hht/footer/exact{v}: {next_key} on page 2");
    }
}

/// The top of the footnote separator line on page 1 (pt).
fn separator_top(scene: &RenderScene) -> f64 {
    scene.pages[0]
        .primitives
        .iter()
        .find_map(|p| match p {
            Primitive::Line { node_id, from, .. } if node_id.starts_with("footnote-separator") => Some(pt(from.y)),
            _ => None,
        })
        .expect("page 1 has the footnote separator")
}

/// `story/footnote/<rule>/nil`: the note's table takes the body's rows (steps as the body's table), the note area ends at the
/// body's bottom (SAFTER 767.38), and the area grows upwards with the table: the separator rises by 32.43 pt for at-least rows
/// and by 21.03 pt for exact rows against automatic ones (Word 659.62, 627.19, 638.59).
#[test]
fn word_16_story_footnote_rows_and_area() {
    let steps = [
        ("auto", [21.86, 13.80, 41.40, 13.80]),
        ("atleast", [21.86, 30.00, 41.40, 30.00]),
        ("exact", [21.86, 30.00, 30.00, 30.00]),
    ];
    let mut separators = Vec::new();
    for (rule, [lead, p12, p23, tail]) in steps {
        let bytes = story5(Story::Footnote, rule, "nil");
        let s001 = 767.38 - tail - p23 - p12 - lead;
        let r01 = s001 + lead;
        check_steps(&bytes, &[("S001", s001), ("R01C1", r01), ("R02L001", r01 + p12), ("R03C1", r01 + p12 + p23), ("SAFTER", 767.38)], TOL_FOOT);
        check_absolute(&bytes, "SAFTER", 1, 767.38, TOL_FOOT);
        let Some(scene) = product_scene(&bytes) else { return };
        if rule == "exact" {
            check_story_clip(&scene, 30.0, false);
        }
        separators.push(separator_top(&scene));
    }
    let (atleast, exact) = (separators[0] - separators[1], separators[0] - separators[2]);
    assert!((atleast - 32.43).abs() <= TOL_FOOT, "separator auto - at least: product {atleast:.2} pt, Word 32.43 pt");
    assert!((exact - 21.03).abs() <= TOL_FOOT, "separator auto - exact: product {exact:.2} pt, Word 21.03 pt");
}

/// `story/endnote/exact/mix`: the endnote follows the body after a 13.8 pt separator paragraph (S001 − B002 27.60) and its table
/// takes the body's rows and lines (23.28, 29.04, 30.00, 30.96).
#[test]
fn word_16_story_endnote_exact_rows_mixed_lines() {
    let bytes = story5(Story::Endnote, "exact", "mix");
    check_steps(&bytes, &[("B002", 96.98), ("S001", 124.58), ("R01C1", 147.86), ("R02L001", 176.90), ("R03C1", 206.90), ("SAFTER", 237.86)], TOL_TABLE);
    let Some(scene) = product_scene(&bytes) else { return };
    check_story_clip(&scene, 29.52, true);
}

/// `story/textbox/exact/b4`: the text box's table takes the body's rows (22.32, 30.00, 30.00, 30.00); the cell clip of row 2 is
/// 29.52 pt tall (Word 356.33 to 385.85). S001 lies at 315.17: its line starts at the box's top (300) + half the 0.75 pt outline
/// + the 3.6 pt inset (record 207). The text fits the 250 pt box, so the box clip (Word 72.384, 304.01, 371.714, 546.07) cuts
/// nothing and no line gets it.
#[test]
fn word_16_story_text_box_exact_rows() {
    let bytes = story5(Story::TextBox, "exact", "b4");
    check_absolute(&bytes, "S001", 1, 315.17, TOL_TABLE);
    check_steps(&bytes, &[("S001", 315.17), ("R01C1", 337.49), ("R02L001", 367.49), ("R03C1", 397.49), ("SAFTER", 427.49)], TOL_TABLE);
    let Some(scene) = product_scene(&bytes) else { return };
    check_story_clip(&scene, 29.52, true);
    for word in ["S001", "R01C1", "R02L001", "SAFTER"] {
        assert!(clips_of(&scene, word).is_empty(), "{word} lies inside the box and has no clip");
    }
}

/// The text box's own rectangle (its red outline) on page 1: (top, bottom) pt.
fn text_box_edges(scene: &RenderScene) -> (f64, f64) {
    scene.pages[0]
        .primitives
        .iter()
        .find_map(|p| match p {
            Primitive::Shape { bounds, style, .. } if style.stroke.eq_ignore_ascii_case("#FF0000") => Some((pt(bounds.y), pt(bounds.y + bounds.height))),
            _ => None,
        })
        .expect("page 1 has the text box")
}

/// `tbx/small/exact/b4`: the box (300 × 40 pt) is smaller than its table. The lines keep the 250 pt box's places (S001 315.17,
/// R01C1 337.49, R02L001 367.49), and Word clips everything at the box's bottom − half the outline − the bottom inset: its clip
/// box is 72.384, 304.01, 371.714, 336.05 pt, R01C1 shows its top only, and the lines below the box (R02L001 on) show nothing.
/// Word's ink in the box ends at 336.25 pt.
#[test]
fn word_16_text_box_smaller_than_its_table_clips_its_text() {
    let bytes = text_box_doc5(&story_table("exact", "b4", 5400), 40, false);
    check_absolute(&bytes, "S001", 1, 315.17, TOL_TABLE);
    check_steps(&bytes, &[("S001", 315.17), ("R01C1", 337.49), ("R02L001", 367.49), ("R03C1", 397.49), ("SAFTER", 427.49)], TOL_TABLE);
    let Some(mut scene) = product_scene(&bytes) else { return };
    let (top, bottom) = text_box_edges(&scene);
    assert!((top - 300.0).abs() <= TOL_TABLE && (bottom - 340.0).abs() <= TOL_TABLE, "the box keeps its 40 pt: product {top:.2} to {bottom:.2} pt");
    let word = [72.384, 304.01, 371.714, 336.05];
    for key in ["R01C1", "R02L001", "SAFTER"] {
        check_clip(key, &clips_of(&scene, key), word);
    }
    assert!(clips_of(&scene, "S001").is_empty(), "S001 lies inside the box and has no clip");
    // Inside the outline's sides: dark pixels down to the clip, none below it (the outline's bottom edge, 339.6 to 340.4 pt, is
    // left out).
    let rows = dark_rows(&scene, [80.0, 300.0, 260.0, 220.0]);
    let band = |from: f64, to: f64, rows: &[usize]| -> usize { rows[((from - 300.0) * 4.0) as usize..((to - 300.0) * 4.0) as usize].iter().sum() };
    assert!(band(329.0, 336.0, &rows) > 0, "the top of R01C1 above the clip is drawn");
    assert_eq!(band(336.5, 339.5, &rows) + band(340.5, 520.0, &rows), 0, "dark pixels below the box's clip");
    scene.pages[0].node_clips.clear();
    let unclipped = dark_rows(&scene, [80.0, 300.0, 260.0, 220.0]);
    assert!(band(340.5, 520.0, &unclipped) > 0, "without the clip the table is drawn below the box (the check would not see a missing clip)");
}

/// `tbx/autofit/auto/b4`: with `a:spAutoFit` the 40 pt box grows to its text: its bottom is 414.5 pt, the end of the text
/// (SAFTER's line box, 410.57) + the 3.6 pt inset + half the outline. The lines keep their places and none is clipped.
#[test]
fn word_16_text_box_auto_fit_grows_to_its_text() {
    let bytes = text_box_doc5(&story_table("auto", "b4", 5400), 40, true);
    check_absolute(&bytes, "S001", 1, 315.17, TOL_TABLE);
    check_steps(&bytes, &[("S001", 315.17), ("R01C1", 337.49), ("R02L001", 351.77), ("R02L003", 379.37), ("R03C1", 393.65), ("SAFTER", 407.93)], TOL_TABLE);
    let Some(scene) = product_scene(&bytes) else { return };
    let (top, bottom) = text_box_edges(&scene);
    assert!((top - 300.0).abs() <= TOL_TABLE, "the box's top stays at 300 pt: product {top:.2} pt");
    assert!((bottom - 414.5).abs() <= TOL_TABLE, "the box's bottom: product {bottom:.2} pt, Word 414.5 pt");
    for word in ["S001", "R01C1", "R02L003", "SAFTER"] {
        assert!(clips_of(&scene, word).is_empty(), "{word} lies inside the grown box and has no clip");
    }
}

/// The node of the text box's own rectangle (its red outline) on page 1.
fn text_box_node(scene: &RenderScene) -> String {
    scene.pages[0]
        .primitives
        .iter()
        .find_map(|p| match p {
            Primitive::Shape { node_id, style, .. } if style.stroke.eq_ignore_ascii_case("#FF0000") => Some(node_id.clone()),
            _ => None,
        })
        .expect("page 1 has the text box")
}

/// D2 (record 212), product only: the 40 pt box of `tbx/small/exact/b4` hides its text from R01C1 down (Word's clip ends at
/// 336.05 pt), so the box is reported once, on its node; the 30 pt exact row 2 of its table (three 13.8 pt lines) is reported
/// on its own cell. The same box with `a:spAutoFit` and automatic rows grows to its text and reports nothing.
#[test]
fn product_a_text_box_smaller_than_its_text_is_reported_once() {
    let bytes = text_box_doc5(&story_table("exact", "b4", 5400), 40, false);
    let Some(Clipped { scene: laid, reports: scene, validated }) = clipped_reports(&bytes) else { return };
    let node = text_box_node(&laid);
    let boxes: Vec<_> = scene.iter().filter(|d| d.node_id.as_deref() == Some(node.as_str())).collect();
    assert_eq!(boxes.len(), 1, "one report for the box: {scene:?}");
    let d = boxes[0];
    assert!(!d.blocking && d.message.starts_with("Text box") && d.message.contains("spAutoFit"), "{d:?}");
    assert!(param(d, "hidden_lines") >= 4.0 && param(d, "cut_lines") == 1.0 && param(d, "below_pt") > 80.0, "R01C1 is cut and the lines below it are hidden: {d:?}");
    let cells: Vec<_> = scene.iter().filter(|d| d.node_id.as_deref() != Some(node.as_str())).collect();
    assert!(cells.len() == 1 && param(cells[0], "row") == 2.0 && param(cells[0], "row_height_pt") == 30.0, "the exact row 2 of the box's table: {cells:?}");
    assert_eq!(validated.len(), 2, "{validated:?}");
    assert!(validated.iter().any(|v| v.node_id.as_deref() == Some(node.as_str())), "validate reports the box: {validated:?}");

    let Some(Clipped { reports, validated, .. }) = clipped_reports(&text_box_doc5(&story_table("auto", "b4", 5400), 40, true)) else { return };
    assert!(reports.is_empty() && validated.is_empty(), "the autofit box holds its text: {reports:?}");
}

/// The stories of the fifth matrix whose tables the x tests below read.
const X_STORIES: [(Story, &str); 5] = [(Story::Header, "header"), (Story::Footer, "footer"), (Story::Footnote, "footnote"), (Story::Endnote, "endnote"), (Story::TextBox, "textbox")];

/// `story/*/auto/nil`: in every story the cell text lies 5.40 pt right of the story's text (R01C1 − SAFTER; Word 77.424 − 72.024,
/// the text box 84.984 − 79.584), as in the body.
#[test]
fn word_16_story_table_x() {
    for (story, name) in X_STORIES {
        let Some(got) = product_line_x(&story5(story, "auto", "nil")) else { return };
        let x = got["R01C1"].1 - got["SAFTER"].1;
        assert!((x - 5.40).abs() <= TOL, "story/{name}/auto/nil R01C1 - SAFTER: product {x:.2} pt, Word 5.40 pt");
    }
}

/// Product check of the body's rule in every story (not measured there): a story table with an indent of 360 twips and a left
/// border sz12 starts 18 + 0.75 pt right of the story's text, so its cell text lies 24.15 pt right of it. The frames reach the
/// header, footer, footnote, endnote and text box layouts.
#[test]
fn product_story_tables_take_their_frames() {
    let line = r#"<w:left w:val="single" w:sz="12" w:space="0" w:color="auto"/>"#;
    for (story, name) in X_STORIES {
        let width = if story == Story::TextBox { 5400 } else { 9000 };
        let table = story_table("auto", "nil", width).replacen(r#"<w:left w:val="nil"/>"#, line, 1).replacen(r#"<w:tblInd w:w="0""#, r#"<w:tblInd w:w="360""#, 1);
        let Some(got) = product_line_x(&story5_table(story, &table)) else { return };
        let x = got["R01C1"].1 - got["SAFTER"].1;
        assert!((x - 24.15).abs() <= TOL, "{name}: R01C1 - SAFTER product {x:.2} pt, expected 24.15 pt");
    }
}

// ---------------------------------------------------------------- 6th measurement: EMP, MARK, CELL, HDR6 (word-layout-model-6.jsonl)
//
// docs/office/word-layout-model.md §4.7: a paragraph without runs is one line of its mark's font (`w:pPr/w:rPr` over the paragraph
// style, the table style and the document defaults); the mark does not change a line that has text (record 206). The documents
// are the script's `fam_emp6` ones; B001 is at 83.16 pt in every body case, so each value is Word's AFTER (or R03C1).

/// The script's `styles6`: the document defaults `defaults` (`tnr12`, `cal11`, `mal10`, `calmal10`: ascii Calibri, eastAsia Malgun
/// Gothic, 10 pt), the paragraph style `Big`, the character style `BigChar` and the table style `BigTable`, each 20 pt.
fn styles6(defaults: &str) -> String {
    let (ascii, east_asia, size) = match defaults {
        "tnr12" => (TNR, TNR, 12),
        "cal11" => (CALIBRI, CALIBRI, 11),
        "mal10" => (MALGUN, MALGUN, 10),
        "calmal10" => (CALIBRI, MALGUN, 10),
        other => panic!("defaults {other}"),
    };
    let sz = half(size);
    let big = r#"<w:style w:type="paragraph" w:styleId="Big"><w:name w:val="Big"/><w:basedOn w:val="Normal"/><w:rPr><w:sz w:val="40"/><w:szCs w:val="40"/></w:rPr></w:style><w:style w:type="character" w:styleId="BigChar"><w:name w:val="Big Char"/><w:rPr><w:sz w:val="40"/><w:szCs w:val="40"/></w:rPr></w:style><w:style w:type="table" w:styleId="BigTable"><w:name w:val="Big Table"/><w:basedOn w:val="TableNormal"/><w:rPr><w:sz w:val="40"/><w:szCs w:val="40"/></w:rPr><w:tblPr/></w:style>"#;
    format!(
        r#"{XML_HEAD}<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="{ascii}" w:hAnsi="{ascii}" w:eastAsia="{east_asia}" w:cs="{ascii}"/><w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/><w:lang w:val="en-US" w:eastAsia="ko-KR"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>{big}</w:styles>"#
    )
}

const MALGUN: &str = "Malgun Gothic";

/// A mark of the script's `mark6`: `w:rStyle` `rstyle`, `w:rFonts` (ascii, hAnsi and cs `font`, eastAsia `east_asia`; none when
/// `font` is None), `extra` (`w:position`, `w:vanish`), and the size `size` pt (none when None).
fn mark6(font: Option<&str>, east_asia: Option<&str>, size: Option<u32>, rstyle: Option<&str>, extra: &str) -> String {
    let style = rstyle.map(|s| format!(r#"<w:rStyle w:val="{s}"/>"#)).unwrap_or_default();
    let fonts = font.map(|f| format!(r#"<w:rFonts w:ascii="{f}" w:hAnsi="{f}" w:eastAsia="{}" w:cs="{f}"/>"#, east_asia.unwrap_or(f))).unwrap_or_default();
    let sz = size.map(|s| format!(r#"<w:sz w:val="{0}"/><w:szCs w:val="{0}"/>"#, half(s))).unwrap_or_default();
    format!("<w:rPr>{style}{fonts}{extra}{sz}</w:rPr>")
}

/// A TNR mark of `size` pt.
fn tnr_mark(size: u32) -> String {
    mark6(Some(TNR), None, Some(size), None, "")
}

/// The script's `p6`: a paragraph of the TNR 12 pt run `text` (none: an empty paragraph) and, after a line break, `br`, with the
/// paragraph style `pstyle`, the `w:spacing` attributes `spacing` and the mark `mark`.
fn p6(text: Option<&str>, mark: &str, pstyle: Option<&str>, spacing: Option<&str>, br: Option<&str>) -> String {
    let ppr = format!(
        "{}{}{mark}",
        pstyle.map(|s| format!(r#"<w:pStyle w:val="{s}"/>"#)).unwrap_or_default(),
        spacing.map(|s| format!(r#"<w:spacing w:before="0" w:after="0" {s}/>"#)).unwrap_or_default()
    );
    let mut runs = text.map(|t| run(TNR, 12, t, None)).unwrap_or_default();
    if let Some(br) = br {
        runs.push_str(LINE_BREAK);
        runs.push_str(&run(TNR, 12, br, None));
    }
    let ppr = if ppr.is_empty() { String::new() } else { format!("<w:pPr>{ppr}</w:pPr>") };
    format!("<w:p>{ppr}{runs}</w:p>")
}

/// An empty paragraph with the mark `mark` and nothing else.
fn empty6(mark: &str) -> String {
    p6(None, mark, None, None, None)
}

/// `bytes` with the styles part of [`styles6`] `defaults`.
fn restyle6(bytes: &[u8], defaults: &str) -> Vec<u8> {
    let mut package = Package::open(bytes).unwrap();
    package.set_part("word/styles.xml", styles6(defaults).into_bytes()).unwrap();
    package.encode().unwrap()
}

/// The script's `framed6` document: B001, `test`, AFTER (every token paragraph with a TNR 12 pt mark), the defaults `defaults`.
fn framed6(test: &str, defaults: &str) -> Vec<u8> {
    let mark = tnr_mark(12);
    let body = format!("{}{test}{}", p6(Some("B001 before"), &mark, None, None, None), p6(Some("AFTER line"), &mark, None, None, None));
    restyle6(&package5(&body, None, None, None), defaults)
}

/// The script's `cell_table6`: three automatic rows of one 9000 twip cell without lines, R01C1, the paragraphs `paras`, R03C1, the
/// table style `style`.
fn cell_table6(paras: String, style: Option<&str>) -> String {
    let mark = tnr_mark(12);
    let row = |paras: String| Row3 { trpr: String::new(), prex: Vec::new(), cells: vec![Cell3::new(paras)] };
    let rows = [row(p6(Some("R01C1 text"), &mark, None, None, None)), row(paras), row(p6(Some("R03C1 text"), &mark, None, None, None))];
    table3(&rows, &[9000], &hedges(None, None, None), style, "")
}

/// Word's AFTER − B001 of the EMP cases (`emp/<name>`, docDefaults TNR 12): 13.82 for the token line plus the empty paragraph.
fn emp_cases() -> Vec<(&'static str, String, f64)> {
    let m = |font: Option<&str>, ea: Option<&str>, size: Option<u32>, rstyle: Option<&str>, extra: &str| mark6(font, ea, size, rstyle, extra);
    vec![
        ("ref", String::new(), 96.98),
        ("plain", "<w:p/>".into(), 110.78),
        ("plain3", "<w:p/><w:p/><w:p/>".into(), 138.38),
        ("sz24", empty6(&tnr_mark(24)), 124.58),
        ("sz8", empty6(&tnr_mark(8)), 106.22),
        ("cal11", empty6(&m(Some(CALIBRI), None, Some(11), None, "")), 110.42),
        ("mal12", empty6(&m(Some(MALGUN), None, Some(12), None, "")), 117.74),
        ("ea_mal12", empty6(&m(Some(TNR), Some(MALGUN), Some(12), None, "")), 110.78),
        ("pstyle20", p6(None, "", Some("Big"), None, None), 120.02),
        ("pstyle20_mark8", p6(None, &m(None, None, Some(8), None, ""), Some("Big"), None, None), 106.22),
        ("rstyle20", empty6(&m(None, None, None, Some("BigChar"), "")), 120.02),
        ("m150", p6(None, "", None, Some(r#"w:line="360" w:lineRule="auto""#), None), 117.62),
        ("m150_sz24", p6(None, &tnr_mark(24), None, Some(r#"w:line="360" w:lineRule="auto""#), None), 138.38),
        ("atleast10_sz24", p6(None, &tnr_mark(24), None, Some(r#"w:line="200" w:lineRule="atLeast""#), None), 124.58),
        ("exact20_sz24", p6(None, &tnr_mark(24), None, Some(r#"w:line="400" w:lineRule="exact""#), None), 117.02),
        ("pos6", empty6(&m(Some(TNR), None, Some(12), None, r#"<w:position w:val="12"/>"#)), 114.14),
    ]
}

/// EMP: an empty paragraph is one line of its mark's font and size, by the mark's own `w:rPr` (`sz24` 27.60, `sz8` 9.24, `cal11`
/// 13.44, `mal12` 20.76; an East Asian face beside a TNR ascii face is TNR, `ea_mal12` 13.80), its paragraph style (`pstyle20`
/// 23.04, a mark size over it wins: 9.24), its character style (`rstyle20` 23.04) and the document defaults (`plain` 13.80, three
/// of them 41.40). The paragraph's line rule applies to that line (`m150` 20.64, `m150_sz24` 41.40, `atleast10_sz24` 27.60,
/// `exact20_sz24` 20.04). A mark raised 6 pt makes a line from the raised box's top down to the baseline (`pos6` 17.16 = 11.16 + 6:
/// the raised box ends above the baseline, so the line has no descent).
#[test]
fn word_16_empty_paragraph_is_a_line_of_its_mark() {
    for (name, test, after) in emp_cases() {
        let bytes = framed6(&test, "tnr12");
        let Some(got) = product_baselines(&bytes) else { return };
        let product = got["AFTER"].1 - got["B001"].1;
        let word = after - 83.16;
        assert!((product - word).abs() <= TOL_TABLE, "emp/{name}: AFTER − B001 product {product:.2} pt, Word {word:.2} pt");
    }
}

/// EMP with other document defaults: an empty paragraph without a mark of its own is a line of the defaults' font (`cal11` 13.44,
/// `mal10` 17.28); with an ascii Calibri and an East Asian Malgun Gothic face it is Calibri's (`calmal10` 12.24).
#[test]
fn word_16_empty_paragraph_takes_the_document_defaults() {
    for (defaults, after) in [("cal11", 110.42), ("mal10", 114.26), ("calmal10", 109.22)] {
        for (name, test, value) in [("ref", "", 96.98), ("plain", "<w:p/>", after)] {
            let bytes = framed6(test, defaults);
            let Some(got) = product_baselines(&bytes) else { return };
            let product = got["AFTER"].1 - got["B001"].1;
            let word = value - 83.16;
            assert!((product - word).abs() <= TOL_TABLE, "emp/def_{defaults}/{name}: AFTER − B001 product {product:.2} pt, Word {word:.2} pt");
        }
    }
}

/// tests/word-oracle/mark_slot_cases.py (record 311): a `w:rFonts` that names only some slots leaves the others to the style below.
/// The test paragraph has the paragraph style `Mal` (맑은 고딕 10 pt in every slot) under TNR 12 defaults. An empty paragraph whose
/// mark names only hAnsi and cs (the corpus file kr-rheum__14) or only eastAsia as 바탕 is a 맑은 고딕 line (AFTER − B001 31.10, as
/// with no mark font); so is the ASCII text of a run that names only hAnsi. Only an ascii 바탕 makes a 바탕 line (26.78). A run of
/// U+00A0 (the file's table cell) takes the hAnsi slot: 바탕 when the run names it (with or without `w:hint="eastAsia"`), 맑은 고딕
/// under an ascii-only 바탕; with ASCII text beside it the line stays 맑은 고딕.
#[test]
fn word_16_font_slots_a_run_does_not_name_come_from_its_style() {
    const FONTS: &[&str] = &["Times New Roman", "Malgun Gothic", "Batang"];
    if !Product::new().has_fonts("word_16_font_slots_a_run_does_not_name_come_from_its_style", FONTS) {
        return;
    }
    let style = r#"<w:style w:type="paragraph" w:styleId="Mal"><w:name w:val="Mal"/><w:basedOn w:val="Normal"/><w:rPr><w:rFonts w:ascii="맑은 고딕" w:hAnsi="맑은 고딕" w:eastAsia="맑은 고딕" w:cs="맑은 고딕"/><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr></w:style>"#;
    let token = |text: &str| {
        let f = format!(r#"<w:rFonts w:ascii="{TNR}" w:hAnsi="{TNR}" w:eastAsia="{TNR}" w:cs="{TNR}"/><w:sz w:val="24"/><w:szCs w:val="24"/>"#);
        format!(r#"<w:p><w:pPr><w:rPr>{f}</w:rPr></w:pPr><w:r><w:rPr>{f}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
    };
    let text = |rpr: &str| format!(r#"<w:r>{rpr}<w:t xml:space="preserve">T001 text</w:t></w:r>"#);
    let nbsp = |fonts: &str, t: &str| format!(r#"<w:r><w:rPr>{fonts}</w:rPr><w:t xml:space="preserve">{t}</w:t></w:r>"#);
    let test = |mark: &str, runs: &str| {
        let mark = if mark.is_empty() { String::new() } else { format!("<w:rPr>{mark}</w:rPr>") };
        format!(r#"<w:p><w:pPr><w:pStyle w:val="Mal"/>{mark}</w:pPr>{runs}</w:p>"#)
    };
    let cases = [
        ("e_none", test("", ""), 31.10),
        ("e_hansi", test(r#"<w:rFonts w:hAnsi="바탕" w:cs="굴림"/>"#, ""), 31.10),
        ("e_ea", test(r#"<w:rFonts w:eastAsia="바탕"/>"#, ""), 31.10),
        ("e_ascii", test(r#"<w:rFonts w:ascii="바탕"/>"#, ""), 26.78),
        ("t_none", test("", &text("")), 31.10),
        ("t_hansi", test("", &text(r#"<w:rPr><w:rFonts w:hAnsi="바탕"/></w:rPr>"#)), 31.10),
        ("t_ascii", test("", &text(r#"<w:rPr><w:rFonts w:ascii="바탕"/></w:rPr>"#)), 26.78),
        ("n_none", test("", &nbsp("", "\u{a0}")), 31.10),
        ("n_hansi", test("", &nbsp(r#"<w:rFonts w:hAnsi="바탕"/>"#, "\u{a0}")), 26.78),
        ("n_hint", test("", &nbsp(r#"<w:rFonts w:hAnsi="바탕" w:hint="eastAsia"/>"#, "\u{a0}")), 26.78),
        ("n_ascii", test("", &nbsp(r#"<w:rFonts w:ascii="바탕"/>"#, "\u{a0}")), 31.10),
        ("n_mixed", test("", &nbsp(r#"<w:rFonts w:hAnsi="바탕"/>"#, "T001\u{a0}text")), 31.10),
    ];
    for (name, body, word) in cases {
        let bytes = package_styled(&format!("{}{body}{}", token("B001 before"), token("AFTER line")), TNR, 12, style);
        let Some(got) = product_baselines(&bytes) else { return };
        let product = got["AFTER"].1 - got["B001"].1;
        assert!((product - word).abs() <= TOL_TABLE, "ms/{name}: AFTER − B001 product {product:.2} pt, Word {word:.2} pt");
    }
}

/// `mark_slot_cases.py` round 7 (record 311, kr-nts__13): a run of ① or ■ under a style naming only ascii and eastAsia (바탕) takes
/// the hAnsi face. With no `w:docDefaults` that is the Normal template's 맑은 고딕 (AFTER − B001 31.10, U+00A0 too); a U+00A0 under
/// document defaults naming hAnsi Times New Roman, or naming only ascii (TNR or 맑은 고딕), is Word's Times New Roman (25.34). ASCII
/// text keeps the style's ascii 바탕 (26.78), and so does ① when the run names hAnsi 바탕. Under a TNR hAnsi Word draws ① in
/// Cambria Math (25.58) and ⑴ and ⓐ in MS Gothic, with the line of an East Asian face (26.78, record 313).
#[test]
fn word_16_hansi_text_takes_the_hansi_face_or_words_default() {
    const FONTS: &[&str] = &["Times New Roman", "Malgun Gothic", "Batang", "Cambria Math", "MS Gothic"];
    if !Product::new().has_fonts("word_16_hansi_text_takes_the_hansi_face_or_words_default", FONTS) {
        return;
    }
    let sp = r#"<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>"#;
    let token = |text: &str| {
        let f = format!(r#"<w:rFonts w:ascii="{TNR}" w:hAnsi="{TNR}" w:eastAsia="{TNR}" w:cs="{TNR}"/><w:sz w:val="24"/><w:szCs w:val="24"/>"#);
        format!(r#"<w:p><w:pPr>{sp}<w:rPr>{f}</w:rPr></w:pPr><w:r><w:rPr>{f}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
    };
    let test = |text: &str, fonts: &str| {
        format!(r#"<w:p><w:pPr><w:pStyle w:val="Bat"/>{sp}</w:pPr><w:r><w:rPr>{fonts}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
    };
    let styles = |defaults: &str| {
        let dd = if defaults.is_empty() { String::new() } else { format!("<w:docDefaults><w:rPrDefault><w:rPr>{defaults}</w:rPr></w:rPrDefault></w:docDefaults>") };
        format!(
            r#"{XML_HEAD}<w:styles {W}>{dd}<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style><w:style w:type="paragraph" w:styleId="Bat"><w:name w:val="Bat"/><w:basedOn w:val="Normal"/><w:rPr><w:rFonts w:ascii="바탕" w:eastAsia="바탕"/><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr></w:style></w:styles>"#
        )
    };
    let all_tnr = format!(r#"<w:rFonts w:ascii="{TNR}" w:hAnsi="{TNR}" w:eastAsia="{TNR}" w:cs="{TNR}"/>"#);
    let cases = [
        ("h_circ", test("\u{2460}", ""), String::new(), 31.10),
        ("h_square", test("\u{25a0}", r#"<w:rFonts w:ascii="돋움"/>"#), String::new(), 31.10),
        ("h_ascii", test("T001 text", ""), String::new(), 26.78),
        ("h_named", test("\u{2460}", r#"<w:rFonts w:hAnsi="바탕"/>"#), String::new(), 26.78),
        ("h_nb", test("\u{a0}", ""), String::new(), 31.10),
        ("h_dd_tnr_nb", test("\u{a0}", ""), all_tnr.clone(), 25.34),
        ("h_dd_noh_nb", test("\u{a0}", ""), format!(r#"<w:rFonts w:ascii="{TNR}"/>"#), 25.34),
        ("h_dd_noh_mal_nb", test("\u{a0}", ""), r#"<w:rFonts w:ascii="맑은 고딕"/>"#.to_string(), 25.34),
        ("h_dd_tnr", test("\u{2460}", ""), all_tnr.clone(), 25.58),
        ("h_dd_noh", test("\u{2460}", ""), format!(r#"<w:rFonts w:ascii="{TNR}"/>"#), 25.58),
        ("h_dd_noh_mal", test("\u{2460}", ""), r#"<w:rFonts w:ascii="맑은 고딕"/>"#.to_string(), 25.58),
        ("h_dd_tnr_paren", test("\u{2474}", ""), all_tnr.clone(), 26.78),
        ("h_dd_tnr_letter", test("\u{24d0}", ""), all_tnr.clone(), 26.78),
    ];
    for (name, body, defaults, word) in cases {
        let mut package = Package::open(&package_styled(&format!("{}{body}{}", token("B001 before"), token("AFTER line")), TNR, 12, "")).unwrap();
        package.set_part("word/styles.xml", styles(&defaults).into_bytes()).unwrap();
        let Some(got) = product_baselines(&package.encode().unwrap()) else { return };
        let product = got["AFTER"].1 - got["B001"].1;
        assert!((product - word).abs() <= TOL_TABLE, "ms/{name}: AFTER − B001 product {product:.2} pt, Word {word:.2} pt");
    }
}

/// MARK: a mark larger (24 pt, also under the last of two lines), smaller (8 pt) or of another font (Malgun Gothic 12 pt) than the
/// paragraph's text does not move its lines (L001 96.98, AFTER 110.78 as `ref`).
#[test]
fn word_16_mark_does_not_change_a_line_with_text() {
    let cases = [
        ("big24", tnr_mark(24), None, 110.78),
        ("big24_2lines", tnr_mark(24), Some("L002 text"), 124.58),
        ("small8", tnr_mark(8), None, 110.78),
        ("mal12", mark6(Some(MALGUN), None, Some(12), None, ""), None, 110.78),
    ];
    for (name, mark, br, after) in cases {
        let bytes = framed6(&p6(Some("L001 text"), &mark, None, None, br), "tnr12");
        let mut word = vec![("B001", 83.16), ("L001", 96.98)];
        if br.is_some() {
            word.push(("L002", 110.78));
        }
        word.push(("AFTER", after));
        let Some(got) = product_baselines(&bytes) else { return };
        for pair in word.windows(2) {
            let [(a, wa), (b, wb)] = [pair[0], pair[1]];
            let product = got[b].1 - got[a].1;
            assert!((product - (wb - wa)).abs() <= TOL, "mark/{name}: {b} − {a} product {product:.2} pt, Word {:.2} pt", wb - wa);
        }
    }
}

/// CELL: an empty cell paragraph in an automatic row is a line of its mark (R03C1 − R01C1: `plain` 27.60, `sz24` 41.40), and of the
/// table style's run properties when it has no mark (`tstyle20`, 20 pt: 36.84); a mark under text does not move it (`text_mark24`).
#[test]
fn word_16_empty_cell_paragraph_is_a_line_of_its_mark() {
    let mark = tnr_mark(12);
    let cases = [
        ("plain", "<w:p/>".to_owned(), None, 124.58),
        ("sz24", empty6(&tnr_mark(24)), None, 138.38),
        ("tstyle20", "<w:p/>".to_owned(), Some("BigTable"), 133.82),
        ("text_mark24", p6(Some("R02C1 text"), &tnr_mark(24), None, None, None), None, 124.58),
    ];
    for (name, paras, style, r03) in cases {
        let table = cell_table6(paras, style);
        let body = format!("{}{table}{}", p6(Some("B001 before"), &mark, None, None, None), p6(Some("AFTER line"), &mark, None, None, None));
        let bytes = restyle6(&package5(&body, None, None, None), "tnr12");
        let Some(got) = product_baselines(&bytes) else { return };
        for (key, word) in [("R01C1", 96.98), ("R03C1", r03), ("AFTER", r03 + 13.80)] {
            let product = got[key].1 - got["B001"].1;
            assert!((product - (word - 83.16)).abs() <= TOL_TABLE, "cell/{name}: {key} − B001 product {product:.2} pt, Word {:.2} pt", word - 83.16);
        }
    }
}

/// HDR6: a header of an exact 30 pt row and a last empty paragraph whose mark is 24 pt (B001 104.18) or whose paragraph style is
/// 20 pt (99.62): the body starts at 35.40 + 30 + the mark's line + 11.16.
#[test]
fn word_16_header_last_empty_paragraph_is_a_line_of_its_mark() {
    for (name, last, b001) in [("sz24", empty6(&tnr_mark(24)), 104.18), ("pstyle20", p6(None, "", Some("Big"), None, None), 99.62)] {
        let bytes = restyle6(&hht5(false, "exact", 30, "nil", 1, &last), "tnr12");
        let Some(got) = product_baselines(&bytes) else { return };
        let (page, y) = got["B001"];
        assert_eq!(page, 1, "hdr/{name}: B001 page");
        assert!((y - b001).abs() <= TOL_TABLE, "hdr/{name}: B001 product {y:.2} pt, Word {b001:.2} pt");
    }
}

// ---------------------------------------------------------------- 7th measurement: TSHD (word-layout-model-7.jsonl, §4.9)

/// `tshd/<name>` of the script's `fam_tshd7`: `B001` with 160 twips after it, the 6 x 4 table `crate::styles::tshd::table` of
/// the table style `style` with the look `look` and the direct cell shadings `direct`, and `AFTER`; the styles part holds the
/// script's `TSHD_STYLES`.
fn tshd7(style: &str, look: &str, direct: &[((usize, usize), String)]) -> Vec<u8> {
    use crate::styles::tshd;
    let table = tshd::table(Some(style), look, direct, None).replacen(&format!("<w:tbl {}>", tshd::NS), "<w:tbl>", 1);
    framed(&table, &tshd::styles_extra(tshd::Styles::Tshd, false))
}

/// The fills of the cell rectangles on the first page, row by row from the top and left to right: `RRGGBB`, or `-` for no fill,
/// rows of four joined by ` / ` (the form of the style tests).
fn tshd_scene_fills(scene: &RenderScene) -> String {
    let mut cells: Vec<(Rect, String)> = scene.pages[0]
        .primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::Shape { bounds, style, .. } => Some((*bounds, style.fill.clone())),
            _ => None,
        })
        .collect();
    cells.sort_by_key(|(b, _)| (b.y, b.x));
    let fill = |f: &str| if f == "none" { "-".to_owned() } else { f.trim_start_matches('#').to_ascii_uppercase() };
    cells.chunks(4).map(|row| row.iter().map(|(_, f)| fill(f)).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join(" / ")
}

const TSHD_ALL_ALL: &str = "000080 FF0000 FF0000 008000 / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 800000 00FF00 00FF00 808000";
const TSHD_DIRECT_ALL: &str = "404040 FF0000 FF0000 008000 / 0000FF - - FF00FF / 0000FF D9D9D9 00FFFF FF00FF / 0000FF FFFFFF D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 800000 00FF00 00FF00 808000";

/// `tshd/all/all`: every cell takes its layer's colour (Word's last PDF fill rectangle over each cell's centre). The corners win
/// over the first and last row, the rows over the columns, and the style's own D9D9D9 fills the middle; `wholeTable` (EEEEEE)
/// is not painted and the style gives no band size, so no band shows. Word's mean grey of R02C2 is 216.7 (D9D9D9).
#[test]
fn word_16_table_style_shading_fills_the_cells() {
    let Some(scene) = product_scene(&tshd7("AllCond", "all", &[])) else { return };
    assert_eq!(tshd_scene_fills(&scene), TSHD_ALL_ALL, "tshd/all/all cell fills");
    // R02C2: x 184.61 to 297.07, y 123.86 to 153.86 in Word.
    let grey = mean_grey(&scene, [200.0, 130.0, 80.0, 16.0]);
    assert!((grey - 217.0).abs() <= 3.0, "tshd/all/all R02C2 grey {grey:.1}, Word 216.7");
}

/// `tshd/direct/all`: a cell's own `w:shd` wins over the table style, a corner too (R01C1 404040). `w:fill="auto"` (R02C2) and
/// `w:shd` without `w:fill` (R02C3) clear the style's colour, `w:val="nil"` (R03C2) lets it show, `solid` paints `w:color`
/// (R03C3 00FFFF), and FFFFFF paints white (R04C2).
#[test]
fn word_16_direct_cell_shading_wins_over_the_table_style() {
    let Some(scene) = product_scene(&tshd7("AllCond", "all", &crate::styles::tshd::direct_all())) else { return };
    assert_eq!(tshd_scene_fills(&scene), TSHD_DIRECT_ALL, "tshd/direct/all cell fills");
    // R02C2 shows the white page.
    let grey = mean_grey(&scene, [200.0, 130.0, 80.0, 16.0]);
    assert!((grey - 255.0).abs() <= 3.0, "tshd/direct/all R02C2 grey {grey:.1}, Word 255");
}

/// Product check (not a Word value): the table-style colours live in the model's `TableCell.fill` only. Saving after an edit of the
/// body writes no `w:shd` that the file did not have, and the reopened file gives the same cell colours.
#[test]
fn product_table_style_shading_is_not_saved_into_the_cells() {
    use designllm_contracts::{EngineAdapter, EngineContext, FlowBlock, Operation};
    let product = Product::new();
    let assets = Assets::default();
    let document_xml = |bytes: &[u8]| String::from_utf8(Package::open(bytes).unwrap().part("word/document.xml").unwrap().to_vec()).unwrap();
    let fills = |artifact: &designllm_contracts::Artifact| {
        let document = crate::engine::document_of(artifact).unwrap();
        let table = document.sections.iter().flat_map(|s| &s.blocks).find_map(|b| match b {
            FlowBlock::Table(t) => Some(t.clone()),
            _ => None,
        });
        let table = table.expect("the document has a table");
        let fill = |f: &Option<String>| f.as_deref().map_or("-".to_owned(), |f| f.trim_start_matches('#').to_owned());
        table.rows.iter().map(|row| row.iter().map(|c| fill(&c.fill)).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join(" / ")
    };
    for (name, direct, word) in [("all/all", Vec::new(), TSHD_ALL_ALL), ("direct/all", crate::styles::tshd::direct_all(), TSHD_DIRECT_ALL)] {
        let bytes = tshd7("AllCond", "all", &direct);
        let artifact = product.open(&bytes, &assets).unwrap();
        assert_eq!(fills(&artifact), word, "tshd/{name}: model cell fills");
        let mut b001 = None;
        designllm_flow::tree::for_each_paragraph(crate::engine::document_of(&artifact).unwrap(), |p| {
            if b001.is_none() && p.runs.iter().map(|r| r.text.as_str()).collect::<String>().starts_with("B001") {
                b001 = Some(p.id.clone());
            }
        });
        let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
        let operation = Operation::SetText { node_id: b001.expect("B001"), text: "B001 edited".into() };
        let changed = crate::engine::DocxEngine.prepare_change(&artifact, &[operation], &ctx).expect("the edit applies").artifact;
        let saved = product.save(&changed, &assets).unwrap();
        let (before, after) = (document_xml(&bytes), document_xml(&saved));
        assert!(after.contains("B001 edited"), "tshd/{name}: the edit is saved");
        assert_eq!(after.matches("<w:shd ").count(), before.matches("<w:shd ").count(), "tshd/{name}: w:shd elements in the saved body\n{after}");
        let reopened = product.open(&saved, &assets).unwrap();
        assert_eq!(fills(&reopened), word, "tshd/{name}: reopened cell fills");
    }
}

// ---------------------------------------------------------------- 7th measurement: PAGE (word-layout-model-7.jsonl, §4.10)
//
// Word's PDF draws the page colour (`w:background`) as a page-size rectangle, the first fill of every page, with
// `w:displayBackgroundShape` on or off and in compatibility mode 14 too; the header, the cell shading and the text are drawn over
// it (record 209).

const PAGE_YELLOW: &str = r#"<w:background w:color="FFFF00"/>"#;
/// The script's VML case: the VML fill colour 00FFFF beside `w:color` FFFF00.
const PAGE_VML: &str = r##"<w:background w:color="FFFF00"><v:background id="_x0000_s1025" o:bwmode="white" fillcolor="#00ffff"><v:fill color2="#00ffff"/></v:background></w:background>"##;

/// `page/<name>` of the script's `fam_page7` without its picture behind the text (the test package has no image part): the
/// header `H001 header`, `B001` with 160 twips after it, an exact 40 pt row of two empty 4500 twip cells (E0E0E0 and unshaded, no
/// lines), `AFTER`, a page break and `P2L1` on page 2. The document's `w:background` is `background`; the settings turn
/// `w:displayBackgroundShape` on when `display` and give the compatibility mode `mode`.
fn page7(background: &str, display: bool, mode: u32) -> Vec<u8> {
    let before = paragraph(r#"w:before="0" w:after="160" w:line="240" w:lineRule="auto""#, &run(TNR, 12, "B001 before", None));
    let trpr = r#"<w:trPr><w:trHeight w:val="800" w:hRule="exact"/></w:trPr>"#.to_owned();
    let cells = vec![Cell3 { pr: SHD_E0.to_owned(), ..Cell3::new(String::new()) }, Cell3::new(String::new())];
    let table = table3(&[Row3 { trpr, prex: Vec::new(), cells }], &[4500, 4500], &hedges(None, None, None), None, "");
    let page_break = r#"<w:p><w:r><w:br w:type="page"/></w:r></w:p>"#;
    let body = format!("{before}{table}{}{page_break}{}", line_para("AFTER line"), line_para("P2L1 second page"));
    let mut package = Package::open(&package5(&body, Some(&line_para("H001 header")), None, None)).unwrap();
    let text = |package: &Package, name: &str| String::from_utf8(package.part(name).unwrap().to_vec()).unwrap();
    let document = text(&package, "word/document.xml").replacen("<w:body>", &format!("{background}<w:body>"), 1);
    let mut settings = text(&package, "word/settings.xml").replacen(r#"w:val="15""#, &format!(r#"w:val="{mode}""#), 1);
    if display {
        settings = settings.replacen("<w:compat>", "<w:displayBackgroundShape/><w:compat>", 1);
    }
    package.set_part("word/document.xml", document.into_bytes()).unwrap();
    package.set_part("word/settings.xml", settings.into_bytes()).unwrap();
    package.encode().unwrap()
}

/// The PAGE cases: name, `w:background`, `w:displayBackgroundShape`, compatibility mode, and the colour of Word's first fill of
/// every page (`None`: no page rectangle), with its RGB as Word's PDF shows it.
fn page_cases() -> Vec<(&'static str, &'static str, bool, u32, Option<(&'static str, [f64; 3])>)> {
    let yellow = Some(("#FFFF00", [255.0, 255.0, 0.0]));
    vec![
        ("yellow/on", PAGE_YELLOW, true, 15, yellow),
        ("yellow/off", PAGE_YELLOW, false, 15, yellow),
        ("white/on", r#"<w:background w:color="FFFFFF"/>"#, true, 15, Some(("#FFFFFF", [255.0; 3]))),
        ("auto/on", r#"<w:background w:color="auto"/>"#, true, 15, None),
        ("theme/on", r#"<w:background w:themeColor="accent1"/>"#, true, 15, Some(("#4472C4", [68.0, 113.0, 196.0]))),
        ("vml/on", PAGE_VML, true, 15, Some(("#00FFFF", [0.0, 255.0, 255.0]))),
        ("yellow/on/c14", PAGE_YELLOW, true, 14, yellow),
    ]
}

/// The fill of a page-size rectangle without a line on `page`, by its index among the page's primitives.
fn page_fills(page: &designllm_contracts::RenderPage) -> Vec<(usize, String)> {
    let whole = Rect { x: 0, y: 0, width: page.size.width, height: page.size.height };
    page.primitives
        .iter()
        .enumerate()
        .filter_map(|(i, p)| match p {
            Primitive::Shape { bounds, style, .. } if *bounds == whole && style.stroke_width == 0 => Some((i, style.fill.clone())),
            _ => None,
        })
        .collect()
}

/// The mean R, G, B (0 to 255) of page `page` of `scene` drawn by the product renderer at 288 dpi inside `(x0, y0, x1, y1)` (pt),
/// as the script's `region_rgb` reads Word's PDF.
fn mean_rgb(scene: &RenderScene, page: usize, (x0, y0, x1, y1): (f64, f64, f64, f64)) -> [f64; 3] {
    let product = Product::new();
    let mut one = scene.clone();
    one.pages = vec![scene.pages[page].clone()];
    let emu = |v: f64| (v * EMU_PER_PT as f64).round() as i64;
    let area = Rect { x: emu(x0), y: emu(y0), width: emu(x1 - x0), height: emu(y1 - y0) };
    let pixels = product.renderer.raster_region(&one, &RenderProfile { dpi: 288, transparent: false }, Some(area), &Assets::default()).expect("the page draws");
    let mut sums = [0.0; 3];
    let count = pixels.rgba_premultiplied.len() / 4;
    for p in pixels.rgba_premultiplied.chunks_exact(4) {
        for k in 0..3 {
            sums[k] += f64::from(p[k]);
        }
    }
    sums.map(|s| s / count.max(1) as f64)
}

/// `scene` without its page colour rectangles (the page-size fills put first on each page).
fn without_page_color(scene: &RenderScene) -> RenderScene {
    let mut bare = scene.clone();
    for page in &mut bare.pages {
        if page_fills(page).first().is_some_and(|(i, _)| *i == 0) {
            page.primitives.remove(0);
        }
    }
    bare
}

/// PAGE: the page colour is the first primitive of both pages, a page-size rectangle without a line and without a node (FFFF00 with
/// `w:displayBackgroundShape` on or off and in mode 14, FFFFFF, accent1 without a theme part 4472C4, the VML fill 00FFFF over
/// `w:color` FFFF00); `w:color="auto"` draws none. No page colour is reported as not drawn.
#[test]
fn word_16_page_color_is_the_first_fill_of_every_page() {
    for (name, background, display, mode, word) in page_cases() {
        let Some(scene) = product_scene(&page7(background, display, mode)) else { return };
        assert_eq!(scene.pages.len(), 2, "page/{name}: pages");
        for (k, page) in scene.pages.iter().enumerate() {
            let fills = page_fills(page);
            match word {
                Some((color, _)) => {
                    assert_eq!(fills, vec![(0, color.to_owned())], "page/{name}: page {} page-size fills", k + 1);
                    assert!(matches!(&page.primitives[0], Primitive::Shape { node_id, .. } if node_id.is_empty()), "page/{name}: the page colour has no node");
                }
                None => assert!(fills.is_empty(), "page/{name}: page {} has no page-size fill: {fills:?}", k + 1),
            }
            let header = page.primitives.iter().any(|p| matches!(p, Primitive::Text { text, .. } if text.starts_with("H001")));
            assert!(header, "page/{name}: page {} draws the header", k + 1);
            assert!(page.source_map.iter().all(|r| !r.node_id.is_empty()), "page/{name}: no source region without a node");
        }
        let reported = scene.diagnostics.iter().any(|d| d.code == designllm_contracts::page_losses::PAGE_BACKGROUND_NOT_RENDERED);
        assert!(!reported, "page/{name}: the page background is not reported as not drawn");
    }
}

/// PAGE regions (the script's `PAGE_REGIONS7`, Word's RGB at 72 dpi): the margin, the unshaded cell and the blank body show the
/// page colour on page 1, and the same regions on page 2 (no table there); the E0E0E0 cell covers it (Word 223, the product 224).
#[test]
fn word_16_page_color_shows_around_and_under_unshaded_cells() {
    let regions = [("margin", (10.0, 10.0, 50.0, 50.0)), ("cell_plain", (310.0, 105.0, 510.0, 128.0)), ("body_blank", (100.0, 600.0, 500.0, 700.0))];
    let shaded = (150.0, 105.0, 290.0, 128.0);
    for (name, background, display, mode, word) in page_cases() {
        let Some(scene) = product_scene(&page7(background, display, mode)) else { return };
        let ground = word.map_or([255.0; 3], |(_, rgb)| rgb);
        let close = |got: [f64; 3], want: [f64; 3]| got.iter().zip(want).all(|(g, w)| (g - w).abs() <= 3.0);
        for page in 0..2 {
            for (region, rect) in regions.iter().copied().chain([("cell_shaded", shaded)]) {
                let want = if page == 0 && region == "cell_shaded" { [223.0; 3] } else { ground };
                let got = mean_rgb(&scene, page, rect);
                assert!(close(got, want), "page/{name}: p{}/{region} product {got:?}, Word {want:?}", page + 1);
            }
        }
    }
}

/// Product check (not a Word value): the page colour takes no hit. Every point hits on `page/yellow/on` what it hits without the
/// page colour (the text, the cell, nothing in the margin), and the line of B001 gives a text position.
#[test]
fn product_page_color_is_not_hit() {
    use designllm_contracts::{Point, RenderProvider};
    let Some(scene) = product_scene(&page7(PAGE_YELLOW, true, 15)) else { return };
    let bare = without_page_color(&scene);
    let product = Product::new();
    let emu = |(x, y): (f64, f64)| Point { x: (x * EMU_PER_PT as f64) as i64, y: (y * EMU_PER_PT as f64) as i64 };
    let hit = |scene: &RenderScene, at: (f64, f64)| product.renderer.hit_test(&scene.pages[0], emu(at)).unwrap();
    for at in [(100.0, 80.0), (400.0, 115.0), (200.0, 115.0), (30.0, 30.0), (100.0, 44.0), (300.0, 650.0), (590.0, 840.0)] {
        assert_eq!(format!("{:?}", hit(&scene, at)), format!("{:?}", hit(&bare, at)), "hit at {at:?} pt");
    }
    let text = hit(&scene, (100.0, 80.0)).expect("B001's line is hit");
    assert!(!text.node_id.is_empty() && text.position.is_some(), "B001's line gives a text position: {text:?}");
    assert!(hit(&scene, (300.0, 650.0)).is_none_or(|h| !h.node_id.is_empty()), "the page colour is not hit");
}

/// Product check (not a Word value): the quality metrics take the page colour as the ground of the text and not as content. The
/// whitespace and overlaps are those without it; the black text's contrast is measured on FFFF00 (19.56) instead of white (21).
#[test]
fn product_page_color_is_the_ground_of_the_quality_metrics() {
    let Some(scene) = product_scene(&page7(PAGE_YELLOW, true, 15)) else { return };
    let bare = without_page_color(&scene);
    let (colored, white) = (designllm_quality::scene_metrics(&scene, &[]), designllm_quality::scene_metrics(&bare, &[]));
    for (c, w) in colored.iter().zip(&white) {
        assert_eq!((c.whitespace_ratio, c.overlap_count, c.clipped_count), (w.whitespace_ratio, w.overlap_count, w.clipped_count), "page {}", c.page_index + 1);
        assert_eq!(c.min_contrast_ratio, Some(19.56), "page {}: black on FFFF00", c.page_index + 1);
        assert_eq!(w.min_contrast_ratio, Some(21.0), "page {}: black on white", w.page_index + 1);
    }
}

/// Product check (not a Word value): saving after an edit of the body keeps `w:background` byte for byte, and the reopened file
/// draws the same page colour.
#[test]
fn product_page_background_is_kept_on_save() {
    use designllm_contracts::{EngineAdapter, EngineContext, Operation};
    let product = Product::new();
    let assets = Assets::default();
    let background_of = |bytes: &[u8]| {
        let xml = String::from_utf8(Package::open(bytes).unwrap().part("word/document.xml").unwrap().to_vec()).unwrap();
        let start = xml.find("<w:background").expect("w:background");
        xml[start..xml.find("<w:body>").expect("w:body")].to_owned()
    };
    for (background, color) in [(PAGE_YELLOW, "#FFFF00"), (PAGE_VML, "#00FFFF")] {
        let bytes = page7(background, true, 15);
        let artifact = product.open(&bytes, &assets).unwrap();
        let mut b001 = None;
        designllm_flow::tree::for_each_paragraph(crate::engine::document_of(&artifact).unwrap(), |p| {
            if b001.is_none() && p.runs.iter().map(|r| r.text.as_str()).collect::<String>().starts_with("B001") {
                b001 = Some(p.id.clone());
            }
        });
        let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
        let operation = Operation::SetText { node_id: b001.expect("B001"), text: "B001 edited".into() };
        let changed = crate::engine::DocxEngine.prepare_change(&artifact, &[operation], &ctx).expect("the edit applies").artifact;
        let saved = product.save(&changed, &assets).unwrap();
        assert_eq!(background_of(&saved), background_of(&bytes), "{color}: w:background in the saved body");
        let reopened = product.open(&saved, &assets).unwrap();
        let scene = product.layout(&reopened, &assets).unwrap();
        for page in &scene.pages {
            assert_eq!(page_fills(page), vec![(0, color.to_owned())], "{color}: the reopened file's page colour");
        }
    }
}

/// Product check (not a Word value): a VML gradient fill is not drawn (no page rectangle) and stays a blocking loss of a PDF export
/// unless allowed; a drawn page colour is no loss.
#[test]
fn product_page_gradient_is_reported_and_a_colour_is_not() {
    use designllm_contracts::{page_losses::PAGE_BACKGROUND_NOT_RENDERED, Editability, EngineAdapter, EngineContext, ExportRequest};
    let product = Product::new();
    if !product.layout_fonts {
        return;
    }
    let assets = Assets::default();
    let gradient = r##"<w:background w:color="FFFF00"><v:background id="_x0000_s1025" fillcolor="#00ffff"><v:fill type="gradient" color2="#ff0000"/></v:background></w:background>"##;
    for (background, drawn) in [(PAGE_YELLOW, true), (gradient, false)] {
        let artifact = product.open(&page7(background, true, 15), &assets).unwrap();
        let scene = product.layout(&artifact, &assets).unwrap();
        assert_eq!(scene.pages.iter().all(|page| !page_fills(page).is_empty()), drawn, "{background}: page colour drawn");
        let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
        let request = ExportRequest {
            artifact_id: artifact.id.clone(),
            expected_revision: artifact.revision,
            format: "pdf".into(),
            required_editability: Editability::None,
            allowed_losses: Vec::new(),
            profile: RenderProfile::default(),
            page_indices: None,
            node_ids: None,
        };
        let output = crate::engine::DocxEngine.export(&artifact, &request, &ctx).unwrap();
        let blocking = output.diagnostics.iter().any(|d| d.code == PAGE_BACKGROUND_NOT_RENDERED && d.blocking);
        assert_eq!(blocking, !drawn, "{background}: blocking page background loss");
    }
}

// ---------------------------------------------------------------- negative indents set by an edit (bugs/docx-negative-indent-edit.md)

/// Product check against `ind/body` (§4.6): `SetParagraphFormat` sets left and right indents of −36 pt and a first-line indent
/// of −18 or +18 pt on the paragraph of `ind/body/L720`. Word holds them as `w:left="-720"` and `w:right="-720"`
/// (ST_SignedTwipsMeasure) with `w:hanging="360"` or `w:firstLine="360"` (unsigned, so a negative first line is a hanging
/// indent). The reopened file gives the edited model, and its lines start where Word starts those of `L-720H360` and
/// `L-720F360`: the first line at 18.0 or 54.024 pt, the others at 36.0 pt, left of the 72 pt margin.
#[test]
fn product_negative_indents_set_by_an_edit_are_saved_as_word_writes_them() {
    use designllm_contracts::{EngineAdapter, EngineContext, Operation, ParagraphFormat};
    let product = Product::new();
    let assets = Assets::default();
    let paragraph_of = |artifact: &designllm_contracts::Artifact| -> (String, ParagraphFormat) {
        let mut found = None;
        designllm_flow::tree::for_each_paragraph(crate::engine::document_of(artifact).unwrap(), |p| {
            if found.is_none() && p.runs.iter().map(|r| r.text.as_str()).collect::<String>().starts_with("I001") {
                found = Some((p.id.clone(), p.format.clone()));
            }
        });
        found.expect("the paragraph of the I words")
    };
    let artifact = product.open(&ind4("body", "L720"), &assets).unwrap();
    for (first_line, written, word_first) in [(-18, r#"w:hanging="360""#, 18.0), (18, r#"w:firstLine="360""#, 54.024)] {
        let (id, mut format) = paragraph_of(&artifact);
        format.left_indent = -36 * EMU_PER_PT;
        format.right_indent = -36 * EMU_PER_PT;
        format.indent = first_line * EMU_PER_PT;
        let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
        let operation = Operation::SetParagraphFormat { paragraph_id: id, format };
        let changed = crate::engine::DocxEngine.prepare_change(&artifact, &[operation], &ctx).expect("negative indents are accepted").artifact;
        let edited = paragraph_of(&changed).1;
        assert_eq!((edited.left_indent, edited.right_indent, edited.indent), (-457_200, -457_200, first_line * EMU_PER_PT));

        let saved = product.save(&changed, &assets).unwrap();
        let xml = String::from_utf8(Package::open(&saved).unwrap().part("word/document.xml").unwrap().to_vec()).unwrap();
        assert_eq!(xml.matches("<w:ind ").count(), 1, "only the edited paragraph has w:ind\n{xml}");
        let start = xml.find("<w:ind ").unwrap();
        let ind = &xml[start..start + xml[start..].find("/>").unwrap()];
        for expected in [r#"w:left="-720""#, r#"w:right="-720""#, written] {
            assert!(ind.contains(expected), "{ind} has {expected}");
        }
        let other = if first_line < 0 { "w:firstLine" } else { "w:hanging" };
        assert!(!ind.contains(other) && !ind.contains("w:start") && !ind.contains("w:end"), "{ind}");

        let reopened = product.open(&saved, &assets).unwrap();
        assert_eq!(serde_json::to_value(paragraph_of(&reopened).1).unwrap(), serde_json::to_value(&edited).unwrap(), "the reopened model");

        let Some(got) = product_line_x(&saved) else { return };
        let b001 = got["B001"];
        let mut starts: Vec<(&String, &(u32, f64, f64))> = got.iter().filter(|(word, _)| word.starts_with('I')).collect();
        starts.sort_by(|a, b| a.1 .2.total_cmp(&b.1 .2));
        assert!(starts.len() >= 2 && starts[0].0 == "I001", "the lines of the paragraph: {starts:?}");
        for (index, (word, at)) in starts.iter().enumerate() {
            let x = if index == 0 { word_first } else { 36.0 };
            let (product, measured) = (at.1 - b001.1, x - WORD_B001_X);
            assert!((product - measured).abs() <= TOL, "first line {first_line} pt, {word} - B001: product x {product:.2} pt, Word {measured:.2} pt");
        }
    }
}

// ---------------------------------------------------------------- 8th measurement: TBX8 (word-layout-model-8.jsonl, §4.13)
//
// wps text boxes at (72, 300) pt, 300 pt wide, TNR 12 lines S001 (left), S002 (right aligned), S003.. (record 215). The text
// starts at the box + half the outline's width (drawn or not) + the insets; the clip is the box inside half the outline and,
// down, inside the top and bottom insets; `anchor` b and ctr move a text lower than the clip; `a:spAutoFit` grows and shrinks
// the box, and the body wraps around the grown box. The documents are the script's `fam_tbx8` ones (`write_docx8`; the
// settings' `w:defaultTabStop` is left out, the boxes have no tab).

/// The script's `p8(runs, jc=jc, after=after)`: single spacing, `after` twips after it, a TNR 12 pt mark.
fn p8(runs: &str, jc: Option<&str>, after: u32) -> String {
    let jc = jc.map(|v| format!(r#"<w:jc w:val="{v}"/>"#)).unwrap_or_default();
    let mark = format!(r#"<w:rPr><w:rFonts w:ascii="{TNR}" w:hAnsi="{TNR}" w:eastAsia="{TNR}" w:cs="{TNR}"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr>"#);
    format!(r#"<w:p><w:pPr><w:spacing w:before="0" w:after="{after}" w:line="240" w:lineRule="auto"/>{jc}{mark}</w:pPr>{runs}</w:p>"#)
}

/// The script's `tbx_content8(n)`: S001 (left), S002 (right aligned), S003 .. S00n, the last with `after` twips after it.
fn tbx_content8(n: u32, after: u32) -> String {
    (1..=n)
        .map(|k| {
            let text = match k {
                1 => "S001 left line".to_owned(),
                2 => "S002 right".to_owned(),
                _ => format!("S{k:03} line"),
            };
            p8(&run(TNR, 12, &text, None), (k == 2).then_some("right"), if k == n { after } else { 0 })
        })
        .collect()
}

/// The options of the script's `text_box8`: the outline (`ln`: kind `solid` (red) or `nofill` and width EMU, `None` for no
/// `a:ln`), the insets (`None` for the defaults), `anchor`, `a:spAutoFit`, `a:xfrm rot` and `wrapTopAndBottom`.
#[derive(Clone, Copy)]
struct Tbx8 {
    ln: Option<(&'static str, u32)>,
    ins: Option<[u32; 4]>,
    anchor: &'static str,
    autofit: bool,
    rot: u32,
    top_bottom: bool,
}

const TBX8: Tbx8 = Tbx8 { ln: Some(("solid", 9525)), ins: None, anchor: "t", autofit: false, rot: 0, top_bottom: false };

/// The script's `text_box8`: a wps text box at (`x`, `y`) pt from the page's top left corner, `w` × `h` pt, in `mc:Choice
/// Requires="wps"`, holding `content`.
fn text_box8(content: &str, (x, y, w, h): (i64, i64, i64, i64), o: Tbx8) -> String {
    let [px, py, cx, cy] = [x, y, w, h].map(|v| v * EMU_PER_PT);
    let line = match o.ln {
        None => String::new(),
        Some(("solid", width)) => format!(r#"<a:ln w="{width}"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill></a:ln>"#),
        Some((_, width)) => format!(r#"<a:ln w="{width}"><a:noFill/></a:ln>"#),
    };
    let insets: String = o.ins.map(|ins| ["lIns", "tIns", "rIns", "bIns"].iter().zip(ins).map(|(k, v)| format!(r#" {k}="{v}""#)).collect()).unwrap_or_default();
    let rot = if o.rot != 0 { format!(r#" rot="{}""#, o.rot) } else { String::new() };
    let (wrap, fit, anchor) = (if o.top_bottom { "<wp:wrapTopAndBottom/>" } else { "<wp:wrapNone/>" }, if o.autofit { "<a:spAutoFit/>" } else { "<a:noAutofit/>" }, o.anchor);
    format!(
        r#"<w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="2" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="page"><wp:posOffset>{px}</wp:posOffset></wp:positionH><wp:positionV relativeFrom="page"><wp:posOffset>{py}</wp:posOffset></wp:positionV><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/>{wrap}<wp:docPr id="1" name="Text Box 1"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm{rot}><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/>{line}</wps:spPr><wps:txbx><w:txbxContent>{content}</w:txbxContent></wps:txbx><wps:bodyPr rot="0" vert="horz" wrap="square"{insets} anchor="{anchor}" anchorCtr="0">{fit}</wps:bodyPr></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice></mc:AlternateContent></w:r>"#
    )
}

/// `tbx8/<variant>/<size>`: `B001 anchor` holding the box at (72, 300) pt with three lines in 250 pt (`small`) or eight lines
/// in 60 pt (`over`).
fn tbx8(o: Tbx8, over: bool) -> Vec<u8> {
    let (h, n) = if over { (60, 8) } else { (250, 3) };
    let anchor = p8(&format!("{}{}", run(TNR, 12, "B001 anchor", None), text_box8(&tbx_content8(n, 0), (72, 300, 300, h), o)), None, 0);
    package5(&anchor, None, None, None)
}

/// The variants of `fam_tbx8` the tests read.
fn tbx8_variant(name: &str) -> Tbx8 {
    let ins = |v: [u32; 4]| Tbx8 { ins: Some(v), ..TBX8 };
    match name {
        "ln075" => TBX8,
        "noln" => Tbx8 { ln: None, ..TBX8 },
        "nofill6" => Tbx8 { ln: Some(("nofill", 76_200)), ..TBX8 },
        "ln3" => Tbx8 { ln: Some(("solid", 38_100)), ..TBX8 },
        "ln6" => Tbx8 { ln: Some(("solid", 76_200)), ..TBX8 },
        "ins0" => ins([0; 4]),
        "ins05" => ins([457_200; 4]),
        "insmix" => ins([0, 457_200, 228_600, 0]),
        "anchor_b" => Tbx8 { anchor: "b", ..TBX8 },
        "anchor_ctr" => Tbx8 { anchor: "ctr", ..TBX8 },
        "rot90" => Tbx8 { rot: 5_400_000, ..TBX8 },
        other => panic!("variant {other}"),
    }
}

/// `tbx8/*/small`: S001's x (against B001's, Word's x carry +0.024 pt) and baseline: the box + half the outline + the insets.
/// The outline takes its width whether it is drawn or not: `nofill6` (6 pt `a:ln` with `a:noFill`) places the text as `ln6`;
/// `noln` (no `a:ln`) takes none. Right-aligned S002 ends half the outline and the right inset inside the box: `ln6` and
/// `nofill6` end 2.64 pt left of `ln075`. Across, Word puts half the outline on its 0.12 pt grid (`ln3`: 1.56, not 1.5; the clip
/// x0 73.584 = 72.024 + 1.56), which the product does not (as U23); x is compared within `TOL_TABLE`.
#[test]
fn word_16_text_box_text_starts_half_the_outline_inside() {
    let cases = [
        ("ln075", 79.584, 315.17, 314.11),
        ("noln", 79.224, 314.81, 314.47),
        ("nofill6", 82.224, 317.81, 311.47),
        ("ln3", 80.664, 316.25, 312.91),
        ("ln6", 82.224, 317.81, 311.47),
        ("ins0", 72.384, 311.57, 321.31),
        ("insmix", 72.384, 347.57, 303.31),
        ("ins05", 108.38, 347.57, 285.31),
    ];
    let mut s002 = BTreeMap::new();
    for (name, x, baseline, right) in cases {
        let Some(got) = product_line_x(&tbx8(tbx8_variant(name), false)) else { return };
        let (b001, s001) = (got["B001"], got["S001"]);
        assert_eq!(s001.0, 1, "tbx8/{name}/small: S001 on page 1");
        let (product_x, word_x) = (s001.1 - b001.1, x - WORD_B001_X);
        assert!((product_x - word_x).abs() <= TOL_TABLE, "tbx8/{name}/small S001 - B001: product x {product_x:.3} pt, Word {word_x:.3} pt");
        assert!((s001.2 - baseline).abs() <= TOL_TABLE, "tbx8/{name}/small S001: product baseline {:.2} pt, Word {baseline:.2} pt", s001.2);
        s002.insert(name, (got["S002"].1, right));
    }
    // S002's start depends on its width, which the product measures with its own font metrics: its moves are compared.
    for name in ["noln", "nofill6", "ln3", "ln6", "ins0", "insmix", "ins05"] {
        let (product, word) = (s002[name].0 - s002["ln075"].0, s002[name].1 - s002["ln075"].1);
        assert!((product - word).abs() <= TOL_TABLE, "tbx8/{name}/small S002 - ln075's: product {product:.3} pt, Word {word:.3} pt");
    }
}

/// `tbx8/*/over` (eight lines in a 60 pt box): S005 lies below the clip; its clip is Word's PDF clip box. Across, inside half the
/// outline (the side insets are inside it); down, inside half the outline and the top and bottom insets. `nofill6` clips as
/// `ln6`; `noln` at the box. Word's clip tops lie 0.05 pt below the rule; `ln3` (305.21 against 305.10) adds the 0.12 pt grid
/// of half its outline (1.56) and is left out.
#[test]
fn word_16_text_box_clip_lies_inside_half_the_outline_and_the_insets() {
    let cases = [
        ("ln075", [72.384, 304.01, 371.714, 356.09]),
        ("noln", [72.024, 303.65, 372.074, 356.45]),
        ("nofill6", [75.024, 306.65, 369.074, 353.45]),
        ("ln6", [75.024, 306.65, 369.074, 353.45]),
        ("ins0", [72.384, 300.41, 371.714, 359.69]),
        ("insmix", [72.384, 336.41, 371.714, 359.69]),
    ];
    for (name, word) in cases {
        let Some(scene) = product_scene(&tbx8(tbx8_variant(name), true)) else { return };
        check_clip(&format!("tbx8/{name}/over S005"), &clips_of(&scene, "S005"), word);
    }
}

/// `tbx8/ins05/over`: the top and bottom insets (36 + 36 pt) are taller than the 60 pt box, and Word draws none of its text and
/// no clip. Inside the outline the product's page is blank; in the 250 pt box (`ins05/small`) the text is drawn there.
#[test]
fn word_16_text_box_insets_taller_than_the_box_show_no_text() {
    let region = [74.0, 302.0, 296.0, 56.0];
    let Some(over) = product_scene(&tbx8(tbx8_variant("ins05"), true)) else { return };
    assert_eq!(dark_rows(&over, region).iter().sum::<usize>(), 0, "tbx8/ins05/over: dark pixels inside the box");
    let Some(small) = product_scene(&tbx8(tbx8_variant("ins05"), false)) else { return };
    assert!(dark_rows(&small, [74.0, 302.0, 296.0, 200.0]).iter().sum::<usize>() > 0, "tbx8/ins05/small: the text is drawn (the check would see it)");
}

/// `tbx8/anchor_b/small`: the last line's box ends on the clip's bottom (S003 543.43 + 2.64 = 546.07), S001 515.83.
/// `anchor_ctr/small`: half the room above the text, S001 415.49 = 315.17 + (242.05 − 41.40) / 2. In the `over` boxes the text is
/// taller than the clip and both stay at the top (S001 315.17), with the top's clip.
#[test]
fn word_16_text_box_anchor_moves_a_text_lower_than_the_box() {
    for (name, over, s001, s003) in [("anchor_b", false, 515.83, 543.43), ("anchor_ctr", false, 415.49, 443.09), ("anchor_b", true, 315.17, 342.77), ("anchor_ctr", true, 315.17, 342.77)] {
        let bytes = tbx8(tbx8_variant(name), over);
        let size = if over { "over" } else { "small" };
        let Some(got) = product_baselines(&bytes) else { return };
        for (key, word) in [("S001", s001), ("S003", s003)] {
            assert!((got[key].1 - word).abs() <= TOL_TABLE, "tbx8/{name}/{size} {key}: product baseline {:.2} pt, Word {word:.2} pt", got[key].1);
        }
        let Some(scene) = product_scene(&bytes) else { return };
        if over {
            check_clip(&format!("tbx8/{name}/over S005"), &clips_of(&scene, "S005"), [72.384, 304.01, 371.714, 356.09]);
        } else {
            assert!(clips_of(&scene, "S003").is_empty(), "tbx8/{name}/small: S003 lies inside the clip and has no clip");
        }
    }
}

/// `tbx8/fit/*`: an `a:spAutoFit` box takes the height of its text whether that is lower or taller than its `wp:extent`: the
/// end of the last line box + the space after the last paragraph + the bottom inset + half the outline. `shrink` (250 pt, three
/// lines) ends at 349.3 (formula 349.385), `shrink_after12` (12 pt after S003) at 361.3, `grow_after12` (40 pt, eight lines) at
/// 430.3. Its lines keep their places and none is clipped.
#[test]
fn word_16_text_box_auto_fit_shrinks_and_grows_with_the_space_after() {
    for (name, h, n, after, bottom) in [("shrink", 250, 3, 0, 349.3), ("shrink_after12", 250, 3, 240, 361.3), ("grow_after12", 40, 8, 240, 430.3)] {
        let content = tbx_content8(n, after);
        let anchor = p8(&format!("{}{}", run(TNR, 12, "B001 anchor", None), text_box8(&content, (72, 300, 300, h), Tbx8 { autofit: true, ..TBX8 })), None, 0);
        let bytes = package5(&anchor, None, None, None);
        check_absolute(&bytes, "S001", 1, 315.17, TOL_TABLE);
        let Some(scene) = product_scene(&bytes) else { return };
        let (top, end) = text_box_edges(&scene);
        assert!((top - 300.0).abs() <= TOL_TABLE, "tbx8/fit/{name}: the box's top stays at 300 pt: product {top:.2} pt");
        assert!((end - bottom).abs() <= TOL_TABLE, "tbx8/fit/{name}: the box's bottom: product {end:.2} pt, Word {bottom:.2} pt");
        let last = format!("S{n:03}");
        assert!(clips_of(&scene, &last).is_empty(), "tbx8/fit/{name}: {last} lies inside the box and has no clip");
    }
}

/// `tbx8/wrap/*`: `wrapTopAndBottom` around a 300 × 40 pt box at y 200 pt holding eight lines. The body restarts below the box:
/// `fixed` at its 240 pt bottom (B009 193.58, B010 251.18 = 240 + 11.16); `fit` (`a:spAutoFit`) below the grown box, 200 to
/// 318.3 pt (B010 329.45), not below `wp:extent`.
#[test]
fn word_16_text_wraps_around_the_grown_text_box() {
    let filler: String = (2..=40).map(|k| p8(&run(TNR, 12, &format!("B{k:03} body line"), None), None, 0)).collect();
    // `fixed`, then `fit`.
    for (autofit, b010) in [(false, 251.18), (true, 329.45)] {
        let o = Tbx8 { autofit, top_bottom: true, ..TBX8 };
        let anchor = p8(&format!("{}{}", run(TNR, 12, "B001 anchor", None), text_box8(&tbx_content8(8, 0), (72, 200, 300, 40), o)), None, 0);
        let bytes = package5(&format!("{anchor}{filler}"), None, None, None);
        check_absolute(&bytes, "B009", 1, 193.58, TOL_TABLE);
        check_absolute(&bytes, "B010", 1, b010, TOL_TABLE);
    }
}

/// `tbx8/rot90/small`, product only: Word turns the box and its text 90° about the box's centre (S001 at (331.94, 282.60),
/// reading down). The renderer has no turned text yet (owner decision 3 of §8 step 5f), so the product draws the box unturned,
/// its text where the unturned box puts it (S001 315.17), and reports the turn once on the anchor run, not blocking.
#[test]
fn product_a_turned_text_box_is_drawn_unturned_and_reported() {
    let bytes = tbx8(tbx8_variant("rot90"), false);
    let Some(scene) = product_scene(&bytes) else { return };
    let node = text_box_node(&scene);
    let turned: Vec<_> = scene.diagnostics.iter().filter(|d| d.code == crate::diag::FLOATING_OBJECT_NOT_RENDERED && d.node_id.as_deref() == Some(node.as_str())).collect();
    assert_eq!(turned.len(), 1, "one report of the turn: {:?}", scene.diagnostics);
    assert!(!turned[0].blocking && turned[0].message.contains("rotation of 90 degrees"), "{:?}", turned[0]);
    let (top, bottom) = text_box_edges(&scene);
    assert!((top - 300.0).abs() <= TOL_TABLE && (bottom - 550.0).abs() <= TOL_TABLE, "the box is drawn unturned: {top:.2} to {bottom:.2} pt");
    check_absolute(&bytes, "S001", 1, 315.17, TOL_TABLE);
    let Some(plain) = product_scene(&tbx8(TBX8, false)) else { return };
    assert!(!plain.diagnostics.iter().any(|d| d.code == crate::diag::FLOATING_OBJECT_NOT_RENDERED), "an unturned box is not reported: {:?}", plain.diagnostics);
}

// ---------------------------------------------------------------- 8th measurement: LST (word-layout-model-8.jsonl, §4.11)
//
// A one-level list `1.` (TNR 12, level `w:ind` left 720 hanging 360, a tab after the number) whose level or paragraph indents are
// negative or override the level's. Word 16 clamps nothing: the marker lies at the margin plus the left indent less the hanging indent,
// aligned by `w:lvlJc`; after the tab the text starts at the nearest custom tab stop or left indent past the marker's end, or else at
// the next default tab stop; the following lines start at the left indent (record 214).

/// Tolerance of a list position (pt): Word's marker and tab positions lie up to 0.084 pt off the twips (`jcCenter` 13.44 for 13.524,
/// `tab-810` 31.44 for 31.524; §4.11).
const TOL_LIST: f64 = 0.1;
/// The script's `RPR_TNR12`, the run properties of the level, the paragraph mark and the text.
const RPR_TNR12: &str = r#"<w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr>"#;

/// The script's `numbering8`: one decimal level `%1.` (numId 1) starting at `start`, with the level `w:ind` `level` (twips; `None`
/// left 720 hanging 360), the `w:suff` `suff` (none written when `None`) and the `w:lvlJc` `jc`, TNR 12.
fn numbering8(level: Option<&[(&str, i32)]>, suff: Option<&str>, jc: &str, start: u32) -> String {
    let ind: String = level.unwrap_or(&[("left", 720), ("hanging", 360)]).iter().map(|(k, v)| format!(r#" w:{k}="{v}""#)).collect();
    let suff = suff.map(|s| format!(r#"<w:suff w:val="{s}"/>"#)).unwrap_or_default();
    format!(
        r#"{XML_HEAD}<w:numbering {W}><w:abstractNum w:abstractNumId="0"><w:multiLevelType w:val="singleLevel"/><w:lvl w:ilvl="0"><w:start w:val="{start}"/><w:numFmt w:val="decimal"/>{suff}<w:lvlText w:val="%1."/><w:lvlJc w:val="{jc}"/><w:pPr><w:ind{ind}/></w:pPr>{RPR_TNR12}</w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#
    )
}

/// The script's `p8` of a list paragraph: `w:numPr` (numId 1), the tab stops `tabs` (val, pos twips), single spacing, `w:ind` `ind`
/// (twips), `w:jc` `jc`, a TNR 12 mark and the TNR 12 text `text`.
fn lp8(text: &str, ind: &[(&str, i32)], tabs: &[(&str, i32)], jc: Option<&str>) -> String {
    let attrs: String = ind.iter().map(|(k, v)| format!(r#" w:{k}="{v}""#)).collect();
    let ind = if attrs.is_empty() { String::new() } else { format!("<w:ind{attrs}/>") };
    let stops: String = tabs.iter().map(|(v, p)| format!(r#"<w:tab w:val="{v}" w:pos="{p}"/>"#)).collect();
    let tabs = if stops.is_empty() { String::new() } else { format!("<w:tabs>{stops}</w:tabs>") };
    let jc = jc.map(|j| format!(r#"<w:jc w:val="{j}"/>"#)).unwrap_or_default();
    format!(
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>{tabs}<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>{ind}{jc}{RPR_TNR12}</w:pPr>{}</w:p>"#,
        run(TNR, 12, text, None)
    )
}

/// `count` words `{prefix}001`.. (the script's `WORDS8` and `words16`).
fn words8(prefix: &str, count: u32) -> String {
    (1..=count).map(|k| format!("{prefix}{k:03}")).collect::<Vec<_>>().join(" ")
}

/// The script's `LST8`: the numbering part and the list paragraph (`T001 … T040`) of the variant `name`.
fn lst8(name: &str) -> (String, String) {
    let text = words8("T", 40);
    let plain = |ind: &[(&str, i32)]| (numbering8(None, None, "left", 1), lp8(&text, ind, &[], None));
    match name {
        "ref" => plain(&[]),
        "pL-720" => plain(&[("left", -720)]),
        "pL-540H0" => plain(&[("left", -540), ("hanging", 0)]),
        "pL0H720" => plain(&[("left", 0), ("hanging", 720)]),
        "pL-360H360" => plain(&[("left", -360), ("hanging", 360)]),
        "pL-720H720" => plain(&[("left", -720), ("hanging", 720)]),
        "pL720F360" => plain(&[("left", 720), ("firstLine", 360)]),
        "lvlL-720H360" => (numbering8(Some(&[("left", -720), ("hanging", 360)]), None, "left", 1), lp8(&text, &[], &[], None)),
        "lvlL360H720" => (numbering8(Some(&[("left", 360), ("hanging", 720)]), None, "left", 1), lp8(&text, &[], &[], None)),
        "start100/pL-720H180" => (numbering8(None, None, "left", 100), lp8(&text, &[("left", -720), ("hanging", 180)], &[], None)),
        "suffSpace/pL-720" => (numbering8(None, Some("space"), "left", 1), lp8(&text, &[("left", -720)], &[], None)),
        "suffNothing/pL-720" => (numbering8(None, Some("nothing"), "left", 1), lp8(&text, &[("left", -720)], &[], None)),
        "jcRight/pL-720" => (numbering8(None, None, "right", 1), lp8(&text, &[("left", -720)], &[], None)),
        "jcCenter/pL-720" => (numbering8(None, None, "center", 1), lp8(&text, &[("left", -720)], &[], None)),
        "pR-720both" => (numbering8(None, None, "left", 1), lp8(&text, &[("right", -720)], &[], Some("both"))),
        "tab-810/pL-720" => (numbering8(None, None, "left", 1), lp8(&text, &[("left", -720)], &[("left", -810)], None)),
        _ => panic!("no LST variant {name}"),
    }
}

/// The package of the script's `write_docx8` for the LST family: [`package5`] (the body, a header, a footer, a footnote's blocks) with
/// the numbering part `numbering`.
fn package8(body: &str, header: Option<&str>, footer: Option<&str>, footnote: Option<&str>, numbering: &str) -> Vec<u8> {
    use crate::composer_clip_tests::{package_with_parts, word_content_type, Part};
    let base = package5(body, header, footer, footnote.map(|note| ("footnote", note)));
    let document = String::from_utf8(Package::open(&base).unwrap().part("word/document.xml").unwrap().to_vec()).unwrap();
    let part = Part { name: "word/numbering.xml", content_type: word_content_type("numbering"), rel_type: "numbering", rel_id: "rIdN", xml: numbering.to_owned() };
    package_with_parts(&base, &document, &[part], None)
}

/// `lst/<place>/<name>` of the script's `fam_lst8`: `B001` with 160 twips after it, the variant's paragraph in the body (`body`) or in
/// column 1 of a 3000 + 6000 twip table whose cells are shaded E0E0E0 (`cell1`, the other cell `R01C2 other cell`), and `AFTER line`.
fn lst8_doc(place: &str, name: &str) -> Vec<u8> {
    let (numbering, test) = lst8(name);
    let body = match place {
        "body" => test,
        "cell1" => {
            let mine = Cell3 { pr: SHD_E0.to_owned(), ..Cell3::new(test) };
            let other = Cell3 { pr: SHD_E0.to_owned(), ..Cell3::new(line_para("R01C2 other cell")) };
            table3(&[Row3 { trpr: String::new(), prex: Vec::new(), cells: vec![mine, other] }], &[3000, 6000], &hedges(None, None, None), None, "")
        }
        _ => panic!("no LST place {place}"),
    };
    let before = paragraph(r#"w:before="0" w:after="160" w:line="240" w:lineRule="auto""#, &run(TNR, 12, "B001 before", None));
    package8(&format!("{before}{body}{}", line_para("AFTER line")), None, None, None, &numbering)
}

/// An LST case: Word's marker (its text and x0 pt) and the line starts of the test paragraph (first word, x0 pt), top to bottom.
/// `lines` holds every line, or the first ones when `all_lines` is false.
struct LstCase {
    id: &'static str,
    marker: (&'static str, f64),
    lines: Vec<(String, f64)>,
    all_lines: bool,
}

/// The line starts `T{first}` at `x` of each `(first, x)`.
fn lst_lines(starts: &[(u32, f64)]) -> Vec<(String, f64)> {
    starts.iter().map(|&(k, x)| (format!("T{k:03}"), x)).collect()
}

/// `lst/body/*` and `lst/cell1/*` in word-layout-model-8.jsonl (`suffSpace` apart, see
/// [`word_16_list_space_suffix_is_wider_than_a_space`]). `suffNothing`: Word's first word is `1.T001` at 18.0; the product draws the
/// marker and `T001` apart, `T001` at the marker's end (18.0 + 9.0, the TNR 12 width of `1.`). `pL-540H0`: with `T033` Word's second
/// line would end at 523.45 pt, 0.17 pt past the right margin, while the product's 17 words end at 522.93 pt (its TNR words are about
/// 0.03 pt narrower each), so the product's second line takes `T033` and its third line is not compared.
fn lst_cases() -> Vec<LstCase> {
    let case = |id, marker, starts: &[(u32, f64)]| LstCase { id, marker, lines: lst_lines(starts), all_lines: true };
    let every = |first: u32, step: u32, last: u32, x0: f64, x: f64| -> Vec<(u32, f64)> { (first..=last).step_by(step as usize).map(|k| (k, if k == first { x0 } else { x })).collect() };
    vec![
        case("lst/body/ref", ("1.", 90.024), &[(1, 108.02), (15, 108.02), (29, 108.02)]),
        case("lst/body/pL-720", ("1.", 18.0), &[(1, 36.0), (18, 36.0), (35, 36.0)]),
        LstCase { id: "lst/body/pL-540H0", marker: ("1.", 45.0), lines: lst_lines(&[(1, 72.024), (17, 45.0)]), all_lines: false },
        case("lst/body/pL0H720", ("1.", 36.0), &[(1, 72.024), (17, 72.024), (33, 72.024)]),
        case("lst/body/pL-360H360", ("1.", 36.0), &[(1, 54.024), (17, 54.024), (33, 54.024)]),
        case("lst/body/pL-720H720", ("1.", 0.0), &[(1, 36.0), (18, 36.0), (35, 36.0)]),
        case("lst/body/pL720F360", ("1.", 126.02), &[(1, 144.02), (14, 108.02), (28, 108.02)]),
        case("lst/body/lvlL-720H360", ("1.", 18.0), &[(1, 36.0), (18, 36.0), (35, 36.0)]),
        case("lst/body/lvlL360H720", ("1.", 54.024), &[(1, 90.024), (16, 90.024), (31, 90.024)]),
        case("lst/body/start100/pL-720H180", ("100.", 27.0), &[(1, 72.024), (17, 36.0), (34, 36.0)]),
        case("lst/body/suffNothing/pL-720", ("1.", 18.0), &[(1, 27.0), (18, 36.0), (35, 36.0)]),
        case("lst/body/jcRight/pL-720", ("1.", 9.0), &[(1, 36.0), (18, 36.0), (35, 36.0)]),
        case("lst/body/jcCenter/pL-720", ("1.", 13.44), &[(1, 36.0), (18, 36.0), (35, 36.0)]),
        case("lst/body/pR-720both", ("1.", 90.024), &[(1, 108.02), (17, 108.02), (33, 108.02)]),
        case("lst/body/tab-810/pL-720", ("1.", 18.0), &[(1, 31.44), (18, 36.0), (35, 36.0)]),
        case("lst/cell1/ref", ("1.", 95.424), &every(1, 3, 40, 113.42, 113.42)),
        case("lst/cell1/pL-720", ("1.", 23.4), &every(1, 6, 40, 41.4, 41.4)),
        case("lst/cell1/pL0H720", ("1.", 41.4), &every(1, 5, 40, 77.424, 77.424)),
        case("lst/cell1/pL-720H720", ("1.", 5.4), &every(1, 6, 40, 41.4, 41.4)),
    ]
}

/// One LST case in the product: the marker lies at Word's x against `B001`, the test paragraph's lines start with Word's first words
/// (the line breaks), each at Word's x against `B001` (`TOL_LIST`).
fn check_lst(bytes: &[u8], case: &LstCase) {
    let Some(got) = product_line_x(bytes) else { return };
    let b001 = got["B001"].1;
    let (marker, word_marker) = case.marker;
    let at = got.get(marker).unwrap_or_else(|| panic!("{}: the product draws no marker {marker}", case.id)).1;
    let (product, measured) = (at - b001, word_marker - WORD_B001_X);
    assert!((product - measured).abs() <= TOL_LIST, "{} marker - B001: product x {product:.2} pt, Word {measured:.2} pt", case.id);
    let mut starts: Vec<(&String, &(u32, f64, f64))> = got.iter().filter(|(word, _)| word.starts_with('T')).collect();
    starts.sort_by(|a, b| a.1 .2.total_cmp(&b.1 .2));
    let words: Vec<&str> = starts.iter().map(|(word, _)| word.as_str()).collect();
    let expected: Vec<&str> = case.lines.iter().map(|(word, _)| word.as_str()).collect();
    let compared = if case.all_lines { words.len() } else { expected.len().min(words.len()) };
    assert_eq!(&words[..compared], expected, "{}: the first words of the lines", case.id);
    for (word, x) in &case.lines {
        let (product, measured) = (got[word].1 - b001, x - WORD_B001_X);
        assert!((product - measured).abs() <= TOL_LIST, "{} {word} - B001: product x {product:.2} pt, Word {measured:.2} pt", case.id);
    }
}

/// LST in the body and in a table cell: the marker and the text of the first line are never clamped, follow the tab rule, `w:suff`
/// `nothing`, `w:lvlJc` and a custom tab stop, and the following lines start at the left indent (§4.11). The cell takes the body's rule
/// from the cell's text left (77.424).
#[test]
fn word_16_list_markers_and_text_start_where_word_places_them() {
    for case in lst_cases() {
        let mut parts = case.id.split('/').skip(1);
        let place = parts.next().unwrap();
        let name: Vec<&str> = parts.collect();
        check_lst(&lst8_doc(place, &name.join("/")), &case);
    }
}

/// `lst/body/pR-720both`: a justified list paragraph with a right indent of −36 pt fills its lines to 559.28 pt, 36 pt right of the
/// text area (Word's `T016` and `T032` end there).
#[test]
fn word_16_justified_list_lines_end_right_of_the_margin() {
    let bytes = lst8_doc("body", "pR-720both");
    let Some(scene) = product_scene(&bytes) else { return };
    let b001 = product_line_x(&bytes).expect("the fonts were checked")["B001"].1;
    for first in ["T001", "T017"] {
        let end = scene.pages[0].primitives.iter().find_map(|p| match p {
            Primitive::Text { text, bounds, .. } if text.split_whitespace().next() == Some(first) => Some(pt(bounds.x + bounds.width)),
            _ => None,
        });
        let end = end.unwrap_or_else(|| panic!("the line of {first}"));
        let (product, measured) = (end - b001, 559.28 - WORD_B001_X);
        assert!((product - measured).abs() <= TOL_LIST, "the line of {first} ends {product:.2} pt from B001, Word {measured:.2} pt");
    }
}

/// `lst/cell1/pL-720`: the marker (23.4 pt) and the lines (41.4 pt) lie left of the cell, whose box (72.024 pt) clips them, as Word hides
/// them (`vis` 0).
#[test]
fn word_16_list_marker_left_of_the_cell_is_clipped() {
    let Some(scene) = product_scene(&lst8_doc("cell1", "pL-720")) else { return };
    for word in ["1.", "T001"] {
        let clips = clips_of(&scene, word);
        assert_eq!(clips.len(), 1, "{word}: one clip, the product has {clips:?}");
        assert!((pt(clips[0].x) - 72.024).abs() <= TOL_COLUMN, "{word}: clip x0 {:.2} pt, Word 72.024 pt", pt(clips[0].x));
    }
}

/// `w:suff="space"` (`lst/body/suffSpace/pL-720`): Word starts the text 3.36 pt after the marker's end (27.0 → 30.36), not the TNR 12
/// space (3.0): the space is 0.278 of the number's size, 3.336 pt (U41, 9th SUFF).
#[test]
fn word_16_list_space_suffix_is_wider_than_a_space() {
    let case = LstCase { id: "lst/body/suffSpace/pL-720", marker: ("1.", 18.0), lines: lst_lines(&[(1, 30.36), (18, 36.0), (35, 36.0)]), all_lines: true };
    check_lst(&lst8_doc("body", "suffSpace/pL-720"), &case);
}

/// The script's `content` of the LST stories: a plain paragraph of 16 words `I…` at left −720, and the list paragraph `T…` at left −720.
fn lst_story_content() -> String {
    format!("{}{}", ind_para(&[("left", -720)], None, &words8("I", 16)), lp8(&words8("T", 16), &[("left", -720)], &[], None))
}

/// `lst/<story>/pL-720`: the story's plain paragraph `I001` at 36.0 pt, the marker at 18.0 pt and `T001` at 36.0 pt (Word's header,
/// footer and footnote alike).
fn check_lst_story(story: &str, bytes: &[u8]) {
    let Some(got) = product_line_x(bytes) else { return };
    let b001 = got["B001"].1;
    for (word, x) in [("I001", 36.0), ("1.", 18.0), ("T001", 36.0)] {
        let at = got.get(word).unwrap_or_else(|| panic!("lst/{story}: the product draws no {word}")).1;
        let (product, measured) = (at - b001, x - WORD_B001_X);
        assert!((product - measured).abs() <= TOL_LIST, "lst/{story} {word} - B001: product x {product:.2} pt, Word {measured:.2} pt");
    }
}

/// LST in a header, a footer and a footnote: the same rule as the body, nothing clipped (§4.11).
#[test]
fn word_16_list_markers_in_headers_footers_and_footnotes() {
    let numbering = numbering8(None, None, "left", 1);
    let content = lst_story_content();
    let body = line_para("B001 body");
    check_lst_story("header", &package8(&body, Some(&content), None, None, &numbering));
    check_lst_story("footer", &package8(&body, None, Some(&content), None, &numbering));
    let mark = format!(r#"<w:r><w:rPr><w:rFonts w:ascii="{TNR}" w:hAnsi="{TNR}" w:eastAsia="{TNR}" w:cs="{TNR}"/><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r>"#);
    let note_first = paragraph(r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#, &format!("{mark}{}", run(TNR, 12, "N001 note", None)));
    let reference = r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r>"#;
    let body = paragraph(r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#, &format!("{}{reference}", run(TNR, 12, "B001 body", None)));
    check_lst_story("footnote", &package8(&body, None, None, Some(&format!("{note_first}{content}")), &numbering));
}

/// LST in a text box (300 × 250 pt at (72, 300) pt, text left 79.575 pt): Word places the plain paragraph at 43.56, the marker at 25.56
/// and `T001` at 43.56 pt, clipped by the box. The text box's layout (`drawing.rs`) takes the box part's list markers and their
/// layout.
#[test]
fn word_16_list_markers_in_text_boxes() {
    let numbering = numbering8(None, None, "left", 1);
    let anchor = paragraph(r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#, &format!("{}{}", run(TNR, 12, "B001 anchor", None), text_box5(&lst_story_content(), (72, 300, 300, 250))));
    let Some(got) = product_line_x(&package8(&anchor, None, None, None, &numbering)) else { return };
    let b001 = got["B001"].1;
    for (word, x) in [("I001", 43.56), ("1.", 25.56), ("T001", 43.56)] {
        let at = got.get(word).unwrap_or_else(|| panic!("lst/textbox: the product draws no {word}")).1;
        let (product, measured) = (at - b001, x - WORD_B001_X);
        assert!((product - measured).abs() <= TOL_LIST, "lst/textbox {word} - B001: product x {product:.2} pt, Word {measured:.2} pt");
    }
}

// ---------------------------------------------------------------- 8th measurement: TS8 (word-layout-model-8.jsonl, §4.14)

/// `ts8/<name>` of the script's `fam_ts8`: `B001` with 160 twips after it, the TS8 table `crate::styles::ts8::table` of the table
/// style `style` with the look `look`, the grid `grid` and the merged cells `layout`, and `AFTER`; the styles part holds the
/// script's `TS8_STYLES`.
fn ts8_doc(style: &str, look: &str, grid: (usize, usize), layout: &str) -> Vec<u8> {
    use crate::styles::{ts8, tshd};
    let table = ts8::table(Some(style), look, grid, &ts8::layout(layout), &[], true, true).replacen(&format!("<w:tbl {}>", tshd::NS), "<w:tbl>", 1);
    framed(&table, &ts8::styles())
}

/// The first text primitive of each first word on the first page: its x (pt) and its colour (`RRGGBB`) with `b` when bold and `i`
/// when italic.
fn ts8_scene_words(scene: &RenderScene) -> BTreeMap<String, (f64, String)> {
    let mut out = BTreeMap::new();
    for primitive in &scene.pages[0].primitives {
        if let Primitive::Text { text, origin, style, .. } = primitive {
            if let Some(word) = text.split_whitespace().next() {
                let token = format!("{}{}{}", style.color.trim_start_matches('#').to_ascii_uppercase(), if style.bold { "b" } else { "" }, if style.italic { "i" } else { "" });
                out.entry(word.to_owned()).or_insert((pt(origin.x), token));
            }
        }
    }
    out
}

/// Word's x (pt) and text (colour, `b`, `i`) of `R{row}C{column}` in `ts8/allc/all`, row by row.
const TS8_ALLC_ALL_TEXT: [[(f64, &str); 4]; 6] = [
    [(143.78, "990000b"), (189.89, "660000b"), (302.47, "660000b"), (448.06, "009900b")],
    [(145.1, "000066"), (189.89, "111111"), (302.47, "111111"), (448.78, "660066")],
    [(145.1, "000066"), (189.89, "111111"), (302.47, "111111"), (448.78, "660066")],
    [(145.1, "000066"), (189.89, "111111"), (302.47, "111111"), (448.78, "660066")],
    [(145.1, "000066"), (189.89, "111111"), (302.47, "111111"), (448.78, "660066")],
    [(145.7, "000099i"), (189.89, "006600i"), (302.47, "006600i"), (449.02, "999900i")],
];

/// `ts8/allc/all`: the cell text takes its table-style layers as the shading does (style, column, row, corner; a corner gives only
/// its colour): the first row bold, the last row italic, the first column right aligned and the last column centred. Word's x of
/// each `R{row}C{column}` against `B001` (`TOL_COLUMN`: Word's columns are up to 0.1 pt wider than the grid, U24), and the cell
/// fills of `tshd/all/all`.
#[test]
fn word_16_table_style_text_takes_its_layers() {
    let Some(scene) = product_scene(&ts8_doc("AllC", "all", (6, 4), "")) else { return };
    assert_eq!(tshd_scene_fills(&scene), TSHD_ALL_ALL, "ts8/allc/all cell fills");
    let words = ts8_scene_words(&scene);
    let b001 = words["B001"].0;
    let mut failures = Vec::new();
    for (r, row) in TS8_ALLC_ALL_TEXT.iter().enumerate() {
        for (c, (x, text)) in row.iter().enumerate() {
            let key = format!("R{:02}C{}", r + 1, c + 1);
            let Some((got_x, got_text)) = words.get(&key) else {
                failures.push(format!("{key}: no text"));
                continue;
            };
            let (product, word) = (got_x - b001, x - WORD_B001_X);
            if (product - word).abs() > TOL_COLUMN || got_text != text {
                failures.push(format!("{key}: product x {product:.2} {got_text}, Word x {word:.2} {text}"));
            }
        }
    }
    assert!(failures.is_empty(), "ts8/allc/all:\n{}", failures.join("\n"));
}

/// `ts8/nil/derived` and `ts8/patterns/more` as the product lays them out: a derived `nil` first row clears the base's FF0000 and
/// leaves the corners, and each pattern of a cell's own shading paints one colour (`pctN`, the measured mean of a stripe or cross,
/// `solid`, `clear`; `nil` none). The cell rectangles of the scene carry the fills of the style tests.
#[test]
fn word_16_table_style_nil_and_patterns_paint_the_scene_cells() {
    use crate::styles::{ts8, tshd};
    let doc = |style: Option<&str>, look: &str, grid: (usize, usize), direct: &[((usize, usize), String)], text: bool| {
        let table = ts8::table(style, look, grid, &[], direct, text, true).replacen(&format!("<w:tbl {}>", tshd::NS), "<w:tbl>", 1);
        framed(&table, &ts8::styles())
    };
    let cases = [
        ("nil/derived", doc(Some("DerivedNilC"), "all", (6, 4), &[], true), "000080 - - 008000 / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 0000FF D9D9D9 D9D9D9 FF00FF / 800000 00FF00 00FF00 808000"),
        ("patterns/more", doc(None, "v04A0", (4, 4), &ts8::patterns(true, "000000", "FFFFFF"), false), "696969 7B7B7B 7B7B7B 767676 / D3D3D3 D3D3D3 BBBBBB B8B8B8 / AFAFAF 8F8F8F 000000 FFFFFF / 7F7F7F BFBFBF 404040 -"),
    ];
    for (name, bytes, word) in cases {
        let Some(scene) = product_scene(&bytes) else { return };
        assert_eq!(tshd_scene_fills(&scene), word, "ts8/{name} cell fills");
    }
}

// ---------------------------------------------------------------- 8th measurement: VML8 (word-layout-model-8.jsonl, §4.13)
//
// VML text boxes (`w:pict` `v:rect`, or `v:shape` of type `#_x0000_t202`, with a `v:textbox`) at (72, 300) pt relative to the page,
// 300 pt wide, with the TBX8 lines (record 216). Word places and clips their text as the wps box of the same size: half the
// outline (`strokeweight`, none with `stroked="f"`) and the insets (`v:textbox inset`, default 7.2 and 3.6 pt);
// `mso-fit-shape-to-text` grows the box, `v-text-anchor` bottom and middle are `anchor` b and ctr. Of an `mc:AlternateContent`
// Word draws the Choice when it knows its `Requires` (`wps`), else the Fallback. The documents are the script's `fam_vml8` ones.

/// The options of the script's `vml_shape8`: `strokeweight` (`None` for `stroked="f"`), `inset`, `v-text-anchor`,
/// `mso-fit-shape-to-text`, the shape (`v:shape` of type `#_x0000_t202` or `v:rect`) and `rotation`.
#[derive(Clone, Copy)]
struct Vml8 {
    weight: Option<&'static str>,
    inset: Option<&'static str>,
    anchor: Option<&'static str>,
    fit: bool,
    t202: bool,
    rotation: u32,
}

const VML8: Vml8 = Vml8 { weight: Some(".75pt"), inset: None, anchor: None, fit: false, t202: false, rotation: 0 };

/// The script's `vml_shape8`: the `w:pict` content of a VML text box at (`x`, `y`) pt from the page's top left corner, `w` × `h` pt,
/// with a red outline and no fill, holding `content`.
fn vml_shape8(content: &str, (x, y, w, h): (i64, i64, i64, i64), o: Vml8) -> String {
    let rotation = if o.rotation != 0 { format!(";rotation:{}", o.rotation) } else { String::new() };
    let anchor = o.anchor.map(|a| format!(";v-text-anchor:{a}")).unwrap_or_default();
    let style = format!("position:absolute;margin-left:{x}pt;margin-top:{y}pt;width:{w}pt;height:{h}pt;z-index:2;mso-position-horizontal-relative:page;mso-position-vertical-relative:page{rotation}{anchor}");
    let stroke = match o.weight {
        Some(weight) => format!(r#"strokecolor="red" strokeweight="{weight}""#),
        None => r#"stroked="f""#.to_owned(),
    };
    let fit = if o.fit { r#" style="mso-fit-shape-to-text:t""# } else { "" };
    let inset = o.inset.map(|i| format!(r#" inset="{i}""#)).unwrap_or_default();
    let textbox = format!("<v:textbox{fit}{inset}><w:txbxContent>{content}</w:txbxContent></v:textbox>");
    if o.t202 {
        format!(
            r##"<v:shapetype id="_x0000_t202" coordsize="21600,21600" o:spt="202" path="m,l,21600r21600,l21600,xe"><v:stroke joinstyle="miter"/><v:path gradientshapeok="t" o:connecttype="rect"/></v:shapetype><v:shape id="vbox1" type="#_x0000_t202" style="{style}" {stroke} filled="f">{textbox}</v:shape>"##
        )
    } else {
        format!(r#"<v:rect id="vbox1" style="{style}" {stroke} filled="f">{textbox}</v:rect>"#)
    }
}

/// `vml8/<case>`: `B001 anchor` holding the VML box at (72, 300) pt with three lines in 250 pt (`small`) or eight lines in 60 pt
/// (`over`); `after` adds paragraphs after it.
fn vml8(o: Vml8, over: bool, after: &str) -> Vec<u8> {
    let (h, n) = if over { (60, 8) } else { (250, 3) };
    let pict = format!("<w:r><w:pict>{}</w:pict></w:r>", vml_shape8(&tbx_content8(n, 0), (72, 300, 300, h), o));
    package5(&format!("{}{after}", p8(&format!("{}{pict}", run(TNR, 12, "B001 anchor", None)), None, 0)), None, None, None)
}

/// `vml8/mc/<name>`: an `mc:AlternateContent` whose Choice (`Requires` `requires`) is the wps box at (72, 500) pt and whose
/// Fallback is the VML box at (72, 300) pt, both 300 × 60 pt with eight lines; `after` adds paragraphs after it.
fn vml8_alternate(requires: &str, after: &str) -> Vec<u8> {
    let wps = text_box8(&tbx_content8(8, 0), (72, 500, 300, 60), TBX8);
    let drawing = &wps[wps.find("<w:drawing>").unwrap()..wps.find("</mc:Choice>").unwrap()];
    let vml = vml_shape8(&tbx_content8(8, 0), (72, 300, 300, 60), VML8);
    let alternate = format!(
        r#"<w:r><mc:AlternateContent xmlns:zz="urn:example:designllm:unknown"><mc:Choice Requires="{requires}">{drawing}</mc:Choice><mc:Fallback><w:pict>{vml}</w:pict></mc:Fallback></mc:AlternateContent></w:r>"#
    );
    package5(&format!("{}{after}", p8(&format!("{}{alternate}", run(TNR, 12, "B001 anchor", None)), None, 0)), None, None, None)
}

/// The VML8 cases the tests read, by the script's names.
fn vml8_case(name: &str) -> (Vml8, bool) {
    let over = name.ends_with("/over");
    let o = match name.split('/').next().unwrap() {
        "default" => VML8,
        "ins0" => Vml8 { inset: Some("0,0,0,0"), ..VML8 },
        "ins05" => Vml8 { inset: Some("36pt,36pt,36pt,36pt"), ..VML8 },
        "w3" => Vml8 { weight: Some("3pt"), ..VML8 },
        "w6" => Vml8 { weight: Some("6pt"), ..VML8 },
        "nostroke" => Vml8 { weight: None, ..VML8 },
        "fit" => Vml8 { fit: true, ..VML8 },
        "t202" => Vml8 { t202: true, ..VML8 },
        "anchor_bottom" => Vml8 { anchor: Some("bottom"), ..VML8 },
        "anchor_middle" => Vml8 { anchor: Some("middle"), ..VML8 },
        "rot90" => Vml8 { rotation: 90, ..VML8 },
        other => panic!("case {other}"),
    };
    (o, over)
}

/// `vml8/*`: S001's x (against B001's) and baseline, as the wps box of the same outline and insets: the default box (0.75 pt,
/// default insets) and `t202` 79.584, 315.17; `ins0` 72.384, 311.57; `w3` 80.664, 316.25; `w6` 82.224, 317.81; `nostroke` (no
/// room for the outline) 79.224, 314.81. The x of `w3` carries Word's 0.12 pt grid (1.56, not 1.5) and is compared within
/// `TOL_TABLE`, as `tbx8/ln3`.
#[test]
fn word_16_vml_text_box_text_starts_as_the_wps_box() {
    let cases = [
        ("default/small", 79.584, 315.17),
        ("default/over", 79.584, 315.17),
        ("t202/small", 79.584, 315.17),
        ("t202/over", 79.584, 315.17),
        ("ins0/over", 72.384, 311.57),
        ("w3/over", 80.664, 316.25),
        ("w6/over", 82.224, 317.81),
        ("nostroke/over", 79.224, 314.81),
    ];
    for (name, x, baseline) in cases {
        let (o, over) = vml8_case(name);
        let Some(got) = product_line_x(&vml8(o, over, "")) else { return };
        let (b001, s001) = (got["B001"], got.get("S001").copied().unwrap_or_else(|| panic!("vml8/{name}: the product draws no S001")));
        assert_eq!(s001.0, 1, "vml8/{name}: S001 on page 1");
        let (product_x, word_x) = (s001.1 - b001.1, x - WORD_B001_X);
        assert!((product_x - word_x).abs() <= TOL_TABLE, "vml8/{name} S001 - B001: product x {product_x:.3} pt, Word {word_x:.3} pt");
        assert!((s001.2 - baseline).abs() <= TOL_TABLE, "vml8/{name} S001: product baseline {:.2} pt, Word {baseline:.2} pt", s001.2);
    }
}

/// `vml8/*/over`: S005 lies below the clip, Word's PDF clip box, which is the wps box's: the default box and `t202` [72.384,
/// 304.01, 371.714, 356.09], `ins0` [72.384, 300.41, 371.714, 359.69], `w6` [75.024, 306.65, 369.074, 353.45], `nostroke` at the
/// box [72.024, 303.65, 372.074, 356.45]. `w3` (305.21) adds the 0.12 pt grid of half its outline and is left out, as `tbx8/ln3`.
/// `vml8/ins05/over`: the insets (36 + 36 pt) are taller than the box, and Word draws no text.
#[test]
fn word_16_vml_text_box_clip_is_the_wps_box_clip() {
    let cases = [
        ("default/over", [72.384, 304.01, 371.714, 356.09]),
        ("t202/over", [72.384, 304.01, 371.714, 356.09]),
        ("ins0/over", [72.384, 300.41, 371.714, 359.69]),
        ("w6/over", [75.024, 306.65, 369.074, 353.45]),
        ("nostroke/over", [72.024, 303.65, 372.074, 356.45]),
    ];
    for (name, word) in cases {
        let (o, over) = vml8_case(name);
        let Some(scene) = product_scene(&vml8(o, over, "")) else { return };
        check_clip(&format!("vml8/{name} S005"), &clips_of(&scene, "S005"), word);
    }
    let Some(small) = product_scene(&vml8(VML8, false, "")) else { return };
    assert!(clips_of(&small, "S003").is_empty(), "vml8/default/small: S003 lies inside the clip and has no clip");
    let (o, over) = vml8_case("ins05/over");
    let Some(ins05) = product_scene(&vml8(o, over, "")) else { return };
    assert!(ins05.pages[0].primitives.iter().any(|p| matches!(p, Primitive::Text { text, .. } if text.starts_with("S001"))), "vml8/ins05/over: the text is laid out");
    assert_eq!(dark_rows(&ins05, [74.0, 302.0, 296.0, 56.0]).iter().sum::<usize>(), 0, "vml8/ins05/over: dark pixels inside the box");
}

/// `vml8/fit/over` (`mso-fit-shape-to-text:t`, 60 pt, eight lines): the box grows to 418.35 pt (formula S008 411.77 + 2.64 + 3.6
/// + 0.375 = 418.385); S008 is drawn (no clip), S001 315.17.
#[test]
fn word_16_vml_text_box_fit_shape_to_text_grows_the_box() {
    let bytes = vml8(Vml8 { fit: true, ..VML8 }, true, "");
    check_absolute(&bytes, "S001", 1, 315.17, TOL_TABLE);
    check_absolute(&bytes, "S008", 1, 411.77, TOL_TABLE);
    let Some(scene) = product_scene(&bytes) else { return };
    let (top, bottom) = text_box_edges(&scene);
    assert!((top - 300.0).abs() <= TOL_TABLE, "vml8/fit/over: the box's top stays at 300 pt: product {top:.2} pt");
    assert!((bottom - 418.35).abs() <= TOL_TABLE, "vml8/fit/over: the box's bottom: product {bottom:.2} pt, Word 418.35 pt");
    assert!(clips_of(&scene, "S008").is_empty(), "vml8/fit/over: S008 lies inside the grown box and has no clip");
}

/// `vml8/anchor_bottom/small` and `anchor_middle/small`: `v-text-anchor` bottom and middle are the wps `anchor` b and ctr: S001
/// 515.83 and S003 543.43; S001 415.49 and S003 443.09.
#[test]
fn word_16_vml_text_anchor_moves_the_text_as_the_wps_anchor() {
    for (name, s001, s003) in [("anchor_bottom/small", 515.83, 543.43), ("anchor_middle/small", 415.49, 443.09)] {
        let (o, over) = vml8_case(name);
        let bytes = vml8(o, over, "");
        let Some(got) = product_baselines(&bytes) else { return };
        for (key, word) in [("S001", s001), ("S003", s003)] {
            let product = got.get(key).unwrap_or_else(|| panic!("vml8/{name}: the product draws no {key}")).1;
            assert!((product - word).abs() <= TOL_TABLE, "vml8/{name} {key}: product baseline {product:.2} pt, Word {word:.2} pt");
        }
    }
}

/// `vml8/nostroke/over`, product only: `stroked="f"` draws no outline; the box is a shape without stroke and fill at the box's
/// place, under its text.
#[test]
fn product_a_vml_text_box_without_stroke_draws_no_outline() {
    let Some(scene) = product_scene(&vml8(Vml8 { weight: None, ..VML8 }, true, "")) else { return };
    let boxes: Vec<_> = scene.pages[0]
        .primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::Shape { bounds, style, node_id, .. } if !node_id.contains('#') && pt(bounds.width) > 299.0 => Some((pt(bounds.x), pt(bounds.y), style.stroke.clone(), style.fill.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(boxes, vec![(72.0, 300.0, "none".to_owned(), "none".to_owned())], "the unstroked, unfilled box");
}

/// `vml8/rot90/small`, product only: Word turns the VML box's outline 90° about its centre and lays its text level in the turned
/// box (S001 at (100.94, 293.81)). The renderer has no turned boxes for text yet (owner decision 3 of §8 step 5f), so the product
/// draws the box unturned (S001 315.17) and reports the turn once on the anchor run, not blocking.
#[test]
fn product_a_turned_vml_text_box_is_drawn_unturned_and_reported() {
    let bytes = vml8(Vml8 { rotation: 90, ..VML8 }, false, "");
    let Some(scene) = product_scene(&bytes) else { return };
    let node = text_box_node(&scene);
    let turned: Vec<_> = scene.diagnostics.iter().filter(|d| d.code == crate::diag::FLOATING_OBJECT_NOT_RENDERED && d.node_id.as_deref() == Some(node.as_str())).collect();
    assert_eq!(turned.len(), 1, "one report of the turn: {:?}", scene.diagnostics);
    assert!(!turned[0].blocking && turned[0].message.contains("VML text box drawn without its rotation of 90 degrees"), "{:?}", turned[0]);
    let (top, bottom) = text_box_edges(&scene);
    assert!((top - 300.0).abs() <= TOL_TABLE && (bottom - 550.0).abs() <= TOL_TABLE, "the box is drawn unturned: {top:.2} to {bottom:.2} pt");
    check_absolute(&bytes, "S001", 1, 315.17, TOL_TABLE);
    let Some(plain) = product_scene(&vml8(VML8, false, "")) else { return };
    assert!(!plain.diagnostics.iter().any(|d| d.code == crate::diag::FLOATING_OBJECT_NOT_RENDERED), "a drawn, unturned VML box is not reported: {:?}", plain.diagnostics);
}

/// `vml8/mc/*`: Word draws the Choice's wps box (y 500: S001 515.23, S005 clip [72.384, 504.07, 371.714, 556.15]) when it knows
/// `Requires="wps"`, and the Fallback's VML box (y 300: S001 315.17, clip [72.384, 304.01, 371.714, 356.09]) when the prefix is
/// unknown (`zz`). Only one box is drawn. Word puts the box at y 500 0.06 pt lower than the formula (515.23 = 500 + 15.17 + 0.06,
/// its 0.12 pt grid), so the clip is compared from S001's baseline.
#[test]
fn word_16_alternate_content_draws_the_choice_word_knows_else_the_fallback() {
    for (requires, top, s001, clip) in [("wps", 500.0, 515.23, [72.384, 504.07, 371.714, 556.15]), ("zz", 300.0, 315.17, [72.384, 304.01, 371.714, 356.09])] {
        let bytes = vml8_alternate(requires, "");
        check_absolute(&bytes, "S001", 1, s001, TOL_TABLE);
        let Some(got) = product_baselines(&bytes) else { return };
        let shift = got["S001"].1 - s001;
        let clip = [clip[0], clip[1] + shift, clip[2], clip[3] + shift];
        let Some(scene) = product_scene(&bytes) else { return };
        let red = scene.pages[0].primitives.iter().filter(|p| matches!(p, Primitive::Shape { style, .. } if style.stroke.eq_ignore_ascii_case("#FF0000"))).count();
        assert_eq!(red, 1, "Requires={requires}: one box");
        let (box_top, _) = text_box_edges(&scene);
        assert!((box_top - top).abs() <= TOL_TABLE, "Requires={requires}: the box's top: product {box_top:.2} pt, Word {top:.2} pt");
        check_clip(&format!("vml8/mc Requires={requires} S005"), &clips_of(&scene, "S005"), clip);
        assert!(!scene.diagnostics.iter().any(|d| d.code == crate::diag::FLOATING_OBJECT_NOT_RENDERED), "Requires={requires}: the box is drawn: {:?}", scene.diagnostics);
    }
}

/// Product check (not a Word value): a VML box placed other than relative to the page is not measured; it is reported once on its
/// run and not drawn (no guess at its place).
#[test]
fn product_a_vml_text_box_placed_otherwise_is_reported_and_not_drawn() {
    let pict = format!("<w:r><w:pict>{}</w:pict></w:r>", vml_shape8(&tbx_content8(3, 0), (72, 300, 300, 250), VML8).replace("horizontal-relative:page", "horizontal-relative:margin"));
    let document = package5(&p8(&format!("{}{pict}", run(TNR, 12, "B001 anchor", None)), None, 0), None, None, None);
    let Some(scene) = product_scene(&document) else { return };
    let reports: Vec<_> = scene.diagnostics.iter().filter(|d| d.code == crate::diag::FLOATING_OBJECT_NOT_RENDERED).collect();
    assert_eq!(reports.len(), 1, "{:?}", scene.diagnostics);
    assert!(reports[0].message.contains("mso-position-horizontal-relative:margin") && !reports[0].blocking, "{:?}", reports[0]);
    assert!(!scene.pages[0].primitives.iter().any(|p| matches!(p, Primitive::Text { text, .. } if text.starts_with("S001"))), "the box's text is not drawn");
}

/// Product check (not a Word value): saving after an edit of another paragraph keeps the VML box and the `mc:AlternateContent`
/// byte for byte, and the reopened file draws the same box.
#[test]
fn product_vml_text_boxes_are_kept_on_save() {
    use designllm_contracts::{EngineAdapter, EngineContext, Operation};
    let product = Product::new();
    let assets = Assets::default();
    let after = p8(&run(TNR, 12, "B002 body", None), None, 0);
    let run_of = |bytes: &[u8]| {
        let xml = String::from_utf8(Package::open(bytes).unwrap().part("word/document.xml").unwrap().to_vec()).unwrap();
        let start = xml.find("<w:r><w:pict>").or_else(|| xml.find("<w:r><mc:AlternateContent")).expect("the box's run");
        let end_tag = if xml[start..].starts_with("<w:r><w:pict>") { "</w:pict></w:r>" } else { "</mc:AlternateContent></w:r>" };
        let end = start + xml[start..].find(end_tag).expect("the end of the box's run") + end_tag.len();
        xml[start..end].to_owned()
    };
    for (name, bytes) in [("vml8/default/small", vml8(VML8, false, &after)), ("vml8/mc/fallback", vml8_alternate("zz", &after))] {
        let artifact = product.open(&bytes, &assets).unwrap();
        let mut b002 = None;
        designllm_flow::tree::for_each_paragraph(crate::engine::document_of(&artifact).unwrap(), |p| {
            if p.runs.iter().map(|r| r.text.as_str()).collect::<String>().starts_with("B002") {
                b002 = Some(p.id.clone());
            }
        });
        let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
        let operation = Operation::SetText { node_id: b002.expect("B002"), text: "B002 edited".into() };
        let changed = crate::engine::DocxEngine.prepare_change(&artifact, &[operation], &ctx).expect("the edit applies").artifact;
        let saved = product.save(&changed, &assets).unwrap();
        assert_eq!(run_of(&saved), run_of(&bytes), "{name}: the box's run in the saved body");
        if !product.layout_fonts {
            continue;
        }
        let reopened = product.open(&saved, &assets).unwrap();
        let scene = product.layout(&reopened, &assets).unwrap();
        let (top, _) = text_box_edges(&scene);
        assert!((top - 300.0).abs() <= TOL_TABLE, "{name}: the reopened file's box at {top:.2} pt");
    }
}

// ---------------------------------------------------------------- 9th measurement: SUFF (word-layout-model-9.jsonl, §4.11, U41)
//
// A one-level list (level `w:ind` left 720 hanging 360) whose number is followed by `w:suff="space"`: Word's space is 0.278 of the
// number's font size whatever its font (record 214).

/// The script's `fam_suff9` numbering: one decimal level `lvl_text` with `w:suff` `suff`, `w:lvlJc` `jc`, level `w:ind` left 720 hanging
/// 360, and the run properties `font` at `size` pt.
fn suff_numbering(lvl_text: &str, suff: &str, jc: &str, (font, size): (&str, u32)) -> String {
    format!(
        r#"{XML_HEAD}<w:numbering {W}><w:abstractNum w:abstractNumId="0"><w:multiLevelType w:val="singleLevel"/><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:suff w:val="{suff}"/><w:lvlText w:val="{lvl_text}"/><w:lvlJc w:val="{jc}"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr>{}</w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#,
        suff_rpr(font, size)
    )
}

/// The script's `rpr9`: the four font slots `font` and the size `size` pt.
fn suff_rpr(font: &str, size: u32) -> String {
    let sz = half(size);
    format!(r#"<w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:eastAsia="{font}" w:cs="{font}"/><w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/></w:rPr>"#)
}

/// `suff/<name>`: `B001` with 160 twips after it, the list paragraph `T001 T002 T003` in `text` (font, pt) with its mark in `text`'s font
/// at `mark` pt, numbered by [`suff_numbering`] with the number in `number` (font, pt), and `AFTER line`.
fn suff_doc(number: (&str, u32), text: (&str, u32), lvl_text: &str, suff: &str, jc: &str, mark: u32) -> Vec<u8> {
    let test = format!(
        r#"<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>{}</w:pPr>{}</w:p>"#,
        suff_rpr(text.0, mark),
        run(text.0, text.1, "T001 T002 T003", None)
    );
    let before = paragraph(r#"w:before="0" w:after="160" w:line="240" w:lineRule="auto""#, &run(TNR, 12, "B001 before", None));
    package8(&format!("{before}{test}{}", line_para("AFTER line")), None, None, None, &suff_numbering(lvl_text, suff, jc, number))
}

/// A SUFF case: the case id, the number (font, pt), the text (font, pt), `w:lvlText`, `w:suff`, `w:lvlJc`, the mark size, and Word's
/// marker (its first word, x0 pt) and x0 of `T001`.
type SuffCase = (&'static str, (&'static str, u32), (&'static str, u32), &'static str, &'static str, &'static str, u32, (&'static str, f64), f64);

/// The number and the text in one font and size (TNR 12): the product draws the marker in the style of the paragraph's first run.
const SUFF_SAME_STYLE: [SuffCase; 6] = [
    ("suff/tnr12", (TNR, 12), (TNR, 12), "%1.", "space", "left", 12, ("1.", 90.024), 102.38),
    ("suff/tnr12_tab", (TNR, 12), (TNR, 12), "%1.", "tab", "left", 12, ("1.", 90.024), 108.02),
    ("suff/tnr12_mark24", (TNR, 12), (TNR, 12), "%1.", "space", "left", 24, ("1.", 90.024), 102.38),
    ("suff/tnr12_nodot", (TNR, 12), (TNR, 12), "%1", "space", "left", 12, ("1", 90.024), 99.384),
    ("suff/tnr12_jcright", (TNR, 12), (TNR, 12), "%1.", "space", "right", 12, ("1.", 77.664), 90.024),
    // `w:suff` nothing with a space typed in `w:lvlText`: the font's own space (TNR 3.0), not 0.278 em.
    ("suff/tnr12_textspace", (TNR, 12), (TNR, 12), "%1. ", "nothing", "left", 12, ("1.", 90.024), 102.02),
];

/// The number in another font or size than the text: Word draws the number in the level's `w:rPr`.
const SUFF_LEVEL_STYLE: [SuffCase; 10] = [
    ("suff/tnr24", (TNR, 24), (TNR, 12), "%1.", "space", "left", 12, ("1.", 90.024), 114.74),
    ("suff/tnr8", (TNR, 8), (TNR, 12), "%1.", "space", "left", 12, ("1.", 90.024), 98.304),
    ("suff/tnr18", (TNR, 18), (TNR, 12), "%1.", "space", "left", 12, ("1.", 90.024), 108.5),
    ("suff/cal12", (CALIBRI, 12), (TNR, 12), "%1.", "space", "left", 12, ("1.", 90.024), 102.5),
    ("suff/ari12", ("Arial", 12), (TNR, 12), "%1.", "space", "left", 12, ("1.", 90.024), 103.34),
    ("suff/cou12", ("Courier New", 12), (TNR, 12), "%1.", "space", "left", 12, ("1.", 90.024), 107.78),
    ("suff/mal12", ("Malgun Gothic", 12), (TNR, 12), "%1.", "space", "left", 12, ("1.", 90.024), 102.62),
    ("suff/tnr12_textcal11", (TNR, 12), (CALIBRI, 11), "%1.", "space", "left", 12, ("1.", 90.024), 102.38),
    ("suff/tnr12_text24", (TNR, 12), (TNR, 24), "%1.", "space", "left", 12, ("1.", 90.024), 102.38),
    ("suff/cou12_textspace", ("Courier New", 12), (TNR, 12), "%1. ", "nothing", "left", 12, ("1.", 90.024), 111.62),
];

/// One SUFF case in the product: the marker and `T001` at Word's x against `B001` (`TOL_LIST`).
fn check_suff(case: &SuffCase) {
    let &(id, number, text, lvl_text, suff, jc, mark, (marker, marker_x), t001) = case;
    let Some(got) = product_line_x(&suff_doc(number, text, lvl_text, suff, jc, mark)) else { return };
    let b001 = got["B001"].1;
    for (word, x) in [(marker, marker_x), ("T001", t001)] {
        let at = got.get(word).unwrap_or_else(|| panic!("{id}: the product draws no {word}")).1;
        let (product, measured) = (at - b001, x - WORD_B001_X);
        assert!((product - measured).abs() <= TOL_LIST, "{id} {word} - B001: product x {product:.2} pt, Word {measured:.2} pt");
    }
}

/// SUFF: after a TNR 12 number the space is 3.336 pt (not the TNR space, 3.0), whatever the mark's size, with or without the dot, and
/// after a right-aligned number; a tab and a space typed in `w:lvlText` are unchanged (§4.11).
#[test]
fn word_16_list_space_suffix_is_0_278_em_of_the_number() {
    for case in &SUFF_SAME_STYLE {
        check_suff(case);
    }
}

/// SUFF with the number in the level's own font or size: Word's space is still 0.278 of the number's size (TNR 24 6.672, Courier New
/// 12 3.336), and the number is drawn in the level's `w:rPr` over the first run's style (`numbering::marker_style`).
#[test]
fn word_16_list_number_takes_the_level_run_properties() {
    for case in &SUFF_LEVEL_STYLE {
        check_suff(case);
    }
}

// ---------------------------------------------------------------- 9th measurement: TABN (word-layout-model-9.jsonl, §4.11, U42)
//
// Tab characters in a line that starts left of the margin (negative `w:ind` left): Word's default tab stops lie at the left of the text
// area plus k · `w:defaultTabStop`, k negative too (record 214).

/// The script's `TAB8`: a TNR 12 run holding a tab.
const TABN_TAB: &str = r#"<w:r><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr><w:tab/></w:r>"#;

/// The script's `p9` of a TABN line: `w:ind` left `left` twips, single spacing, one TNR 12 run per part, a tab run for each `\t`.
fn tabn_para(left: i32, parts: &[&str]) -> String {
    let runs: String = parts.iter().map(|part| if *part == "\t" { TABN_TAB.to_owned() } else { run(TNR, 12, part, None) }).collect();
    format!(r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/><w:ind w:left="{left}"/></w:pPr>{runs}</w:p>"#)
}

/// `tabn/<name>`: `B001` with 160 twips after it, `test` in the body (`cell` false) or in column 1 of a 3000 + 6000 twip table whose
/// cells are shaded E0E0E0, and `AFTER line`; the settings give `w:defaultTabStop` `default_tab` twips when it is set (none otherwise,
/// Word's 720).
fn tabn_doc(test: &str, cell: bool, default_tab: Option<u32>) -> Vec<u8> {
    let body = if cell {
        let mine = Cell3 { pr: SHD_E0.to_owned(), ..Cell3::new(test.to_owned()) };
        let other = Cell3 { pr: SHD_E0.to_owned(), ..Cell3::new(line_para("R01C2 cell")) };
        table3(&[Row3 { trpr: String::new(), prex: Vec::new(), cells: vec![mine, other] }], &[3000, 6000], &hedges(None, None, None), None, "")
    } else {
        test.to_owned()
    };
    let before = paragraph(r#"w:before="0" w:after="160" w:line="240" w:lineRule="auto""#, &run(TNR, 12, "B001 before", None));
    let bytes = package(&format!("{before}{body}{}", line_para("AFTER line")), TNR, 12);
    let Some(twips) = default_tab else { return bytes };
    let mut package = Package::open(&bytes).unwrap();
    let settings = String::from_utf8(package.part("word/settings.xml").unwrap().to_vec()).unwrap();
    let settings = settings.replacen("<w:compat>", &format!(r#"<w:defaultTabStop w:val="{twips}"/><w:compat>"#), 1);
    package.set_part("word/settings.xml", settings.into_bytes()).unwrap();
    package.encode().unwrap()
}

/// The product's text primitives of page 1 by first word: (x pt, baseline pt) of each, in drawing order. `None` when the fonts the
/// measurement used are not installed.
fn tabn_words(bytes: &[u8]) -> Option<Vec<(String, f64, f64)>> {
    let scene = product_scene(bytes)?;
    Some(
        scene.pages[0]
            .primitives
            .iter()
            .filter_map(|p| match p {
                Primitive::Text { text, origin, .. } => text.split_whitespace().next().map(|word| (word.to_owned(), pt(origin.x), pt(origin.y))),
                _ => None,
            })
            .collect(),
    )
}

/// One TABN case: on the line of `first` (the test line's first word), each word of `expected` lies at Word's x against `B001 before`
/// (`TOL_LIST`).
fn check_tabn(id: &str, bytes: &[u8], first: &str, expected: &[(&str, f64)]) {
    let Some(words) = tabn_words(bytes) else { return };
    let (_, b001, b001_y) = words.iter().filter(|(word, ..)| word == "B001").min_by(|a, b| a.2.total_cmp(&b.2)).cloned().expect("B001 before");
    let (_, _, line_y) = words.iter().find(|(word, _, y)| word == first && *y > b001_y).cloned().unwrap_or_else(|| panic!("{id}: no {first} below B001"));
    for (word, x) in expected {
        let at = words.iter().find(|(w, _, y)| w == word && (*y - line_y).abs() < 0.01).unwrap_or_else(|| panic!("{id}: no {word} on the line of {first}: {words:?}")).1;
        let (product, measured) = (at - b001, x - WORD_B001_X);
        assert!((product - measured).abs() <= TOL_LIST, "{id} {word} - B001: product x {product:.2} pt, Word {measured:.2} pt");
    }
}

/// TABN in the body: after `A` at 0.0 (left −1440) or 18.0 (left −1080) the tab goes to 36.0, the stop one interval left of the margin;
/// from −36.0 (left −2160) the tabs go to 0.0, 36.0, 72.024 and 108.02; a word that ends past the margin (`AAAAAAAAA`, 78.0) goes to
/// 108.02. With `w:defaultTabStop` 1000 (50 pt) the stops are 21.96, 72.024 and 122.06 (§4.11).
#[test]
fn word_16_default_tab_stops_lie_left_of_the_margin_too() {
    let abc = ["A", "\t", "B001", "\t", "C001", "\t", "D001"];
    check_tabn("tabn/L-1440", &tabn_doc(&tabn_para(-1440, &["A", "\t", "B001"]), false, None), "A", &[("A", 0.0), ("B001", 36.0)]);
    check_tabn("tabn/L-1080", &tabn_doc(&tabn_para(-1080, &["A", "\t", "B001"]), false, None), "A", &[("A", 18.0), ("B001", 36.0)]);
    let tabs = tabn_doc(&tabn_para(-2160, &["A", "\t", "B001", "\t", "C001", "\t", "D001", "\t", "E001"]), false, None);
    check_tabn("tabn/L-2160_tabs", &tabs, "A", &[("B001", 0.0), ("C001", 36.0), ("D001", 72.024), ("E001", 108.02)]);
    check_tabn("tabn/L-1440_wide", &tabn_doc(&tabn_para(-1440, &["AAAAAAAAA", "\t", "B001"]), false, None), "AAAAAAAAA", &[("B001", 108.02)]);
    let wide = tabn_doc(&tabn_para(-1440, &abc), false, Some(1000));
    check_tabn("tabn/L-1440_def1000", &wide, "A", &[("A", 0.0), ("B001", 21.96), ("C001", 72.024), ("D001", 122.06)]);
}

/// TABN in a list and a cell: a number that ends left of the margin (level left −1440 or −1080, no hanging) is followed by the stop at
/// 36.0; in a cell (text left 77.424) the tab after `A` (5.4) goes to 41.4, one interval left of the cell's text (§4.11).
#[test]
fn word_16_default_tab_stops_left_of_the_margin_in_lists_and_cells() {
    for (name, left, marker) in [("lvlL-1440H0", -1440, 0.0), ("lvlL-1080H0", -1080, 18.0)] {
        let numbering = numbering8(Some(&[("left", left), ("hanging", 0)]), None, "left", 1);
        let before = paragraph(r#"w:before="0" w:after="160" w:line="240" w:lineRule="auto""#, &run(TNR, 12, "B001 before", None));
        let bytes = package8(&format!("{before}{}{}", lp8("T001 T002", &[], &[], None), line_para("AFTER line")), None, None, None, &numbering);
        check_tabn(&format!("tabn/num/{name}"), &bytes, "1.", &[("1.", marker), ("T001", 36.0)]);
    }
    check_tabn("tabn/cell/L-1440", &tabn_doc(&tabn_para(-1440, &["A", "\t", "B001"]), true, None), "A", &[("A", 5.4), ("B001", 41.4)]);
}

/// Product check (not a Word value): `w:defaultTabStop` reaches the default tab stops of a header and a text box as it does the body's.
/// With 1000 twips (50 pt) the tab after `A` (left −1440, 72 pt left of the text) goes to the stop 50 pt left of the text, 22 pt after
/// `A`'s start (36 pt with Word's default 720).
#[test]
fn product_default_tab_stop_reaches_headers_and_text_boxes() {
    let line = tabn_para(-1440, &["A", "\t", "B001"]);
    let with_settings = |bytes: Vec<u8>| {
        let mut package = Package::open(&bytes).unwrap();
        let settings = String::from_utf8(package.part("word/settings.xml").unwrap().to_vec()).unwrap();
        package.set_part("word/settings.xml", settings.replacen("<w:compat>", r#"<w:defaultTabStop w:val="1000"/><w:compat>"#, 1).into_bytes()).unwrap();
        package.encode().unwrap()
    };
    let header = with_settings(package5(&line_para("H000 body"), Some(&line), None, None));
    let Some(words) = tabn_words(&header) else { return };
    let x = |word: &str| words.iter().find(|(w, ..)| w == word).unwrap_or_else(|| panic!("no {word}: {words:?}")).1;
    assert!((x("B001") - x("A") - 22.0).abs() <= TOL_LIST, "header: A {:.2}, B001 {:.2} pt", x("A"), x("B001"));
    let anchor = paragraph(r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#, &format!("{}{}", run(TNR, 12, "H000 anchor", None), text_box5(&line, (72, 300, 300, 250))));
    let Some(words) = tabn_words(&with_settings(package5(&anchor, None, None, None))) else { return };
    let x = |word: &str| words.iter().find(|(w, ..)| w == word).unwrap_or_else(|| panic!("no {word}: {words:?}")).1;
    assert!((x("B001") - x("A") - 22.0).abs() <= TOL_LIST, "text box: A {:.2}, B001 {:.2} pt", x("A"), x("B001"));
}

// ---------------------------------------------------------------- 8th measurement: VAN (word-layout-model-8.jsonl, §4.12)
//
// Hidden text (`w:vanish`), printed with hidden text off (record 217). A paragraph whose mark is hidden and that shows no run takes
// no room, its spacing included; `w:webHidden` and `w:specVanish` alone hide nothing. A hidden run takes no room in its line. The
// last paragraph of a table cell keeps the line of its mark even when hidden. A line that shows nothing but tabs, a floating anchor
// or hidden runs, and the empty line after a `w:br`, is a line of the mark (U32, U33); a lowered or script mark is a normal line
// (U31). The documents are the script's `fam_van8` ones (6th round `framed6`, `styles6` TNR 12); B001 is at 83.16 pt.

/// The script's `r8(text, pre)`: a TNR 12 pt run, `pre` (`w:vanish`) before its `w:sz`.
fn van_r(text: &str, pre: &str) -> String {
    format!(r#"<w:r><w:rPr><w:rFonts w:ascii="{TNR}" w:hAnsi="{TNR}" w:eastAsia="{TNR}" w:cs="{TNR}"/>{pre}<w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

/// The script's `mark8(size, pre, post)`: a TNR mark, `pre` before its `w:sz` (`w:vanish`, `w:webHidden`, `w:position`), `post`
/// after its `w:szCs` (`w:vertAlign`, `w:specVanish`).
fn van_mark(size: u32, pre: &str, post: &str) -> String {
    let sz = half(size);
    format!(r#"<w:rPr><w:rFonts w:ascii="{TNR}" w:hAnsi="{TNR}" w:eastAsia="{TNR}" w:cs="{TNR}"/>{pre}<w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/>{post}</w:rPr>"#)
}

/// The hidden TNR 12 pt mark.
fn van_hidden() -> String {
    van_mark(12, "<w:vanish/>", "")
}

/// The script's `p8(runs, before, after, line, rule, mark)`: `w:spacing` `before`, `after` twips, `line` of the rule `rule`, the
/// mark `mark` (TNR 12 pt when None).
fn van_p(runs: &str, mark: Option<&str>, (before, after): (u32, u32), (line, rule): (u32, &str)) -> String {
    let mark = mark.map_or_else(|| van_mark(12, "", ""), str::to_owned);
    format!(r#"<w:p><w:pPr><w:spacing w:before="{before}" w:after="{after}" w:line="{line}" w:lineRule="{rule}"/>{mark}</w:pPr>{runs}</w:p>"#)
}

/// [`van_p`] with single spacing and no space before or after.
fn van_p1(runs: &str, mark: Option<&str>) -> String {
    van_p(runs, mark, (0, 0), (240, "auto"))
}

/// The script's `anchored_picture(300, 400, 50, 50)`: a floating picture behind the text, placed from the page's top left corner.
fn van_anchor() -> String {
    let [px, py, cx, cy] = [300, 400, 50, 50].map(|v: i64| v * EMU_PER_PT);
    format!(
        r#"<w:r><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="1" behindDoc="1" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="page"><wp:posOffset>{px}</wp:posOffset></wp:positionH><wp:positionV relativeFrom="page"><wp:posOffset>{py}</wp:posOffset></wp:positionV><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapNone/><wp:docPr id="1" name="Picture 1"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="p1.png"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg1"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>"#
    )
}

/// `van/<name>` body cases: the paragraph between B001 and AFTER, and Word's AFTER.
fn van_cases() -> Vec<(&'static str, String, f64)> {
    let van = "<w:vanish/>";
    let tab = format!("<w:r>{RPR_TNR12}<w:tab/></w:r>");
    let br = format!("<w:r>{RPR_TNR12}<w:br/></w:r>");
    let sup = r#"<w:vertAlign w:val="superscript"/>"#;
    vec![
        ("ref", String::new(), 96.98),
        ("vanish", van_p1("", Some(&van_hidden())), 96.98),
        ("webhidden", van_p1("", Some(&van_mark(12, "<w:webHidden/>", ""))), 110.78),
        ("specvanish", van_p1("", Some(&van_mark(12, "", "<w:specVanish/>"))), 110.78),
        ("vanish_spec", van_p1("", Some(&van_mark(12, van, "<w:specVanish/>"))), 96.98),
        ("vanish_space", van_p("", Some(&van_hidden()), (240, 240), (240, "auto")), 96.98),
        ("hiddenrun", van_p1(&van_r("T001 text", van), None), 110.78),
        ("hiddenrun_vanishmark", van_p1(&van_r("T001 text", van), Some(&van_hidden())), 96.98),
        ("hiddenrun_mark24", van_p1(&van_r("T001 text", van), Some(&van_mark(24, "", ""))), 124.58),
        ("pos-6", van_p1("", Some(&van_mark(12, r#"<w:position w:val="-12"/>"#, ""))), 110.78),
        ("sup", van_p1("", Some(&van_mark(12, "", sup))), 110.78),
        ("sub", van_p1("", Some(&van_mark(12, "", r#"<w:vertAlign w:val="subscript"/>"#))), 110.78),
        ("sup24", van_p1("", Some(&van_mark(24, "", sup))), 124.58),
        ("anchor_only24", van_p1(&van_anchor(), Some(&van_mark(24, "", ""))), 124.58),
        ("br_end", van_p1(&format!("{}{br}", van_r("T001 text", "")), None), 124.58),
        ("br_end_mark24", van_p1(&format!("{}{br}", van_r("T001 text", "")), Some(&van_mark(24, "", ""))), 138.38),
        ("tab_only_mark24", van_p1(&tab, Some(&van_mark(24, "", ""))), 124.58),
    ]
}

/// VAN: a hidden empty paragraph takes no room (`vanish`, `vanish_spec`, and its 12 pt before and after with it: `vanish_space`);
/// `webhidden` and `specvanish` are lines. A hidden run takes no room: a paragraph of one is a line of its mark (`hiddenrun`
/// 13.80, `hiddenrun_mark24` 27.60) or nothing when the mark is hidden too. A mark lowered 6 pt, superscript or subscript is a
/// normal line of its size (U31). An anchor-only paragraph, the empty line after a `w:br` and a tab-only line are lines of the mark
/// (U32, U33: 27.60 for a 24 pt mark).
#[test]
fn word_16_hidden_marks_and_runs_take_no_room() {
    for (name, test, after) in van_cases() {
        let bytes = framed6(&test, "tnr12");
        let Some(got) = product_baselines(&bytes) else { return };
        let product = got["AFTER"].1 - got["B001"].1;
        let word = after - 83.16;
        assert!((product - word).abs() <= TOL_TABLE, "van/{name}: AFTER − B001 product {product:.2} pt, Word {word:.2} pt");
        if name.starts_with("hiddenrun") {
            assert!(!got.contains_key("T001"), "van/{name}: the hidden run is drawn");
        }
        if name.starts_with("br_end") {
            let t001 = got["T001"].1 - got["B001"].1;
            assert!((t001 - 13.82).abs() <= TOL_TABLE, "van/{name}: T001 − B001 product {t001:.2} pt, Word 13.82 pt");
        }
    }
}

/// `emp/vanish` (record 206): a hidden empty paragraph takes no space in Word (AFTER − B001 13.82, as `ref`).
#[test]
fn word_16_hidden_empty_paragraph_takes_no_space() {
    let bytes = framed6(&empty6(&mark6(Some(TNR), None, Some(12), None, "<w:vanish/>")), "tnr12");
    check_steps(&bytes, &[("B001", 83.16), ("AFTER", 96.98)], TOL_TABLE);
}

/// `van/text_vanishmark`: a paragraph with text and a hidden mark keeps its text (T001 at 96.98), and Word runs AFTER on into T001's
/// line (both at 96.98; the join, §8 step 5f (h), record 219).
#[test]
fn word_16_text_with_a_hidden_mark_keeps_its_text() {
    let bytes = framed6(&van_p1(&van_r("T001 text", ""), Some(&van_hidden())), "tnr12");
    let Some(got) = product_baselines(&bytes) else { return };
    let t001 = got["T001"].1 - got["B001"].1;
    assert!((t001 - 13.82).abs() <= TOL_TABLE, "van/text_vanishmark: T001 − B001 product {t001:.2} pt, Word 13.82 pt");
    let after = got["AFTER"].1 - got["B001"].1;
    assert!((after - 13.82).abs() <= TOL_TABLE, "van/text_vanishmark: AFTER − B001 product {after:.2} pt, Word 13.82 pt (T001's line)");
}

/// VAN cell: the last paragraph of a cell keeps one line of its mark when hidden (`vanish_only` R03C1 − R01C1 27.60, `text_vanish`
/// 41.40 as `ref2`), and a hidden first paragraph adds nothing (`vanish_text`: R02C1 − R01C1 13.80, R03C1 − R01C1 27.60).
#[test]
fn word_16_hidden_cell_paragraph_keeps_the_last_line() {
    let mark = tnr_mark(12);
    let hidden = van_p1("", Some(&van_hidden()));
    let r02 = p6(Some("R02C1 text"), &mark, None, None, None);
    let cases = [
        ("ref2", format!("{r02}<w:p/>"), None, 41.40),
        ("vanish_only", hidden.clone(), None, 27.60),
        ("text_vanish", format!("{r02}{hidden}"), None, 41.40),
        ("vanish_text", format!("{hidden}{r02}"), Some(13.80), 27.60),
    ];
    for (name, paras, r02_word, r03_word) in cases {
        let bytes = framed6(&cell_table6(paras, None), "tnr12");
        let Some(got) = product_baselines(&bytes) else { return };
        let r01 = got["R01C1"].1;
        let r03 = got["R03C1"].1 - r01;
        assert!((r03 - r03_word).abs() <= TOL_TABLE, "van/cell/{name}: R03C1 − R01C1 product {r03:.2} pt, Word {r03_word:.2} pt");
        if let Some(word) = r02_word {
            let r02 = got["R02C1"].1 - r01;
            assert!((r02 - word).abs() <= TOL_TABLE, "van/cell/{name}: R02C1 − R01C1 product {r02:.2} pt, Word {word:.2} pt");
        }
    }
}

/// VAN end: after 58 exact 12 pt lines the page has no room for a line; a last empty paragraph takes a second page, a hidden one
/// does not (Word: 2 pages, 1 page).
#[test]
fn word_16_hidden_last_paragraph_takes_no_page() {
    let fill: String = (1..=58).map(|k| van_p(&van_r(&format!("F{k:03} f"), ""), None, (0, 0), (240, "exact"))).collect();
    for (name, last, pages) in [("plain", "<w:p/>".to_owned(), 2), ("vanish", van_p1("", Some(&van_hidden())), 1)] {
        let bytes = restyle6(&package5(&format!("{fill}{last}"), None, None, None), "tnr12");
        let Some(scene) = product_scene(&bytes) else { return };
        assert_eq!(scene.pages.len(), pages, "van/end/{name}: pages");
    }
}

/// VAN header: a header of an exact 30 pt row and a last paragraph; an empty one ends the block 13.80 lower (B001 90.38), a hidden
/// one takes no room and the body starts at the top margin (83.16).
#[test]
fn word_16_hidden_last_header_paragraph_takes_no_room() {
    for (name, last, b001) in [("plain", van_p1("", None), 90.38), ("vanish", van_p1("", Some(&van_hidden())), 83.16)] {
        let bytes = restyle6(&hht5(false, "exact", 30, "nil", 1, &last), "tnr12");
        let Some(got) = product_baselines(&bytes) else { return };
        let (page, y) = got["B001"];
        assert_eq!(page, 1, "van/hdr/{name}: B001 page");
        assert!((y - b001).abs() <= TOL_TABLE, "van/hdr/{name}: B001 product {y:.2} pt, Word {b001:.2} pt");
    }
}

/// Product check (not a Word value): a hidden run takes no width, so the text after it starts at the margin (72 pt).
#[test]
fn product_hidden_run_takes_no_width() {
    let runs = format!("{}{}", van_r("H001 hidden ", "<w:vanish/>"), van_r("V001 shown", ""));
    let bytes = framed6(&van_p1(&runs, None), "tnr12");
    let Some(scene) = product_scene(&bytes) else { return };
    let mut v001 = None;
    for primitive in &scene.pages[0].primitives {
        if let Primitive::Text { text, origin, .. } = primitive {
            assert!(!text.contains("H001"), "the hidden run is drawn: {text}");
            if text.starts_with("V001") {
                v001.get_or_insert(origin.x as f64 / EMU_PER_PT as f64);
            }
        }
    }
    let x = v001.expect("V001 is drawn");
    assert!((x - 72.0).abs() <= TOL, "V001 x {x:.2} pt, expected the margin 72 pt");
}

/// Product check (not a Word value): the layout reads `w:vanish` and leaves it to the file. After an edit of another paragraph, the
/// saved body keeps every `w:vanish` (marks and runs) and the hidden run's text, and the reopened file still hides them.
#[test]
fn product_hidden_runs_and_marks_are_kept_on_save() {
    use designllm_contracts::{EngineAdapter, EngineContext, Operation};
    let product = Product::new();
    let assets = Assets::default();
    let test = format!("{}{}", van_p1("", Some(&van_hidden())), van_p1(&van_r("T001 hidden", "<w:vanish/>"), Some(&van_hidden())));
    let bytes = framed6(&test, "tnr12");
    let body_of = |bytes: &[u8]| String::from_utf8(Package::open(bytes).unwrap().part("word/document.xml").unwrap().to_vec()).unwrap();
    let original = body_of(&bytes);
    let artifact = product.open(&bytes, &assets).unwrap();
    let mut b001 = None;
    designllm_flow::tree::for_each_paragraph(crate::engine::document_of(&artifact).unwrap(), |p| {
        if b001.is_none() && p.runs.iter().map(|r| r.text.as_str()).collect::<String>().starts_with("B001") {
            b001 = Some(p.id.clone());
        }
    });
    let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
    let operation = Operation::SetText { node_id: b001.expect("B001"), text: "B001 edited".into() };
    let changed = crate::engine::DocxEngine.prepare_change(&artifact, &[operation], &ctx).expect("the edit applies").artifact;
    let saved = product.save(&changed, &assets).unwrap();
    let body = body_of(&saved);
    assert_eq!(body.matches("<w:vanish/>").count(), original.matches("<w:vanish/>").count(), "w:vanish in the saved body");
    let hidden = |xml: &str| xml[xml.find("</w:p>").unwrap() + 6..xml.find("AFTER line").unwrap()].to_owned();
    assert_eq!(hidden(&body), hidden(&original), "the hidden paragraphs are saved as they were");
    let reopened = product.open(&saved, &assets).unwrap();
    if product.layout_fonts {
        let scene = product.layout(&reopened, &assets).unwrap();
        let texts: Vec<&str> = scene.pages.iter().flat_map(|p| &p.primitives).filter_map(|p| match p { Primitive::Text { text, .. } => Some(text.as_str()), _ => None }).collect();
        assert!(!texts.iter().any(|t| t.contains("T001")), "the reopened file draws the hidden run");
    }
}

// ---------------------------------------------------------------- 9th measurement: JOIN (word-layout-model-9.jsonl, §4.12, U44)
//
// A paragraph with text whose mark is hidden is laid out with the next paragraph as one paragraph (record 219): nothing between them,
// the first paragraph's indents, alignment, list marker, space before, `keepNext` and `pageBreakBefore`, the last one's space after,
// and on each line the line spacing of the paragraph of its last character. No join before a table (then no space after either),
// before a paragraph with `pageBreakBefore`, or at the end of a cell, the document or a header. The documents are the script's
// `fam_join9` ones (`write_docx8`): B001 with 8 pt after it, P1 (`T` words, hidden mark), P2 (`U` words), AFTER.

/// The script's `SHORT_T`, `SHORT_U`.
const JOIN_T: &str = "T001 T002 T003";
const JOIN_U: &str = "U001 U002 U003";

/// The properties of a paragraph of the script's `p9` (`p8` with `pre` first in its `w:pPr`): `w:keepNext`/`w:pageBreakBefore`
/// (`pre`), `w:numPr`, `w:tabs` (val, pos twips), `w:spacing` (before, after twips, line and rule), `w:ind` (twips), `w:jc`, the mark
/// (`None` a TNR 12 pt one).
#[derive(Clone, Copy)]
struct Jp<'a> {
    pre: &'a str,
    num: bool,
    tabs: &'a [(&'a str, i32)],
    before: u32,
    after: u32,
    line: (u32, &'a str),
    ind: &'a [(&'a str, i32)],
    jc: Option<&'a str>,
    mark: Option<&'a str>,
}

const JP: Jp<'static> = Jp { pre: "", num: false, tabs: &[], before: 0, after: 0, line: (240, "auto"), ind: &[], jc: None, mark: None };

/// The script's `p9(runs, ...)`.
fn join_p(runs: &str, o: Jp) -> String {
    let num = if o.num { r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>"# } else { "" };
    let stops: String = o.tabs.iter().map(|(v, p)| format!(r#"<w:tab w:val="{v}" w:pos="{p}"/>"#)).collect();
    let tabs = if stops.is_empty() { String::new() } else { format!("<w:tabs>{stops}</w:tabs>") };
    let attrs: String = o.ind.iter().map(|(k, v)| format!(r#" w:{k}="{v}""#)).collect();
    let ind = if attrs.is_empty() { String::new() } else { format!("<w:ind{attrs}/>") };
    let jc = o.jc.map(|j| format!(r#"<w:jc w:val="{j}"/>"#)).unwrap_or_default();
    let mark = o.mark.map_or_else(|| van_mark(12, "", ""), str::to_owned);
    let (before, after, (line, rule)) = (o.before, o.after, o.line);
    format!(r#"<w:p><w:pPr>{}{num}{tabs}<w:spacing w:before="{before}" w:after="{after}" w:line="{line}" w:lineRule="{rule}"/>{ind}{jc}{mark}</w:pPr>{runs}</w:p>"#, o.pre)
}

/// The script's `r8(text, size=size)`: a TNR run.
fn join_r(text: &str, size: u32) -> String {
    run(TNR, size, text, None)
}

/// P1 of a join: the TNR 12 run `text` and a hidden TNR 12 mark (the script's `VAN9`), with `o`.
fn join_p1(text: &str, o: Jp) -> String {
    let hidden = van_hidden();
    join_p(&join_r(text, 12), Jp { mark: Some(&hidden), ..o })
}

/// A TNR 12 paragraph of `text` with `o`.
fn join_p2(text: &str, o: Jp) -> String {
    join_p(&join_r(text, 12), o)
}

/// B001 with 8 pt after it (the script's `B001_8`).
fn join_b001() -> String {
    paragraph(r#"w:before="0" w:after="160" w:line="240" w:lineRule="auto""#, &run(TNR, 12, "B001 before", None))
}

/// The script's `frame`: B001, `paras`, AFTER, in the package of `write_docx8` with the numbering of `numbering8()` when `numbered`.
fn join_doc(paras: &[String], numbered: bool) -> Vec<u8> {
    let body = format!("{}{}{}", join_b001(), paras.concat(), line_para("AFTER line"));
    if numbered {
        package8(&body, None, None, None, &numbering8(None, None, "left", 1))
    } else {
        package5(&body, None, None, None)
    }
}

/// The JOIN tables (the script's `table4`, every edge nil, cell margins 0): `one`, the shaded cell `R01C1 cell` of `table_next`;
/// `join`, P1 and P2 in one shaded cell above `R02C1 cell`; `end`, P1 alone in the first of two 4500 twip cells.
fn join_table(kind: &str) -> String {
    let shaded = |paras: String| Cell3 { pr: SHD_E0.to_owned(), ..Cell3::new(paras) };
    let row = |cells: Vec<Cell3>| Row3 { trpr: String::new(), prex: Vec::new(), cells };
    let nil = hedges(None, None, None);
    match kind {
        "one" => table3(&[row(vec![shaded(line_para("R01C1 cell"))])], &[9000], &nil, None, ""),
        "join" => {
            let rows = [row(vec![shaded(format!("{}{}", join_p1(JOIN_T, JP), join_p2(JOIN_U, JP)))]), row(vec![Cell3::new(line_para("R02C1 cell"))])];
            table3(&rows, &[9000], &nil, None, "")
        }
        "end" => {
            let rows = [
                row(vec![shaded(join_p1(JOIN_T, JP)), Cell3::new(line_para("R01C2 cell"))]),
                row(vec![Cell3::new(line_para("R02C1 cell")), Cell3::new(line_para("R02C2 cell"))]),
            ];
            table3(&rows, &[4500, 4500], &nil, None, "")
        }
        other => panic!("join table {other}"),
    }
}

/// The document of `join/<name>` (the script's `fam_join9`), the `keep` cases ([`join_keep`]) and the header apart.
fn join_case(name: &str) -> Vec<u8> {
    let (t, u) = (JOIN_T, JOIN_U);
    let (long_t, long_u) = (words8("T", 20), words8("U", 40));
    let ind = |pairs: &'static [(&'static str, i32)]| Jp { ind: pairs, ..JP };
    let jc = |j: &'static str| Jp { jc: Some(j), ..JP };
    let hidden = van_hidden();
    let p1_with = |runs: &str, o: Jp| join_p(runs, Jp { mark: Some(&hidden), ..o });
    let frame = |paras: &[String]| join_doc(paras, false);
    match name {
        "ref" => frame(&[join_p2(t, JP), join_p2(u, JP)]),
        "base" => frame(&[join_p1(t, JP), join_p2(u, JP)]),
        "base_trailing_space" => frame(&[join_p1(&format!("{t} "), JP), join_p2(u, JP)]),
        "before/p1" => frame(&[join_p1(t, Jp { before: 240, ..JP }), join_p2(u, JP)]),
        "before/p2" => frame(&[join_p1(t, JP), join_p2(u, Jp { before: 240, ..JP })]),
        "before/both" => frame(&[join_p1(t, Jp { before: 120, ..JP }), join_p2(u, Jp { before: 360, ..JP })]),
        "after/p1" => frame(&[join_p1(t, Jp { after: 240, ..JP }), join_p2(u, JP)]),
        "after/p2" => frame(&[join_p1(t, JP), join_p2(u, Jp { after: 240, ..JP })]),
        "after/ref_p2" => frame(&[join_p2(t, JP), join_p2(u, Jp { after: 240, ..JP })]),
        "before/ref_p1" => frame(&[join_p2(t, Jp { before: 240, ..JP }), join_p2(u, JP)]),
        "before/ref_p2" => frame(&[join_p2(t, JP), join_p2(u, Jp { before: 240, ..JP })]),
        "ind/p1/L720" => frame(&[join_p1(&long_t, ind(&[("left", 720)])), join_p2(&long_u, JP)]),
        "ind/p1/F720" => frame(&[join_p1(&long_t, ind(&[("firstLine", 720)])), join_p2(&long_u, JP)]),
        "ind/p1/L1440H720" => frame(&[join_p1(&long_t, ind(&[("left", 1440), ("hanging", 720)])), join_p2(&long_u, JP)]),
        "ind/p1/R1440" => frame(&[join_p1(&long_t, ind(&[("right", 1440)])), join_p2(&long_u, JP)]),
        "ind/p2/L720" => frame(&[join_p1(&long_t, JP), join_p2(&long_u, ind(&[("left", 720)]))]),
        "ind/p2/F720" => frame(&[join_p1(&long_t, JP), join_p2(&long_u, ind(&[("firstLine", 720)]))]),
        "ind/p2/L1440H720" => frame(&[join_p1(&long_t, JP), join_p2(&long_u, ind(&[("left", 1440), ("hanging", 720)]))]),
        "ind/p2/R1440" => frame(&[join_p1(&long_t, JP), join_p2(&long_u, ind(&[("right", 1440)]))]),
        "jc/p1center" => frame(&[join_p1(&long_t, jc("center")), join_p2(&long_u, JP)]),
        "jc/p2center" => frame(&[join_p1(&long_t, JP), join_p2(&long_u, jc("center"))]),
        "jc/p1right_p2left" => frame(&[join_p1(&long_t, jc("right")), join_p2(&long_u, jc("left"))]),
        "jc/p1both_p2right" => frame(&[join_p1(&long_t, jc("both")), join_p2(&long_u, jc("right"))]),
        "line/p1exact24" => frame(&[join_p1(&long_t, Jp { line: (480, "exact"), ..JP }), join_p2(&long_u, JP)]),
        "line/p2exact24" => frame(&[join_p1(&long_t, JP), join_p2(&long_u, Jp { line: (480, "exact"), ..JP })]),
        "line/p1double" => frame(&[join_p1(&long_t, Jp { line: (480, "auto"), ..JP }), join_p2(&long_u, JP)]),
        "tab/p1stop" | "tab/p2stop" | "tab/both" => {
            let (t1, t2): (&[(&str, i32)], &[(&str, i32)]) = match name {
                "tab/p1stop" => (&[("left", 5040)], &[]),
                "tab/p2stop" => (&[], &[("left", 5040)]),
                _ => (&[("left", 2880)], &[("left", 5040)]),
            };
            let tab = format!("<w:r>{RPR_TNR12}<w:tab/></w:r>");
            let p1 = p1_with(&format!("{}{tab}{}", join_r("T001", 12), join_r("T002", 12)), Jp { tabs: t1, ..JP });
            let p2 = join_p(&format!("{}{tab}{}", join_r("U001", 12), join_r("U002", 12)), Jp { tabs: t2, ..JP });
            frame(&[p1, p2])
        }
        "pbb/p1" => frame(&[join_p1(t, Jp { pre: "<w:pageBreakBefore/>", ..JP }), join_p2(u, JP)]),
        "pbb/p2" => frame(&[join_p1(t, JP), join_p2(u, Jp { pre: "<w:pageBreakBefore/>", ..JP })]),
        "chain3/ind" => {
            let p2 = p1_with(&join_r(&long_u, 12), ind(&[("left", 1440)]));
            frame(&[join_p1(&long_t, ind(&[("left", 720)])), p2, join_p2(&words8("V", 40), ind(&[("left", 2160)]))])
        }
        "chain3/space" => {
            let p2 = p1_with(&join_r(u, 12), Jp { before: 240, after: 240, ..JP });
            frame(&[join_p1(t, Jp { before: 120, after: 120, ..JP }), p2, join_p2("V001 V002", Jp { before: 360, after: 360, ..JP })])
        }
        "chain3/jc" => frame(&[join_p1(t, jc("right")), p1_with(&join_r(u, 12), jc("center")), join_p2("V001 V002", JP)]),
        "size/p1_24" => frame(&[p1_with(&join_r(t, 24), JP), join_p2(u, JP)]),
        "size/p2_24" => frame(&[join_p1(t, JP), join_p(&join_r(u, 24), JP)]),
        "size/p1mark24" => {
            let hidden24 = van_mark(24, "<w:vanish/>", "");
            frame(&[join_p(&join_r(t, 12), Jp { mark: Some(&hidden24), ..JP }), join_p2(u, JP)])
        }
        "size/p2mark24" => {
            let mark24 = van_mark(24, "", "");
            frame(&[join_p1(t, JP), join_p2(u, Jp { mark: Some(&mark24), ..JP })])
        }
        "empty_next" => frame(&[join_p1(t, JP), join_p("", JP)]),
        "table_next" => frame(&[join_p1(t, JP), join_table("one")]),
        "cell/join" => frame(&[join_table("join")]),
        "cell/end" => frame(&[join_table("end")]),
        "cell/before_table" => frame(&[join_p1(t, Jp { after: 240, ..JP }), join_table("one")]),
        "num/both" => join_doc(&[join_p1(t, Jp { num: true, ..JP }), join_p2(u, Jp { num: true, ..JP })], true),
        "num/p2" => join_doc(&[join_p1(t, JP), join_p2(u, Jp { num: true, ..JP })], true),
        "num/p1" => join_doc(&[join_p1(t, Jp { num: true, ..JP }), join_p2(u, JP)], true),
        "num/both_long" => join_doc(&[join_p1(&long_t, Jp { num: true, ..JP }), join_p2(&long_u, Jp { num: true, ..JP })], true),
        "doc_end" => package5(&format!("{}{}", join_b001(), join_p1(t, JP)), None, None, None),
        other => panic!("no join case {other}"),
    }
}

/// `join/keep/<name>`: 57 exact 12 pt lines `F…`, the joined line (P1 with `w:keepNext` for `p1`, P2 with it for `p2`), AFTER, every
/// paragraph exact 12 pt.
fn join_keep(name: &str) -> Vec<u8> {
    let exact = Jp { line: (240, "exact"), ..JP };
    let fill: String = (1..=57).map(|k| join_p2(&format!("F{k:03} f"), exact)).collect();
    let (k1, k2) = match name {
        "none" => ("", ""),
        "p1" => ("<w:keepNext/>", ""),
        "p2" => ("", "<w:keepNext/>"),
        other => panic!("keep {other}"),
    };
    let body = format!("{fill}{}{}{}", join_p1(JOIN_T, Jp { pre: k1, ..exact }), join_p2(JOIN_U, Jp { pre: k2, ..exact }), join_p2("AFTER line", exact));
    package5(&body, None, None, None)
}

/// A word the product draws: its text, page, baseline and the x of its start and end (pt). A word that runs on from one text primitive
/// into the next (`T003U001`) is two words here, the second starting where the first ends.
#[derive(Debug, Clone)]
struct JoinWord {
    word: String,
    page: u32,
    y: f64,
    x0: f64,
    x1: f64,
}

/// The words of the product's text primitives (ASCII text: a byte is a grapheme, so `caret_x` gives each byte's x). `None` when the
/// fonts the measurement used are not installed.
fn join_words(bytes: &[u8]) -> Option<Vec<JoinWord>> {
    let scene = product_scene(bytes)?;
    let mut out = Vec::new();
    for (index, page) in scene.pages.iter().enumerate() {
        for primitive in &page.primitives {
            let Primitive::Text { text, origin, shaped, .. } = primitive else { continue };
            let x = |byte: usize| pt(origin.x + shaped.caret_x.get(byte).copied().unwrap_or(shaped.size.width));
            let mut start = None;
            for (k, c) in text.char_indices().chain(Some((text.len(), ' '))) {
                match (start, c == ' ' || c == '\t') {
                    (None, false) => start = Some(k),
                    (Some(s), true) => {
                        out.push(JoinWord { word: text[s..k].to_owned(), page: index as u32 + 1, y: pt(origin.y), x0: x(s), x1: x(k) });
                        start = None;
                    }
                    _ => {}
                }
            }
        }
    }
    Some(out)
}

/// A line the product draws: its page, baseline, the x of its first word's start and of its last word's end, and its words in order.
#[derive(Debug)]
struct JoinLine {
    page: u32,
    y: f64,
    x0: f64,
    x1: f64,
    words: Vec<String>,
}

/// The lines of [`join_words`]: the words of one page and baseline, top to bottom.
fn join_lines(words: &[JoinWord]) -> Vec<JoinLine> {
    let mut lines: Vec<JoinLine> = Vec::new();
    let mut sorted: Vec<&JoinWord> = words.iter().collect();
    sorted.sort_by(|a, b| (a.page, a.y, a.x0).partial_cmp(&(b.page, b.y, b.x0)).unwrap());
    for w in sorted {
        match lines.last_mut() {
            Some(line) if line.page == w.page && (line.y - w.y).abs() < 0.01 => {
                line.x1 = line.x1.max(w.x1);
                line.words.push(w.word.clone());
            }
            _ => lines.push(JoinLine { page: w.page, y: w.y, x0: w.x0, x1: w.x1, words: vec![w.word.clone()] }),
        }
    }
    lines
}

/// The word `word` of `words` (its first one), for case `id`.
fn join_word<'w>(id: &str, words: &'w [JoinWord], word: &str) -> &'w JoinWord {
    words.iter().find(|w| w.word == word).unwrap_or_else(|| panic!("join/{id}: the product draws no {word}: {words:?}"))
}

/// The lines of the test paragraphs of case `id`: the lines after B001 and before AFTER.
fn join_test_lines(id: &str, words: &[JoinWord]) -> Vec<JoinLine> {
    let lines = join_lines(words);
    let b001 = lines.iter().position(|l| l.words.first().is_some_and(|w| w == "B001")).unwrap_or_else(|| panic!("join/{id}: no B001"));
    lines.into_iter().skip(b001 + 1).take_while(|l| !l.words.first().is_some_and(|w| w == "AFTER")).collect()
}

/// x of a product position against Word's, both from B001 (`WORD_B001_X` for Word): within `TOL_LIST`.
fn check_join_x(what: &str, product: f64, b001: f64, word: f64) {
    let (product, measured) = (product - b001, word - WORD_B001_X);
    assert!((product - measured).abs() <= TOL_LIST, "{what} − B001: product x {product:.2} pt, Word {measured:.2} pt");
}

/// JOIN in the body: AFTER − B001 (`TOL_TABLE`) and the baseline of the first test line (absolute, `TOL_TABLE`) of each case, Word's
/// values. The joined paragraph takes P1's space before (`before/p1` 108.98, P2's ignored) and the last paragraph's space after
/// (`after/p1` 35.66 as `base`, `after/p2` 47.66, `chain3/space` 53.66 with P3's 18 pt); its lines are as many as the joined text
/// needs; an empty next paragraph adds nothing (`empty_next`); 24 pt text makes the joined line 27.60 tall (`size/*_24`) and a 24 pt
/// mark does not (`size/*mark24`). The `ref*` cases (no hidden mark) are the two paragraphs apart. Before a table nothing is joined and
/// P1's 12 pt after is dropped (`cell/before_table` as `table_next`).
#[test]
fn word_16_paragraphs_joined_through_a_hidden_mark_are_one_paragraph() {
    let cases: &[(&str, f64, f64)] = &[
        ("ref", 49.46, 105.02),
        ("base", 35.66, 105.02),
        ("base_trailing_space", 35.66, 105.02),
        ("before/p1", 39.62, 108.98),
        ("before/p2", 35.66, 105.02),
        ("before/both", 35.66, 105.02),
        ("after/p1", 35.66, 105.02),
        ("after/p2", 47.66, 105.02),
        ("after/ref_p2", 61.46, 105.02),
        ("before/ref_p1", 53.42, 108.98),
        ("before/ref_p2", 61.46, 105.02),
        ("ind/p1/L720", 90.86, 105.02),
        ("ind/p1/F720", 90.86, 105.02),
        ("ind/p1/L1440H720", 90.86, 105.02),
        ("ind/p1/R1440", 90.86, 105.02),
        ("ind/p2/L720", 77.06, 105.02),
        ("ind/p2/F720", 77.06, 105.02),
        ("ind/p2/L1440H720", 77.06, 105.02),
        ("ind/p2/R1440", 77.06, 105.02),
        ("jc/p1center", 77.06, 105.02),
        ("jc/p2center", 77.06, 105.02),
        ("jc/p1right_p2left", 77.06, 105.02),
        ("jc/p1both_p2right", 77.06, 105.02),
        ("line/p1exact24", 87.26, 113.06),
        ("line/p2exact24", 107.66, 105.02),
        ("line/p1double", 90.86, 105.02),
        ("tab/p1stop", 35.66, 105.02),
        ("tab/p2stop", 35.66, 105.02),
        ("tab/both", 35.66, 105.02),
        ("chain3/ind", 132.26, 105.02),
        ("chain3/space", 53.66, 105.02),
        ("chain3/jc", 35.66, 105.02),
        ("size/p1_24", 49.46, 116.30),
        ("size/p2_24", 49.46, 116.30),
        ("size/p1mark24", 35.66, 105.02),
        ("size/p2mark24", 35.66, 105.02),
        ("empty_next", 35.66, 105.02),
        ("table_next", 49.46, 105.02),
        ("cell/join", 49.46, 105.02),
        ("cell/end", 49.46, 105.02),
        ("cell/before_table", 49.46, 105.02),
        ("num/both", 35.66, 105.02),
        ("num/p2", 35.66, 105.02),
        ("num/p1", 35.66, 105.02),
        ("num/both_long", 90.86, 105.02),
    ];
    let mut failures = Vec::new();
    for &(id, after, first) in cases {
        let Some(words) = join_words(&join_case(id)) else { return };
        let b001 = join_word(id, &words, "B001").y;
        let product = join_word(id, &words, "AFTER").y - b001;
        if (product - after).abs() > TOL_TABLE {
            failures.push(format!("join/{id}: AFTER − B001 product {product:.2} pt, Word {after:.2} pt"));
        }
        let line = join_lines(&words).into_iter().find(|l| l.words.iter().any(|w| w == "T001")).unwrap_or_else(|| panic!("join/{id}: no T001 line"));
        if (line.y - first).abs() > TOL_TABLE {
            failures.push(format!("join/{id}: first test line product {:.2} pt, Word {first:.2} pt", line.y));
        }
    }
    assert!(failures.is_empty(), "{} of {} cases differ:\n{}", failures.len(), cases.len(), failures.join("\n"));
}

/// `join/base`: Word puts nothing between the paragraphs (`T003U001` is one word, `U003` ends at 240.03); P1's trailing space stays one
/// space (`base_trailing_space`: `U003` ends at 243.01, 2.98 pt further). All lie on one line. The product's TNR advances differ from
/// Word's (T003 at 128.25 against 128.69 here), so the ends are checked against each other, not against Word's x.
#[test]
fn word_16_joined_paragraphs_run_on_with_nothing_between() {
    let mut ends = Vec::new();
    for id in ["base", "base_trailing_space"] {
        let Some(words) = join_words(&join_case(id)) else { return };
        let (t003, u001, u003) = (join_word(id, &words, "T003"), join_word(id, &words, "U001"), join_word(id, &words, "U003"));
        assert!((u001.y - t003.y).abs() < 0.01 && (u003.y - t003.y).abs() < 0.01, "join/{id}: T003, U001 and U003 on one line: {words:?}");
        if id == "base" {
            assert!((u001.x0 - t003.x1).abs() < 0.01, "join/{id}: U001 starts at {:.2} pt, T003 ends at {:.2} pt (one word T003U001)", u001.x0, t003.x1);
        }
        ends.push(u003.x1);
    }
    let space = ends[1] - ends[0];
    assert!((space - (243.01 - 240.03)).abs() <= TOL_LIST, "join/base_trailing_space: U003 ends {space:.2} pt after base's, Word 2.98 pt");
}

/// The starts (x, pt) of the lines of case `id`'s joined paragraph: `first` for the first line and `rest` for the others (Word, §4.12).
fn check_join_starts(id: &str, first: f64, rest: f64) {
    let Some(words) = join_words(&join_case(id)) else { return };
    let b001 = join_word(id, &words, "B001").x0;
    let lines = join_test_lines(id, &words);
    assert!(lines.len() > 1, "join/{id}: the joined paragraph has {} lines", lines.len());
    for (k, line) in lines.iter().enumerate() {
        check_join_x(&format!("join/{id} line {} ({})", k + 1, line.words[0]), line.x0, b001, if k == 0 { first } else { rest });
    }
}

/// JOIN indents: P1's indents hold for every line of the joined paragraph, the lines of P2's text too, and P2's are not used
/// (`ind/p1/L720` 108.02 on all five lines, `F720` 108.02 then 72.02, `L1440H720` 108.02 then 144.02, `ind/p2/*` 72.02, `chain3/ind`
/// 108.02 on all eight lines). `ind/p1/R1440` breaks every line before 451.27 (Word's lines end at `T013`, `U006`, `U018`, `U030`,
/// `U040`), `ind/p2/R1440` at the margin (`T016`, `U011`, `U026`, `U040`).
#[test]
fn word_16_joined_paragraph_takes_the_first_paragraphs_indents() {
    check_join_starts("ind/p1/L720", 108.02, 108.02);
    check_join_starts("ind/p1/F720", 108.02, 72.02);
    check_join_starts("ind/p1/L1440H720", 108.02, 144.02);
    for name in ["L720", "F720", "L1440H720", "R1440"] {
        check_join_starts(&format!("ind/p2/{name}"), 72.02, 72.02);
    }
    check_join_starts("chain3/ind", 108.02, 108.02);
    for (id, ends) in [("ind/p1/R1440", &["T013", "U006", "U018", "U030", "U040"][..]), ("ind/p2/R1440", &["T016", "U011", "U026", "U040"][..])] {
        let Some(words) = join_words(&join_case(id)) else { return };
        let got: Vec<String> = join_test_lines(id, &words).iter().map(|l| l.words.last().cloned().unwrap_or_default()).collect();
        assert_eq!(got, ends, "join/{id}: the last words of the lines");
    }
}

/// JOIN alignment: P1's (`jc/p1center` every line centred on the text area, 297.65; `jc/p1right_p2left` every line ends at 523.3;
/// `jc/p2center` every line starts at 72.02; `jc/p1both_p2right` justified, the full lines ending at 523.12 to 523.28, but the last
/// line, which starts at 72.02 and ends at 484.31; `chain3/jc` right-aligned, ending at 523.30).
#[test]
fn word_16_joined_paragraph_takes_the_first_paragraphs_alignment() {
    let lines_of = |id: &str| -> Option<(f64, Vec<JoinLine>)> {
        let words = join_words(&join_case(id))?;
        Some((join_word(id, &words, "B001").x0, join_test_lines(id, &words)))
    };
    let Some((b001, lines)) = lines_of("jc/p1center") else { return };
    for line in &lines {
        check_join_x(&format!("join/jc/p1center centre of {}", line.words[0]), (line.x0 + line.x1) / 2.0, b001, (WORD_B001_X + 523.28) / 2.0);
    }
    for id in ["jc/p1right_p2left", "chain3/jc"] {
        let (b001, lines) = lines_of(id).expect("the fonts were checked");
        for line in &lines {
            check_join_x(&format!("join/{id} end of {}", line.words[0]), line.x1, b001, 523.30);
        }
    }
    let (b001, lines) = lines_of("jc/p2center").expect("the fonts were checked");
    for line in &lines {
        check_join_x(&format!("join/jc/p2center start of {}", line.words[0]), line.x0, b001, 72.02);
    }
    let (b001, lines) = lines_of("jc/p1both_p2right").expect("the fonts were checked");
    let (last, full) = lines.split_last().expect("lines");
    for line in full {
        let end = line.x1 - b001;
        assert!(end >= 523.12 - WORD_B001_X - TOL_LIST, "join/jc/p1both_p2right: the line of {} is justified: its end − B001 {end:.2} pt, Word 451.10 to 451.26 pt", line.words[0]);
    }
    check_join_x("join/jc/p1both_p2right start of the last line", last.x0, b001, 72.02);
    assert!(last.x1 < 500.0, "join/jc/p1both_p2right: the last line is neither justified nor right-aligned: {last:?}");
}

/// JOIN line spacing: each line takes the line spacing of the paragraph of its last character (`line/p1exact24`: the T-only first line
/// exactly 24 pt, 113.06, then single lines 129.02, 142.82, 156.62; `line/p2exact24`: 105.02, then exact 24 pt 126.86, 150.86, 174.86;
/// `line/p1double`: 105.02, then single lines 132.62, 146.42, 160.22).
#[test]
fn word_16_joined_lines_take_the_spacing_of_their_last_character() {
    for (id, ys) in [
        ("line/p1exact24", [113.06, 129.02, 142.82, 156.62]),
        ("line/p2exact24", [105.02, 126.86, 150.86, 174.86]),
        ("line/p1double", [105.02, 132.62, 146.42, 160.22]),
    ] {
        let Some(words) = join_words(&join_case(id)) else { return };
        let lines = join_test_lines(id, &words);
        let got: Vec<f64> = lines.iter().map(|l| l.y).collect();
        assert_eq!(got.len(), ys.len(), "join/{id}: lines {got:?}, Word {ys:?}");
        for (k, (product, word)) in got.iter().zip(ys).enumerate() {
            assert!((product - word).abs() <= TOL_TABLE, "join/{id} line {}: product {product:.2} pt, Word {word:.2} pt", k + 1);
        }
        assert!(lines[0].words.iter().all(|w| w.starts_with('T')) && lines[1].words.last().is_some_and(|w| w.starts_with('U')), "join/{id}: the first line holds T words only and the second ends with a U word: {lines:?}");
    }
}

// ---------------------------------------------------------------- custom tab stops (docs/office/word-tab-model.md, round 11)

/// The script's `TAB8`: a TNR 12 pt tab run.
const TAB11: &str = r#"<w:r><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr><w:tab/></w:r>"#;

/// A tab run in `font` at `size` pt (tab_cases.py `tab_run`).
fn tab_run11(font: &str, size: u32) -> String {
    let sz = half(size);
    format!(r#"<w:r><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:eastAsia="{font}" w:cs="{font}"/><w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/></w:rPr><w:tab/></w:r>"#)
}

/// The runs of `parts` (tab_cases.py `runs`): `"\t"` a TNR 12 tab run, other text a run in `font` at `size`.
fn runs11(parts: &[&str], font: &str, size: u32) -> String {
    parts.iter().map(|part| if *part == "\t" { TAB11.to_owned() } else { run(font, size, part, None) }).collect()
}

/// `w:tabs` of `(val, pos)` (tab_cases.py `tabs_xml`).
fn tabs11(tabs: &[(&str, i32)]) -> String {
    if tabs.is_empty() {
        return String::new();
    }
    let items: String = tabs.iter().map(|(val, pos)| format!(r#"<w:tab w:val="{val}" w:pos="{pos}"/>"#)).collect();
    format!("<w:tabs>{items}</w:tabs>")
}

/// A test paragraph (tab_cases.py `p`): `w:pStyle`, `w:tabs`, single spacing, `w:ind`, `w:jc`.
fn p11(body: &str, tabs: &[(&str, i32)], ind: &[(&str, i32)], jc: Option<&str>, style: Option<&str>) -> String {
    let style = style.map(|s| format!(r#"<w:pStyle w:val="{s}"/>"#)).unwrap_or_default();
    let ind = if ind.is_empty() { String::new() } else { format!("<w:ind{}/>", ind.iter().map(|(k, v)| format!(r#" w:{k}="{v}""#)).collect::<String>()) };
    let jc = jc.map(|j| format!(r#"<w:jc w:val="{j}"/>"#)).unwrap_or_default();
    format!(r#"<w:p><w:pPr>{style}{}<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>{ind}{jc}</w:pPr>{body}</w:p>"#, tabs11(tabs))
}

/// A paragraph style `sid` based on `based` with `tabs` (tab_cases.py `pstyle`).
fn pstyle11(sid: &str, tabs: &[(&str, i32)], based: &str) -> String {
    format!(r#"<w:style w:type="paragraph" w:customStyle="1" w:styleId="{sid}"><w:name w:val="{sid}"/><w:basedOn w:val="{based}"/><w:pPr>{}</w:pPr></w:style>"#, tabs11(tabs))
}

/// The package of a tab case: `B001 before` (8 pt after), `test`, `AFTER line`; the styles `styles` added, `default_tabs` in the
/// document defaults' `w:pPr`, and a default header `header`.
fn tab_doc11(test: &str, styles: &str, default_tabs: &str, header: Option<&str>) -> Vec<u8> {
    use crate::composer_clip_tests::{package_with_parts, word_content_type, Part};
    let mut base = Package::open(&package_styled("", TNR, 12, styles)).unwrap();
    let style_xml = String::from_utf8(base.part("word/styles.xml").unwrap().to_vec()).unwrap().replacen("<w:pPrDefault><w:pPr>", &format!("<w:pPrDefault><w:pPr>{default_tabs}"), 1);
    base.set_part("word/styles.xml", style_xml.into_bytes()).unwrap();
    let base = base.encode().unwrap();
    let mut parts = Vec::new();
    let mut refs = String::new();
    if let Some(header) = header {
        parts.push(Part { name: "word/header1.xml", content_type: word_content_type("header"), rel_type: "header", rel_id: "rIdH", xml: format!("{XML_HEAD}<w:hdr {NS5}>{header}</w:hdr>") });
        refs.push_str(r#"<w:headerReference w:type="default" r:id="rIdH"/>"#);
    }
    let sect = format!(r#"<w:sectPr>{refs}<w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>"#);
    let body = format!("{}{test}{}{sect}", join_b001(), line_para("AFTER line"));
    let document = format!("{XML_HEAD}<w:document {NS5}><w:body>{body}</w:body></w:document>");
    let settings = format!(r#"{XML_HEAD}<w:settings {W}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#);
    package_with_parts(&base, &document, &parts, Some(&settings))
}

/// The document of `tab/<id>` of tab_cases.py (the families `align`, `decimal`, `default`, `hang`, `margin`, `style`, `cell`, `font` and
/// `header`).
fn tab_case11(id: &str) -> Vec<u8> {
    let tnr = |parts: &[&str]| runs11(parts, TNR, 12);
    let plain = |test: String| tab_doc11(&test, "", "", None);
    let (family, name) = id.split_once('/').unwrap();
    let a30 = "A".repeat(30);
    let a22 = "A".repeat(22);
    match family {
        "align" | "decimal" => {
            let one = |val: &str, first: &str, text: &str| plain(p11(&tnr(&[first, "\t", text]), &[(val, 4320)], &[], None, None));
            match name {
                "right_then_left" => plain(p11(&tnr(&["A001", "\t", "X001", "\t", "Y001"]), &[("right", 4320), ("left", 6480)], &[], None, None)),
                "center_then_right" => plain(p11(&tnr(&["A001", "\t", "X001 middle", "\t", "Y001"]), &[("center", 4320), ("right", 8640)], &[], None, None)),
                "header" => plain(p11(&tnr(&["L001", "\t", "C001", "\t", "R001"]), &[("center", 4513), ("right", 9026)], &[], None, None)),
                "right_trail" | "center_trail" => one(name.trim_end_matches("_trail"), "A001", "X001   "),
                _ if family == "decimal" => {
                    let text = match name { "nodot" => "12345", "two" => "1.2.3", "word" => "abc def", "comma" => "1,234.5", "lead" => "X.5 rest", "long" => "123456789.25", _ => panic!("{id}") };
                    one("decimal", "A001", text)
                }
                _ => {
                    let (val, first) = match name.split_once('_') { Some((val, "over")) => (val, a30.as_str()), Some((val, "near")) => (val, a22.as_str()), _ => (name, "A001") };
                    one(val, first, "X001 word")
                }
            }
        }
        "default" => {
            let (tabs, parts): (&[(&str, i32)], &[&str]) = match name {
                "none" => (&[], &["A", "\t", "B001", "\t", "C001"]),
                "after1000" => (&[("left", 1000)], &["A", "\t", "B001", "\t", "C001", "\t", "D001"]),
                "before3000" => (&[("left", 3000)], &["A", "\t", "B001", "\t", "C001"]),
                "center3000" => (&[("center", 3000)], &["A", "\t", "B001", "\t", "C001"]),
                "two" => (&[("left", 2000), ("left", 5000)], &["A", "\t", "B001", "\t", "C001", "\t", "D001", "\t", "E001"]),
                "past" => (&[("left", 1000)], &["AAAAAAAAAA", "\t", "B001", "\t", "C001"]),
                "clear720" => (&[("clear", 720)], &["A", "\t", "B001", "\t", "C001"]),
                "consec" => (&[("left", 2000), ("left", 4000)], &["A", "\t", "\t", "B001"]),
                "right_next" => (&[("right", 4000)], &["A", "\t", "B001", "\t", "C001"]),
                _ => panic!("{id}"),
            };
            plain(p11(&tnr(parts), tabs, &[], None, None))
        }
        "hang" => {
            let (ind, tabs): (&[(&str, i32)], &[(&str, i32)]) = match name {
                "plain" | "hang_past" => (&[("left", 1440), ("hanging", 720)], &[]),
                "custom_before" => (&[("left", 1440), ("hanging", 720)], &[("left", 1000)]),
                "custom_after" => (&[("left", 1440), ("hanging", 720)], &[("left", 2500)]),
                "firstline" => (&[("left", 720), ("firstLine", 720)], &[]),
                "left_only" => (&[("left", 1440)], &[]),
                _ => panic!("{id}"),
            };
            let first = if name == "hang_past" { "AAAAAAAAAA" } else { "A" };
            plain(p11(&tnr(&[first, "\t", "B001", "\t", "C001"]), tabs, ind, None, None))
        }
        "margin" => {
            let right: &[(&str, i32)] = &[("right", 1440)];
            let (tabs, ind, first): (&[(&str, i32)], &[(&str, i32)], String) = match name {
                "left_beyond" => (&[("left", 10000)], &[], "A001".into()),
                "right_beyond" => (&[("right", 10000)], &[], "A001".into()),
                "center_beyond" => (&[("center", 10000)], &[], "A001".into()),
                "right_at" => (&[("right", 9026)], &[], "A001".into()),
                "right_ind" => (&[("right", 9026)], right, "A001".into()),
                "right_ind_inside" => (&[("right", 7586)], right, "A001".into()),
                "left_ind_beyond" => (&[("left", 8000)], right, "A001".into()),
                "no_stop" => (&[], &[], "A".repeat(50)),
                "no_stop_wrap" => (&[], &[], "A".repeat(52)),
                "no_stop_ind" => (&[], right, "A".repeat(40)),
                _ => panic!("{id}"),
            };
            plain(p11(&tnr(&[&first, "\t", "B001"]), tabs, ind, None, None))
        }
        "style" => {
            let styles = format!("{}{}", pstyle11("TabA", &[("center", 4513), ("right", 9026)], "Normal"), pstyle11("TabB", &[("clear", 9026), ("left", 6000)], "TabA"));
            let lcr = tnr(&["L001", "\t", "C001", "\t", "R001"]);
            let (tabs, sid): (&[(&str, i32)], &str) = match name {
                "basic" => (&[], "TabA"),
                "clear" => (&[("clear", 4513)], "TabA"),
                "add" => (&[("left", 2000)], "TabA"),
                "based" => (&[], "TabB"),
                "move" => (&[("clear", 9026), ("right", 8000)], "TabA"),
                "docdefault" => return tab_doc11(&p11(&tnr(&["A", "\t", "B001", "\t", "C001"]), &[], &[], None, None), "", &tabs11(&[("left", 3000)]), None),
                _ => panic!("{id}"),
            };
            tab_doc11(&p11(&lcr, tabs, &[], None, Some(sid)), &styles, "", None)
        }
        "cell" => {
            let shaded = |para: String| Cell3 { pr: SHD_E0.to_owned(), ..Cell3::new(para) };
            let other = |para: String| Cell3::new(para);
            let cells = match name {
                "stops" => vec![shaded(p11(&tnr(&["A", "\t", "B001"]), &[("left", 1000)], &[], None, None)), other(p11(&tnr(&["A001", "\t", "C001"]), &[("right", 5000)], &[], None, None))],
                "beyond" => vec![shaded(p11(&tnr(&["A", "\t", "B001"]), &[("right", 4000)], &[], None, None)), other(p11(&tnr(&["R01C2 cell"]), &[], &[], None, None))],
                "default" => vec![shaded(p11(&tnr(&["A", "\t", "B001"]), &[], &[], None, None)), other(p11(&tnr(&["R01C2 cell"]), &[], &[], None, None))],
                _ => panic!("{id}"),
            };
            plain(table3(&[Row3 { trpr: String::new(), prex: Vec::new(), cells }], &[3000, 6000], &hedges(None, None, None), None, ""))
        }
        "font" => match name {
            "mal" => plain(p11(&format!("{}{TAB11}{}", runs11(&["가나"], "Malgun Gothic", 12), runs11(&["다라"], "Malgun Gothic", 12)), &[("right", 4320)], &[], None, None)),
            "tnr20_tab" => plain(p11(&format!("{}{}{}", tnr(&["A"]), tab_run11(TNR, 20), tnr(&["B001"])), &[], &[], None, None)),
            "cal" => plain(p11(&format!("{}{}{}", runs11(&["A001"], CALIBRI, 11), tab_run11(CALIBRI, 11), runs11(&["X001 word"], CALIBRI, 11)), &[("center", 4320)], &[], None, None)),
            _ => panic!("{id}"),
        },
        "justify" => {
            let words: Vec<String> = (1..=30).map(|k| format!("W{k:03}")).collect();
            let words = words.join(" ");
            match name {
                "tab_first" => plain(p11(&tnr(&["A001", "\t", &words]), &[("left", 2880)], &[], Some("both"), None)),
                "tab_mid" => plain(p11(&tnr(&["V001 V002 V003", "\t", &words]), &[("left", 4320)], &[], Some("both"), None)),
                "center_jc" => plain(p11(&tnr(&["A001", "\t", "B001"]), &[("left", 2880)], &[], Some("center"), None)),
                "right_jc" => plain(p11(&tnr(&["A001", "\t", "B001"]), &[("left", 2880)], &[], Some("right"), None)),
                "wrap_after_tab" => plain(p11(&tnr(&["A001", "\t", &words]), &[("left", 4320)], &[], None, None)),
                _ => panic!("{id}"),
            }
        }
        "leader" => {
            let leader = |val: &str, pos: i32, leader: &str, body: String| plain(p11(&body, &[], &[], None, None).replacen("<w:spacing", &format!(r#"<w:tabs><w:tab w:val="{val}" w:leader="{leader}" w:pos="{pos}"/></w:tabs><w:spacing"#), 1));
            match name {
                "left" | "center" => leader(name, 6000, "dot", tnr(&["A001", "\t", "B001"])),
                "run_cal11" => leader("right", 8640, "dot", format!("{}{}{}", tnr(&["Chapter"]), tab_run11(CALIBRI, 11), tnr(&["12"]))),
                "run_tnr20" => leader("right", 8640, "dot", format!("{}{}{}", tnr(&["Chapter"]), tab_run11(TNR, 20), tnr(&["12"]))),
                _ => leader("right", 8640, name, tnr(&["Chapter", "\t", "12"])),
            }
        }
        "bar" => match name {
            "with_left" => plain(p11(&tnr(&["A001", "\t", "B001"]), &[("bar", 2880), ("left", 4320)], &[], None, None)),
            "only" => plain(p11(&tnr(&["A001", "\t", "B001", "\t", "C001"]), &[("bar", 2880)], &[], None, None)),
            "two_lines" => plain(p11(&format!("{}{LINE_BREAK}{}", tnr(&["A001"]), tnr(&["B001"])), &[("bar", 2880)], &[], None, None)),
            "no_tab" => plain(p11(&tnr(&["A001 B001"]), &[("bar", 2880)], &[], None, None)),
            _ => panic!("{id}"),
        },
        "header" => {
            let head = p11(&tnr(&["L001", "\t", "C001", "\t", "R001"]), &[("center", 4513), ("right", 9026)], &[], None, None);
            tab_doc11("", "", "", Some(&head))
        }
        _ => panic!("{id}"),
    }
}

/// Tolerance of a tab position (pt): Word's text lies 0.03 to 0.1 pt right of a stop (word-tab-model.md §4).
const TOL_TAB: f64 = 0.15;

/// Checks the words `expected` (`(word, x, baseline)` pt, Word's values) of `tab/<id>` against the product's: in order, each the next
/// product word with that text after `B001 before` (a header's before it), its start and baseline within [`TOL_TAB`].
fn check_tab_case(id: &str, expected: &[(&str, f64, f64)]) {
    let Some(words) = join_words(&tab_case11(id)) else { return };
    let mut sorted = words.clone();
    sorted.sort_by(|a, b| (a.page, a.y, a.x0).partial_cmp(&(b.page, b.y, b.x0)).unwrap());
    let before = sorted.iter().position(|w| w.word == "before").unwrap_or_else(|| panic!("tab/{id}: no B001 before"));
    let header = id.starts_with("header/");
    let mut from = if header { 0 } else { before + 1 };
    for &(word, x, y) in expected {
        let k = sorted[from..].iter().position(|w| w.word == word).map(|k| from + k).unwrap_or_else(|| panic!("tab/{id}: the product draws no {word} after the words {:?}", &sorted[from..].iter().map(|w| &w.word).collect::<Vec<_>>()));
        let got = &sorted[k];
        assert!((got.x0 - x).abs() <= TOL_TAB && (got.y - y).abs() <= TOL_TAB, "tab/{id} {word}: product ({:.2}, {:.2}) pt, Word ({x:.2}, {y:.2}) pt", got.x0, got.y);
        from = k + 1;
    }
}

/// Word 16's tab positions (word-tab-model.md §4.1-§4.3, §4.6, §4.8; word-tab-model.jsonl, the x of each word's first character and
/// its baseline): the nearest of the custom stops, the hanging indent and the default stops past the last custom stop; left, centre,
/// right and decimal stops; a tab that would start its text left of the pen takes no room (`*_near`); centre and right stops past the
/// text area at its right edge; a line breaks before a tab with no stop left and not after it (`margin/no_stop*`, `left_beyond`);
/// stops past the right indent are kept (`right_ind`, `left_ind_beyond`); styles, `clear` and the document defaults; cells, fonts and
/// a header.
#[test]
fn word_16_tab_stops_place_the_text_after_a_tab() {
    let cases: &[(&str, &[(&str, f64, f64)])] = &[
        ("align/left", &[("A001", 72.02, 105.02), ("X001", 288.07, 105.02), ("word", 317.73, 105.02)]),
        ("align/left_over", &[("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", 72.02, 105.02), ("X001", 360.07, 105.02), ("word", 389.73, 105.02)]),
        ("align/left_near", &[("AAAAAAAAAAAAAAAAAAAAAA", 72.02, 105.02), ("X001", 288.07, 105.02), ("word", 317.73, 105.02)]),
        ("align/center", &[("A001", 72.02, 105.02), ("X001", 260.93, 105.02), ("word", 290.59, 105.02)]),
        ("align/center_over", &[("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", 72.02, 105.02), ("X001", 360.07, 105.02), ("word", 389.73, 105.02)]),
        ("align/center_near", &[("AAAAAAAAAAAAAAAAAAAAAA", 72.02, 105.02), ("X001", 262.73, 105.02), ("word", 292.39, 105.02)]),
        ("align/right", &[("A001", 72.02, 105.02), ("X001", 233.69, 105.02), ("word", 263.35, 105.02)]),
        ("align/right_over", &[("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", 72.02, 105.02), ("X001", 360.07, 105.02), ("word", 389.73, 105.02)]),
        ("align/right_near", &[("AAAAAAAAAAAAAAAAAAAAAA", 72.02, 105.02), ("X001", 262.73, 105.02), ("word", 292.39, 105.02)]),
        ("align/decimal", &[("A001", 72.02, 105.02), ("X001", 261.41, 105.02), ("word", 291.07, 105.02)]),
        ("align/decimal_over", &[("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", 72.02, 105.02), ("X001", 360.07, 105.02), ("word", 389.73, 105.02)]),
        ("align/decimal_near", &[("AAAAAAAAAAAAAAAAAAAAAA", 72.02, 105.02), ("X001", 262.73, 105.02), ("word", 292.39, 105.02)]),
        ("decimal/nodot", &[("A001", 72.02, 105.02), ("12345", 258.05, 105.02)]),
        ("decimal/two", &[("A001", 72.02, 105.02), ("1.2.3", 282.07, 105.02)]),
        ("decimal/word", &[("A001", 72.02, 105.02), ("abc", 253.13, 105.02), ("def", 272.69, 105.02)]),
        ("decimal/comma", &[("A001", 72.02, 105.02), ("1,234.5", 261.05, 105.02)]),
        ("decimal/lead", &[("A001", 72.02, 105.02), ("X.5", 279.43, 105.02), ("rest", 300.09, 105.02)]),
        ("decimal/long", &[("A001", 72.02, 105.02), ("123456789.25", 234.05, 105.02)]),
        ("align/right_trail", &[("A001", 72.02, 105.02), ("X001", 261.41, 105.02)]),
        ("align/center_trail", &[("A001", 72.02, 105.02), ("X001", 274.75, 105.02)]),
        ("align/right_then_left", &[("A001", 72.02, 105.02), ("X001", 261.41, 105.02), ("Y001", 396.10, 105.02)]),
        ("align/center_then_right", &[("A001", 72.02, 105.02), ("X001", 256.61, 105.02), ("middle", 286.27, 105.02), ("Y001", 477.46, 105.02)]),
        ("align/header", &[("L001", 72.02, 105.02), ("C001", 284.71, 105.02), ("R001", 497.40, 105.02)]),
        ("default/none", &[("A", 72.02, 105.02), ("B001", 108.02, 105.02), ("C001", 144.02, 105.02)]),
        ("default/after1000", &[("A", 72.02, 105.02), ("B001", 122.06, 105.02), ("C001", 180.05, 105.02), ("D001", 216.05, 105.02)]),
        ("default/before3000", &[("A", 72.02, 105.02), ("B001", 222.05, 105.02), ("C001", 252.05, 105.02)]),
        ("default/center3000", &[("A", 72.02, 105.02), ("B001", 209.09, 105.02), ("C001", 252.05, 105.02)]),
        ("default/two", &[("A", 72.02, 105.02), ("B001", 172.01, 105.02), ("C001", 322.03, 105.02), ("D001", 360.07, 105.02), ("E001", 396.10, 105.02)]),
        ("default/past", &[("AAAAAAAAAA", 72.02, 105.02), ("B001", 180.05, 105.02), ("C001", 216.05, 105.02)]),
        ("default/clear720", &[("A", 72.02, 105.02), ("B001", 108.02, 105.02), ("C001", 144.02, 105.02)]),
        ("default/consec", &[("A", 72.02, 105.02), ("B001", 272.11, 105.02)]),
        ("default/right_next", &[("A", 72.02, 105.02), ("B001", 246.05, 105.02), ("C001", 288.07, 105.02)]),
        ("hang/plain", &[("A", 108.02, 105.02), ("B001", 144.02, 105.02), ("C001", 180.05, 105.02)]),
        ("hang/custom_before", &[("A", 108.02, 105.02), ("B001", 122.06, 105.02), ("C001", 180.05, 105.02)]),
        ("hang/custom_after", &[("A", 108.02, 105.02), ("B001", 144.02, 105.02), ("C001", 197.09, 105.02)]),
        ("hang/firstline", &[("A", 144.02, 105.02), ("B001", 180.05, 105.02), ("C001", 216.05, 105.02)]),
        ("hang/left_only", &[("A", 144.02, 105.02), ("B001", 180.05, 105.02), ("C001", 216.05, 105.02)]),
        ("hang/hang_past", &[("AAAAAAAAAA", 108.02, 105.02), ("B001", 216.05, 105.02), ("C001", 252.05, 105.02)]),
        ("margin/left_beyond", &[("A001", 72.02, 105.02), ("B001", 72.02, 132.62)]),
        ("margin/right_beyond", &[("A001", 72.02, 105.02), ("B001", 497.40, 105.02)]),
        ("margin/center_beyond", &[("A001", 72.02, 105.02), ("B001", 497.40, 105.02)]),
        ("margin/right_at", &[("A001", 72.02, 105.02), ("B001", 497.40, 105.02)]),
        ("margin/right_ind", &[("A001", 72.02, 105.02), ("B001", 497.40, 105.02)]),
        ("margin/right_ind_inside", &[("A001", 72.02, 105.02), ("B001", 425.38, 105.02)]),
        ("margin/left_ind_beyond", &[("A001", 72.02, 105.02), ("B001", 472.06, 105.02)]),
        ("margin/no_stop", &[("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", 72.02, 105.02), ("B001", 108.02, 118.82)]),
        ("margin/no_stop_wrap", &[("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", 72.02, 105.02), ("B001", 108.02, 118.82)]),
        ("margin/no_stop_ind", &[("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", 72.02, 105.02), ("B001", 108.02, 118.82)]),
        ("style/basic", &[("L001", 72.02, 105.02), ("C001", 284.71, 105.02), ("R001", 497.40, 105.02)]),
        ("style/clear", &[("L001", 72.02, 105.02), ("C001", 497.40, 105.02), ("R001", 497.40, 118.82)]),
        ("style/add", &[("L001", 72.02, 105.02), ("C001", 172.01, 105.02), ("R001", 284.71, 105.02)]),
        ("style/based", &[("L001", 72.02, 105.02), ("C001", 284.71, 105.02), ("R001", 372.07, 105.02)]),
        ("style/move", &[("L001", 72.02, 105.02), ("C001", 284.71, 105.02), ("R001", 446.02, 105.02)]),
        ("style/docdefault", &[("A", 72.02, 105.02), ("B001", 222.05, 105.02), ("C001", 252.05, 105.02)]),
        ("cell/stops", &[("A", 77.42, 105.02), ("B001", 127.46, 105.02), ("A001", 227.45, 105.02), ("C001", 451.42, 105.02)]),
        ("cell/beyond", &[("A", 77.42, 105.02), ("B001", 190.61, 105.02)]),
        ("cell/default", &[("A", 77.42, 105.02), ("B001", 113.42, 105.02)]),
        ("font/mal", &[("가나", 72.02, 109.34), ("다라", 264.05, 109.34)]),
        ("font/cal", &[("A001", 72.02, 104.30), ("X001", 263.93, 104.30), ("word", 288.87, 104.30)]),
        ("header/lcr", &[("L001", 72.02, 46.56), ("C001", 284.71, 46.56), ("R001", 497.40, 46.56)]),
    ];
    for (id, expected) in cases {
        check_tab_case(id, expected);
    }
}

/// Word 16's paragraph alignment with tabs (word-tab-model.md §4.7): a justified line keeps the natural spaces before its last tab and
/// stretches the spaces after it (`tab_mid`: `V001 V002 V003` 3.00 pt apart); a centred or right-aligned line places its tabs as a
/// left-aligned line and moves the whole line. The words of the tab lines, every word of `wrap_after_tab` (not justified) and the
/// first word of every other line are compared: the inside of a justified line without tabs is not this study's. (Before Word's
/// kerning, round 12, the product kerned ` W` and so drew `V001 ` 0.24 pt narrower.)
#[test]
fn word_16_justified_line_with_tabs_stretches_after_the_last_tab() {
    let cases: &[(&str, &[(&str, f64, f64)])] = &[
        ("justify/tab_first", &[("A001", 72.02, 105.02), ("W001", 216.05, 105.02), ("W002", 250.83, 105.02), ("W003", 285.60, 105.02), ("W004", 320.26, 105.02), ("W005", 354.91, 105.02), ("W006", 389.69, 105.02), ("W007", 424.47, 105.02), ("W008", 459.12, 105.02), ("W009", 493.90, 105.02), ("W010", 72.02, 118.82), ("W024", 72.02, 132.62), ("AFTER", 72.02, 146.42)]),
        ("justify/tab_mid", &[("V001", 72.02, 105.02), ("V002", 101.69, 105.02), ("V003", 131.30, 105.02), ("W001", 288.07, 105.02), ("W002", 322.37, 105.02), ("W003", 356.78, 105.02), ("W004", 391.08, 105.02), ("W005", 425.37, 105.02), ("W006", 459.67, 105.02), ("W007", 493.97, 105.02), ("W008", 72.02, 118.82), ("W022", 72.02, 132.62), ("AFTER", 72.02, 146.42)]),
        ("justify/center_jc", &[("A001", 212.69, 105.02), ("B001", 356.71, 105.02), ("AFTER", 72.02, 118.82)]),
        ("justify/right_jc", &[("A001", 353.35, 105.02), ("B001", 497.40, 105.02), ("AFTER", 72.02, 118.82)]),
        ("justify/wrap_after_tab", &[("A001", 72.02, 105.02), ("W001", 288.07, 105.02), ("W002", 320.46, 105.02), ("W003", 352.73, 105.02), ("W004", 385.11, 105.02), ("W005", 417.38, 105.02), ("W006", 449.77, 105.02), ("W007", 482.04, 105.02), ("W008", 72.02, 118.82), ("W009", 104.41, 118.82), ("W010", 136.68, 118.82), ("W011", 169.07, 118.82), ("W012", 201.34, 118.82), ("W013", 233.72, 118.82), ("W014", 265.99, 118.82), ("W015", 298.38, 118.82), ("W016", 330.66, 118.82), ("W017", 363.05, 118.82), ("W018", 395.32, 118.82), ("W019", 427.58, 118.82), ("W020", 459.97, 118.82), ("W021", 492.24, 118.82), ("W022", 72.02, 132.62), ("W023", 104.41, 132.62), ("W024", 136.68, 132.62), ("W025", 169.07, 132.62), ("W026", 201.34, 132.62), ("W027", 233.72, 132.62), ("W028", 265.99, 132.62), ("W029", 298.38, 132.62), ("W030", 330.66, 132.62), ("AFTER", 72.02, 146.42)]),
    ];
    for (id, expected) in cases {
        check_tab_case(id, expected);
    }
}

/// Word 16's tab leaders (word-tab-model.md §4.4; the characters of word-tab-model.jsonl): `(case, count, x of the first character, step,
/// x where the text after the tab starts)` in pt. The characters stand the advance of the character rounded to 1/600 in apart (3.00 for
/// a TNR 12 pt dot, 3.96 for a hyphen, 6.00 for an underscore, 5.04 for a TNR 20 dot, 2.76 for a Calibri 11 dot), a middle dot as a
/// hyphen, in the tab run's font. Dots and underscores start on the multiples of the step from the text area's left; the first hyphen,
/// middle dot, TNR 20 and Calibri dot lie up to one step before them (unexplained). The count is checked to one, the first character to
/// one step, the step to 0.01 pt, and the last character ends where the text starts at the latest.
#[test]
fn word_16_tab_leaders_fill_the_tab_with_characters_of_the_tab_run() {
    let cases: &[(&str, usize, f64, f64, f64)] = &[
        ("leader/dot", 127, 111.02, 3.0, 492.10),
        ("leader/hyphen", 96, 110.90, 3.96, 492.10),
        ("leader/underscore", 63, 114.02, 6.0, 492.10),
        ("leader/heavy", 63, 114.02, 6.0, 492.10),
        ("leader/middleDot", 96, 110.90, 3.956, 492.10),
        ("leader/left", 91, 99.02, 3.0, 372.07),
        ("leader/center", 86, 99.02, 3.0, 359.09),
        ("leader/run_cal11", 138, 110.42, 2.76, 492.12),
        ("leader/run_tnr20", 75, 110.90, 5.04, 492.10),
    ];
    for &(id, count, first, step, text) in cases {
        let Some(scene) = product_scene(&tab_case11(id)) else { return };
        let leaders: Vec<(&str, f64, f64)> = scene.pages[0]
            .primitives
            .iter()
            .filter_map(|p| match p {
                Primitive::Text { node_id, text, origin, shaped, .. } if node_id.ends_with("#leader") => Some((text.as_str(), pt(origin.x), pt(shaped.caret_x.get(1).copied().unwrap_or(0)))),
                _ => None,
            })
            .collect();
        let [(chars, x, got_step)] = leaders.as_slice() else { panic!("tab/{id}: one leader, the product draws {leaders:?}") };
        let n = chars.chars().count();
        assert!(n.abs_diff(count) <= 1, "tab/{id}: {n} characters, Word {count}");
        assert!((x - first).abs() <= step, "tab/{id}: the first character at {x:.2} pt, Word {first:.2} pt");
        assert!((got_step - step).abs() <= 0.01, "tab/{id}: a step of {got_step:.3} pt, Word {step:.3} pt");
        assert!(x + n as f64 * got_step <= text + TOL_TAB, "tab/{id}: the leader ends at {:.2} pt, past the text at {text:.2} pt", x + n as f64 * got_step);
    }
    let Some(scene) = product_scene(&tab_case11("leader/none")) else { return };
    assert!(!scene.pages[0].primitives.iter().any(|p| matches!(p, Primitive::Text { node_id, .. } if node_id.ends_with("#leader"))), "tab/leader/none draws a leader");
}

/// Word 16's bar tabs (word-tab-model.md §4.5): a line at the bar's position over each line box of the paragraph, tabs or not
/// (Word's lines: x 216.11, from 93.92 to 107.60 pt and, on the second line, from 107.72 to 121.40 pt), and not a stop (`bar/only`:
/// `B001` and `C001` at the default stops).
#[test]
fn word_16_bar_tabs_draw_a_line_on_every_line() {
    for (id, lines) in [
        ("bar/with_left", &[(93.92, 107.60)][..]),
        ("bar/only", &[(93.92, 107.60)][..]),
        ("bar/two_lines", &[(93.92, 107.60), (107.72, 121.40)][..]),
        ("bar/no_tab", &[(93.92, 107.60)][..]),
    ] {
        let Some(scene) = product_scene(&tab_case11(id)) else { return };
        let bars: Vec<(f64, f64, f64)> = scene.pages[0]
            .primitives
            .iter()
            .filter_map(|p| match p {
                Primitive::Line { node_id, from, to, .. } if node_id.ends_with("#bar") => Some((pt(from.x), pt(from.y), pt(to.y))),
                _ => None,
            })
            .collect();
        assert_eq!(bars.len(), lines.len(), "tab/{id}: bars {bars:?}");
        for ((x, top, bottom), (word_top, word_bottom)) in bars.iter().zip(lines) {
            assert!((x - 216.11).abs() <= TOL_TAB, "tab/{id}: a bar at x {x:.2} pt, Word 216.11 pt");
            assert!((top - word_top).abs() <= TOL_TAB && (bottom - word_bottom).abs() <= TOL_TAB, "tab/{id}: a bar from {top:.2} to {bottom:.2} pt, Word {word_top:.2} to {word_bottom:.2} pt");
        }
    }
    check_tab_case("bar/with_left", &[("A001", 72.02, 105.02), ("B001", 288.07, 105.02)]);
    check_tab_case("bar/only", &[("A001", 72.02, 105.02), ("B001", 108.02, 105.02), ("C001", 144.02, 105.02)]);
}

/// Word 16: a run of a tab alone does not size its line (word-tab-model.md §4.8): a TNR 20 pt tab between TNR 12 pt text, and a
/// Calibri 11 or TNR 20 pt tab with a dot leader, leave the 12 pt line (`AFTER` 118.82 pt) while the leader is drawn in the tab's font.
#[test]
fn word_16_tab_run_does_not_size_its_line() {
    check_tab_case("font/tnr20_tab", &[("A", 72.02, 105.02), ("B001", 108.02, 105.02), ("AFTER", 72.02, 118.82)]);
    check_tab_case("leader/run_tnr20", &[("Chapter", 72.02, 105.02), ("12", 492.12, 105.02), ("AFTER", 72.02, 118.82)]);
    check_tab_case("leader/run_cal11", &[("Chapter", 72.02, 105.02), ("12", 492.12, 105.02), ("AFTER", 72.02, 118.82)]);
}

/// JOIN tabs: P2's tab stop is not used (`tab/p2stop`: `T002U001` at the default stop 108.02, `U002` at the next one 180.05).
#[test]
fn word_16_joined_paragraph_does_not_take_the_next_paragraphs_tab_stops() {
    let Some(words) = join_words(&join_case("tab/p2stop")) else { return };
    let b001 = join_word("tab/p2stop", &words, "B001").x0;
    check_join_x("join/tab/p2stop T002U001", join_word("tab/p2stop", &words, "T002").x0, b001, 108.02);
    check_join_x("join/tab/p2stop U002", join_word("tab/p2stop", &words, "U002").x0, b001, 180.05);
}

/// JOIN tabs with P1's custom tab stop (`tab/p1stop`: `T002U001` at 324.07, `U002` at 396.10; `tab/both`: 216.05, 288.07).
#[test]
fn word_16_joined_paragraph_takes_the_first_paragraphs_tab_stops() {
    for (id, t002, u002) in [("tab/p1stop", 324.07, 396.10), ("tab/both", 216.05, 288.07)] {
        let Some(words) = join_words(&join_case(id)) else { return };
        let b001 = join_word(id, &words, "B001").x0;
        check_join_x(&format!("join/{id} T002U001"), join_word(id, &words, "T002").x0, b001, t002);
        check_join_x(&format!("join/{id} U002"), join_word(id, &words, "U002").x0, b001, u002);
    }
}

/// JOIN numbering: P1's number only (`num/both`, `num/p1`: `1.` at 90.02, the text at 108.02; `num/p2`: no number, the text at 72.02;
/// `num/both_long`: one number, every line at 108.02).
#[test]
fn word_16_joined_paragraph_takes_the_first_paragraphs_number() {
    for (id, numbered) in [("num/both", true), ("num/p1", true), ("num/p2", false)] {
        let Some(words) = join_words(&join_case(id)) else { return };
        let b001 = join_word(id, &words, "B001").x0;
        let markers: Vec<&JoinWord> = words.iter().filter(|w| w.word.ends_with('.')).collect();
        if numbered {
            assert_eq!(markers.len(), 1, "join/{id}: one number: {markers:?}");
            check_join_x(&format!("join/{id} 1."), markers[0].x0, b001, 90.02);
            check_join_x(&format!("join/{id} T001"), join_word(id, &words, "T001").x0, b001, 108.02);
        } else {
            assert!(markers.is_empty(), "join/{id}: no number: {markers:?}");
            check_join_x(&format!("join/{id} T001"), join_word(id, &words, "T001").x0, b001, 72.02);
        }
        assert!((join_word(id, &words, "U001").y - join_word(id, &words, "T001").y).abs() < 0.01, "join/{id}: T001 and U001 on one line");
    }
    let Some(words) = join_words(&join_case("num/both_long")) else { return };
    assert_eq!(words.iter().filter(|w| w.word.ends_with('.')).count(), 1, "join/num/both_long: one number");
    let b001 = join_word("num/both_long", &words, "B001").x0;
    for line in join_test_lines("num/both_long", &words) {
        let start = if line.words[0].ends_with('.') { join_word("num/both_long", &words, "T001").x0 } else { line.x0 };
        check_join_x(&format!("join/num/both_long start of {}", line.words[0]), start, b001, 108.02);
    }
}

/// JOIN page breaks: P1's `keepNext` keeps the joined line with AFTER (`keep/p1`: both on page 2, 81.60 and 93.62), P2's does not
/// (`keep/p2` as `keep/none`: the joined line on page 1 at 765.70, AFTER on page 2 at 81.60); P1's `pageBreakBefore` moves the joined
/// line to page 2 (`pbb/p1`, 83.16); P2's stops the join (`pbb/p2`: T on page 1 at 105.02, U on page 2 at 83.16). On page 1 the `keep`
/// lines are checked from `F057` (Word 753.70): the product puts the exact lines of page 1 0.10 pt higher than Word with or without the
/// join (`F057` at 753.60).
#[test]
fn word_16_joined_paragraph_takes_the_first_paragraphs_page_breaks() {
    for (name, line, after) in [("none", (1, 765.70), (2, 81.60)), ("p1", (2, 81.60), (2, 93.62)), ("p2", (1, 765.70), (2, 81.60))] {
        let Some(words) = join_words(&join_keep(name)) else { return };
        let f057 = join_word(name, &words, "F057");
        assert_eq!(f057.page, 1, "join/keep/{name} F057: page");
        for (word, (page, y)) in [("T001", line), ("U001", line), ("AFTER", after)] {
            let w = join_word(name, &words, word);
            assert_eq!(w.page, page, "join/keep/{name} {word}: page");
            let (product, measured) = if page == 1 { (w.y - f057.y, y - 753.70) } else { (w.y, y) };
            assert!((product - measured).abs() <= TOL_TABLE, "join/keep/{name} {word}: product {product:.2} pt, Word {measured:.2} pt (page {page}, from F057 on page 1)");
        }
    }
    for (id, t001, u001) in [("pbb/p1", (2, 83.16), (2, 83.16)), ("pbb/p2", (1, 105.02), (2, 83.16))] {
        let Some(words) = join_words(&join_case(id)) else { return };
        for (word, (page, y)) in [("T001", t001), ("U001", u001)] {
            let w = join_word(id, &words, word);
            assert_eq!(w.page, page, "join/{id} {word}: page");
            assert!((w.y - y).abs() <= TOL_TABLE, "join/{id} {word}: product {:.2} pt, Word {y:.2} pt", w.y);
        }
    }
}

/// JOIN in and before tables and at the document's end: a table after P1 stops the join (`table_next`, `cell/before_table`: T at
/// 105.02, R01C1 at 118.82); two paragraphs of a cell are joined (`cell/join`: one line from the cell's text left 77.42, R02C1 at
/// 118.82); the last paragraph of a cell is not joined to the next cell (`cell/end`: T and R01C2 at 105.02, R02C1 at 118.82); the last
/// paragraph of the document is a line of its own (`doc_end`, 105.02).
#[test]
fn word_16_paragraphs_are_not_joined_to_a_table_or_across_a_cell() {
    let at = |id: &str, words: &[JoinWord], word: &str, y: f64| {
        let w = join_word(id, words, word);
        assert!(w.page == 1 && (w.y - y).abs() <= TOL_TABLE, "join/{id} {word}: product page {} {:.2} pt, Word 1 {y:.2} pt", w.page, w.y);
    };
    for id in ["table_next", "cell/before_table"] {
        let Some(words) = join_words(&join_case(id)) else { return };
        at(id, &words, "T001", 105.02);
        at(id, &words, "R01C1", 118.82);
    }
    let Some(words) = join_words(&join_case("cell/join")) else { return };
    at("cell/join", &words, "T001", 105.02);
    at("cell/join", &words, "U001", 105.02);
    at("cell/join", &words, "R02C1", 118.82);
    check_join_x("join/cell/join T001", join_word("cell/join", &words, "T001").x0, join_word("cell/join", &words, "B001").x0, 77.42);
    let Some(words) = join_words(&join_case("cell/end")) else { return };
    at("cell/end", &words, "T001", 105.02);
    at("cell/end", &words, "R01C2", 105.02);
    at("cell/end", &words, "R02C1", 118.82);
    let Some(words) = join_words(&join_case("doc_end")) else { return };
    at("doc_end", &words, "T001", 105.02);
}

/// JOIN in a header: `H001 T002` with a hidden mark and `H101 U002` are one line at 46.56 (`T002H101` one word); the body starts at
/// the top margin (B001 at 83.16).
#[test]
fn word_16_header_paragraphs_are_joined_too() {
    let body = format!("{}{}", p6(Some("B001 body"), &tnr_mark(12), None, None, None), p6(Some("B002 body"), &tnr_mark(12), None, None, None));
    let header = format!("{}{}", join_p1("H001 T002", JP), join_p2("H101 U002", JP));
    let Some(words) = join_words(&package5(&body, Some(&header), None, None)) else { return };
    let (h001, t002, h101) = (join_word("header", &words, "H001"), join_word("header", &words, "T002"), join_word("header", &words, "H101"));
    for w in [h001, h101] {
        assert!((w.y - 46.56).abs() <= TOL_TABLE, "join/header {}: product {:.2} pt, Word 46.56 pt", w.word, w.y);
    }
    assert!((h101.x0 - t002.x1).abs() < 0.01, "join/header: H101 starts at {:.2} pt, T002 ends at {:.2} pt (one word T002H101)", h101.x0, t002.x1);
    let b001 = join_word("header", &words, "B001");
    assert!((b001.y - 83.16).abs() <= TOL_TABLE, "join/header B001: product {:.2} pt, Word 83.16 pt", b001.y);
}

/// Product check (not a Word value): the joined layout leaves the model as it is. Each run keeps its id in the scene, and the region of
/// P2's text names P2 and counts from P2's first grapheme, so the caret and the selection go to the paragraph the text belongs to; P2
/// has its own block region on the joined line. The saved file keeps the four paragraphs and the hidden mark.
#[test]
fn product_joined_paragraphs_keep_their_ids_and_the_file() {
    let product = Product::new();
    if !product.layout_fonts {
        return;
    }
    let assets = Assets::default();
    let bytes = join_case("base");
    let artifact = product.open(&bytes, &assets).unwrap();
    let mut ids = Vec::new();
    designllm_flow::tree::for_each_paragraph(crate::engine::document_of(&artifact).unwrap(), |p| ids.push((p.id.clone(), p.runs.iter().map(|r| r.text.as_str()).collect::<String>())));
    assert_eq!(ids.len(), 4, "B001, P1, P2, AFTER: {ids:?}");
    let p2 = ids.iter().find(|(_, text)| text.starts_with("U001")).map(|(id, _)| id.clone()).expect("P2 is a paragraph of the model");
    let scene = product.layout(&artifact, &assets).unwrap();
    let regions = &scene.pages[0].source_map;
    let text = regions
        .iter()
        .find(|r| r.logical_range.as_ref().is_some_and(|range| range.paragraph_id == p2))
        .unwrap_or_else(|| panic!("no text region of P2: {regions:?}"));
    let range = text.logical_range.as_ref().unwrap();
    assert_eq!((range.start, range.end), (0, 14), "P2's region counts in P2");
    assert!(regions.iter().any(|r| r.node_id == p2 && r.logical_range.is_none()), "P2 has its block region");
    let saved = product.save(&artifact, &assets).unwrap();
    let body = String::from_utf8(Package::open(&saved).unwrap().part("word/document.xml").unwrap().to_vec()).unwrap();
    assert_eq!(body.matches("<w:p>").count() + body.matches("<w:p ").count(), 4, "four paragraphs saved: {body}");
    assert_eq!(body.matches("<w:vanish/>").count(), 1, "the hidden mark is saved");
}

// ---------------------------------------------------------------- 8th and 9th measurements: PAGE8, THM (word-layout-model-8.jsonl,
// word-layout-model-9.jsonl, §4.10)
//
// A theme colour (`w:themeColor`, `w:themeFill`) with `w:themeShade` / `w:themeTint` is the HSL lightness formula of
// `crate::theme::transform`, within 1 per channel of Word (U46), in the page colour, the cell shading and the text colour; without
// a theme part every slot takes the Office theme (record 218).

/// The script's `OFFICE_THEME9` and `CUSTOM_THEME9`: the colour scheme slots in theme-part order.
const THM_OFFICE: [(&str, &str); 12] = [
    ("dk1", "000000"),
    ("lt1", "FFFFFF"),
    ("dk2", "44546A"),
    ("lt2", "E7E6E6"),
    ("accent1", "4472C4"),
    ("accent2", "ED7D31"),
    ("accent3", "A5A5A5"),
    ("accent4", "FFC000"),
    ("accent5", "5B9BD5"),
    ("accent6", "70AD47"),
    ("hlink", "0563C1"),
    ("folHlink", "954F72"),
];
const THM_CUSTOM: [(&str, &str); 12] = [
    ("dk1", "FF0000"),
    ("lt1", "00FF00"),
    ("dk2", "0000FF"),
    ("lt2", "808080"),
    ("accent1", "7F7F7F"),
    ("accent2", "123456"),
    ("accent3", "C0C0C0"),
    ("accent4", "3C8D2F"),
    ("accent5", "E6B8B7"),
    ("accent6", "010203"),
    ("hlink", "FEFDFC"),
    ("folHlink", "FFFF00"),
];
/// The script's `SLOTS9`: the 16 theme colour names of `w:themeColor` / `w:themeFill` and their scheme slots.
const THM_SLOTS: [(&str, &str); 16] = [
    ("dark1", "dk1"),
    ("light1", "lt1"),
    ("dark2", "dk2"),
    ("light2", "lt2"),
    ("accent1", "accent1"),
    ("accent2", "accent2"),
    ("accent3", "accent3"),
    ("accent4", "accent4"),
    ("accent5", "accent5"),
    ("accent6", "accent6"),
    ("hyperlink", "hlink"),
    ("followedHyperlink", "folHlink"),
    ("text1", "dk1"),
    ("background1", "lt1"),
    ("text2", "dk2"),
    ("background2", "lt2"),
];

/// The script's `theme9`: a theme part whose colour scheme has the slots `colors`.
fn thm_theme(colors: &[(&str, &str); 12]) -> String {
    let scheme: String = colors.iter().map(|(slot, rgb)| format!(r#"<a:{slot}><a:srgbClr val="{rgb}"/></a:{slot}>"#)).collect();
    format!(
        r#"{XML_HEAD}<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="T9"><a:themeElements><a:clrScheme name="T9">{scheme}</a:clrScheme><a:fontScheme name="T9"><a:majorFont><a:latin typeface="Calibri Light"/><a:ea typeface=""/><a:cs typeface=""/></a:majorFont><a:minorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/></a:minorFont></a:fontScheme></a:themeElements></a:theme>"#
    )
}

/// `bytes` with the theme part `word/theme/theme1.xml` of the scheme `colors` (with its relationship and content type), or as it
/// is for `None` (no theme part).
fn thm_with_theme(bytes: Vec<u8>, colors: Option<&[(&str, &str); 12]>) -> Vec<u8> {
    let Some(colors) = colors else { return bytes };
    let mut package = Package::open(&bytes).unwrap();
    let text = |package: &Package, name: &str| String::from_utf8(package.part(name).unwrap().to_vec()).unwrap();
    let types = text(&package, "[Content_Types].xml").replacen(
        "</Types>",
        r#"<Override PartName="/word/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/></Types>"#,
        1,
    );
    let rels = text(&package, "word/_rels/document.xml.rels").replacen(
        "</Relationships>",
        r#"<Relationship Id="rIdThm9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="theme/theme1.xml"/></Relationships>"#,
        1,
    );
    package.set_part("[Content_Types].xml", types.into_bytes()).unwrap();
    package.set_part("word/_rels/document.xml.rels", rels.into_bytes()).unwrap();
    package.set_part("word/theme/theme1.xml", thm_theme(colors).into_bytes()).unwrap();
    package.encode().unwrap()
}

/// The script's `grid9`: `rows` x `cols` empty cells of 560 twips in exact 240 twip rows, no borders, no cell margins, the cell
/// (r, c) with the `w:shd` `shd(r, c)` (0-based), and the paragraph `AFTER grid`.
fn thm_grid(rows: usize, cols: usize, shd: impl Fn(usize, usize) -> String) -> String {
    let nil = ["top", "left", "bottom", "right", "insideH", "insideV"].map(|e| format!(r#"<w:{e} w:val="nil"/>"#)).concat();
    let pr = format!(
        r#"<w:tblPr><w:tblW w:w="{}" w:type="dxa"/><w:tblInd w:w="0" w:type="dxa"/><w:tblBorders>{nil}</w:tblBorders><w:tblLayout w:type="fixed"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="0" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="0" w:type="dxa"/></w:tblCellMar></w:tblPr>"#,
        560 * cols
    );
    let grid = r#"<w:gridCol w:w="560"/>"#.repeat(cols);
    let tiny = r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="40" w:lineRule="exact"/></w:pPr></w:p>"#;
    let body: String = (0..rows)
        .map(|r| {
            let cells: String = (0..cols).map(|c| format!(r#"<w:tc><w:tcPr><w:tcW w:w="560" w:type="dxa"/>{}</w:tcPr>{tiny}</w:tc>"#, shd(r, c))).collect();
            format!(r#"<w:tr><w:trPr><w:trHeight w:val="240" w:hRule="exact"/></w:trPr>{cells}</w:tr>"#)
        })
        .collect();
    format!("<w:tbl>{pr}<w:tblGrid>{grid}</w:tblGrid>{body}</w:tbl>{}", line_para("AFTER grid"))
}

/// The script's `color_run9`: a TNR run of `text` at `size` pt with the `w:color` attributes `attrs`.
fn thm_run(text: &str, attrs: &str, size: u32) -> String {
    let sz = half(size);
    format!(
        r#"<w:r><w:rPr><w:rFonts w:ascii="{TNR}" w:hAnsi="{TNR}" w:eastAsia="{TNR}" w:cs="{TNR}"/><w:color {attrs}/><w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/></w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#
    )
}

/// The cell fills of the first page's shapes, row by row from the top and left to right (`RRGGBB`, `-` for none).
fn thm_cell_fills(scene: &RenderScene) -> Vec<String> {
    let mut cells: Vec<(Rect, String)> = scene.pages[0]
        .primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::Shape { bounds, style, .. } => Some((*bounds, style.fill.clone())),
            _ => None,
        })
        .collect();
    cells.sort_by_key(|(b, _)| (b.y, b.x));
    cells.into_iter().map(|(_, f)| if f == "none" { "-".to_owned() } else { f.trim_start_matches('#').to_ascii_uppercase() }).collect()
}

/// Every word of the first page's text and its colour (`RRGGBB`), the first primitive of a word.
fn thm_word_colors(scene: &RenderScene) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for primitive in &scene.pages[0].primitives {
        if let Primitive::Text { text, style, .. } = primitive {
            for word in text.split_whitespace() {
                out.entry(word.to_owned()).or_insert_with(|| style.color.trim_start_matches('#').to_ascii_uppercase());
            }
        }
    }
    out
}

/// Whether two `RRGGBB` colours are within 1 per channel.
fn thm_close(product: &str, word: &str) -> bool {
    use crate::theme::tests::channels;
    product.len() == 6 && channels(product).iter().zip(channels(word)).all(|(p, w)| (p - w).abs() <= 1)
}

/// `thm/shd/office_nopart`, `office_part` and `custom`: a 32 x 16 grid whose row 2k is slot k's `w:themeFill` with
/// `w:themeFillShade`, row 2k + 1 with `w:themeFillTint`, and column c the value c of [`crate::theme::tests::THM_VALUES`]. Every cell
/// of the scene is Word's colour within 1 per channel (U46); without a theme part the Office theme gives every slot.
#[test]
fn word_16_theme_fill_shades_and_tints_paint_the_cells() {
    use crate::theme::tests::{thm_word, THM_VALUES};
    for (name, colors, part) in [("office_nopart", &THM_OFFICE, false), ("office_part", &THM_OFFICE, true), ("custom", &THM_CUSTOM, true)] {
        let shd = |r: usize, c: usize| {
            let kind = if r % 2 == 0 { "Shade" } else { "Tint" };
            format!(r#"<w:shd w:val="clear" w:color="auto" w:themeFill="{}" w:themeFill{kind}="{:02X}"/>"#, THM_SLOTS[r / 2].0, THM_VALUES[c])
        };
        let bytes = thm_with_theme(package(&thm_grid(32, 16, shd), TNR, 12), part.then_some(colors));
        let Some(scene) = product_scene(&bytes) else { return };
        let fills = thm_cell_fills(&scene);
        assert_eq!(fills.len(), 32 * 16, "thm/shd/{name}: cells");
        let mut failures = Vec::new();
        for (i, fill) in fills.iter().enumerate() {
            let (r, c) = (i / 16, i % 16);
            let base = colors.iter().find(|(slot, _)| *slot == THM_SLOTS[r / 2].1).unwrap().1;
            let word = thm_word(base, r % 2 == 0, THM_VALUES[c]);
            if !thm_close(fill, word) {
                failures.push(format!("R{r:02}C{c:02} {} {base}: product {fill}, Word {word}", THM_SLOTS[r / 2].0));
            }
        }
        assert!(failures.is_empty(), "thm/shd/{name}:\n{}", failures.join("\n"));
    }
}

/// `thm/color/office_nopart` and `custom`: lines of 16 runs `{S|T}{slot}{value}` with `w:val="FF00FF"` and the slot's
/// `w:themeColor` with `w:themeShade` (S) or `w:themeTint` (T) of each value. Every word's colour is Word's within 1 per channel.
#[test]
fn word_16_theme_text_shades_and_tints_colour_the_runs() {
    use crate::theme::tests::{thm_word, THM_VALUES};
    for (name, colors, part) in [("office_nopart", &THM_OFFICE, false), ("custom", &THM_CUSTOM, true)] {
        let mut lines = String::new();
        for (si, (slot, _)) in THM_SLOTS.iter().enumerate() {
            for (kind, letter) in [("Shade", 'S'), ("Tint", 'T')] {
                let runs: String = THM_VALUES
                    .iter()
                    .enumerate()
                    .map(|(vi, v)| {
                        let space = if vi == THM_VALUES.len() - 1 { "" } else { " " };
                        thm_run(&format!("{letter}{si:02}{vi:02}{space}"), &format!(r#"w:val="FF00FF" w:themeColor="{slot}" w:theme{kind}="{v:02X}""#), 8)
                    })
                    .collect();
                lines += &paragraph(r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#, &runs);
            }
        }
        let bytes = thm_with_theme(package(&lines, TNR, 12), part.then_some(colors));
        let Some(scene) = product_scene(&bytes) else { return };
        let words = thm_word_colors(&scene);
        let mut failures = Vec::new();
        for (si, (_, slot)) in THM_SLOTS.iter().enumerate() {
            let base = colors.iter().find(|(s, _)| s == slot).unwrap().1;
            for letter in ['S', 'T'] {
                for (vi, v) in THM_VALUES.iter().enumerate() {
                    let token = format!("{letter}{si:02}{vi:02}");
                    let word = thm_word(base, letter == 'S', *v);
                    match words.get(&token) {
                        Some(color) if thm_close(color, word) => {}
                        got => failures.push(format!("{token} {base}: product {got:?}, Word {word}")),
                    }
                }
            }
        }
        assert!(failures.is_empty(), "thm/color/{name}:\n{}", failures.join("\n"));
    }
}

/// `thm/precedence`: the eight cells and six runs of Word's precedence case, exactly (the formula gives these values). A theme
/// colour wins over `w:fill` / `w:val`, a shade or tint without one is ignored, a tint wins over a shade and a tint of FF is none,
/// `auto` beside a theme colour is the theme colour, and `pct50` mixes the themed pattern colour 1F3864 with FFFFFF.
#[test]
fn word_16_theme_colours_win_over_the_written_colour_in_the_scene() {
    let clear = |attrs: &str| format!(r#"<w:shd w:val="clear" w:color="auto" {attrs}/>"#);
    let cells = [
        clear(r#"w:fill="FF00FF" w:themeFill="accent1""#),
        clear(r#"w:fill="FF00FF" w:themeFill="accent1" w:themeFillShade="80""#),
        clear(r#"w:fill="FF00FF" w:themeFillShade="80""#),
        clear(r#"w:fill="4472C4" w:themeFillShade="80""#),
        clear(r#"w:fill="4472C4" w:themeFillTint="66""#),
        clear(r#"w:themeFill="accent1" w:themeFillShade="80" w:themeFillTint="66""#),
        r#"<w:shd w:val="pct50" w:color="000000" w:themeColor="accent1" w:themeShade="80" w:fill="FFFFFF"/>"#.to_owned(),
        clear(r#"w:themeFill="accent1" w:themeFillShade="80" w:themeFillTint="FF""#),
    ];
    let texts = [
        (r#"w:val="FF00FF" w:themeColor="accent1""#, "P01"),
        (r#"w:val="FF00FF" w:themeShade="80""#, "P02"),
        (r#"w:val="4472C4" w:themeShade="80""#, "P03"),
        (r#"w:val="4472C4" w:themeTint="66""#, "P04"),
        (r#"w:val="FF00FF" w:themeColor="accent1" w:themeShade="80" w:themeTint="66""#, "P05"),
        (r#"w:val="auto" w:themeColor="accent1" w:themeShade="80""#, "P06"),
    ];
    let runs: String = texts.iter().map(|(attrs, text)| thm_run(&format!("{text} "), attrs, 12)).collect();
    let body = thm_grid(1, cells.len(), |_, c| cells[c].clone()) + &paragraph(r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#, &runs);
    let Some(scene) = product_scene(&package(&body, TNR, 12)) else { return };
    assert_eq!(thm_cell_fills(&scene).join(" "), "4472C4 1F3864 FF00FF 4472C4 4472C4 B4C6E7 8F9BB1 1F3864", "thm/precedence cells");
    let words = thm_word_colors(&scene);
    let colors: Vec<&str> = texts.iter().map(|(_, text)| words.get(*text).map_or("?", String::as_str)).collect();
    assert_eq!(colors.join(" "), "4472C4 FF00FF 4472C4 4472C4 B4C6E7 1F3864", "thm/precedence text P01 to P06");
}

/// PAGE8 and `thm/bg` as the product lays them out (on the PAGE document): the first fill of both pages is Word's page colour, within
/// 1 per channel for a shade or tint (U46), and no page colour is reported; a VML background without `w:color` paints nothing.
#[test]
fn word_16_page_colours_take_the_vml_rule_and_theme_shades() {
    let cases: [(&str, &str, Option<&[(&str, &str); 12]>, Option<&str>); 15] = [
        ("page8/vml/named_color", r#"<w:background w:color="00FF00"><v:background id="_x0000_s1025" o:bwmode="white" fillcolor="yellow"></v:background></w:background>"#, None, Some("FFFF00")),
        ("page8/vml/filledf", r##"<w:background w:color="FFFF00"><v:background id="_x0000_s1025" o:bwmode="white" fillcolor="#00ffff" filled="f"></v:background></w:background>"##, None, Some("00FFFF")),
        ("page8/vml/hex_nocolor", r##"<w:background><v:background id="_x0000_s1025" o:bwmode="white" fillcolor="#00ffff"/></w:background>"##, None, None),
        ("page8/color_theme", r#"<w:background w:color="FFFF00" w:themeColor="accent1"/>"#, None, Some("4472C4")),
        ("page8/themepart/accent1", r#"<w:background w:themeColor="accent1"/>"#, Some(&THM_OFFICE_FF8000), Some("FF8000")),
        ("page8/notheme/accent2", r#"<w:background w:themeColor="accent2"/>"#, None, Some("ED7D31")),
        ("thm/bg/accent1/shade80", r#"<w:background w:themeColor="accent1" w:themeShade="80"/>"#, None, Some("1F3763")),
        ("thm/bg/accent1/tint66", r#"<w:background w:themeColor="accent1" w:themeTint="66"/>"#, None, Some("B4C6E7")),
        ("thm/bg/accent2/shadeBF", r#"<w:background w:themeColor="accent2" w:themeShade="BF"/>"#, None, Some("C45911")),
        ("thm/bg/accent2/tint33", r#"<w:background w:themeColor="accent2" w:themeTint="33"/>"#, None, Some("FBE4D5")),
        ("thm/bg/dark2/tint99", r#"<w:background w:themeColor="dark2" w:themeTint="99"/>"#, None, Some("8496B0")),
        ("thm/bg/accent4/tintCC", r#"<w:background w:themeColor="accent4" w:themeTint="CC"/>"#, None, Some("FFCC33")),
        ("thm/bg/light2/shadeE6", r#"<w:background w:themeColor="light2" w:themeShade="E6"/>"#, None, Some("CFCDCD")),
        ("thm/bg/custom_accent2/tint80", r#"<w:background w:themeColor="accent2" w:themeTint="80"/>"#, Some(&THM_CUSTOM), Some("5799DC")),
        ("thm/bg/color_shade80", r#"<w:background w:color="4472C4" w:themeShade="80"/>"#, None, Some("4472C4")),
    ];
    for (name, background, theme, word) in cases {
        let Some(scene) = product_scene(&thm_with_theme(page7(background, true, 15), theme)) else { return };
        for (k, page) in scene.pages.iter().enumerate() {
            let fills = page_fills(page);
            match word {
                Some(word) => {
                    let ok = fills.len() == 1 && fills[0].0 == 0 && thm_close(fills[0].1.trim_start_matches('#'), word);
                    assert!(ok, "{name}: page {} fills {fills:?}, Word {word}", k + 1);
                }
                None => assert!(fills.is_empty(), "{name}: page {} has no page colour: {fills:?}", k + 1),
            }
        }
        let reported = scene.diagnostics.iter().any(|d| d.code == designllm_contracts::page_losses::PAGE_BACKGROUND_NOT_RENDERED);
        assert!(!reported, "{name}: not reported");
    }
}

/// `page8/themepart`: the script's theme part with accent1 FF8000 and accent2 00FF00 (the other slots as the Office theme).
const THM_OFFICE_FF8000: [(&str, &str); 12] = [
    ("dk1", "000000"),
    ("lt1", "FFFFFF"),
    ("dk2", "44546A"),
    ("lt2", "E7E6E6"),
    ("accent1", "FF8000"),
    ("accent2", "00FF00"),
    ("accent3", "A5A5A5"),
    ("accent4", "FFC000"),
    ("accent5", "5B9BD5"),
    ("accent6", "70AD47"),
    ("hlink", "0563C1"),
    ("folHlink", "954F72"),
];

/// Product check (not a Word value): the theme colours are resolved for drawing only. Editing the text of a paragraph whose run has
/// `w:color` with `w:themeColor` and `w:themeShade` saves that element as written, and the cell's `w:themeFill` stays; the reopened
/// file draws the same colours (1F3864 text, B4C6E7 cell).
#[test]
fn product_theme_colour_attributes_are_kept_on_save() {
    use designllm_contracts::{EngineAdapter, EngineContext, Operation};
    let product = Product::new();
    if !product.layout_fonts {
        return;
    }
    let assets = Assets::default();
    let color = r#"<w:color w:val="FF00FF" w:themeColor="accent1" w:themeShade="80"/>"#;
    let shd = r#"<w:shd w:val="clear" w:color="auto" w:fill="FF00FF" w:themeFill="accent1" w:themeFillTint="66"/>"#;
    let themed = thm_run("T001 themed", r#"w:val="FF00FF" w:themeColor="accent1" w:themeShade="80""#, 12);
    let body = format!("{}{}", paragraph(r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#, &themed), thm_grid(1, 1, |_, _| shd.to_owned()));
    let bytes = package(&body, TNR, 12);
    let artifact = product.open(&bytes, &assets).unwrap();
    let mut t001 = None;
    designllm_flow::tree::for_each_paragraph(crate::engine::document_of(&artifact).unwrap(), |p| {
        if t001.is_none() && p.runs.iter().map(|r| r.text.as_str()).collect::<String>().starts_with("T001") {
            t001 = Some(p.id.clone());
        }
    });
    let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
    let operation = Operation::SetText { node_id: t001.expect("T001"), text: "T001 edited".into() };
    let changed = crate::engine::DocxEngine.prepare_change(&artifact, &[operation], &ctx).expect("the edit applies").artifact;
    let saved = product.save(&changed, &assets).unwrap();
    let xml = String::from_utf8(Package::open(&saved).unwrap().part("word/document.xml").unwrap().to_vec()).unwrap();
    assert!(xml.contains("T001 edited"), "the edit is saved");
    assert!(xml.contains(color), "the run's w:color is saved as written:\n{xml}");
    assert!(xml.contains(shd), "the cell's w:shd is saved as written:\n{xml}");
    let scene = product.layout(&product.open(&saved, &assets).unwrap(), &assets).unwrap();
    assert_eq!(thm_word_colors(&scene).get("T001").map(String::as_str), Some("1F3864"), "the reopened text colour");
    assert_eq!(thm_cell_fills(&scene), ["B4C6E7"], "the reopened cell colour");
}

// ---------------------------------------------------------------- step 6: split row pieces and the header block (§4.3)
// SPLIT, HBLK (word-layout-model.jsonl), HDR, BRD, BRD2 (word-layout-model-2.jsonl). All 524 cases are compared by
// `product_layout_lines` and tests/word-oracle/layout_model_compare.py; these tests keep one or two cases of each rule.

/// Tolerance of a step 6 position (pt): Word's table positions lie on a 1/600 in (0.12 pt) grid the product does not round to
/// (record 186), and its exact-line baselines carry the same grid.
const TOL_GRID: f64 = 0.13;

/// The script's `exact_para`: one paragraph whose line is exactly `pt` points, with `text` (TNR 12 pt) or no run.
fn exact_para(text: &str, pt: f64) -> String {
    let runs = if text.is_empty() { String::new() } else { run(TNR, 12, text, None) };
    paragraph(&format!(r#"w:before="0" w:after="0" w:line="{}" w:lineRule="exact""#, (pt * 20.0).round() as u32), &runs)
}

/// A one-line paragraph of `font` 12 pt with no spacing (the script's `para`).
fn font_para(font: &str, text: &str) -> String {
    paragraph(r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#, &run(font, 12, text, None))
}

/// The script's `table2`/`table`: one 9000-twip column, every edge single `sz` (none when `None`), cell top and bottom margins
/// `mar` twips; each row is its `w:trPr` and its paragraphs.
fn table6(rows: &[(&str, String)], sz: Option<u32>, mar: u32) -> String {
    let edge = sz.map(|sz| ("single", sz));
    let edges: Vec<(&str, Edge)> = ["top", "left", "bottom", "right", "insideH", "insideV"].into_iter().map(|name| (name, edge)).collect();
    let borders = borders3("tblBorders", &edges);
    let body: String = rows.iter().map(|(trpr, paras)| format!(r#"<w:tr>{trpr}<w:tc><w:tcPr><w:tcW w:w="9000" w:type="dxa"/></w:tcPr>{paras}</w:tc></w:tr>"#)).collect();
    format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="9000" w:type="dxa"/><w:tblInd w:w="0" w:type="dxa"/>{borders}<w:tblLayout w:type="fixed"/><w:tblCellMar><w:top w:w="{mar}" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="{mar}" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid><w:gridCol w:w="9000"/></w:tblGrid>{body}</w:tbl>"#
    )
}

/// `brd/b{sz}/m{mar}/d{d}` and `brd2/b{sz}/d{d}`: a `d` pt exact filler, one cell of 60 lines `R02Lnnn`, and `AFTER`.
fn brd6(sz: Option<u32>, mar: u32, d: f64) -> Vec<u8> {
    let filler = if d > 0.0 { exact_para("filler", d) } else { String::new() };
    let lines: String = (1..=60).map(|k| line_para(&format!("R02L{k:03} body {SAMPLE}"))).collect();
    package(&format!("{filler}{}{}", table6(&[("", lines)], sz, mar), line_para("AFTER line")), TNR, 12)
}

/// A piece on the next page starts below the full top line: first baseline 72 + 0.48 + 11.16 (sz4), the row's last line and
/// the paragraph after it a line and the bottom line apart (14.28).
#[test]
fn word_16_split_piece_top_line_sz4() {
    let bytes = brd6(Some(4), 0, 0.0);
    check_absolute(&bytes, "R02L050", 1, 759.94, TOL_GRID);
    check_absolute(&bytes, "R02L051", 2, 83.64, TOL_GRID);
    check_absolute(&bytes, "R02L060", 2, 207.86, TOL_GRID);
    check_absolute(&bytes, "AFTER", 2, 222.14, TOL_GRID);
}

/// sz12 with 5 pt cell margins: the piece starts 72 + 1.44 + 5 + 11.16 (89.60; Word 89.66, U12) and holds the margins; the paragraph
/// after it follows the margin and the line (247.94).
#[test]
fn word_16_split_piece_top_line_sz12_margins() {
    let bytes = brd6(Some(12), 100, 0.0);
    check_absolute(&bytes, "R02L049", 1, 752.14, TOL_GRID);
    check_absolute(&bytes, "R02L050", 2, 89.66, TOL_GRID);
    check_absolute(&bytes, "R02L060", 2, 227.66, TOL_GRID);
    check_absolute(&bytes, "AFTER", 2, 247.94, TOL_GRID);
}

/// The fit of a piece's last line counts the bottom line: sz4, baseline 766.42 + 2.64 + 0.48 = 769.54 fits the body bottom 769.9,
/// 766.90 (`d` 7.0) does not and moves to page 2.
#[test]
fn word_16_split_piece_fit_counts_the_bottom_line_sz4() {
    check_absolute(&brd6(Some(4), 0, 6.5), "R02L050", 1, 766.42, TOL_GRID);
    let out = brd6(Some(4), 0, 7.0);
    check_absolute(&out, "R02L049", 1, 753.10, TOL_GRID);
    check_absolute(&out, "R02L050", 2, 83.64, TOL_GRID);
}

/// sz12: baseline 765.46 + 2.64 + 1.44 fits, 765.94 (`d` 5.0) does not.
#[test]
fn word_16_split_piece_fit_counts_the_bottom_line_sz12() {
    check_absolute(&brd6(Some(12), 0, 4.5), "R02L050", 1, 765.46, TOL_GRID);
    let out = brd6(Some(12), 0, 5.0);
    check_absolute(&out, "R02L049", 1, 752.14, TOL_GRID);
    check_absolute(&out, "R02L050", 2, 84.60, TOL_GRID);
}

/// `hdr/A41in/d{d}/S{s}`: a `d` pt filler, a 60 pt exact header row, a cantSplit row of one `s - 60` pt exact line, `R03C1`, `AFTER`;
/// no borders, A4 with 1 in margins (body 697.9 pt).
fn hdr6(d: f64, s: u32) -> Vec<u8> {
    let filler = if d > 0.0 { exact_para("filler", d) } else { String::new() };
    let rows = [
        ("<w:trPr><w:tblHeader/></w:trPr>", exact_para("H01L001 header", 60.0)),
        ("<w:trPr><w:cantSplit/></w:trPr>", exact_para("R02L001 body", f64::from(s - 60))),
        ("", line_para("R03C1 after")),
    ];
    package(&format!("{filler}{}{}", table6(&rows, None, 0), line_para("AFTER line")), TNR, 12)
}

/// S = 697 ≤ 697.9: with 120 pt above, the header moves with the row to page 2, and repeats on page 3 above R03C1.
#[test]
fn word_16_header_block_fits_the_body_moves_together() {
    let bytes = hdr6(120.0, 697);
    check_absolute(&bytes, "H01L001", 2, 120.02, TOL_GRID);
    check_absolute(&bytes, "R02L001", 2, 641.71, 0.2);
    check_absolute(&bytes, "R03C1", 3, 143.18, TOL_GRID);
}

/// S = 698 > 697.9: the header goes to the top of page 2 alone (there was room on page 1), the row starts page 3, which repeats
/// no header, and the paragraph after the table starts page 4.
#[test]
fn word_16_header_block_taller_than_the_body_stands_alone() {
    let bytes = hdr6(120.0, 698);
    check_absolute(&bytes, "H01L001", 2, 120.02, TOL_GRID);
    check_absolute(&bytes, "R02L001", 3, 582.55, 0.2);
    check_absolute(&bytes, "R03C1", 3, 721.30, TOL_GRID);
    check_absolute(&bytes, "AFTER", 4, 83.16, TOL_GRID);
    let scene = product_scene(&bytes);
    if let Some(scene) = scene {
        assert_eq!(scene.pages.len(), 4, "pages");
        assert_eq!(page_words(&scene, "H01L001"), [2], "the header is not repeated");
    }
}

/// S > body with the table at the page top: the header stays on page 1, the row starts page 2.
#[test]
fn word_16_header_block_taller_than_the_body_at_the_page_top() {
    let bytes = hdr6(0.0, 698);
    check_absolute(&bytes, "H01L001", 1, 120.02, TOL_GRID);
    check_absolute(&bytes, "R02L001", 2, 582.55, 0.2);
    check_absolute(&bytes, "AFTER", 3, 83.16, TOL_GRID);
}

/// The pages a word starts a text primitive on, in order.
fn page_words(scene: &RenderScene, word: &str) -> Vec<u32> {
    let mut out = Vec::new();
    for (index, page) in scene.pages.iter().enumerate() {
        for primitive in &page.primitives {
            if let Primitive::Text { text, .. } = primitive {
                if text.split_whitespace().next() == Some(word) {
                    out.push(index as u32 + 1);
                }
            }
        }
    }
    out
}

/// `hblk/h{h}/{cant|split}/L{lines}/P{before}` and `split/{lang}/h25/...`: `before` paragraphs, a header row of `h` lines, row 2 of
/// `lines` lines (cantSplit or not), then `rows_after` one-line rows and `AFTER`; every edge sz4, `font` 12 pt.
fn hblk6(font: &str, sample: &str, h: usize, cant: bool, lines: usize, before: usize, rows_after: &[usize]) -> Vec<u8> {
    let paras: String = (1..=before).map(|k| font_para(font, &format!("P{k:03} {sample}"))).collect();
    let header: String = (1..=h).map(|k| font_para(font, &format!("H01L{k:03} header {sample}"))).collect();
    let body: String = (1..=lines).map(|k| font_para(font, &format!("R02L{k:03} body {sample}"))).collect();
    let mut rows = vec![("<w:trPr><w:tblHeader/></w:trPr>", header), (if cant { "<w:trPr><w:cantSplit/></w:trPr>" } else { "" }, body)];
    rows.extend(rows_after.iter().map(|&r| ("", font_para(font, &format!("R{r:02}C1 one {sample}")))));
    package(&format!("{paras}{}{}", table6(&rows, Some(4), 0), font_para(font, "AFTER line")), font, 12)
}

/// A 25-line header with a 38-line cantSplit row (S 869 > body): the header stands alone at the top of page 2, the row starts page 3
/// with no header, and `AFTER` starts page 4.
#[test]
fn word_16_header_block_hblk_cant_taller_than_the_body() {
    let bytes = hblk6(TNR, SAMPLE, 25, true, 38, 10, &[3]);
    check_absolute(&bytes, "H01L001", 2, 83.64, TOL_GRID);
    check_absolute(&bytes, "H01L025", 2, 414.89, TOL_GRID);
    check_absolute(&bytes, "R02L001", 3, 83.64, TOL_GRID);
    check_absolute(&bytes, "R03C1", 3, 608.59, TOL_GRID);
    check_absolute(&bytes, "AFTER", 4, 83.16, TOL_GRID);
}

/// A row that can split binds no header: the 25-line header moves whole to page 2 (it does not split), the row starts below it and
/// continues on pages 3 and 4 below the repeated header.
#[test]
fn word_16_header_block_hblk_split_repeats() {
    let bytes = hblk6(TNR, SAMPLE, 25, false, 52, 26, &[3]);
    check_absolute(&bytes, "R02L001", 2, 429.17, TOL_GRID);
    check_absolute(&bytes, "R02L050", 3, 760.42, TOL_GRID);
    check_absolute(&bytes, "R02L051", 4, 429.17, TOL_GRID);
    check_absolute(&bytes, "AFTER", 4, 471.55, TOL_GRID);
    if let Some(scene) = product_scene(&bytes) {
        assert_eq!(page_words(&scene, "H01L001"), [2, 3, 4], "the header repeats");
    }
}

/// A cantSplit row whose rest does not fit below the repeated header continues on a page with no header: 25 Malgun Gothic header
/// lines (518 pt) and the 27 lines left of a 60-line row. Word repeats no header on page 3 and moves `AFTER` to page 4.
#[test]
fn word_16_header_not_repeated_above_a_rest_that_does_not_fit() {
    let bytes = hblk6(MALGUN, "가나다라 마바사 아자차", 25, true, 60, 0, &[3, 4, 5]);
    check_absolute(&bytes, "R02L001", 2, 87.98, 0.2);
    check_absolute(&bytes, "R02L060", 3, 627.67, 0.2);
    check_absolute(&bytes, "AFTER", 4, 87.50, 0.2);
    if let Some(scene) = product_scene(&bytes) {
        assert_eq!(page_words(&scene, "H01L001"), [1], "the header does not repeat");
    }
}

/// The same with Times New Roman (11 lines left, 152 pt): the header repeats on page 3 above the rest.
#[test]
fn word_16_header_repeated_above_a_rest_that_fits() {
    let bytes = hblk6(TNR, SAMPLE, 25, true, 60, 0, &[3, 4, 5]);
    check_absolute(&bytes, "R02L050", 2, 759.94, TOL_GRID);
    check_absolute(&bytes, "R02L051", 3, 429.17, TOL_GRID);
    check_absolute(&bytes, "AFTER", 3, 610.63, TOL_GRID);
    if let Some(scene) = product_scene(&bytes) {
        assert_eq!(page_words(&scene, "H01L001"), [1, 3], "the header repeats on page 3 only");
    }
}

// ---------------------------------------------------------------- step 7: the footnote separators (§4.4)

/// Tolerance of a footnote position (pt): the product's 10 pt TNR note line is 11.5 pt, Word's lies on its 0.12 pt grid (11.52), so
/// the note lines and the separator above them stand up to 0.13 pt higher than Word's.
const TOL_NOTE: f64 = 0.15;

/// The script's `footnotes_sep_xml`: Word's separator notes (`None`), or both with the mark in `font` at `size` pt and `w:after`
/// `after` twips.
fn separators7(sep: Option<(&str, u32, u32)>) -> String {
    let (spacing, mark) = match sep {
        None => (r#"<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>"#.to_string(), String::new()),
        Some((font, size, after)) => (
            format!(r#"<w:spacing w:before="0" w:after="{after}" w:line="240" w:lineRule="auto"/>"#),
            format!(r#"<w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:eastAsia="{font}" w:cs="{font}"/><w:sz w:val="{0}"/><w:szCs w:val="{0}"/></w:rPr>"#, half(size)),
        ),
    };
    format!(
        r#"<w:footnote w:type="separator" w:id="-1"><w:p><w:pPr>{spacing}{mark}</w:pPr><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:pPr>{spacing}{mark}</w:pPr><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>"#
    )
}

/// `note2/n{notes}/b{body}`, `sep/*` and `sep2/*`: `body` lines `Pnnn` (TNR 12, single, no spacing), the reference of note 1 at the
/// end of P001, and note 1 of `notes` paragraphs `Nnnn` in `font` at `size` pt, under the separators `sep` ([`separators7`]).
fn note7(body: usize, notes: usize, font: &str, size: u32, sep: Option<(&str, u32, u32)>) -> Vec<u8> {
    use crate::composer_clip_tests::{package_with_parts, word_content_type, Part};
    let spacing = r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#;
    let reference = r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r>"#;
    let text: String = (1..=body)
        .map(|k| paragraph(spacing, &format!("{}{}", run(TNR, 12, &format!("P{k:03} {SAMPLE}"), None), if k == 1 { reference } else { "" })))
        .collect();
    let mark = format!(
        r#"<w:r><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}"/><w:sz w:val="{}"/><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r>"#,
        half(size)
    );
    let note: String = (1..=notes)
        .map(|k| paragraph(spacing, &format!("{}{}", if k == 1 { mark.as_str() } else { "" }, run(font, size, &format!("N{k:03} note {SAMPLE}"), None))))
        .collect();
    let xml = format!(r#"{XML_HEAD}<w:footnotes {NS5}>{}<w:footnote w:id="1">{note}</w:footnote></w:footnotes>"#, separators7(sep));
    let parts = [Part { name: "word/footnotes.xml", content_type: word_content_type("footnotes"), rel_type: "footnotes", rel_id: "rIdFn", xml }];
    let sect = r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>"#;
    let document = format!("{XML_HEAD}<w:document {NS5}><w:body>{text}{sect}</w:body></w:document>");
    let settings = format!(
        r#"{XML_HEAD}<w:settings {W}><w:footnotePr><w:footnote w:id="-1"/><w:footnote w:id="0"/></w:footnotePr><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#
    );
    package_with_parts(&package("", TNR, 12), &document, &parts, Some(&settings))
}

/// The middle of the footnote separator line on each page (pt), by page number.
fn separator_lines(scene: &RenderScene) -> BTreeMap<u32, f64> {
    let mut out = BTreeMap::new();
    for (index, page) in scene.pages.iter().enumerate() {
        for primitive in &page.primitives {
            if let Primitive::Line { node_id, from, .. } = primitive {
                if node_id.starts_with("footnote-separator") {
                    out.insert(index as u32 + 1, pt(from.y));
                }
            }
        }
    }
    out
}

/// Checks the separator lines of `bytes` against Word's (page, middle of the drawn line).
fn check_separators(bytes: &[u8], word: &[(u32, f64)]) {
    let Some(scene) = product_scene(bytes) else { return };
    let got = separator_lines(&scene);
    for &(page, y) in word {
        let line = got.get(&page).copied();
        assert!(line.is_some_and(|line| (line - y).abs() <= TOL_NOTE), "separator on page {page}: product {line:?}, Word {y:.2}");
    }
}

/// A page whose note continues from the previous page leaves the same room above its notes as a page of new notes: the separator
/// line (13.8 pt here). The body keeps P032, 17.2 pt above the first continued line's top (before: 25.3 pt, and P032 went on).
#[test]
fn word_16_continued_note_page_leaves_the_separator_line() {
    let bytes = note7(70, 80, TNR, 10, None);
    check_absolute(&bytes, "P032", 2, 497.23, TOL_GRID);
    check_absolute(&bytes, "P033", 3, 83.16, TOL_GRID);
    check_absolute(&bytes, "N059", 2, 526.39, TOL_NOTE);
    check_absolute(&bytes, "N080", 2, 767.86, TOL_NOTE);
}

/// The separator line's middle lies 5.46 pt above the first note line's top on a page of new notes and on a continued one.
#[test]
fn word_16_separator_line_above_new_and_continued_notes() {
    let bytes = note7(100, 60, TNR, 10, None);
    check_absolute(&bytes, "N058", 1, 767.86, TOL_NOTE);
    check_absolute(&bytes, "P048", 2, 718.06, TOL_GRID);
    check_absolute(&bytes, "P049", 3, 83.16, TOL_GRID);
    check_absolute(&bytes, "N059", 2, 756.34, TOL_NOTE);
    check_separators(&bytes, &[(1, 97.52), (2, 741.52)]);
}

/// The separator paragraphs' space after (6 pt) lies between the line and the notes, above new notes and continued ones: one note
/// line less on page 1, one body line less on page 2, the lines 5.52 and 17.52 pt higher. Their mark's font does not count.
#[test]
fn word_16_separator_space_after() {
    for (font, size) in [(TNR, 12), (TNR, 10), (CALIBRI, 11), (MALGUN, 12)] {
        let bytes = note7(100, 60, TNR, 10, Some((font, size, 120)));
        check_absolute(&bytes, "N057", 1, 767.86, TOL_NOTE);
        check_absolute(&bytes, "N058", 2, 744.82, TOL_NOTE);
        check_absolute(&bytes, "P047", 2, 704.26, TOL_GRID);
        check_absolute(&bytes, "P048", 3, 83.16, TOL_GRID);
        check_separators(&bytes, &[(1, 103.04), (2, 724.00)]);
    }
}

/// A continued 10 pt Malgun Gothic note: the room above it is still the document's 13.8 pt separator line, which P023 fills to the
/// point (its bottom 375.65, the continued line's top 389.45).
#[test]
fn word_16_continued_note_room_follows_the_document_font() {
    let bytes = note7(100, 60, MALGUN, 10, None);
    check_absolute(&bytes, "N038", 1, 765.58, TOL_NOTE);
    check_absolute(&bytes, "P023", 2, 373.01, TOL_GRID);
    check_absolute(&bytes, "P024", 3, 83.16, TOL_GRID);
    check_absolute(&bytes, "N039", 2, 402.29, TOL_NOTE);
    check_separators(&bytes, &[(1, 107.24), (2, 383.99)]);
}

// ---------------------------------------------------------------- 10th measurement: HIL, NOTE10 (word-layout-model-10.jsonl)

/// A run of `text` in `font` at `size` pt, highlighted in `colour` (a `w:highlight` value) when given; `extra` goes in its `w:rPr`
/// (`hrun10` of the script).
fn hrun10(text: &str, font: &str, size: u32, colour: Option<&str>, extra: &str) -> String {
    let sz = half(size);
    let hl = colour.map(|c| format!(r#"<w:highlight w:val="{c}"/>"#)).unwrap_or_default();
    format!(
        r#"<w:r><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:eastAsia="{font}" w:cs="{font}"/>{extra}<w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/>{hl}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#
    )
}

/// A paragraph of `runs` with line spacing `line` (twips or 240ths) by `rule`, no paragraph spacing (`hpara10`).
fn hpara10(runs: &[String], line: u32, rule: &str) -> String {
    paragraph(&format!(r#"w:before="0" w:after="0" w:line="{line}" w:lineRule="{rule}""#), &runs.concat())
}

/// HIL: `A001 above line`, then `B001 plain ` + `hi` highlighted yellow + ` TAIL end`, then `C001 below line`, all in `font` at
/// `size` pt with the line spacing `line`/`rule`, in a document of that font (`fam_hil10`).
fn hil10(font: &str, size: u32, hi: &str, line: u32, rule: &str) -> Vec<u8> {
    let body = [
        hpara10(&[hrun10("A001 above line", font, size, None, "")], line, rule),
        hpara10(&[hrun10("B001 plain ", font, size, None, ""), hrun10(hi, font, size, Some("yellow"), ""), hrun10(" TAIL end", font, size, None, "")], line, rule),
        hpara10(&[hrun10("C001 below line", font, size, None, "")], line, rule),
    ]
    .concat();
    package(&body, font, size)
}

/// The HIL line spacings: (name, line, rule).
const HIL_SPACINGS: [(&str, u32, &str); 5] = [("single", 240, "auto"), ("mult15", 360, "auto"), ("exact24", 480, "exact"), ("exact10", 200, "exact"), ("atleast24", 480, "atLeast")];

/// Malgun Gothic 12 pt lines take the DOCX line rules with a depth of 0.438 em under the baseline (U1, record 220): Word's A001 and
/// B001 baselines for single, 1.5, exactly 24 and 10, and at least 24 pt lines.
#[test]
fn word_16_malgun_lines_take_the_word_line_rules() {
    let word = [(87.50, 108.26), (87.50, 118.58), (91.22, 115.22), (80.04, 90.02), (90.74, 114.74)];
    for ((name, line, rule), (a, b)) in HIL_SPACINGS.into_iter().zip(word) {
        let bytes = hil10(MALGUN, 12, "HIGH 가나다", line, rule);
        eprintln!("hil/mal12/{name}");
        check_absolute(&bytes, "A001", 1, a, TOL_GRID);
        check_absolute(&bytes, "B001", 1, b, TOL_GRID);
    }
}

/// Tolerance of a highlight rectangle edge: Word's 1.5 line box is 0.12 pt taller below than the single one (§4.15).
const TOL_HIGHLIGHT: f64 = 0.15;
/// Tolerance of a highlight's right edge: Word's rectangle ends past the end of its last glyph by 0.14 (`single`, x 194) to 0.32 pt
/// (`justify`, x 523), more along the line.
const TOL_HIGHLIGHT_END: f64 = 0.35;

/// The highlight rectangles of a document, in drawing order: (left, top, right, bottom) in pt and the fill.
fn highlights(bytes: &[u8]) -> Option<Vec<([f64; 4], String)>> {
    let scene = product_scene(bytes)?;
    let mut out = Vec::new();
    for page in &scene.pages {
        for primitive in &page.primitives {
            if let Primitive::Shape { node_id, bounds, style, .. } = primitive {
                if node_id.as_str().ends_with("#highlight") {
                    out.push(([pt(bounds.x), pt(bounds.y), pt(bounds.x + bounds.width), pt(bounds.y + bounds.height)], style.fill.clone()));
                }
            }
        }
    }
    Some(out)
}

/// The document's highlight rectangles against Word's (`word`: left, top, right, bottom in pt), all yellow, and each drawn before
/// the text of its line.
fn check_highlights(bytes: &[u8], word: &[[f64; 4]]) {
    check_highlights_x(bytes, word, TOL_HIGHLIGHT)
}

/// `check_highlights` with the tolerance `tol_x` of the left edge (and at least that of the right edge).
fn check_highlights_x(bytes: &[u8], word: &[[f64; 4]], tol_x: f64) {
    let Some(got) = highlights(bytes) else { return };
    assert_eq!(got.len(), word.len(), "highlight rectangles: product {got:?}, Word {word:?}");
    for ((rect, fill), expected) in got.iter().zip(word) {
        assert_eq!(fill, "#FFFF00");
        for ((side, tol), (p, w)) in [("left", tol_x), ("top", TOL_HIGHLIGHT), ("right", tol_x.max(TOL_HIGHLIGHT_END)), ("bottom", TOL_HIGHLIGHT)].iter().zip(rect.iter().zip(expected)) {
            assert!((p - w).abs() <= *tol, "highlight {side}: product {p:.2}, Word {w:.2} ({rect:?} against {expected:?})");
        }
    }
    let Some(scene) = product_scene(bytes) else { return };
    let items = &scene.pages[0].primitives;
    let first_highlight = items.iter().position(|p| matches!(p, Primitive::Shape { node_id, .. } if node_id.as_str().ends_with("#highlight")));
    let b001 = items.iter().position(|p| matches!(p, Primitive::Text { text, .. } if text.starts_with("B001")));
    assert!(first_highlight < b001, "the highlight is drawn before the text of its line");
}

/// A highlight covers its run's piece of the line, from the line's glyph top to its glyph bottom (the line's highest and lowest run,
/// with its raise), or the whole line of an exact spacing; the extra space of a multiple or at-least line is not in it (HIL,
/// record 190).
#[test]
fn word_16_highlight_covers_the_line_box_of_its_run() {
    let tnr = [[127.94, 85.80, 194.32, 99.62], [127.94, 92.66, 194.32, 106.58], [127.94, 96.02, 194.32, 120.02], [127.94, 81.96, 194.32, 92.06], [127.94, 106.22, 194.32, 120.02]];
    for ((name, line, rule), rect) in HIL_SPACINGS.into_iter().zip(tnr) {
        eprintln!("hil/tnr12/{name}");
        check_highlights(&hil10(TNR, 12, "HIGH lighted", line, rule), &[rect]);
    }
    // The product sets Calibri 11 pt text 0.14 pt left of Word at x 121.7 and 0.41 pt at x 178.6 (the glyphs, not the highlight).
    check_highlights_x(&hil10(CALIBRI, 11, "HIGH lighted", 240, "auto"), &[[121.70, 85.44, 178.60, 98.90]], 0.45);
    check_highlights(&hil10(MALGUN, 12, "HIGH 가나다", 240, "auto"), &[[133.58, 92.78, 202.84, 113.54]]);
    check_highlights(&hil10(MALGUN, 12, "HIGH 가나다", 480, "exact"), &[[133.58, 96.02, 202.84, 120.02]]);
    check_highlights(&hil10(MALGUN, 12, "HIGH 가나다", 480, "atLeast"), &[[133.58, 99.26, 202.84, 120.02]]);
}

/// HIL variants in TNR 12 pt: `A001`, then a line of runs, then `C001`.
fn hil_line10(runs: &[String]) -> Vec<u8> {
    let body = [hpara10(&[hrun10("A001 above line", TNR, 12, None, "")], 240, "auto"), hpara10(runs, 240, "auto"), hpara10(&[hrun10("C001 below line", TNR, 12, None, "")], 240, "auto")].concat();
    package(&body, TNR, 12)
}

/// A taller run elsewhere on the line, a raised run, a run wrapped over three lines and a run with spaces at both ends: the rectangle
/// is the line's, the raised line's, one per line up to the line's trailing space, and the spaces inside the line (HIL `tall_plain`,
/// `pos6`, `wrap`, `spaces`).
#[test]
fn word_16_highlight_follows_the_line_and_its_pieces() {
    let plain = |t: &str| hrun10(t, TNR, 12, None, "");
    let hi = |t: &str, extra: &str| hrun10(t, TNR, 12, Some("yellow"), extra);
    check_highlights(&hil_line10(&[plain("B001 plain "), hi("HIGH lighted", ""), hrun10(" BIG tall", TNR, 24, None, "")]), &[[127.94, 85.80, 194.32, 113.42]]);
    check_highlights(&hil_line10(&[plain("B001 plain "), hi("HIGH raised", r#"<w:position w:val="12"/>"#), plain(" TAIL end")]), &[[127.94, 85.80, 189.52, 105.62]]);
    let wrapped = format!("HIGH {} LAST", ["wrapped"; 22].join(" "));
    check_highlights(
        &hil_line10(&[plain("B001 plain "), hi(&wrapped, ""), plain(" TAIL end")]),
        &[[127.94, 85.80, 512.64, 99.62], [72.02, 99.62, 512.28, 113.42], [72.02, 113.42, 279.31, 127.22]],
    );
    check_highlights(&hil_line10(&[plain("B001 plain"), hi("   HIGH   ", ""), plain("TAIL end")]), &[[124.94, 85.80, 172.96, 99.62]]);
    // Justified: the widened spaces are in it, the line's trailing space is not (HIL `justify`).
    let justified = format!("HIGH {}", ["justified"; 20].join(" "));
    let body = [
        hpara10(&[plain("A001 above line")], 240, "auto"),
        format!(r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/><w:jc w:val="both"/></w:pPr>{}{}{}</w:p>"#, plain("B001 plain "), hi(&justified, ""), plain(" TAIL end")),
        hpara10(&[plain("C001 below line")], 240, "auto"),
    ]
    .concat();
    check_highlights(&package(&body, TNR, 12), &[[133.22, 85.80, 523.44, 99.62], [72.02, 99.62, 523.44, 113.42], [72.02, 113.42, 153.74, 127.22]]);
}

/// Word's sixteen highlight colours are those of ECMA-376 `ST_HighlightColor` (HIL `colors`).
#[test]
fn word_16_highlight_colours() {
    let word = [
        ("yellow", "#FFFF00"), ("green", "#00FF00"), ("cyan", "#00FFFF"), ("magenta", "#FF00FF"), ("blue", "#0000FF"), ("red", "#FF0000"),
        ("darkBlue", "#00008B"), ("darkCyan", "#008B8B"), ("darkGreen", "#006400"), ("darkMagenta", "#800080"), ("darkRed", "#8B0000"),
        ("darkYellow", "#808000"), ("darkGray", "#A9A9A9"), ("lightGray", "#D3D3D3"), ("black", "#000000"),
    ];
    let body: String = word.iter().enumerate().map(|(k, (name, _))| hpara10(&[hrun10(&format!("K{:03} ", k + 1), TNR, 12, None, ""), hrun10(&format!("COLOR {name}"), TNR, 12, Some(name), "")], 240, "auto")).collect();
    let Some(got) = highlights(&package(&body, TNR, 12)) else { return };
    let fills: Vec<&str> = got.iter().map(|(_, fill)| fill.as_str()).collect();
    assert_eq!(fills, word.iter().map(|(_, hex)| *hex).collect::<Vec<_>>());
}

/// NOTE10: `body` lines `Pnnn` (TNR 12, single) with the space after `after(k)` (twips), the reference of note `id` at the end of
/// `Pnnn` for each `(nnn, id)` of `refs`, and each note `(id, first, count)` of lines `Nfirst..` in TNR 10 (`fam_note10`, `fam_area10`).
fn note10(body: usize, after: impl Fn(usize) -> u32, refs: &[(usize, u32)], notes: &[(u32, usize, usize)]) -> Vec<u8> {
    note10_under(body, after, refs, notes, &separators7(None))
}

/// [`note10`] under the footnote separator notes `separators` (the XML of both).
fn note10_under(body: usize, after: impl Fn(usize) -> u32, refs: &[(usize, u32)], notes: &[(u32, usize, usize)], separators: &str) -> Vec<u8> {
    use crate::composer_clip_tests::{package_with_parts, word_content_type, Part};
    let text: String = (1..=body)
        .map(|k| {
            let reference = refs.iter().find(|(at, _)| *at == k).map(|(_, id)| format!(r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="{id}"/></w:r>"#)).unwrap_or_default();
            let spacing = format!(r#"w:before="0" w:after="{}" w:line="240" w:lineRule="auto""#, after(k));
            paragraph(&spacing, &format!("{}{reference}", run(TNR, 12, &format!("P{k:03} {SAMPLE}"), None)))
        })
        .collect();
    let spacing = r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#;
    let mark = format!(r#"<w:r><w:rPr><w:rFonts w:ascii="{TNR}" w:hAnsi="{TNR}"/><w:sz w:val="20"/><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r>"#);
    let bodies: String = notes
        .iter()
        .map(|&(id, first, count)| {
            let lines: String = (first..first + count).map(|k| paragraph(spacing, &format!("{}{}", if k == first { mark.as_str() } else { "" }, run(TNR, 10, &format!("N{k:03} note {SAMPLE}"), None)))).collect();
            format!(r#"<w:footnote w:id="{id}">{lines}</w:footnote>"#)
        })
        .collect();
    let xml = format!(r#"{XML_HEAD}<w:footnotes {NS5}>{separators}{bodies}</w:footnotes>"#);
    let parts = [Part { name: "word/footnotes.xml", content_type: word_content_type("footnotes"), rel_type: "footnotes", rel_id: "rIdFn", xml }];
    let sect = r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>"#;
    let document = format!("{XML_HEAD}<w:document {NS5}><w:body>{text}{sect}</w:body></w:document>");
    let settings = format!(
        r#"{XML_HEAD}<w:settings {W}><w:footnotePr><w:footnote w:id="-1"/><w:footnote w:id="0"/></w:footnotePr><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#
    );
    package_with_parts(&package("", TNR, 12), &document, &parts, Some(&settings))
}

/// NOTE10 `end`: 10 body lines `Pnnn` (TNR 12, single), the reference of endnote 1 at the end of P001, and the endnote of three lines
/// `N001..N003` in `font` 10 pt, under endnote separators with the space after `after` (twips).
fn end10(font: &str, after: u32) -> Vec<u8> {
    use crate::composer_clip_tests::{package_with_parts, word_content_type, Part};
    let spacing = r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#;
    let reference = r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:endnoteReference w:id="1"/></w:r>"#;
    let text: String = (1..=10).map(|k| paragraph(spacing, &format!("{}{}", run(TNR, 12, &format!("P{k:03} {SAMPLE}"), None), if k == 1 { reference } else { "" }))).collect();
    let mark = format!(r#"<w:r><w:rPr><w:rFonts w:ascii="{TNR}" w:hAnsi="{TNR}"/><w:sz w:val="20"/><w:vertAlign w:val="superscript"/></w:rPr><w:endnoteRef/></w:r>"#);
    let note: String = (1..=3).map(|k| paragraph(spacing, &format!("{}{}", if k == 1 { mark.as_str() } else { "" }, run(font, 10, &format!("N{k:03} note {SAMPLE}"), None)))).collect();
    let sep = format!(r#"<w:pPr><w:spacing w:before="0" w:after="{after}" w:line="240" w:lineRule="auto"/></w:pPr>"#);
    let xml = format!(
        r#"{XML_HEAD}<w:endnotes {NS5}><w:endnote w:type="separator" w:id="-1"><w:p>{sep}<w:r><w:separator/></w:r></w:p></w:endnote><w:endnote w:type="continuationSeparator" w:id="0"><w:p>{sep}<w:r><w:continuationSeparator/></w:r></w:p></w:endnote><w:endnote w:id="1">{note}</w:endnote></w:endnotes>"#
    );
    let parts = [Part { name: "word/endnotes.xml", content_type: word_content_type("endnotes"), rel_type: "endnotes", rel_id: "rIdEn", xml }];
    let sect = r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>"#;
    let document = format!("{XML_HEAD}<w:document {NS5}><w:body>{text}{sect}</w:body></w:document>");
    let settings = format!(
        r#"{XML_HEAD}<w:settings {W}><w:endnotePr><w:endnote w:id="-1"/><w:endnote w:id="0"/></w:endnotePr><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#
    );
    package_with_parts(&package("", TNR, 12), &document, &parts, Some(&settings))
}

/// The middle of the endnote separator rule (pt) and its page, if drawn.
fn endnote_rule(bytes: &[u8]) -> Option<(u32, f64)> {
    let scene = product_scene(bytes)?;
    scene.pages.iter().enumerate().find_map(|(index, page)| {
        page.primitives.iter().find_map(|primitive| match primitive {
            Primitive::Line { node_id, from, .. } if node_id.as_str() == crate::notes::ENDNOTE_SEPARATOR => Some((index as u32 + 1, pt(from.y))),
            _ => None,
        })
    })
}

/// The separator paragraphs' line spacing sets the separator line's height and its rule's place: the rule lies at the line's
/// baseline plus the default font's depth, less 5.46 pt (NOTE10 `sepline`: exact 24 pt, double, exact 6 pt; record 222).
#[test]
fn word_16_separator_line_spacing_sets_the_separator_line() {
    let long = [(1, 1, 60)];
    for (line, rule, rules, n1, end2) in [
        (480, "exact", [(1, 106.88), (2, 727.84)], ("N057", 767.86), ("P047", 704.26)),
        (480, "auto", [(1, 95.24), (2, 716.20)], ("N057", 767.86), ("P047", 704.26)),
        (120, "exact", [(1, 98.96), (2, 742.96)], ("N058", 767.86), ("P049", 731.86)),
    ] {
        let spacing = format!(r#"<w:spacing w:before="0" w:after="0" w:line="{line}" w:lineRule="{rule}"/>"#);
        let separators = format!(
            r#"<w:footnote w:type="separator" w:id="-1"><w:p><w:pPr>{spacing}</w:pPr><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:pPr>{spacing}</w:pPr><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>"#
        );
        let bytes = note10_under(100, |_| 0, &[(1, 1)], &long, &separators);
        check_separators(&bytes, &rules);
        check_absolute(&bytes, n1.0, 1, n1.1, TOL_NOTE);
        check_absolute(&bytes, end2.0, 2, end2.1, TOL_GRID);
    }
}

/// The endnote separator is laid out as a footnote separator: its rule lies 5.46 pt above the bottom of its single line (218.36 pt
/// below P010 at 207.38), and its space after lies above the first endnote line (NOTE10 `end`; record 222).
#[test]
fn word_16_endnote_separator_takes_its_rule_and_space_after() {
    for (font, after, n2) in [(TNR, 0, 244.70), (TNR, 120, 250.70), (MALGUN, 0, 253.94), (MALGUN, 120, 259.94)] {
        let bytes = end10(font, after);
        check_absolute(&bytes, "P010", 1, 207.38, TOL_GRID);
        check_absolute(&bytes, "N002", 1, n2, TOL_NOTE);
        let Some((page, y)) = endnote_rule(&bytes) else { continue };
        assert_eq!(page, 1);
        assert!((y - 218.36).abs() <= TOL_NOTE, "{font} {after}: endnote rule {y:.2}, Word 218.36");
    }
}

/// A page with notes keeps the space after of its last body paragraph above the note area, not that of its reference's paragraph
/// (NOTE10 `area/own_first0`, `own_first20`; record 221).
#[test]
fn word_16_note_area_keeps_the_last_paragraphs_space_after() {
    let first0 = note10(40, |k| if k == 5 { 0 } else { 400 }, &[(5, 1)], &[(1, 1, 3)]);
    check_absolute(&first0, "P019", 1, 671.62, TOL_GRID);
    check_absolute(&first0, "P020", 2, 83.16, TOL_GRID);
    let first20 = note10(80, |k| if k == 5 { 400 } else { 0 }, &[(5, 1)], &[(1, 1, 3)]);
    check_absolute(&first20, "P045", 1, 710.38, TOL_GRID);
    check_absolute(&first20, "P046", 2, 83.16, TOL_GRID);
}

/// A page whose note continues keeps its last body paragraph's space after too, and not the space after of the continued note's
/// reference (NOTE10 `area/cont_a160`, `area/cont_own`, `refafter/a160`, `refafter/a400`; record 221; before, step 7 (c) added the
/// reference's).
#[test]
fn word_16_continued_note_page_keeps_the_last_paragraphs_space_after() {
    let long = [(1, 1, 60)];
    let all8 = note10(100, |_| 160, &[(1, 1)], &long);
    check_absolute(&all8, "P030", 2, 693.58, TOL_GRID);
    check_absolute(&all8, "P031", 3, 83.16, TOL_GRID);
    check_absolute(&all8, "N060", 2, 767.86, TOL_NOTE);
    let own = note10(100, |k| if k == 10 { 0 } else { 400 }, &[(1, 1), (10, 2)], &[(1, 1, 60), (2, 61, 2)]);
    check_absolute(&own, "P019", 2, 637.87, TOL_GRID);
    check_absolute(&own, "P020", 3, 83.16, TOL_GRID);
    check_absolute(&own, "N062", 2, 767.86, TOL_NOTE);
    for (after, last, y) in [(160, "P048", 718.06), (400, "P047", 704.26)] {
        let reference = note10(100, |k| if k == 1 { after } else { 0 }, &[(1, 1)], &long);
        check_absolute(&reference, last, 2, y, TOL_GRID);
    }
}

// ---------------------------------------------------------------- measurement helper (not a check)

/// Measurement-only helper, not a check: lays out every `*.docx` of the directory `DLT_LM_DIR` (written by
/// tests/word-oracle/layout_model_cases.py) and writes one line `{"id","lines":[[token,page,baseline]...]}` per document to
/// `DLT_LM_OUT`. A token is the first word of a text primitive when it looks like the script's marks (`[A-Z][A-Z0-9]{2,11}`), the
/// baseline is the primitive's origin (pt from the page top). Run with `cargo test -p designllm-docx --lib -- --ignored
/// product_layout_lines`; compare with `tests/word-oracle/layout_model_compare.py`.
#[test]
#[ignore = "measurement helper; writes DLT_LM_OUT"]
fn product_layout_lines() {
    let (Some(dir), Some(out)) = (std::env::var_os("DLT_LM_DIR"), std::env::var_os("DLT_LM_OUT")) else { return };
    // DLT_LM_X: every text piece as [first word, page, baseline y, x] (the tab study, docs/office/word-tab-model.md), not the marked
    // tokens alone.
    let with_x = std::env::var_os("DLT_LM_X").is_some();
    // DLT_LM_CHARS: every grapheme of every text piece as [grapheme, page, baseline y, x, PostScript name of its face] (the kerning
    // study, docs/office/word-kern-model.md; the font study, docs/office/word-font-model.md).
    let with_chars = std::env::var_os("DLT_LM_CHARS").is_some();
    let product = Product::new();
    let mut names: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "docx")).collect();
    names.sort();
    let mut text = String::new();
    for path in names {
        let id = path.file_stem().unwrap().to_string_lossy().into_owned();
        let bytes = std::fs::read(&path).unwrap();
        let assets = Assets::default();
        let artifact = product.open(&bytes, &assets).unwrap();
        let scene = product.layout(&artifact, &assets).unwrap();
        let mut lines = Vec::new();
        for (index, page) in scene.pages.iter().enumerate() {
            for primitive in &page.primitives {
                if let Primitive::Line { node_id, from, .. } = primitive {
                    if node_id.as_str().starts_with("footnote-separator") || node_id.as_str() == crate::notes::ENDNOTE_SEPARATOR {
                        lines.push(serde_json::json!(["RULE", index + 1, pt(from.y)]));
                    }
                }
                if let Primitive::Text { text, origin, shaped, .. } = primitive {
                    if with_chars {
                        let starts: Vec<usize> = grapheme_starts(text);
                        for (k, start) in starts.iter().enumerate() {
                            let end = starts.get(k + 1).copied().unwrap_or(text.len());
                            let x = origin.x + shaped.caret_x.get(k).copied().unwrap_or(0);
                            // The PostScript name of the face that draws the grapheme (the font study, docs/office/word-font-model.md).
                            let font = shaped.glyphs.iter().find(|g| g.grapheme_start as usize == k).and_then(|g| shaped.fonts_used.iter().find(|f| f.key == g.font_key)).map_or("", |f| f.postscript_name.as_str());
                            lines.push(serde_json::json!([&text[*start..end], index + 1, pt(origin.y), pt(x), font]));
                        }
                        continue;
                    }
                    let Some(word) = text.split_whitespace().next() else { continue };
                    if with_x {
                        lines.push(serde_json::json!([word, index + 1, pt(origin.y), pt(origin.x)]));
                        continue;
                    }
                    let mut chars = word.chars();
                    let marked = (3..=12).contains(&word.len())
                        && chars.next().is_some_and(|c| c.is_ascii_uppercase())
                        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
                    if marked {
                        lines.push(serde_json::json!([word, index + 1, pt(origin.y)]));
                    }
                }
            }
        }
        text.push_str(&serde_json::json!({"id": id, "pages": scene.pages.len(), "lines": lines}).to_string());
        text.push('\n');
    }
    std::fs::write(out, text).unwrap();
}

// ---------------------------------------------------------------- kerning and ligatures (docs/office/word-kern-model.md, round 12)

/// kern_cases.py's test lines: kerned pairs, digits and spaces before capitals, letters without pairs, ligatures, Hangul.
const PAIRS12: &str = "AV AW AY Av Aw Ay LT LV LY P. PA T, T. Ta Te To Ty V, V. VA Va Ve Vo W. WA Wa We Y. YA Ya Yo";
const SPACES12: &str = "1 A 1 T 1 V 1 W 1 Y 11 77 r. y. f, ff";
const PLAIN12: &str = "mnmn ilil HOHO xyz";
const LIGS12: &str = "fi fl ff ffi ffl office afflict Th st ct";
const KO12: &str = "가나다 한국어 AV To 가A 다V";
/// Word places glyphs up to 0.42 pt off the font's advances (Arial 12 pt `W` +0.30 to +0.42), kerned or not; across these lines
/// the start of a word stays within 0.35 pt of the font's advances and `kern` table pairs (word-kern-model.md §4.2).
const TOL_KERN: f64 = 0.35;

/// kern_cases.py `FACES`.
fn face12(face: &str) -> &'static str {
    match face {
        "tnr" => TNR,
        "cal" => CALIBRI,
        "ari" => "Arial",
        "cam" => "Cambria",
        "mal" => "Malgun Gothic",
        "geo" => "Georgia",
        _ => panic!("no face {face}"),
    }
}

/// A run of `text` (kern_cases.py `r`): `face` at `half_size` half-points, `w:kern` `kern`, `w14:ligatures` `lig`.
fn r12(text: &str, face: &str, half_size: u32, kern: Option<u32>, lig: Option<&str>) -> String {
    let f = face12(face);
    let kern = kern.map(|k| format!(r#"<w:kern w:val="{k}"/>"#)).unwrap_or_default();
    let lig = lig.map(|l| format!(r#"<w14:ligatures xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" w14:val="{l}"/>"#)).unwrap_or_default();
    format!(r#"<w:r><w:rPr><w:rFonts w:ascii="{f}" w:hAnsi="{f}" w:eastAsia="{f}" w:cs="{f}"/>{kern}<w:sz w:val="{half_size}"/><w:szCs w:val="{half_size}"/>{lig}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

/// The package of a kerning case: `B001 before`, `test`, `AFTER line` (tab_doc11), the styles `styles` added and `w:kern`
/// `default_kern` in the document defaults' `w:rPr`.
fn kern_doc12(test: &str, styles: &str, default_kern: Option<u32>) -> Vec<u8> {
    let bytes = tab_doc11(test, styles, "", None);
    let Some(kern) = default_kern else { return bytes };
    let mut package = Package::open(&bytes).unwrap();
    let style_xml = String::from_utf8(package.part("word/styles.xml").unwrap().to_vec()).unwrap();
    let style_xml = style_xml.replacen("<w:rPrDefault><w:rPr>", &format!(r#"<w:rPrDefault><w:rPr><w:kern w:val="{kern}"/>"#), 1);
    package.set_part("word/styles.xml", style_xml.into_bytes()).unwrap();
    package.encode().unwrap()
}

/// The document of `kern/<id>` of kern_cases.py (the families `none`, `k2`, `thr`, `inh`, `ko`, `lig`, `sp` and `jc`).
fn kern_case12(id: &str) -> Vec<u8> {
    let para = |body: String| p11(&body, &[], &[], None, None);
    let texts = |face: &str, half_size: u32, kern: Option<u32>| -> String { [PAIRS12, SPACES12, PLAIN12].iter().map(|t| para(r12(t, face, half_size, kern, None))).collect() };
    let (family, name) = id.split_once('/').unwrap();
    let plain = |test: String| kern_doc12(&test, "", None);
    match family {
        "none" | "k2" => {
            let kern = (family == "k2").then_some(2);
            let face = &name[..3];
            match &name[3..] {
                "12" => plain(texts(face, 24, kern)),
                "36" => plain(para(r12(&PAIRS12[..23], face, 72, kern, None))),
                other => panic!("no size {other}"),
            }
        }
        "thr" => {
            let (kern, half_size) = match name { "k24_s12" => (24, 24), "k25_s12" => (25, 24), "k24_s11.5" => (24, 23), "k24_s11" => (24, 22), "k22_s11" => (22, 22), _ => panic!("{id}") };
            plain(para(r12(PAIRS12, "tnr", half_size, Some(kern), None)))
        }
        "inh" => match name {
            "default2" => kern_doc12(&para(r12(PAIRS12, "tnr", 24, None, None)), "", Some(2)),
            "default2_off0" => kern_doc12(&para(r12(PAIRS12, "tnr", 24, Some(0), None)), "", Some(2)),
            "charstyle" => {
                let style = r#"<w:style w:type="character" w:customStyle="1" w:styleId="K"><w:name w:val="K"/><w:rPr><w:kern w:val="2"/></w:rPr></w:style>"#;
                let run = r12(PAIRS12, "tnr", 24, None, None).replacen("<w:rPr>", r#"<w:rPr><w:rStyle w:val="K"/>"#, 1);
                kern_doc12(&para(run), style, None)
            }
            _ => panic!("{id}"),
        },
        "ko" => {
            let kern = (name == "mal12_2").then_some(2);
            plain(para(r12(KO12, "mal", 24, kern, None)) + &para(r12(PAIRS12, "mal", 24, kern, None)))
        }
        "lig" => {
            let (face, rest) = name.split_once('_').unwrap();
            let (lig, kern) = match rest { "None" => (None, None), "standard_k2" => (Some("standard"), Some(2)), other => (Some(other), None) };
            plain(para(r12(LIGS12, face, 24, kern, lig)))
        }
        "sp" => {
            // kern_cases.py `fam_spacing`: `w:spacing` 20 or −10 twips, with `w:kern` 2 or without.
            let (spacing, kern) = match name.split_once('_') { Some((spacing, "none")) => (spacing, None), _ => (name, Some(2)) };
            let run = r12(PAIRS12, "tnr", 24, kern, None).replacen("<w:sz ", &format!(r#"<w:spacing w:val="{spacing}"/><w:sz "#), 1);
            plain(para(run))
        }
        "jc" => plain(p11(&r12(&format!("{PAIRS12} ").repeat(3), "tnr", 24, Some(2), None), &[], &[], Some("both"), None)),
        _ => panic!("no kern family {family}"),
    }
}

/// Compares the words of `kern/<id>` after the word `after` (`before` of `B001 before`) with Word's (the x of each word's first
/// character and its baseline), in order, within [`TOL_KERN`].
fn check_kern_case(id: &str, expected: &[(&str, f64, f64)], after: &str) {
    let Some(words) = join_words(&kern_case12(id)) else { return };
    let mut sorted = words;
    sorted.sort_by(|a, b| (a.page, a.y, a.x0).partial_cmp(&(b.page, b.y, b.x0)).unwrap());
    let mut from = sorted.iter().position(|w| w.word == after).unwrap_or_else(|| panic!("kern/{id}: no {after}")) + 1;
    for &(word, x, y) in expected {
        let k = sorted[from..].iter().position(|w| w.word == word).map(|k| from + k).unwrap_or_else(|| panic!("kern/{id}: the product draws no {word} after the words {:?}", &sorted[from..].iter().map(|w| &w.word).collect::<Vec<_>>()));
        let got = &sorted[k];
        assert!((got.x0 - x).abs() <= TOL_KERN && (got.y - y).abs() <= TOL_KERN, "kern/{id} {word}: product ({:.2}, {:.2}) pt, Word ({x:.2}, {y:.2}) pt", got.x0, got.y);
        from = k + 1;
    }
}

/// Word 16's kerning and ligatures (word-kern-model.md §4.1-§4.3, §4.6, §4.7; word-kern-model.jsonl, the x of each word's first
/// character and its baseline): no kerning without `w:kern`; with it, the pairs of the font's legacy `kern` table from the size it
/// names on (Georgia, GPOS only, is not kerned), inherited from the document defaults and a character style and turned off by 0; the
/// Latin pairs of Malgun Gothic (the `ko` rows leave out the Hangul line: its Latin words follow Word's East Asian-Latin spacing,
/// `w:autoSpaceDE`, which §7 leaves out); the ligatures `w14:ligatures` names and none without it. The words wrap where Word's do.
#[test]
fn word_16_kerning_and_ligatures_follow_w_kern_and_w14_ligatures() {
    let cases: &[(&str, &[(&str, f64, f64)])] = &[
        ("none/tnr12", &[("AV", 72.02, 105.02), ("AW", 92.30, 105.02), ("AY", 115.33, 105.02), ("Av", 135.61, 105.02), ("Aw", 153.28, 105.02), ("Ay", 173.56, 105.02), ("LT", 191.27, 105.02), ("LV", 208.90, 105.02), ("LY", 227.96, 105.02), ("P.", 246.83, 105.02), ("PA", 259.50, 105.02), ("T,", 277.90, 105.02), ("T.", 291.19, 105.02), ("Ta", 304.52, 105.02), ("Te", 320.22, 105.02), ("To", 335.82, 105.02), ("Ty", 352.15, 105.02), ("V,", 368.45, 105.02), ("V.", 383.20, 105.02), ("VA", 397.86, 105.02), ("Va", 418.14, 105.02), ("Ve", 435.25, 105.02), ("Vo", 452.17, 105.02), ("W.", 469.84, 105.02), ("WA", 487.20, 105.02), ("Wa", 72.02, 118.82), ("We", 91.69, 118.82), ("Y.", 111.36, 118.82), ("YA", 126.02, 118.82), ("Ya", 146.30, 118.82), ("Yo", 163.20, 118.82), ("1", 72.02, 132.62), ("A", 81.02, 132.62), ("1", 92.69, 132.62), ("T", 101.69, 132.62), ("1", 111.98, 132.62), ("V", 120.98, 132.62), ("1", 132.65, 132.62), ("W", 141.65, 132.62), ("1", 156.01, 132.62), ("Y", 165.01, 132.62), ("11", 176.68, 132.62), ("77", 191.68, 132.62), ("r.", 206.68, 132.62), ("y.", 216.72, 132.62), ("f,", 228.59, 132.62), ("ff", 238.58, 132.62), ("mnmn", 72.02, 146.42), ("ilil", 105.73, 146.42), ("HOHO", 122.15, 146.42), ("xyz", 159.71, 146.42), ("AFTER", 72.02, 160.22)]),
        ("k2/tnr12", &[("AV", 72.02, 105.02), ("AW", 89.78, 105.02), ("AY", 111.02, 105.02), ("Av", 129.14, 105.02), ("Aw", 145.22, 105.02), ("Ay", 163.81, 105.02), ("LT", 180.48, 105.02), ("LV", 196.91, 105.02), ("LY", 214.42, 105.02), ("P.", 231.70, 105.02), ("PA", 243.10, 105.02), ("T,", 259.42, 105.02), ("T.", 271.66, 105.02), ("Ta", 283.90, 105.02), ("Te", 298.42, 105.02), ("To", 313.18, 105.02), ("Ty", 328.42, 105.02), ("V,", 343.66, 105.02), ("V.", 356.50, 105.02), ("VA", 369.44, 105.02), ("Va", 387.32, 105.02), ("Ve", 402.79, 105.02), ("Vo", 418.27, 105.02), ("W.", 434.23, 105.02), ("WA", 450.31, 105.02), ("Wa", 471.07, 105.02), ("We", 489.55, 105.02), ("Y.", 507.79, 105.02), ("YA", 72.02, 118.82), ("Ya", 89.78, 118.82), ("Yo", 105.14, 118.82), ("1", 72.02, 132.62), ("A", 80.30, 132.62), ("1", 91.22, 132.62), ("T", 100.10, 132.62), ("1", 110.18, 132.62), ("V", 118.94, 132.62), ("1", 130.34, 132.62), ("W", 139.10, 132.62), ("1", 153.26, 132.62), ("Y", 161.90, 132.62), ("11", 173.06, 132.62), ("77", 187.58, 132.62), ("r.", 202.69, 132.62), ("y.", 212.04, 132.62), ("f,", 223.19, 132.62), ("ff", 233.18, 132.62), ("mnmn", 72.02, 146.42), ("ilil", 105.73, 146.42), ("HOHO", 122.15, 146.42), ("xyz", 159.71, 146.42), ("AFTER", 72.02, 160.22)]),
        ("none/cal12", &[("AV", 72.02, 105.26), ("AW", 88.56, 105.26), ("AY", 108.95, 105.26), ("Av", 124.42, 105.26), ("Aw", 139.42, 105.26), ("Ay", 157.64, 105.26), ("LT", 172.74, 105.26), ("LV", 186.42, 105.26), ("LY", 200.92, 105.26), ("P.", 214.46, 105.26), ("PA", 226.45, 105.26), ("T,", 242.28, 105.26), ("T.", 253.79, 105.26), ("Ta", 265.42, 105.26), ("Te", 279.68, 105.26), ("To", 294.19, 105.26), ("Ty", 309.06, 105.26), ("V,", 323.09, 105.26), ("V.", 335.66, 105.26), ("VA", 348.13, 105.26), ("Va", 364.56, 105.26), ("Ve", 379.90, 105.26), ("Vo", 395.36, 105.26), ("W.", 411.18, 105.26), ("WA", 427.50, 105.26), ("Wa", 447.89, 105.26), ("We", 467.08, 105.26), ("Y.", 486.38, 105.26), ("YA", 498.01, 105.26), ("Ya", 72.02, 119.90), ("Yo", 86.40, 119.90), ("1", 72.02, 134.54), ("A", 80.89, 134.54), ("1", 90.49, 134.54), ("T", 99.36, 134.54), ("1", 107.87, 134.54), ("V", 116.63, 134.54), ("1", 126.20, 134.54), ("W", 134.95, 134.54), ("1", 148.38, 134.54), ("Y", 157.13, 134.54), ("11", 165.65, 134.54), ("77", 180.52, 134.54), ("r.", 195.38, 134.54), ("y.", 205.33, 134.54), ("f,", 216.48, 134.54), ("ff", 225.83, 134.54), ("mnmn", 72.02, 149.18), ("ilil", 106.56, 149.18), ("HOHO", 120.35, 149.18), ("xyz", 153.80, 149.18), ("AFTER", 72.02, 163.58)]),
        ("k2/cal12", &[("AV", 72.02, 105.26), ("AW", 88.08, 105.26), ("AY", 107.87, 105.26), ("Av", 122.50, 105.26), ("Aw", 137.35, 105.26), ("Ay", 155.59, 105.26), ("LT", 170.46, 105.26), ("LV", 183.18, 105.26), ("LY", 196.73, 105.26), ("P.", 209.44, 105.26), ("PA", 219.76, 105.26), ("T,", 234.74, 105.26), ("T.", 245.05, 105.26), ("Ta", 255.47, 105.26), ("Te", 268.81, 105.26), ("To", 282.36, 105.26), ("Ty", 296.15, 105.26), ("V,", 309.58, 105.26), ("V.", 321.10, 105.26), ("VA", 332.47, 105.26), ("Va", 348.44, 105.26), ("Ve", 362.95, 105.26), ("Vo", 377.82, 105.26), ("W.", 393.17, 105.26), ("WA", 408.38, 105.26), ("Wa", 428.09, 105.26), ("We", 446.92, 105.26), ("Y.", 465.86, 105.26), ("YA", 475.94, 105.26), ("Ya", 490.57, 105.26), ("Yo", 504.01, 105.26), ("1", 72.02, 119.90), ("A", 80.89, 119.90), ("1", 90.49, 119.90), ("T", 99.36, 119.90), ("1", 107.87, 119.90), ("V", 116.63, 119.90), ("1", 126.20, 119.90), ("W", 134.95, 119.90), ("1", 148.38, 119.90), ("Y", 157.13, 119.90), ("11", 165.65, 119.90), ("77", 180.52, 119.90), ("r.", 195.38, 119.90), ("y.", 204.12, 119.90), ("f,", 214.44, 119.90), ("ff", 223.10, 119.90), ("mnmn", 72.02, 134.54), ("ilil", 106.56, 134.54), ("HOHO", 120.35, 134.54), ("xyz", 153.80, 134.54), ("AFTER", 72.02, 148.94)]),
        ("none/ari12", &[("AV", 72.02, 105.14), ("AW", 91.42, 105.14), ("AY", 114.11, 105.14), ("Av", 133.39, 105.14), ("Aw", 150.66, 105.14), ("Ay", 170.57, 105.14), ("LT", 187.84, 105.14), ("LV", 205.36, 105.14), ("LY", 223.43, 105.14), ("P.", 241.42, 105.14), ("PA", 256.04, 105.14), ("T,", 275.36, 105.14), ("T.", 289.28, 105.14), ("Ta", 303.31, 105.14), ("Te", 320.68, 105.14), ("To", 337.97, 105.14), ("Ty", 355.34, 105.14), ("V,", 371.99, 105.14), ("V.", 386.75, 105.14), ("VA", 401.38, 105.14), ("Va", 420.66, 105.14), ("Ve", 438.66, 105.14), ("Vo", 456.73, 105.14), ("W.", 474.50, 105.14), ("WA", 492.49, 105.14), ("Wa", 72.02, 118.94), ("We", 93.25, 118.94), ("Y.", 114.82, 118.94), ("YA", 129.47, 118.94), ("Ya", 148.75, 118.94), ("Yo", 166.74, 118.94), ("1", 72.02, 132.74), ("A", 82.07, 132.74), ("1", 93.46, 132.74), ("T", 103.32, 132.74), ("1", 114.08, 132.74), ("V", 124.06, 132.74), ("1", 135.42, 132.74), ("W", 145.16, 132.74), ("1", 160.15, 132.74), ("Y", 170.09, 132.74), ("11", 181.37, 132.74), ("77", 198.04, 132.74), ("r.", 214.81, 132.74), ("y.", 225.48, 132.74), ("f,", 238.00, 132.74), ("ff", 248.06, 132.74), ("mnmn", 72.02, 146.54), ("ilil", 108.80, 146.54), ("HOHO", 122.75, 146.54), ("xyz", 162.08, 146.54), ("AFTER", 72.02, 160.22)]),
        ("k2/ari12", &[("AV", 72.02, 105.14), ("AW", 89.89, 105.14), ("AY", 111.48, 105.14), ("Av", 129.00, 105.14), ("Aw", 145.32, 105.14), ("Ay", 164.40, 105.14), ("LT", 181.54, 105.14), ("LV", 197.86, 105.14), ("LY", 215.02, 105.14), ("P.", 231.94, 105.14), ("PA", 245.04, 105.14), ("T,", 262.56, 105.14), ("T.", 275.04, 105.14), ("Ta", 287.52, 105.14), ("Te", 303.23, 105.14), ("To", 319.07, 105.14), ("Ty", 334.90, 105.14), ("V,", 350.83, 105.14), ("V.", 364.52, 105.14), ("VA", 377.96, 105.14), ("Va", 395.82, 105.14), ("Ve", 412.97, 105.14), ("Vo", 430.36, 105.14), ("W.", 447.41, 105.14), ("WA", 464.81, 105.14), ("Wa", 486.29, 105.14), ("We", 72.02, 118.94), ("Y.", 93.13, 118.94), ("YA", 105.97, 118.94), ("Ya", 123.49, 118.94), ("Yo", 140.40, 118.94), ("1", 72.02, 132.74), ("A", 81.37, 132.74), ("1", 92.03, 132.74), ("T", 101.88, 132.74), ("1", 112.32, 132.74), ("V", 122.36, 132.74), ("1", 133.64, 132.74), ("W", 143.38, 132.74), ("1", 158.36, 132.74), ("Y", 168.19, 132.74), ("11", 179.11, 132.74), ("77", 194.93, 132.74), ("r.", 211.70, 132.74), ("y.", 221.68, 132.74), ("f,", 233.32, 132.74), ("ff", 243.38, 132.74), ("mnmn", 72.02, 146.54), ("ilil", 108.80, 146.54), ("HOHO", 122.75, 146.54), ("xyz", 162.08, 146.54), ("AFTER", 72.02, 160.22)]),
        ("none/cam12", &[("AV", 72.02, 105.26), ("AW", 89.30, 105.26), ("AY", 110.44, 105.26), ("Av", 127.45, 105.26), ("Aw", 143.64, 105.26), ("Ay", 162.96, 105.26), ("LT", 179.15, 105.26), ("LV", 195.44, 105.26), ("LY", 211.75, 105.26), ("P.", 227.70, 105.26), ("PA", 239.69, 105.26), ("T,", 256.62, 105.26), ("T.", 268.84, 105.26), ("Ta", 281.05, 105.26), ("Te", 296.66, 105.26), ("To", 312.16, 105.26), ("Ty", 328.24, 105.26), ("V,", 343.96, 105.26), ("V.", 356.30, 105.26), ("VA", 368.65, 105.26), ("Va", 386.04, 105.26), ("Ve", 401.74, 105.26), ("Vo", 417.48, 105.26), ("W.", 433.79, 105.26), ("WA", 449.98, 105.26), ("Wa", 471.10, 105.26), ("We", 490.64, 105.26), ("Y.", 510.19, 105.26), ("YA", 72.02, 119.30), ("Ya", 88.94, 119.30), ("Yo", 104.28, 119.30), ("1", 72.02, 133.34), ("A", 81.26, 133.34), ("1", 91.34, 133.34), ("T", 100.58, 133.34), ("1", 110.41, 133.34), ("V", 119.65, 133.34), ("1", 129.60, 133.34), ("W", 138.84, 133.34), ("1", 152.53, 133.34), ("Y", 161.76, 133.34), ("11", 171.35, 133.34), ("77", 187.19, 133.34), ("r.", 203.14, 133.34), ("y.", 213.20, 133.34), ("f,", 224.35, 133.34), ("ff", 233.10, 133.34), ("mnmn", 72.02, 147.38), ("ilil", 108.02, 147.38), ("HOHO", 123.84, 147.38), ("xyz", 158.69, 147.38), ("AFTER", 72.02, 161.30)]),
        ("k2/cam12", &[("AV", 72.02, 105.26), ("AW", 88.58, 105.26), ("AY", 109.24, 105.26), ("Av", 125.30, 105.26), ("Aw", 141.02, 105.26), ("Ay", 160.09, 105.26), ("LT", 175.69, 105.26), ("LV", 190.80, 105.26), ("LY", 206.16, 105.26), ("P.", 220.92, 105.26), ("PA", 231.35, 105.26), ("T,", 247.43, 105.26), ("T.", 258.34, 105.26), ("Ta", 269.12, 105.26), ("Te", 283.74, 105.26), ("To", 298.38, 105.26), ("Ty", 313.54, 105.26), ("V,", 329.00, 105.26), ("V.", 340.15, 105.26), ("VA", 351.30, 105.26), ("Va", 367.62, 105.26), ("Ve", 382.60, 105.26), ("Vo", 397.48, 105.26), ("W.", 412.87, 105.26), ("WA", 427.96, 105.26), ("Wa", 448.24, 105.26), ("We", 467.29, 105.26), ("Y.", 486.13, 105.26), ("YA", 496.94, 105.26), ("Ya", 72.02, 119.30), ("Yo", 86.52, 119.30), ("1", 72.02, 133.34), ("A", 81.26, 133.34), ("1", 91.34, 133.34), ("T", 100.58, 133.34), ("1", 110.41, 133.34), ("V", 119.65, 133.34), ("1", 129.60, 133.34), ("W", 138.84, 133.34), ("1", 152.53, 133.34), ("Y", 161.76, 133.34), ("11", 171.35, 133.34), ("77", 187.19, 133.34), ("r.", 203.14, 133.34), ("y.", 212.00, 133.34), ("f,", 222.19, 133.34), ("ff", 230.94, 133.34), ("mnmn", 72.02, 147.38), ("ilil", 108.02, 147.38), ("HOHO", 123.84, 147.38), ("xyz", 158.69, 147.38), ("AFTER", 72.02, 161.30)]),
        ("none/geo12", &[("AV", 72.02, 104.78), ("AW", 90.97, 104.78), ("AY", 113.66, 104.78), ("Av", 132.01, 104.78), ("Aw", 148.92, 104.78), ("Ay", 168.71, 104.78), ("LT", 185.52, 104.78), ("LV", 203.04, 104.78), ("LY", 221.16, 104.78), ("P.", 238.67, 104.78), ("PA", 252.12, 104.78), ("T,", 270.35, 104.78), ("T.", 283.91, 104.78), ("Ta", 297.47, 104.78), ("Te", 313.88, 104.78), ("To", 330.00, 104.78), ("Ty", 346.79, 104.78), ("V,", 362.96, 104.78), ("V.", 377.12, 104.78), ("VA", 391.26, 104.78), ("Va", 410.24, 104.78), ("Ve", 427.15, 104.78), ("Vo", 443.84, 104.78), ("W.", 461.21, 104.78), ("WA", 479.10, 104.78), ("Wa", 501.78, 104.78), ("We", 72.02, 118.46), ("Y.", 92.42, 118.46), ("YA", 105.97, 118.46), ("Ya", 124.33, 118.46), ("Yo", 140.63, 118.46), ("1", 72.02, 132.14), ("A", 80.08, 132.14), ("1", 90.98, 132.14), ("T", 99.04, 132.14), ("1", 109.36, 132.14), ("V", 117.41, 132.14), ("1", 128.30, 132.14), ("W", 136.36, 132.14), ("1", 150.96, 132.14), ("Y", 159.01, 132.14), ("11", 169.34, 132.14), ("77", 182.56, 132.14), ("r.", 197.45, 132.14), ("y.", 208.46, 132.14), ("f,", 220.46, 132.14), ("ff", 230.53, 132.14), ("mnmn", 72.02, 145.70), ("ilil", 110.21, 145.70), ("HOHO", 126.97, 145.70), ("xyz", 167.26, 145.70), ("AFTER", 72.02, 159.50)]),
        ("k2/geo12", &[("AV", 72.02, 104.78), ("AW", 90.97, 104.78), ("AY", 113.66, 104.78), ("Av", 132.01, 104.78), ("Aw", 148.92, 104.78), ("Ay", 168.71, 104.78), ("LT", 185.52, 104.78), ("LV", 203.04, 104.78), ("LY", 221.16, 104.78), ("P.", 238.67, 104.78), ("PA", 252.12, 104.78), ("T,", 270.35, 104.78), ("T.", 283.91, 104.78), ("Ta", 297.47, 104.78), ("Te", 313.88, 104.78), ("To", 330.00, 104.78), ("Ty", 346.79, 104.78), ("V,", 362.96, 104.78), ("V.", 377.12, 104.78), ("VA", 391.26, 104.78), ("Va", 410.24, 104.78), ("Ve", 427.15, 104.78), ("Vo", 443.84, 104.78), ("W.", 461.21, 104.78), ("WA", 479.10, 104.78), ("Wa", 501.78, 104.78), ("We", 72.02, 118.46), ("Y.", 92.42, 118.46), ("YA", 105.97, 118.46), ("Ya", 124.33, 118.46), ("Yo", 140.63, 118.46), ("1", 72.02, 132.14), ("A", 80.08, 132.14), ("1", 90.98, 132.14), ("T", 99.04, 132.14), ("1", 109.36, 132.14), ("V", 117.41, 132.14), ("1", 128.30, 132.14), ("W", 136.36, 132.14), ("1", 150.96, 132.14), ("Y", 159.01, 132.14), ("11", 169.34, 132.14), ("77", 182.56, 132.14), ("r.", 197.45, 132.14), ("y.", 208.46, 132.14), ("f,", 220.46, 132.14), ("ff", 230.53, 132.14), ("mnmn", 72.02, 145.70), ("ilil", 110.21, 145.70), ("HOHO", 126.97, 145.70), ("xyz", 167.26, 145.70), ("AFTER", 72.02, 159.50)]),
        ("k2/tnr36", &[("AV", 72.02, 127.46), ("AW", 125.77, 127.46), ("AY", 189.24, 127.46), ("Av", 243.60, 127.46), ("Aw", 291.95, 127.46), ("Ay", 347.64, 127.46), ("LT", 397.32, 127.46), ("LV", 446.28, 127.46), ("AFTER", 72.02, 146.42)]),
        ("none/tnr36", &[("AV", 72.02, 127.46), ("AW", 133.01, 127.46), ("AY", 201.95, 127.46), ("Av", 262.93, 127.46), ("Aw", 315.92, 127.46), ("Ay", 376.91, 127.46), ("LT", 429.90, 127.46), ("LV", 72.02, 168.86), ("AFTER", 72.02, 187.82)]),
        ("k2/cal36", &[("AV", 72.02, 128.18), ("AW", 119.90, 128.18), ("AY", 179.52, 128.18), ("Av", 223.33, 128.18), ("Aw", 267.90, 128.18), ("Ay", 322.62, 128.18), ("LT", 367.19, 128.18), ("LV", 405.38, 128.18), ("AFTER", 72.02, 148.94)]),
        ("none/cal36", &[("AV", 72.02, 128.18), ("AW", 121.42, 128.18), ("AY", 182.44, 128.18), ("Av", 228.95, 128.18), ("Aw", 274.27, 128.18), ("Ay", 328.81, 128.18), ("LT", 374.10, 128.18), ("LV", 414.89, 128.18), ("AFTER", 72.02, 148.94)]),
        ("thr/k24_s12", &[("AV", 72.02, 105.02), ("AW", 89.78, 105.02), ("AY", 111.02, 105.02), ("Av", 129.14, 105.02), ("Aw", 145.22, 105.02), ("Ay", 163.81, 105.02), ("LT", 180.48, 105.02), ("LV", 196.91, 105.02), ("LY", 214.42, 105.02), ("P.", 231.70, 105.02), ("PA", 243.10, 105.02), ("T,", 259.42, 105.02), ("T.", 271.66, 105.02), ("Ta", 283.90, 105.02), ("Te", 298.42, 105.02), ("To", 313.18, 105.02), ("Ty", 328.42, 105.02), ("V,", 343.66, 105.02), ("V.", 356.50, 105.02), ("VA", 369.44, 105.02), ("Va", 387.32, 105.02), ("Ve", 402.79, 105.02), ("Vo", 418.27, 105.02), ("W.", 434.23, 105.02), ("WA", 450.31, 105.02), ("Wa", 471.07, 105.02), ("We", 489.55, 105.02), ("Y.", 507.79, 105.02), ("YA", 72.02, 118.82), ("Ya", 89.78, 118.82), ("Yo", 105.14, 118.82), ("AFTER", 72.02, 132.62)]),
        ("thr/k25_s12", &[("AV", 72.02, 105.02), ("AW", 92.30, 105.02), ("AY", 115.33, 105.02), ("Av", 135.61, 105.02), ("Aw", 153.28, 105.02), ("Ay", 173.56, 105.02), ("LT", 191.27, 105.02), ("LV", 208.90, 105.02), ("LY", 227.96, 105.02), ("P.", 246.83, 105.02), ("PA", 259.50, 105.02), ("T,", 277.90, 105.02), ("T.", 291.19, 105.02), ("Ta", 304.52, 105.02), ("Te", 320.22, 105.02), ("To", 335.82, 105.02), ("Ty", 352.15, 105.02), ("V,", 368.45, 105.02), ("V.", 383.20, 105.02), ("VA", 397.86, 105.02), ("Va", 418.14, 105.02), ("Ve", 435.25, 105.02), ("Vo", 452.17, 105.02), ("W.", 469.84, 105.02), ("WA", 487.20, 105.02), ("Wa", 72.02, 118.82), ("We", 91.69, 118.82), ("Y.", 111.36, 118.82), ("YA", 126.02, 118.82), ("Ya", 146.30, 118.82), ("Yo", 163.20, 118.82), ("AFTER", 72.02, 132.62)]),
        ("thr/k24_s11.5", &[("AV", 72.02, 104.54), ("AW", 91.47, 104.54), ("AY", 113.42, 104.54), ("Av", 132.97, 104.54), ("Aw", 149.88, 104.54), ("Ay", 169.32, 104.54), ("LT", 186.34, 104.54), ("LV", 203.36, 104.54), ("LY", 221.47, 104.54), ("P.", 239.59, 104.54), ("PA", 251.71, 104.54), ("T,", 269.35, 104.54), ("T.", 282.18, 104.54), ("Ta", 295.02, 104.54), ("Te", 310.00, 104.54), ("To", 325.11, 104.54), ("Ty", 340.70, 104.54), ("V,", 356.18, 104.54), ("V.", 370.22, 104.54), ("VA", 384.26, 104.54), ("Va", 403.81, 104.54), ("Ve", 420.12, 104.54), ("Vo", 436.44, 104.54), ("W.", 453.36, 104.54), ("WA", 469.90, 104.54), ("Wa", 491.97, 104.54), ("We", 72.02, 117.74), ("Y.", 90.73, 117.74), ("YA", 104.78, 117.74), ("Ya", 124.33, 117.74), ("Yo", 140.64, 117.74), ("AFTER", 72.02, 131.42)]),
        ("thr/k24_s11", &[("AV", 72.02, 104.06), ("AW", 90.73, 104.06), ("AY", 111.82, 104.06), ("Av", 130.44, 104.06), ("Aw", 146.51, 104.06), ("Ay", 165.10, 104.06), ("LT", 181.29, 104.06), ("LV", 197.71, 104.06), ("LY", 215.10, 104.06), ("P.", 232.50, 104.06), ("PA", 244.16, 104.06), ("T,", 260.82, 104.06), ("T.", 273.05, 104.06), ("Ta", 285.28, 104.06), ("Te", 299.56, 104.06), ("To", 313.97, 104.06), ("Ty", 328.84, 104.06), ("V,", 343.83, 104.06), ("V.", 357.25, 104.06), ("VA", 370.68, 104.06), ("Va", 389.38, 104.06), ("Ve", 404.96, 104.06), ("Vo", 420.46, 104.06), ("W.", 436.65, 104.06), ("WA", 452.60, 104.06), ("Wa", 473.59, 104.06), ("We", 491.58, 104.06), ("Y.", 509.68, 104.06), ("YA", 72.02, 116.66), ("Ya", 90.61, 116.66), ("Yo", 106.19, 116.66), ("AFTER", 72.02, 130.22)]),
        ("thr/k22_s11", &[("AV", 72.02, 104.06), ("AW", 88.47, 104.06), ("AY", 107.92, 104.06), ("Av", 124.60, 104.06), ("Aw", 139.24, 104.06), ("Ay", 156.27, 104.06), ("LT", 171.38, 104.06), ("LV", 186.51, 104.06), ("LY", 202.72, 104.06), ("P.", 218.68, 104.06), ("PA", 229.00, 104.06), ("T,", 243.99, 104.06), ("T.", 255.14, 104.06), ("Ta", 266.30, 104.06), ("Te", 279.73, 104.06), ("To", 293.05, 104.06), ("Ty", 307.08, 104.06), ("V,", 320.99, 104.06), ("V.", 332.87, 104.06), ("VA", 344.75, 104.06), ("Va", 361.18, 104.06), ("Ve", 375.35, 104.06), ("Vo", 389.51, 104.06), ("W.", 404.15, 104.06), ("WA", 418.79, 104.06), ("Wa", 437.75, 104.06), ("We", 454.79, 104.06), ("Y.", 471.60, 104.06), ("YA", 483.23, 104.06), ("Ya", 499.55, 104.06), ("Yo", 72.02, 116.66), ("AFTER", 72.02, 130.22)]),
        ("inh/default2", &[("AV", 72.02, 105.02), ("AW", 89.78, 105.02), ("AY", 111.02, 105.02), ("Av", 129.14, 105.02), ("Aw", 145.22, 105.02), ("Ay", 163.81, 105.02), ("LT", 180.48, 105.02), ("LV", 196.91, 105.02), ("LY", 214.42, 105.02), ("P.", 231.70, 105.02), ("PA", 243.10, 105.02), ("T,", 259.42, 105.02), ("T.", 271.66, 105.02), ("Ta", 283.90, 105.02), ("Te", 298.42, 105.02), ("To", 313.18, 105.02), ("Ty", 328.42, 105.02), ("V,", 343.66, 105.02), ("V.", 356.50, 105.02), ("VA", 369.44, 105.02), ("Va", 387.32, 105.02), ("Ve", 402.79, 105.02), ("Vo", 418.27, 105.02), ("W.", 434.23, 105.02), ("WA", 450.31, 105.02), ("Wa", 471.07, 105.02), ("We", 489.55, 105.02), ("Y.", 507.79, 105.02), ("YA", 72.02, 118.82), ("Ya", 89.78, 118.82), ("Yo", 105.14, 118.82), ("AFTER", 72.02, 132.62)]),
        ("inh/default2_off0", &[("AV", 72.02, 105.02), ("AW", 92.30, 105.02), ("AY", 115.33, 105.02), ("Av", 135.61, 105.02), ("Aw", 153.28, 105.02), ("Ay", 173.56, 105.02), ("LT", 191.27, 105.02), ("LV", 208.90, 105.02), ("LY", 227.96, 105.02), ("P.", 246.83, 105.02), ("PA", 259.50, 105.02), ("T,", 277.90, 105.02), ("T.", 291.19, 105.02), ("Ta", 304.52, 105.02), ("Te", 320.22, 105.02), ("To", 335.82, 105.02), ("Ty", 352.15, 105.02), ("V,", 368.45, 105.02), ("V.", 383.20, 105.02), ("VA", 397.86, 105.02), ("Va", 418.14, 105.02), ("Ve", 435.25, 105.02), ("Vo", 452.17, 105.02), ("W.", 469.84, 105.02), ("WA", 487.20, 105.02), ("Wa", 72.02, 118.82), ("We", 91.69, 118.82), ("Y.", 111.36, 118.82), ("YA", 126.02, 118.82), ("Ya", 146.30, 118.82), ("Yo", 163.20, 118.82), ("AFTER", 72.02, 132.62)]),
        ("inh/charstyle", &[("AV", 72.02, 105.02), ("AW", 89.78, 105.02), ("AY", 111.02, 105.02), ("Av", 129.14, 105.02), ("Aw", 145.22, 105.02), ("Ay", 163.81, 105.02), ("LT", 180.48, 105.02), ("LV", 196.91, 105.02), ("LY", 214.42, 105.02), ("P.", 231.70, 105.02), ("PA", 243.10, 105.02), ("T,", 259.42, 105.02), ("T.", 271.66, 105.02), ("Ta", 283.90, 105.02), ("Te", 298.42, 105.02), ("To", 313.18, 105.02), ("Ty", 328.42, 105.02), ("V,", 343.66, 105.02), ("V.", 356.50, 105.02), ("VA", 369.44, 105.02), ("Va", 387.32, 105.02), ("Ve", 402.79, 105.02), ("Vo", 418.27, 105.02), ("W.", 434.23, 105.02), ("WA", 450.31, 105.02), ("Wa", 471.07, 105.02), ("We", 489.55, 105.02), ("Y.", 507.79, 105.02), ("YA", 72.02, 118.82), ("Ya", 89.78, 118.82), ("Yo", 105.14, 118.82), ("AFTER", 72.02, 132.62)]),
        ("ko/mal12_None", &[("AV", 72.02, 130.10), ("AW", 91.70, 130.10), ("AY", 115.22, 130.10), ("Av", 134.10, 130.10), ("Aw", 152.06, 130.10), ("Ay", 173.08, 130.10), ("LT", 191.16, 130.10), ("LV", 207.50, 130.10), ("LY", 225.02, 130.10), ("P.", 241.81, 130.10), ("PA", 255.48, 130.10), ("T,", 274.45, 130.10), ("T.", 287.74, 130.10), ("Ta", 300.95, 130.10), ("Te", 317.87, 130.10), ("To", 334.90, 130.10), ("Ty", 352.64, 130.10), ("V,", 369.18, 130.10), ("V.", 383.59, 130.10), ("VA", 398.09, 130.10), ("Va", 417.77, 130.10), ("Ve", 435.88, 130.10), ("Vo", 454.13, 130.10), ("W.", 473.08, 130.10), ("WA", 491.32, 130.10), ("Wa", 72.02, 150.86), ("We", 93.89, 150.86), ("Y.", 115.96, 150.86), ("YA", 129.50, 150.86), ("Ya", 148.44, 150.86), ("Yo", 165.62, 150.86), ("AFTER", 72.02, 167.18)]),
        ("ko/mal12_2", &[("AV", 72.02, 130.10), ("AW", 91.01, 130.10), ("AY", 114.05, 130.10), ("Av", 131.93, 130.10), ("Aw", 149.65, 130.10), ("Ay", 170.56, 130.10), ("LT", 188.32, 130.10), ("LV", 203.92, 130.10), ("LY", 220.72, 130.10), ("P.", 236.68, 130.10), ("PA", 248.30, 130.10), ("T,", 266.29, 130.10), ("T.", 278.66, 130.10), ("Ta", 290.78, 130.10), ("Te", 306.28, 130.10), ("To", 322.10, 130.10), ("Ty", 338.53, 130.10), ("V,", 354.26, 130.10), ("V.", 367.45, 130.10), ("VA", 380.40, 130.10), ("Va", 399.46, 130.10), ("Ve", 416.60, 130.10), ("Vo", 434.02, 130.10), ("W.", 452.12, 130.10), ("WA", 469.62, 130.10), ("Wa", 492.66, 130.10), ("We", 72.02, 150.86), ("Y.", 93.76, 150.86), ("YA", 106.10, 150.86), ("Ya", 123.97, 150.86), ("Yo", 139.96, 150.86), ("AFTER", 72.02, 167.18)]),
        ("lig/cal_None", &[("fi", 72.02, 105.26), ("fl", 81.24, 105.26), ("ff", 90.34, 105.26), ("ffi", 100.28, 105.26), ("ffl", 113.09, 105.26), ("office", 125.90, 105.26), ("afflict", 155.99, 105.26), ("Th", 186.32, 105.26), ("st", 201.18, 105.26), ("ct", 212.57, 105.26), ("AFTER", 72.02, 119.66)]),
        ("lig/cal_none", &[("fi", 72.02, 105.26), ("fl", 81.24, 105.26), ("ff", 90.34, 105.26), ("ffi", 100.28, 105.26), ("ffl", 113.09, 105.26), ("office", 125.90, 105.26), ("afflict", 155.99, 105.26), ("Th", 186.32, 105.26), ("st", 201.18, 105.26), ("ct", 212.57, 105.26), ("AFTER", 72.02, 119.66)]),
        ("lig/cal_standard", &[("fi", 72.02, 105.26), ("fl", 81.13, 105.26), ("ff", 90.24, 105.26), ("ffi", 99.95, 105.26), ("ffl", 112.30, 105.26), ("office", 124.76, 105.26), ("afflict", 154.51, 105.26), ("Th", 184.49, 105.26), ("st", 199.34, 105.26), ("ct", 210.73, 105.26), ("AFTER", 72.02, 119.66)]),
        ("lig/cal_standardContextual", &[("fi", 72.02, 105.26), ("fl", 81.13, 105.26), ("ff", 90.24, 105.26), ("ffi", 99.95, 105.26), ("ffl", 112.30, 105.26), ("office", 124.76, 105.26), ("afflict", 154.51, 105.26), ("Th", 184.49, 105.26), ("st", 199.34, 105.26), ("ct", 210.73, 105.26), ("AFTER", 72.02, 119.66)]),
        ("lig/cal_historical", &[("fi", 72.02, 105.26), ("fl", 81.24, 105.26), ("ff", 90.34, 105.26), ("ffi", 100.28, 105.26), ("ffl", 113.09, 105.26), ("office", 125.90, 105.26), ("afflict", 155.99, 105.26), ("Th", 186.32, 105.26), ("st", 201.18, 105.26), ("ct", 212.57, 105.26), ("AFTER", 72.02, 119.66)]),
        ("lig/cal_all", &[("fi", 72.02, 105.26), ("fl", 81.13, 105.26), ("ff", 90.24, 105.26), ("ffi", 99.95, 105.26), ("ffl", 112.30, 105.26), ("office", 124.76, 105.26), ("afflict", 154.51, 105.26), ("Th", 184.38, 105.26), ("st", 199.24, 105.26), ("ct", 210.50, 105.26), ("AFTER", 72.02, 119.66)]),
        ("lig/cal_standard_k2", &[("fi", 72.02, 105.26), ("fl", 81.13, 105.26), ("ff", 90.24, 105.26), ("ffi", 99.95, 105.26), ("ffl", 112.30, 105.26), ("office", 124.76, 105.26), ("afflict", 154.51, 105.26), ("Th", 184.38, 105.26), ("st", 199.24, 105.26), ("ct", 210.50, 105.26), ("AFTER", 72.02, 119.66)]),
        ("lig/cam_None", &[("fi", 72.02, 105.26), ("fl", 81.64, 105.26), ("ff", 91.12, 105.26), ("ffi", 100.94, 105.26), ("ffl", 114.26, 105.26), ("office", 127.33, 105.26), ("afflict", 158.12, 105.26), ("Th", 189.94, 105.26), ("st", 206.26, 105.26), ("ct", 218.11, 105.26), ("AFTER", 72.02, 119.06)]),
        ("lig/cam_none", &[("fi", 72.02, 105.26), ("fl", 81.64, 105.26), ("ff", 91.12, 105.26), ("ffi", 100.94, 105.26), ("ffl", 114.26, 105.26), ("office", 127.33, 105.26), ("afflict", 158.12, 105.26), ("Th", 189.94, 105.26), ("st", 206.26, 105.26), ("ct", 218.11, 105.26), ("AFTER", 72.02, 119.06)]),
        ("lig/cam_standard", &[("fi", 72.02, 105.26), ("fl", 81.64, 105.26), ("ff", 91.12, 105.26), ("ffi", 100.94, 105.26), ("ffl", 114.26, 105.26), ("office", 127.33, 105.26), ("afflict", 158.12, 105.26), ("Th", 189.94, 105.26), ("st", 206.26, 105.26), ("ct", 218.11, 105.26), ("AFTER", 72.02, 119.06)]),
        ("lig/cam_standardContextual", &[("fi", 72.02, 105.26), ("fl", 81.64, 105.26), ("ff", 91.12, 105.26), ("ffi", 100.94, 105.26), ("ffl", 114.26, 105.26), ("office", 127.33, 105.26), ("afflict", 158.12, 105.26), ("Th", 189.94, 105.26), ("st", 206.26, 105.26), ("ct", 218.11, 105.26), ("AFTER", 72.02, 119.06)]),
        ("lig/cam_historical", &[("fi", 72.02, 105.26), ("fl", 81.64, 105.26), ("ff", 91.12, 105.26), ("ffi", 100.94, 105.26), ("ffl", 114.26, 105.26), ("office", 127.33, 105.26), ("afflict", 158.12, 105.26), ("Th", 189.94, 105.26), ("st", 206.26, 105.26), ("ct", 218.11, 105.26), ("AFTER", 72.02, 119.06)]),
        ("lig/cam_all", &[("fi", 72.02, 105.26), ("fl", 81.64, 105.26), ("ff", 91.12, 105.26), ("ffi", 100.94, 105.26), ("ffl", 114.26, 105.26), ("office", 127.33, 105.26), ("afflict", 158.12, 105.26), ("Th", 189.94, 105.26), ("st", 206.26, 105.26), ("ct", 218.11, 105.26), ("AFTER", 72.02, 119.06)]),
        ("lig/cam_standard_k2", &[("fi", 72.02, 105.26), ("fl", 81.64, 105.26), ("ff", 91.12, 105.26), ("ffi", 100.94, 105.26), ("ffl", 114.26, 105.26), ("office", 127.33, 105.26), ("afflict", 158.12, 105.26), ("Th", 189.94, 105.26), ("st", 206.26, 105.26), ("ct", 218.11, 105.26), ("AFTER", 72.02, 119.06)]),
        ("lig/tnr_None", &[("fi", 72.02, 105.02), ("fl", 82.36, 105.02), ("ff", 92.64, 105.02), ("ffi", 103.58, 105.02), ("ffl", 117.84, 105.02), ("office", 132.26, 105.02), ("afflict", 163.20, 105.02), ("Th", 194.84, 105.02), ("st", 211.18, 105.02), ("ct", 222.22, 105.02), ("AFTER", 72.02, 118.82)]),
        ("lig/tnr_none", &[("fi", 72.02, 105.02), ("fl", 82.36, 105.02), ("ff", 92.64, 105.02), ("ffi", 103.58, 105.02), ("ffl", 117.84, 105.02), ("office", 132.26, 105.02), ("afflict", 163.20, 105.02), ("Th", 194.84, 105.02), ("st", 211.18, 105.02), ("ct", 222.22, 105.02), ("AFTER", 72.02, 118.82)]),
        ("lig/tnr_standard", &[("fi", 72.02, 105.02), ("fl", 82.36, 105.02), ("ff", 92.64, 105.02), ("ffi", 103.58, 105.02), ("ffl", 117.84, 105.02), ("office", 132.26, 105.02), ("afflict", 163.20, 105.02), ("Th", 194.84, 105.02), ("st", 211.18, 105.02), ("ct", 222.22, 105.02), ("AFTER", 72.02, 118.82)]),
        ("lig/tnr_standardContextual", &[("fi", 72.02, 105.02), ("fl", 82.36, 105.02), ("ff", 92.64, 105.02), ("ffi", 103.58, 105.02), ("ffl", 117.84, 105.02), ("office", 132.26, 105.02), ("afflict", 163.20, 105.02), ("Th", 194.84, 105.02), ("st", 211.18, 105.02), ("ct", 222.22, 105.02), ("AFTER", 72.02, 118.82)]),
        ("lig/tnr_historical", &[("fi", 72.02, 105.02), ("fl", 82.36, 105.02), ("ff", 92.64, 105.02), ("ffi", 103.58, 105.02), ("ffl", 117.84, 105.02), ("office", 132.26, 105.02), ("afflict", 163.20, 105.02), ("Th", 194.84, 105.02), ("st", 211.18, 105.02), ("ct", 222.22, 105.02), ("AFTER", 72.02, 118.82)]),
        ("lig/tnr_all", &[("fi", 72.02, 105.02), ("fl", 81.73, 105.02), ("ff", 91.32, 105.02), ("ffi", 101.52, 105.02), ("ffl", 114.68, 105.02), ("office", 127.67, 105.02), ("afflict", 157.43, 105.02), ("Th", 187.88, 105.02), ("st", 202.88, 105.02), ("ct", 213.89, 105.02), ("AFTER", 72.02, 118.82)]),
        ("lig/tnr_standard_k2", &[("fi", 72.02, 105.02), ("fl", 82.36, 105.02), ("ff", 92.64, 105.02), ("ffi", 103.38, 105.02), ("ffl", 117.52, 105.02), ("office", 131.56, 105.02), ("afflict", 162.36, 105.02), ("Th", 193.68, 105.02), ("st", 210.01, 105.02), ("ct", 221.02, 105.02), ("AFTER", 72.02, 118.82)]),
        ("lig/geo_None", &[("fi", 72.02, 104.78), ("fl", 82.34, 104.78), ("ff", 92.64, 104.78), ("ffi", 103.31, 104.78), ("ffl", 117.46, 104.78), ("office", 131.59, 104.78), ("afflict", 163.49, 104.78), ("Th", 196.69, 104.78), ("st", 213.96, 104.78), ("ct", 226.18, 104.78), ("AFTER", 72.02, 118.58)]),
        ("lig/geo_none", &[("fi", 72.02, 104.78), ("fl", 82.34, 104.78), ("ff", 92.64, 104.78), ("ffi", 103.31, 104.78), ("ffl", 117.46, 104.78), ("office", 131.59, 104.78), ("afflict", 163.49, 104.78), ("Th", 196.69, 104.78), ("st", 213.96, 104.78), ("ct", 226.18, 104.78), ("AFTER", 72.02, 118.58)]),
        ("lig/geo_standard", &[("fi", 72.02, 104.78), ("fl", 82.34, 104.78), ("ff", 92.64, 104.78), ("ffi", 103.31, 104.78), ("ffl", 117.46, 104.78), ("office", 131.59, 104.78), ("afflict", 163.49, 104.78), ("Th", 196.69, 104.78), ("st", 213.96, 104.78), ("ct", 226.18, 104.78), ("AFTER", 72.02, 118.58)]),
        ("lig/geo_standardContextual", &[("fi", 72.02, 104.78), ("fl", 82.34, 104.78), ("ff", 92.64, 104.78), ("ffi", 103.31, 104.78), ("ffl", 117.46, 104.78), ("office", 131.59, 104.78), ("afflict", 163.49, 104.78), ("Th", 196.69, 104.78), ("st", 213.96, 104.78), ("ct", 226.18, 104.78), ("AFTER", 72.02, 118.58)]),
        ("lig/geo_historical", &[("fi", 72.02, 104.78), ("fl", 82.34, 104.78), ("ff", 92.64, 104.78), ("ffi", 103.31, 104.78), ("ffl", 117.46, 104.78), ("office", 131.59, 104.78), ("afflict", 163.49, 104.78), ("Th", 196.69, 104.78), ("st", 213.96, 104.78), ("ct", 226.18, 104.78), ("AFTER", 72.02, 118.58)]),
        ("lig/geo_all", &[("fi", 72.02, 104.78), ("fl", 81.88, 104.78), ("ff", 91.85, 104.78), ("ffi", 102.14, 104.78), ("ffl", 115.69, 104.78), ("office", 129.14, 104.78), ("afflict", 160.33, 104.78), ("Th", 193.04, 104.78), ("st", 210.35, 104.78), ("ct", 222.56, 104.78), ("AFTER", 72.02, 118.58)]),
        ("lig/geo_standard_k2", &[("fi", 72.02, 104.78), ("fl", 82.34, 104.78), ("ff", 92.64, 104.78), ("ffi", 103.31, 104.78), ("ffl", 117.46, 104.78), ("office", 131.59, 104.78), ("afflict", 163.49, 104.78), ("Th", 196.69, 104.78), ("st", 213.96, 104.78), ("ct", 226.18, 104.78), ("AFTER", 72.02, 118.58)]),
    ];
    for (id, expected) in cases {
        check_kern_case(id, expected, if id.starts_with("ko/") { "다V" } else { "before" });
    }
}

/// The document of `kern/runs/<name>` (kern_cases.py `fam_runs`): the pairs `AV To Ty WA Yo LT` split after their first letter into
/// two TNR 12 runs (`A` | `V `), both with `w:kern` 2 (`same`), the second in Calibri, at 14 pt or bold, or only one of them kerned.
fn kern_runs12(name: &str) -> Vec<u8> {
    let tnr = |text: &str, kern: bool| r12(text, "tnr", 24, kern.then_some(2), None);
    let body: String = ["AV", "To", "Ty", "WA", "Yo", "LT"]
        .iter()
        .map(|pair| {
            let (a, b) = (&pair[..1], format!("{} ", &pair[1..]));
            match name {
                "same" => tnr(a, true) + &tnr(&b, true),
                "cal_b" => tnr(a, true) + &r12(&b, "cal", 24, Some(2), None),
                "size_b" => tnr(a, true) + &r12(&b, "tnr", 28, Some(2), None),
                "bold_b" => tnr(a, true) + &tnr(&b, true).replacen("<w:rPr>", "<w:rPr><w:b/>", 1),
                "first_only" => tnr(a, true) + &tnr(&b, false),
                "second_only" => tnr(a, false) + &tnr(&b, true),
                _ => panic!("no runs case {name}"),
            }
        })
        .collect();
    kern_doc12(&p11(&body, &[], &[], None, None), "", None)
}

/// Word 16's kerning across runs (word-kern-model.md §4.4; the characters of word-kern-model.jsonl, their x on the test line, spaces
/// left out): the pair at the boundary of two runs is kerned when both have the same formatting (`same`: `A`|`V` −1.58 pt, ` `|`T`
/// −0.24 pt) and not when the font, size, bold or `w:kern` differ; the pairs inside a kerned run are kerned in all.
#[test]
fn word_16_kerning_crosses_runs_of_the_same_formatting() {
    let cases: &[(&str, f64, &[f64])] = &[
        ("runs/same", 105.02, &[72.02, 79.10, 90.26, 96.74, 105.50, 112.22, 120.74, 130.94, 141.38, 148.82, 157.93, 164.05]),
        ("runs/cal_b", 105.26, &[72.02, 80.66, 90.26, 97.58, 106.70, 114.02, 122.06, 133.46, 143.18, 151.82, 160.97, 168.05]),
        ("runs/size_b", 106.94, &[72.02, 80.66, 93.98, 101.30, 111.86, 119.30, 129.62, 141.02, 153.86, 162.53, 173.21, 180.29]),
        ("runs/bold_b", 105.02, &[72.02, 80.66, 92.06, 99.38, 108.38, 115.70, 124.70, 136.10, 147.02, 155.66, 164.81, 172.01]),
        ("runs/first_only", 105.02, &[72.02, 80.66, 92.30, 99.62, 108.62, 116.18, 124.94, 136.34, 147.98, 156.62, 165.77, 172.97]),
        ("runs/second_only", 105.02, &[72.02, 80.66, 92.06, 99.38, 108.38, 115.94, 124.70, 136.10, 147.02, 155.66, 164.81, 172.01]),
    ];
    for (id, y, xs) in cases {
        let Some(scene) = product_scene(&kern_runs12(&id["runs/".len()..])) else { return };
        let mut chars: Vec<(String, f64)> = Vec::new();
        for primitive in &scene.pages[0].primitives {
            let Primitive::Text { text, origin, shaped, .. } = primitive else { continue };
            if (pt(origin.y) - y).abs() > 0.5 {
                continue;
            }
            for (k, start) in grapheme_starts(text).into_iter().enumerate() {
                let grapheme = text[start..].chars().next().unwrap();
                if grapheme != ' ' {
                    chars.push((grapheme.to_string(), pt(origin.x + shaped.caret_x[k])));
                }
            }
        }
        chars.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
        let got: Vec<f64> = chars.iter().map(|c| c.1).collect();
        assert_eq!(got.len(), xs.len(), "kern/{id}: characters {chars:?}");
        for (k, (product, word)) in got.iter().zip(xs.iter()).enumerate() {
            assert!((product - word).abs() <= TOL_KERN, "kern/{id} character {k} {}: product {product:.2} pt, Word {word:.2} pt", chars[k].0);
        }
    }
}

/// Word 16's character spacing (word-kern-model.md §4.5; word-kern-model.jsonl, the x of each word's first character and its baseline):
/// `w:spacing` (20 and −10 twips) is added after every character, spaces too, on top of the kerning of `w:kern` 2, and the words wrap
/// where Word's do; a justified kerned line keeps its kerning (`jc/both_k2`). Word adds 0.985 pt, not 1.00, after each character of
/// the 20 twip cases (0.4 pt short across 25 characters, unexplained, §7), so of those only the line starts are compared; the −10 twip
/// cases add −0.4986 pt and every word is compared. The words are Word's characters between spaces (its PDF splits `Aw`).
#[test]
fn word_16_character_spacing_adds_after_every_character() {
    let cases: &[(&str, &[(&str, f64, f64)])] = &[
        ("sp/20", &[("AV", 72.02, 105.02), ("WA", 72.02, 118.82), ("AFTER", 72.02, 132.62)]),
        ("sp/20_none", &[("AV", 72.02, 105.02), ("Vo", 72.02, 118.82), ("AFTER", 72.02, 132.62)]),
        ("sp/-10", &[("AV", 72.02, 105.02), ("AW", 88.34, 105.02), ("AY", 108.02, 105.02), ("Av", 124.58, 105.02), ("Aw", 139.22, 105.02), ("Ay", 156.26, 105.02), ("LT", 171.50, 105.02), ("LV", 186.26, 105.02), ("LY", 202.58, 105.02), ("P.", 218.18, 105.02), ("PA", 228.14, 105.02), ("T,", 243.02, 105.02), ("T.", 253.82, 105.02), ("Ta", 264.62, 105.02), ("Te", 277.70, 105.02), ("To", 290.78, 105.02), ("Ty", 304.58, 105.02), ("V,", 318.14, 105.02), ("V.", 329.54, 105.02), ("VA", 340.94, 105.02), ("Va", 357.38, 105.02), ("Ve", 371.30, 105.02), ("Vo", 385.22, 105.02), ("W.", 399.62, 105.02), ("WA", 414.26, 105.02), ("Wa", 433.58, 105.02), ("We", 450.62, 105.02), ("Y.", 467.42, 105.02), ("YA", 478.58, 105.02), ("Ya", 494.90, 105.02), ("Yo", 508.70, 105.02), ("AFTER", 72.02, 118.82)]),
        ("sp/-10_none", &[("AV", 72.02, 105.02), ("AW", 90.86, 105.02), ("AY", 112.46, 105.02), ("Av", 131.30, 105.02), ("Aw", 147.50, 105.02), ("Ay", 166.34, 105.02), ("LT", 182.42, 105.02), ("LV", 198.62, 105.02), ("LY", 216.02, 105.02), ("P.", 233.42, 105.02), ("PA", 244.70, 105.02), ("T,", 261.62, 105.02), ("T.", 273.38, 105.02), ("Ta", 285.26, 105.02), ("Te", 299.42, 105.02), ("To", 313.46, 105.02), ("Ty", 328.34, 105.02), ("V,", 342.98, 105.02), ("V.", 356.18, 105.02), ("VA", 369.38, 105.02), ("Va", 388.22, 105.02), ("Ve", 403.70, 105.02), ("Vo", 419.18, 105.02), ("W.", 435.50, 105.02), ("WA", 451.34, 105.02), ("Wa", 472.82, 105.02), ("We", 490.94, 105.02), ("Y.", 509.18, 105.02), ("YA", 72.02, 118.82), ("Ya", 90.86, 118.82), ("Yo", 106.34, 118.82), ("AFTER", 72.02, 132.62)]),
        ("jc/both_k2", &[("AV", 72.02, 105.02), ("AW", 90.02, 105.02), ("AY", 111.26, 105.02), ("Av", 129.62, 105.02), ("Aw", 145.93, 105.02), ("Ay", 164.64, 105.02), ("LT", 181.55, 105.02), ("LV", 198.22, 105.02), ("LY", 215.96, 105.02), ("P.", 233.47, 105.02), ("PA", 245.10, 105.02), ("T,", 261.66, 105.02), ("T.", 274.14, 105.02), ("Ta", 286.62, 105.02), ("Te", 301.38, 105.02), ("To", 316.14, 105.02), ("Ty", 331.62, 105.02), ("V,", 347.09, 105.02), ("V.", 360.17, 105.02), ("VA", 373.25, 105.02), ("Va", 391.37, 105.02), ("Ve", 406.97, 105.02), ("Vo", 422.69, 105.02), ("W.", 438.89, 105.02), ("WA", 455.09, 105.02), ("Wa", 476.09, 105.02), ("We", 494.81, 105.02), ("Y.", 513.29, 105.02), ("YA", 72.02, 118.82), ("Ya", 90.02, 118.82), ("Yo", 105.61, 118.82), ("AV", 121.57, 118.82), ("AW", 139.69, 118.82), ("AY", 161.05, 118.82), ("Av", 179.29, 118.82), ("Aw", 195.72, 118.82), ("Ay", 214.44, 118.82), ("LT", 231.35, 118.82), ("LV", 247.90, 118.82), ("LY", 265.76, 118.82), ("P.", 283.27, 118.82), ("PA", 294.90, 118.82), ("T,", 311.57, 118.82), ("T.", 324.05, 118.82), ("Ta", 336.53, 118.82), ("Te", 351.29, 118.82), ("To", 366.05, 118.82), ("Ty", 381.53, 118.82), ("V,", 397.12, 118.82), ("V.", 410.20, 118.82), ("VA", 423.28, 118.82), ("Va", 441.40, 118.82), ("Ve", 457.10, 118.82), ("Vo", 472.70, 118.82), ("W.", 488.89, 118.82), ("WA", 505.21, 118.82), ("Wa", 72.02, 132.62), ("We", 90.85, 132.62), ("Y.", 109.45, 132.62), ("YA", 122.41, 132.62), ("Ya", 140.53, 132.62), ("Yo", 156.25, 132.62), ("AV", 172.33, 132.62), ("AW", 190.69, 132.62), ("AY", 212.17, 132.62), ("Av", 230.53, 132.62), ("Aw", 246.97, 132.62), ("Ay", 265.81, 132.62), ("LT", 282.84, 132.62), ("LV", 299.51, 132.62), ("LY", 317.62, 132.62), ("P.", 335.12, 132.62), ("PA", 346.87, 132.62), ("T,", 363.66, 132.62), ("T.", 376.25, 132.62), ("Ta", 388.84, 132.62), ("Te", 403.70, 132.62), ("To", 418.68, 132.62), ("Ty", 434.39, 132.62), ("V,", 449.98, 132.62), ("V.", 463.16, 132.62), ("VA", 476.47, 132.62), ("Va", 494.70, 132.62), ("Ve", 510.53, 132.62), ("Vo", 72.02, 146.42), ("W.", 87.86, 146.42), ("WA", 103.94, 146.42), ("Wa", 124.70, 146.42), ("We", 143.18, 146.42), ("Y.", 161.42, 146.42), ("YA", 174.02, 146.42), ("Ya", 192.02, 146.42), ("Yo", 207.26, 146.42), ("AFTER", 72.02, 160.22)]),
    ];
    for (id, expected) in cases {
        check_kern_case(id, expected, "before");
    }
}

/// The byte starts of the graphemes of `text` (`product_layout_lines` with DLT_LM_CHARS).
fn grapheme_starts(text: &str) -> Vec<usize> {
    use unicode_segmentation::UnicodeSegmentation;
    text.grapheme_indices(true).map(|(start, _)| start).collect()
}

// ---- Round 13: the space between East Asian and Latin text (docs/office/word-autospace-model.md) ----

/// The test lines of autospace_cases.py (one switch per word).
const ASP_DE13: &str = "가A A가 가a a가 한글Word Word한글 가é é가 가Ω Ω가 가Ж Ж가 가A가";
const ASP_DN13: &str = "가1 1가 가12 12가 가1가 1가1 가A1 1A가";
const ASP_PUNCT13: &str = "가( )가 가. 가, 가! 가% %가 가$ $가 가- -가 가/ /가 가& 가@ 가# 가: 가\" \"가";
const ASP_CJK13: &str = "漢A A漢 あA Aあ 漢1 가漢 가Ａ Ａ가 ㄱA Aㄱ";

fn face13(face: &str) -> &'static str {
    match face {
        "tnr" => TNR,
        "mal" => "Malgun Gothic",
        "bat" => "Batang",
        "cal" => CALIBRI,
        "ari" => "Arial",
        "cam" => "Cambria",
        "cou" => "Courier New",
        "geo" => "Georgia",
        "gul" => "Gulim",
        _ => panic!("no face {face}"),
    }
}

/// A run of `text` (autospace_cases.py `r`): Latin text in `latin`, East Asian text in `east`, at `half_size` half-points; `extra` goes
/// before `w:sz` (`w:kern`) and `lang` after `w:szCs` (`w:lang`).
fn r13(text: &str, latin: &str, east: &str, half_size: u32, extra: &str, lang: &str) -> String {
    let (a, e) = (face13(latin), face13(east));
    let text = text.replace('&', "&amp;").replace('"', "&quot;");
    format!(r#"<w:r><w:rPr><w:rFonts w:ascii="{a}" w:hAnsi="{a}" w:eastAsia="{e}" w:cs="{a}"/>{extra}<w:sz w:val="{half_size}"/><w:szCs w:val="{half_size}"/>{lang}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

/// A paragraph (autospace_cases.py `para`): `w:pStyle`, `w:autoSpaceDE` and `w:autoSpaceDN` (None: absent), single spacing, `w:jc`.
fn para13(body: &str, de: Option<u8>, dn: Option<u8>, jc: Option<&str>, style: Option<&str>) -> String {
    let style = style.map(|s| format!(r#"<w:pStyle w:val="{s}"/>"#)).unwrap_or_default();
    let de = de.map(|v| format!(r#"<w:autoSpaceDE w:val="{v}"/>"#)).unwrap_or_default();
    let dn = dn.map(|v| format!(r#"<w:autoSpaceDN w:val="{v}"/>"#)).unwrap_or_default();
    let jc = jc.map(|j| format!(r#"<w:jc w:val="{j}"/>"#)).unwrap_or_default();
    format!(r#"<w:p><w:pPr>{style}{de}{dn}<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>{jc}</w:pPr>{body}</w:p>"#)
}

/// The document of `asp/<id>` of autospace_cases.py (the families `amt`, `sw`, `lang`, `compat`, `font` and `sp`).
fn asp_case13(id: &str) -> Vec<u8> {
    let (family, name) = id.split_once('/').unwrap();
    let all = [ASP_DE13, ASP_DN13, ASP_PUNCT13, ASP_CJK13];
    let lines = |texts: &[&str], latin: &str, east: &str, half: u32, de: Option<u8>, dn: Option<u8>, extra: &str, lang: &str| -> String {
        texts.iter().map(|t| para13(&r13(t, latin, east, half, extra, lang), de, dn, None, None)).collect()
    };
    let plain = |test: String| tab_doc11(&test, "", "", None);
    match family {
        "amt" => {
            let (faces, size) = name.split_at(name.len() - 2);
            let half = size.parse::<u32>().unwrap() * 2;
            let (latin, east) = match faces { "mal" => ("mal", "mal"), "mix" => ("tnr", "mal"), "bat" => ("bat", "bat"), "cal_bat" => ("cal", "bat"), other => panic!("no faces {other}") };
            plain(lines(&all, latin, east, half, None, None, "", ""))
        }
        "sw" => {
            let two = [ASP_DE13, ASP_DN13];
            let switch = |v: &str| v.parse::<u8>().ok();
            match name {
                "default_de0_dn0" => tab_doc11(&lines(&two, "tnr", "mal", 24, None, None, "", ""), "", r#"<w:autoSpaceDE w:val="0"/><w:autoSpaceDN w:val="0"/>"#, None),
                "pstyle0" | "pstyle0_direct1" => {
                    let style = r#"<w:style w:type="paragraph" w:customStyle="1" w:styleId="NoSp"><w:name w:val="NoSp"/><w:basedOn w:val="Normal"/><w:pPr><w:autoSpaceDE w:val="0"/><w:autoSpaceDN w:val="0"/></w:pPr></w:style>"#;
                    let direct = (name == "pstyle0_direct1").then_some(1);
                    let body: String = two.iter().map(|t| para13(&r13(t, "tnr", "mal", 24, "", ""), direct, direct, None, Some("NoSp"))).collect();
                    tab_doc11(&body, style, "", None)
                }
                _ => {
                    let (de, dn) = name.split_once('_').unwrap();
                    plain(lines(&two, "tnr", "mal", 24, switch(&de[2..]), switch(&dn[2..]), "", ""))
                }
            }
        }
        // w:lang does not change the space; the product does not read it.
        "lang" => {
            let lang = if name == "default_en" { String::new() } else { format!(r#"<w:lang w:eastAsia="{name}"/>"#) };
            plain(lines(&[ASP_DE13, ASP_DN13, ASP_CJK13], "tnr", "mal", 24, None, None, "", &lang))
        }
        "compat" => {
            let bytes = plain(lines(&all, "tnr", "mal", 24, None, None, "", ""));
            let mut package = Package::open(&bytes).unwrap();
            let settings = String::from_utf8(package.part("word/settings.xml").unwrap().to_vec()).unwrap().replacen(r#"w:val="15""#, &format!(r#"w:val="{name}""#), 1);
            package.set_part("word/settings.xml", settings.into_bytes()).unwrap();
            package.encode().unwrap()
        }
        "font" => {
            let face = name.strip_prefix("L_").unwrap();
            plain(lines(&[ASP_DE13, ASP_DN13], face, "mal", 24, None, None, "", ""))
        }
        "sp" => plain(lines(&[ASP_DE13, ASP_DN13], "tnr", "mal", 24, None, None, r#"<w:kern w:val="2"/>"#, "")),
        // autospace_cases.py `fam_runs`: each pair over two runs, the second run's text followed by a space.
        "runs" => {
            let pairs = [("가", "A"), ("A", "가"), ("가", "1"), ("1", "가"), ("한", "Wo"), ("Wo", "한")];
            let (a, b) = match name {
                "same" => (("tnr", 24, ""), ("tnr", 24, "")),
                "size_a20" => (("tnr", 40, ""), ("tnr", 24, "")),
                "size_b20" => (("tnr", 24, ""), ("tnr", 40, "")),
                "bold_b" => (("tnr", 24, ""), ("tnr", 24, "<w:b/>")),
                "mal_b" => (("tnr", 24, ""), ("mal", 24, "")),
                other => panic!("no split {other}"),
            };
            let body: String = pairs.iter().map(|(x, y)| r13(x, a.0, "mal", a.1, a.2, "") + &r13(&format!("{y} "), b.0, "mal", b.1, b.2, "")).collect();
            plain(para13(&body, None, None, None, None))
        }
        _ => panic!("no autospace family {family}"),
    }
}

/// Word puts the space of a 20 pt pair 4.92 to 5.07 pt wide (a 0.12 pt step) where the model gives 5.00: a line of 20 pt pairs
/// drifts up to 0.37 pt from it (`amt/mix20`, `amt/mal20`).
const TOL_ASP20: f64 = 0.45;

/// The graphemes the product draws on page 1 that are not spaces, in reading order, as (grapheme, x, baseline) in pt.
fn product_graphemes13(bytes: &[u8]) -> Option<Vec<(String, f64, f64)>> {
    let scene = product_scene(bytes)?;
    let mut out = Vec::new();
    for primitive in &scene.pages[0].primitives {
        let Primitive::Text { text, origin, shaped, .. } = primitive else { continue };
        let starts = grapheme_starts(text);
        for (k, start) in starts.iter().enumerate() {
            let end = starts.get(k + 1).copied().unwrap_or(text.len());
            let g = &text[*start..end];
            if !g.trim().is_empty() {
                // A glyph drawn off the run's baseline (the East Asian face of a script run) puts its grapheme there.
                let lift = shaped.glyphs.iter().find(|glyph| glyph.grapheme_start as usize == k).map_or(0, |glyph| glyph.position.y);
                out.push((g.to_owned(), pt(origin.x + shaped.caret_x.get(k).copied().unwrap_or(0)), pt(origin.y + lift)));
            }
        }
    }
    out.sort_by(|a, b| ((a.2 * 10.0).round(), a.1).partial_cmp(&((b.2 * 10.0).round(), b.1)).unwrap());
    Some(out)
}

/// Checks that the product draws each character of `expected` (`asp/<id>`, Word's origin x and baseline) where Word does, within
/// [`TOL_KERN`] (at 20 pt [`TOL_ASP20`]): a grapheme of the same text on page 1 that close to it. Characters of the same text lie a
/// glyph apart.
fn check_asp_case(id: &str, expected: &[(&str, f64, f64)]) {
    let tol = if id.ends_with("20") { TOL_ASP20 } else { TOL_KERN };
    let Some(graphemes) = product_graphemes13(&asp_case13(id)) else { return };
    for &(g, x, y) in expected {
        let same: Vec<&(String, f64, f64)> = graphemes.iter().filter(|p| p.0 == g).collect();
        let nearest = same.iter().min_by(|a, b| ((a.1 - x).abs() + (a.2 - y).abs() * 100.0).partial_cmp(&((b.1 - x).abs() + (b.2 - y).abs() * 100.0)).unwrap());
        let Some(got) = nearest else { panic!("asp/{id}: the product draws no {g}") };
        assert!((got.1 - x).abs() <= tol && (got.2 - y).abs() <= tol, "asp/{id} {g}: product ({:.2}, {:.2}) pt, Word ({x:.2}, {y:.2}) pt", got.1, got.2);
    }
}

/// Word 16's space between East Asian and Latin text in a run (word-autospace-model.md §4.1-§4.3, §4.5; word-autospace-model.jsonl,
/// the origin of each word's first character and of each character after a switch between East Asian and other text): after the
/// left character of a Hangul, Han or kana pair with a Latin letter (`w:autoSpaceDE`) or a digit (`w:autoSpaceDN`), half the average
/// width of its font (a quarter em for an East Asian font, half the OS/2 `xAvgCharWidth` else); none next to punctuation; on unless
/// the paragraph, its style or the defaults turn it off; `w:lang` and the compatibility mode change nothing; kerning keeps it. The
/// words wrap where Word's do. Batang (`amt/bat12`, `amt/cal_bat12`) takes Word's East Asian line (word-ealine-model.md) and draws Han
/// in Batang (record 227).
#[test]
fn word_16_spaces_east_asian_text_from_latin_letters_and_digits() {
    const FONTS: &[&str] = &[
        "Times New Roman", "Malgun Gothic", "Arial", "Batang", "Calibri", "Cambria", "Courier New", "Georgia", "Gulim",
    ];
    if !Product::new().has_fonts("word_16_spaces_east_asian_text_from_latin_letters_and_digits", FONTS) {
        return;
    }
    let cases: &[(&str, &[(&str, f64, f64)])] = &[
        ("amt/mal10", &[("가", 72.02, 106.70), ("A", 84.50, 106.70), ("A", 94.60, 106.70), ("가", 103.70, 106.70), ("가", 117.14, 106.70), ("a", 129.62, 106.70), ("a", 138.38, 106.70), ("가", 146.06, 106.70), ("한", 159.62, 106.70), ("W", 182.09, 106.70), ("W", 210.65, 106.70), ("한", 238.25, 106.70), ("가", 261.77, 106.70), ("é", 274.27, 106.70), ("é", 283.16, 106.70), ("가", 291.07, 106.70), ("가", 304.63, 106.70), ("Ω", 317.11, 106.70), ("Ω", 328.27, 106.70), ("가", 338.59, 106.70), ("가", 352.03, 106.70), ("Ж", 364.63, 106.70), ("Ж", 376.87, 106.70), ("가", 388.18, 106.70), ("가", 401.74, 106.70), ("A", 414.22, 106.70), ("가", 423.46, 106.70), ("가", 72.02, 123.98), ("1", 84.50, 123.98), ("1", 93.52, 123.98), ("가", 101.54, 123.98), ("가", 114.98, 123.98), ("1", 127.46, 123.98), ("1", 141.98, 123.98), ("가", 155.54, 123.98), ("가", 169.01, 123.98), ("1", 181.49, 123.98), ("가", 189.65, 123.98), ("1", 203.09, 123.98), ("가", 211.13, 123.98), ("1", 223.61, 123.98), ("가", 232.61, 123.98), ("A", 245.09, 123.98), ("1", 260.70, 123.98), ("가", 275.35, 123.98), ("가", 72.02, 141.26), ("(", 81.98, 141.26), (")", 88.49, 141.26), ("가", 91.58, 141.26), ("가", 105.02, 141.26), (".", 115.10, 141.26), ("가", 120.74, 141.26), (",", 130.82, 141.26), ("가", 136.46, 141.26), ("!", 146.42, 141.26), ("가", 152.90, 141.26), ("%", 163.01, 141.26), ("%", 174.87, 141.26), ("가", 183.17, 141.26), ("가", 196.73, 141.26), ("$", 206.69, 141.26), ("$", 215.70, 141.26), ("가", 221.21, 141.26), ("가", 234.77, 141.26), ("-", 244.73, 141.26), ("-", 252.29, 141.26), ("가", 256.49, 141.26), ("가", 269.95, 141.26), ("/", 279.91, 141.26), ("/", 287.49, 141.26), ("가", 291.43, 141.26), ("가", 304.99, 141.26), ("&", 315.07, 141.26), ("가", 326.71, 141.26), ("@", 336.67, 141.26), ("가", 349.99, 141.26), ("#", 360.07, 141.26), ("가", 369.55, 141.26), (":", 379.54, 141.26), ("가", 385.30, 141.26), ("\"", 395.26, 141.26), ("\"", 402.70, 141.26), ("가", 406.78, 141.26), ("漢", 72.02, 158.54), ("A", 84.50, 158.54), ("A", 94.60, 158.54), ("漢", 103.70, 158.54), ("あ", 117.14, 158.54), ("A", 129.62, 158.54), ("A", 139.72, 158.54), ("あ", 148.82, 158.54), ("漢", 162.29, 158.54), ("1", 174.77, 158.54), ("가", 183.89, 158.54), ("가", 207.41, 158.54), ("Ａ", 217.37, 158.54), ("Ａ", 230.93, 158.54), ("가", 240.89, 158.54), ("ㄱ", 254.45, 158.54), ("A", 266.93, 158.54), ("A", 277.03, 158.54), ("ㄱ", 286.15, 158.54), ("A", 72.02, 174.14), ("l", 112.93, 174.14)]),
        ("amt/mix10", &[("가", 72.02, 106.70), ("A", 84.50, 106.70), ("A", 94.22, 106.70), ("가", 103.34, 106.70), ("가", 115.82, 106.70), ("a", 128.30, 106.70), ("a", 135.25, 106.70), ("가", 141.74, 106.70), ("한", 154.22, 106.70), ("W", 176.81, 106.70), ("W", 202.20, 106.70), ("한", 227.09, 106.70), ("가", 249.53, 106.70), ("é", 262.01, 106.70), ("é", 268.96, 106.70), ("가", 275.47, 106.70), ("가", 287.95, 106.70), ("Ω", 300.43, 106.70), ("Ω", 310.26, 106.70), ("가", 319.75, 106.70), ("가", 332.23, 106.70), ("Ж", 344.71, 106.70), ("Ж", 356.10, 106.70), ("가", 367.03, 106.70), ("가", 379.54, 106.70), ("A", 392.14, 106.70), ("가", 401.26, 106.70), ("가", 72.02, 123.98), ("1", 84.50, 123.98), ("1", 92.04, 123.98), ("가", 99.14, 123.98), ("가", 111.62, 123.98), ("1", 124.10, 123.98), ("1", 136.56, 123.98), ("가", 148.70, 123.98), ("가", 161.21, 123.98), ("1", 173.57, 123.98), ("가", 180.65, 123.98), ("1", 193.13, 123.98), ("가", 200.21, 123.98), ("1", 212.69, 123.98), ("가", 220.25, 123.98), ("A", 232.73, 123.98), ("1", 247.35, 123.98), ("가", 261.53, 123.98), ("가", 72.02, 141.26), ("(", 81.98, 141.26), (")", 87.84, 141.26), ("가", 91.22, 141.26), ("가", 103.70, 141.26), (".", 113.66, 141.26), ("가", 118.70, 141.26), (",", 128.66, 141.26), ("가", 133.70, 141.26), ("!", 143.66, 141.26), ("가", 149.42, 141.26), ("%", 159.50, 141.26), ("%", 170.29, 141.26), ("가", 178.61, 141.26), ("가", 191.21, 141.26), ("$", 201.17, 141.26), ("$", 208.71, 141.26), ("가", 213.77, 141.26), ("가", 226.25, 141.26), ("-", 236.21, 141.26), ("-", 241.97, 141.26), ("가", 245.33, 141.26), ("가", 257.81, 141.26), ("/", 267.77, 141.26), ("/", 273.03, 141.26), ("가", 275.83, 141.26), ("가", 288.43, 141.26), ("&", 298.39, 141.26), ("가", 308.71, 141.26), ("@", 318.67, 141.26), ("가", 330.31, 141.26), ("#", 340.27, 141.26), ("가", 347.83, 141.26), (":", 357.79, 141.26), ("가", 363.07, 141.26), ("\"", 373.03, 141.26), ("\"", 379.73, 141.26), ("가", 383.98, 141.26), ("漢", 72.02, 158.54), ("A", 84.50, 158.54), ("A", 94.22, 158.54), ("漢", 103.34, 158.54), ("あ", 115.82, 158.54), ("A", 128.42, 158.54), ("A", 138.13, 158.54), ("あ", 147.38, 158.54), ("漢", 159.86, 158.54), ("1", 172.37, 158.54), ("가", 179.93, 158.54), ("가", 202.49, 158.54), ("Ａ", 212.45, 158.54), ("Ａ", 224.93, 158.54), ("가", 234.89, 158.54), ("ㄱ", 247.37, 158.54), ("A", 259.97, 158.54), ("A", 269.68, 158.54), ("ㄱ", 278.95, 158.54), ("A", 72.02, 174.14), ("l", 112.93, 174.14)]),
        ("amt/mal12", &[("가", 72.02, 109.34), ("A", 87.02, 109.34), ("A", 99.14, 109.34), ("가", 110.06, 109.34), ("가", 126.26, 109.34), ("a", 141.26, 109.34), ("a", 151.72, 109.34), ("가", 160.97, 109.34), ("한", 177.17, 109.34), ("W", 204.17, 109.34), ("W", 238.39, 109.34), ("한", 271.51, 109.34), ("가", 299.83, 109.34), ("é", 314.83, 109.34), ("é", 325.52, 109.34), ("가", 334.99, 109.34), ("가", 351.19, 109.34), ("Ω", 366.19, 109.34), ("Ω", 379.65, 109.34), ("가", 391.90, 109.34), ("가", 408.22, 109.34), ("Ж", 423.22, 109.34), ("Ж", 437.98, 109.34), ("가", 451.54, 109.34), ("가", 467.74, 109.34), ("A", 482.74, 109.34), ("가", 493.68, 109.34), ("가", 72.02, 130.10), ("1", 87.02, 130.10), ("1", 97.82, 130.10), ("가", 107.42, 130.10), ("가", 123.62, 130.10), ("1", 138.62, 130.10), ("1", 156.02, 130.10), ("가", 172.25, 130.10), ("가", 188.57, 130.10), ("1", 203.57, 130.10), ("가", 213.17, 130.10), ("1", 229.37, 130.10), ("가", 238.97, 130.10), ("1", 253.97, 130.10), ("가", 264.77, 130.10), ("A", 279.79, 130.10), ("1", 298.52, 130.10), ("가", 316.15, 130.10), ("가", 72.02, 150.86), ("(", 84.02, 150.86), (")", 91.85, 150.86), ("가", 95.42, 150.86), ("가", 111.62, 150.86), (".", 123.62, 150.86), ("가", 130.46, 150.86), (",", 142.46, 150.86), ("가", 149.30, 150.86), ("!", 161.33, 150.86), ("가", 169.01, 150.86), ("%", 181.01, 150.86), ("%", 195.42, 150.86), ("가", 205.49, 150.86), ("가", 221.69, 150.86), ("$", 233.69, 150.86), ("$", 244.49, 150.86), ("가", 251.09, 150.86), ("가", 267.29, 150.86), ("-", 279.31, 150.86), ("-", 288.43, 150.86), ("가", 293.35, 150.86), ("가", 309.67, 150.86), ("/", 321.67, 150.86), ("/", 330.68, 150.86), ("가", 335.47, 150.86), ("가", 351.67, 150.86), ("&", 363.67, 150.86), ("가", 377.71, 150.86), ("@", 389.74, 150.86), ("가", 405.70, 150.86), ("#", 417.70, 150.86), ("가", 429.10, 150.86), (":", 441.10, 150.86), ("가", 447.94, 150.86), ("\"", 459.94, 150.86), ("\"", 468.95, 150.86), ("가", 473.74, 150.86), ("漢", 72.02, 171.50), ("A", 87.02, 171.50), ("A", 99.14, 171.50), ("漢", 110.06, 171.50), ("あ", 126.26, 171.50), ("A", 141.26, 171.50), ("A", 153.38, 171.50), ("あ", 164.33, 171.50), ("漢", 180.53, 171.50), ("1", 195.53, 171.50), ("가", 206.33, 171.50), ("가", 234.53, 171.50), ("Ａ", 246.53, 171.50), ("Ａ", 262.73, 171.50), ("가", 274.73, 171.50), ("ㄱ", 291.07, 171.50), ("A", 306.07, 171.50), ("A", 318.19, 171.50), ("ㄱ", 329.11, 171.50), ("A", 72.02, 187.94), ("l", 112.93, 187.94)]),
        ("amt/mix12", &[("가", 72.02, 109.34), ("A", 87.02, 109.34), ("A", 98.69, 109.34), ("가", 109.70, 109.34), ("가", 124.70, 109.34), ("a", 139.70, 109.34), ("a", 147.98, 109.34), ("가", 155.66, 109.34), ("한", 170.69, 109.34), ("W", 197.81, 109.34), ("W", 228.19, 109.34), ("한", 257.93, 109.34), ("가", 284.95, 109.34), ("é", 299.95, 109.34), ("é", 308.23, 109.34), ("가", 315.91, 109.34), ("가", 330.91, 109.34), ("Ω", 345.91, 109.34), ("Ω", 357.83, 109.34), ("가", 369.07, 109.34), ("가", 384.10, 109.34), ("Ж", 399.10, 109.34), ("Ж", 412.89, 109.34), ("가", 426.10, 109.34), ("가", 441.10, 109.34), ("A", 456.10, 109.34), ("가", 467.14, 109.34), ("가", 72.02, 130.10), ("1", 87.02, 130.10), ("1", 96.02, 130.10), ("가", 104.42, 130.10), ("가", 119.42, 130.10), ("1", 134.42, 130.10), ("1", 149.42, 130.10), ("가", 163.85, 130.10), ("가", 178.85, 130.10), ("1", 193.85, 130.10), ("가", 202.25, 130.10), ("1", 217.25, 130.10), ("가", 225.65, 130.10), ("1", 240.65, 130.10), ("가", 249.65, 130.10), ("A", 264.65, 130.10), ("1", 282.31, 130.10), ("가", 299.35, 130.10), ("가", 72.02, 150.86), ("(", 84.02, 150.86), (")", 91.02, 150.86), ("가", 94.94, 150.86), ("가", 109.94, 150.86), (".", 121.94, 150.86), ("가", 127.94, 150.86), (",", 139.94, 150.86), ("가", 145.94, 150.86), ("!", 157.94, 150.86), ("가", 164.93, 150.86), ("%", 176.93, 150.86), ("%", 190.00, 150.86), ("가", 199.97, 150.86), ("가", 214.97, 150.86), ("$", 226.97, 150.86), ("$", 235.97, 150.86), ("가", 241.97, 150.86), ("가", 256.97, 150.86), ("-", 268.97, 150.86), ("-", 275.95, 150.86), ("가", 279.91, 150.86), ("가", 294.91, 150.86), ("/", 306.91, 150.86), ("/", 313.38, 150.86), ("가", 316.75, 150.86), ("가", 331.75, 150.86), ("&", 343.75, 150.86), ("가", 355.99, 150.86), ("@", 367.99, 150.86), ("가", 382.06, 150.86), ("#", 394.06, 150.86), ("가", 403.06, 150.86), (":", 415.06, 150.86), ("가", 421.54, 150.86), ("\"", 433.54, 150.86), ("\"", 441.45, 150.86), ("가", 446.26, 150.86), ("漢", 72.02, 171.50), ("A", 87.02, 171.50), ("A", 98.69, 171.50), ("漢", 109.70, 171.50), ("あ", 124.70, 171.50), ("A", 139.70, 171.50), ("A", 151.36, 171.50), ("あ", 162.41, 171.50), ("漢", 177.41, 171.50), ("1", 192.53, 171.50), ("가", 201.53, 171.50), ("가", 228.53, 171.50), ("Ａ", 240.53, 171.50), ("Ａ", 255.53, 171.50), ("가", 267.53, 171.50), ("ㄱ", 282.55, 171.50), ("A", 297.55, 171.50), ("A", 309.21, 171.50), ("ㄱ", 320.23, 171.50), ("A", 72.02, 187.94), ("l", 112.93, 187.94)]),
        ("amt/mal20", &[("가", 72.02, 119.66), ("A", 97.10, 119.66), ("A", 117.26, 119.66), ("가", 135.50, 119.66), ("가", 162.53, 119.66), ("a", 187.49, 119.66), ("a", 205.00, 119.66), ("가", 220.37, 119.66), ("한", 247.49, 119.66), ("W", 292.39, 119.66), ("W", 349.72, 119.66), ("한", 404.74, 119.66), ("가", 451.78, 119.66), ("é", 476.86, 119.66), ("é", 72.02, 154.22), ("가", 87.74, 154.22), ("가", 114.74, 154.22), ("Ω", 139.82, 154.22), ("Ω", 162.38, 154.22), ("가", 182.81, 154.22), ("가", 209.93, 154.22), ("Ж", 234.89, 154.22), ("Ж", 259.60, 154.22), ("가", 282.19, 154.22), ("가", 309.19, 154.22), ("A", 334.15, 154.22), ("가", 352.39, 154.22), ("가", 72.02, 188.78), ("1", 97.10, 188.78), ("1", 115.10, 188.78), ("가", 131.18, 188.78), ("가", 158.18, 188.78), ("1", 183.29, 188.78), ("1", 212.31, 188.78), ("가", 239.33, 188.78), ("가", 266.33, 188.78), ("1", 291.43, 188.78), ("가", 307.39, 188.78), ("1", 334.51, 188.78), ("가", 350.47, 188.78), ("1", 375.55, 188.78), ("가", 393.58, 188.78), ("A", 418.54, 188.78), ("1", 449.82, 188.78), ("가", 479.02, 188.78), ("가", 72.02, 223.34), ("(", 92.06, 223.34), (")", 105.23, 223.34), ("가", 111.38, 223.34), ("가", 138.38, 223.34), (".", 158.30, 223.34), ("가", 169.85, 223.34), (",", 189.77, 223.34), ("가", 201.17, 223.34), ("!", 221.21, 223.34), ("가", 234.05, 223.34), ("%", 253.97, 223.34), ("%", 277.78, 223.34), ("가", 294.55, 223.34), ("가", 321.55, 223.34), ("$", 341.59, 223.34), ("$", 359.59, 223.34), ("가", 370.63, 223.34), ("가", 397.66, 223.34), ("-", 417.70, 223.34), ("-", 432.82, 223.34), ("가", 440.98, 223.34), ("가", 468.10, 223.34), ("/", 488.16, 223.34), ("/", 72.02, 258.02), ("가", 79.94, 258.02), ("가", 107.06, 258.02), ("&", 126.98, 258.02), ("가", 150.50, 258.02), ("@", 170.45, 258.02), ("가", 197.09, 258.02), ("#", 217.13, 258.02), ("가", 236.33, 258.02), (":", 256.25, 258.02), ("가", 267.65, 258.02), ("\"", 287.71, 258.02), ("\"", 302.68, 258.02), ("가", 310.51, 258.02), ("漢", 72.02, 292.61), ("A", 97.10, 292.61), ("A", 117.26, 292.61), ("漢", 135.50, 292.61), ("あ", 162.53, 292.61), ("A", 187.49, 292.61), ("A", 207.73, 292.61), ("あ", 225.89, 292.61), ("漢", 252.89, 292.61), ("1", 277.99, 292.61), ("가", 295.99, 292.61), ("가", 343.15, 292.61), ("Ａ", 363.07, 292.61), ("Ａ", 390.22, 292.61), ("가", 410.14, 292.61), ("ㄱ", 437.26, 292.61), ("A", 462.22, 292.61), ("A", 482.38, 292.61), ("ㄱ", 500.64, 292.61), ("A", 72.02, 312.53), ("l", 112.93, 312.53)]),
        ("amt/mix20", &[("가", 72.02, 119.66), ("A", 97.10, 119.66), ("A", 116.52, 119.66), ("가", 135.02, 119.66), ("가", 159.98, 119.66), ("a", 185.09, 119.66), ("a", 198.86, 119.66), ("가", 211.73, 119.66), ("한", 236.81, 119.66), ("W", 281.71, 119.66), ("W", 332.33, 119.66), ("한", 381.94, 119.66), ("가", 426.82, 119.66), ("é", 451.90, 119.66), ("é", 465.79, 119.66), ("가", 478.66, 119.66), ("가", 72.02, 154.22), ("Ω", 97.10, 154.22), ("Ω", 117.00, 154.22), ("가", 135.86, 154.22), ("가", 160.85, 154.22), ("Ж", 185.81, 154.22), ("Ж", 208.84, 154.22), ("가", 230.69, 154.22), ("가", 255.65, 154.22), ("A", 280.75, 154.22), ("가", 299.11, 154.22), ("가", 72.02, 188.78), ("1", 97.10, 188.78), ("1", 112.13, 188.78), ("가", 126.14, 188.78), ("가", 151.10, 188.78), ("1", 176.09, 188.78), ("1", 201.06, 188.78), ("가", 225.17, 188.78), ("가", 250.13, 188.78), ("1", 275.23, 188.78), ("가", 289.15, 188.78), ("1", 314.23, 188.78), ("가", 328.15, 188.78), ("1", 353.23, 188.78), ("가", 368.23, 188.78), ("A", 393.22, 188.78), ("1", 422.66, 188.78), ("가", 451.18, 188.78), ("가", 72.02, 223.34), ("(", 92.06, 223.34), (")", 103.75, 223.34), ("가", 110.42, 223.34), ("가", 135.38, 223.34), (".", 155.42, 223.34), ("가", 165.41, 223.34), (",", 185.45, 223.34), ("가", 195.41, 223.34), ("!", 215.45, 223.34), ("가", 227.09, 223.34), ("%", 247.13, 223.34), ("%", 268.83, 223.34), ("가", 285.43, 223.34), ("가", 310.39, 223.34), ("$", 330.43, 223.34), ("$", 345.46, 223.34), ("가", 355.51, 223.34), ("가", 380.50, 223.34), ("-", 400.54, 223.34), ("-", 412.18, 223.34), ("가", 418.78, 223.34), ("가", 443.86, 223.34), ("/", 463.90, 223.34), ("/", 474.48, 223.34), ("가", 479.98, 223.34), ("가", 72.02, 258.02), ("&", 92.06, 258.02), ("가", 112.70, 258.02), ("@", 132.62, 258.02), ("가", 156.14, 258.02), ("#", 176.09, 258.02), ("가", 191.09, 258.02), (":", 211.13, 258.02), ("가", 221.69, 258.02), ("\"", 241.73, 258.02), ("\"", 254.92, 258.02), ("가", 263.09, 258.02), ("漢", 72.02, 292.61), ("A", 97.10, 292.61), ("A", 116.52, 292.61), ("漢", 135.02, 292.61), ("あ", 159.98, 292.61), ("A", 184.97, 292.61), ("A", 204.51, 292.61), ("あ", 223.01, 292.61), ("漢", 247.97, 292.61), ("1", 272.95, 292.61), ("가", 287.95, 292.61), ("가", 333.07, 292.61), ("Ａ", 352.99, 292.61), ("Ａ", 378.07, 292.61), ("가", 397.99, 292.61), ("ㄱ", 423.10, 292.61), ("A", 448.06, 292.61), ("A", 467.60, 292.61), ("ㄱ", 485.98, 292.61), ("A", 72.02, 312.53), ("l", 112.93, 312.53)]),
        ("amt/bat12", &[("가", 72.02, 105.98), ("A", 87.02, 105.98), ("A", 99.89, 105.98), ("가", 111.74, 105.98), ("가", 127.70, 105.98), ("a", 142.70, 105.98), ("a", 153.14, 105.98), ("가", 162.65, 105.98), ("한", 178.61, 105.98), ("W", 205.73, 105.98), ("W", 240.30, 105.98), ("한", 273.91, 105.98), ("가", 301.75, 105.98), ("é", 316.75, 105.98), ("é", 327.19, 105.98), ("가", 336.67, 105.98), ("가", 352.63, 105.98), ("Ω", 367.63, 105.98), ("Ω", 380.23, 105.98), ("가", 391.90, 105.98), ("가", 407.86, 105.98), ("Ж", 422.98, 105.98), ("Ж", 438.98, 105.98), ("가", 453.94, 105.98), ("가", 469.90, 105.98), ("A", 484.90, 105.98), ("가", 496.80, 105.98), ("가", 72.02, 121.58), ("1", 87.02, 121.58), ("1", 98.21, 121.58), ("가", 108.38, 121.58), ("가", 124.34, 121.58), ("1", 139.34, 121.58), ("1", 157.71, 121.58), ("가", 175.01, 121.58), ("가", 190.97, 121.58), ("1", 205.97, 121.58), ("가", 216.17, 121.58), ("1", 232.13, 121.58), ("가", 242.33, 121.58), ("1", 257.33, 121.58), ("가", 268.49, 121.58), ("A", 283.51, 121.58), ("1", 303.41, 121.58), ("가", 322.39, 121.58), ("가", 72.02, 137.18), ("(", 84.02, 137.18), (")", 92.54, 137.18), ("가", 97.10, 137.18), ("가", 113.06, 137.18), (".", 125.06, 137.18), ("가", 132.50, 137.18), (",", 144.50, 137.18), ("가", 151.94, 137.18), ("!", 163.97, 137.18), ("가", 171.77, 137.18), ("%", 183.77, 137.18), ("%", 198.07, 137.18), ("가", 208.37, 137.18), ("가", 224.33, 137.18), ("$", 236.33, 137.18), ("$", 247.01, 137.18), ("가", 253.73, 137.18), ("가", 269.71, 137.18), ("-", 281.71, 137.18), ("-", 293.23, 137.18), ("가", 300.79, 137.18), ("가", 316.87, 137.18), ("/", 328.87, 137.18), ("/", 337.41, 137.18), ("가", 341.95, 137.18), ("가", 357.91, 137.18), ("&", 369.91, 137.18), ("가", 383.86, 137.18), ("@", 395.86, 137.18), ("가", 411.82, 137.18), ("#", 423.82, 137.18), ("가", 435.34, 137.18), (":", 447.34, 137.18), ("가", 455.26, 137.18), ("\"", 467.26, 137.18), ("\"", 476.26, 137.18), ("가", 481.30, 137.18), ("漢", 72.02, 152.78), ("A", 87.02, 152.78), ("A", 99.89, 152.78), ("漢", 111.74, 152.78), ("あ", 127.70, 152.78), ("A", 142.70, 152.78), ("A", 155.56, 152.78), ("あ", 167.45, 152.78), ("漢", 183.41, 152.78), ("1", 198.41, 152.78), ("가", 209.57, 152.78), ("가", 237.53, 152.78), ("Ａ", 249.53, 152.78), ("Ａ", 265.49, 152.78), ("가", 277.49, 152.78), ("ㄱ", 293.59, 152.78), ("A", 308.59, 152.78), ("A", 321.45, 152.78), ("ㄱ", 333.31, 152.78), ("A", 72.02, 167.42), ("l", 112.93, 167.42)]),
        ("amt/cal_bat12", &[("가", 72.02, 105.98), ("A", 87.02, 105.98), ("A", 96.73, 105.98), ("가", 106.82, 105.98), ("가", 121.58, 105.98), ("a", 136.58, 105.98), ("a", 144.98, 105.98), ("가", 153.86, 105.98), ("한", 168.65, 105.98), ("W", 195.53, 105.98), ("W", 225.85, 105.98), ("한", 256.49, 105.98), ("가", 283.27, 105.98), ("é", 298.15, 105.98), ("é", 306.90, 105.98), ("가", 316.03, 105.98), ("가", 330.79, 105.98), ("Ω", 345.79, 105.98), ("Ω", 356.46, 105.98), ("가", 367.51, 105.98), ("가", 382.30, 105.98), ("Ж", 397.30, 105.98), ("Ж", 409.54, 105.98), ("가", 422.26, 105.98), ("가", 437.02, 105.98), ("A", 452.02, 105.98), ("가", 462.10, 105.98), ("가", 72.02, 121.58), ("1", 87.02, 121.58), ("1", 95.89, 121.58), ("가", 105.14, 121.58), ("가", 119.90, 121.58), ("1", 134.78, 121.58), ("1", 149.65, 121.58), ("가", 165.05, 121.58), ("가", 179.81, 121.58), ("1", 194.69, 121.58), ("가", 203.93, 121.58), ("1", 218.69, 121.58), ("가", 227.93, 121.58), ("1", 242.93, 121.58), ("가", 251.69, 121.58), ("A", 266.69, 121.58), ("1", 282.40, 121.58), ("가", 298.63, 121.58), ("가", 72.02, 137.18), ("(", 84.02, 137.18), (")", 90.37, 137.18), ("가", 93.98, 137.18), ("가", 108.74, 137.18), (".", 120.74, 137.18), ("가", 126.50, 137.18), (",", 138.50, 137.18), ("가", 144.26, 137.18), ("!", 156.26, 137.18), ("가", 163.01, 137.18), ("%", 175.01, 137.18), ("%", 186.28, 137.18), ("가", 194.69, 137.18), ("가", 209.45, 137.18), ("$", 221.45, 137.18), ("$", 230.32, 137.18), ("가", 236.45, 137.18), ("가", 251.09, 137.18), ("-", 263.09, 137.18), ("-", 269.47, 137.18), ("가", 273.19, 137.18), ("가", 287.95, 137.18), ("/", 299.83, 137.18), ("/", 307.27, 137.18), ("가", 311.83, 137.18), ("가", 326.59, 137.18), ("&", 338.59, 137.18), ("가", 349.51, 137.18), ("@", 361.51, 137.18), ("가", 374.95, 137.18), ("#", 386.98, 137.18), ("가", 395.74, 137.18), (":", 407.74, 137.18), ("가", 413.62, 137.18), ("\"", 425.62, 137.18), ("\"", 433.06, 137.18), ("가", 437.86, 137.18), ("漢", 72.02, 152.78), ("A", 87.02, 152.78), ("A", 96.73, 152.78), ("漢", 106.82, 152.78), ("あ", 121.58, 152.78), ("A", 136.58, 152.78), ("A", 146.18, 152.78), ("あ", 156.26, 152.78), ("漢", 171.05, 152.78), ("1", 186.05, 152.78), ("가", 194.69, 152.78), ("가", 221.45, 152.78), ("Ａ", 233.45, 152.78), ("Ａ", 248.21, 152.78), ("가", 260.21, 152.78), ("ㄱ", 274.99, 152.78), ("A", 289.99, 152.78), ("A", 299.58, 152.78), ("ㄱ", 309.55, 152.78), ("A", 72.02, 167.42), ("l", 112.93, 167.42)]),
        ("sw/de0_dnNone", &[("가", 72.02, 109.34), ("A", 84.02, 109.34), ("A", 95.69, 109.34), ("가", 104.30, 109.34), ("가", 119.30, 109.34), ("a", 131.30, 109.34), ("a", 139.58, 109.34), ("가", 144.86, 109.34), ("한", 159.86, 109.34), ("W", 184.01, 109.34), ("W", 214.39, 109.34), ("한", 241.73, 109.34), ("가", 268.73, 109.34), ("é", 280.75, 109.34), ("é", 289.03, 109.34), ("가", 294.31, 109.34), ("가", 309.31, 109.34), ("Ω", 321.31, 109.34), ("Ω", 333.23, 109.34), ("가", 342.07, 109.34), ("가", 357.07, 109.34), ("Ж", 369.07, 109.34), ("Ж", 382.86, 109.34), ("가", 393.70, 109.34), ("가", 408.70, 109.34), ("A", 420.70, 109.34), ("가", 429.34, 109.34), ("가", 72.02, 130.10), ("1", 87.02, 130.10), ("1", 96.02, 130.10), ("가", 104.42, 130.10), ("가", 119.42, 130.10), ("1", 134.42, 130.10), ("1", 149.42, 130.10), ("가", 163.85, 130.10), ("가", 178.85, 130.10), ("1", 193.85, 130.10), ("가", 202.25, 130.10), ("1", 217.25, 130.10), ("가", 225.65, 130.10), ("1", 240.65, 130.10), ("가", 249.65, 130.10), ("A", 261.65, 130.10), ("1", 279.31, 130.10), ("가", 293.95, 130.10), ("A", 72.02, 146.54), ("l", 112.93, 146.54)]),
        ("sw/deNone_dn0", &[("가", 72.02, 109.34), ("A", 87.02, 109.34), ("A", 98.69, 109.34), ("가", 109.70, 109.34), ("가", 124.70, 109.34), ("a", 139.70, 109.34), ("a", 147.98, 109.34), ("가", 155.66, 109.34), ("한", 170.69, 109.34), ("W", 197.81, 109.34), ("W", 228.19, 109.34), ("한", 257.93, 109.34), ("가", 284.95, 109.34), ("é", 299.95, 109.34), ("é", 308.23, 109.34), ("가", 315.91, 109.34), ("가", 330.91, 109.34), ("Ω", 345.91, 109.34), ("Ω", 357.83, 109.34), ("가", 369.07, 109.34), ("가", 384.10, 109.34), ("Ж", 399.10, 109.34), ("Ж", 412.89, 109.34), ("가", 426.10, 109.34), ("가", 441.10, 109.34), ("A", 456.10, 109.34), ("가", 467.14, 109.34), ("가", 72.02, 130.10), ("1", 84.02, 130.10), ("1", 93.02, 130.10), ("가", 99.02, 130.10), ("가", 114.02, 130.10), ("1", 126.02, 130.10), ("1", 141.02, 130.10), ("가", 153.02, 130.10), ("가", 168.05, 130.10), ("1", 180.05, 130.10), ("가", 186.05, 130.10), ("1", 201.05, 130.10), ("가", 207.05, 130.10), ("1", 219.05, 130.10), ("가", 228.05, 130.10), ("A", 243.05, 130.10), ("1", 260.71, 130.10), ("가", 277.75, 130.10), ("A", 72.02, 146.54), ("l", 112.93, 146.54)]),
        ("sw/de0_dn0", &[("가", 72.02, 109.34), ("A", 84.02, 109.34), ("A", 95.69, 109.34), ("가", 104.30, 109.34), ("가", 119.30, 109.34), ("a", 131.30, 109.34), ("a", 139.58, 109.34), ("가", 144.86, 109.34), ("한", 159.86, 109.34), ("W", 184.01, 109.34), ("W", 214.39, 109.34), ("한", 241.73, 109.34), ("가", 268.73, 109.34), ("é", 280.75, 109.34), ("é", 289.03, 109.34), ("가", 294.31, 109.34), ("가", 309.31, 109.34), ("Ω", 321.31, 109.34), ("Ω", 333.23, 109.34), ("가", 342.07, 109.34), ("가", 357.07, 109.34), ("Ж", 369.07, 109.34), ("Ж", 382.86, 109.34), ("가", 393.70, 109.34), ("가", 408.70, 109.34), ("A", 420.70, 109.34), ("가", 429.34, 109.34), ("가", 72.02, 130.10), ("1", 84.02, 130.10), ("1", 93.02, 130.10), ("가", 99.02, 130.10), ("가", 114.02, 130.10), ("1", 126.02, 130.10), ("1", 141.02, 130.10), ("가", 153.02, 130.10), ("가", 168.05, 130.10), ("1", 180.05, 130.10), ("가", 186.05, 130.10), ("1", 201.05, 130.10), ("가", 207.05, 130.10), ("1", 219.05, 130.10), ("가", 228.05, 130.10), ("A", 240.05, 130.10), ("1", 257.71, 130.10), ("가", 272.35, 130.10), ("A", 72.02, 146.54), ("l", 112.93, 146.54)]),
        ("sw/de1_dn1", &[("가", 72.02, 109.34), ("A", 87.02, 109.34), ("A", 98.69, 109.34), ("가", 109.70, 109.34), ("가", 124.70, 109.34), ("a", 139.70, 109.34), ("a", 147.98, 109.34), ("가", 155.66, 109.34), ("한", 170.69, 109.34), ("W", 197.81, 109.34), ("W", 228.19, 109.34), ("한", 257.93, 109.34), ("가", 284.95, 109.34), ("é", 299.95, 109.34), ("é", 308.23, 109.34), ("가", 315.91, 109.34), ("가", 330.91, 109.34), ("Ω", 345.91, 109.34), ("Ω", 357.83, 109.34), ("가", 369.07, 109.34), ("가", 384.10, 109.34), ("Ж", 399.10, 109.34), ("Ж", 412.89, 109.34), ("가", 426.10, 109.34), ("가", 441.10, 109.34), ("A", 456.10, 109.34), ("가", 467.14, 109.34), ("가", 72.02, 130.10), ("1", 87.02, 130.10), ("1", 96.02, 130.10), ("가", 104.42, 130.10), ("가", 119.42, 130.10), ("1", 134.42, 130.10), ("1", 149.42, 130.10), ("가", 163.85, 130.10), ("가", 178.85, 130.10), ("1", 193.85, 130.10), ("가", 202.25, 130.10), ("1", 217.25, 130.10), ("가", 225.65, 130.10), ("1", 240.65, 130.10), ("가", 249.65, 130.10), ("A", 264.65, 130.10), ("1", 282.31, 130.10), ("가", 299.35, 130.10), ("A", 72.02, 146.54), ("l", 112.93, 146.54)]),
        ("sw/default_de0_dn0", &[("가", 72.02, 109.34), ("A", 84.02, 109.34), ("A", 95.69, 109.34), ("가", 104.30, 109.34), ("가", 119.30, 109.34), ("a", 131.30, 109.34), ("a", 139.58, 109.34), ("가", 144.86, 109.34), ("한", 159.86, 109.34), ("W", 184.01, 109.34), ("W", 214.39, 109.34), ("한", 241.73, 109.34), ("가", 268.73, 109.34), ("é", 280.75, 109.34), ("é", 289.03, 109.34), ("가", 294.31, 109.34), ("가", 309.31, 109.34), ("Ω", 321.31, 109.34), ("Ω", 333.23, 109.34), ("가", 342.07, 109.34), ("가", 357.07, 109.34), ("Ж", 369.07, 109.34), ("Ж", 382.86, 109.34), ("가", 393.70, 109.34), ("가", 408.70, 109.34), ("A", 420.70, 109.34), ("가", 429.34, 109.34), ("가", 72.02, 130.10), ("1", 84.02, 130.10), ("1", 93.02, 130.10), ("가", 99.02, 130.10), ("가", 114.02, 130.10), ("1", 126.02, 130.10), ("1", 141.02, 130.10), ("가", 153.02, 130.10), ("가", 168.05, 130.10), ("1", 180.05, 130.10), ("가", 186.05, 130.10), ("1", 201.05, 130.10), ("가", 207.05, 130.10), ("1", 219.05, 130.10), ("가", 228.05, 130.10), ("A", 240.05, 130.10), ("1", 257.71, 130.10), ("가", 272.35, 130.10), ("A", 72.02, 146.54), ("l", 112.93, 146.54)]),
        ("sw/pstyle0", &[("가", 72.02, 109.34), ("A", 84.02, 109.34), ("A", 95.69, 109.34), ("가", 104.30, 109.34), ("가", 119.30, 109.34), ("a", 131.30, 109.34), ("a", 139.58, 109.34), ("가", 144.86, 109.34), ("한", 159.86, 109.34), ("W", 184.01, 109.34), ("W", 214.39, 109.34), ("한", 241.73, 109.34), ("가", 268.73, 109.34), ("é", 280.75, 109.34), ("é", 289.03, 109.34), ("가", 294.31, 109.34), ("가", 309.31, 109.34), ("Ω", 321.31, 109.34), ("Ω", 333.23, 109.34), ("가", 342.07, 109.34), ("가", 357.07, 109.34), ("Ж", 369.07, 109.34), ("Ж", 382.86, 109.34), ("가", 393.70, 109.34), ("가", 408.70, 109.34), ("A", 420.70, 109.34), ("가", 429.34, 109.34), ("가", 72.02, 130.10), ("1", 84.02, 130.10), ("1", 93.02, 130.10), ("가", 99.02, 130.10), ("가", 114.02, 130.10), ("1", 126.02, 130.10), ("1", 141.02, 130.10), ("가", 153.02, 130.10), ("가", 168.05, 130.10), ("1", 180.05, 130.10), ("가", 186.05, 130.10), ("1", 201.05, 130.10), ("가", 207.05, 130.10), ("1", 219.05, 130.10), ("가", 228.05, 130.10), ("A", 240.05, 130.10), ("1", 257.71, 130.10), ("가", 272.35, 130.10), ("A", 72.02, 146.54), ("l", 112.93, 146.54)]),
        ("sw/pstyle0_direct1", &[("가", 72.02, 109.34), ("A", 87.02, 109.34), ("A", 98.69, 109.34), ("가", 109.70, 109.34), ("가", 124.70, 109.34), ("a", 139.70, 109.34), ("a", 147.98, 109.34), ("가", 155.66, 109.34), ("한", 170.69, 109.34), ("W", 197.81, 109.34), ("W", 228.19, 109.34), ("한", 257.93, 109.34), ("가", 284.95, 109.34), ("é", 299.95, 109.34), ("é", 308.23, 109.34), ("가", 315.91, 109.34), ("가", 330.91, 109.34), ("Ω", 345.91, 109.34), ("Ω", 357.83, 109.34), ("가", 369.07, 109.34), ("가", 384.10, 109.34), ("Ж", 399.10, 109.34), ("Ж", 412.89, 109.34), ("가", 426.10, 109.34), ("가", 441.10, 109.34), ("A", 456.10, 109.34), ("가", 467.14, 109.34), ("가", 72.02, 130.10), ("1", 87.02, 130.10), ("1", 96.02, 130.10), ("가", 104.42, 130.10), ("가", 119.42, 130.10), ("1", 134.42, 130.10), ("1", 149.42, 130.10), ("가", 163.85, 130.10), ("가", 178.85, 130.10), ("1", 193.85, 130.10), ("가", 202.25, 130.10), ("1", 217.25, 130.10), ("가", 225.65, 130.10), ("1", 240.65, 130.10), ("가", 249.65, 130.10), ("A", 264.65, 130.10), ("1", 282.31, 130.10), ("가", 299.35, 130.10), ("A", 72.02, 146.54), ("l", 112.93, 146.54)]),
        ("lang/ja-JP", &[("가", 72.02, 109.34), ("A", 87.02, 109.34), ("A", 98.69, 109.34), ("가", 109.70, 109.34), ("가", 124.70, 109.34), ("a", 139.70, 109.34), ("a", 147.98, 109.34), ("가", 155.66, 109.34), ("한", 170.69, 109.34), ("W", 197.81, 109.34), ("W", 228.19, 109.34), ("한", 257.93, 109.34), ("가", 284.95, 109.34), ("é", 299.95, 109.34), ("é", 308.23, 109.34), ("가", 315.91, 109.34), ("가", 330.91, 109.34), ("Ω", 345.91, 109.34), ("Ω", 357.83, 109.34), ("가", 369.07, 109.34), ("가", 384.10, 109.34), ("Ж", 399.10, 109.34), ("Ж", 412.89, 109.34), ("가", 426.10, 109.34), ("가", 441.10, 109.34), ("A", 456.10, 109.34), ("가", 467.14, 109.34), ("가", 72.02, 130.10), ("1", 87.02, 130.10), ("1", 96.02, 130.10), ("가", 104.42, 130.10), ("가", 119.42, 130.10), ("1", 134.42, 130.10), ("1", 149.42, 130.10), ("가", 163.85, 130.10), ("가", 178.85, 130.10), ("1", 193.85, 130.10), ("가", 202.25, 130.10), ("1", 217.25, 130.10), ("가", 225.65, 130.10), ("1", 240.65, 130.10), ("가", 249.65, 130.10), ("A", 264.65, 130.10), ("1", 282.31, 130.10), ("가", 299.35, 130.10), ("漢", 72.02, 150.86), ("A", 87.02, 150.86), ("A", 98.69, 150.86), ("漢", 109.70, 150.86), ("あ", 124.70, 150.86), ("A", 139.70, 150.86), ("A", 151.36, 150.86), ("あ", 162.41, 150.86), ("漢", 177.41, 150.86), ("1", 192.53, 150.86), ("가", 201.53, 150.86), ("가", 228.53, 150.86), ("Ａ", 240.53, 150.86), ("Ａ", 255.53, 150.86), ("가", 267.53, 150.86), ("ㄱ", 282.55, 150.86), ("A", 297.55, 150.86), ("A", 309.21, 150.86), ("ㄱ", 320.23, 150.86), ("A", 72.02, 167.18), ("l", 112.93, 167.18)]),
        ("lang/zh-CN", &[("가", 72.02, 109.34), ("A", 87.02, 109.34), ("A", 98.69, 109.34), ("가", 109.70, 109.34), ("가", 124.70, 109.34), ("a", 139.70, 109.34), ("a", 147.98, 109.34), ("가", 155.66, 109.34), ("한", 170.69, 109.34), ("W", 197.81, 109.34), ("W", 228.19, 109.34), ("한", 257.93, 109.34), ("가", 284.95, 109.34), ("é", 299.95, 109.34), ("é", 308.23, 109.34), ("가", 315.91, 109.34), ("가", 330.91, 109.34), ("Ω", 345.91, 109.34), ("Ω", 357.83, 109.34), ("가", 369.07, 109.34), ("가", 384.10, 109.34), ("Ж", 399.10, 109.34), ("Ж", 412.89, 109.34), ("가", 426.10, 109.34), ("가", 441.10, 109.34), ("A", 456.10, 109.34), ("가", 467.14, 109.34), ("가", 72.02, 130.10), ("1", 87.02, 130.10), ("1", 96.02, 130.10), ("가", 104.42, 130.10), ("가", 119.42, 130.10), ("1", 134.42, 130.10), ("1", 149.42, 130.10), ("가", 163.85, 130.10), ("가", 178.85, 130.10), ("1", 193.85, 130.10), ("가", 202.25, 130.10), ("1", 217.25, 130.10), ("가", 225.65, 130.10), ("1", 240.65, 130.10), ("가", 249.65, 130.10), ("A", 264.65, 130.10), ("1", 282.31, 130.10), ("가", 299.35, 130.10), ("漢", 72.02, 150.86), ("A", 87.02, 150.86), ("A", 98.69, 150.86), ("漢", 109.70, 150.86), ("あ", 124.70, 150.86), ("A", 139.70, 150.86), ("A", 151.36, 150.86), ("あ", 162.41, 150.86), ("漢", 177.41, 150.86), ("1", 192.53, 150.86), ("가", 201.53, 150.86), ("가", 228.53, 150.86), ("Ａ", 240.53, 150.86), ("Ａ", 255.53, 150.86), ("가", 267.53, 150.86), ("ㄱ", 282.55, 150.86), ("A", 297.55, 150.86), ("A", 309.21, 150.86), ("ㄱ", 320.23, 150.86), ("A", 72.02, 167.18), ("l", 112.93, 167.18)]),
        ("lang/default_en", &[("가", 72.02, 109.34), ("A", 87.02, 109.34), ("A", 98.69, 109.34), ("가", 109.70, 109.34), ("가", 124.70, 109.34), ("a", 139.70, 109.34), ("a", 147.98, 109.34), ("가", 155.66, 109.34), ("한", 170.69, 109.34), ("W", 197.81, 109.34), ("W", 228.19, 109.34), ("한", 257.93, 109.34), ("가", 284.95, 109.34), ("é", 299.95, 109.34), ("é", 308.23, 109.34), ("가", 315.91, 109.34), ("가", 330.91, 109.34), ("Ω", 345.91, 109.34), ("Ω", 357.83, 109.34), ("가", 369.07, 109.34), ("가", 384.10, 109.34), ("Ж", 399.10, 109.34), ("Ж", 412.89, 109.34), ("가", 426.10, 109.34), ("가", 441.10, 109.34), ("A", 456.10, 109.34), ("가", 467.14, 109.34), ("가", 72.02, 130.10), ("1", 87.02, 130.10), ("1", 96.02, 130.10), ("가", 104.42, 130.10), ("가", 119.42, 130.10), ("1", 134.42, 130.10), ("1", 149.42, 130.10), ("가", 163.85, 130.10), ("가", 178.85, 130.10), ("1", 193.85, 130.10), ("가", 202.25, 130.10), ("1", 217.25, 130.10), ("가", 225.65, 130.10), ("1", 240.65, 130.10), ("가", 249.65, 130.10), ("A", 264.65, 130.10), ("1", 282.31, 130.10), ("가", 299.35, 130.10), ("漢", 72.02, 150.86), ("A", 87.02, 150.86), ("A", 98.69, 150.86), ("漢", 109.70, 150.86), ("あ", 124.70, 150.86), ("A", 139.70, 150.86), ("A", 151.36, 150.86), ("あ", 162.41, 150.86), ("漢", 177.41, 150.86), ("1", 192.53, 150.86), ("가", 201.53, 150.86), ("가", 228.53, 150.86), ("Ａ", 240.53, 150.86), ("Ａ", 255.53, 150.86), ("가", 267.53, 150.86), ("ㄱ", 282.55, 150.86), ("A", 297.55, 150.86), ("A", 309.21, 150.86), ("ㄱ", 320.23, 150.86), ("A", 72.02, 167.18), ("l", 112.93, 167.18)]),
        ("compat/14", &[("가", 72.02, 109.34), ("A", 87.02, 109.34), ("A", 98.69, 109.34), ("가", 109.70, 109.34), ("가", 124.70, 109.34), ("a", 139.70, 109.34), ("a", 147.98, 109.34), ("가", 155.66, 109.34), ("한", 170.69, 109.34), ("W", 197.81, 109.34), ("W", 228.19, 109.34), ("한", 257.93, 109.34), ("가", 284.95, 109.34), ("é", 299.95, 109.34), ("é", 308.23, 109.34), ("가", 315.91, 109.34), ("가", 330.91, 109.34), ("Ω", 345.91, 109.34), ("Ω", 357.83, 109.34), ("가", 369.07, 109.34), ("가", 384.10, 109.34), ("Ж", 399.10, 109.34), ("Ж", 412.89, 109.34), ("가", 426.10, 109.34), ("가", 441.10, 109.34), ("A", 456.10, 109.34), ("가", 467.14, 109.34), ("가", 72.02, 130.10), ("1", 87.02, 130.10), ("1", 96.02, 130.10), ("가", 104.42, 130.10), ("가", 119.42, 130.10), ("1", 134.42, 130.10), ("1", 149.42, 130.10), ("가", 163.85, 130.10), ("가", 178.85, 130.10), ("1", 193.85, 130.10), ("가", 202.25, 130.10), ("1", 217.25, 130.10), ("가", 225.65, 130.10), ("1", 240.65, 130.10), ("가", 249.65, 130.10), ("A", 264.65, 130.10), ("1", 282.31, 130.10), ("가", 299.35, 130.10), ("가", 72.02, 150.86), ("(", 84.02, 150.86), (")", 91.02, 150.86), ("가", 94.94, 150.86), ("가", 109.94, 150.86), (".", 121.94, 150.86), ("가", 127.94, 150.86), (",", 139.94, 150.86), ("가", 145.94, 150.86), ("!", 157.94, 150.86), ("가", 164.93, 150.86), ("%", 176.93, 150.86), ("%", 190.00, 150.86), ("가", 199.97, 150.86), ("가", 214.97, 150.86), ("$", 226.97, 150.86), ("$", 235.97, 150.86), ("가", 241.97, 150.86), ("가", 256.97, 150.86), ("-", 268.97, 150.86), ("-", 275.95, 150.86), ("가", 279.91, 150.86), ("가", 294.91, 150.86), ("/", 306.91, 150.86), ("/", 313.38, 150.86), ("가", 316.75, 150.86), ("가", 331.75, 150.86), ("&", 343.75, 150.86), ("가", 355.99, 150.86), ("@", 367.99, 150.86), ("가", 382.06, 150.86), ("#", 394.06, 150.86), ("가", 403.06, 150.86), (":", 415.06, 150.86), ("가", 421.54, 150.86), ("\"", 433.54, 150.86), ("\"", 441.45, 150.86), ("가", 446.26, 150.86), ("漢", 72.02, 171.50), ("A", 87.02, 171.50), ("A", 98.69, 171.50), ("漢", 109.70, 171.50), ("あ", 124.70, 171.50), ("A", 139.70, 171.50), ("A", 151.36, 171.50), ("あ", 162.41, 171.50), ("漢", 177.41, 171.50), ("1", 192.53, 171.50), ("가", 201.53, 171.50), ("가", 228.53, 171.50), ("Ａ", 240.53, 171.50), ("Ａ", 255.53, 171.50), ("가", 267.53, 171.50), ("ㄱ", 282.55, 171.50), ("A", 297.55, 171.50), ("A", 309.21, 171.50), ("ㄱ", 320.23, 171.50), ("A", 72.02, 187.94), ("l", 112.93, 187.94)]),
        ("compat/11", &[("가", 72.02, 109.34), ("A", 87.02, 109.34), ("A", 98.69, 109.34), ("가", 109.70, 109.34), ("가", 124.70, 109.34), ("a", 139.70, 109.34), ("a", 147.98, 109.34), ("가", 155.66, 109.34), ("한", 170.69, 109.34), ("W", 197.81, 109.34), ("W", 228.19, 109.34), ("한", 257.93, 109.34), ("가", 284.95, 109.34), ("é", 299.95, 109.34), ("é", 308.23, 109.34), ("가", 315.91, 109.34), ("가", 330.91, 109.34), ("Ω", 345.91, 109.34), ("Ω", 357.83, 109.34), ("가", 369.07, 109.34), ("가", 384.10, 109.34), ("Ж", 399.10, 109.34), ("Ж", 412.89, 109.34), ("가", 426.10, 109.34), ("가", 441.10, 109.34), ("A", 456.10, 109.34), ("가", 467.14, 109.34), ("가", 72.02, 130.10), ("1", 87.02, 130.10), ("1", 96.02, 130.10), ("가", 104.42, 130.10), ("가", 119.42, 130.10), ("1", 134.42, 130.10), ("1", 149.42, 130.10), ("가", 163.85, 130.10), ("가", 178.85, 130.10), ("1", 193.85, 130.10), ("가", 202.25, 130.10), ("1", 217.25, 130.10), ("가", 225.65, 130.10), ("1", 240.65, 130.10), ("가", 249.65, 130.10), ("A", 264.65, 130.10), ("1", 282.31, 130.10), ("가", 299.35, 130.10), ("가", 72.02, 150.86), ("(", 84.02, 150.86), (")", 91.02, 150.86), ("가", 94.94, 150.86), ("가", 109.94, 150.86), (".", 121.94, 150.86), ("가", 127.94, 150.86), (",", 139.94, 150.86), ("가", 145.94, 150.86), ("!", 157.94, 150.86), ("가", 164.93, 150.86), ("%", 176.93, 150.86), ("%", 190.00, 150.86), ("가", 199.97, 150.86), ("가", 214.97, 150.86), ("$", 226.97, 150.86), ("$", 235.97, 150.86), ("가", 241.97, 150.86), ("가", 256.97, 150.86), ("-", 268.97, 150.86), ("-", 275.95, 150.86), ("가", 279.91, 150.86), ("가", 294.91, 150.86), ("/", 306.91, 150.86), ("/", 313.38, 150.86), ("가", 316.75, 150.86), ("가", 331.75, 150.86), ("&", 343.75, 150.86), ("가", 355.99, 150.86), ("@", 367.99, 150.86), ("가", 382.06, 150.86), ("#", 394.06, 150.86), ("가", 403.06, 150.86), (":", 415.06, 150.86), ("가", 421.54, 150.86), ("\"", 433.54, 150.86), ("\"", 441.45, 150.86), ("가", 446.26, 150.86), ("漢", 72.02, 171.50), ("A", 87.02, 171.50), ("A", 98.69, 171.50), ("漢", 109.70, 171.50), ("あ", 124.70, 171.50), ("A", 139.70, 171.50), ("A", 151.36, 171.50), ("あ", 162.41, 171.50), ("漢", 177.41, 171.50), ("1", 192.53, 171.50), ("가", 201.53, 171.50), ("가", 228.53, 171.50), ("Ａ", 240.53, 171.50), ("Ａ", 255.53, 171.50), ("가", 267.53, 171.50), ("ㄱ", 282.55, 171.50), ("A", 297.55, 171.50), ("A", 309.21, 171.50), ("ㄱ", 320.23, 171.50), ("A", 72.02, 187.94), ("l", 112.93, 187.94)]),
        ("font/L_ari", &[("가", 72.02, 109.34), ("A", 87.02, 109.34), ("A", 98.39, 109.34), ("가", 109.10, 109.34), ("가", 124.46, 109.34), ("a", 139.46, 109.34), ("a", 149.40, 109.34), ("가", 158.78, 109.34), ("한", 174.17, 109.34), ("W", 200.81, 109.34), ("W", 232.84, 109.34), ("한", 264.53, 109.34), ("가", 291.91, 109.34), ("é", 306.79, 109.34), ("é", 316.85, 109.34), ("가", 326.23, 109.34), ("가", 341.59, 109.34), ("Ω", 356.59, 109.34), ("Ω", 368.81, 109.34), ("가", 380.50, 109.34), ("가", 395.86, 109.34), ("Ж", 410.86, 109.34), ("Ж", 425.14, 109.34), ("가", 438.82, 109.34), ("가", 454.18, 109.34), ("A", 469.18, 109.34), ("가", 479.86, 109.34), ("가", 72.02, 130.10), ("1", 87.02, 130.10), ("1", 97.07, 130.10), ("가", 106.46, 130.10), ("가", 121.82, 130.10), ("1", 136.82, 130.10), ("1", 153.46, 130.10), ("가", 169.49, 130.10), ("가", 184.73, 130.10), ("1", 199.73, 130.10), ("가", 209.09, 130.10), ("1", 224.45, 130.10), ("가", 233.81, 130.10), ("1", 248.81, 130.10), ("가", 258.89, 130.10), ("A", 273.79, 130.10), ("1", 291.77, 130.10), ("가", 309.07, 130.10), ("A", 72.02, 146.54), ("l", 112.93, 146.54)]),
        ("font/L_cam", &[("가", 72.02, 109.34), ("A", 87.02, 109.34), ("A", 97.10, 109.34), ("가", 108.26, 109.34), ("가", 122.90, 109.34), ("a", 137.90, 109.34), ("a", 146.40, 109.34), ("가", 156.02, 109.34), ("한", 170.69, 109.34), ("W", 197.69, 109.34), ("W", 229.25, 109.34), ("한", 262.01, 109.34), ("가", 288.67, 109.34), ("é", 303.79, 109.34), ("é", 312.31, 109.34), ("가", 321.91, 109.34), ("가", 336.55, 109.34), ("Ω", 351.55, 109.34), ("Ω", 362.34, 109.34), ("가", 374.23, 109.34), ("가", 388.90, 109.34), ("Ж", 403.90, 109.34), ("Ж", 417.46, 109.34), ("가", 432.22, 109.34), ("가", 446.86, 109.34), ("A", 461.86, 109.34), ("가", 473.02, 109.34), ("가", 72.02, 130.10), ("1", 87.02, 130.10), ("1", 96.26, 130.10), ("가", 106.58, 130.10), ("가", 121.22, 130.10), ("1", 136.22, 130.10), ("1", 152.17, 130.10), ("가", 169.13, 130.10), ("가", 183.89, 130.10), ("1", 198.89, 130.10), ("가", 209.21, 130.10), ("1", 223.85, 130.10), ("가", 234.17, 130.10), ("1", 249.17, 130.10), ("가", 258.41, 130.10), ("A", 273.43, 130.10), ("1", 290.22, 130.10), ("가", 308.11, 130.10), ("A", 72.02, 146.54), ("l", 112.93, 146.54)]),
        ("font/L_cou", &[("가", 72.02, 109.34), ("A", 87.02, 109.34), ("A", 101.42, 109.34), ("가", 112.22, 109.34), ("가", 131.42, 109.34), ("a", 146.42, 109.34), ("a", 160.82, 109.34), ("가", 171.65, 109.34), ("한", 190.85, 109.34), ("W", 217.85, 109.34), ("W", 253.85, 109.34), ("한", 286.27, 109.34), ("가", 317.47, 109.34), ("é", 332.47, 109.34), ("é", 346.87, 109.34), ("가", 357.67, 109.34), ("가", 376.87, 109.34), ("Ω", 391.90, 109.34), ("Ω", 406.30, 109.34), ("가", 417.10, 109.34), ("가", 436.30, 109.34), ("Ж", 451.30, 109.34), ("Ж", 465.70, 109.34), ("가", 476.50, 109.34), ("가", 72.02, 130.10), ("A", 87.02, 130.10), ("가", 97.82, 130.10), ("가", 72.02, 150.86), ("1", 87.02, 150.86), ("1", 101.42, 150.86), ("가", 112.22, 150.86), ("가", 131.42, 150.86), ("1", 146.42, 150.86), ("1", 168.02, 150.86), ("가", 186.05, 150.86), ("가", 205.25, 150.86), ("1", 220.25, 150.86), ("가", 231.05, 150.86), ("1", 250.25, 150.86), ("가", 261.05, 150.86), ("1", 276.07, 150.86), ("가", 290.47, 150.86), ("A", 305.47, 150.86), ("1", 327.07, 150.86), ("가", 345.07, 150.86), ("A", 72.02, 167.18), ("l", 112.93, 167.18)]),
        ("font/L_geo", &[("가", 72.02, 109.34), ("A", 87.02, 109.34), ("A", 97.94, 109.34), ("가", 108.62, 109.34), ("가", 123.50, 109.34), ("a", 138.50, 109.34), ("a", 147.39, 109.34), ("가", 156.02, 109.34), ("한", 171.05, 109.34), ("W", 198.17, 109.34), ("W", 231.05, 109.34), ("한", 263.69, 109.34), ("가", 290.59, 109.34), ("é", 305.59, 109.34), ("é", 314.24, 109.34), ("가", 322.63, 109.34), ("가", 337.51, 109.34), ("Ω", 352.51, 109.34), ("Ω", 364.75, 109.34), ("가", 376.75, 109.34), ("가", 391.66, 109.34), ("Ж", 406.66, 109.34), ("Ж", 421.52, 109.34), ("가", 435.94, 109.34), ("가", 450.82, 109.34), ("A", 465.82, 109.34), ("가", 476.50, 109.34), ("가", 72.02, 130.10), ("1", 87.02, 130.10), ("1", 95.08, 130.10), ("가", 102.86, 130.10), ("가", 117.74, 130.10), ("1", 132.74, 130.10), ("1", 147.50, 130.10), ("가", 162.05, 130.10), ("가", 176.93, 130.10), ("1", 191.93, 130.10), ("가", 199.73, 130.10), ("1", 214.61, 130.10), ("가", 222.41, 130.10), ("1", 237.41, 130.10), ("가", 245.45, 130.10), ("A", 260.45, 130.10), ("1", 276.55, 130.10), ("가", 292.39, 130.10), ("A", 72.02, 146.54), ("l", 112.93, 146.54)]),
        ("font/L_gul", &[("가", 72.02, 109.34), ("A", 87.02, 109.34), ("A", 98.81, 109.34), ("가", 109.58, 109.34), ("가", 125.54, 109.34), ("a", 140.54, 109.34), ("a", 151.22, 109.34), ("가", 160.97, 109.34), ("한", 176.93, 109.34), ("W", 204.05, 109.34), ("W", 237.29, 109.34), ("한", 269.59, 109.34), ("가", 297.55, 109.34), ("é", 312.55, 109.34), ("é", 323.47, 109.34), ("가", 333.43, 109.34), ("가", 349.39, 109.34), ("Ω", 364.39, 109.34), ("Ω", 377.49, 109.34), ("가", 389.50, 109.34), ("가", 405.58, 109.34), ("Ж", 420.58, 109.34), ("Ж", 436.20, 109.34), ("가", 450.82, 109.34), ("가", 466.78, 109.34), ("A", 481.78, 109.34), ("가", 492.60, 109.34), ("가", 72.02, 130.10), ("1", 87.02, 130.10), ("1", 97.86, 130.10), ("가", 107.66, 130.10), ("가", 123.62, 130.10), ("1", 138.74, 130.10), ("1", 156.52, 130.10), ("가", 173.33, 130.10), ("가", 189.41, 130.10), ("1", 204.41, 130.10), ("가", 214.25, 130.10), ("1", 230.21, 130.10), ("가", 240.05, 130.10), ("1", 255.17, 130.10), ("가", 265.97, 130.10), ("A", 280.99, 130.10), ("1", 299.69, 130.10), ("가", 317.47, 130.10), ("A", 72.02, 146.54), ("l", 112.93, 146.54)]),
        ("sp/k2", &[("가", 72.02, 109.34), ("A", 87.02, 109.34), ("A", 97.22, 109.34), ("가", 108.26, 109.34), ("가", 123.26, 109.34), ("a", 138.38, 109.34), ("a", 146.66, 109.34), ("가", 154.34, 109.34), ("한", 169.37, 109.34), ("W", 196.49, 109.34), ("W", 225.65, 109.34), ("한", 254.45, 109.34), ("가", 281.47, 109.34), ("é", 296.47, 109.34), ("é", 304.75, 109.34), ("가", 312.43, 109.34), ("가", 327.43, 109.34), ("Ω", 342.43, 109.34), ("Ω", 354.35, 109.34), ("가", 365.59, 109.34), ("가", 380.62, 109.34), ("Ж", 395.62, 109.34), ("Ж", 409.41, 109.34), ("가", 422.62, 109.34), ("가", 437.62, 109.34), ("A", 452.62, 109.34), ("가", 463.66, 109.34), ("가", 72.02, 130.10), ("1", 87.02, 130.10), ("1", 96.02, 130.10), ("가", 104.42, 130.10), ("가", 119.42, 130.10), ("1", 134.42, 130.10), ("1", 149.42, 130.10), ("가", 163.85, 130.10), ("가", 178.85, 130.10), ("1", 193.85, 130.10), ("가", 202.25, 130.10), ("1", 217.25, 130.10), ("가", 225.65, 130.10), ("1", 240.65, 130.10), ("가", 249.65, 130.10), ("A", 264.65, 130.10), ("1", 282.31, 130.10), ("가", 299.35, 130.10), ("A", 72.02, 146.54), ("l", 112.93, 146.54)]),
    ];
    for (id, expected) in cases {
        check_asp_case(id, expected);
    }
}

/// Word 16's space between East Asian and Latin text at a run boundary (word-autospace-model.md §4.4; word-autospace-model.jsonl, the
/// origin of each word's first character and of each character after an East Asian/other switch): as inside a run whatever the two
/// runs' formatting (bold, another font), at the size and in the font of the left character (20 pt on either side).
#[test]
fn word_16_spaces_east_asian_text_from_latin_text_across_runs() {
    let cases: &[(&str, &[(&str, f64, f64)])] = &[
        ("runs/same", &[("가", 72.02, 109.34), ("A", 87.02, 109.34), ("A", 98.69, 109.34), ("가", 109.70, 109.34), ("가", 124.70, 109.34), ("1", 139.70, 109.34), ("1", 148.70, 109.34), ("가", 157.10, 109.34), ("한", 172.13, 109.34), ("W", 187.25, 109.34), ("W", 207.64, 109.34), ("한", 227.45, 109.34), ("A", 72.02, 125.78), ("l", 112.93, 125.78)]),
        ("runs/size_a20", &[("가", 72.02, 119.66), ("A", 97.10, 119.66), ("A", 108.74, 119.66), ("가", 127.22, 119.66), ("가", 142.22, 119.66), ("1", 167.33, 119.66), ("1", 176.21, 119.66), ("가", 190.13, 119.66), ("한", 205.13, 119.66), ("W", 230.21, 119.66), ("W", 250.49, 119.66), ("한", 283.51, 119.66), ("A", 72.02, 139.58), ("l", 112.93, 139.58)]),
        ("runs/size_b20", &[("가", 72.02, 119.66), ("A", 87.02, 119.66), ("A", 106.58, 119.66), ("가", 117.62, 119.66), ("가", 142.70, 119.66), ("1", 157.58, 119.66), ("1", 172.73, 119.66), ("가", 181.01, 119.66), ("한", 206.09, 119.66), ("W", 220.97, 119.66), ("W", 254.93, 119.66), ("한", 274.75, 119.66), ("A", 72.02, 139.58), ("l", 112.93, 139.58)]),
        ("runs/bold_b", &[("가", 72.02, 109.34), ("A", 87.02, 109.34), ("A", 98.66, 109.34), ("가", 109.70, 109.34), ("가", 124.70, 109.34), ("1", 139.70, 109.34), ("1", 148.70, 109.34), ("가", 157.10, 109.34), ("한", 172.13, 109.34), ("W", 187.25, 109.34), ("W", 208.25, 109.34), ("한", 228.05, 109.34), ("A", 72.02, 125.78), ("l", 112.93, 125.78)]),
        ("runs/mal_b", &[("가", 72.02, 109.34), ("A", 87.02, 109.34), ("A", 99.14, 109.34), ("가", 110.18, 109.34), ("가", 126.38, 109.34), ("1", 141.38, 109.34), ("1", 152.18, 109.34), ("가", 160.61, 109.34), ("한", 176.81, 109.34), ("W", 191.93, 109.34), ("W", 214.73, 109.34), ("한", 234.53, 109.34), ("A", 72.02, 125.78), ("l", 112.93, 125.78)]),
    ];
    for (id, expected) in cases {
        check_asp_case(id, expected);
    }
}

/// The document of `asp/<id>` of autospace_cases.py's second measurement (`fam_mark`, `fam_story`).
fn asp_case23(id: &str, params: &serde_json::Value) -> Vec<u8> {
    const SHORT: &str = "가A A가 가a 가1 1가";
    const REF: &str = r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r>"#;
    let r = |text: &str| r13(text, "tnr", "mal", 24, "", "");
    let p = |body: &str| para13(body, None, None, None, None);
    let between = |before_sz: &str, in_rpr: &str| {
        p(&[("가", "12", "가"), ("가", "AB", "가"), ("A", "가", "A")].iter().map(|(a, m, b)| r(a) + &r13(m, "tnr", "mal", 24, before_sz, in_rpr) + &r(&format!("{b} "))).collect::<String>())
    };
    let (sup, sub) = (r#"<w:vertAlign w:val="superscript"/>"#, r#"<w:vertAlign w:val="subscript"/>"#);
    let story = p(&r(SHORT)) + &para13(&r(SHORT), Some(0), None, None, None) + &para13(&r(SHORT), None, Some(0), None, None);
    let doc = |test: &str, header: Option<&str>, footnote: Option<&str>| {
        package5(&format!("{}{test}{}", join_b001(), line_para("AFTER line")), header, None, footnote.map(|note| ("footnote", note)))
    };
    let note = p(&r("각주"));
    let tri = |items: &[(&str, String, &str)]| p(&items.iter().map(|(a, m, b)| r(a) + m + &r(&format!("{b} "))).collect::<String>());
    let bm = |k: u32| format!(r#"<w:bookmarkStart w:id="{k}" w:name="b{k}"/><w:bookmarkEnd w:id="{k}"/>"#);
    let hid = |text: &str| r13(text, "tnr", "mal", 24, "", "<w:vanish/>");
    let simple = |instr: &str, result: &str| format!(r#"<w:fldSimple w:instr="{instr}">{}</w:fldSimple>"#, r(result));
    let fld = |kind: &str| r("FLD").replace(r#"<w:t xml:space="preserve">FLD</w:t>"#, &format!(r#"<w:fldChar w:fldCharType="{kind}"/>"#));
    let complex = |instr: &str, result: &str| {
        let instr = r("FLD").replace(r#"<w:t xml:space="preserve">FLD</w:t>"#, &format!(r#"<w:instrText xml:space="preserve">{instr}</w:instrText>"#));
        fld("begin") + &instr + &fld("separate") + &r(result) + &fld("end")
    };
    let custom = |mark: &str, in_rpr: &str| format!(r#"<w:r><w:footnoteReference w:customMarkFollows="1" w:id="1"/></w:r>{}"#, r13(mark, "tnr", "mal", 24, "", in_rpr));
    match id.strip_prefix("asp/").unwrap_or(id) {
        "mark/sup" => doc(&between("", sup), None, None),
        "mark/sub" => doc(&between("", sub), None, None),
        "mark/pos" => doc(&between(r#"<w:position w:val="12"/>"#, ""), None, None),
        "mark/sup_all" => doc(&p(&r13(SHORT, "tnr", "mal", 24, "", sup)), None, None),
        "mark/ref_ko" => doc(&p(&(r("가나") + REF + &r("다라"))), None, Some(&note)),
        "mark/ref_la" => doc(&p(&(r("ab") + REF + &r("가나"))), None, Some(&note)),
        "story/header" => doc(&p(&r("본문")), Some(&story), None),
        "story/footnote" => doc(&p(&(r("본문") + REF)), None, Some(&story)),
        "story/textbox" => doc(&p(&(r("가") + &text_box8(&story, (72, 300, 300, 150), TBX8))), None, None),
        "story/table" => {
            let table = format!(r#"<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/></w:tcPr>{story}</w:tc></w:tr></w:tbl>"#);
            doc(&(table + &p(&r("본문"))), None, None)
        }
        // autospace_cases.py `fam_between`.
        "between/bookmark" => doc(&tri(&[("가", bm(0), "A"), ("A", bm(1), "가"), ("가", bm(2), "1")]), None, None),
        "between/hidden" => doc(&tri(&[("가", hid("가"), "A"), ("A", hid("가"), "A"), ("가", hid("AB"), "가")]), None, None),
        "between/fld_simple" => doc(&tri(&[("가", simple(" PAGE ", "1"), "가"), ("가", simple(" QUOTE &quot;AB&quot; ", "AB"), "가"), ("A", simple(" QUOTE &quot;가&quot; ", "가"), "A")]), None, None),
        "between/fld" => doc(&tri(&[("가", complex(" PAGE ", "1"), "가"), ("가", complex(r#" QUOTE "AB" "#, "AB"), "가"), ("A", complex(r#" QUOTE "가" "#, "가"), "A")]), None, None),
        "mark/custom_la" => doc(&p(&(r("가나") + &custom("a", "") + &r("다라"))), None, Some(&note)),
        "mark/custom_sup" => doc(&p(&(r("가나") + &custom("a", sup) + &r("다라"))), None, Some(&note)),
        "mark/custom_ko" => doc(&p(&(r("ab") + &custom("가", "") + &r("cd"))), None, Some(&note)),
        "mark/custom_num" => {
            let numbered = r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="2"/></w:r>"#;
            let numref = r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r>"#;
            let notes = p(&r("*하나")) + r#"</w:footnote><w:footnote w:id="2">"# + &p(&(numref.to_owned() + &r("둘")));
            doc(&p(&(r("가") + &custom("*", sup) + &r("나") + numbered + &r("다"))), None, Some(&notes))
        }
        // autospace_cases.py `order_case`: the references `params.refs` ("n1" numbered, "c2" custom mark `*`, with the note id), each
        // followed by `나`; note `k` reads `각주k`, the notes in id order.
        order if order.starts_with("mark/order_") => {
            let refs: Vec<(bool, u32)> = params["refs"].as_array().unwrap().iter().map(|r| {
                let r = r.as_str().unwrap();
                (r.starts_with('c'), r[1..].parse().unwrap())
            }).collect();
            let mut body = r("가");
            for &(custom_mark, k) in &refs {
                body += &if custom_mark {
                    format!(r#"<w:r><w:footnoteReference w:customMarkFollows="1" w:id="{k}"/></w:r>{}"#, r13("*", "tnr", "mal", 24, "", sup))
                } else {
                    format!(r#"<w:r><w:rPr>{sup}</w:rPr><w:footnoteReference w:id="{k}"/></w:r>"#)
                };
                body += &r("나");
            }
            let mut ids: Vec<(u32, bool)> = refs.iter().map(|&(c, k)| (k, c)).collect();
            ids.sort_unstable();
            let numref = format!(r#"<w:r><w:rPr>{sup}</w:rPr><w:footnoteRef/></w:r>"#);
            let notes: Vec<String> = ids.iter().map(|&(k, c)| p(&(if c { r("*") } else { numref.clone() } + &r(&format!("각주{k}"))))).collect();
            let notes = ids.iter().zip(&notes).enumerate().map(|(i, ((k, _), note))| if i == 0 { note.clone() } else { format!(r#"</w:footnote><w:footnote w:id="{k}">{note}"#) }).collect::<String>();
            doc(&p(&body), None, Some(&notes))
        }
        "mark/custom_num2" | "mark/custom_num3" => {
            let numbered = r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r>"#;
            let custom2 = format!(r#"<w:r><w:footnoteReference w:customMarkFollows="1" w:id="2"/></w:r>{}"#, r13("*", "tnr", "mal", 24, "", sup));
            let numref = r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteRef/></w:r>"#;
            let notes = p(&(numref.to_owned() + &r("하나"))) + r#"</w:footnote><w:footnote w:id="2">"# + &p(&r("*둘"));
            let body = if id.ends_with("num2") { r("가") + numbered + &r("나") + &custom2 + &r("다") } else { r("가") + &custom2 + &r("나") + numbered + &r("다") };
            doc(&p(&body), None, Some(&notes))
        }
        "mark/ref_style" => {
            let reference = r#"<w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="1"/></w:r>"#;
            let style = r#"<w:style w:type="character" w:styleId="FootnoteReference"><w:name w:val="footnote reference"/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style>"#;
            sc_patch20(doc(&p(&(r("가나") + reference + &r("AB"))), None, Some(&note)), "word/styles.xml", "</w:styles>", &format!("{style}</w:styles>"))
        }
        other => panic!("no autospace case {other}"),
    }
}

/// Word 16's space between East Asian and Latin text next to a raised or lowered run and a note reference, and in other stories
/// (word-story-props-model.md §2): a superscript or subscript run takes the space of its drawn size, a note reference none on
/// either side, and headers, footnotes and text boxes their paragraphs' switches; the Hangul of a script run in a Latin face is
/// raised or lowered by its East Asian face's values (word-vertalign-model.md U4). A bookmark, a hidden run or a field between
/// Hangul and Latin does not part them, and a reference with a custom mark draws no number (§2.5). Every character of nine cases of
/// the second measurement and nine of the third within 0.35 pt (a custom mark note takes no number, `custom_num2`); of the order
/// of notes (24th round, §2.5), the cases without a custom mark reference before a numbered one (§5 U4, U5); in `mark/sup_all`, whose Latin Word raises half a point more than the product (word-vertalign-model.md
/// U1), the x of every character of the test line.
#[test]
fn word_16_spaces_east_asian_text_in_marks_and_stories() {
    const FONTS: &[&str] = &["Times New Roman", "Malgun Gothic", "Batang"];
    if !Product::new().has_fonts("word_16_spaces_east_asian_text_in_marks_and_stories", FONTS) {
        return;
    }
    let jsonl = include_str!("../../../../docs/office/word-autospace-model.jsonl");
    let cases = ["mark/sup", "mark/sub", "mark/pos", "mark/ref_ko", "mark/ref_la", "story/header", "story/footnote", "story/textbox", "story/table",
        "between/bookmark", "between/hidden", "between/fld_simple", "between/fld", "mark/custom_la", "mark/custom_sup", "mark/custom_ko", "mark/ref_style", "mark/custom_num2", "mark/custom_num", "mark/custom_num3", "mark/order_ncn", "mark/order_cnn", "mark/order_nnc", "mark/order_c3nn",
        "mark/order_n2c1", "mark/order_nn21"];
    let mut differences = oracle_differences_xy20(jsonl, "asp/", &cases, (0.35, 0.5), asp_case23).unwrap_or_default();
    for record in jsonl.lines().skip(1) {
        let record: serde_json::Value = serde_json::from_str(record).unwrap();
        let id = record["id"].as_str().unwrap();
        if id != "asp/mark/sup_all" {
            continue;
        }
        let test_line = |y: f64| (95.0..115.0).contains(&y);
        let mut word: Vec<(String, f64)> = record["chars"].as_array().unwrap().iter().flat_map(|line| line.as_array().unwrap().iter())
            .filter(|c| !c[0].as_str().unwrap().trim().is_empty() && test_line(c[2].as_f64().unwrap()))
            .map(|c| (c[0].as_str().unwrap().to_owned(), c[1].as_f64().unwrap()))
            .collect();
        let Some(product) = product_graphemes13(&asp_case23(id, &record["params"])) else { return };
        let mut product: Vec<(String, f64)> = product.into_iter().filter(|c| test_line(c.2)).map(|c| (c.0, c.1)).collect();
        word.sort_by(|a, b| a.1.total_cmp(&b.1));
        product.sort_by(|a, b| a.1.total_cmp(&b.1));
        assert_eq!(word.len(), product.len(), "{id}: {word:?} {product:?}");
        for (w, p) in word.iter().zip(&product) {
            if w.0 != p.0 || (w.1 - p.1).abs() > 0.35 {
                differences.push(format!("{id}: Word {w:?}, product {p:?}"));
            }
        }
    }
    assert!(differences.is_empty(), "{differences:#?}");
}

// ---- Round 14: the line of East Asian fonts (docs/office/word-ealine-model.md) ----

const EAL_LATIN14: [&str; 6] = ["Line one text", "Line two text", "Line three", "Line four", "Line five", "Line six"];
const EAL_KO14: [&str; 6] = ["가나다 한글 1", "라마바 한글 2", "사아자 한글 3", "차카타 한글 4", "파하 한글 5", "가나 한글 6"];
const EAL_HAN14: [&str; 6] = ["一二三 漢字 1", "四五六 漢字 2", "七八九 漢字 3", "十百千 漢字 4", "上中下 漢字 5", "日月 漢字 6"];
const EAL_KANA14: [&str; 6] = ["あいう かな 1", "えおか かな 2", "きくけ かな 3", "こさし かな 4", "すせそ かな 5", "たち かな 6"];

/// The font of a key of ealine_cases.py `FACES`.
fn face14(key: &str) -> &'static str {
    match key {
        "bat" => "Batang", "batche" => "BatangChe", "gul" => "Gulim", "dot" => "Dotum", "gun" => "Gungsuh", "ngul" => "New Gulim",
        "hyg" => "HYGothic-Medium", "pyun" => "Pyunji R", "ami" => "Ami R", "hcrbk" => "함초롬바탕", "hcrdk" => "함초롬돋움",
        "hgotk" => "한컴 고딕", "mal" => "Malgun Gothic", "nsans" => "Noto Sans KR", "nserif" => "Noto Serif KR", "yug" => "Yu Gothic",
        "yugui" => "Yu Gothic UI", "msg" => "MS Gothic", "yahei" => "Microsoft YaHei", "jheng" => "Microsoft JhengHei", "sim" => "SimSun",
        "nsim" => "NSimSun", "ming" => "MingLiU-ExtB", "phet" => "Phetsarath OT", "tnr" => TNR, "cal" => CALIBRI, "ari" => "Arial",
        "cam" => "Cambria", "bkant" => "Book Antiqua", "corbel" => "Corbel", "foot" => "Footlight MT Light", "bask" => "Baskerville Old Face",
        "stencil" => "Stencil", "wide" => "Wide Latin", "casc" => "Cascadia Mono", "sitka" => "Sitka Text", "gab" => "Gabriola",
        "eleph" => "Elephant", "ink" => "Ink Free", "mistral" => "Mistral", "onyx" => "Onyx", "geo" => "Georgia",
        _ => panic!("no face {key}"),
    }
}

/// East Asian text in a face (ealine_cases.py `ea_text`): Han or kana for the Chinese and Japanese fonts, Hangul else.
fn ea_text14(face: &str) -> [&'static str; 6] {
    match face {
        "yug" | "yugui" | "yahei" | "jheng" | "sim" | "nsim" => EAL_HAN14,
        "msg" => EAL_KANA14,
        _ => EAL_KO14,
    }
}

/// A run's w:rPr (ealine_cases.py `rpr`): `latin` for ascii, hAnsi and cs, `east` for eastAsia, `half` half-points, `w:hint`.
fn rpr14(latin: &str, east: &str, half: u32, hint: bool) -> String {
    let (a, e) = (face14(latin), face14(east));
    let hint = if hint { r#" w:hint="eastAsia""# } else { "" };
    format!(r#"<w:rPr><w:rFonts w:ascii="{a}" w:hAnsi="{a}" w:eastAsia="{e}" w:cs="{a}"{hint}/><w:sz w:val="{half}"/><w:szCs w:val="{half}"/></w:rPr>"#)
}

fn r14(text: &str, latin: &str, east: &str, half: u32, hint: bool) -> String {
    format!(r#"<w:r>{}<w:t xml:space="preserve">{text}</w:t></w:r>"#, rpr14(latin, east, half, hint))
}

/// A paragraph (ealine_cases.py `para`): no space before or after, `w:line`/`w:lineRule`, a mark (TNR 12 unless given).
fn para14(body: &str, line: u32, rule: &str, mark: Option<&str>) -> String {
    let mark = mark.map_or_else(|| rpr14("tnr", "tnr", 24, false), str::to_owned);
    format!(r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="{line}" w:lineRule="{rule}"/>{mark}</w:pPr>{body}</w:p>"#)
}

/// Six one-line paragraphs of `texts`.
fn six14(texts: [&str; 6], latin: &str, east: &str, half: u32, line: u32, rule: &str, hint: bool) -> String {
    texts.iter().map(|t| para14(&r14(t, latin, east, half, hint), line, rule, None)).collect()
}

/// The document of `eal/<id>` of ealine_cases.py (every family; the document's language default is not read by the product).
fn eal_case14(id: &str) -> Vec<u8> {
    let (family, name) = id.split_once('/').unwrap();
    let plain = |test: String| tab_doc11(&test, "", "", None);
    match family {
        "font" => {
            let (face, text) = name.rsplit_once('_').unwrap();
            let texts = if text == "la" { EAL_LATIN14 } else { ea_text14(face) };
            plain(six14(texts, face, face, 24, 240, "auto", false))
        }
        "size" => {
            let split = name.find(|c: char| c.is_ascii_digit()).unwrap();
            let (face, size) = name.split_at(split);
            let half = (size.parse::<f64>().unwrap() * 2.0).round() as u32;
            plain(six14(ea_text14(face), face, face, half, 240, "auto", false))
        }
        "mix" => match name {
            "cal_bat_ko" => plain(six14(EAL_KO14, "cal", "bat", 24, 240, "auto", false)),
            "tnr_one_bat_ko" => plain((1..=6).map(|k| para14(&(r14(&format!("Latin line {k} "), "tnr", "mal", 24, false) + &r14("가", "tnr", "bat", 24, false)), 240, "auto", None)).collect()),
            "tnr_bat_run" => plain((1..=6).map(|k| para14(&(r14(&format!("Latin line {k} "), "tnr", "mal", 24, false) + &r14("Batang", "bat", "bat", 24, false)), 240, "auto", None)).collect()),
            _ => {
                let mut parts = name.split('_').skip(1);
                let (east, text) = (parts.next().unwrap(), parts.next().unwrap());
                let texts = if text == "ko" { EAL_KO14 } else { EAL_LATIN14 };
                plain(six14(texts, "tnr", east, 24, 240, "auto", text == "hint"))
            }
        },
        "rule" => {
            let (face, rule) = name.split_once('_').unwrap();
            let (line, rule) = match rule {
                "m115" => (276, "auto"), "m15" => (360, "auto"), "m2" => (480, "auto"), "exact18" => (360, "exact"),
                "atleast12" => (240, "atLeast"), "atleast20" => (400, "atLeast"), other => panic!("no rule {other}"),
            };
            plain(six14(EAL_KO14, face, face, 24, line, rule, false))
        }
        "empty" => {
            let mark = match name { "tnr_bat" => rpr14("tnr", "bat", 24, false), face => rpr14(face, face, 24, false) };
            plain((0..6).map(|_| para14("", 240, "auto", Some(&mark))).collect())
        }
        "doc" => {
            let bytes = plain(six14(EAL_KO14, "bat", "bat", 24, 240, "auto", false));
            let (part, old, new) = match name {
                "grid" => ("word/document.xml", "</w:sectPr>", r#"<w:docGrid w:linePitch="360"/></w:sectPr>"#.to_owned()),
                "grid_lines" => ("word/document.xml", "</w:sectPr>", r#"<w:docGrid w:type="lines" w:linePitch="360"/></w:sectPr>"#.to_owned()),
                _ => {
                    let Some(mode) = name.strip_prefix("compat") else { return bytes };
                    ("word/settings.xml", r#"w:val="15""#, format!(r#"w:val="{mode}""#))
                }
            };
            let mut package = Package::open(&bytes).unwrap();
            let xml = String::from_utf8(package.part(part).unwrap().to_vec()).unwrap().replacen(old, &new, 1);
            package.set_part(part, xml.into_bytes()).unwrap();
            package.encode().unwrap()
        }
        "win" => {
            let digits = name.find(|c: char| c.is_ascii_digit()).unwrap();
            let size: u32 = name[digits..].parse().unwrap();
            plain(six14(EAL_LATIN14, &name[..digits], &name[..digits], 2 * size, 240, "auto", false))
        }
        _ => panic!("no line family {family}"),
    }
}

/// Word 16's line of Latin fonts (word-ealine-model.md §6.1; word-ealine-model.jsonl `eal/win/*`, 16 fonts at 12 and 48 pt, the
/// baseline of each line on page 1): the larger of the Windows height and the font's own line, `usWinDescent` under the baseline
/// (Book Antiqua, Footlight MT Light ...); with USE_TYPO_METRICS the typo line and depth (Sitka Text, Gabriola). Within 0.35 pt.
#[test]
fn word_16_lays_out_latin_fonts_at_their_windows_height() {
    const FONTS: &[&str] = &[
        "Times New Roman", "Malgun Gothic", "Baskerville Old Face", "Book Antiqua", "Calibri", "Cascadia Mono", "Corbel",
        "Elephant", "Footlight MT Light", "Gabriola", "Georgia", "Ink Free", "Mistral", "Onyx", "Sitka Text", "Stencil",
        "Wide Latin",
    ];
    if !Product::new().has_fonts("word_16_lays_out_latin_fonts_at_their_windows_height", FONTS) {
        return;
    }
    let jsonl = include_str!("../../../../docs/office/word-ealine-model.jsonl");
    let mut differences = Vec::new();
    let mut compared = 0;
    for record in jsonl.lines().skip(1) {
        let record: serde_json::Value = serde_json::from_str(record).unwrap();
        let Some(id) = record["id"].as_str().unwrap().strip_prefix("eal/") else { continue };
        if !id.starts_with("win/") {
            continue;
        }
        let mut word: Vec<f64> = record["lines"].as_array().unwrap().iter().map(|line| line["w"][0][2].as_f64().unwrap()).collect();
        word.dedup_by(|a, b| (*a - *b).abs() <= 1.0);
        let Some(graphemes) = product_graphemes13(&eal_case14(id)) else { return };
        let mut product: Vec<f64> = Vec::new();
        for g in &graphemes {
            if product.last().is_none_or(|y| (g.2 - y).abs() > 1.0) {
                product.push(g.2);
            }
        }
        compared += 1;
        if product.len() != word.len() || product.iter().zip(&word).any(|(p, w)| (p - w).abs() > TOL_KERN) {
            differences.push(format!("eal/{id}: product {product:.2?}, Word {word:.2?}"));
        }
    }
    assert!(compared == 32 || compared == 0, "{compared} cases");
    assert!(differences.is_empty(), "{differences:#?}");
}

/// Word 16's line of East Asian fonts (word-ealine-model.md §4; word-ealine-model.jsonl, the baseline of each line on page 1:
/// `B001 before`, the six test lines, `AFTER line`): 1.3 times the Windows height of a font claiming an East Asian code page,
/// rounded up in font units, half the added space under the baseline; the line of the fonts that draw its characters (Latin text
/// takes the ascii font only); the line rules on that line; an empty paragraph's mark; the compatibility mode and a document grid
/// without a type change nothing. Within 0.35 pt. The product does not draw empty paragraphs: their cases compare `B001` and
/// `AFTER`. Left out (word-ealine-model.md §5 E3-E5): the Hancom fonts by their English names, which Word does not find, Malgun
/// Gothic Semilight and Hancom MalangMalang, which the product does not find, Han characters MingLiU-ExtB lacks. A grid of lines
/// (`doc/grid_lines`) takes the line grid of word-docgrid-model.md.
#[test]
fn word_16_lays_out_east_asian_fonts_at_1_3_times_their_height() {
    const FONTS: &[&str] = &[
        "Times New Roman", "Malgun Gothic", "Ami R", "Arial", "Batang", "Calibri", "Cambria", "Gulim", "HCR Batang", "HCR Dotum",
        "HYGothic-Medium", "Hancom Gothic", "MS Gothic", "Microsoft JhengHei", "Microsoft YaHei", "MingLiU-ExtB", "New Gulim",
        "Noto Sans KR", "Noto Serif KR", "Phetsarath OT", "Pyunji R", "SimSun", "Yu Gothic",
    ];
    if !Product::new().has_fonts("word_16_lays_out_east_asian_fonts_at_1_3_times_their_height", FONTS) {
        return;
    }
    let cases: &[(&str, &[f64])] = &[
        ("font/bat_la", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("font/bat_ea", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("font/batche_la", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("font/batche_ea", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("font/gul_la", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("font/gul_ea", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("font/dot_la", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("font/dot_ea", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("font/gun_la", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("font/gun_ea", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("font/ngul_la", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("font/ngul_ea", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("font/hyg_la", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("font/hyg_ea", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("font/pyun_la", &[83.16, 106.34, 124.46, 142.58, 160.70, 178.82, 197.06, 213.86]),
        ("font/pyun_ea", &[83.16, 106.34, 124.46, 142.58, 160.70, 178.82, 197.06, 213.86]),
        ("font/ami_la", &[83.16, 106.10, 122.90, 139.82, 156.62, 173.42, 190.34, 206.06]),
        ("font/ami_ea", &[83.16, 106.10, 122.90, 139.82, 156.62, 173.42, 190.34, 206.06]),
        ("font/hcrbk_la", &[83.16, 108.98, 129.26, 149.54, 169.82, 190.10, 210.38, 226.70]),
        ("font/hcrbk_ea", &[83.16, 108.98, 129.26, 149.54, 169.82, 190.10, 210.38, 226.70]),
        ("font/hcrdk_la", &[83.16, 108.98, 129.26, 149.54, 169.82, 190.10, 210.38, 226.70]),
        ("font/hcrdk_ea", &[83.16, 108.98, 129.26, 149.54, 169.82, 190.10, 210.38, 226.70]),
        ("font/hgotk_la", &[83.16, 108.26, 128.54, 148.82, 169.10, 189.38, 209.66, 226.70]),
        ("font/hgotk_ea", &[83.16, 108.26, 128.54, 148.82, 169.10, 189.38, 209.66, 226.70]),
        ("font/mal_la", &[83.16, 109.34, 130.10, 150.86, 171.50, 192.26, 213.02, 229.46]),
        ("font/mal_ea", &[83.16, 109.34, 130.10, 150.86, 171.50, 192.26, 213.02, 229.46]),
        ("font/nsans_la", &[83.16, 110.42, 132.98, 155.54, 178.10, 200.66, 223.34, 240.50]),
        ("font/nsans_ea", &[83.16, 110.42, 132.98, 155.54, 178.10, 200.66, 223.34, 240.50]),
        ("font/nserif_la", &[83.16, 110.30, 132.62, 155.06, 177.50, 199.94, 222.38, 239.54]),
        ("font/nserif_ea", &[83.16, 110.30, 132.62, 155.06, 177.50, 199.94, 222.38, 239.54]),
        ("font/yug_la", &[83.16, 108.02, 128.06, 148.10, 168.26, 188.30, 208.34, 225.38]),
        ("font/yug_ea", &[83.16, 108.02, 128.06, 148.10, 168.26, 188.30, 208.34, 225.38]),
        ("font/yugui_la", &[83.16, 109.22, 129.98, 150.74, 171.38, 192.14, 212.90, 229.46]),
        ("font/yugui_ea", &[83.16, 109.22, 129.98, 150.74, 171.38, 192.14, 212.90, 229.46]),
        ("font/msg_la", &[83.16, 105.86, 121.46, 137.06, 152.54, 168.14, 183.74, 198.38]),
        ("font/msg_ea", &[83.16, 105.86, 121.46, 137.06, 152.54, 168.14, 183.74, 198.38]),
        ("font/yahei_la", &[83.16, 108.86, 129.50, 150.02, 170.66, 191.18, 211.82, 228.50]),
        ("font/yahei_ea", &[83.16, 108.86, 129.50, 150.02, 170.66, 191.18, 211.82, 228.50]),
        ("font/jheng_la", &[83.16, 109.22, 129.98, 150.74, 171.38, 192.14, 212.90, 229.46]),
        ("font/jheng_ea", &[83.16, 109.22, 129.98, 150.74, 171.38, 192.14, 212.90, 229.46]),
        ("font/sim_la", &[83.16, 105.86, 121.46, 137.06, 152.54, 168.14, 183.74, 198.38]),
        ("font/sim_ea", &[83.16, 105.86, 121.46, 137.06, 152.54, 168.14, 183.74, 198.38]),
        ("font/nsim_la", &[83.16, 105.86, 121.46, 137.06, 152.54, 168.14, 183.74, 198.38]),
        ("font/nsim_ea", &[83.16, 105.86, 121.46, 137.06, 152.54, 168.14, 183.74, 198.38]),
        ("font/ming_la", &[83.16, 105.26, 120.86, 136.46, 152.06, 167.66, 183.26, 198.62]),
        ("font/phet_la", &[83.16, 108.74, 131.18, 153.62, 176.18, 198.62, 221.06, 239.78]),
        ("font/phet_ea", &[83.16, 108.74, 131.18, 153.62, 176.18, 198.62, 221.06, 239.78]),
        ("font/tnr_la", &[83.16, 105.02, 118.82, 132.62, 146.42, 160.22, 174.02, 187.82]),
        ("font/cal_la", &[83.16, 105.26, 119.90, 134.54, 149.18, 163.82, 178.46, 192.86]),
        ("font/ari_la", &[83.16, 105.14, 118.94, 132.74, 146.54, 160.34, 174.14, 187.82]),
        ("font/cam_la", &[83.16, 105.26, 119.30, 133.34, 147.38, 161.54, 175.58, 189.38]),
        ("size/bat9", &[83.16, 102.86, 114.62, 126.26, 138.02, 149.66, 161.42, 175.22]),
        ("size/bat10", &[83.16, 103.94, 116.90, 129.86, 142.94, 155.90, 168.98, 183.02]),
        ("size/bat10.5", &[83.16, 104.30, 117.98, 131.66, 145.34, 159.02, 172.70, 186.98]),
        ("size/bat11", &[83.16, 104.90, 119.18, 133.46, 147.74, 162.14, 176.42, 190.82]),
        ("size/bat14", &[83.16, 107.90, 126.14, 144.38, 162.62, 180.74, 198.98, 214.22]),
        ("size/bat20", &[83.16, 113.90, 139.94, 165.98, 192.02, 218.06, 243.98, 261.02]),
        ("size/hcrbk9", &[83.16, 105.14, 120.38, 135.62, 150.86, 165.98, 181.22, 196.22]),
        ("size/hcrbk10", &[83.16, 106.46, 123.38, 140.30, 157.22, 174.14, 191.06, 206.42]),
        ("size/hcrbk10.5", &[83.16, 107.18, 124.82, 142.58, 160.34, 178.10, 195.86, 211.46]),
        ("size/hcrbk11", &[83.16, 107.78, 126.26, 144.86, 163.46, 182.06, 200.66, 216.50]),
        ("size/hcrbk14", &[83.16, 111.62, 135.26, 158.90, 182.54, 206.18, 229.82, 246.98]),
        ("size/hcrbk20", &[83.16, 119.06, 152.90, 186.74, 220.46, 254.30, 288.17, 307.85]),
        ("size/nsans9", &[83.16, 106.22, 123.14, 140.06, 156.98, 173.90, 190.82, 206.66]),
        ("size/nsans10", &[83.16, 107.54, 126.38, 145.22, 164.06, 182.90, 201.74, 217.94]),
        ("size/nsans10.5", &[83.16, 108.26, 128.06, 147.86, 167.54, 187.34, 207.14, 223.58]),
        ("size/nsans11", &[83.16, 108.98, 129.74, 150.38, 171.14, 191.78, 212.54, 229.22]),
        ("size/nsans14", &[83.16, 113.06, 139.46, 165.74, 192.14, 218.42, 244.82, 263.06]),
        ("size/nsans20", &[83.16, 121.34, 159.02, 196.70, 234.26, 271.94, 309.65, 330.89]),
        ("size/yug9", &[83.16, 104.42, 119.42, 134.54, 149.54, 164.66, 179.66, 195.26]),
        ("size/yug10", &[83.16, 105.62, 122.30, 138.98, 155.78, 172.46, 189.26, 205.34]),
        ("size/yug10.5", &[83.16, 106.22, 123.74, 141.26, 158.90, 176.42, 194.06, 210.38]),
        ("size/yug11", &[83.16, 106.82, 125.18, 143.54, 162.02, 180.38, 198.74, 215.42]),
        ("size/yug14", &[83.16, 110.30, 133.70, 157.10, 180.50, 203.90, 227.30, 245.54]),
        ("size/yug20", &[83.16, 117.26, 150.74, 184.22, 217.70, 251.18, 284.69, 305.69]),
        ("size/mal9", &[83.16, 105.38, 120.98, 136.58, 152.18, 167.66, 183.26, 198.38]),
        ("size/mal10", &[83.16, 106.70, 123.98, 141.26, 158.54, 175.82, 193.10, 208.70]),
        ("size/mal10.5", &[83.16, 107.42, 125.54, 143.66, 161.90, 180.02, 198.14, 213.98]),
        ("size/mal11", &[83.16, 108.02, 127.10, 146.06, 165.14, 184.10, 203.18, 219.14]),
        ("size/mal14", &[83.16, 111.86, 136.10, 160.34, 184.58, 208.82, 232.94, 250.22]),
        ("size/mal20", &[83.16, 119.66, 154.22, 188.78, 223.34, 258.02, 292.61, 312.53]),
        ("mix/tnr_bat_la", &[83.16, 105.02, 118.82, 132.62, 146.42, 160.22, 174.02, 187.82]),
        ("mix/tnr_bat_ko", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("mix/tnr_bat_hint", &[83.16, 105.02, 118.82, 132.62, 146.42, 160.22, 174.02, 187.82]),
        ("mix/tnr_hcrbk_la", &[83.16, 105.02, 118.82, 132.62, 146.42, 160.22, 174.02, 187.82]),
        ("mix/tnr_hcrbk_ko", &[83.16, 108.98, 129.26, 149.54, 169.82, 190.10, 210.38, 226.70]),
        ("mix/tnr_hcrbk_hint", &[83.16, 105.02, 118.82, 132.62, 146.42, 160.22, 174.02, 187.82]),
        ("mix/tnr_nsans_la", &[83.16, 105.02, 118.82, 132.62, 146.42, 160.22, 174.02, 187.82]),
        ("mix/tnr_nsans_ko", &[83.16, 110.42, 132.98, 155.54, 178.10, 200.66, 223.34, 240.50]),
        ("mix/tnr_nsans_hint", &[83.16, 105.02, 118.82, 132.62, 146.42, 160.22, 174.02, 187.82]),
        ("mix/tnr_mal_la", &[83.16, 105.02, 118.82, 132.62, 146.42, 160.22, 174.02, 187.82]),
        ("mix/tnr_mal_ko", &[83.16, 109.34, 130.10, 150.86, 171.50, 192.26, 213.02, 229.46]),
        ("mix/tnr_mal_hint", &[83.16, 105.02, 118.82, 132.62, 146.42, 160.22, 174.02, 187.82]),
        ("mix/cal_bat_ko", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("mix/tnr_one_bat_ko", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("mix/tnr_bat_run", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("rule/bat_m115", &[83.16, 105.98, 123.86, 141.86, 159.74, 177.74, 195.74, 212.66]),
        ("rule/bat_m15", &[83.16, 105.98, 129.38, 152.78, 176.18, 199.58, 222.98, 245.42]),
        ("rule/bat_m2", &[83.16, 105.98, 137.18, 168.38, 199.58, 230.78, 261.98, 292.37]),
        ("rule/bat_exact18", &[83.16, 108.26, 126.26, 144.26, 162.26, 180.26, 198.26, 213.02]),
        ("rule/bat_atleast12", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("rule/bat_atleast20", &[83.16, 110.30, 130.34, 150.38, 170.30, 190.34, 210.38, 225.02]),
        ("rule/hcrbk_m115", &[83.16, 108.98, 132.26, 155.54, 178.94, 202.22, 225.50, 244.94]),
        ("rule/hcrbk_m15", &[83.16, 108.98, 139.34, 169.82, 200.18, 230.66, 261.02, 287.57]),
        ("rule/hcrbk_m2", &[83.16, 108.98, 149.54, 190.10, 230.66, 271.22, 311.81, 348.41]),
        ("rule/hcrbk_exact18", &[83.16, 108.26, 126.26, 144.26, 162.26, 180.26, 198.26, 213.02]),
        ("rule/hcrbk_atleast12", &[83.16, 108.98, 129.26, 149.54, 169.82, 190.10, 210.38, 226.70]),
        ("rule/hcrbk_atleast20", &[83.16, 108.98, 129.26, 149.54, 169.82, 190.10, 210.38, 226.70]),
        ("rule/nsans_m115", &[83.16, 110.42, 136.34, 162.38, 188.30, 214.22, 240.26, 260.78]),
        ("rule/nsans_m15", &[83.16, 110.42, 144.26, 178.10, 212.06, 245.90, 279.77, 308.21]),
        ("rule/nsans_m2", &[83.16, 110.42, 155.54, 200.66, 245.90, 291.05, 336.29, 376.01]),
        ("rule/nsans_exact18", &[83.16, 108.26, 126.26, 144.26, 162.26, 180.26, 198.26, 213.02]),
        ("rule/nsans_atleast12", &[83.16, 110.42, 132.98, 155.54, 178.10, 200.66, 223.34, 240.50]),
        ("rule/nsans_atleast20", &[83.16, 110.42, 132.98, 155.54, 178.10, 200.66, 223.34, 240.50]),
        ("empty/bat", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("empty/hcrbk", &[83.16, 108.98, 129.26, 149.54, 169.82, 190.10, 210.38, 226.70]),
        ("empty/nsans", &[83.16, 110.42, 132.98, 155.54, 178.10, 200.66, 223.34, 240.50]),
        ("empty/mal", &[83.16, 109.34, 130.10, 150.86, 171.50, 192.26, 213.02, 229.46]),
        ("empty/tnr_bat", &[83.16, 105.02, 118.82, 132.62, 146.42, 160.22, 174.02, 187.82]),
        ("doc/compat14", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("doc/compat11", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("doc/grid", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
        ("doc/grid_lines", &[85.32, 111.38, 129.38, 147.38, 165.38, 183.38, 201.38, 219.38]),
        ("doc/lang_en", &[83.16, 105.98, 121.58, 137.18, 152.78, 168.38, 183.98, 198.62]),
    ];
    for (id, expected) in cases {
        let Some(graphemes) = product_graphemes13(&eal_case14(id)) else { return };
        let mut baselines: Vec<f64> = Vec::new();
        for g in &graphemes {
            if baselines.last().is_none_or(|y| (g.2 - y).abs() > 1.0) {
                baselines.push(g.2);
            }
        }
        let expected: Vec<f64> = if id.starts_with("empty/") { vec![expected[0], expected[expected.len() - 1]] } else { expected.to_vec() };
        assert_eq!(baselines.len(), expected.len(), "eal/{id}: product lines {baselines:?}, Word {expected:?}");
        for (k, (got, word)) in baselines.iter().zip(&expected).enumerate() {
            assert!((got - word).abs() <= TOL_KERN, "eal/{id} line {k}: product {got:.2} pt, Word {word:.2} pt");
        }
    }
}

// ---- Round 15: font names and substitutes (docs/office/word-font-model.md) ----

const FS_MISSING15: &str = "Zq Missing Face";
const FS_LATIN15: &str = "Hamburgefonstiv 0123 Name";
const FS_KO15: &str = "가나다라 한글 글꼴 0123";
const FS_HAN15: &str = "一二三 漢字 文字 0123";
const FS_KANA15: &str = "あいう かなカナ 0123";

/// The names of fontsub_cases.py `NAMES`.
fn fs_name15(key: &str) -> &'static str {
    match key {
        "mal_en" => "Malgun Gothic", "mal_ko" => "맑은 고딕", "mal_lower" => "malgun gothic", "mal_ps" => "MalgunGothic",
        "mal_bold_full" => "Malgun Gothic Bold", "malsl_en" => "Malgun Gothic Semilight", "malsl_ko" => "맑은 고딕 Semilight",
        "hcrb_en" => "HCR Batang", "hcrb_ko" => "함초롬바탕", "hcrb_ps" => "HCRBatang", "hgot_en" => "Hancom Gothic", "hgot_ko" => "한컴 고딕",
        "hgot_full" => "Hancom Gothic Regular", "malang_en" => "Hancom MalangMalang Regular", "malang_ko" => "한컴 말랑말랑 Regular",
        "malang_typo_en" => "Hancom MalangMalang", "malang_typo_ko" => "한컴 말랑말랑", "ami_en" => "Ami R", "ami_ko" => "휴먼아미체",
        "hyg_en" => "HYGothic-Medium", "hyg_ko" => "HY중고딕", "bat_en" => "Batang", "bat_ko" => "바탕", "gul_en" => "Gulim", "gul_ko" => "굴림",
        "dot_ko" => "돋움", "gun_ko" => "궁서", "segsb" => "Segoe UI Semibold", "segui" => "Segoe UI", "ariblk" => "Arial Black",
        "arinar" => "Arial Narrow", "yugl" => "Yu Gothic Light", "yuguisb" => "Yu Gothic UI Semibold", "bahn" => "Bahnschrift",
        "bahn_light" => "Bahnschrift Light", "bahn_sbc" => "Bahnschrift SemiBold Condensed", "nsans" => "Noto Sans KR",
        "nsans_light" => "Noto Sans KR Light", "nsans_medium" => "Noto Sans KR Medium", "tnr" => TNR, "tnr_lower" => "times new roman",
        "tnr_ps" => "TimesNewRomanPSMT", "times" => "Times", "helv" => "Helvetica", "tnr_space" => "Times New Roman ", "sim_en" => "SimSun",
        "sim_zh" => "宋体", "yahei_en" => "Microsoft YaHei", "yahei_zh" => "微软雅黑", "msg_en" => "MS Gothic", "msg_ja" => "ＭＳ ゴシック",
        "msmincho" => "MS Mincho", "yumin" => "Yu Mincho",
        _ => panic!("no name {key}"),
    }
}

/// A run (fontsub_cases.py `r`): `ascii` for ascii and hAnsi, `east` for eastAsia, `cs` for cs, 12 pt, `extra` before w:sz.
fn fs_run15(text: &str, ascii: &str, east: &str, cs: &str, extra: &str) -> String {
    format!(r#"<w:r><w:rPr><w:rFonts w:ascii="{ascii}" w:hAnsi="{ascii}" w:eastAsia="{east}" w:cs="{cs}"/>{extra}<w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

/// One paragraph a line (fontsub_cases.py `lines`): single spacing, no space before or after, a TNR 12 mark.
fn fs_lines15(texts: &[&str], ascii: &str, east: &str, cs: &str, extra: &str) -> String {
    texts.iter().map(|t| format!(r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/><w:rPr><w:rFonts w:ascii="{TNR}" w:hAnsi="{TNR}" w:eastAsia="{TNR}" w:cs="{TNR}"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr></w:pPr>{}</w:p>"#, fs_run15(t, ascii, east, cs, extra))).collect()
}

/// A w:font of the font table (fontsub_cases.py `font_entry`): `fields` as (element, value).
fn fs_entry15(name: &str, fields: &[(&str, &str)]) -> String {
    let body: String = fields.iter().map(|(el, val)| format!(r#"<w:{el} w:val="{val}"/>"#)).collect();
    format!(r#"<w:font w:name="{name}">{body}</w:font>"#)
}

/// `bytes` with the font table part `word/fontTable.xml` of `entries`.
fn fs_with_font_table15(bytes: Vec<u8>, entries: &[String]) -> Vec<u8> {
    let mut package = Package::open(&bytes).unwrap();
    let text = |package: &Package, name: &str| String::from_utf8(package.part(name).unwrap().to_vec()).unwrap();
    let types = text(&package, "[Content_Types].xml").replacen("</Types>", r#"<Override PartName="/word/fontTable.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml"/></Types>"#, 1);
    let rels = text(&package, "word/_rels/document.xml.rels").replacen("</Relationships>", r#"<Relationship Id="rIdFt" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/fontTable" Target="fontTable.xml"/></Relationships>"#, 1);
    package.set_part("[Content_Types].xml", types.into_bytes()).unwrap();
    package.set_part("word/_rels/document.xml.rels", rels.into_bytes()).unwrap();
    package.set_part("word/fontTable.xml", format!("{XML_HEAD}<w:fonts {W}>{}</w:fonts>", entries.concat()).into_bytes()).unwrap();
    package.encode().unwrap()
}

/// The document of `fsub/<id>` of fontsub_cases.py. The theme, the document defaults and w:lang of `miss/*` and `glyph/*` are left
/// out: the runs name every font, and Word draws the same with or without them (word-font-model.md §4.2).
fn fs_case15(id: &str) -> Vec<u8> {
    let (family, name) = id.split_once('/').unwrap();
    let plain = |test: String| tab_doc11(&test, "", "", None);
    let all = |texts: &[&str], font: &str| plain(fs_lines15(texts, font, font, font, ""));
    let missing_table = |fields: &[(&str, &str)]| fs_with_font_table15(all(&[FS_LATIN15, FS_KO15], FS_MISSING15), &[fs_entry15(FS_MISSING15, fields)]);
    match family {
        "name" => all(&[FS_LATIN15, FS_KO15], fs_name15(name)),
        "miss" => match name {
            "ascii" => plain(fs_lines15(&[FS_LATIN15, FS_KO15], FS_MISSING15, "Malgun Gothic", FS_MISSING15, "")),
            "east" => plain(fs_lines15(&[FS_LATIN15, FS_KO15], TNR, FS_MISSING15, TNR, "")),
            "all" => all(&[FS_LATIN15, FS_KO15, FS_HAN15], FS_MISSING15),
            "all_theme" | "all_def_arial" | "all_def_miss" => all(&[FS_LATIN15, FS_KO15], FS_MISSING15),
            "east_ja" => plain(fs_lines15(&[FS_KANA15, FS_HAN15, FS_KO15], TNR, FS_MISSING15, TNR, "")),
            "east_zh" => plain(fs_lines15(&[FS_HAN15, FS_KO15], TNR, FS_MISSING15, TNR, "")),
            "east_nolang" => plain(fs_lines15(&[FS_KO15, FS_HAN15], TNR, FS_MISSING15, TNR, "")),
            "ascii_bold" => plain(fs_lines15(&[FS_LATIN15, FS_KO15], FS_MISSING15, "Malgun Gothic", FS_MISSING15, "<w:b/>")),
            _ => panic!("no case {id}"),
        },
        "ftab" => match name {
            "alt_arial" => missing_table(&[("altName", "Arial")]),
            "alt_batang_ko" => missing_table(&[("altName", "바탕")]),
            "alt_malgun" => missing_table(&[("altName", "Malgun Gothic")]),
            "alt_missing" => missing_table(&[("altName", "Zq Other Missing")]),
            "panose_serif" => missing_table(&[("panose1", "02020603050405020304")]),
            "panose_sans" => missing_table(&[("panose1", "020B0604020202020204")]),
            "panose_mono" => missing_table(&[("panose1", "02070309020205020404")]),
            "panose_malgun" => missing_table(&[("panose1", "020B0503020000020004")]),
            "panose_batang" => missing_table(&[("panose1", "02030600000101010101")]),
            "panose_script" => missing_table(&[("panose1", "03010101010101010101")]),
            "modern_fixed" => missing_table(&[("family", "modern"), ("pitch", "fixed")]),
            "swiss_variable" => missing_table(&[("family", "swiss"), ("pitch", "variable")]),
            "full_sans_ko" => missing_table(&[("panose1", "020B0503020000020004"), ("charset", "81"), ("family", "swiss"), ("pitch", "variable")]),
            "full_serif_latin" => missing_table(&[("panose1", "02020603050405020304"), ("charset", "00"), ("family", "roman"), ("pitch", "variable")]),
            "alt_and_panose" => missing_table(&[("altName", "Arial"), ("panose1", "02020603050405020304"), ("family", "roman")]),
            "installed_alt" => fs_with_font_table15(all(&[FS_LATIN15, FS_KO15], "Arial"), &[fs_entry15("Arial", &[("altName", TNR), ("panose1", "02020603050405020304"), ("family", "roman")])]),
            "hcrb_alt_ko" => fs_with_font_table15(all(&[FS_LATIN15, FS_KO15], "HCR Batang"), &[fs_entry15("HCR Batang", &[("altName", "함초롬바탕"), ("charset", "81"), ("family", "roman"), ("pitch", "variable")])]),
            _ => {
                if let Some(family) = name.strip_prefix("family_") {
                    missing_table(&[("family", family)])
                } else {
                    let (charset, family) = name.strip_prefix("charset").unwrap().split_once('_').unwrap();
                    missing_table(&[("charset", charset), ("family", family), ("pitch", "variable")])
                }
            }
        },
        "glyph" => {
            let (ascii, east, cs, texts): (&str, &str, &str, &[&str]) = match name {
                "sim_ko" => (TNR, "SimSun", TNR, &[FS_KO15]),
                "yahei_ko" => (TNR, "Microsoft YaHei", TNR, &[FS_KO15]),
                "msg_ko" => (TNR, "MS Gothic", TNR, &[FS_KO15]),
                "yug_ko" => (TNR, "Yu Gothic", TNR, &[FS_KO15]),
                "ming_han" => (TNR, "MingLiU-ExtB", TNR, &[FS_HAN15, FS_KO15]),
                "tnr_ko" | "tnr_ko_ja" => (TNR, TNR, TNR, &[FS_KO15, FS_HAN15, FS_KANA15]),
                "tnr_ko_zh" => (TNR, TNR, TNR, &[FS_KO15, FS_HAN15]),
                "ari_ko" => ("Arial", "Arial", "Arial", &[FS_KO15, FS_HAN15]),
                "cal_ko" => (CALIBRI, CALIBRI, CALIBRI, &[FS_KO15, FS_HAN15]),
                "bat_kana" => (TNR, "Batang", TNR, &[FS_KANA15]),
                "mal_kana" => (TNR, "Malgun Gothic", TNR, &[FS_KANA15, FS_HAN15]),
                "tnr_thai" => (TNR, "Malgun Gothic", TNR, &["ภาษาไทย 0123"]),
                "tnr_deva" => (TNR, "Malgun Gothic", TNR, &["हिन्दी भाषा 0123"]),
                "tnr_arab" => (TNR, "Malgun Gothic", TNR, &["اللغة العربية 0123"]),
                "bat_greek" => ("Batang", "Batang", "Batang", &["Ελληνικά Ωμέγα 0123"]),
                "hyg_greek" => ("HYGothic-Medium", "HYGothic-Medium", "HYGothic-Medium", &["Ελληνικά Ωμέγα 0123"]),
                "tnr_symbol" => (TNR, "Malgun Gothic", TNR, &["★ ☎ ✓ → ∑ 0123"]),
                "nsans_han" => (TNR, "Noto Sans KR", TNR, &[FS_HAN15]),
                _ => panic!("no case {id}"),
            };
            plain(fs_lines15(texts, ascii, east, cs, ""))
        }
        "korean" => {
            const SIG: &str = r#"<w:sig w:usb0="900002AF" w:usb1="29D77CFB" w:usb2="00000010" w:usb3="00000000" w:csb0="00080001" w:csb1="00000000"/>"#;
            let table = |font: &str, fields: &[(&str, &str)]| fs_with_font_table15(all(&[FS_LATIN15, FS_KO15], font), &[fs_entry15(font, fields)]);
            match name {
                "name_ko" => all(&[FS_LATIN15, FS_KO15], "Zq 없는글꼴"),
                "alt_ko_missing" => table(FS_MISSING15, &[("altName", "없는글꼴")]),
                "alt_batang_cs81" => table(FS_MISSING15, &[("altName", "바탕"), ("charset", "81")]),
                "alt_other_cs81_roman" => table(FS_MISSING15, &[("altName", "Zq Other"), ("charset", "81"), ("family", "roman"), ("pitch", "variable")]),
                "hcrb_cs81" => table("HCR Batang", &[("charset", "81")]),
                "hcrb_alt_ko_only" => table("HCR Batang", &[("altName", "함초롬바탕")]),
                "hgot_cs81_swiss" => table("Hancom Gothic", &[("charset", "81"), ("family", "swiss"), ("pitch", "variable")]),
                "sig_cs81" | "sig_full" => {
                    let panose = if name == "sig_full" { r#"<w:panose1 w:val="020B0503020000020004"/>"# } else { "" };
                    let entry = format!(r#"<w:font w:name="{FS_MISSING15}">{panose}<w:charset w:val="81"/><w:family w:val="swiss"/><w:pitch w:val="variable"/>{SIG}</w:font>"#);
                    fs_with_font_table15(all(&[FS_LATIN15, FS_KO15], FS_MISSING15), &[entry])
                }
                _ => panic!("no case {id}"),
            }
        }
        "han" => {
            let face = match name { "cam" => "Cambria", "geo" => "Georgia", "cour" => "Courier New", "seg" => "Segoe UI", "verd" => "Verdana", "cons" => "Consolas", "times" => "Times", "miss" => FS_MISSING15, _ => panic!("no case {id}") };
            plain(fs_lines15(&[FS_HAN15, FS_KANA15, FS_KO15], TNR, face, TNR, ""))
        }
        _ => panic!("no font family {family}"),
    }
}

/// The graphemes of page 1 as (grapheme, origin x, baseline, PostScript name of the face that draws it), sorted by line and x.
fn product_fonted15(bytes: &[u8]) -> Option<Vec<(String, f64, f64, String)>> {
    let scene = product_scene(bytes)?;
    let mut out = Vec::new();
    for primitive in &scene.pages[0].primitives {
        let Primitive::Text { text, origin, shaped, .. } = primitive else { continue };
        let starts = grapheme_starts(text);
        for (k, start) in starts.iter().enumerate() {
            let end = starts.get(k + 1).copied().unwrap_or(text.len());
            let g = &text[*start..end];
            if g.trim().is_empty() {
                continue;
            }
            let font = shaped.glyphs.iter().find(|glyph| glyph.grapheme_start as usize == k).and_then(|glyph| shaped.fonts_used.iter().find(|f| f.key == glyph.font_key)).map_or(String::new(), |f| f.postscript_name.clone());
            out.push((g.to_owned(), pt(origin.x + shaped.caret_x.get(k).copied().unwrap_or(0)), pt(origin.y), font));
        }
    }
    out.sort_by(|a, b| ((a.2 * 10.0).round(), a.1).partial_cmp(&((b.2 * 10.0).round(), b.1)).unwrap());
    Some(out)
}

/// A PDF font name of the raw data, or a product PostScript name, as they compare: Word writes the requested name of a registry
/// substitute, at most 24 characters of a PostScript name (`HancomMalangMalang-Regul`), and the instance of a variable font as its
/// family and subfamily (`Noto-Sans-KR-Light` for `NotoSansKR-Light`, `Noto-Sans-KR` for `NotoSansKR-Regular`). So the first 18
/// letters and digits, lower case, without a final `regular`.
fn fs_face15(name: &str) -> String {
    let name = name.rsplit('+').next().unwrap_or(name);
    let name = match name {
        "Times" => "TimesNewRomanPSMT",
        "Helvetica" => "ArialMT",
        _ => name,
    };
    let key: String = name.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    key.strip_suffix("regular").unwrap_or(&key).chars().take(18).collect()
}

/// The faces of a line as `face:text | …`, spaces left out.
fn fs_runs15<'a>(chars: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    let mut runs: Vec<(String, String)> = Vec::new();
    for (g, face) in chars {
        if g.trim().is_empty() {
            continue;
        }
        let face = fs_face15(face);
        match runs.last_mut() {
            Some((f, text)) if *f == face => text.push_str(g),
            _ => runs.push((face, g.to_owned())),
        }
    }
    runs.iter().map(|(f, t)| format!("{f}:{t}")).collect::<Vec<_>>().join(" | ")
}

/// Compares the test lines of every case of word-font-model.jsonl but those `skip` names (`id` for the whole case, `id#k` for its
/// k-th test line): the faces of each line (by PostScript name, spaces left out), every glyph's x and the line's baseline within
/// [`TOL_KERN`]. Returns the lines that differ.
fn fs_differences15(skip: &[&str]) -> Option<Vec<String>> {
    let mut differences = Vec::new();
    for record in include_str!("../../../../docs/office/word-font-model.jsonl").lines() {
        let record: serde_json::Value = serde_json::from_str(record).unwrap();
        let Some(id) = record["id"].as_str() else { continue };
        let id = id.strip_prefix("fsub/").unwrap();
        if skip.contains(&id) {
            continue;
        }
        let product = product_fonted15(&fs_case15(id))?;
        let mut lines: Vec<Vec<&(String, f64, f64, String)>> = Vec::new();
        for g in &product {
            match lines.last_mut() {
                Some(line) if (line[0].2 - g.2).abs() < 1.0 => line.push(g),
                _ => lines.push(vec![g]),
            }
        }
        let word = record["chars"].as_array().unwrap();
        let tests = &word[1..word.len() - 1];
        if lines.len() != word.len() {
            differences.push(format!("{id}: {} product lines, Word {}", lines.len(), word.len()));
            continue;
        }
        for (k, (wline, pline)) in tests.iter().zip(&lines[1..lines.len() - 1]).enumerate() {
            if skip.contains(&format!("{id}#{k}").as_str()) {
                continue;
            }
            let wline = wline.as_array().unwrap();
            let wchars: Vec<(&str, f64, f64, &str)> = wline.iter().map(|c| (c[0].as_str().unwrap(), c[1].as_f64().unwrap(), c[2].as_f64().unwrap(), c[4].as_str().unwrap())).filter(|c| !c.0.trim().is_empty()).collect();
            let wruns = fs_runs15(wchars.iter().map(|c| (c.0, c.3)));
            let pruns = fs_runs15(pline.iter().map(|g| (g.0.as_str(), g.3.as_str())));
            // Word's PDF lists characters and the product graphemes (Devanagari `हि` is one): each grapheme against the x of its first
            // character.
            let mut at = 0;
            let mut dx = 0.0f64;
            for g in pline {
                let Some(w) = wchars.get(at) else { dx = f64::INFINITY; break };
                dx = dx.max((w.1 - g.1).abs());
                let mut text = String::new();
                while text.len() < g.0.len() && at < wchars.len() {
                    text.push_str(wchars[at].0);
                    at += 1;
                }
                if text != g.0 {
                    dx = f64::INFINITY;
                    break;
                }
            }
            if at != wchars.len() {
                dx = f64::INFINITY;
            }
            let dy = (wchars[0].2 - pline[0].2).abs();
            if wruns != pruns || dx > TOL_KERN || dy > TOL_KERN {
                differences.push(format!("{id}#{k}: Word {wruns} / product {pruns} (x {dx:.2}, baseline {dy:.2} pt)"));
            }
        }
        let after = (word[word.len() - 1][0][2].as_f64().unwrap() - lines[lines.len() - 1][0].2).abs();
        if after > TOL_KERN {
            differences.push(format!("{id}: AFTER baseline {after:.2} pt off"));
        }
    }
    Some(differences)
}

/// Word 16 finds an installed font by its font family name (name ID 1) where the typographic family (name ID 16) differs: Malgun
/// Gothic Semilight, Segoe UI Semibold, Arial Black, Arial Narrow, Yu Gothic Light, Yu Gothic UI Semibold; and draws Times and
/// Helvetica in Times New Roman and Arial (word-font-model.md §4.1, F1). The Latin lines of those cases (their Hangul lines take
/// Word's fallback, F3), within 0.35 pt.
#[test]
fn word_16_finds_fonts_by_their_family_names() {
    const FONTS: &[&str] = &[
        "Times New Roman", "Malgun Gothic", "Arial", "Arial Black", "Arial Narrow", "Malgun Gothic Semilight",
        "Segoe UI Semibold", "Yu Gothic", "Yu Gothic Light",
    ];
    if !Product::new().has_fonts("word_16_finds_fonts_by_their_family_names", FONTS) {
        return;
    }
    let Some(differences) = fs_differences15(&[]) else { return };
    let checked = ["name/malsl_en#", "name/malsl_ko#", "name/segsb#0", "name/ariblk#0", "name/arinar#0", "name/yugl#0", "name/yuguisb#0", "name/times#0", "name/helv#0"];
    let wrong: Vec<&String> = differences.iter().filter(|d| checked.iter().any(|c| d.starts_with(c))).collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Word 16 draws a variable font at the instance its name or the run's weight gives: `Noto Sans KR` (default instance Thin) at
/// Regular, `Noto Sans KR Light`, `Noto Sans KR Medium`, `Bahnschrift Light`, `Bahnschrift SemiBold Condensed` (word-font-model.md
/// §4.1, F2). Their lines (Bahnschrift's Hangul line takes Word's fallback, F3), within 0.35 pt.
#[test]
fn word_16_draws_variable_fonts_at_their_named_instances() {
    const FONTS: &[&str] = &["Times New Roman", "Malgun Gothic", "Bahnschrift", "Malgun Gothic Semilight", "Noto Sans KR"];
    if !Product::new().has_fonts("word_16_draws_variable_fonts_at_their_named_instances", FONTS) {
        return;
    }
    let Some(differences) = fs_differences15(&[]) else { return };
    let checked = ["name/nsans#", "name/nsans_light#", "name/nsans_medium#", "name/nsans:", "name/nsans_light:", "name/nsans_medium:", "name/bahn_light#0", "name/bahn_sbc#0"];
    let wrong: Vec<&String> = differences.iter().filter(|d| checked.iter().any(|c| d.starts_with(c))).collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Word 16 draws a font that is not installed, and the characters a font lacks, in its substitutes: Cambria for Latin text (bold
/// kept) without a font table entry, the entry's faces with one (§4.7, measured with a new Word per case), Batang for Hangul, Han and kana and for all text of a font with a Hangul name, Leelawadee UI for Thai, Nirmala UI for
/// Devanagari, Segoe UI Symbol or Emoji for symbols; a line in several faces is as high as the highest (word-font-model.md §4.2, §4.3,
/// F3). All lines of the raw data within 0.35 pt but those §5 leaves: names the Korean Word does not find (F5), Office cloud fonts
/// (MS Mincho, Yu Mincho), Hangul drawn as empty boxes, Malgun Gothic Bold and TimesNewRomanPSMT (U2), Arabic (the PDF's character
/// order) and Noto Sans KR Han (U7).
#[test]
fn word_16_draws_missing_fonts_and_glyphs_in_its_substitutes() {
    const FONTS: &[&str] = &[
        "Times New Roman", "Malgun Gothic", "Ami R", "Arial", "Arial Black", "Arial Narrow", "Bahnschrift", "Batang", "Calibri",
        "Cambria", "Gulim", "HCR Batang", "HYGothic-Medium", "Hancom Gothic", "Hancom MalangMalang", "Leelawadee UI",
        "MS Gothic", "Malgun Gothic Semilight", "Microsoft YaHei", "Nirmala UI", "Noto Sans KR", "Segoe UI", "Segoe UI Emoji",
        "Segoe UI Semibold", "Segoe UI Symbol", "SimSun", "Yu Gothic", "Yu Gothic Light",
    ];
    if !Product::new().has_fonts("word_16_draws_missing_fonts_and_glyphs_in_its_substitutes", FONTS) {
        return;
    }
    let skip = [
        // F5.
        "name/hcrb_en", "name/hgot_en", "name/malang_en", "name/malang_typo_en", "name/malang_typo_ko", "ftab/hcrb_alt_ko",
        "korean/hcrb_cs81", "korean/hcrb_alt_ko_only", "korean/hgot_cs81_swiss",
        // Cloud fonts.
        "name/msmincho", "name/yumin", "glyph/ming_han#0", "glyph/tnr_ko#1", "glyph/tnr_ko#2", "glyph/tnr_ko_ja#1",
        "glyph/tnr_ko_ja#2", "glyph/tnr_ko_zh#1",
        // Empty boxes.
        "name/yugl#1", "name/yuguisb#1", "name/yahei_en#1", "name/yahei_zh#1", "name/msg_en#1", "name/msg_ja#1",
        "glyph/yahei_ko", "glyph/msg_ko", "glyph/yug_ko", "ftab/charset80_roman#1", "ftab/charset86_swiss#1",
        // Unknowns, Arabic.
        "name/mal_bold_full", "name/tnr_ps", "glyph/nsans_han#0", "glyph/tnr_arab",
    ];
    let Some(differences) = fs_differences15(&skip) else { return };
    assert!(differences.is_empty(), "{differences:#?}");
}

/// Prints the lines of word-font-model.jsonl the product draws differently.
#[test]
#[ignore]
fn fs_print_differences15() {
    for line in fs_differences15(&[]).unwrap_or_default() {
        println!("FSDIFF {line}");
    }
}

// ---- Round 16: the document grid (docs/office/word-docgrid-model.md) ----

const DG_WRAP_LA16: &str = "Grid text wraps over several lines in this one paragraph so that every line of it shows the pitch that the document grid gives to the lines of a paragraph which runs on for six lines or so on an A4 page with margins of one inch each.";
const DG_WRAP_KO16: &str = "문서 격자는 한 단락이 여러 줄로 넘어갈 때 줄마다 같은 간격을 주는지 보려는 글입니다. 한글 글꼴은 바탕이고 크기는 12 포인트이며, 이 단락은 여러 줄에 걸쳐 이어지도록 충분히 길게 썼습니다. 줄 간격과 글자 위치를 모두 잽니다.";

/// docgrid_cases.py `grid`: `kind` None leaves out `w:type`.
fn dg_grid16(kind: Option<&str>, pitch: u32, char_space: Option<i32>) -> String {
    let kind = kind.map_or_else(String::new, |kind| format!(r#" w:type="{kind}""#));
    let char_space = char_space.map_or_else(String::new, |cs| format!(r#" w:charSpace="{cs}""#));
    format!(r#"<w:docGrid{kind} w:linePitch="{pitch}"{char_space}/>"#)
}

/// docgrid_cases.py `para`'s settings: `w:line`/`w:lineRule`, space before and after (twips), `w:beforeLines`/`w:afterLines`
/// attributes `lines`, `extra` (w:snapToGrid) and `pstyle` before w:spacing, a mark (TNR 12 when `None`).
struct Dg16<'a> {
    line: u32,
    rule: &'a str,
    before: u32,
    after: u32,
    lines: &'a str,
    extra: &'a str,
    pstyle: Option<&'a str>,
    mark: Option<String>,
}

impl Default for Dg16<'_> {
    fn default() -> Self {
        Dg16 { line: 240, rule: "auto", before: 0, after: 0, lines: "", extra: "", pstyle: None, mark: None }
    }
}

fn dg_para16(body: &str, o: &Dg16<'_>) -> String {
    let pstyle = o.pstyle.map_or_else(String::new, |s| format!(r#"<w:pStyle w:val="{s}"/>"#));
    let mark = o.mark.clone().unwrap_or_else(|| rpr14("tnr", "tnr", 24, false));
    format!(
        r#"<w:p><w:pPr>{pstyle}{}<w:spacing w:before="{}"{} w:after="{}" w:line="{}" w:lineRule="{}"/>{mark}</w:pPr>{body}</w:p>"#,
        o.extra, o.before, o.lines, o.after, o.line, o.rule
    )
}

/// One paragraph per text, in `face` at `half` half-points.
fn dg_six16(texts: &[&str], face: &str, half: u32, o: &Dg16<'_>) -> String {
    texts.iter().map(|t| dg_para16(&r14(t, face, face, half, false), o)).collect()
}

/// docgrid_cases.py `table`: one 4000-twip column, a row per paragraph.
fn dg_table16(paragraphs: &[String]) -> String {
    let rows: String = paragraphs.iter().map(|p| format!(r#"<w:tr><w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/></w:tcPr>{p}</w:tc></w:tr>"#)).collect();
    format!(r#"<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid>{rows}</w:tbl>"#)
}

/// A docgrid_cases.py document: `B001 before`, `test`, `AFTER line` in a section with `grid`, a header and a footnote of their
/// blocks, the compatibility mode `compat`, `w:adjustLineHeightInTable`, a top margin of `top` twips, and the `NoSnap` style
/// (`w:snapToGrid` off).
fn dg_doc16(test: &str, grid: &str, header: Option<&str>, footnote: Option<&str>, compat: u32, adjust: bool, top: u32) -> Vec<u8> {
    let body = format!("{}{test}{}", join_b001(), line_para("AFTER line"));
    let mut package = Package::open(&package5(&body, header, None, footnote.map(|note| ("footnote", note)))).unwrap();
    let mut patch = |part: &str, edits: &[(&str, String)]| {
        let mut xml = String::from_utf8(package.part(part).unwrap().to_vec()).unwrap();
        for (old, new) in edits {
            assert!(xml.contains(old), "{part}: no {old}");
            xml = xml.replacen(old, new, 1);
        }
        package.set_part(part, xml.into_bytes()).unwrap();
    };
    patch("word/document.xml", &[("</w:sectPr>", format!("{grid}</w:sectPr>")), (r#"w:top="1440""#, format!(r#"w:top="{top}""#))]);
    let adjust = if adjust { "<w:compat><w:adjustLineHeightInTable/>" } else { "<w:compat>" };
    patch("word/settings.xml", &[("<w:compat>", adjust.to_owned()), (r#"w:val="15""#, format!(r#"w:val="{compat}""#))]);
    let no_snap = r#"<w:style w:type="paragraph" w:customStyle="1" w:styleId="NoSnap"><w:name w:val="NoSnap"/><w:pPr><w:snapToGrid w:val="0"/></w:pPr></w:style>"#;
    patch("word/styles.xml", &[("</w:styles>", format!("{no_snap}</w:styles>"))]);
    package.encode().unwrap()
}

/// The document of `dg/<id>` of docgrid_cases.py.
fn dg_case16(id: &str) -> Vec<u8> {
    let (family, name) = id.split_once('/').unwrap();
    let lines = |pitch: u32| dg_grid16(Some("lines"), pitch, None);
    let plain = |test: String| dg_doc16(&test, &lines(360), None, None, 15, false, 1440);
    let at = |pitch: u32, test: String| dg_doc16(&test, &lines(pitch), None, None, 15, false, 1440);
    let d = Dg16::default();
    let half = |size: &str| (size.parse::<f64>().unwrap() * 2.0).round() as u32;
    match family {
        "pitch" => {
            let (face, pitch) = name.split_once('_').unwrap();
            let pitch = pitch.parse().unwrap();
            if face == "tnr" { at(pitch, dg_six16(&EAL_LATIN14, "tnr", 24, &d)) } else { at(pitch, dg_six16(&EAL_KO14, face, 24, &d)) }
        }
        "size" => {
            let split = name.find(|c: char| c.is_ascii_digit()).unwrap();
            let (face, size) = name.split_at(split);
            let texts: &[&str] = if matches!(face, "tnr" | "cal") { &EAL_LATIN14 } else { &EAL_KO14 };
            plain(dg_six16(texts, face, half(size), &d))
        }
        "type" => {
            let (kind, face) = name.split_once('_').unwrap();
            let grid = match kind {
                "none" => dg_grid16(None, 360, None),
                "default" => dg_grid16(Some("default"), 360, None),
                "lines" => lines(360),
                "lac" => dg_grid16(Some("linesAndChars"), 360, Some(0)),
                _ => panic!("no type {kind}"),
            };
            let test = if face == "tnr" { dg_six16(&EAL_LATIN14, "tnr", 24, &d) } else { dg_six16(&EAL_KO14, "bat", 24, &d) };
            dg_doc16(&test, &grid, None, None, 15, false, 1440)
        }
        "rule" => {
            let (face, rule) = name.split_once('_').unwrap();
            let (line, rule) = match rule {
                "m08" => (192, "auto"), "m115" => (276, "auto"), "m15" => (360, "auto"), "m2" => (480, "auto"), "m3" => (720, "auto"),
                "exact12" => (240, "exact"), "exact24" => (480, "exact"), "atleast12" => (240, "atLeast"), "atleast24" => (480, "atLeast"),
                "atleast30" => (600, "atLeast"),
                other => panic!("no rule {other}"),
            };
            let o = Dg16 { line, rule, ..Dg16::default() };
            if face == "tnr" { plain(dg_six16(&EAL_LATIN14, "tnr", 24, &o)) } else { plain(dg_six16(&EAL_KO14, "bat", 24, &o)) }
        }
        "snap" => {
            let off = r#"<w:snapToGrid w:val="0"/>"#;
            match name {
                "off_tnr" => plain(dg_six16(&EAL_LATIN14, "tnr", 24, &Dg16 { extra: off, ..Dg16::default() })),
                "off_bat" => plain(dg_six16(&EAL_KO14, "bat", 24, &Dg16 { extra: off, ..Dg16::default() })),
                "style_off" => plain(dg_six16(&EAL_LATIN14, "tnr", 24, &Dg16 { pstyle: Some("NoSnap"), ..Dg16::default() })),
                "style_off_direct_on" => plain(dg_six16(&EAL_LATIN14, "tnr", 24, &Dg16 { pstyle: Some("NoSnap"), extra: r#"<w:snapToGrid w:val="1"/>"#, ..Dg16::default() })),
                _ => panic!("no snap {name}"),
            }
        }
        "space" => {
            let o = match name {
                "before120" => Dg16 { before: 120, ..Dg16::default() },
                "before240" => Dg16 { before: 240, ..Dg16::default() },
                "after120" => Dg16 { after: 120, ..Dg16::default() },
                "after180" => Dg16 { after: 180, ..Dg16::default() },
                "before180_after180" => Dg16 { before: 180, after: 180, ..Dg16::default() },
                "beforelines100" => Dg16 { lines: r#" w:beforeLines="100""#, ..Dg16::default() },
                "afterlines50" => Dg16 { lines: r#" w:afterLines="50""#, ..Dg16::default() },
                "beforelines50_before240" => Dg16 { before: 240, lines: r#" w:beforeLines="50""#, ..Dg16::default() },
                _ => panic!("no space {name}"),
            };
            plain(dg_six16(&EAL_LATIN14, "tnr", 24, &o))
        }
        "mix" => {
            let tail = match name {
                "tnr24" => r14(" big", "tnr", "mal", 48, false),
                "tnr30" => r14(" big", "tnr", "mal", 60, false),
                "bat" => r14(" 가나", "tnr", "bat", 24, false),
                "raised" => r#"<w:r><w:rPr><w:position w:val="12"/></w:rPr><w:t xml:space="preserve"> up</w:t></w:r>"#.to_owned(),
                _ => panic!("no mix {name}"),
            };
            plain((1..=6).map(|k| dg_para16(&(r14(&format!("Mixed line {k}"), "tnr", "mal", 24, false) + &tail), &d)).collect())
        }
        "wrap" => match name {
            "tnr" => plain(dg_para16(&r14(DG_WRAP_LA16, "tnr", "mal", 24, false), &d)),
            "bat" => plain(dg_para16(&r14(DG_WRAP_KO16, "bat", "bat", 24, false), &d)),
            "tnr_240" => at(240, dg_para16(&r14(DG_WRAP_LA16, "tnr", "mal", 24, false), &d)),
            _ => panic!("no wrap {name}"),
        },
        "empty" => {
            let mark = match name { "tnr" => None, "bat" => Some(rpr14("bat", "bat", 24, false)), "tnr30" => Some(rpr14("tnr", "mal", 60, false)), _ => panic!("no empty {name}") };
            plain((0..6).map(|_| dg_para16("", &Dg16 { mark: mark.clone(), ..Dg16::default() })).collect())
        }
        "table" => {
            let (face, adjust) = (name.trim_end_matches("_adjust"), name.ends_with("_adjust"));
            let paragraphs: Vec<String> = if face == "tnr" {
                EAL_LATIN14.iter().map(|t| dg_para16(&r14(t, "tnr", "mal", 24, false), &d)).collect()
            } else {
                EAL_KO14.iter().map(|t| dg_para16(&r14(t, "bat", "bat", 24, false), &d)).collect()
            };
            dg_doc16(&dg_table16(&paragraphs), &lines(360), None, None, 15, adjust, 1440)
        }
        "compat" => {
            let (mode, face) = name.split_once('_').unwrap();
            let test = if face == "tnr" { dg_six16(&EAL_LATIN14, "tnr", 24, &d) } else { dg_six16(&EAL_KO14, "bat", 24, &d) };
            dg_doc16(&test, &lines(360), None, None, mode.parse().unwrap(), false, 1440)
        }
        "story" => {
            let three: String = (1..=3).map(|k| dg_para16(&r14(&format!("Story line {k}"), "tnr", "mal", 24, false), &d)).collect();
            let six = dg_six16(&EAL_LATIN14, "tnr", 24, &d);
            match name {
                "header" => dg_doc16(&six, &lines(360), Some(&three), None, 15, false, 1440),
                "footnote" => {
                    let reference = r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r>"#;
                    let test = dg_para16(&(r14("Noted line", "tnr", "mal", 24, false) + reference), &d) + &dg_six16(&EAL_LATIN14[1..], "tnr", 24, &d);
                    dg_doc16(&test, &lines(360), None, Some(&three), 15, false, 1440)
                }
                "top1500" => dg_doc16(&six, &lines(360), None, None, 15, false, 1500),
                _ => panic!("no story {name}"),
            }
        }
        "chars" => {
            let (face, extra) = match name {
                "lac0_mal" => ("mal", ""),
                "lac0_snapoff" => ("bat", r#"<w:snapToGrid w:val="0"/>"#),
                _ => ("bat", ""),
            };
            let o = Dg16 { extra, ..Dg16::default() };
            let lines = [r14("가나다라마바사 한글 글자", face, face, 24, false), r14("Latin text line ABC", "tnr", "mal", 24, false), r14("가나 ABC 다라 123", "tnr", face, 24, false), r14("一二三四 漢字", face, face, 24, false), r14(DG_WRAP_KO16, face, face, 24, false)];
            let test: String = lines.iter().map(|line| dg_para16(line, &o)).collect();
            let grid = match name {
                "lac2048" => dg_grid16(Some("linesAndChars"), 360, Some(2048)),
                "lacm2048" => dg_grid16(Some("linesAndChars"), 360, Some(-2048)),
                "lac4096" => dg_grid16(Some("linesAndChars"), 360, Some(4096)),
                "nogrid" => String::new(),
                _ => dg_grid16(Some("linesAndChars"), 360, Some(0)),
            };
            let bytes = dg_doc16(&test, &grid, None, None, 15, false, 1440);
            if name != "lac0_def105" {
                return bytes;
            }
            let mut package = Package::open(&bytes).unwrap();
            let styles = String::from_utf8(package.part("word/styles.xml").unwrap().to_vec()).unwrap().replacen(r#"<w:sz w:val="24"/><w:szCs w:val="24"/>"#, r#"<w:sz w:val="21"/><w:szCs w:val="21"/>"#, 1);
            package.set_part("word/styles.xml", styles.into_bytes()).unwrap();
            package.encode().unwrap()
        }
        "cross" if name.starts_with("lac_") => {
            let lac = dg_grid16(Some("linesAndChars"), 360, Some(2048));
            let ko = r14("가나다라마바사 한글 글자", "bat", "bat", 24, false);
            let la = r14("Latin text line ABC", "tnr", "mal", 24, false);
            let plain = dg_para16(&ko, &d) + &dg_para16(&la, &d);
            let batang = |extra: &str| format!(r#"<w:r><w:rPr><w:rFonts w:ascii="Batang" w:hAnsi="Batang" w:eastAsia="Batang" w:cs="Batang"/>{extra}<w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr><w:t xml:space="preserve">가나다라마바사 한글 글자</w:t></w:r>"#);
            let off = Dg16 { extra: r#"<w:snapToGrid w:val="0"/>"#, ..Dg16::default() };
            match name {
                "lac_para_off" => dg_doc16(&(dg_para16(&ko, &off) + &dg_para16(&la, &off) + &plain), &lac, None, None, 15, false, 1440),
                "lac_run_off" => dg_doc16(&(dg_para16(&batang(r#"<w:snapToGrid w:val="0"/>"#), &d) + &plain), &lac, None, None, 15, false, 1440),
                "lac_spacing20" => dg_doc16(&(dg_para16(&batang(r#"<w:spacing w:val="20"/>"#), &d) + &plain), &lac, None, None, 15, false, 1440),
                "lac_table" => dg_doc16(&(dg_table16(&[dg_para16(&ko, &d), dg_para16(&la, &d)]) + &plain), &lac, None, None, 15, false, 1440),
                "lac_header" => dg_doc16(&plain, &lac, Some(&plain), None, 15, false, 1440),
                _ => panic!("no cross {name}"),
            }
        }
        "cross" if name.contains("lines") => {
            let (grid, lines) = match name {
                "nogrid_beforelines100" => (String::new(), r#" w:beforeLines="100""#),
                "nogrid_afterlines50" => (String::new(), r#" w:afterLines="50""#),
                "pitch_none_beforelines100" => (dg_grid16(None, 360, None), r#" w:beforeLines="100""#),
                _ => panic!("no cross {name}"),
            };
            dg_doc16(&dg_six16(&EAL_LATIN14, "tnr", 24, &Dg16 { lines, ..Dg16::default() }), &grid, None, None, 15, false, 1440)
        }
        "cross" => {
            let (half, line, rule) = match name {
                "tnr20_m15" => (40, 360, "auto"),
                "tnr20_m08" => (40, 192, "auto"),
                "tnr30_atleast24" => (60, 480, "atLeast"),
                _ => panic!("no cross {name}"),
            };
            plain(dg_six16(&EAL_LATIN14, "tnr", half, &Dg16 { line, rule, ..Dg16::default() }))
        }
        _ => panic!("no grid family {family}"),
    }
}

/// The cases of word-docgrid-model.jsonl whose characters (`#k`: the k-th, in the order of [`product_graphemes13`]) the product
/// draws more than 0.35 pt from Word's, with the reason; `cases` are the ids to compare.
fn dg_differences16(cases: &[&str], skip_chars: &[&str]) -> Option<Vec<String>> {
    let mut differences = Vec::new();
    for record in include_str!("../../../../docs/office/word-docgrid-model.jsonl").lines() {
        let record: serde_json::Value = serde_json::from_str(record).unwrap();
        let Some(id) = record["id"].as_str() else { continue };
        let id = id.strip_prefix("dg/").unwrap();
        if !cases.contains(&id) {
            continue;
        }
        let product = product_graphemes13(&dg_case16(id))?;
        let mut word: Vec<(String, f64, f64)> = record["chars"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|line| line.as_array().unwrap().iter())
            .map(|c| (c[0].as_str().unwrap().to_owned(), c[1].as_f64().unwrap(), c[2].as_f64().unwrap()))
            .filter(|c| !c.0.trim().is_empty())
            .collect();
        word.sort_by(|a, b| ((a.2 * 10.0).round(), a.1).partial_cmp(&((b.2 * 10.0).round(), b.1)).unwrap());
        if word.len() != product.len() {
            differences.push(format!("{id}: product {} characters, Word {}", product.len(), word.len()));
            continue;
        }
        for (k, (w, p)) in word.iter().zip(&product).enumerate() {
            if skip_chars.contains(&format!("{id}#{k}").as_str()) {
                continue;
            }
            if w.0 != p.0 || (w.1 - p.1).abs() > TOL_KERN || (w.2 - p.2).abs() > TOL_KERN {
                differences.push(format!("{id}#{k}: Word {w:?}, product {p:?}"));
                break;
            }
        }
    }
    Some(differences)
}

/// Word 16's line grid (word-docgrid-model.md §3.1-§3.5, word-docgrid-model.jsonl, every character on page 1 within 0.35 pt): a
/// line takes the smallest whole number of pitches that holds it, its text centred; a multiple at least its multiple of the pitch;
/// an exact line no grid; an at-least line the larger of its value and the pitches; body and footnote text only (table cells with
/// `w:adjustLineHeightInTable`, not headers); `w:snapToGrid` off in the paragraph or its style; no grid without a line grid type.
/// Left out: the superscript reference mark of `story/footnote`, raised half a point under Word's (U1 of word-vertalign-model.md).
#[test]
fn word_16_lines_take_the_document_grid() {
    const FONTS: &[&str] = &["Times New Roman", "Malgun Gothic", "Batang", "Calibri"];
    if !Product::new().has_fonts("word_16_lines_take_the_document_grid", FONTS) {
        return;
    }
    let cases = [
        "pitch/tnr_200", "pitch/tnr_240", "pitch/tnr_276", "pitch/tnr_300", "pitch/tnr_312", "pitch/tnr_360", "pitch/tnr_400",
        "pitch/tnr_480", "pitch/tnr_600", "pitch/bat_240", "pitch/bat_312", "pitch/bat_360", "pitch/bat_400", "pitch/mal_240",
        "pitch/mal_312", "pitch/mal_360", "pitch/mal_400", "size/tnr8", "size/tnr10", "size/tnr10.5", "size/tnr11", "size/tnr14",
        "size/tnr16", "size/tnr18", "size/tnr20", "size/tnr24", "size/tnr30", "size/cal11", "size/bat10", "size/bat14", "size/bat20",
        "size/mal10", "size/mal14", "size/mal20", "size/mal11", "type/none_tnr", "type/none_bat", "type/default_tnr",
        "type/default_bat", "type/lines_tnr", "type/lines_bat", "type/lac_tnr", "type/lac_bat", "rule/tnr_m08", "rule/tnr_m115",
        "rule/tnr_m15", "rule/tnr_m2", "rule/tnr_m3", "rule/tnr_exact12", "rule/tnr_exact24", "rule/tnr_atleast12",
        "rule/tnr_atleast24", "rule/tnr_atleast30", "rule/bat_m115", "rule/bat_m15", "rule/bat_m2", "rule/bat_exact24",
        "rule/bat_atleast24", "snap/off_tnr", "snap/off_bat", "snap/style_off", "snap/style_off_direct_on", "space/before120",
        "space/before240", "space/after120", "space/after180", "space/before180_after180", "mix/tnr24", "mix/tnr30", "mix/bat",
        "mix/raised", "wrap/tnr", "wrap/bat", "wrap/tnr_240", "empty/tnr", "empty/bat", "empty/tnr30", "table/tnr", "table/bat",
        "table/tnr_adjust", "table/bat_adjust", "compat/14_tnr", "compat/14_bat", "compat/12_tnr", "compat/12_bat", "compat/11_tnr",
        "compat/11_bat", "story/header", "story/footnote", "story/top1500", "cross/tnr20_m15", "cross/tnr20_m08",
        "cross/tnr30_atleast24",
    ];
    let Some(differences) = dg_differences16(&cases, &["story/footnote#10"]) else { return };
    assert!(differences.is_empty(), "{differences:#?}");
}

/// Word 16's space in lines (word-docgrid-model.md §3.4, word-docgrid-model.jsonl, every character on page 1 within 0.35 pt):
/// `w:beforeLines` and `w:afterLines` are hundredths of the section's line pitch, 12 pt without a line grid, and take the place of
/// `w:before` and `w:after`.
#[test]
fn word_16_spacing_in_lines_follows_the_line_pitch() {
    let cases = [
        "space/beforelines100", "space/afterlines50", "space/beforelines50_before240", "cross/nogrid_beforelines100",
        "cross/nogrid_afterlines50", "cross/pitch_none_beforelines100",
    ];
    let Some(differences) = dg_differences16(&cases, &[]) else { return };
    assert!(differences.is_empty(), "{differences:#?}");
}

/// Word 16's character grid (word-docgrid-model.md §3.6, word-docgrid-model.jsonl, every character on page 1 within 0.35 pt):
/// `linesAndChars` adds `w:charSpace` / 4096 pt after every character of the body and its table cells, also after `w:spacing`, but
/// not in a run whose `w:snapToGrid` is off or in a header; a paragraph's `w:snapToGrid` off keeps it; `w:charSpace` 0 adds
/// nothing, whatever the document's font size. Left out: `snapToChars` (U2).
#[test]
fn word_16_characters_take_the_character_grid() {
    const FONTS: &[&str] = &["Times New Roman", "Malgun Gothic", "Batang"];
    if !Product::new().has_fonts("word_16_characters_take_the_character_grid", FONTS) {
        return;
    }
    let cases = [
        "chars/lac0", "chars/lac2048", "chars/lacm2048", "chars/lac4096", "chars/lac0_def105", "chars/lac0_mal", "chars/lac0_snapoff",
        "chars/nogrid", "cross/lac_para_off", "cross/lac_run_off", "cross/lac_spacing20", "cross/lac_table", "cross/lac_header",
    ];
    let Some(differences) = dg_differences16(&cases, &[]) else { return };
    assert!(differences.is_empty(), "{differences:#?}");
}

// ---- Round 17: superscript and subscript (docs/office/word-vertalign-model.md) ----

/// The font of a key of vertalign_cases.py `FIT_FACES` ([`face14`] for the others).
fn face17(key: &str) -> &'static str {
    match key {
        "geo" => "Georgia", "ver" => "Verdana", "tah" => "Tahoma", "seg" => "Segoe UI", "con" => "Consolas", "cou" => "Courier New",
        "cen" => "Century", "gar" => "Garamond", "pal" => "Palatino Linotype", "syl" => "Sylfaen", "imp" => "Impact",
        "luc" => "Lucida Sans", "bahn" => "Bahnschrift", "rock" => "Rockwell", "goudy" => "Goudy Old Style", "calisto" => "Calisto MT",
        "treb" => "Trebuchet MS", "comic" => "Comic Sans MS", "cons" => "Constantia", "bkant" => "Book Antiqua",
        "frank" => "Franklin Gothic Book",
        _ => face14(key),
    }
}

/// A vertalign_cases.py run's settings: `w:rStyle`, the eastAsia face (`face` when `None`), `w:spacing` (twips), `w:position`
/// (half-points), `w:vertAlign`.
#[derive(Clone, Copy, Default)]
struct Va17<'a> {
    rstyle: Option<&'a str>,
    east: Option<&'a str>,
    spacing: Option<i32>,
    pos: Option<i32>,
    va: Option<&'a str>,
}

/// vertalign_cases.py `run`: `text` in `face` at `half` half-points.
fn va_run17(text: &str, face: &str, half: u32, o: Va17<'_>) -> String {
    let (f, e) = (face17(face), face17(o.east.unwrap_or(face)));
    let rstyle = o.rstyle.map_or_else(String::new, |s| format!(r#"<w:rStyle w:val="{s}"/>"#));
    let spacing = o.spacing.map_or_else(String::new, |s| format!(r#"<w:spacing w:val="{s}"/>"#));
    let pos = o.pos.map_or_else(String::new, |p| format!(r#"<w:position w:val="{p}"/>"#));
    let va = o.va.map_or_else(String::new, |v| format!(r#"<w:vertAlign w:val="{v}"/>"#));
    format!(
        r#"<w:r><w:rPr>{rstyle}<w:rFonts w:ascii="{f}" w:hAnsi="{f}" w:eastAsia="{e}" w:cs="{f}"/>{spacing}{pos}<w:sz w:val="{half}"/><w:szCs w:val="{half}"/>{va}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#
    )
}

const SUP17: Va17<'static> = Va17 { rstyle: None, east: None, spacing: None, pos: None, va: Some("superscript") };
const SUB17: Va17<'static> = Va17 { rstyle: None, east: None, spacing: None, pos: None, va: Some("subscript") };

/// vertalign_cases.py `five`: base text then a superscript run, base then a subscript run, a superscript run alone, a subscript run
/// alone, base, superscript, base, subscript, base in one line. `o` (its `va` replaced) goes to every run.
fn va_five17(face: &str, half: u32, (base, sample): (&str, &str), o: Va17<'_>) -> String {
    let r = |t: &str, va: Option<&str>| va_run17(t, face, half, Va17 { va, ..o });
    let (sup, sub) = (Some("superscript"), Some("subscript"));
    [
        r(&format!("{base}sup "), None) + &r(&format!("S{sample}"), sup),
        r(&format!("{base}sub "), None) + &r(&format!("D{sample}"), sub),
        r(&format!("S{sample}"), sup),
        r(&format!("D{sample}"), sub),
        r(base, None) + &r("up", sup) + &r(" mid ", None) + &r("down", sub) + &r(" end", None),
    ]
    .iter()
    .map(|body| para14(body, 240, "auto", None))
    .collect()
}

/// The character styles `Sup` (superscript) and `Sub` (subscript) of vertalign_cases.py `styles`.
const VA_STYLES17: &str = r#"<w:style w:type="character" w:customStyle="1" w:styleId="Sup"><w:name w:val="Sup"/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style><w:style w:type="character" w:customStyle="1" w:styleId="Sub"><w:name w:val="Sub"/><w:rPr><w:vertAlign w:val="subscript"/></w:rPr></w:style>"#;

const VA_FIT17: [&str; 32] = [
    "tnr", "cal", "ari", "cam", "bat", "mal", "nsans", "yug", "geo", "ver", "tah", "seg", "con", "cou", "cen", "gar", "pal", "syl", "imp",
    "luc", "sim", "msg", "bahn", "rock", "goudy", "calisto", "treb", "comic", "cons", "bkant", "frank", "gul",
];
const VA_SCAN17: [&str; 14] = ["tnr", "cal", "ari", "cam", "gar", "cou", "con", "seg", "bat", "geo", "yug", "ver", "mal", "imp"];
const VA_SCAN_SIZES17: [u32; 24] = [8, 9, 10, 11, 12, 13, 14, 15, 16, 18, 20, 22, 24, 28, 32, 36, 40, 48, 56, 64, 72, 96, 120, 144];

/// The document of `va/<id>` of vertalign_cases.py.
fn va_case17(id: &str) -> Vec<u8> {
    let (family, name) = id.split_once('/').unwrap();
    let doc = |test: String| tab_doc11(&test, VA_STYLES17, "", None);
    let half = |size: &str| (size.parse::<f64>().unwrap() * 2.0).round() as u32;
    let p = |body: String| para14(&body, 240, "auto", None);
    let tnr = |t: &str| va_run17(t, "tnr", 24, Va17::default());
    let tnr_o = |t: &str, o: Va17<'_>| va_run17(t, "tnr", 24, o);
    match family {
        "size" => doc(va_five17("tnr", half(name.trim_start_matches("tnr")), ("Base ", "AbCx 12"), Va17::default())),
        "font" => {
            let split = name.find(|c: char| c.is_ascii_digit()).unwrap();
            let (face, size) = name.split_at(split);
            let text = match face {
                "bat" | "mal" | "gul" | "nsans" => ("가나 ", "가나Ab 12"),
                "yug" => ("漢字 ", "漢字Ab 12"),
                _ => ("Base ", "AbCx 12"),
            };
            doc(va_five17(face, half(size), text, Va17::default()))
        }
        "mix" => match name {
            "pos" => doc(va_five17("tnr", 24, ("Base ", "AbCx 12"), Va17 { pos: Some(12), ..Va17::default() })
                + &p(tnr("Base ") + &tnr_o("Dlow", Va17 { pos: Some(-12), ..SUB17 }) + &tnr(" end"))),
            "style" => doc(p(tnr("Base sup ") + &tnr_o("SAbCx 12", Va17 { rstyle: Some("Sup"), ..Va17::default() }))
                + &p(tnr("Base sub ") + &tnr_o("DAbCx 12", Va17 { rstyle: Some("Sub"), ..Va17::default() }))
                + &p(tnr("Base off ") + &tnr_o("BAbCx 12", Va17 { rstyle: Some("Sup"), va: Some("baseline"), ..Va17::default() }))),
            "spacing" => doc(va_five17("tnr", 24, ("Base ", "AbCx 12"), Va17 { spacing: Some(40), ..Va17::default() })),
            "big" => doc(p(tnr("Base ") + &va_run17("Big ", "tnr", 48, Va17::default()) + &tnr_o("SAbCx 12", SUP17))
                + &p(tnr("Base ") + &va_run17("SBig 24", "tnr", 48, SUP17))
                + &p(tnr("Base ") + &va_run17("Big ", "tnr", 48, Va17::default()) + &tnr_o("DAbCx 12", SUB17))
                + &p(tnr("Base ") + &va_run17("DBig 24", "tnr", 48, SUB17))),
            "hangul" => doc(p(tnr("Base ") + &tnr_o("가나Ab", Va17 { east: Some("mal"), ..SUP17 }))
                + &p(tnr("Base ") + &tnr_o("가나Ab", Va17 { east: Some("mal"), ..SUB17 }))),
            _ => {
                let (line, rule) = match name {
                    "exact12" => (240, "exact"),
                    "exact24" => (480, "exact"),
                    "m2" => (480, "auto"),
                    "atleast24" => (480, "atLeast"),
                    _ => panic!("no mix {name}"),
                };
                let lp = |body: String| para14(&body, line, rule, None);
                doc(lp(tnr("Base sup ") + &tnr_o("SAbCx 12", SUP17)) + &lp(tnr("Base sub ") + &tnr_o("DAbCx 12", SUB17))
                    + &lp(tnr_o("SAbCx 12", SUP17)) + &lp(tnr_o("DAbCx 12", SUB17)))
            }
        },
        "fit" => doc([144, 24]
            .iter()
            .flat_map(|&h| [SUP17, SUB17].map(|o| p(va_run17("Hx", name, h, Va17::default()) + &va_run17("Hx", name, h, o))))
            .collect()),
        "scan" => doc(VA_SCAN_SIZES17
            .iter()
            .map(|&s| {
                let r = |o: Va17<'_>| va_run17("H", name, s * 2, o);
                p(r(Va17::default()) + &r(SUP17) + &r(Va17::default()) + &r(SUB17))
            })
            .collect()),
        _ => panic!("no va family {family}"),
    }
}

/// The characters of `va/<id>` cases on page 1 that the product draws away from Word's (word-vertalign-model.jsonl). `relative`:
/// each character against its Word line's first character, else on the page. x more than [`TOL_KERN`] off, the baseline more than
/// [`TOL_KERN`], a superscript or subscript character (smaller than its Word line's first character, or than every run size of a
/// `size`, `font` or `mix` case) too since §8 (U1); in an East Asian face ([`VA_EAST_ASIAN17`]) 0.6 pt against its line (half a
/// point of U1 and the 0.06 pt Word's PDF adds to a smaller character's baseline), on the page half a point more than
/// [`TOL_KERN`]. Word lines whose first character's size, rounded, is in
/// `skip_lines` (`<id>@<size>`) are left out. Also the number of superscript and subscript characters compared and of those within
/// 0.25 pt.
fn va_differences17(cases: &[&str], skip_lines: &[&str], relative: bool) -> Option<(Vec<String>, usize, usize)> {
    struct Char17 { g: String, x: f64, y: f64, script: bool, skipped: bool, line: usize, first: bool }
    let mut differences = Vec::new();
    let (mut scripts, mut close) = (0, 0);
    for record in include_str!("../../../../docs/office/word-vertalign-model.jsonl").lines() {
        let record: serde_json::Value = serde_json::from_str(record).unwrap();
        let Some(id) = record["id"].as_str() else { continue };
        let id = id.strip_prefix("va/").unwrap();
        if !cases.contains(&id) {
            continue;
        }
        let product = product_graphemes13(&va_case17(id))?;
        // The run sizes of the case (pt), `None` for `fit` and `scan`, whose lines start with a run of the line's size.
        let nominal: Option<Vec<f64>> = match id.split_once('/').unwrap() {
            ("size" | "font", name) => Some(vec![name.trim_start_matches(|c: char| c.is_ascii_alphabetic()).parse().unwrap()]),
            ("mix", _) => Some(vec![12.0, 24.0]),
            _ => None,
        };
        let mut word: Vec<Char17> = Vec::new();
        for (line, chars) in record["chars"].as_array().unwrap().iter().enumerate() {
            let chars: Vec<&serde_json::Value> = chars.as_array().unwrap().iter().filter(|c| !c[0].as_str().unwrap().trim().is_empty()).collect();
            let Some(base) = chars.first().map(|c| c[5].as_f64().unwrap()) else { continue };
            let skipped = skip_lines.contains(&format!("{id}@{}", base.round()).as_str());
            for (k, c) in chars.iter().enumerate() {
                let size = c[5].as_f64().unwrap();
                let (g, x, y) = (c[0].as_str().unwrap().to_owned(), c[1].as_f64().unwrap(), c[2].as_f64().unwrap());
                let script = size < base - 0.01 || nominal.as_ref().is_some_and(|n| n.iter().all(|n| (size - n).abs() > 0.1));
                word.push(Char17 { g, x, y, script, skipped, line, first: k == 0 });
            }
        }
        word.sort_by(|a, b| ((a.y * 10.0).round(), a.x).partial_cmp(&((b.y * 10.0).round(), b.x)).unwrap());
        if word.len() != product.len() {
            differences.push(format!("{id}: product {} characters, Word {}", product.len(), word.len()));
            continue;
        }
        let first: BTreeMap<usize, usize> = word.iter().enumerate().filter(|(_, w)| w.first).map(|(k, w)| (w.line, k)).collect();
        for (k, (w, p)) in word.iter().zip(&product).enumerate() {
            if w.skipped {
                continue;
            }
            let (ox, oy, px, py) = if relative {
                let f = first[&w.line];
                (word[f].x, word[f].y, product[f].1, product[f].2)
            } else {
                (0.0, 0.0, 0.0, 0.0)
            };
            let (dx, dy) = (((w.x - ox) - (p.1 - px)).abs(), ((w.y - oy) - (p.2 - py)).abs());
            if w.script {
                scripts += 1;
                close += usize::from(dy <= 0.25);
            }
            // An East Asian face keeps U1's half point (its line is 1.3 times its Windows height; §8 is for Latin faces).
            let east_asian = VA_EAST_ASIAN17.iter().any(|f| id.split('/').nth(1).is_some_and(|n| n.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.') == *f));
            let tol_y = match (w.script, east_asian, relative) {
                (false, _, _) | (true, false, _) => TOL_KERN,
                (true, true, true) => 0.6,
                (true, true, false) => 0.5 + TOL_KERN,
            };
            if w.g != p.0 || dx > TOL_KERN || dy > tol_y {
                differences.push(format!("{id}#{k}: Word {:?}, product {p:?}", (&w.g, w.x, w.y)));
                break;
            }
        }
    }
    Some((differences, scripts, close))
}

/// Word 16's superscript and subscript characters (word-vertalign-model.md §요약 1-4, word-vertalign-model.jsonl `fit` and `scan`,
/// 46 fonts and sizes from 8 to 72 pt): drawn at the face's OS/2 superscript (subscript) size in half points, raised by the smaller
/// of the OS/2 offset and what keeps their top under the line's (lowered by the smaller of the offset and the line's depth times
/// b − s), 0.6 b for a face whose offset is unusable or, in half points, half a point or more under a quarter of b (U2: Garamond 12,
/// 14, 16 pt and up, Cambria 64 pt and up); a Latin face's room from its GDI values at 600 dpi (§8, U1). Against the line's first
/// character, within [`TOL_KERN`] (East Asian faces 0.6 pt, U1), 95 percent within 0.25 pt. Left out: SimSun (U5) and Goudy Old
/// Style (the product's `H` is 1.7 pt wider at 72 pt).
#[test]
fn word_16_scripts_take_the_os2_size_and_offset() {
    const FONTS: &[&str] = &[
        "Times New Roman", "Malgun Gothic", "Arial", "Bahnschrift", "Batang", "Book Antiqua", "Calibri", "Calisto MT", "Cambria",
        "Century", "Comic Sans MS", "Consolas", "Constantia", "Courier New", "Franklin Gothic Book", "Garamond", "Georgia",
        "Gulim", "Impact", "Lucida Sans", "MS Gothic", "Noto Sans KR", "Palatino Linotype", "Rockwell", "Segoe UI", "Sylfaen",
        "Tahoma", "Trebuchet MS", "Verdana", "Yu Gothic",
    ];
    if !Product::new().has_fonts("word_16_scripts_take_the_os2_size_and_offset", FONTS) {
        return;
    }
    let mut cases: Vec<String> = VA_FIT17.iter().filter(|f| !["sim", "goudy"].contains(f)).map(|f| format!("fit/{f}")).collect();
    cases.extend(VA_SCAN17.iter().map(|f| format!("scan/{f}")));
    let cases: Vec<&str> = cases.iter().map(String::as_str).collect();
    let Some((differences, scripts, close)) = va_differences17(&cases, &[], true) else { return };
    assert!(differences.is_empty(), "{differences:#?}");
    assert!(close * 100 >= scripts * 95, "{close} of {scripts} superscript and subscript characters within 0.25 pt");
}

/// The East Asian faces of vertalign_cases.py (`FIT_FACES` keys), whose superscript and subscript characters keep U1's half point.
const VA_EAST_ASIAN17: &[&str] = &["bat", "gul", "mal", "yug", "msg", "nsans", "sim"];

/// Word 16's lines with superscript and subscript runs (word-vertalign-model.md §요약 6-7, word-vertalign-model.jsonl, every character
/// on page 1): a superscript or subscript run takes the box of its own size in its line, not raised or lowered (a run alone in its
/// line makes the line of its size; a 24 pt superscript in a 12 pt line, a 24 pt line), and `w:position` moves a run's box (a line
/// of raised runs has nothing below its baseline); exact, multiple and at-least lines, `w:spacing`, character styles and East Asian
/// fonts; a direct `w:vertAlign` `baseline` over a superscript character style. Within [`TOL_KERN`] (superscript and subscript
/// characters of East Asian faces half a point more, U1); Hangul in a Times New Roman superscript run takes Malgun Gothic's raise
/// (`mix/hangul`, U4). Left out: MS Gothic (U3), SimSun (U5), Goudy Old Style (the product's `H` is 1.7 pt wider at 72 pt) and Noto
/// Sans KR (U6).
#[test]
fn word_16_script_runs_take_their_own_size_in_the_line() {
    const FONTS: &[&str] = &[
        "Times New Roman", "Malgun Gothic", "Arial", "Bahnschrift", "Batang", "Book Antiqua", "Calibri", "Calisto MT", "Cambria",
        "Century", "Comic Sans MS", "Consolas", "Constantia", "Courier New", "Franklin Gothic Book", "Garamond", "Georgia",
        "Gulim", "Impact", "Lucida Sans", "Noto Sans KR", "Palatino Linotype", "Rockwell", "Segoe UI", "Sylfaen", "Tahoma",
        "Trebuchet MS", "Verdana", "Yu Gothic",
    ];
    if !Product::new().has_fonts("word_16_script_runs_take_their_own_size_in_the_line", FONTS) {
        return;
    }
    let mut cases: Vec<String> = ["8", "9", "10", "10.5", "11", "12", "14", "16", "20", "24", "36"].iter().map(|s| format!("size/tnr{s}")).collect();
    cases.extend(["cal", "ari", "cam", "bat", "mal", "gul", "yug"].iter().flat_map(|f| [format!("font/{f}12"), format!("font/{f}24")]));
    cases.extend(["pos", "style", "spacing", "exact12", "exact24", "m2", "atleast24", "big", "hangul"].iter().map(|m| format!("mix/{m}")));
    cases.extend(VA_FIT17.iter().filter(|f| !["sim", "goudy", "msg"].contains(f)).map(|f| format!("fit/{f}")));
    cases.extend(VA_SCAN17.iter().map(|f| format!("scan/{f}")));
    let cases: Vec<&str> = cases.iter().map(String::as_str).collect();
    let Some((differences, _, _)) = va_differences17(&cases, &[], false) else { return };
    assert!(differences.is_empty(), "{differences:#?}");
}

// ---------------------------------------------------------------------------------------------------------------------------------
// 18th round: justified lines squeezed to hold one more word (docs/office/word-justify-model.md, justify_cases.py,
// word-justify-model.jsonl).

const LA_WORDS18: &str = "alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november";
const KO_WORDS18: &str = "가나다 라마바 사아자 차카타 파하가 나다라 마바사 아자차 카타파 하가나 다라마 바사아 자차카 타파하";
const SHORT18: &str = "time area line page word text form rule mark size type font case cell list item note side edge part view zone fill step";

/// The fonts (Latin, East Asian) and words of a text of justify_cases.py (`TEXTS` by key, `GAP_TEXTS` with a `gap:` prefix).
fn jus_text18(key: &str) -> (&'static str, &'static str, Vec<&'static str>) {
    let repeat = |w: &'static str, n: usize| vec![w; n];
    match key {
        "la" => ("tnr", "mal", LA_WORDS18.split(' ').collect()),
        "ko" => ("tnr", "mal", KO_WORDS18.split(' ').collect()),
        "bat" => ("bat", "bat", KO_WORDS18.split(' ').collect()),
        "lamal" => ("mal", "mal", LA_WORDS18.split(' ').collect()),
        "mix" | "gap:lh" => ("tnr", "mal", repeat("abc가나", 14)),
        "gap:hl" => ("tnr", "mal", repeat("가나abc", 14)),
        "gap:hd" => ("tnr", "mal", repeat("가나12", 16)),
        "gap:alt" => ("tnr", "mal", repeat("a가b나c", 12)),
        "gap:nosp" => ("tnr", "mal", repeat("a가b나c다d라e마f바g사h아i자j차k카l타m파n하o", 4)),
        _ => panic!("no text {key}"),
    }
}

/// justify_cases.py `para`: w:autoSpaceDE `de`, single spacing without space, the right indent `right` twips, w:jc `jc`, a TNR 12 mark.
fn jus_para18(body: &str, right: i64, jc: Option<&str>, de: Option<u64>) -> String {
    let de = de.map_or(String::new(), |de| format!(r#"<w:autoSpaceDE w:val="{de}"/>"#));
    let jc = jc.map_or(String::new(), |jc| format!(r#"<w:jc w:val="{jc}"/>"#));
    let mark = rpr14("tnr", "tnr", 24, false);
    format!(r#"<w:p><w:pPr>{de}<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/><w:ind w:right="{right}"/>{jc}{mark}</w:pPr>{body}</w:p>"#)
}

/// justify_cases.py `sweep`: one paragraph per d of `ds`, the right indent leaving the first line `first - d` pt (Python's rounding).
fn jus_sweep18(runs: &str, first: f64, ds: &[f64], jc: Option<&str>, de: Option<u64>) -> String {
    ds.iter().map(|d| jus_para18(runs, 9026 - ((first - d) * 20.0).round_ties_even() as i64, jc, de)).collect()
}

/// The package of a justify case: `B001 before`, `test`, `AFTER line`; autospace_cases.py `styles` with `lang`, and settings of the
/// compatibility mode `compat` with `extra` before w:compat (`None`: no settings part).
fn jus_doc18(test: &str, compat: Option<u32>, extra: &str, lang: &str) -> Vec<u8> {
    let mut base = Package::open(&package_compat("", TNR, 12, "", compat)).unwrap();
    let fonts = r#"<w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="Malgun Gothic" w:cs="Times New Roman"/>"#;
    let styles = format!(
        r#"{XML_HEAD}<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr>{fonts}<w:sz w:val="24"/><w:szCs w:val="24"/>{lang}</w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style></w:styles>"#
    );
    base.set_part("word/styles.xml", styles.into_bytes()).unwrap();
    let base = base.encode().unwrap();
    let sect = r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>"#;
    let document = format!("{XML_HEAD}<w:document {NS5}><w:body>{}{test}{}{sect}</w:body></w:document>", join_b001(), line_para("AFTER line"));
    let settings = compat.map(|mode| {
        format!(r#"{XML_HEAD}<w:settings {W}>{extra}<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="{mode}"/></w:compat></w:settings>"#)
    });
    crate::composer_clip_tests::package_with_parts(&base, &document, &[], settings.as_deref())
}

/// The document of `jus/<id>` of justify_cases.py from the record's parameters (`first`, `d`).
fn jus_case18(id: &str, params: &serde_json::Value) -> Vec<u8> {
    const LANG: &str = r#"<w:lang w:val="en-US" w:eastAsia="ko-KR"/>"#;
    let (family, name) = id.split_once('/').unwrap();
    let first = params["first"].as_f64().unwrap_or_default();
    let ds: Vec<f64> = params["d"].as_array().map(|ds| ds.iter().map(|d| d.as_f64().unwrap()).collect()).unwrap_or_default();
    let run = |words: &[&str], latin: &str, east: &str, size: u32| r14(&words.join(" "), latin, east, size * 2, false);
    let plain = |test: String| jus_doc18(&test, Some(15), "", LANG);
    let short: Vec<&str> = SHORT18.split(' ').collect();
    match family {
        "sweep" => {
            let (key, jc) = name.rsplit_once('_').unwrap();
            let (latin, east, words) = jus_text18(key);
            plain(jus_sweep18(&run(&words, latin, east, 12), first, &ds, Some(jc), None))
        }
        "cond" => {
            let (key, cond) = name.split_once('_').unwrap();
            let (latin, east, words) = jus_text18(key);
            let size = if cond == "20" { 20 } else { 12 };
            let de = if cond == "de0" { Some(0) } else { None };
            let test = jus_sweep18(&run(&words, latin, east, size), first, &ds, Some("both"), de);
            match cond {
                "compat14" => jus_doc18(&test, Some(14), "", LANG),
                "cscpunct" => jus_doc18(&test, Some(15), r#"<w:characterSpacingControl w:val="compressPunctuation"/>"#, LANG),
                "cscnone" => jus_doc18(&test, Some(15), r#"<w:characterSpacingControl w:val="doNotCompress"/>"#, LANG),
                "langen" => jus_doc18(&test, Some(15), "", r#"<w:lang w:val="en-US" w:eastAsia="en-US"/>"#),
                _ => plain(test),
            }
        }
        "space" => {
            let face = params["face"].as_str().unwrap();
            let size = params["size"].as_u64().unwrap() as u32;
            let east = if face == "bat" { "bat" } else { "mal" };
            plain(jus_sweep18(&run(&short, face, east, size), first, &ds, Some("both"), None))
        }
        // justify_cases.py `fam_u3`: `n` + 3 words `abcdefgh`.
        "u3" => {
            let face = params["face"].as_str().unwrap();
            let size = params["size"].as_u64().unwrap() as u32;
            let east = if face == "bat" { "bat" } else { "mal" };
            let words = vec!["abcdefgh"; params["n"].as_u64().unwrap() as usize + 3];
            plain(jus_sweep18(&run(&words, face, east, size), first, &ds, Some("both"), None))
        }
        "wl" => {
            let (last, p) = (params["last"].as_str().unwrap(), params["p"].as_u64().unwrap() as usize);
            let words: Vec<&str> = std::iter::repeat_n("xx", p).chain([last]).chain(std::iter::repeat_n("xx", 3)).collect();
            plain(jus_sweep18(&run(&words, "tnr", "mal", 12), first, &ds, Some("both"), None))
        }
        "more" => match name {
            "tab" => {
                let runs = format!("<w:r><w:tab/></w:r>{}", run(&short[..14], "tnr", "mal", 12));
                plain(ds.iter().map(|d| jus_para18(&runs, 9026 - ((first - d) * 20.0).round_ties_even() as i64, Some("both"), None)).collect())
            }
            "compat12" | "nocompat" => {
                let test = jus_sweep18(&run(&short, "tnr", "mal", 12), first, &ds, Some("both"), None);
                jus_doc18(&test, (name == "compat12").then_some(12), "", LANG)
            }
            "twospaces" | "twospaces2" => {
                let runs: String = short[..12].iter().enumerate().map(|(k, w)| r14(&format!("{w} "), if k % 2 == 0 { "tnr" } else { "mal" }, "mal", 24, false)).collect();
                plain(jus_sweep18(&runs, first, &ds, Some("both"), None))
            }
            _ => panic!("no more case {name}"),
        },
        // justify_cases.py `fam_u1w`: `word` after `m` alternating words, three more after it.
        "u1w" => {
            let (word, m) = (params["word"].as_str().unwrap(), params["m"].as_u64().unwrap() as usize);
            let words: Vec<&str> = std::iter::repeat_n("a가b나c", m).chain([word]).chain(std::iter::repeat_n("a가b나c", 3)).collect();
            plain(jus_sweep18(&run(&words, "tnr", "mal", 12), first, &ds, Some("both"), None))
        }
        "gap" | "cap" | "total" | "u1" => {
            let key = name.split('_').next().unwrap();
            let (latin, east, words) = jus_text18(&format!("gap:{key}"));
            let jc = if name.ends_with("_left") { "left" } else { "both" };
            let size = params["size"].as_u64().unwrap_or(12) as u32;
            plain(jus_sweep18(&run(&words, latin, east, size), first, &ds, Some(jc), None))
        }
        "pull" => {
            let words: Vec<&str> = std::iter::repeat_n("a가b나c", 8).chain([params["last"].as_str().unwrap()]).chain(std::iter::repeat_n("a가b나c", 3)).collect();
            plain(jus_sweep18(&run(&words, "tnr", "mal", 12), first, &ds, Some("both"), None))
        }
        // justify_break_cases.py: `words` joined by `sep` in one run, 12 pt.
        "brk" => {
            let words: Vec<&str> = params["words"].as_array().unwrap().iter().map(|w| w.as_str().unwrap()).collect();
            let text = words.join(params["sep"].as_str().unwrap());
            let runs = r14(&text, params["latin"].as_str().unwrap(), params["east"].as_str().unwrap(), 24, false);
            plain(jus_sweep18(&runs, first, &ds, Some("both"), None))
        }
        // justify_cases.py `fam_extra24`: lines of East Asian-Latin spaces and no space (`w:wordWrap` 0), `short` pt of room.
        "extra" => {
            let line = params["line"].as_f64().unwrap();
            let text = format!("{}Pneumonoultramicroscopicsilicovolcanoconiosis가", "가ab".repeat(14));
            let test: String = params["short"].as_array().unwrap().iter().map(|short| {
                let right = 9026 - ((line + short.as_f64().unwrap()) * 20.0).round_ties_even() as i64;
                jus_para18(&r14(&text, "tnr", "mal", 24, false), right, Some(params["jc"].as_str().unwrap_or("both")), None).replacen("<w:spacing", r#"<w:wordWrap w:val="0"/><w:spacing"#, 1)
            }).collect();
            plain(test)
        }
        _ => panic!("no justify family {family}"),
    }
}

/// The characters of `jus/<id>` cases on page 1 that the product draws away from Word's (word-justify-model.jsonl): each character
/// other than a space in reading order, its origin x more than `tol_x` pt off or its baseline more than [`TOL_KERN`] (another line).
/// One difference per case.
fn jus_differences18(cases: &[&str], tol_x: f64) -> Option<Vec<String>> {
    oracle_differences18(include_str!("../../../../docs/office/word-justify-model.jsonl"), "jus/", cases, tol_x, jus_case18)
}

/// The cases `cases` (ids without `prefix`) of the oracle records `jsonl`, built by `build` from their parameters: one difference
/// per case where Word's and the product's characters (spaces left out, by line then x) differ in count, character, x by more
/// than `tol_x` or y by more than `TOL_KERN`. `None` without the fonts.
fn oracle_differences18(jsonl: &str, prefix: &str, cases: &[&str], tol_x: f64, build: fn(&str, &serde_json::Value) -> Vec<u8>) -> Option<Vec<String>> {
    oracle_differences_xy20(jsonl, prefix, cases, (tol_x, TOL_KERN), build)
}

/// [`oracle_differences18`] with a tolerance for y too.
fn oracle_differences_xy20(jsonl: &str, prefix: &str, cases: &[&str], tol: (f64, f64), build: fn(&str, &serde_json::Value) -> Vec<u8>) -> Option<Vec<String>> {
    oracle_differences_skip21(jsonl, prefix, cases, tol, build, &[])
}

/// [`oracle_differences_xy20`] leaving out the lines `skip` names: a case and the y (pt) of one of its lines in Word, whose
/// characters, Word's and the product's (within 0.5 pt down), are not compared.
fn oracle_differences_skip21(jsonl: &str, prefix: &str, cases: &[&str], (tol_x, tol_y): (f64, f64), build: fn(&str, &serde_json::Value) -> Vec<u8>, skip: &[(&str, f64)]) -> Option<Vec<String>> {
    let mut differences = Vec::new();
    let mut seen = 0;
    for record in jsonl.lines() {
        let record: serde_json::Value = serde_json::from_str(record).unwrap();
        let Some(id) = record["id"].as_str().and_then(|id| id.strip_prefix(prefix)) else { continue };
        if !cases.contains(&id) {
            continue;
        }
        seen += 1;
        let skipped = |y: f64| skip.iter().any(|&(case, line)| case == id && (y - line).abs() < 0.5);
        let product: Vec<(String, f64, f64)> = product_graphemes13(&build(id, &record["params"]))?.into_iter().filter(|c| !skipped(c.2)).collect();
        let mut word: Vec<(String, f64, f64)> = record["chars"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|line| line.as_array().unwrap().iter())
            .filter(|c| !c[0].as_str().unwrap().trim().is_empty())
            .map(|c| (c[0].as_str().unwrap().to_owned(), c[1].as_f64().unwrap(), c[2].as_f64().unwrap()))
            .filter(|c| !skipped(c.2))
            .collect();
        word.sort_by(|a, b| ((a.2 * 10.0).round(), a.1).partial_cmp(&((b.2 * 10.0).round(), b.1)).unwrap());
        if word.len() != product.len() {
            differences.push(format!("{id}: product {} characters, Word {}", product.len(), word.len()));
            continue;
        }
        if let Some((k, (w, p))) = word.iter().zip(&product).enumerate().find(|(_, (w, p))| w.0 != p.0 || (w.1 - p.1).abs() > tol_x || (w.2 - p.2).abs() > tol_y) {
            differences.push(format!("{id}#{k}: Word {w:?}, product {p:?}"));
        }
    }
    assert_eq!(seen, cases.len(), "cases missing from the oracle records");
    Some(differences)
}

/// The `jus/` cases of `families` in word-justify-model.jsonl, less `skip`.
fn jus_cases18(families: &[&str], skip: &[&str]) -> Vec<String> {
    include_str!("../../../../docs/office/word-justify-model.jsonl")
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()["id"].as_str().map(|id| id.strip_prefix("jus/").unwrap().to_owned()))
        .filter(|id| families.contains(&id.split('/').next().unwrap()) && !skip.contains(&id.as_str()))
        .collect()
}

#[test]
#[ignore = "prints the differences of every justify case"]
fn jus_print_differences18() {
    let cases = jus_cases18(&["sweep", "cond", "space", "wl", "more", "gap", "cap", "total", "pull"], &[]);
    let cases: Vec<&str> = cases.iter().map(String::as_str).collect();
    let tol = std::env::var("JUS_TOL").ok().and_then(|tol| tol.parse().ok()).unwrap_or(TOL_KERN);
    let Some(differences) = jus_differences18(&cases, tol) else { return };
    println!("{} of {} cases differ\n{differences:#?}", differences.len(), cases.len());
}

#[test]
#[ignore = "prints Word's and the product's characters of the case JUS_CASE that differ by more than 0.1 pt"]
fn jus_print_case18() {
    let Ok(case) = std::env::var("JUS_CASE") else { return };
    for record in include_str!("../../../../docs/office/word-justify-model.jsonl").lines() {
        let record: serde_json::Value = serde_json::from_str(record).unwrap();
        if record["id"].as_str() != Some(&format!("jus/{case}")) {
            continue;
        }
        let Some(product) = product_graphemes13(&jus_case18(&case, &record["params"])) else { return };
        let mut word: Vec<(String, f64, f64)> = record["chars"].as_array().unwrap().iter().flat_map(|l| l.as_array().unwrap().iter())
            .filter(|c| !c[0].as_str().unwrap().trim().is_empty())
            .map(|c| (c[0].as_str().unwrap().to_owned(), c[1].as_f64().unwrap(), c[2].as_f64().unwrap())).collect();
        word.sort_by(|a, b| ((a.2 * 10.0).round(), a.1).partial_cmp(&((b.2 * 10.0).round(), b.1)).unwrap());
        for (k, (w, p)) in word.iter().zip(&product).enumerate() {
            let all = std::env::var("JUS_ALL").is_ok();
            if all || w.0 != p.0 || (w.1 - p.1).abs() > 0.1 || (w.2 - p.2).abs() > 0.1 {
                println!("#{k} Word {} {:.2} {:.2} product {} {:.2} {:.2}", w.0, w.1, w.2, p.0, p.1, p.2);
            }
        }
    }
}

/// Word 16's squeezed justified lines (word-justify-model.md §3): in compatibility mode 15 a justified line takes one more word
/// when the overflow is no more than a quarter of its spaces and no larger a share of that than the line without the word would
/// stretch by a share of half its spaces (U3); the spaces give it up. Latin and Hangul text in five fonts at 12 and 20 pt, 4 to 28
/// spaces, a tab, two space widths, the spaces alone (`u3/*`: TNR and Malgun Gothic 10 to 24 pt, Calibri, Arial and Batang 12 and
/// 20 pt, a quarter whatever the face), and 3 to 12 single or triple spaces before a short word (`brk/*`); compatibility modes 14,
/// 12 and none do not squeeze. Every character on Word's line, within 0.75 pt across it: Word quantizes its widths to 1/600 in,
/// which adds up along a long stretched line (§6 U2). Left out: `brk/k3_m12_0`, whose d 7.176 pt Word takes 0.006 pt past the
/// rule's boundary (U3).
#[test]
fn word_16_squeezes_justified_lines_to_hold_one_more_word() {
    const FONTS: &[&str] = &["Times New Roman", "Malgun Gothic", "Arial", "Batang", "Calibri"];
    if !Product::new().has_fonts("word_16_squeezes_justified_lines_to_hold_one_more_word", FONTS) {
        return;
    }
    let cases = jus_cases18(&["sweep", "cond", "space", "wl", "more", "u3", "brk"], &["brk/k3_m12_0"]);
    let cases: Vec<&str> = cases.iter().map(String::as_str).filter(|id| !id.contains("mix") && !id.ends_with("_distribute") && !id.starts_with("brk/hd")).collect();
    let Some(differences) = jus_differences18(&cases, 0.75) else { return };
    assert!(differences.is_empty(), "{differences:#?}");
}

/// Word 16's East Asian-Latin spaces in justified lines (word-justify-model.md §3.4, §3.6): a squeezed line gives up a quarter of
/// its spaces first, then 49 percent of its East Asian-Latin spaces (51 after a Latin character, 42 next to a digit) and takes a
/// word by the share of that against what the line without it could stretch (U3: `u1/*`, `u1w/*`, `brk/hd*`); a stretched line gives its spaces up to half
/// their width first, then the East Asian-Latin spaces up to their width, each in proportion to it, then all of them alike. Latin to
/// Hangul, Hangul to Latin, Hangul to digit and alternating text, 3 to 10 words, 10 to 20 pt, compatibility mode 14 (stretch only).
/// `extra/*`: lines of East Asian-Latin spaces alone, whose space at the line end takes no room in the line's width or its break
/// (§3.8), justified, right-aligned, centred and left-aligned. Every character on Word's line, within 0.75 pt across it (§6 U2). Left out: the cases within 0.07 pt of
/// Word's boundary (§6 U1) and the cases whose lines run past the page (§7).
#[test]
fn word_16_justifies_east_asian_latin_spaces() {
    // U3: within 0.04 pt of Word's boundary, below the 0.25 pt step of the measurement (word-justify-model.md §3.4).
    let near = ["total/hl_n8_12", "u1/alt_n5_2", "u1/alt_n6_1", "u1/alt_n10_1", "u1w/short_m5_0", "u1w/hl_m3_0", "u1w/hl_m5_0"];
    let skip: Vec<&str> = near.into_iter().chain(["cond/mix_20", "gap/nosp_both", "gap/nosp_left"]).collect();
    let cases = jus_cases18(&["sweep", "cond", "gap", "cap", "pull", "extra", "total", "u1", "u1w", "brk"], &skip);
    // `u1/alt_n11_*`, `alt_n12_*` run past page 1, which alone was measured.
    let cases: Vec<String> = cases.into_iter().filter(|id| !id.starts_with("u1/alt_n11") && !id.starts_with("u1/alt_n12")).collect();
    let cases: Vec<&str> = cases.iter().map(String::as_str).filter(|id| !id.ends_with("_distribute") && ["sweep", "cond"].iter().all(|f| !id.starts_with(f) || id.contains("mix")) && (!id.starts_with("brk/") || id.starts_with("brk/hd"))).collect();
    let Some(differences) = jus_differences18(&cases, 0.75) else { return };
    assert!(differences.is_empty(), "{} cases: {differences:#?}", cases.len());
}

// ---------------------------------------------------------------- distributed alignment (docs/office/word-distribute-model.md, 19th round)

const LA_WORDS19: &str = "alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa quebec romeo sierra tango";

/// distribute_cases.py `SHORT`: (Latin font, East Asian font, text) of a one-line paragraph.
fn dis_short19(key: &str) -> (&'static str, &'static str, &'static str) {
    match key {
        "la1" => ("tnr", "mal", "a"),
        "la2" => ("tnr", "mal", "ab"),
        "la4" => ("tnr", "mal", "kilo"),
        "la3w" => ("tnr", "mal", "kilo lima mike"),
        "la_trail" => ("tnr", "mal", "kilo lima   "),
        "la_lead" => ("tnr", "mal", "  kilo lima"),
        "punct" => ("tnr", "mal", "a, b. c!"),
        "dig" => ("tnr", "mal", "12345"),
        "ko1" => ("tnr", "mal", "가"),
        "ko2" => ("tnr", "mal", "가나"),
        "ko3w" => ("tnr", "mal", "가나다 라마바 사아자"),
        "ko_nosp" => ("tnr", "mal", "가나다라마바사"),
        "bat3w" => ("bat", "bat", "가나다 라마바 사아자"),
        "mix" => ("tnr", "mal", "abc가나 abc가나"),
        "hl" => ("tnr", "mal", "가나abc 가나abc"),
        "hd" => ("tnr", "mal", "가나12 가나12"),
        _ => panic!("no short text {key}"),
    }
}

/// distribute_cases.py `para`: w:autoSpaceDE `de`, single spacing without space, `ind`, w:jc `jc`, a TNR 12 mark.
fn dis_para19(body: &str, jc: &str, ind: &str, de: Option<u32>) -> String {
    let de = de.map_or(String::new(), |de| format!(r#"<w:autoSpaceDE w:val="{de}"/>"#));
    let mark = rpr14("tnr", "tnr", 24, false);
    format!(r#"<w:p><w:pPr>{de}<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>{ind}<w:jc w:val="{jc}"/>{mark}</w:pPr>{body}</w:p>"#)
}

/// distribute_cases.py `runs`: "\t" a tab, "\n" a line break, other text a run in TNR / Malgun Gothic at `size` pt.
fn dis_runs19(parts: &[(&str, u32)]) -> String {
    parts
        .iter()
        .map(|&(part, size)| match part {
            "\t" => format!("<w:r>{}<w:tab/></w:r>", rpr14("tnr", "mal", size * 2, false)),
            "\n" => format!("<w:r>{}<w:br/></w:r>", rpr14("tnr", "mal", size * 2, false)),
            text => r14(text, "tnr", "mal", size * 2, false),
        })
        .collect()
}

/// The DOCX of distribute_cases.py case `id` (without `dis/`).
fn dis_case19(id: &str, _params: &serde_json::Value) -> Vec<u8> {
    const LANG: &str = r#"<w:lang w:val="en-US" w:eastAsia="ko-KR"/>"#;
    let distribute = |body: &str| dis_para19(body, "distribute", "", None);
    let (family, name) = id.split_once('/').unwrap();
    let test: String = match family {
        "short" => {
            let (latin, east, text) = dis_short19(name);
            ["distribute", "both", "center"].iter().map(|jc| dis_para19(&r14(text, latin, east, 24, false), jc, "", None)).collect()
        }
        "long" => {
            let text = match name {
                "la" => LA_WORDS19.to_owned(),
                "ko" => KO_WORDS18.to_owned(),
                "ko_nosp" => "가나다라마바사아자차카타파하".repeat(4),
                "mix" => vec!["abc가나"; 24].join(" "),
                _ => panic!("no long text {name}"),
            };
            ["distribute", "both"].iter().map(|jc| dis_para19(&r14(&text, "tnr", "mal", 24, false), jc, "", None)).collect()
        }
        _ => match name {
            "break" => [
                dis_runs19(&[("alpha bravo", 12), ("\n", 12), ("charlie delta echo", 12)]),
                dis_runs19(&[("가나다 라마", 12), ("\n", 12), ("바사아 자차카", 12)]),
                dis_runs19(&[("alpha bravo", 12), ("\n", 12)]),
            ]
            .iter()
            .map(|body| distribute(body))
            .collect(),
            "tab" => [
                dis_runs19(&[("ab", 12), ("\t", 12), ("cd ef gh", 12)]),
                dis_runs19(&[("\t", 12), ("kilo lima", 12)]),
                dis_runs19(&[("ab", 12), ("\t", 12), ("cd", 12), ("\t", 12), ("ef", 12)]),
            ]
            .iter()
            .map(|body| distribute(body))
            .collect(),
            "ind" => [
                dis_para19(&r14("kilo lima mike", "tnr", "mal", 24, false), "distribute", r#"<w:ind w:left="1440" w:right="1440"/>"#, None),
                dis_para19(&r14("kilo lima mike", "tnr", "mal", 24, false), "distribute", r#"<w:ind w:firstLine="720"/>"#, None),
                dis_para19(&r14(LA_WORDS19, "tnr", "mal", 24, false), "distribute", r#"<w:ind w:left="720" w:hanging="720"/>"#, None),
            ]
            .concat(),
            "size" => [
                distribute(&r14("kilo lima", "tnr", "mal", 40, false)),
                distribute(&r14("kilo lima", "tnr", "mal", 20, false)),
                distribute(&r14("가나다 라마", "tnr", "mal", 40, false)),
                distribute(&dis_runs19(&[("ab", 12), ("CD", 24), ("ef", 12)])),
            ]
            .concat(),
            "de0" => [
                dis_para19(&r14("abc가나 abc가나", "tnr", "mal", 24, false), "distribute", "", Some(0)),
                dis_para19(&r14(&vec!["abc가나"; 24].join(" "), "tnr", "mal", 24, false), "distribute", "", Some(0)),
            ]
            .concat(),
            "compat14" | "compat12" => {
                let test: String = ["kilo lima mike", "가나다 라마바 사아자", "abc가나 abc가나", LA_WORDS19].iter().map(|t| distribute(&r14(t, "tnr", "mal", 24, false))).collect();
                return jus_doc18(&test, Some(if name == "compat14" { 14 } else { 12 }), "", LANG);
            }
            // distribute_cases.py `fam_extra`.
            "la_gap" => {
                let words = ["Antidisestablishment", "Counterrevolutionary", "Incomprehensibilities", "Uncharacteristically", "Electroencephalograph", "Interdisciplinary", "Misunderstanding", "Overcompensation", "Representationalism", "Telecommunications", "Unconstitutionally", "Disproportionately"].join(" ");
                ["distribute", "both"].iter().map(|jc| dis_para19(&r14(&words, "tnr", "mal", 24, false), jc, "", None)).collect()
            }
            "one" => ["가", "  가", "가  ", "  a", "a", "   "].iter().map(|t| distribute(&r14(t, "tnr", "mal", 24, false))).collect(),
            _ => panic!("no more case {name}"),
        },
    };
    jus_doc18(&test, Some(15), "", LANG)
}

/// The `dis/` cases of word-distribute-model.jsonl.
fn dis_cases19() -> Vec<String> {
    include_str!("../../../../docs/office/word-distribute-model.jsonl")
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()["id"].as_str().map(|id| id.strip_prefix("dis/").unwrap().to_owned()))
        .collect()
}

#[test]
#[ignore = "prints the differences of every distribute case (JUS_TOL, default TOL_KERN)"]
fn dis_print_differences19() {
    let cases = dis_cases19();
    let cases: Vec<&str> = cases.iter().map(String::as_str).collect();
    let tol = std::env::var("JUS_TOL").ok().and_then(|tol| tol.parse().ok()).unwrap_or(TOL_KERN);
    let Some(differences) = oracle_differences18(include_str!("../../../../docs/office/word-distribute-model.jsonl"), "dis/", &cases, tol, dis_case19) else { return };
    println!("{} of {} cases differ\n{differences:#?}", differences.len(), cases.len());
}

/// Word 16's distributed paragraphs (`w:jc="distribute"`, word-distribute-model.md §3): every line spreads to the right edge, the
/// last one and the one before a line break too; spaces grow by 0.45 of their width (0.6 before compatibility mode 15), East
/// Asian-Latin spaces by theirs, and the rest goes after every character but the last alike; one character is centred. Latin and
/// Hangul text, one to many characters and lines, tabs, indents, sizes, compatibility modes 14 and 12, and the distributed sweeps
/// of word-justify-model.jsonl; Latin lines of long words and one-character lines with spaces (§3.5). Every character on Word's
/// line, within 0.75 pt across it (word-justify-model.md §6 U2), 1.1 pt in `extra/la_gap`.
#[test]
fn word_16_distributes_every_line() {
    const FONTS: &[&str] = &["Times New Roman", "Malgun Gothic", "Batang"];
    if !Product::new().has_fonts("word_16_distributes_every_line", FONTS) {
        return;
    }
    let cases = dis_cases19();
    let cases: Vec<&str> = cases.iter().map(String::as_str).filter(|id| *id != "extra/la_gap").collect();
    let jsonl = include_str!("../../../../docs/office/word-distribute-model.jsonl");
    let Some(mut differences) = oracle_differences18(jsonl, "dis/", &cases, 0.75, dis_case19) else { return };
    // Latin lines of long words: Word's 1/600 in positions drift up to 1.05 pt from the product's along 80 letters (§3.5).
    differences.extend(oracle_differences18(jsonl, "dis/", &["extra/la_gap"], 1.1, dis_case19).unwrap_or_default());
    let sweeps = jus_cases18(&["sweep"], &[]);
    let sweeps: Vec<&str> = sweeps.iter().map(String::as_str).filter(|id| id.ends_with("_distribute")).collect();
    differences.extend(jus_differences18(&sweeps, 0.75).unwrap());
    assert!(differences.is_empty(), "{} cases: {differences:#?}", cases.len() + sweeps.len());
}

// ---------------------------------------------------------------- snap-to-characters grid (docs/office/word-snapchars-model.md, 20th round)

const SC_KO20: &str = "가나다라마바사아자차카타파하";
const SC_MIXED20: &str = "문서 격자 Grid 글자 맞춤 snapToChars 시험은 Latin words 사이에 한글 글자를 섞어 여러 줄로 넘어가게 하고 줄 끝에서 어디서 끊는지 봅니다 ABC DEF 123 456 가나다라 마바사 아자차카 타파하.";

/// snapchars_cases.py `p`: one paragraph of one run (Latin `latin`, East Asian `east`, `half` half-points).
fn sc_p20(text: &str, latin: &str, east: &str, half: u32, o: &Dg16<'_>) -> String {
    dg_para16(&r14(text, latin, east, half, false), o)
}

/// snapchars_cases.py `base`: Hangul, a Latin line, Hangul with Latin and digits, a wrapping Hangul paragraph.
fn sc_base20() -> String {
    let d = Dg16::default();
    sc_p20(SC_KO20, "tnr", "bat", 24, &d) + &sc_p20("Latin text line ABC", "tnr", "bat", 24, &d) + &sc_p20("가나 ABC 다라 123", "tnr", "bat", 24, &d)
        + &sc_p20(DG_WRAP_KO16, "bat", "bat", 24, &d)
}

fn sc_tab20() -> String {
    format!("<w:r>{}<w:tab/></w:r>", rpr14("tnr", "bat", 24, false))
}

/// `bytes` with the first `old` of `part` replaced by `new`.
fn sc_patch20(bytes: Vec<u8>, part: &str, old: &str, new: &str) -> Vec<u8> {
    let mut package = Package::open(&bytes).unwrap();
    let xml = String::from_utf8(package.part(part).unwrap().to_vec()).unwrap();
    assert!(xml.contains(old), "{part}: no {old}");
    package.set_part(part, xml.replacen(old, new, 1).into_bytes()).unwrap();
    package.encode().unwrap()
}

const SC_LONG21: &str = "Supercalifragilisticexpialidocious";

/// layout_model_cases.py `picture(w, h, n=n)`: an inline picture of `w` × `h` pt (`rIdImg1`, [`sc_with_png21`]).
fn sc_picture21(w: i64, h: i64, n: u32) -> String {
    let (cx, cy) = (w * EMU_PER_PT, h * EMU_PER_PT);
    format!(
        r#"<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:docPr id="{n}" name="Picture {n}"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{n}" name="p{n}.png"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg1"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
    )
}

/// `bytes` with the picture part `rIdImg1` (a 4 × 4 PNG, as the script's `png_bytes`, CRCs left 0).
fn sc_with_png21(bytes: Vec<u8>) -> Vec<u8> {
    let bytes = sc_patch20(bytes, "word/_rels/document.xml.rels", "</Relationships>",
        r#"<Relationship Id="rIdImg1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/></Relationships>"#);
    let bytes = sc_patch20(bytes, "[Content_Types].xml", "<Default ", r#"<Default Extension="png" ContentType="image/png"/><Default "#);
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x04\0\0\0\x04\x08\x02\0\0\0\0\0\0\0".to_vec();
    png.extend_from_slice(b"\0\0\0\0IEND\xaeB`\x82");
    let mut package = Package::open(&bytes).unwrap();
    package.set_part("word/media/image1.png", png).unwrap();
    package.encode().unwrap()
}

/// The DOCX of snapchars_cases.py case `sc/<id>`.
fn sc_case20(id: &str, _params: &serde_json::Value) -> Vec<u8> {
    let d = Dg16::default();
    let stc = |cs: i32| dg_grid16(Some("snapToChars"), 360, Some(cs));
    let doc = |test: &str, grid: &str| dg_doc16(test, grid, None, None, 15, false, 1440);
    let p = |text: &str| sc_p20(text, "tnr", "bat", 24, &d);
    let ko = |text: &str| r14(text, "tnr", "bat", 24, false);
    let mark = |extra: &str| Some(format!("{extra}{}", rpr14("tnr", "tnr", 24, false)));
    let (family, name) = id.split_once('/').unwrap();
    match family {
        "cell" => match name {
            "def10_5" | "def16" => {
                let half = if name == "def16" { "32" } else { "21" };
                let bytes = doc(&sc_base20(), &stc(0));
                sc_patch20(bytes, "word/styles.xml", r#"<w:sz w:val="24"/><w:szCs w:val="24"/>"#, &format!(r#"<w:sz w:val="{half}"/><w:szCs w:val="{half}"/>"#))
            }
            "pitch240" => doc(&sc_base20(), &dg_grid16(Some("snapToChars"), 240, Some(0))),
            "lac0" => doc(&sc_base20(), &dg_grid16(Some("linesAndChars"), 360, Some(0))),
            _ if name.starts_with("right") => {
                let right = &name["right".len()..];
                sc_patch20(doc(&sc_base20(), &stc(0)), "word/document.xml", r#"w:right="1440""#, &format!(r#"w:right="{right}""#))
            }
            _ => {
                let cs: i32 = name["cs".len()..].replace('m', "-").parse().unwrap();
                doc(&sc_base20(), &stc(cs))
            }
        },
        "ea" => {
            let lines = [(SC_KO20, "tnr", "mal"), ("一二三四五六七八", "tnr", "bat"), ("あいうえおかきく", "msg", "msg"), ("가，나。다、라！", "tnr", "bat"),
                ("「가나」『다라』（마바）", "tnr", "bat"), ("ＡＢＣ１２３ａｂｃ", "tnr", "bat"), ("가\u{3000}나\u{3000}다", "tnr", "bat"), ("ㄱㄴㄷㅏㅑㅓ", "tnr", "bat")];
            doc(&lines.iter().map(|&(t, latin, east)| sc_p20(t, latin, east, 24, &d)).collect::<String>(), &stc(0))
        }
        "latin" => {
            let words = ["i", "ii", "iii", "iiii", "W", "WW", "WWW", "Hello", "Hello world", "abc def ghi jkl", "12345", "a,b.c"];
            let test: String = match name {
                "tnr" => words.iter().map(|w| p(w)).collect(),
                "bat" => words.iter().map(|w| sc_p20(w, "bat", "bat", 24, &d)).collect(),
                _ => words[..8].iter().map(|w| sc_p20(w, "tnr", "bat", 40, &d)).collect(),
            };
            doc(&test, &stc(0))
        }
        "mix" => {
            let texts = ["가a나", "가ab나", "가abc나", "가 a 나", "가 abc 나", "가 Hello 나 World 다", "가 나", "가  나", "가   나", " 가나", "가나 ", "가1나", "가12나", "가 123 나", "abc가나", "가나abc", "a가b나c다"];
            let test: String = if name == "bat" { texts.iter().map(|t| p(t)).collect() } else { texts[..9].iter().map(|t| sc_p20(t, "tnr", "mal", 24, &d)).collect() };
            doc(&test, &stc(0))
        }
        "tab" => {
            let lines = [ko("가나") + &sc_tab20() + &ko("다라"), ko("abc") + &sc_tab20() + &ko("가나"), ko("가") + &sc_tab20() + &ko("x") + &sc_tab20() + &ko("나")];
            doc(&lines.iter().map(|body| dg_para16(body, &d)).collect::<String>(), &stc(0))
        }
        "size" if name == "mixed" => doc(&dg_para16(&(ko("가나") + &r14("다라", "tnr", "bat", 20, false) + &ko("마바")), &d), &stc(0)),
        "size" => {
            let half = name.parse::<u32>().unwrap() * 2;
            let test = sc_p20("가나다라마바사아", "tnr", "bat", half, &d) + &sc_p20("Latin ABC", "tnr", "bat", half, &d) + &sc_p20("가 ab 나", "tnr", "bat", half, &d);
            doc(&test, &stc(0))
        }
        "para" => match name {
            "align" => {
                let jc = |v: &str| Dg16 { mark: mark(&format!(r#"<w:jc w:val="{v}"/>"#)), ..Dg16::default() };
                let test = sc_p20("가나 abc 다", "tnr", "bat", 24, &jc("center")) + &sc_p20("가나 abc 다", "tnr", "bat", 24, &jc("right"))
                    + &sc_p20(DG_WRAP_KO16, "tnr", "bat", 24, &jc("both")) + &sc_p20("가나 abc 다", "tnr", "bat", 24, &jc("distribute"));
                doc(&test, &stc(0))
            }
            "indent" => {
                let ind = |v: &str| Dg16 { mark: mark(v), ..Dg16::default() };
                let test = sc_p20("가나다 abc", "tnr", "bat", 24, &ind(r#"<w:ind w:left="720"/>"#)) + &sc_p20(DG_WRAP_KO16, "tnr", "bat", 24, &ind(r#"<w:ind w:firstLine="480"/>"#))
                    + &sc_p20(DG_WRAP_KO16, "tnr", "bat", 24, &ind(r#"<w:ind w:left="720" w:hanging="360"/>"#));
                doc(&test, &stc(0))
            }
            _ => {
                let off = Dg16 { extra: r#"<w:snapToGrid w:val="0"/>"#, ..Dg16::default() };
                let run_off = format!(r#"<w:r><w:rPr><w:rFonts w:ascii="{TNR}" w:hAnsi="{TNR}" w:eastAsia="Batang" w:cs="{TNR}"/><w:snapToGrid w:val="0"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr><w:t xml:space="preserve">마바사</w:t></w:r>"#);
                let test = sc_p20(SC_KO20, "tnr", "bat", 24, &off) + &sc_p20("가나 ABC 다라 123", "tnr", "bat", 24, &off) + &dg_para16(&(ko("가나다") + &run_off + &ko("아자차")), &d);
                doc(&test, &stc(0))
            }
        },
        "wrap" => {
            let cs: i32 = name["cs".len()..].parse().unwrap();
            doc(&(p(DG_WRAP_LA16) + &p(DG_WRAP_KO16) + &p(SC_MIXED20)), &stc(cs))
        }
        "compat" => dg_doc16(&sc_base20(), &stc(0), None, None, name.parse().unwrap(), false, 1440),
        "story" => {
            let (ko8, mix) = (p("가나다라마바사아"), p("가나 ABC 다라 123"));
            let both = ko8.clone() + &mix;
            match name {
                "table" => doc(&(dg_table16(&[ko8.clone(), mix]) + &ko8), &stc(0)),
                "header" => dg_doc16(&both, &stc(0), Some(&both), None, 15, false, 1440),
                _ => {
                    let reference = r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r>"#;
                    dg_doc16(&(dg_para16(&(ko("가나") + reference), &d) + &ko8), &stc(0), None, Some(&both), 15, false, 1440)
                }
            }
        }
        "second" => match name {
            "align_stc" | "align_lines" | "align_none" => {
                let jc = |v: &str| Dg16 { mark: mark(&format!(r#"<w:jc w:val="{v}"/>"#)), ..Dg16::default() };
                let test: String = ["center", "right", "distribute"].iter().flat_map(|v| ["가나 abc 다", "Latin line"].map(|t| sc_p20(t, "tnr", "bat", 24, &jc(v)))).collect();
                let grid = match name {
                    "align_stc" => stc(0),
                    "align_lines" => dg_grid16(Some("lines"), 360, None),
                    _ => String::new(),
                };
                doc(&test, &grid)
            }
            "normal16" => sc_patch20(doc(&sc_base20(), &stc(0)), "word/styles.xml", r#"<w:name w:val="Normal"/>"#, r#"<w:name w:val="Normal"/><w:rPr><w:sz w:val="32"/><w:szCs w:val="32"/></w:rPr>"#),
            "sup" => {
                let sup = r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:t xml:space="preserve">12</w:t></w:r>"#;
                doc(&(dg_para16(&(ko("가나") + sup + &ko("다라")), &d) + &dg_para16(&(ko("가나") + sup), &d)), &stc(0))
            }
            "tabs" => {
                let tabs = |v: &'static str| Dg16 { extra: v, ..Dg16::default() };
                let body = ko("가나") + &sc_tab20() + &ko("다라");
                let test = dg_para16(&body, &tabs(r#"<w:tabs><w:tab w:val="right" w:pos="4000"/></w:tabs>"#)) + &dg_para16(&body, &tabs(r#"<w:tabs><w:tab w:val="center" w:pos="4000"/></w:tabs>"#));
                doc(&test, &stc(0))
            }
            _ => doc(&(sc_p20(SC_KO20, "tnr", "mal", 22, &d) + &sc_p20("가나 ABC 다라 123", "tnr", "mal", 22, &d)), &stc(0)),
        },
        "third" => {
            let ref_run = r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r>"#;
            let ind = |v: &str| Dg16 { mark: mark(&format!("<w:ind {v}/>")), ..Dg16::default() };
            let ko_p = |text: &str, o: &Dg16<'_>| sc_p20(text, "tnr", "bat", 24, o);
            let mix = p("가나 ABC 다라 123");
            match name {
                "long" => {
                    let phrase = "가나다라마바사아자차카타파하가나다라마바사아자차카 abcdefghij klmnopqrst uvwxyz abcdefghij klmnopqrst 하";
                    doc(&(p(SC_LONG21) + &p(&format!("가나 {SC_LONG21} 다")) + &p(&"x".repeat(100)) + &p(phrase)), &stc(0))
                }
                "ref" => {
                    let ko8 = p("가나다라마바사아");
                    dg_doc16(&(dg_para16(&(ko("가나") + ref_run + &ko("다라 abc 마")), &d) + &ko8), &stc(0), None, Some(&ko8), 15, false, 1440)
                }
                "picture" => {
                    let test = dg_para16(&(ko("가나") + &sc_picture21(20, 10, 1) + &ko("다라")), &d)
                        + &dg_para16(&(ko("가") + &sc_picture21(5, 10, 2) + &ko("나다")), &d)
                        + &dg_para16(&(ko("ab") + &sc_picture21(30, 10, 3) + &ko("cd 가")), &d);
                    sc_with_png21(doc(&test, &stc(0)))
                }
                "right" => doc(
                    &(ko_p(DG_WRAP_KO16, &ind(r#"w:right="720""#)) + &ko_p(DG_WRAP_LA16, &ind(r#"w:right="720""#)) + &ko_p(DG_WRAP_KO16, &ind(r#"w:right="1000""#))
                        + &ko_p(DG_WRAP_KO16, &ind(r#"w:left="100" w:right="300""#))),
                    &stc(0),
                ),
                "cols2" => doc(&sc_base20(), &(r#"<w:cols w:num="2" w:space="720"/>"#.to_owned() + &stc(0))),
                "cols3" => doc(&sc_base20(), &(r#"<w:cols w:num="3" w:space="360"/>"#.to_owned() + &stc(0))),
                _ => {
                    let wrap60: String = DG_WRAP_KO16.chars().take(60).collect();
                    let content = p(SC_KO20) + &mix + &p(&wrap60);
                    doc(&(dg_para16(&(ko("가") + &text_box8(&content, (72, 300, 300, 150), TBX8)), &d) + &mix), &stc(0))
                }
            }
        }
        "cut" => {
            let cs: i32 = name["cs".len()..].parse().unwrap();
            let latin = "abcdefghij klmnopqrst uvwxyz abcdefghij klmnopqrst uvwxyz abcdefghij klmnopqrst uvwxyz 하";
            let ko: Vec<char> = SC_KO20.repeat(3).chars().collect();
            let test: String = [(18, " "), (21, " "), (24, " "), (27, " "), (30, " "), (33, " "), (22, ""), (26, "")]
                .iter()
                .map(|&(k, sep)| p(&format!("{}{sep}{latin}", ko[..k].iter().collect::<String>())))
                .collect();
            doc(&test, &stc(cs))
        }
        "lead" => {
            let (grid, first) = name.split_once('/').unwrap();
            let cs: i32 = grid["cs".len()..].parse().unwrap();
            let n = (451.3 / (12.0 + f64::from(cs) / 4096.0)).floor() as usize;
            let latin = vec!["abcdefghij klmnopqrst uvwxyz"; 9].join(" ");
            let ko: Vec<char> = SC_KO20.repeat(3).chars().collect();
            let ko = |k: usize| ko[..k].iter().collect::<String>();
            let mut paras: Vec<(String, String)> = Vec::new();
            for k in [0, 1, 3, 6, 10, 15, 20, 25, 30, 33, 34, 35, n - 1, n] {
                paras.push((format!("k{k}"), if k == 0 { p(&latin) } else { p(&format!("{} {latin}", ko(k))) }));
            }
            for k in [0, 1, 6, 15, 25, 33, n - 1, n] {
                paras.push((format!("h{k}"), if k == 0 { p(&format!("{latin} 하")) } else { p(&format!("{} {latin} 하", ko(k))) }));
            }
            paras.push(("two".into(), p(&format!("{}  {latin}", ko(n)))));
            paras.push(("none".into(), p(&format!("{}{latin}", ko(n)))));
            paras.push(("big".into(), dg_para16(&(r14(&ko(n), "tnr", "bat", 24, false) + &r14(" ", "tnr", "bat", 40, false) + &r14(&latin, "tnr", "bat", 24, false)), &d)));
            // Four paragraphs to a case, named by its first (`k35` is there twice at charSpace 2048, where n − 1 = 35).
            let start = (0..paras.len()).step_by(4).find(|&k| paras[k].0 == first).unwrap();
            let test: String = paras[start..(start + 4).min(paras.len())].iter().map(|(_, body)| body.as_str()).collect();
            doc(&test, &stc(cs))
        }
        "tail" | "ctx" => {
            let latin = vec!["abcdefghij klmnopqrst uvwxyz"; 9].join(" ");
            let ko: String = SC_KO20.repeat(3).chars().take(37).collect();
            let para = |cs: i32, tail: &str| {
                let n = (451.3 / (12.0 + f64::from(cs) / 4096.0)).floor() as usize;
                p(&format!("{} {}{} 하", ko.chars().take(n).collect::<String>(), &latin[..80], tail.trim_end()))
            };
            if family == "ctx" {
                // `ctx/a{m}/ko{k}` or `empty{k}`: `k` paragraphs before the `tail` paragraph; `long{k}`: one of `k` Hangul.
                let (m, before) = name.split_once('/').unwrap();
                let m: usize = m["a".len()..].parse().unwrap();
                let target = para(0, &latin[80..80 + m]);
                if let Some(k) = before.strip_prefix("long") {
                    let k: usize = k.parse().unwrap();
                    return doc(&(p(&SC_KO20.repeat(30).chars().take(k).collect::<String>()) + &target), &stc(0));
                }
                let (filler, k) = match before.strip_prefix("ko") { Some(k) => (p("가나다"), k), None => (p(""), &before["empty".len()..]) };
                let k: usize = k.parse().unwrap();
                return doc(&(filler.repeat(k) + &target), &stc(0));
            }
            let (grid, first) = name.split_once('/').unwrap();
            let cs: i32 = grid["cs".len()..].parse().unwrap();
            let ws = vec!["WWWW"; 9].join(" ");
            let mut tails: Vec<(String, &str)> = (1..61).filter(|&m| latin.as_bytes()[80 + m - 1] != b' ').map(|m| (format!("a{m}"), &latin[80..80 + m])).collect();
            tails.extend([4, 9, 14, 19, 24, 29, 34, 39].map(|m| (format!("w{m}"), &ws[..m])));
            // Five paragraphs to a case, named by its first.
            let start = (0..tails.len()).step_by(5).find(|&k| tails[k].0 == first).unwrap();
            let test: String = tails[start..(start + 5).min(tails.len())].iter().map(|(_, tail)| para(cs, tail)).collect();
            doc(&test, &stc(cs))
        }
        _ => panic!("no snapchars family {family}"),
    }
}

/// The `sc/` cases of word-snapchars-model.jsonl.
fn sc_cases20() -> Vec<String> {
    include_str!("../../../../docs/office/word-snapchars-model.jsonl")
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()["id"].as_str().map(|id| id.strip_prefix("sc/").unwrap().to_owned()))
        .collect()
}

#[test]
#[ignore = "prints the differences of every snapToChars case (JUS_TOL, default TOL_KERN)"]
fn sc_print_differences20() {
    let cases = sc_cases20();
    let cases: Vec<&str> = cases.iter().map(String::as_str).collect();
    let tol = std::env::var("JUS_TOL").ok().and_then(|tol| tol.parse().ok()).unwrap_or(TOL_KERN);
    let Some(differences) = oracle_differences18(include_str!("../../../../docs/office/word-snapchars-model.jsonl"), "sc/", &cases, tol, sc_case20) else { return };
    println!("{} of {} cases differ\n{differences:#?}", differences.len(), cases.len());
}

/// Word 16's snap-to-characters grid (word-snapchars-model.md §3): cells of `W / floor(W / (S + charSpace))` (S the Normal style's
/// size, W the body's or the table cell's width; `S + charSpace` before compatibility mode 15), an East Asian character in the middle
/// of the whole cells it needs, a run of Latin text, digits and spaces in the middle of the whole cells its natural width needs, no
/// East Asian-Latin space, the alignment left, indents and left tab stops up to the next cell boundary, runs with `w:snapToGrid` off
/// natural, footnotes snapped, headers not, a footnote reference at its natural width from a cell boundary. Every character on Word's
/// line, within 0.5 pt across it (U1). The two cases with a superscript (`story/footnote`, `second/sup`) within 0.5 pt down it too:
/// Word raises TNR 12 superscript 4.5 pt, the rule 4.07 that the product rounds to 4.0 (word-vertalign-model.md U1).
#[test]
fn word_16_snaps_characters_to_the_character_grid() {
    const FONTS: &[&str] = &["Times New Roman", "Malgun Gothic", "Batang"];
    if !Product::new().has_fonts("word_16_snaps_characters_to_the_character_grid", FONTS) {
        return;
    }
    let cases: Vec<String> = sc_cases20().into_iter().filter(|id| !["third/", "cut/", "lead/", "tail/", "ctx/"].iter().any(|family| id.starts_with(family))).collect();
    let raised = ["story/footnote", "second/sup"];
    let flat: Vec<&str> = cases.iter().map(String::as_str).filter(|id| !raised.contains(id)).collect();
    let jsonl = include_str!("../../../../docs/office/word-snapchars-model.jsonl");
    let Some(mut differences) = oracle_differences18(jsonl, "sc/", &flat, 0.5, sc_case20) else { return };
    differences.extend(oracle_differences_xy20(jsonl, "sc/", &raised, (0.5, 0.5), sc_case20).unwrap_or_default());
    assert!(differences.is_empty(), "{} of {} cases: {differences:#?}", differences.len(), cases.len());
}

#[test]
#[ignore = "prints Word's and the product's characters of the snapToChars case SC_CASE that differ by more than 0.3 pt"]
fn sc_print_case21() {
    let Ok(case) = std::env::var("SC_CASE") else { return };
    for record in include_str!("../../../../docs/office/word-snapchars-model.jsonl").lines() {
        let record: serde_json::Value = serde_json::from_str(record).unwrap();
        if record["id"].as_str() != Some(&format!("sc/{case}")) {
            continue;
        }
        let Some(product) = product_graphemes13(&sc_case20(&case, &record["params"])) else { return };
        let mut word: Vec<(String, f64, f64)> = record["chars"].as_array().unwrap().iter().flat_map(|l| l.as_array().unwrap().iter())
            .filter(|c| !c[0].as_str().unwrap().trim().is_empty())
            .map(|c| (c[0].as_str().unwrap().to_owned(), c[1].as_f64().unwrap(), c[2].as_f64().unwrap())).collect();
        word.sort_by(|a, b| ((a.2 * 10.0).round(), a.1).partial_cmp(&((b.2 * 10.0).round(), b.1)).unwrap());
        println!("Word {} characters, product {}", word.len(), product.len());
        for (k, (w, p)) in word.iter().zip(&product).enumerate() {
            if w.0 != p.0 || (w.1 - p.1).abs() > 0.3 || (w.2 - p.2).abs() > 0.3 {
                println!("#{k} Word {} {:.2} {:.2} product {} {:.2} {:.2}", w.0, w.1, w.2, p.0, p.1, p.2);
            }
        }
    }
}

/// Word 16's snap-to-characters grid around objects, in columns and in text boxes (word-snapchars-model.md §8): the cell from the
/// column's width (not the indents), a footnote reference and inline pictures in whole cells from their start, picture lines on the
/// line grid, a text box's text on the anchor section's line grid and in cells of its own width, long Latin words, Latin text cut
/// at a line end starting at its first cell, or in the middle of the cells the whole rest needs when it ends on the next line before
/// Hangul within 165 pt (§9). Every character on Word's line, within 0.6 pt across it (U1: 0.56 at the end of `cut/cs2048`'s 29th
/// cell). Left out: `third/cols3` (U8, a full stop hanging past the column). The reference mark's y within 0.5 pt
/// (word-vertalign-model.md U1).
#[test]
fn word_16_snaps_characters_in_columns_text_boxes_and_around_objects() {
    const FONTS: &[&str] = &["Times New Roman", "Malgun Gothic", "Batang"];
    if !Product::new().has_fonts("word_16_snaps_characters_in_columns_text_boxes_and_around_objects", FONTS) {
        return;
    }
    let cases = ["third/long", "third/ref", "third/picture", "third/right", "third/cols2", "third/textbox", "cut/cs0", "cut/cs2048"];
    let jsonl = include_str!("../../../../docs/office/word-snapchars-model.jsonl");
    let Some(differences) = oracle_differences_skip21(jsonl, "sc/", &cases, (0.6, 0.5), sc_case20, &[]) else { return };
    assert!(differences.is_empty(), "{} of {} cases: {differences:#?}", differences.len(), cases.len());
}

/// kinsoku_cases.py: 37 Hangul fill the 445.0 pt line of a paragraph with a right indent of 126 twips.
const KIN_KO22: &str = "가나다라마바사아자차카타파하가나다라마바사아자차카타파하가나다라마바사아자차카타파하";
const KIN_CLOSE22: [&str; 18] = [".", ",", "。", "、", "」", ")", "!", "?", "%", ":", ";", "”", "’", ".”", "…", "）", "，", "．"];
const KIN_OPEN22: [&str; 6] = ["(", "「", "“", "（", "$", "["];
const KIN_CLOSE2_22: [&str; 39] = ["!", "%", ")", "]", "}", "¢", "°", "‰", "′", "″", "℃", "〉", "》", "』", "】", "〕", "！", "％", "：", "；", "？", "］",
    "｝", "・", "ー", "ぁ", "ゃ", "‥", "·", "'", "\"", "—", "–", "-", "~", "～", "｡", "､", "〜"];
const KIN_CLOSE3_22: [&str; 5] = ["｣", "〗", "〙", "〞", "ゝ"];
const KIN_OPEN2_22: [&str; 20] = ["{", "£", "¥", "‘", "〈", "《", "『", "【", "〔", "＄", "［", "｛", "￡", "￥", "₩", "￦", "#", "@", "'", "\""];
const KIN_OPEN3_22: [&str; 5] = ["\\", "｢", "〖", "〘", "〝"];
const KIN_LANG22: [&str; 10] = [".", "。", "、", "…", "‰", "」", "％", "°", "ー", "ぁ"];
const KIN_WORD22: [&str; 7] = ["가나.", "가나。", "가나」", "가나다", "가나?", "가나,", "가나.”"];

/// The first `n` characters of `text`.
fn kin_take22(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

/// The DOCX of kinsoku_cases.py case `kin/<id>`.
fn kin_case22(id: &str, params: &serde_json::Value) -> Vec<u8> {
    let extra = params["pPr"].as_str().unwrap_or("");
    let jc = params["jc"].as_str();
    let right = params["right"].as_u64().unwrap_or(126);
    let run_lang = params["run_lang"].as_str();
    let p = |text: &str| {
        let mark = format!(r#"<w:ind w:right="{right}"/>{}{}"#, jc.map_or_else(String::new, |v| format!(r#"<w:jc w:val="{v}"/>"#)), rpr14("tnr", "tnr", 24, false));
        let run = r14(text, "tnr", "bat", 24, false);
        let run = run_lang.map_or(run.clone(), |lang| run.replacen("</w:rPr>", &format!(r#"<w:lang w:eastAsia="{lang}"/></w:rPr>"#), 1));
        dg_para16(&run, &Dg16 { extra, mark: Some(mark), ..Dg16::default() })
    };
    let ko = |n: usize| kin_take22(KIN_KO22, n);
    let kana: String = "あいうえおかきくけこさしすせそたちつてと".repeat(2).chars().take(37).collect();
    let hanja: String = "漢字文化圈大韓民國首都".repeat(4).chars().take(37).collect();
    let spaced = ["漢字文化", "大韓民國", "首都"].repeat(8).join(" ");
    let close = |head: &str, list: &[&str]| list.iter().map(|c| p(&format!("{head}{c}나다라마"))).collect::<String>();
    let name = id.rsplit('/').next().unwrap();
    // kinsoku_cases.py `family5`: lines broken at any character next to the candidates, under custom or strict lists.
    let custom_close = [")", "」", ".", "%", "。", "、", "나"];
    let custom_open = ["(", "「", "$", "、", "나"];
    let wrap0 = |text: &str| {
        let mark = format!(r#"<w:ind w:right="{right}"/>{}"#, rpr14("tnr", "tnr", 24, false));
        dg_para16(&r14(text, "tnr", "bat", 24, false), &Dg16 { extra: r#"<w:wordWrap w:val="0"/>"#, mark: Some(mark), ..Dg16::default() })
    };
    let test: String = match name {
        // `family6`: every candidate of Word's Japanese and Chinese lists as the 38th character (no line start) or the 37th
        // (no line end) of kana or Han.
        _ if id.starts_with("full/") => {
            let japanese = params["lang"].as_str().is_some_and(|lang| lang.starts_with("ja"));
            let han: String = "漢字文化圈中國首都北京上海".repeat(4).chars().take(37).collect();
            let (base, follow) = if japanese { (kana.clone(), "あいうえ") } else { (han, "漢字文化") };
            let (chunk, base) = match params["no_start"].as_str() {
                Some(chunk) => (chunk, base),
                None => (params["no_end"].as_str().unwrap(), base.chars().take(36).collect()),
            };
            chunk.chars().map(|c| p(&format!("{base}{c}{follow}"))).collect()
        }
        _ if id.starts_with("custom/ko/") || id.starts_with("custom/ja-list/") => match name {
            "close" => custom_close.iter().map(|c| wrap0(&format!("{}{c}나다라마", ko(37)))).collect(),
            _ => custom_open.iter().map(|c| wrap0(&format!("{}{c}나다라마", ko(36)))).collect(),
        },
        _ if id.starts_with("custom/ja/") => match name {
            "open" => custom_open.iter().map(|c| p(&format!("{}{c}나다라마", kana.chars().take(36).collect::<String>()))).collect(),
            _ => custom_close.iter().chain(&["ぁ", "ー"]).map(|c| p(&format!("{kana}{c}나다라마"))).collect(),
        },
        _ if id.starts_with("word/") => KIN_WORD22.iter().map(|w| p(&format!("{} {w} 나다라마", ko(35)))).collect(),
        "close" if params["kana"].as_bool() == Some(true) => close(&kana, &KIN_LANG22),
        "close" if params["lang"].is_string() => close(&ko(37), &KIN_LANG22),
        "close" => close(&ko(37), &KIN_CLOSE22),
        "open" => close(&ko(36), &KIN_OPEN22),
        "latin" => p(&format!("{} abcd.나다라마", ko(35))) + &p(&format!("{} abcdefgh나다라마", ko(35))) + &p(&format!("{}abcdefghijkl나다라마", ko(33))),
        "wrap0" => close(&ko(37), &KIN_LANG22),
        "close2" => close(&ko(37), &KIN_CLOSE2_22[..20]),
        "close3" => close(&ko(37), &[&KIN_CLOSE2_22[20..], &KIN_CLOSE3_22[..]].concat()),
        "open2" => close(&ko(36), &KIN_OPEN2_22),
        "open3" => close(&ko(36), &KIN_OPEN3_22),
        "digits" => p(&format!("{}1234567890나다라마", ko(33))) + &p(&format!("{} 12345나다라마", ko(35))) + &p(&format!("{}12,345나다라마", ko(36))),
        "kana" => close(&kana, &KIN_LANG22),
        "hanja" | "hanja-wrap0" => close(&hanja, &KIN_LANG22),
        "hanja-spaced" => p(&spaced) + &p(&format!("{spaced}。")),
        "header" | "footnote" | "textbox" | "table" => String::new(),
        _ => unreachable!("{id}"),
    };
    // kinsoku_cases.py `family4`: a distributed line and a `w:wordWrap="0"` line in a header, a footnote, a text box, a table cell.
    let dis = {
        let mark = format!(r#"<w:ind w:right="126"/><w:jc w:val="distribute"/>{}"#, rpr14("tnr", "tnr", 24, false));
        dg_para16(&r14("가나 abc 다", "tnr", "bat", 24, false), &Dg16 { mark: Some(mark), ..Dg16::default() })
    };
    let kin = |n: usize| {
        let mark = format!(r#"<w:ind w:right="126"/>{}"#, rpr14("tnr", "tnr", 24, false));
        dg_para16(&r14(&format!("{}」나다라마", ko(n)), "tnr", "bat", 24, false), &Dg16 { extra: r#"<w:wordWrap w:val="0"/>"#, mark: Some(mark), ..Dg16::default() })
    };
    let body = p("본문 가나다");
    let reference = r#"<w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r>"#;
    let bytes = match name {
        "header" => dg_doc16(&body, "", Some(&(dis.clone() + &kin(37))), None, 15, false, 1440),
        "footnote" => dg_doc16(&dg_para16(&(r14("본문", "tnr", "bat", 24, false) + reference), &Dg16::default()), "", None, Some(&(dis.clone() + &kin(37))), 15, false, 1440),
        "textbox" => dg_doc16(&(dg_para16(&(r14("가", "tnr", "bat", 24, false) + &text_box8(&(dis.clone() + &kin(23)), (72, 300, 300, 150), TBX8)), &Dg16::default()) + &body), "", None, None, 15, false, 1440),
        "table" => dg_doc16(&(dg_table16(&[dis.clone(), kin(15)]) + &body), "", None, None, 15, false, 1440),
        _ => dg_doc16(&test, "", None, None, 15, false, 1440),
    };
    let settings = match id {
        "custom/ko/close" => r#"<w:noLineBreaksBefore w:lang="ko-KR" w:val=")。나"/>"#,
        "custom/ko/open" => r#"<w:noLineBreaksAfter w:lang="ko-KR" w:val="(、나"/>"#,
        "custom/ja-list/close" | "custom/ja/close" => r#"<w:noLineBreaksBefore w:lang="ja-JP" w:val=")。나"/>"#,
        "custom/ja/open" => r#"<w:noLineBreaksAfter w:lang="ja-JP" w:val="(、나"/>"#,
        "custom/ja/strict" => "<w:strictFirstAndLastChars/>",
        _ if id.starts_with("full/jas/") => "<w:strictFirstAndLastChars/>",
        _ => "",
    };
    let bytes = if settings.is_empty() { bytes } else { sc_patch20(bytes, "word/settings.xml", "<w:compat>", &format!("{settings}<w:compat>")) };
    match params["lang"].as_str() {
        Some("none") => sc_patch20(bytes, "word/styles.xml", r#" w:eastAsia="ko-KR""#, ""),
        Some(lang) => sc_patch20(bytes, "word/styles.xml", r#"w:eastAsia="ko-KR""#, &format!(r#"w:eastAsia="{lang}""#)),
        None => bytes,
    }
}

/// The lines of Word's and the product's text in kinsoku_cases.py case `id` (spaces left out) that differ, on page 1 of both
/// (Word's and the product's page 1 may end a line apart): none when they match.
fn kin_line_differences22(record: &serde_json::Value) -> Option<Vec<String>> {
    let id = record["id"].as_str().unwrap();
    let lines_of = |mut chars: Vec<(String, f64, f64)>| {
        chars.retain(|c| !c.0.trim().is_empty());
        chars.sort_by(|a, b| ((a.2 * 10.0).round(), a.1).partial_cmp(&((b.2 * 10.0).round(), b.1)).unwrap());
        let mut lines: Vec<(f64, String)> = Vec::new();
        for (text, _, y) in chars {
            match lines.last_mut() {
                Some((last, line)) if (y - *last).abs() < 1.0 => line.push_str(&text),
                _ => lines.push((y, text)),
            }
        }
        lines.into_iter().map(|(_, line)| line).collect::<Vec<String>>()
    };
    let product = lines_of(product_graphemes13(&kin_case22(&id["kin/".len()..], &record["params"]))?);
    let word = lines_of(record["chars"].as_array().unwrap().iter().flat_map(|line| line.as_array().unwrap().iter())
        .map(|c| (c[0].as_str().unwrap().to_owned(), c[1].as_f64().unwrap(), c[2].as_f64().unwrap())).collect());
    let mut out = Vec::new();
    for (k, (w, p)) in word.iter().zip(&product).enumerate() {
        if w != p {
            out.push(format!("{id} line {k}: Word {w:?} product {p:?}"));
        }
    }
    Some(out)
}

#[test]
#[ignore = "prints the lines of the kinsoku cases (KIN_CASE prefix) where Word and the product differ"]
fn kin_print22() {
    let prefix = format!("kin/{}", std::env::var("KIN_CASE").unwrap_or_default());
    let mut cases = 0;
    let mut differing = 0;
    for record in include_str!("../../../../docs/office/word-kinsoku-model.jsonl").lines().skip(1) {
        let record: serde_json::Value = serde_json::from_str(record).unwrap();
        if !record["id"].as_str().unwrap().starts_with(&prefix) {
            continue;
        }
        let Some(differences) = kin_line_differences22(&record) else { return };
        cases += 1;
        differing += usize::from(!differences.is_empty());
        for line in differences {
            println!("{line}");
        }
    }
    println!("{differing} of {cases} cases differ");
}

/// Word 16's East Asian line breaking (docs/office/word-kinsoku-model.md): Hangul, and in a Korean document Han and kana, keep
/// together as words and break at spaces (a word longer than the line before the character that overflows, without kinsoku);
/// `w:wordWrap="0"` breaks next to any East Asian character but keeps Latin words and numbers whole; the kinsoku lists of the
/// document's East Asian language (Korean, Japanese, Chinese) hold unless `w:kinsoku="0"`; punctuation never hangs past the line.
/// The East Asian language is each run's (Korean when the document sets none). Headers, footnotes, text boxes and table cells
/// break as the body does and spread their distributed lines. A custom list of the settings replaces its language's standard list,
/// one of another language changes nothing, and Japanese strict adds the small kana and ー. Word's whole Japanese and Chinese lists,
/// Traditional Chinese its own. The text of every line on page 1 of all 100 cases (but U5's two lines and `ext/*`), and every character of the stories within 0.6 pt.
#[test]
fn word_breaks_east_asian_lines_like_word_16() {
    const FONTS: &[&str] = &["Times New Roman", "Malgun Gothic", "Batang"];
    if !Product::new().has_fonts("word_breaks_east_asian_lines_like_word_16", FONTS) {
        return;
    }
    let jsonl = include_str!("../../../../docs/office/word-kinsoku-model.jsonl");
    let mut differences = Vec::new();
    for record in jsonl.lines().skip(1) {
        let record: serde_json::Value = serde_json::from_str(record).unwrap();
        // U5: `ext/*` measures the characters that extend the grapheme before them; the product keeps its graphemes (§4.8).
        if record["id"].as_str().is_some_and(|id| id.starts_with("kin/ext/")) {
            continue;
        }
        let Some(mut lines) = kin_line_differences22(&record) else { return };
        // U5: the half-width voiced marks ﾞ and ﾟ extend the Han grapheme before them, so the product cannot break before them as
        // Word does in Chinese (`full/zh/start6`, `full/tw/start6`; ﾟ fitted its line only while its fallback glyph was narrower than
        // Word's MS Gothic one, word-balance-model.md §6 U1); their line and the one before are left out.
        let held: Vec<String> = lines.iter().filter(|line| line.contains("\\u{ff9e}") || line.contains("\\u{ff9f}")).filter_map(|line| line.split(':').next().map(str::to_owned)).collect();
        let line_no = |line: &str| line.split(':').next().and_then(|head| head.rsplit(' ').next()).and_then(|n| n.parse::<usize>().ok());
        let held: Vec<usize> = held.iter().filter_map(|head| line_no(head)).collect();
        lines.retain(|line| line_no(line).is_none_or(|n| !held.iter().any(|&h| n == h || n + 1 == h)));
        differences.extend(lines);
    }
    let stories = ["story/header", "story/footnote", "story/textbox", "story/table"];
    differences.extend(oracle_differences_xy20(jsonl, "kin/", &stories, (0.6, 0.6), kin_case22).unwrap_or_default());
    assert!(differences.is_empty(), "{differences:#?}");
}


/// balance_cases.py: the document of `bal/<case>/<on|off>`, with `w:balanceSingleByteDoubleByteWidth` in `w:compat` for `on`.
fn bal_case24(id: &str, _params: &serde_json::Value) -> Vec<u8> {
    let (case, state) = id.rsplit_once('/').unwrap();
    let d = Dg16::default();
    let p = |text: &str| sc_p20(text, "tnr", "bat", 24, &d);
    let pa = |text: &str, latin: &str, east: &str, half: u32| sc_p20(text, latin, east, half, &d);
    let px = |text: &str, extra: &str| dg_para16(&r14(text, "tnr", "bat", 24, false), &Dg16 { extra, ..Dg16::default() });
    let runs = |parts: &[(&str, &str, &str, u32)]| dg_para16(&parts.iter().map(|&(t, la, ea, half)| r14(t, la, ea, half, false)).collect::<String>(), &d);
    let (mut grid, mut mode, mut setting) = (String::new(), 15, "<w:balanceSingleByteDoubleByteWidth/>");
    let test: String = match case {
        "neighbor" => ["가", "あ", "ア", "漢", "，", "。", "」", "Ａ", "１", "ㄱ", "ｱ", ",", "1", "a", "α", "д", "(", "-"]
            .iter()
            .map(|m| p(&format!("{m} abc")) + &p(&format!("abc {m}")))
            .collect(),
        "spaces" => ["가  abc", "가   abc", "abc  가", "가\u{a0}abc", "가\u{3000}abc", "가\u{2002}abc", "가\u{2003}abc", "가 abc def ghi 다", "가 a b c 다", "가abc 다",
            "가 abc다", "a 가 b 나 c"]
            .iter()
            .map(|t| p(t))
            .collect(),
        "runsplit" => [
            runs(&[("가", "tnr", "bat", 24), (" ", "tnr", "bat", 24), ("abc", "tnr", "bat", 24)]),
            runs(&[("가 ", "tnr", "bat", 24), ("abc", "tnr", "bat", 24)]),
            runs(&[("가", "tnr", "bat", 24), (" abc", "tnr", "bat", 24)]),
            runs(&[("가", "tnr", "bat", 24), (" ", "tnr", "bat", 40), ("abc", "tnr", "bat", 24)]),
            runs(&[("가", "tnr", "bat", 40), (" ", "tnr", "bat", 24), ("abc", "tnr", "bat", 24)]),
            runs(&[("가", "tnr", "bat", 24), (" ", "cal", "mal", 24), ("abc", "tnr", "bat", 24)]),
            runs(&[("가", "tnr", "bat", 24), (" abc", "cal", "mal", 32)]),
        ]
        .concat(),
        "size" => [16, 18, 20, 21, 22, 24, 28, 32, 40, 56, 72].iter().map(|&half| pa("가 abc 다", "tnr", "bat", half)).collect(),
        "font" => [("tnr", "bat"), ("tnr", "mal"), ("cal", "mal"), ("ari", "gul"), ("cam", "dot"), ("tnr", "msg"), ("tnr", "sim"), ("tnr", "yahei"), ("cal", "cal"), ("mal", "mal")]
            .iter()
            .map(|&(la, ea)| pa("가 abc 漢 def あ", la, ea, 24))
            .collect(),
        "lang" => {
            let lang = |text: &str, val: &str, ea: &str, hint: bool| {
                let rpr = rpr14("tnr", "bat", 24, hint).replace("</w:rPr>", &format!(r#"<w:lang w:val="{val}" w:eastAsia="{ea}"/></w:rPr>"#));
                dg_para16(&format!(r#"<w:r>{rpr}<w:t xml:space="preserve">{text}</w:t></w:r>"#), &d)
            };
            lang("가 abc", "en-US", "ko-KR", false) + &lang("가 abc", "en-US", "ja-JP", false) + &lang("가 abc", "en-US", "zh-CN", false)
                + &lang("가 abc", "ko-KR", "ko-KR", false) + &lang("abc def", "en-US", "ko-KR", true) + &lang("가 abc", "en-US", "ko-KR", true)
        }
        "autospace" => {
            let off = r#"<w:autoSpaceDE w:val="0"/><w:autoSpaceDN w:val="0"/>"#;
            p("가 abc 다") + &p("가abc다") + &px("가 abc 다", off) + &px("가abc다", off) + &p("가 123 다") + &px("가 123 다", off)
        }
        "justify" => {
            // ealine_cases.py `r`'s default fonts: TNR and Malgun Gothic.
            let words = vec!["가나 abc"; 30].join(" ");
            let jc = |extra: &str| dg_para16(&r14(&words, "tnr", "mal", 24, false), &Dg16 { extra, ..Dg16::default() });
            jc("") + &jc(r#"<w:jc w:val="both"/>"#) + &jc(r#"<w:jc w:val="distribute"/>"#)
        }
        _ if case.starts_with("grid/") => {
            grid = match case {
                "grid/lines" => dg_grid16(Some("lines"), 360, Some(0)),
                "grid/chars0" => dg_grid16(Some("snapToChars"), 360, Some(0)),
                _ => dg_grid16(Some("snapToChars"), 360, Some(2048)),
            };
            p("가 abc 다") + &p("가나 abc def 다라") + &p(&format!("{} abcdefghij klmnopqrst uvwxyz", "가나다라마바사아자차카타파하".repeat(3)))
        }
        _ => {
            match case {
                "compat/14" => mode = 14,
                "compat/12" => mode = 12,
                _ => setting = r#"<w:balanceSingleByteDoubleByteWidth w:val="0"/>"#,
            }
            p("가 abc 다") + &p("가나 abc def 다라")
        }
    };
    let bytes = dg_doc16(&test, &grid, None, None, mode, false, 1440);
    if state == "on" { sc_patch20(bytes, "word/settings.xml", "<w:compat>", &format!("<w:compat>{setting}")) } else { bytes }
}

/// Word 16's balanced single-byte widths (word-balance-model.md; word-balance-model.jsonl, every character of page 1): with
/// `w:balanceSingleByteDoubleByteWidth` a run of spaces next to East Asian text is half its run's size wide per space and the space
/// between a Latin letter and East Asian text a quarter of the size; NBSP and the other space characters, spaces between Latin words,
/// the run's language and hint and the compatibility mode change nothing, `w:val="0"` turns it off; justified and distributed lines
/// break with the wider spaces, and on distributed lines a balanced space grows as a letter does; in a character grid a balanced
/// space before East Asian text takes cells at its font's width. Every case with and without the setting, within 0.5 pt; 0.6 pt in a
/// character grid (word-snapchars-model.md U1).
#[test]
fn word_16_balances_spaces_next_to_east_asian_text() {
    const FONTS: &[&str] = &[
        "Times New Roman", "Malgun Gothic", "Arial", "Batang", "Calibri", "Cambria", "MS Gothic", "Microsoft YaHei",
    ];
    if !Product::new().has_fonts("word_16_balances_spaces_next_to_east_asian_text", FONTS) {
        return;
    }
    let jsonl = include_str!("../../../../docs/office/word-balance-model.jsonl");
    let both = |names: &[&str]| -> Vec<String> { names.iter().flat_map(|c| [format!("{c}/on"), format!("{c}/off")]).collect() };
    let mut differences = Vec::new();
    for (names, tol) in [
        (&["neighbor", "spaces", "runsplit", "size", "font", "lang", "autospace", "justify", "grid/lines", "compat/14", "compat/12", "val0"][..], (0.5, 0.5)),
        (&["grid/chars0", "grid/chars2048"][..], (0.6, 0.5)),
    ] {
        let cases = both(names);
        let cases: Vec<&str> = cases.iter().map(String::as_str).collect();
        let Some(found) = oracle_differences_skip21(jsonl, "bal/", &cases, tol, bal_case24, &[]) else { return };
        differences.extend(found);
    }
    assert!(differences.is_empty(), "{} cases: {differences:#?}", differences.len());
}

/// hwp_form_cases.py: the package of a case from the document, styles and settings parts its record stores (`params.parts`).
fn hwp_form_case(_id: &str, params: &serde_json::Value) -> Vec<u8> {
    let part = |name: &str| params["parts"][name].as_str().unwrap().to_owned();
    let ct = "application/vnd.openxmlformats-officedocument.wordprocessingml";
    let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let parts = [
        ("[Content_Types].xml", format!(r#"{XML_HEAD}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{ct}.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="{ct}.styles+xml"/><Override PartName="/word/settings.xml" ContentType="{ct}.settings+xml"/></Types>"#)),
        ("_rels/.rels", format!(r#"{XML_HEAD}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{rel}/officeDocument" Target="word/document.xml"/></Relationships>"#)),
        ("word/_rels/document.xml.rels", format!(r#"{XML_HEAD}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{rel}/styles" Target="styles.xml"/><Relationship Id="rId2" Type="{rel}/settings" Target="settings.xml"/></Relationships>"#)),
        ("word/document.xml", part("document")),
        ("word/styles.xml", part("styles")),
        ("word/settings.xml", part("settings")),
    ];
    let mut package = Package::new();
    for (name, xml) in parts {
        package.set_part(name, xml.into_bytes()).unwrap();
    }
    package.encode().unwrap()
}

/// The ids of the word-hwp-form-model.jsonl records under `prefix`, the prefix taken off.
fn hwp_form_ids(prefix: &str) -> Vec<String> {
    include_str!("../../../../docs/office/word-hwp-form-model.jsonl")
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()["id"].as_str().and_then(|id| id.strip_prefix(prefix)).map(str::to_owned))
        .collect()
}

/// Word 16's balanced spaces with character spacing (word-balance-model.md §8; word-hwp-form-model.jsonl `bsp/`, `amb/`, `amb2/`,
/// every character of page 1, bug record 314): a balanced space is half a full width space of its run's East Asian face (함초롬바탕
/// 0.97 em: 4.80 pt at 10 pt, not 5.00) plus twice its own run's `w:spacing` (−1, −0.45, 0, 0.45, 1 pt; the Hangul's spacing does
/// not count), in compatibility mode 15 and without a mode; a run of two or more spaces, and spaces at the start of the paragraph or
/// after a line break, are balanced next to Latin text too; ⑤ and ○ are not East Asian text. With and without the setting, within
/// 0.5 pt.
#[test]
fn word_16_balanced_spaces_take_half_a_full_width_space_and_twice_the_spacing() {
    const FONTS: &[&str] = &[
        "Times New Roman", "Malgun Gothic", "Batang", "Gulim", "HCR Batang", "HCR Dotum", "Hancom Gothic", "MS Gothic",
        "Noto Sans KR", "Noto Serif KR", "SimSun", "Yu Gothic",
    ];
    if !Product::new().has_fonts("word_16_balanced_spaces_take_half_a_full_width_space_and_twice_the_spacing", FONTS) {
        return;
    }
    let jsonl = include_str!("../../../../docs/office/word-hwp-form-model.jsonl");
    let mut differences = Vec::new();
    for prefix in ["bsp/", "amb/", "amb2/"] {
        let ids = hwp_form_ids(prefix);
        let cases: Vec<&str> = ids.iter().map(String::as_str).collect();
        let Some(found) = oracle_differences_skip21(jsonl, prefix, &cases, (0.5, 0.5), hwp_form_case, &[]) else { return };
        differences.extend(found.into_iter().map(|d| format!("{prefix}{d}")));
    }
    // `dbl/`: per face `가나 あ漢ab` at −1 pt, including Han and both Latin letters (334).
    for record in jsonl.lines().skip(1) {
        let record: serde_json::Value = serde_json::from_str(record).unwrap();
        let id = record["id"].as_str().unwrap();
        if !id.starts_with("dbl/") {
            continue;
        }
        let Some(product) = product_graphemes13(&hwp_form_case(id, &record["params"])) else { return };
        let lines = record["chars"].as_array().unwrap();
        let word: Vec<(String, f64, f64)> = lines.iter().flat_map(|line| line.as_array().unwrap().iter().filter(|c| !c[0].as_str().unwrap().trim().is_empty()).map(|c| (c[0].as_str().unwrap().to_owned(), c[1].as_f64().unwrap(), c[2].as_f64().unwrap()))).collect();
        assert_eq!(word.len(), product.len(), "{id}");
        // Word's PDF names 나 가 in MS Gothic and Yu Gothic: the characters are matched by position.
        let checked = ["가", "나", "あ", "漢", "a", "b"];
        if let Some((w, p)) = word.iter().zip(&product).find(|(w, p)| checked.contains(&w.0.as_str()) && ((w.1 - p.1).abs() > 0.5 || (w.2 - p.2).abs() > 0.5)) {
            differences.push(format!("{id}: Word {w:?}, product {p:?}"));
        }
    }
    assert!(differences.is_empty(), "{} cases: {differences:#?}", differences.len());
}

/// Word 16's tables in a document opened in compatibility mode 12 (word-balance-model.md §8; word-hwp-form-model.jsonl `ltx/`,
/// `ltx2/`, `ltx3/`, bug record 331): a table with its own `w:tblInd` or with a table style (any default table style, with or
/// without an indent or cell margins) is moved left by its first cell's margin; a table with neither, as in the HWP converter's
/// forms, starts at the text area's edge (its text 2.85 pt right of the moved table's). The converter's `w:compat` options and
/// `w:tblOverlap` change nothing. Within 0.5 pt.
#[test]
fn word_16_legacy_tables_move_left_only_with_an_indent_or_a_table_style() {
    const FONTS: &[&str] = &["Times New Roman", "Malgun Gothic", "HCR Batang"];
    if !Product::new().has_fonts("word_16_legacy_tables_move_left_only_with_an_indent_or_a_table_style", FONTS) {
        return;
    }
    let jsonl = include_str!("../../../../docs/office/word-hwp-form-model.jsonl");
    let mut differences = Vec::new();
    for prefix in ["ltx/", "ltx2/", "ltx3/"] {
        let ids = hwp_form_ids(prefix);
        let cases: Vec<&str> = ids.iter().map(String::as_str).collect();
        let Some(found) = oracle_differences_skip21(jsonl, prefix, &cases, (0.5, 0.5), hwp_form_case, &[]) else { return };
        differences.extend(found.into_iter().map(|d| format!("{prefix}{d}")));
    }
    assert!(differences.is_empty(), "{} cases: {differences:#?}", differences.len());
}


/// spacerun_cases.py: the document of `sr/<name>`, one test paragraph of TNR 12 / Batang 12 text around a larger run.
fn sr_case24(id: &str, _params: &serde_json::Value) -> Vec<u8> {
    let d = Dg16::default();
    let r = |text: &str, half: u32| r14(text, "tnr", "bat", half, false);
    let tab = |half: u32| format!("<w:r>{}<w:tab/></w:r>", rpr14("tnr", "bat", half, false));
    let body = match id {
        "mid" => r("가", 24) + &r(" ", 40) + &r("abc", 24),
        "start" => r(" ", 40) + &r("abc def", 24),
        "end" => r("abc def", 24) + &r(" ", 40),
        "three" => r("abc", 24) + &r("   ", 40) + &r("def", 24),
        "tab" => r("abc", 24) + &tab(40) + &r("def", 24),
        "nbsp" => r("abc", 24) + &r("\u{a0}", 40) + &r("def", 24),
        "ideo" => r("abc", 24) + &r("\u{3000}", 40) + &r("def", 24),
        "letter" => r("abc", 24) + &r(" d", 40) + &r("ef", 24),
        "alone" => r(" ", 40),
        "batang" => r("abc", 24) + &r14(" ", "bat", "bat", 40, false) + &r("def", 24),
        "big" => r("abc", 24) + &r(" ", 80) + &r("def", 24),
        "small" => r("abc", 40) + &r(" ", 24) + &r("def", 40),
        "two" => r("abc", 24) + &r(" ", 40) + &r("def", 24) + &r(" ", 56) + &r("ghi", 24),
        "wrap" => r(&vec!["abcdefgh"; 9].join(" "), 24) + &r(" ", 40) + &r(&vec!["ijklmnop"; 4].join(" "), 24),
        _ => String::new(),
    };
    let test = if id == "atleast" {
        dg_para16("", &d) + &dg_para16(&(r("abc", 24) + &r(" ", 40) + &r("def", 24)), &Dg16 { rule: "atLeast", ..Dg16::default() })
    } else {
        dg_para16(&body, &d)
    };
    dg_doc16(&test, "", None, None, 15, false, 1440)
}

/// Word 16 leaves spaces out of the height of their line (word-balance-model.md §6 U2; word-spacerun-model.jsonl, every character of
/// page 1): a run of spaces (U+0020, U+3000) at 20 or 40 pt among 12 pt text, anywhere on the line, in any font, leaves a 12 pt line,
/// and a paragraph of one 20 pt space has its 12 pt mark's line; a no-break space and a larger run with a letter size the line.
/// Within 0.5 pt.
#[test]
fn word_16_leaves_spaces_out_of_line_height() {
    const FONTS: &[&str] = &["Times New Roman", "Malgun Gothic", "Batang"];
    if !Product::new().has_fonts("word_16_leaves_spaces_out_of_line_height", FONTS) {
        return;
    }
    let jsonl = include_str!("../../../../docs/office/word-spacerun-model.jsonl");
    let cases = ["mid", "start", "end", "three", "tab", "nbsp", "ideo", "letter", "alone", "batang", "big", "small", "two", "wrap", "atleast"];
    let Some(differences) = oracle_differences_skip21(jsonl, "sr/", &cases, (0.5, 0.5), sr_case24, &[]) else { return };
    assert!(differences.is_empty(), "{} cases: {differences:#?}", differences.len());
}

/// Word 16's Latin text over several lines in a snap-to-characters grid (word-snapchars-model.md §9, U7; `lead/*`, `tail/*`,
/// `ctx/*`): a line of a cut block starts at its first cell, whatever came before it (Hangul on the line, a full line of Hangul with
/// one, two or no spaces or a 20 pt space after it), unless the rest of the block ends on the next line before Hangul within 165 pt:
/// then the line is in the middle of the cells the whole rest needs. The last line is a block of its own in the middle of its cells.
/// Within 0.6 pt (U1). Left out: the lines where Word goes the other way after other paragraphs (U7), and `tail/*/a1`'s last
/// paragraph, whose block with its balanced space before 하 Word does not fit in the 37 cells it fills to 0.2 pt.
#[test]
fn word_16_lays_out_cut_latin_lines_in_cells() {
    const FONTS: &[&str] = &["Times New Roman", "Malgun Gothic", "Batang"];
    if !Product::new().has_fonts("word_16_lays_out_cut_latin_lines_in_cells", FONTS) {
        return;
    }
    let jsonl = include_str!("../../../../docs/office/word-snapchars-model.jsonl");
    let cases: Vec<String> = jsonl
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()["id"].as_str().and_then(|id| id.strip_prefix("sc/")).map(str::to_owned))
        .filter(|id| ["lead/", "tail/", "ctx/"].iter().any(|family| id.starts_with(family)))
        .collect();
    let cases: Vec<&str> = cases.iter().map(String::as_str).collect();
    let skip = [
        ("lead/cs0/h36", 165.38),
        ("lead/cs2048/h35", 165.38),
        ("tail/cs0/a17", 237.38),
        ("tail/cs0/a23", 237.38),
        ("tail/cs0/a23", 345.41),
        ("tail/cs0/w9", 291.41),
        ("tail/cs2048/a17", 237.38),
        ("tail/cs2048/a23", 237.38),
        ("tail/cs2048/a23", 345.41),
        ("tail/cs2048/w9", 291.41),
        ("ctx/a20/long380", 327.41),
        ("ctx/a20/long400", 327.41),
        ("tail/cs0/a1", 309.41),
        ("tail/cs0/a1", 327.41),
        ("tail/cs2048/a1", 309.41),
        ("tail/cs2048/a1", 327.41),
    ];
    let Some(differences) = oracle_differences_skip21(jsonl, "sc/", &cases, (0.6, 0.5), sc_case20, &skip) else { return };
    assert!(differences.is_empty(), "{} of {} cases: {differences:#?}", differences.len(), cases.len());
}



// ---- Bug 275: the line of a paragraph mixing Hangul and Latin text (docs/office/word-ealine-model.md §9) ----

const MIX_KO: &str = "한글과 영어가 섞인 문단입니다. 이 줄에는 한글이 있습니다. ";
const MIX_EN: &str = "The rest of this paragraph is written in English only so that the second and the third lines hold no Hangul at all and Word can measure their height alone without any help. Final words end here.";
const MIX_EN_MID: &str = "Opening words in English fill the first line of this paragraph completely before any Hangul text appears here. ";
const MIX_KO_MID: &str = "가운데 줄에는 한글이 들어 있습니다. ";
const MIX_EN_END: &str = "Closing English words come after that and fill the last line of the paragraph alone right here.";

/// The test paragraph of mixed_line_cases.py: runs `(text, pt)` of Calibri (ascii, hAnsi, cs) and Malgun Gothic (eastAsia), left
/// aligned, no space before or after, `w:line`/`w:lineRule`, a mark of Calibri and Malgun Gothic 11 pt.
fn mix_paragraph(runs: &[(&str, u32)], line: u32, rule: &str) -> String {
    let rpr = |pt: u32| format!(r#"<w:rPr><w:rFonts w:ascii="{CALIBRI}" w:hAnsi="{CALIBRI}" w:eastAsia="{MALGUN}" w:cs="{CALIBRI}"/><w:sz w:val="{0}"/><w:szCs w:val="{0}"/></w:rPr>"#, half(pt));
    let body: String = runs.iter().map(|(text, pt)| format!(r#"<w:r>{}<w:t xml:space="preserve">{text}</w:t></w:r>"#, rpr(*pt))).collect();
    format!(r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="{line}" w:lineRule="{rule}"/><w:jc w:val="left"/>{}</w:pPr>{body}</w:p>"#, rpr(11))
}

/// MIX (word-ealine-model.md §9, `mix/*` of word-ealine-mixline.jsonl): each line of a paragraph is the line of the faces and sizes
/// drawing its own characters, not of its runs or of the paragraph. A line of only Latin text in a run that holds Hangul on another
/// line is a Calibri line (11 pt single 13.44, 1.6 multiple 21.48), a line with Hangul a Malgun Gothic one; the same for a 20 pt
/// run on the first line only, for a single, an at-least and an exact rule, and for Hangul on the middle or the last line. Word's
/// baselines (B001, the test paragraph's three lines, AFTER); each pitch within 0.3 pt.
#[test]
fn word_16_mixed_hangul_latin_lines_take_the_faces_on_each_line() {
    let ko_en = format!("{MIX_KO}{MIX_EN}");
    let ko_last = format!("{MIX_KO}{MIX_EN} 끝입니다.");
    let mid = format!("{MIX_EN_MID}{MIX_KO_MID}{MIX_EN_END}");
    let cases: [(&str, Vec<(&str, u32)>, u32, &str, [(&str, f64); 5]); 8] = [
        ("m160_one", vec![(&ko_en, 11)], 384, "auto", [("B001", 83.16), ("한글과", 108.14), ("in", 134.66), ("their", 156.14), ("AFTER", 178.34)]),
        ("m160_two", vec![(MIX_KO, 11), (MIX_EN, 11)], 384, "auto", [("B001", 83.16), ("한글과", 108.14), ("in", 134.66), ("their", 156.14), ("AFTER", 178.34)]),
        ("single_one", vec![(&ko_en, 11)], 240, "auto", [("B001", 83.16), ("한글과", 108.02), ("in", 123.26), ("their", 136.70), ("AFTER", 150.86)]),
        ("atleast16_one", vec![(&ko_en, 11)], 320, "atLeast", [("B001", 83.16), ("한글과", 108.02), ("in", 125.78), ("their", 141.86), ("AFTER", 156.02)]),
        ("exact20_one", vec![(&ko_en, 11)], 400, "exact", [("B001", 83.16), ("한글과", 109.82), ("in", 129.86), ("their", 149.90), ("AFTER", 165.02)]),
        ("m160_ko_last", vec![(&ko_last, 11)], 384, "auto", [("B001", 83.16), ("한글과", 108.14), ("in", 134.66), ("their", 159.98), ("AFTER", 187.34)]),
        ("m160_size20", vec![("Large words ", 20), (MIX_EN, 11)], 384, "auto", [("B001", 83.16), ("Large", 112.94), ("the", 143.30), ("words", 164.78), ("AFTER", 186.98)]),
        ("m160_mid", vec![(&mid, 11)], 384, "auto", [("B001", 83.16), ("Opening", 104.30), ("appears", 129.62), ("the", 156.14), ("AFTER", 178.34)]),
    ];
    let mut differences = Vec::new();
    for (name, runs, line, rule, word) in cases {
        let before = paragraph(r#"w:before="0" w:after="160" w:line="240" w:lineRule="auto""#, &run(TNR, 12, "B001 before", None));
        let after = paragraph(r#"w:before="0" w:after="0" w:line="240" w:lineRule="auto""#, &run(TNR, 12, "AFTER line", None));
        let bytes = package(&format!("{before}{}{after}", mix_paragraph(&runs, line, rule)), TNR, 12);
        let Some(got) = product_baselines(&bytes) else { return };
        for pair in word.windows(2) {
            let [(a, wa), (b, wb)] = [pair[0], pair[1]];
            let (Some(pa), Some(pb)) = (got.get(a), got.get(b)) else {
                differences.push(format!("{name}: no line starting {a} or {b} (product lines {:?})", got.keys().collect::<Vec<_>>()));
                continue;
            };
            let product = pb.1 - pa.1;
            if (product - (wb - wa)).abs() > 0.3 {
                differences.push(format!("{name}: {b} − {a} product {product:.2} pt, Word {:.2} pt", wb - wa));
            }
        }
    }
    assert!(differences.is_empty(), "{differences:#?}");
}


// ---- Bug 285: a closing mark at the end of a squeezed justified line hangs past it (docs/office/word-justify-model.md §3.9) ----

/// A paragraph of justify_punct_cases.py: `text` in Calibri (Latin) and Malgun Gothic (Hangul) 12 pt, single spacing, no space,
/// `w:ind w:right` `right` twips, `w:jc` `jc`.
fn punct_paragraph(text: &str, jc: &str, right: i32) -> String {
    let rpr = format!(r#"<w:rPr><w:rFonts w:ascii="{CALIBRI}" w:hAnsi="{CALIBRI}" w:eastAsia="{MALGUN}" w:cs="{CALIBRI}"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr>"#);
    format!(r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/><w:ind w:right="{right}"/><w:jc w:val="{jc}"/>{rpr}</w:pPr><w:r>{rpr}<w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
}

/// PUNCT (word-justify-model.md §3.9, justify_punct_cases.py): in compatibility mode 15 a justified line whose next word does not
/// come by squeezing (§3.3) takes it when that word ends in a closing mark (`,` `.` `%` `)`, Korean no-line-start list) and the line
/// does with the mark's width added to what it gives up: d ≤ C + p and d / (C + p) ≤ (W − d) / E. The mark then lies past the line
/// end. A letter in its place, or a left-aligned line, does not. For each experiment the last d Word took and the first it left
/// (0.07 pt or more from the boundary), as the right indent of the A4, 1 in margin page: whether the first line holds the first `n`
/// words. Before the fix 10 of the 27 differed (each a word Word took past the old boundary).
#[test]
fn word_16_justified_line_hangs_a_closing_mark_to_take_its_word() {
    let cases: [(&str, &str, usize, &str, i32, bool); 27] = [
        ("none", "xxxx xxxx xxxx xxxx xxxx xxxx xxxx xxxx abcd xx xx xx", 9, "both", 4902, true), // d 5.25, H1g 5.43
        ("none", "xxxx xxxx xxxx xxxx xxxx xxxx xxxx xxxx abcd xx xx xx", 9, "both", 4907, false), // d 5.50, H1g 5.43
        ("comma", "xxxx xxxx xxxx xxxx xxxx xxxx xxxx xxxx abcd, xx xx xx", 9, "both", 4902, true), // d 8.24, H1g 8.42
        ("comma", "xxxx xxxx xxxx xxxx xxxx xxxx xxxx xxxx abcd, xx xx xx", 9, "both", 4907, false), // d 8.49, H1g 8.42
        ("period", "xxxx xxxx xxxx xxxx xxxx xxxx xxxx xxxx abcd. xx xx xx", 9, "both", 4901, true), // d 8.23, H1g 8.46
        ("period", "xxxx xxxx xxxx xxxx xxxx xxxx xxxx xxxx abcd. xx xx xx", 9, "both", 4911, false), // d 8.73, H1g 8.46
        ("pct", "xxxx xxxx xxxx xxxx xxxx xxxx xxxx xxxx abcd% xx xx xx", 9, "both", 4900, true), // d 13.73, H1g 14.00
        ("pct", "xxxx xxxx xxxx xxxx xxxx xxxx xxxx xxxx abcd% xx xx xx", 9, "both", 4910, false), // d 14.23, H1g 14.00
        ("paren", "xxxx xxxx xxxx xxxx xxxx xxxx xxxx xxxx abcd) xx xx xx", 9, "both", 4904, true), // d 8.99, H1g 9.06
        ("paren", "xxxx xxxx xxxx xxxx xxxx xxxx xxxx xxxx abcd) xx xx xx", 9, "both", 4909, false), // d 9.24, H1g 9.06
        ("letter", "xxxx xxxx xxxx xxxx xxxx xxxx xxxx xxxx abcda xx xx xx", 9, "both", 4787, true), // d 5.25, H1g 5.43
        ("letter", "xxxx xxxx xxxx xxxx xxxx xxxx xxxx xxxx abcda xx xx xx", 9, "both", 4797, false), // d 5.75, H1g 5.43
        ("ko", "가나다 가나다 가나다 가나다 가나다 가나다 가나다 가나다 가나다, 가나 가나 가나", 9, "both", 2217, true), // d 8.25, H1g 8.42
        ("ko", "가나다 가나다 가나다 가나다 가나다 가나다 가나다 가나다 가나다, 가나 가나 가나", 9, "both", 2222, false), // d 8.50, H1g 8.42
        ("left", "xxxx xxxx xxxx xxxx xxxx xxxx xxxx xxxx abcd, xx xx xx", 9, "left", 4742, false), // d 0.24, H1g -0.00
        ("r_none", "xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx ab xx xx xx", 17, "both", 4691, true), // d 5.02, H1g 5.14
        ("r_none", "xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx ab xx xx xx", 17, "both", 4696, false), // d 5.27, H1g 5.14
        ("r_comma", "xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx ab, xx xx xx", 17, "both", 4671, true), // d 7.02, H1g 7.19
        ("r_comma", "xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx ab, xx xx xx", 17, "both", 4676, false), // d 7.27, H1g 7.19
        ("r_pct", "xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx ab% xx xx xx", 17, "both", 4644, true), // d 11.25, H1g 11.40
        ("r_pct", "xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx ab% xx xx xx", 17, "both", 4649, false), // d 11.50, H1g 11.40
        ("t_m12_pct", "xx xx xx xx xx xx xx xx xx xx xx xx ab% xx xx xx", 13, "both", 5712, true), // d 12.22, H1g 12.33
        ("t_m12_pct", "xx xx xx xx xx xx xx xx xx xx xx xx ab% xx xx xx", 13, "both", 5716, false), // d 12.42, H1g 12.33
        ("t_m28_pct", "xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx ab% xx xx xx", 29, "both", 1471, true), // d 9.89, H1g 10.03
        ("t_m28_pct", "xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx ab% xx xx xx", 29, "both", 1477, false), // d 10.19, H1g 10.03
        ("t_m28_paren", "xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx ab) xx xx xx", 29, "both", 1510, true), // d 6.90, H1g 7.03
        ("t_m28_paren", "xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx xx ab) xx xx xx", 29, "both", 1514, false), // d 7.10, H1g 7.03
    ];
    let mut differences = Vec::new();
    for (id, text, n, jc, right, taken) in cases {
        let bytes = package(&punct_paragraph(text, jc, right), CALIBRI, 12);
        let Some(scene) = product_scene(&bytes) else { return };
        let lines: Vec<(i64, &str)> = scene.pages[0]
            .primitives
            .iter()
            .filter_map(|p| match p {
                Primitive::Text { origin, text, .. } => Some((origin.y, text.as_str())),
                _ => None,
            })
            .collect();
        let top = lines.iter().map(|(y, _)| *y).min().unwrap();
        let first: usize = lines.iter().filter(|(y, _)| (y - top).abs() <= EMU_PER_PT).map(|(_, t)| t.chars().filter(|c| !c.is_whitespace()).count()).sum();
        let need: usize = text.split(' ').take(n).map(|w| w.chars().count()).sum();
        if (first >= need) != taken {
            differences.push(format!("{id} right {right}: Word {} the word, the product {}", if taken { "took" } else { "left" }, if first >= need { "took" } else { "left" }));
        }
    }
    assert!(differences.is_empty(), "{} of {}: {differences:#?}", differences.len(), cases.len());
}


// ---- Bug 297: a space the balance setting widened does not shrink on a squeezed justified line (word-justify-model.md §3.10) ----

/// WCS (word-justify-model.md §3.10, wrapchar_squeeze_cases.py): in compatibility mode 15 a justified line squeezes its spaces to
/// take one more unit (a word, or with `w:wordWrap="0"` one Hangul character), but with `w:balanceSingleByteDoubleByteWidth` a
/// space next to Hangul (half the size wide) gives up nothing: a line of Hangul words does not squeeze at all, a line of Latin words
/// squeezes as without the setting, and a mixed line squeezes by a quarter of its Latin-Latin spaces only. Malgun Gothic 12 pt
/// paragraphs whose right indent (twips) makes the first line d pt narrower than the text through the unit; for each experiment the
/// last d Word took and the first it left (0.25 pt steps), and d 2 for the two all-Hangul balanced ones. Whether the first line
/// holds the first `k` non-space characters. Before the fix 5 of the 16 differed (`bal`, `bal_word`, `bal_mixed` d 4.25: the product
/// took the unit).
#[test]
fn word_16_balanced_spaces_do_not_squeeze() {
    let ko = "가나다 가나다 가나다 가나다 가나다 가나다 가나다 가나다";
    let tail = "가나다 가나다 가나다";
    let cases: [(&str, String, bool, bool, i32, usize, bool); 16] = [
        ("mid", format!("{ko} 가나다라 {tail}"), true, false, 1711, 28, true),      // d 4.00
        ("mid", format!("{ko} 가나다라 {tail}"), true, false, 1716, 28, false),     // d 4.25
        ("after", format!("{ko} 라가나 {tail}"), true, false, 2466, 25, true),      // d 5.75
        ("after", format!("{ko} 라가나 {tail}"), true, false, 2471, 25, false),     // d 6.00
        ("latin", format!("{ko} abcd {tail}"), true, false, 2229, 28, true),        // d 8.25
        ("latin", format!("{ko} abcd {tail}"), true, false, 2234, 28, false),       // d 8.50
        ("word", format!("{ko} 가나다 {tail}"), false, false, 2036, 27, true),      // d 8.25
        ("word", format!("{ko} 가나다 {tail}"), false, false, 2041, 27, false),     // d 8.50
        ("bal", format!("{ko} 가나다라 {tail}"), true, true, 1351, 28, false),      // d 0.25
        ("bal", format!("{ko} 가나다라 {tail}"), true, true, 1386, 28, false),      // d 2.00
        ("bal_word", format!("{ko} 가나다 {tail}"), false, true, 1591, 27, false),  // d 0.25
        ("bal_word", format!("{ko} 가나다 {tail}"), false, true, 1626, 27, false),  // d 2.00
        ("bal_latin", "xx xx xx xx xx xx xx xx abcd xx xx xx".into(), false, true, 6204, 20, true), // d 8.25
        ("bal_latin", "xx xx xx xx xx xx xx xx abcd xx xx xx".into(), false, true, 6209, 20, false), // d 8.50
        ("bal_mixed", "가나 xx xx 가나 xx xx 가나 xx xx abcd xx xx xx".into(), false, true, 4863, 22, true), // d 4.00
        ("bal_mixed", "가나 xx xx 가나 xx xx 가나 xx xx abcd xx xx xx".into(), false, true, 4868, 22, false), // d 4.25
    ];
    let mut differences = Vec::new();
    for (id, text, wrap0, balance, right, k, taken) in &cases {
        let wrap = if *wrap0 { r#"<w:wordWrap w:val="0"/>"# } else { "" };
        let body = format!(r#"<w:p><w:pPr>{wrap}<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/><w:ind w:right="{right}"/><w:jc w:val="both"/></w:pPr><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#);
        let mut bytes = package(&body, MALGUN, 12);
        if *balance {
            bytes = sc_patch20(bytes, "word/settings.xml", "<w:compat>", "<w:compat><w:balanceSingleByteDoubleByteWidth/>");
        }
        let Some(scene) = product_scene(&bytes) else { return };
        let lines: Vec<(i64, &str)> = scene.pages[0]
            .primitives
            .iter()
            .filter_map(|p| match p {
                Primitive::Text { origin, text, .. } => Some((origin.y, text.as_str())),
                _ => None,
            })
            .collect();
        let top = lines.iter().map(|(y, _)| *y).min().unwrap();
        let first: usize = lines.iter().filter(|(y, _)| (y - top).abs() <= EMU_PER_PT).map(|(_, t)| t.chars().filter(|c| !c.is_whitespace()).count()).sum();
        if (first >= *k) != *taken {
            differences.push(format!("{id} right {right}: Word {} the unit, the product {} ({first} characters)", if *taken { "took" } else { "left" }, if first >= *k { "took" } else { "left" }));
        }
    }
    assert!(differences.is_empty(), "{} of {}: {differences:#?}", differences.len(), cases.len());
}


// ---- Bug 298: theme font references without a theme part resolve through Word's own theme (word-font-model.md §4.5) ----

/// THM-NONE (theme_missing_cases.py): a package without a theme part whose document defaults name their fonts only by theme reference
/// (`minorHAnsi`, `majorHAnsi`, `minorEastAsia`), with or without a literal `Arial` beside them: Word (Korean UI) draws the Latin and
/// Hangul text in 맑은 고딕, its own theme's face. `Sample text 가나다 12345`, 11 pt: Word's last glyph ends at 202.17 pt and the
/// baseline is 86.28 pt in all three; with the literal name and no reference (`literal`) Arial ends it at 199.87 pt (its baseline,
/// set by the Hangul face Word picks for a run with no East Asian name, is not checked: the product puts it at 83.10, record 298
/// U1). Before the fix the product drew the referenced text in its default face.
#[test]
fn word_16_theme_references_without_a_theme_part_take_words_own_theme() {
    let body = r#"<w:p><w:r><w:t xml:space="preserve">Sample text 가나다 12345</w:t></w:r></w:p>"#;
    let refs = r#"w:asciiTheme="minorHAnsi" w:hAnsiTheme="minorHAnsi" w:eastAsiaTheme="minorEastAsia""#;
    let cases = [
        ("base", refs.to_string(), 202.17),
        ("lit", format!(r#"{refs} w:ascii="Arial" w:hAnsi="Arial""#), 202.17),
        ("major", refs.replace("minor", "major"), 202.17),
        ("literal", r#"w:ascii="Arial" w:hAnsi="Arial""#.to_string(), 199.87),
    ];
    let mut differences = Vec::new();
    for (id, fonts, word_end) in cases {
        let bytes = package(body, CALIBRI, 11);
        let bytes = sc_patch20(bytes, "word/styles.xml", r#"w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Calibri" w:cs="Calibri""#, &fonts);
        let Some(scene) = product_scene(&bytes) else { return };
        let texts: Vec<(f64, f64, f64)> = scene.pages[0]
            .primitives
            .iter()
            .filter_map(|p| match p {
                Primitive::Text { bounds, origin, text, .. } if !text.trim().is_empty() => {
                    let pt = |v: i64| v as f64 / EMU_PER_PT as f64;
                    Some((pt(bounds.x + bounds.width), pt(origin.y), 0.0))
                }
                _ => None,
            })
            .collect();
        let end = texts.iter().map(|t| t.0).fold(0.0, f64::max);
        let baseline = texts.first().map_or(0.0, |t| t.1);
        if (end - word_end).abs() > 0.5 || (id != "literal" && (baseline - 86.28).abs() > 0.5) {
            differences.push(format!("{id}: end {end:.2} (Word {word_end}), baseline {baseline:.2} (Word 86.28)"));
        }
    }
    assert!(differences.is_empty(), "{differences:#?}");
}

/// altname_cases.py round 2, a new Word per case (docs/office/word-font-model.md §4.7, record 350): a font that is not installed
/// is drawn in its font table entry's installed `w:altName` in every compatibility mode, else in Cambria. `Sample text 12345 가나다`
/// (11 pt, docDefaults, eastAsia Malgun Gothic): Word's x of `가` follows the Latin face. An entry with `w:charset` 80 (Word: MS
/// Mincho, an Office cloud font, 171.17) is left to Cambria.
#[test]
fn word_16_missing_fonts_take_the_font_tables_alternate_name() {
    let body = r#"<w:p><w:r><w:t xml:space="preserve">Sample text 12345 가나다</w:t></w:r></w:p>"#;
    let entry = |alt: &str, charset: &str| {
        let alt = if alt.is_empty() { String::new() } else { format!(r#"<w:altName w:val="{alt}"/>"#) };
        format!(r#"<w:font w:name="Zq Missing Face">{alt}<w:panose1 w:val="02020603050405020304"/><w:charset w:val="{charset}"/><w:family w:val="roman"/><w:pitch w:val="variable"/></w:font>"#)
    };
    let cases = [
        ("base", entry("Courier New", "00"), None, 190.85),
        ("c15", entry("Courier New", "00"), Some(15), 190.85),
        ("noalt", entry("", "00"), None, 162.41),
        ("noentry", String::new(), None, 162.41),
        ("alt_tnr", entry("Times New Roman", "00"), None, 157.34),
        ("cs80", entry("Courier New", "80"), None, 162.41),
    ];
    let mut differences = Vec::new();
    for (id, font, compat, word_x) in cases {
        let bytes = package_compat(body, "Zq Missing Face", 11, "", compat);
        let bytes = sc_patch20(bytes, "word/styles.xml", r#"w:eastAsia="Zq Missing Face""#, r#"w:eastAsia="Malgun Gothic""#);
        let mut package = Package::open(&bytes).unwrap();
        let fonts = format!("{XML_HEAD}<w:fonts {W}>{font}</w:fonts>");
        package.set_part("word/fontTable.xml", fonts.into_bytes()).unwrap();
        let bytes = package.encode().unwrap();
        let rel = r#"<Relationship Id="rId9" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/fontTable" Target="fontTable.xml"/></Relationships>"#;
        let bytes = sc_patch20(bytes, "word/_rels/document.xml.rels", "</Relationships>", rel);
        let ct = r#"<Override PartName="/word/fontTable.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml"/></Types>"#;
        let bytes = sc_patch20(bytes, "[Content_Types].xml", "</Types>", ct);
        let Some(scene) = product_scene(&bytes) else { return };
        let x = scene.pages[0].primitives.iter().find_map(|p| match p {
            Primitive::Text { text, origin, shaped, .. } => {
                let k = grapheme_starts(text).iter().position(|&s| text[s..].starts_with('가'))?;
                Some((origin.x + shaped.caret_x.get(k).copied().unwrap_or(0)) as f64 / EMU_PER_PT as f64)
            }
            _ => None,
        });
        match x {
            Some(x) if (x - word_x).abs() <= 0.35 => {}
            _ => differences.push(format!("{id}: 가 at {x:?} (Word {word_x})")),
        }
    }
    assert!(differences.is_empty(), "{differences:#?}");
}

// ---- Record 356: the columns before a continuous section break (column_balance_cases.py) ----

/// One document of column_balance_cases.py: section 1 has `cols` columns (gap 720 twips) and `n` one-line paragraphs
/// `Lnn ...` (12 pt TNR, single spacing, widow control off, `gap` twips after each, `L01`–`L02` at 24 pt when `big`); `mid`
/// puts a one-column paragraph `BEFORE line` first, so section 1 starts mid-page. Section 2 is one column, starts as `next`
/// says and holds `AFTER line`. `compat` replaces the settings part's `compatibilityMode` 15 setting (`None` keeps it).
fn column_balance_doc(n: usize, cols: u32, gap: u32, big: bool, mid: bool, next: &str, compat: Option<&str>) -> Vec<u8> {
    const WORDS: [&str; 11] = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa", "lambda"];
    let pg = r#"<w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/>"#;
    let kind = if mid { r#"<w:type w:val="continuous"/>"# } else { "" };
    let sect1 = format!(r#"<w:sectPr w:rsidR="00000001">{kind}{pg}<w:cols w:num="{cols}" w:space="720"/></w:sectPr>"#);
    let spacing = if gap > 0 { format!(r#"<w:spacing w:after="{gap}"/>"#) } else { String::new() };
    let mut body = String::new();
    if mid {
        body += &format!(r#"<w:p><w:pPr><w:sectPr w:rsidR="00000002">{pg}<w:cols w:space="720"/></w:sectPr></w:pPr><w:r><w:t xml:space="preserve">BEFORE line</w:t></w:r></w:p>"#);
    }
    for k in 1..=n {
        let text = format!("L{k:02} {}", WORDS[k % 7..k % 7 + 4].join(" "));
        let rpr = if big && k <= 2 { r#"<w:rPr><w:sz w:val="48"/><w:szCs w:val="48"/></w:rPr>"# } else { "" };
        let sect = if k == n { sect1.as_str() } else { "" };
        body += &format!(r#"<w:p><w:pPr><w:widowControl w:val="0"/>{spacing}{sect}</w:pPr><w:r>{rpr}<w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#);
    }
    body += r#"<w:p><w:r><w:t xml:space="preserve">AFTER line</w:t></w:r></w:p>"#;
    let bytes = package_compat(&body, TNR, 12, "", Some(15));
    let bytes = sc_patch20(bytes, "word/document.xml", "<w:sectPr><w:pgSz", &format!(r#"<w:sectPr><w:type w:val="{next}"/><w:pgSz"#));
    match compat {
        Some(compat) => sc_patch20(bytes, "word/settings.xml", r#"<w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/>"#, compat),
        None => bytes,
    }
}

/// The differences between the product and Word's (page, x, baseline) of the first text line that starts with each prefix.
fn column_balance_differences(id: &str, scene: &RenderScene, expected: &[(&str, usize, f64, f64)]) -> Vec<String> {
    let mut out = Vec::new();
    for &(prefix, word_page, word_x, word_y) in expected {
        let found = scene.pages.iter().enumerate().find_map(|(page, p)| {
            p.primitives.iter().find_map(|primitive| match primitive {
                Primitive::Text { text, origin, .. } if text.starts_with(prefix) => Some((page, origin.x as f64 / EMU_PER_PT as f64, origin.y as f64 / EMU_PER_PT as f64)),
                _ => None,
            })
        });
        match found {
            Some((page, x, y)) if page + 1 == word_page && (x - word_x).abs() <= 0.35 && (y - word_y).abs() <= 0.35 => {}
            _ => out.push(format!("{id} {prefix}: {found:?} (Word page {word_page}, {word_x}, {word_y})")),
        }
    }
    out
}

/// column_balance_cases.py (Word 16, docs/office/word-layout-model.md §4.17, record 356): the last page of a section with columns
/// that a continuous section follows ends its columns at the smallest height that holds its lines, filled column after column,
/// and the next section starts below the lowest column, after that column's space after. Word's x and baseline (pt).
#[test]
fn word_16_balances_the_columns_before_a_continuous_section_break() {
    let cases: [(&str, Vec<u8>, Vec<(&str, usize, f64, f64)>); 7] = [
        ("n5", column_balance_doc(5, 2, 0, false, false, "continuous", None), vec![("L01", 1, 72.02, 83.16), ("L03", 1, 72.02, 110.78), ("L04", 1, 315.67, 83.16), ("L05", 1, 315.67, 96.98), ("AFTER", 1, 72.02, 124.58)]),
        ("n5_c12", column_balance_doc(5, 2, 0, false, false, "continuous", Some("")), vec![("L04", 1, 315.67, 83.16), ("AFTER", 1, 72.02, 124.58)]),
        ("n5_nobal", column_balance_doc(5, 2, 0, false, false, "continuous", Some(r#"<w:noColumnBalance/><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/>"#)), vec![("L04", 1, 315.67, 83.16), ("AFTER", 1, 72.02, 124.58)]),
        ("n5_gap", column_balance_doc(5, 2, 240, false, false, "continuous", None), vec![("L03", 1, 72.02, 134.78), ("L04", 1, 315.67, 83.16), ("L05", 1, 315.67, 108.98), ("AFTER", 1, 72.02, 160.58)]),
        ("n5_big", column_balance_doc(5, 2, 0, true, false, "continuous", None), vec![("L02", 1, 72.02, 149.66), ("epsilon", 1, 315.67, 94.46), ("L03", 1, 315.67, 110.78), ("AFTER", 1, 72.02, 165.98)]),
        ("c3_n7", column_balance_doc(7, 3, 0, false, false, "continuous", None), vec![("L03", 1, 234.41, 83.16), ("L07", 1, 396.94, 83.16), ("L06", 1, 234.41, 124.58), ("AFTER", 1, 72.02, 138.38)]),
        ("mid", column_balance_doc(5, 2, 0, false, true, "continuous", None), vec![("L01", 1, 72.02, 96.98), ("L04", 1, 315.67, 96.98), ("AFTER", 1, 72.02, 138.38)]),
    ];
    let mut differences = Vec::new();
    for (id, bytes, expected) in cases {
        let Some(scene) = product_scene(&bytes) else { return };
        differences.extend(column_balance_differences(id, &scene, &expected));
    }
    assert!(differences.is_empty(), "{differences:#?}");
}

/// column_balance_cases.py (record 356): Word keeps the columns as they fill when no continuous section follows (`n5_nextpage`),
/// and for `w:noColumnBalance` in a document without a compatibility mode (`n5_nobal_c12`, mode 12).
#[test]
fn word_16_leaves_the_columns_unbalanced_before_a_page_break() {
    let unbalanced = vec![("L04", 1, 72.02, 124.58), ("L05", 1, 72.02, 138.38)];
    let doc = column_balance_doc(5, 2, 0, false, false, "nextPage", None);
    let Some(scene) = product_scene(&doc) else { return };
    let mut differences = column_balance_differences("n5_nextpage", &scene, &[unbalanced.clone(), vec![("AFTER", 2, 72.02, 83.16)]].concat());
    let doc = column_balance_doc(5, 2, 0, false, false, "continuous", Some("<w:noColumnBalance/>"));
    let scene = product_scene(&doc).unwrap();
    differences.extend(column_balance_differences("n5_nobal_c12", &scene, &[unbalanced, vec![("AFTER", 1, 72.02, 152.18)]].concat()));
    assert!(differences.is_empty(), "{differences:#?}");
}

// ---- Record 373: widow control in a narrower column and in balanced columns (keep_section_cases.py) ----

const KS_WORDS: [&str; 20] = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa", "lambda", "mu", "nu", "xi", "omicron", "pi", "rho", "sigma", "tau", "upsilon"];
const KS_PG: &str = r#"<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>"#;
const KS_PG_CX: &str = r#"<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1800" w:bottom="1440" w:left="1800" w:header="720" w:footer="720" w:gutter="0"/>"#;
const KS_ONE: &str = r#"<w:cols w:space="720"/>"#;
const KS_TWO_UNEQUAL: &str = r#"<w:cols w:num="2" w:space="720" w:equalWidth="0"><w:col w:w="5280" w:space="720"/><w:col w:w="2640"/></w:cols>"#;

/// keep_section_cases.py `sect`: a `w:sectPr` that starts as `kind` (`None` writes no `w:type`).
fn ks_sect(kind: Option<&str>, cols: &str, pg: &str) -> String {
    let kind = kind.map(|k| format!(r#"<w:type w:val="{k}"/>"#)).unwrap_or_default();
    format!("<w:sectPr>{kind}{pg}{cols}</w:sectPr>")
}

/// One document of keep_section_cases.py, `cid` as there: `empty`, `text_keep`, `sect_on_head` (widow control off, HEAD with
/// `w:keepNext` at line 45 of 46, NEXT of 24 pt in the next continuous section), `cx`, `cx_nokeep` with `_w` (widow control
/// unset, so on) and `_c12` (no compatibilityMode), and the balancing cases `b2_15` ... `t3_12` (L01 and P, n lines joined by
/// `w:br`, in two equal columns before a continuous section; `t` leaves L01 out).
fn keep_section_doc(cid: &str) -> Vec<u8> {
    let run = |text: &str, rpr: &str| if text.is_empty() { String::new() } else if rpr.is_empty() { format!(r#"<w:r><w:t xml:space="preserve">{text}</w:t></w:r>"#) } else { format!(r#"<w:r><w:rPr>{rpr}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#) };
    let balanced = cid.strip_prefix(['b', 't']).and_then(|rest| rest.split('_').next()).and_then(|n| n.parse::<usize>().ok());
    let widow = if cid.contains("_w") { "" } else { r#"<w:widowControl w:val="0"/>"# };
    let ppr = |keep: bool, extra: &str, sect: &str| format!("<w:pPr>{}{widow}{extra}{sect}</w:pPr>", if keep { "<w:keepNext/>" } else { "" });
    let filler = |k: usize| format!("L{k:02} {}", KS_WORDS[k % 7..k % 7 + 4].join(" "));
    let base = cid.replace("_c12", "").replace("_w", "");
    let (body, last) = if let Some(n) = balanced {
        let p: Vec<String> = (1..=n).map(|k| format!(r#"<w:t xml:space="preserve">P{k} {}</w:t>"#, KS_WORDS[k..k + 3].join(" "))).collect();
        let first = if cid.starts_with('t') { "" } else { "<w:p><w:r><w:t>L01 alpha beta</w:t></w:r></w:p>" };
        let two = r#"<w:cols w:num="2" w:space="720"/>"#;
        (format!(r#"{first}<w:p><w:pPr>{}</w:pPr><w:r>{}</w:r></w:p><w:p><w:r><w:t>AFTER line</w:t></w:r></w:p>"#, ks_sect(None, two, KS_PG), p.join("<w:br/>")), ks_sect(Some("continuous"), KS_ONE, KS_PG))
    } else if cid == "g1" || cid == "g2" {
        let two = ks_sect(None, r#"<w:cols w:num="2" w:space="720"/>"#, KS_PG);
        let ppr = |sect: &str| format!(r#"<w:pPr><w:widowControl w:val="0"/><w:spacing w:after="240"/>{sect}</w:pPr>"#);
        let mut body: String = (1..=5).map(|k| format!("<w:p>{}{}</w:p>", ppr(if k == 5 && cid == "g1" { &two } else { "" }), run(&format!("L{k:02} {}", KS_WORDS[k..k + 3].join(" ")), ""))).collect();
        if cid == "g2" {
            body += &format!("<w:p>{}</w:p>", ppr(&two));
        }
        body += &format!(r#"<w:p><w:pPr><w:widowControl w:val="0"/><w:spacing w:before="480"/></w:pPr>{}</w:p>"#, run("AFTER line", ""));
        (body, ks_sect(Some("continuous"), KS_ONE, KS_PG))
    } else if base.starts_with("cx") {
        let arial = r#"<w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/>"#;
        let verdana = r#"<w:rFonts w:ascii="Verdana" w:hAnsi="Verdana" w:cs="Verdana"/><w:color w:val="FF0000"/>"#;
        let exact = r#"<w:spacing w:before="0" w:after="0" w:line="260" w:lineRule="exact"/>"#;
        let heading = r#"<w:spacing w:before="240" w:after="60"/>"#;
        let mut body = String::new();
        for k in 1..=45 {
            let sect = if k == 45 { ks_sect(None, KS_ONE, KS_PG_CX) } else { String::new() };
            body += &format!("<w:p>{}{}</w:p>", ppr(false, exact, &sect), run(&filler(k), arial));
        }
        body += &format!(r#"<w:p>{}<w:r><w:rPr>{arial}<w:b/><w:sz w:val="28"/></w:rPr></w:r></w:p>"#, ppr(false, "", ""));
        body += &format!("<w:p>{}{}</w:p>", ppr(base == "cx", heading, ""), run("Format Columns: Line Between", &format!(r#"{verdana}<w:sz w:val="36"/>"#)));
        body += &format!("<w:p>{}</w:p>", ppr(false, "", &ks_sect(Some("continuous"), KS_TWO_UNEQUAL, KS_PG_CX)));
        body += &format!("<w:p>{}{}</w:p>", ppr(true, heading, ""), run("Left Wide Column, Right Small Column", &format!(r#"{verdana}<w:sz w:val="28"/>"#)));
        body += &format!("<w:p>{}</w:p>", ppr(false, "", &ks_sect(Some("continuous"), KS_ONE, KS_PG_CX)));
        let text: Vec<&str> = (0..4).flat_map(|_| KS_WORDS).collect();
        body += &format!("<w:p>{}{}</w:p>", ppr(false, r#"<w:jc w:val="both"/>"#, ""), run(&format!("BODY {}", text.join(" ")), arial));
        (body, ks_sect(Some("continuous"), &KS_TWO_UNEQUAL.replace(r#"w:num="2""#, r#"w:num="2" w:sep="1""#), KS_PG_CX))
    } else {
        let mut body: String = (1..45).map(|k| format!("<w:p>{}{}</w:p>", ppr(false, "", ""), run(&filler(k), ""))).collect();
        let first = ks_sect(None, KS_ONE, KS_PG);
        if base == "sect_on_head" {
            body += &format!("<w:p>{}{}</w:p>", ppr(true, "", &first), run("HEAD line", ""));
        } else {
            body += &format!("<w:p>{}{}</w:p>", ppr(true, "", ""), run("HEAD line", ""));
            let text = if base.starts_with("text") { "BRK line" } else { "" };
            body += &format!("<w:p>{}{}</w:p>", ppr(base == "text_keep", "", &first), run(text, ""));
        }
        body += &format!("<w:p>{}{}</w:p>", ppr(false, "", ""), run("NEXT line", r#"<w:sz w:val="48"/><w:szCs w:val="48"/>"#));
        body += &format!("<w:p>{}{}</w:p>", ppr(false, "", ""), run("AFTER line", ""));
        (body, ks_sect(Some("continuous"), KS_ONE, KS_PG))
    };
    let bytes = package_compat(&body, TNR, 12, "", Some(15));
    let own = r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>"#;
    let bytes = sc_patch20(bytes, "word/document.xml", own, &last);
    if cid.contains("_c12") || cid.ends_with("_12") {
        return sc_patch20(bytes, "word/settings.xml", r#"<w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/>"#, "");
    }
    bytes
}

/// keep_section_cases.py (Word 16, word-layout-model.md §4.19, record 373), as `oxmlsdk__complex0` pages 2–3: the two-line
/// Heading2 under widow control (none set, so on) splits over the 5280 / 2640 twips columns, moves whole to the narrow column, breaks
/// into three lines there and leaves its last line alone on the next page, so it moves on to the next page (H5 15/15); `w:keepNext`
/// plays no part (`cx_w_nokeep`). Balancing that page keeps both lines in column 1 in mode 15 and splits them in mode 12. Word's
/// x and baseline (pt).
#[test]
fn word_16_moves_a_widow_paragraph_on_while_it_splits_in_the_next_column() {
    let mode15 = vec![("Format", 2, 90.02, 90.14), ("Between", 2, 90.02, 111.98), ("Left", 2, 90.02, 144.98), ("BODY", 2, 90.02, 162.02)];
    let cases = [
        ("cx_w", mode15.clone()),
        ("cx_w_nokeep", mode15),
        ("cx_w_c12", vec![("Format", 2, 90.02, 90.14), ("Between", 2, 390.07, 90.14), ("Left", 2, 90.02, 123.02), ("BODY", 2, 90.02, 140.18)]),
    ];
    let mut differences = Vec::new();
    for (id, expected) in cases {
        let Some(scene) = product_scene(&keep_section_doc(id)) else { return };
        differences.extend(column_balance_differences(id, &scene, &expected));
    }
    assert!(differences.is_empty(), "{differences:#?}");
}

/// keep_section_cases.py (record 373): balancing the columns before a continuous section keeps widow control (HT 10/10). P after
/// L01 moves whole to column 2 in both modes (`b2`, `b3`). P that starts the column cannot move: mode 15 keeps it whole in column
/// 1, mode 12 splits it at the balanced height (`t2`, `t3`). The next section's space before and the space after the lowest
/// column collapse to the larger, whether the last paragraph or an empty one after it holds the break (`g1`, `g2`, GM 2/2).
/// Word's x and baseline (pt).
#[test]
fn word_16_balanced_columns_keep_widow_control_by_compatibility_mode() {
    let cases: [(&str, Vec<(&str, usize, f64, f64)>); 10] = [
        ("g1", vec![("L01", 1, 72.02, 83.18), ("AFTER", 1, 72.02, 172.58)]),
        ("g2", vec![("L01", 1, 72.02, 83.18), ("AFTER", 1, 72.02, 172.58)]),
        ("b2_15", vec![("L01", 1, 72.02, 83.18), ("P1", 1, 324.07, 83.18), ("P2", 1, 324.07, 96.98), ("AFTER", 1, 72.02, 110.78)]),
        ("b2_12", vec![("L01", 1, 72.02, 83.18), ("P1", 1, 324.07, 83.18), ("P2", 1, 324.07, 96.98), ("AFTER", 1, 72.02, 110.78)]),
        ("b3_15", vec![("P1", 1, 324.07, 83.18), ("P3", 1, 324.07, 110.78), ("AFTER", 1, 72.02, 124.58)]),
        ("b3_12", vec![("P1", 1, 324.07, 83.18), ("P3", 1, 324.07, 110.78), ("AFTER", 1, 72.02, 124.58)]),
        ("t2_15", vec![("P1", 1, 72.02, 83.18), ("P2", 1, 72.02, 96.98), ("AFTER", 1, 72.02, 110.78)]),
        ("t2_12", vec![("P1", 1, 72.02, 83.18), ("P2", 1, 324.07, 83.18), ("AFTER", 1, 72.02, 96.98)]),
        ("t3_15", vec![("P1", 1, 72.02, 83.18), ("P3", 1, 72.02, 110.78), ("AFTER", 1, 72.02, 124.58)]),
        ("t3_12", vec![("P2", 1, 72.02, 96.98), ("P3", 1, 324.07, 83.18), ("AFTER", 1, 72.02, 110.78)]),
    ];
    let mut differences = Vec::new();
    for (id, expected) in cases {
        let Some(scene) = product_scene(&keep_section_doc(id)) else { return };
        differences.extend(column_balance_differences(id, &scene, &expected));
    }
    assert!(differences.is_empty(), "{differences:#?}");
}

/// keep_section_cases.py (record 373): `w:keepNext` does not reach past a section's last paragraph into a continuous section (H0
/// 12/12): HEAD stays on page 1 whether the break is held by an empty paragraph after it (`empty`), by a paragraph with text and
/// keepNext (`text_keep`) or by HEAD itself (`sect_on_head`), and NEXT, which does not fit, starts page 2.
#[test]
fn word_16_keep_next_stops_at_a_continuous_section_break() {
    let expected = vec![("HEAD", 1, 72.02, 690.48), ("NEXT", 2, 72.02, 94.46), ("AFTER", 2, 72.02, 110.78)];
    let mut differences = Vec::new();
    for id in ["empty", "text_keep", "sect_on_head"] {
        let Some(scene) = product_scene(&keep_section_doc(id)) else { return };
        differences.extend(column_balance_differences(id, &scene, &expected));
    }
    assert!(differences.is_empty(), "{differences:#?}");
}


// ---- Bug 299: range markers between blocks take no room (block_marker_cases.py) ----

/// MK (block_marker_cases.py): a `w:bookmarkStart`/`w:bookmarkEnd`, or a `w:proofErr` and `w:permStart`/`w:permEnd`, standing
/// between two paragraphs of the body, a header or a table cell takes no room in Word: the baseline of the paragraph after it,
/// and of the body below the header, is where it is without the markers (6 of 6 offsets 0.00 pt; Arial 11: body `B` 94.94, cell
/// `Z` 107.66). Before the fix the product drew each marker group as a placeholder block about 22 pt tall.
#[test]
fn word_16_range_markers_between_blocks_take_no_room() {
    const BM: &str = r#"<w:bookmarkStart w:id="0" w:name="_GoBack"/><w:bookmarkEnd w:id="0"/>"#;
    const PROOF: &str = r#"<w:proofErr w:type="spellStart"/><w:permStart w:id="1" w:edGrp="everyone"/><w:permEnd w:id="1"/>"#;
    let p = |text: &str| format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>");
    let story = |marker: &str| format!("{}{marker}{}", p("A"), p("B"));
    let cell = |inner: String| {
        format!(r#"<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc>{inner}</w:tc></w:tr></w:tbl>{}"#, p("Z"))
    };
    let arial = |body: String| package(&body, "Arial", 11);
    let header = |marker: &str| package5(&p("Body"), Some(&format!(r#"<w:bookmarkStart w:id="0" w:name="_GoBack"/>{}"#, story(marker))), None, None);
    let pairs: [(&str, Vec<u8>, Vec<u8>, &[&str]); 4] = [
        ("body", arial(story(BM)), arial(story("")), &["B"]),
        ("proof", arial(story(PROOF)), arial(story("")), &["B"]),
        ("header", header(r#"<w:bookmarkEnd w:id="0"/>"#), header(""), &["B", "Body"]),
        ("cell", arial(cell(story(r#"<w:bookmarkEnd w:id="0"/>"#))), arial(cell(story(""))), &["B", "Z"]),
    ];
    let mut differences = Vec::new();
    for (id, marked, control, keys) in pairs {
        let (Some(marked), Some(control)) = (product_baselines(&marked), product_baselines(&control)) else { return };
        for key in keys {
            let (m, c) = (marked[*key], control[*key]);
            if m != c {
                differences.push(format!("{id} {key}: marked {m:?}, control {c:?} (Word: offset 0)"));
            }
            let word = match (id, *key) {
                ("body" | "proof", "B") => Some(94.94),
                ("cell", "Z") => Some(107.66),
                _ => None,
            };
            if let Some(word) = word.filter(|w| (m.1 - w).abs() > 0.1) {
                differences.push(format!("{id} {key}: baseline {:.2}, Word {word}", m.1));
            }
        }
    }
    assert!(differences.is_empty(), "{differences:#?}");
}

// ---- Bugs 306, 309: body-level w:sectPr and w:br (body_level_cases.py) ----

/// [`package`] (Arial 11) with the document `body` as it is, with no `w:sectPr` added.
fn package_body(body: &str) -> Vec<u8> {
    let mut package = Package::open(&package("", "Arial", 11)).unwrap();
    package.set_part("word/document.xml", format!("{XML_HEAD}<w:document {W}><w:body>{body}</w:body></w:document>").into_bytes()).unwrap();
    package.encode().unwrap()
}

/// SECT (body_level_cases.py s_mid, s_mid_end, s_two; lo_core__tdf108849): Word ignores a body-level `w:sectPr` before the
/// last one and takes the last one for the last section wherever it stands. Word's page sizes (pt): s_mid 1 page 425.16 x 283.44;
/// s_mid_end 1 page 283.44 x 425.16; s_two 2 pages 425.16 x 283.44 and 708.6 x 283.44, `B` on page 2. Before the fix the product
/// refused to open such a file.
#[test]
fn word_16_body_level_section_before_the_last_block() {
    let mar = r#"<w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720" w:header="360" w:footer="360" w:gutter="0"/>"#;
    let x = format!(r#"<w:sectPr><w:pgSz w:w="5669" w:h="8504"/>{mar}</w:sectPr>"#);
    let y = format!(r#"<w:sectPr><w:pgSz w:w="8504" w:h="5669" w:orient="landscape"/>{mar}</w:sectPr>"#);
    let z = format!(r#"<w:sectPr><w:pgSz w:w="14173" w:h="5669" w:orient="landscape"/>{mar}</w:sectPr>"#);
    let p = |text: &str| format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>");
    let cases: [(&str, String, &[(f64, f64)]); 3] = [
        ("s_mid", format!("{}{x}{}{y}", p("A"), p("B")), &[(425.16, 283.44)]),
        ("s_mid_end", format!("{}{x}{}", p("A"), p("B")), &[(283.44, 425.16)]),
        ("s_two", format!("<w:p><w:pPr>{y}</w:pPr><w:r><w:t>A</w:t></w:r></w:p>{x}{z}{}", p("B")), &[(425.16, 283.44), (708.6, 283.44)]),
    ];
    let mut differences = Vec::new();
    for (id, body, word) in cases {
        let Some(scene) = product_scene(&package_body(&body)) else { return };
        let sizes: Vec<(f64, f64)> = scene.pages.iter().map(|page| (pt(page.size.width), pt(page.size.height))).collect();
        if sizes.len() != word.len() || sizes.iter().zip(word).any(|(a, b)| (a.0 - b.0).abs() > 0.1 || (a.1 - b.1).abs() > 0.1) {
            differences.push(format!("{id}: pages {sizes:?}, Word {word:?}"));
        }
    }
    assert!(differences.is_empty(), "{differences:#?}");
}

/// BR (body_level_cases.py; lo_core__tdf108714): Word reads a `w:br` outside a paragraph (in the body or a cell) as a break at the
/// start of the next paragraph, and one in a paragraph outside a run as a break where it stands. Word's baselines (pt, Arial 11):
/// br_page `B` page 2 at 82.32 (`A`'s baseline on page 1); br_text `B` 107.66 (one line below 94.94); br_cell `A` 107.66 and `B`
/// 120.26 (two lines); br_para `B` 107.66 and `C` 120.26. Before the fix the product drew a placeholder block for the first three
/// and gave the last no room.
#[test]
fn word_16_breaks_outside_runs() {
    let p = |text: &str| format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>");
    let cell = |inner: String| format!(r#"<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc>{inner}</w:tc></w:tr></w:tbl>"#);
    let cases: [(&str, String, &[(&str, u32, f64)]); 4] = [
        ("br_page", format!(r#"{}<w:br w:type="page"/>{}"#, p("A"), p("B")), &[("A", 1, 82.32), ("B", 2, 82.32)]),
        ("br_text", format!("{}<w:br/>{}", p("A"), p("B")), &[("A", 1, 82.32), ("B", 1, 107.66)]),
        ("br_cell", format!("{}{}", cell(format!("<w:br/><w:br/>{}", p("A"))), p("B")), &[("A", 1, 107.66), ("B", 1, 120.26)]),
        ("br_para", format!("{}<w:p><w:br/><w:r><w:t>B</w:t></w:r></w:p>{}", p("A"), p("C")), &[("B", 1, 107.66), ("C", 1, 120.26)]),
    ];
    let mut differences = Vec::new();
    for (id, body, word) in cases {
        let Some(lines) = product_baselines(&package(&body, "Arial", 11)) else { return };
        for (key, page, baseline) in word {
            match lines.get(*key) {
                Some(&(p, b)) if p == *page && (b - baseline).abs() <= 0.1 => {}
                got => differences.push(format!("{id} {key}: {got:?}, Word page {page} at {baseline}")),
            }
        }
    }
    assert!(differences.is_empty(), "{differences:#?}");
}

// ---- Bug 308: rows tied by a vertical merge break between them (vmerge_break_cases.py) ----

/// VM (vmerge_break_cases.py; kr-nts__10): 48 filler paragraphs, then a two-column table of 12 one-line rows (`r1`..`r12`) across
/// the bottom of page 1. Word puts `r1`..`r6` on page 1 and `r7`..`r12` on page 2 (`r7` at 82.8 pt) whether or not column 1 is
/// merged over the 12 rows, and also when every row is cantSplit (H1, H2: 3 of 3); a merged cell's paragraphs `m1`..`m12` go on
/// at the top of the cell on page 2 (`m6` page 1 at 753.34, `m7` page 2 at 82.8, H3). Round 2, column 1 merged over rows 6..9:
/// `r6` stays on page 1, and a two-line merged cell puts `m1` there (755.86) and `m2` on page 2 (82.8), also with `w:vAlign`
/// center (lt_center: the one line that fits row 6 is centred there, record 409). Before the fix the product moved the merged
/// rows to page 2 as one block.
#[test]
fn word_16_vmerge_rows_break_between_rows() {
    let p = |text: &str| if text.is_empty() { "<w:p/>".to_string() } else { format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>") };
    // Column 1 merged over rows `first..=last` (none when `first` is 0) holding `merged`; `M` in row 1 when it is not merged.
    let table = |first: usize, last: usize, cant: bool, merged: &[&str], valign: &str| {
        let rows: String = (1..=12)
            .map(|k| {
                let trpr = if cant { "<w:trPr><w:cantSplit/></w:trPr>" } else { "" };
                let (vm, cell) = if k == first {
                    (format!(r#"<w:vMerge w:val="restart"/>{valign}"#), merged.iter().map(|t| p(t)).collect::<String>())
                } else if first > 0 && k > first && k <= last {
                    ("<w:vMerge/>".to_string(), p(""))
                } else {
                    (String::new(), p(if k == 1 && first == 0 { "M" } else { "" }))
                };
                format!(r#"<w:tr>{trpr}<w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/>{vm}</w:tcPr>{cell}</w:tc><w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr>{}</w:tc></w:tr>"#, p(&format!("r{k}")))
            })
            .collect();
        let edges: String = ["top", "left", "bottom", "right", "insideH", "insideV"].iter().map(|e| format!(r#"<w:{e} w:val="single" w:sz="4" w:space="0" w:color="auto"/>"#)).collect();
        let filler: String = (1..=48).map(|k| p(&format!("f{k}"))).collect();
        let body = format!(r#"{filler}<w:tbl><w:tblPr><w:tblW w:w="6000" w:type="dxa"/><w:tblBorders>{edges}</w:tblBorders></w:tblPr><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>{rows}</w:tbl><w:p/>"#);
        package(&body, "Arial", 11)
    };
    let twelve: Vec<String> = (1..=12).map(|k| format!("m{k}")).collect();
    let twelve: Vec<&str> = twelve.iter().map(String::as_str).collect();
    let center = r#"<w:vAlign w:val="center"/>"#;
    let cases: [(&str, Vec<u8>, &[(&str, u32, f64)]); 7] = [
        ("ctrl", table(0, 0, false, &[], ""), &[]),
        ("vm", table(1, 12, false, &["M"], ""), &[]),
        ("vm_cant", table(1, 12, true, &["M"], ""), &[]),
        ("vm_text", table(1, 12, false, &twelve, ""), &[("m6", 1, 753.34), ("m7", 2, 82.8)]),
        ("lt_one", table(6, 9, false, &["M"], ""), &[("M", 1, 755.86)]),
        ("lt_top", table(6, 9, false, &["m1", "m2"], ""), &[("m1", 1, 755.86), ("m2", 2, 82.8)]),
        ("lt_center", table(6, 9, false, &["m1", "m2"], center), &[("m1", 1, 755.86), ("m2", 2, 82.8)]),
    ];
    let mut differences = Vec::new();
    for (id, bytes, merged) in cases {
        let Some(lines) = product_baselines(&bytes) else { return };
        for k in 1..=12 {
            let want = if k <= 6 { 1 } else { 2 };
            if lines.get(&format!("r{k}")).map(|l| l.0) != Some(want) {
                differences.push(format!("{id} r{k}: {:?}, Word page {want}", lines.get(&format!("r{k}"))));
            }
        }
        if let Some(&(page, baseline)) = lines.get("r7") {
            if page == 2 && (baseline - 82.8).abs() > 0.5 {
                differences.push(format!("{id} r7: baseline {baseline:.2}, Word 82.8"));
            }
        }
        for (key, page, word) in merged {
            match lines.get(*key) {
                Some(&(p, b)) if p == *page && (b - word).abs() <= 1.0 => {}
                got => differences.push(format!("{id} {key}: {got:?}, Word page {page} at {word}")),
            }
        }
    }
    assert!(differences.is_empty(), "{differences:#?}");
}

// ---------------------------------------------------------------- FW: text around a floating object (word-layout-model.md §4.16)
//
// tests/word-oracle/float_wrap_cases.py: Letter, 1 inch margins, Courier New 10 pt; paragraph 1 holds the anchor and 120
// words `wNNN` (or `ab` pairs, or 10-character words); a wps rectangle 120 x 60 pt `g` pt right of the column's left, 24 pt
// below the paragraph's top, wrapSquare bothSides unless the case says otherwise.

/// The script's `shape`: `wrap` is (element, `wrapText`, polygon points in 21600 units or none).
fn fw_shape(g: f64, (w, h): (i64, i64), wrap: (&str, &str, Option<&[(i64, i64)]>), eff: i64, rot: i64, dist: (i64, i64)) -> String {
    let emu = |v: i64| v * EMU_PER_PT;
    let poly = wrap.2.map(|points| {
        let pts: String = points.iter().enumerate().map(|(k, (x, y))| format!(r#"<wp:{} x="{x}" y="{y}"/>"#, if k == 0 { "start" } else { "lineTo" })).collect();
        format!(r#"<wp:wrapPolygon edited="1">{pts}</wp:wrapPolygon>"#)
    });
    let (element, text) = (wrap.0, wrap.1);
    let poly = poly.unwrap_or_default();
    let e = emu(eff);
    let rot = if rot != 0 { format!(r#" rot="{rot}""#) } else { String::new() };
    let (cx, cy, x) = (emu(w), emu(h), (g * EMU_PER_PT as f64).round() as i64);
    format!(
        r#"<w:r><w:drawing><wp:anchor distT="0" distB="0" distL="{}" distR="{}" simplePos="0" relativeHeight="2" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column"><wp:posOffset>{x}</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>{}</wp:posOffset></wp:positionV><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="{e}" t="{e}" r="{e}" b="{e}"/><wp:{element} wrapText="{text}">{poly}</wp:{element}><wp:docPr id="1" name="S1"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr/><wps:spPr><a:xfrm{rot}><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="BBBBBB"/></a:solidFill></wps:spPr><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>"#,
        emu(dist.0),
        emu(dist.1),
        emu(24)
    )
}

/// The script's `body`: the anchor paragraph with 120 words of `size` characters, on Letter in Courier New 10 pt.
fn fw_package(shape: &str, size: usize) -> Vec<u8> {
    let words: Vec<String> = (1..=120)
        .map(|k| if size == 2 { format!("{}{}", (b'a' + ((k - 1) / 26 % 26) as u8) as char, (b'a' + ((k - 1) % 26) as u8) as char) } else { format!("{:x<size$}", format!("w{k:03}")) })
        .collect();
    let sect = r#"<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>"#;
    let document = format!(r#"{XML_HEAD}<w:document {NS5}><w:body><w:p>{shape}<w:r><w:t xml:space="preserve">{}</w:t></w:r></w:p>{sect}</w:body></w:document>"#, words.join(" "));
    crate::composer_clip_tests::package_with_parts(&package("", "Courier New", 10), &document, &[], None)
}

const FW_SQUARE: (&str, &str, Option<&[(i64, i64)]>) = ("wrapSquare", "bothSides", None);
const FW_LOWER_LEFT: &[(i64, i64)] = &[(0, 0), (0, 21600), (21600, 21600), (0, 0)];

/// Checks Word's starts of line segments: each word starts a segment at Word's x (character origin) and baseline.
fn fw_check(case: &str, bytes: &[u8], starts: &[(&str, f64, f64)]) {
    let Some(got) = product_line_x(bytes) else { return };
    for &(word, x, y) in starts {
        let Some(&(page, px, py)) = got.get(word) else { panic!("fw/{case}: the product starts no segment with {word}: {got:?}") };
        assert_eq!(page, 1, "fw/{case} {word}: page");
        assert!((px - x).abs() <= 0.15 && (py - y).abs() <= 0.15, "fw/{case} {word}: product ({px:.2}, {py:.2}), Word ({x:.2}, {y:.2})");
    }
}

/// `mid`, `largest`: bothSides fills the spans on both sides of the object, left to right; largest only the wider. The lines
/// below the object take the column again.
#[test]
fn word_16_wrap_both_sides_fills_the_spans_on_each_side() {
    fw_check("mid", &fw_package(&fw_shape(150.0, (120, 60), FW_SQUARE, 0, 0, (0, 0)), 4), &[("w031", 72.02, 102.98), ("w036", 342.07, 102.98), ("w086", 72.02, 159.62), ("w091", 342.07, 159.62), ("w097", 72.02, 170.90)]);
    fw_check("largest", &fw_package(&fw_shape(150.0, (120, 60), ("wrapSquare", "largest", None), 0, 0, (0, 0)), 4), &[("w031", 342.07, 102.98), ("w061", 342.07, 159.62), ("w067", 72.02, 170.90)]);
}

/// `g24`/`g25`: a span takes text when its first word fits (`w031` is 24.004 pt); `s2_g17.9`/`s2_g18`: a span narrower than
/// 18 pt takes none, though `ca` (12 pt) fits; `long`: no 10-character word fits 48 pt.
#[test]
fn word_16_wrap_span_takes_text_from_18_pt_when_its_first_word_fits() {
    let square = |g: f64| fw_shape(g, (120, 60), FW_SQUARE, 0, 0, (0, 0));
    fw_check("g24", &fw_package(&square(24.0), 4), &[("w031", 216.05, 102.98), ("w041", 216.05, 114.26)]);
    fw_check("g25", &fw_package(&square(25.0), 4), &[("w031", 72.02, 102.98), ("w032", 217.01, 102.98)]);
    fw_check("s2_g17.9", &fw_package(&square(17.9), 2), &[("ca", 209.93, 102.98)]);
    fw_check("s2_g18", &fw_package(&square(18.0), 2), &[("ca", 72.02, 102.98), ("cb", 210.05, 102.98)]);
    fw_check("long", &fw_package(&square(48.0), 10), &[("w015xxxxxx", 240.05, 102.98), ("w039xxxxxx", 72.02, 170.90)]);
}

/// `eff`: wp:effectExtent 18 pt on each side keeps the text 18 pt further on each side, also above and below (the lines from
/// 80.30 to 182.30 are narrowed); `rot45`: a turn without wp:effectExtent keeps the text from the unturned extent.
#[test]
fn word_16_wrap_keeps_the_text_from_the_extent_and_its_effect_extent() {
    fw_check("eff", &fw_package(&fw_shape(60.0, (120, 60), FW_SQUARE, 18, 0, (0, 0)), 4), &[("w001", 72.02, 80.30), ("w002", 270.05, 80.30), ("w091", 72.02, 182.30), ("w092", 270.05, 182.30), ("w101", 72.02, 193.58)]);
    fw_check("rot45", &fw_package(&fw_shape(100.0, (120, 60), FW_SQUARE, 0, 2_700_000, (0, 0)), 4), &[("w031", 72.02, 102.98), ("w034", 292.03, 102.98), ("w097", 72.02, 170.90)]);
}

/// `tri`, `tri_d`, `tri_r90`: a tight wrap keeps each line from the part of its polygon within the line's height, grown by the
/// left and right distances, the polygon turned with the object.
#[test]
fn word_16_wrap_tight_follows_the_polygon_within_each_line() {
    let tri = |dist: i64, rot: i64| fw_package(&fw_shape(100.0, (120, 120), ("wrapTight", "bothSides", Some(FW_LOWER_LEFT)), 0, rot, (dist, dist)), 4);
    fw_check("tri", &tri(0, 0), &[("w031", 72.02, 102.98), ("w034", 182.09, 102.98), ("w049", 193.37, 114.26), ("w116", 250.01, 170.90)]);
    fw_check("tri_d", &tri(12, 0), &[("w034", 194.09, 102.98), ("w113", 262.01, 170.90)]);
    fw_check("tri_r90", &tri(0, 5_400_000), &[("w034", 292.03, 102.98), ("w045", 282.05, 114.26), ("w118", 214.13, 182.30)]);
    // A shape the product does not draw (a wps triangle, as lo_import__tdf143219_ContourWrap_rotate) keeps the text all the same.
    let triangle = fw_shape(100.0, (120, 120), ("wrapTight", "bothSides", Some(FW_LOWER_LEFT)), 0, 0, (0, 0)).replace(r#"prst="rect""#, r#"prst="triangle""#);
    fw_check("tri/triangle", &fw_package(&triangle, 4), &[("w031", 72.02, 102.98), ("w034", 182.09, 102.98), ("w116", 250.01, 170.90)]);
}

/// The frame of the cases of header_frame_cases.py (complex0's header): 3 in × 1 in at least, 2881 twips from the page's left
/// edge, 1.5 pt below the top of its place in the flow, 187 twips from text.
const HF_FRAME: &str = r#"w:w="4320" w:h="1440" w:hSpace="187" w:wrap="auto" w:vAnchor="text" w:hAnchor="page" w:x="2881" w:y="30""#;

/// header_frame_cases.py's `text`: `prefix` and `words` words from `start` of its word list.
fn hf_text(prefix: &str, words: usize, start: usize) -> String {
    const WORDS: [&str; 20] = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa", "lambda", "mu", "nu", "xi", "omicron", "pi", "rho", "sigma", "tau", "upsilon"];
    let mut out = prefix.to_string();
    for k in 0..words {
        out.push(' ');
        out.push_str(WORDS[(start + k) % WORDS.len()]);
    }
    out
}

/// The package of header_frame_cases.py's `write`: Letter, 1 in top and bottom and 1.25 in side margins, Arial 12, the header
/// `HT` (bold 14 pt), the framed paragraph `FR` (8 pt, 0.25 in left indent), `HP` and `HE` with the frame `header` (or none),
/// the footer `FN 7` or `FR` framed by `footer` over `FE`, the body `B01`–`B60`, after a 3-row table when `table` gives the size
/// of its top and bottom borders (eighths of a point, 0: none).
fn header_frame_doc(header: Option<&str>, footer: Option<&str>, table: Option<u32>, compat: Option<u32>) -> Vec<u8> {
    use crate::composer_clip_tests::{package_with_parts, word_content_type, Part};
    let para = |text: &str, rpr: &str, ppr: &str| {
        let ppr = if ppr.is_empty() { String::new() } else { format!("<w:pPr>{ppr}</w:pPr>") };
        let run = if text.is_empty() { String::new() } else { format!(r#"<w:r><w:rPr>{rpr}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#) };
        format!("<w:p>{ppr}{run}</w:p>")
    };
    let small = r#"<w:sz w:val="16"/><w:szCs w:val="16"/>"#;
    let framed = |attrs: &str, text: &str| para(text, small, &format!(r#"<w:framePr {attrs}/><w:ind w:left="360"/><w:rPr>{small}</w:rPr>"#));
    let mut parts = Vec::new();
    let mut refs = String::new();
    if let Some(frame) = header {
        let xml = [para("HT title of the header", r#"<w:b/><w:sz w:val="28"/><w:szCs w:val="28"/>"#, ""), framed(frame, &hf_text("FR", 34, 0)), para(&hf_text("HP", 14, 3), "", ""), para("HE end of the header", "", "")].concat();
        parts.push(Part { name: "word/header1.xml", content_type: word_content_type("header"), rel_type: "header", rel_id: "rIdH", xml: format!("{XML_HEAD}<w:hdr {NS5}>{xml}</w:hdr>") });
        refs.push_str(r#"<w:headerReference w:type="default" r:id="rIdH"/>"#);
    }
    if let Some(frame) = footer {
        let text = if frame.contains("xAlign") { "FN 7".to_string() } else { hf_text("FR", 34, 0) };
        let xml = [framed(frame, &text), para("FE end of the footer", "", "")].concat();
        parts.push(Part { name: "word/footer1.xml", content_type: word_content_type("footer"), rel_type: "footer", rel_id: "rIdF", xml: format!("{XML_HEAD}<w:ftr {NS5}>{xml}</w:ftr>") });
        refs.push_str(r#"<w:footerReference w:type="default" r:id="rIdF"/>"#);
    }
    let mut body = String::new();
    if let Some(size) = table {
        let borders = if size == 0 { String::new() } else { format!(r#"<w:tblBorders><w:top w:val="single" w:sz="{size}"/><w:bottom w:val="single" w:sz="{size}"/></w:tblBorders>"#) };
        let cell = |text: &str| format!(r#"<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr>{}</w:tc>"#, para(text, "", ""));
        let rows: String = (1..4).map(|r| format!("<w:tr>{}{}</w:tr>", cell(&format!("T{r}A cell")), cell(&format!("T{r}B cell")))).collect();
        body.push_str(&format!(
            r#"<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/>{borders}</w:tblPr><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>{rows}</w:tbl>"#
        ));
    }
    for k in 1..61 {
        body.push_str(&para(&hf_text(&format!("B{k:02}"), 4, k % 7), "", ""));
    }
    let sect = format!(
        r#"<w:sectPr>{refs}<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1800" w:bottom="1440" w:left="1800" w:header="720" w:footer="720" w:gutter="0"/><w:cols w:space="720"/></w:sectPr>"#
    );
    let document = format!("{XML_HEAD}<w:document {NS5}><w:body>{body}{sect}</w:body></w:document>");
    package_with_parts(&package_compat("", "Arial", 12, "", compat), &document, &parts, None)
}

/// header_frame_cases.py (Word 16, docs/office/word-layout-model.md §4.20, record 374): a framed paragraph of a header leaves
/// the header's flow and stands in its frame; the body starts below the header's flow, not below the frame, and its lines go
/// beside the frame. Before mode 15 the header's own text does not wrap around the frame, and the body leaves a side empty
/// unless it is wider than 72 pt (`c12_x3427`: 72 pt empty; `c12_x3467`: 74 pt used). Word's x and baseline (pt).
#[test]
fn word_16_header_frame_leaves_the_flow_and_the_body_goes_beside_it() {
    let at = |x: &str| HF_FRAME.replace(r#"w:x="2881""#, &format!(r#"w:x="{x}""#));
    let cases: [(&str, Vec<u8>, Vec<(&str, usize, f64, f64)>); 5] = [
        ("c12", header_frame_doc(Some(HF_FRAME), None, None, None), vec![("HT", 1, 90.02, 49.08), ("FR alpha", 1, 162.02, 61.08), ("kappa lambda", 1, 162.02, 70.32), ("HP delta", 1, 90.02, 63.36), ("HE end of", 1, 90.02, 77.18), ("B01 beta gamma delta", 1, 369.43, 90.98), ("epsilon", 1, 369.43, 104.78), ("B02", 1, 369.43, 118.58), ("B03", 1, 90.02, 146.18)]),
        ("c14", header_frame_doc(Some(HF_FRAME), None, None, Some(14)), vec![("HE end of", 1, 90.02, 77.18), ("B01 beta gamma delta", 1, 369.43, 90.98), ("B03", 1, 90.02, 146.18)]),
        ("c12_x3600", header_frame_doc(Some(&at("3600")), None, None, None), vec![("FR alpha", 1, 198.05, 61.08), ("B01 beta", 1, 90.02, 90.98), ("gamma delta epsilon", 1, 405.46, 90.98), ("B05", 1, 90.02, 146.18)]),
        ("c12_x3427", header_frame_doc(Some(&at("3427")), None, None, None), vec![("B01 beta", 1, 396.67, 90.98)]),
        ("c12_x3467", header_frame_doc(Some(&at("3467")), None, None, None), vec![("B01 beta", 1, 90.02, 90.98), ("gamma", 1, 398.71, 90.98)]),
    ];
    let mut failures = Vec::new();
    for (id, bytes, expected) in cases {
        let Some(scene) = product_scene(&bytes) else { return };
        failures.extend(column_balance_differences(id, &scene, &expected));
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// header_frame_cases.py `tbl12_nob`, `tbl12_b24`: a table under a header frame does not go beside it; its first row starts
/// below the frame, and a top border goes below it too (`tbl12_b24`: 3 pt lower, as at the top of a page). Word's baselines
/// (pt); x is not compared: Word draws these cells' text 0.5 pt right of the product (`tbl12_noframe` too).
#[test]
fn word_16_table_starts_below_a_header_frame() {
    let cases: [(&str, Vec<u8>, Vec<(&str, f64)>); 2] = [
        ("tbl12_nob", header_frame_doc(Some(HF_FRAME), None, Some(0), None), vec![("HE end of", 77.18), ("T1A", 136.94), ("T1B", 136.94), ("T2A", 150.74), ("B01", 178.34)]),
        ("tbl15_nob", header_frame_doc(Some(HF_FRAME), None, Some(0), Some(15)), vec![("T1A", 136.94), ("T2A", 150.74)]),
    ];
    let mut failures = Vec::new();
    for (id, bytes, expected) in cases {
        let Some(scene) = product_scene(&bytes) else { return };
        for (prefix, word_y) in expected {
            let found = scene.pages[0].primitives.iter().find_map(|p| match p {
                Primitive::Text { text, origin, .. } if text.starts_with(prefix) => Some(origin.y as f64 / EMU_PER_PT as f64),
                _ => None,
            });
            if !found.is_some_and(|y| (y - word_y).abs() <= 0.35) {
                failures.push(format!("{id} {prefix}: {found:?} (Word {word_y})"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// header_frame_cases.py `page`, `margin`, `foot`, `foot_tall`: a frame stands `y` below the page's top (`vAnchor="page"`) or the
/// top margin (`margin`); a footer's page-number frame without `w` is as wide as its indent and text and centred in the margins;
/// a footer frame that would run past the page ends at its bottom. Word's x and baseline (pt).
#[test]
fn word_16_text_frames_stand_where_their_anchor_puts_them() {
    let page = HF_FRAME.replace(r#"w:vAnchor="text""#, r#"w:vAnchor="page""#).replace(r#"w:y="30""#, r#"w:y="2160""#);
    let margin = HF_FRAME.replace(r#"w:vAnchor="text""#, r#"w:vAnchor="margin""#);
    let number = r#"w:wrap="around" w:vAnchor="text" w:hAnchor="margin" w:xAlign="center" w:y="1""#;
    let cases: [(&str, Vec<u8>, Vec<(&str, usize, f64, f64)>); 4] = [
        ("page", header_frame_doc(Some(&page), None, None, Some(15)), vec![("FR alpha", 1, 162.02, 115.46), ("HP delta", 1, 90.02, 63.36), ("HE end of", 1, 90.02, 77.18), ("B01 beta gamma delta", 1, 90.02, 90.98)]),
        ("margin", header_frame_doc(Some(&margin), None, None, Some(15)), vec![("FR alpha", 1, 162.02, 81.02), ("HP delta", 1, 90.02, 63.36)]),
        ("foot", header_frame_doc(None, Some(number), None, Some(15)), vec![("FN 7", 1, 306.43, 749.88), ("FE end", 1, 90.02, 753.6), ("B01", 1, 90.02, 83.3)]),
        ("foot_tall", header_frame_doc(None, Some(HF_FRAME), None, Some(15)), vec![("FR alpha", 1, 162.02, 727.68), ("B46", 1, 90.02, 704.4)]),
    ];
    let mut failures = Vec::new();
    for (id, bytes, expected) in cases {
        let Some(scene) = product_scene(&bytes) else { return };
        failures.extend(column_balance_differences(id, &scene, &expected));
    }
    assert!(failures.is_empty(), "{failures:#?}");
}


/// The package of header_picture_cases.py's `write` (record 375): Letter, 1 in top and bottom and 1.25 in side margins, Arial 12,
/// compatibility mode 15, the body `B01`–`B60`, and a 72 × 36 pt picture (a 1 × 1 PNG) in the header (`footer` false) or the footer:
/// inline after `HT before ` (or alone in a centred paragraph when `centred`), or anchored by `anchor` (the `wp:positionH` and
/// `wp:positionV` elements, `behindDoc` and the wrap element) after `HT anchor here `. The other part holds one line of text.
fn header_picture_doc(footer: bool, centred: bool, anchor: Option<(&str, &str, u8, &str)>) -> Vec<u8> {
    use crate::composer_clip_tests::{package_with_parts, word_content_type, Part};
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\rIDATx\x9cc\x00\x01\x00\x00\x05\x00\x01\r\n-\xb4\x00\x00\x00\x00IEND\xaeB`\x82";
    let (cx, cy) = (72 * EMU_PER_PT, 36 * EMU_PER_PT);
    let run = |text: &str| format!(r#"<w:r><w:t xml:space="preserve">{text}</w:t></w:r>"#);
    let graphic = format!(
        r#"<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="0" name="logo.png"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic>"#
    );
    let (letter, which) = if footer { ("F", "footer") } else { ("H", "header") };
    let content = match anchor {
        None if centred => format!(
            r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:docPr id="1" name="Picture 1"/><wp:cNvGraphicFramePr/>{graphic}</wp:inline></w:drawing></w:r></w:p>"#
        ),
        None => format!(
            r#"<w:p>{}<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:docPr id="1" name="Picture 1"/><wp:cNvGraphicFramePr/>{graphic}</wp:inline></w:drawing></w:r>{}</w:p>"#,
            run(&format!("{letter}T before ")),
            run(" after")
        ),
        Some((horizontal, vertical, behind, wrap)) => format!(
            r#"<w:p>{}<w:r><w:drawing><wp:anchor distT="0" distB="0" distL="114300" distR="114300" simplePos="0" relativeHeight="251659264" behindDoc="{behind}" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/>{horizontal}{vertical}<wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/>{wrap}<wp:docPr id="2" name="Picture 2"/><wp:cNvGraphicFramePr/>{graphic}</wp:anchor></w:drawing></w:r>{}</w:p>"#,
            run(&format!("{letter}T anchor here ")),
            run(" after")
        ),
    };
    let content = format!("{content}<w:p>{}</w:p>", run(&format!("{letter}E end of the {which}")));
    let plain = |letter: &str, which: &str| format!("<w:p>{}</w:p>", run(&format!("{letter}T plain {which} text")));
    let (header, footer_xml) = if footer { (plain("H", "header"), content) } else { (content, plain("F", "footer")) };
    let parts = [
        Part { name: "word/header1.xml", content_type: word_content_type("header"), rel_type: "header", rel_id: "rIdH", xml: format!("{XML_HEAD}<w:hdr {NS5}>{header}</w:hdr>") },
        Part { name: "word/footer1.xml", content_type: word_content_type("footer"), rel_type: "footer", rel_id: "rIdF", xml: format!("{XML_HEAD}<w:ftr {NS5}>{footer_xml}</w:ftr>") },
    ];
    let mut body = String::new();
    for k in 1..61 {
        body.push_str(&format!("<w:p>{}</w:p>", run(&hf_text(&format!("B{k:02}"), 9, k))));
    }
    let sect = r#"<w:sectPr><w:headerReference w:type="default" r:id="rIdH"/><w:footerReference w:type="default" r:id="rIdF"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1800" w:bottom="1440" w:left="1800" w:header="720" w:footer="720" w:gutter="0"/><w:cols w:space="720"/></w:sectPr>"#;
    let document = format!("{XML_HEAD}<w:document {NS5}><w:body>{body}{sect}</w:body></w:document>");
    let bytes = package_with_parts(&package_compat("", "Arial", 12, "", Some(15)), &document, &parts, None);
    let mut package = Package::open(&bytes).unwrap();
    let rels = format!(r#"{XML_HEAD}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rIdImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/></Relationships>"#);
    package.set_part("word/_rels/header1.xml.rels", rels.clone().into_bytes()).unwrap();
    package.set_part("word/_rels/footer1.xml.rels", rels.into_bytes()).unwrap();
    package.set_part("word/media/image1.png", PNG.to_vec()).unwrap();
    let types = String::from_utf8(package.part("[Content_Types].xml").unwrap().to_vec()).unwrap();
    if !types.contains(r#"Extension="png""#) {
        package.set_part("[Content_Types].xml", types.replace("</Types>", r#"<Default Extension="png" ContentType="image/png"/></Types>"#).into_bytes()).unwrap();
    }
    package.encode().unwrap()
}

/// A `wp:positionH` or `wp:positionV` (`name` H or V) from `from` by `value`: an offset in points or an alignment.
fn hp_axis(name: &str, from: &str, value: &str) -> String {
    let inner = match value.parse::<i64>() {
        Ok(points) => format!("<wp:posOffset>{}</wp:posOffset>", points * EMU_PER_PT),
        Err(_) => format!("<wp:align>{value}</wp:align>"),
    };
    format!(r#"<wp:position{name} relativeFrom="{from}">{inner}</wp:position{name}>"#)
}

/// The rectangle (x, top, right, bottom; pt) of each picture on the first page of `scene`, in drawing order.
fn first_page_pictures(scene: &RenderScene) -> Vec<[f64; 4]> {
    let pt = |v: i64| v as f64 / EMU_PER_PT as f64;
    scene.pages[0]
        .primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::Image { bounds, .. } => Some([pt(bounds.x), pt(bounds.y), pt(bounds.x + bounds.width), pt(bounds.y + bounds.height)]),
            _ => None,
        })
        .collect()
}

/// header_picture_cases.py (Word 16, docs/office/word-layout-model.md §4.21, record 375): a picture of a header or footer is drawn
/// where Word draws it. Inline, it stands on its line's baseline at the pen; anchored, it takes no width in its line and stands
/// from the page (`a_page`), the margins (`a_margin`: the body's top margin, not the header distance), the column, the top of its
/// line or paragraph (`a_para`, `ftr_a_para`), aligned (`a_align`, `a_center`), or in the band above or below the
/// margins (`a_center`, `ftr_a_bottom`). Word's picture rectangles from its PDF (x, top, right, bottom; pt).
#[test]
fn word_16_header_and_footer_pictures_stand_where_word_draws_them() {
    let anchored = |h: (&str, &str), v: (&str, &str)| Some((hp_axis("H", h.0, h.1), hp_axis("V", v.0, v.1)));
    let cases: Vec<(&str, bool, bool, Option<(String, String)>, [f64; 4])> = vec![
        ("inl", false, false, None, [146.69, 36.0, 218.69, 72.0]),
        ("inl_c", false, true, None, [270.0, 36.0, 342.0, 72.0]),
        ("ftr_inl", true, false, None, [145.35, 703.66, 217.35, 739.66]),
        ("a_page", false, false, anchored(("page", "72"), ("page", "18")), [72.0, 18.0, 144.0, 54.0]),
        ("a_margin", false, false, anchored(("margin", "36"), ("margin", "12")), [126.0, 84.0, 198.0, 120.0]),
        ("a_para", false, false, anchored(("column", "0"), ("paragraph", "6")), [90.0, 42.0, 162.0, 78.0]),
        ("a_align", false, false, anchored(("margin", "right"), ("page", "top")), [450.0, 0.0, 522.0, 36.0]),
        ("a_center", false, false, anchored(("page", "center"), ("topMargin", "center")), [270.0, 18.0, 342.0, 54.0]),
        ("ftr_a_para", true, false, anchored(("column", "0"), ("paragraph", "3")), [90.0, 731.4, 162.0, 767.4]),
        ("ftr_a_page", true, false, anchored(("page", "400"), ("page", "740")), [400.0, 740.0, 472.0, 776.0]),
        ("ftr_a_bottom", true, false, anchored(("margin", "center"), ("bottomMargin", "6")), [270.0, 726.0, 342.0, 762.0]),
    ];
    let mut failures = Vec::new();
    for (id, footer, centred, anchor, word) in cases {
        let bytes = header_picture_doc(footer, centred, anchor.as_ref().map(|(h, v)| (h.as_str(), v.as_str(), 0, "<wp:wrapNone/>")));
        let Some(scene) = product_scene(&bytes) else { return };
        let pictures = first_page_pictures(&scene);
        let close = pictures.len() == 1 && pictures[0].iter().zip(word).all(|(p, w)| (p - w).abs() <= 0.35);
        if !close {
            failures.push(format!("{id}: {pictures:.2?} (Word {word:?})"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// header_picture_cases.py `inl`, `a_page`, `a_front`, `a_behind`, `a_square`, `a_tb`, `a_square_para`: an inline header picture
/// makes its line as tall as itself; an anchored one leaves the header's height alone; body text is drawn over a header picture,
/// behind the text (`behindDoc`) or not; and the body wraps around one with a square or top and bottom wrap. Word's x and baseline
/// (pt).
#[test]
fn word_16_the_body_goes_over_and_around_header_pictures() {
    let wrapped = |v: (&str, &str), behind: u8, wrap: &str| {
        header_picture_doc(false, false, Some((&hp_axis("H", "margin", "0"), &hp_axis("V", v.0, v.1), behind, wrap)))
    };
    let square = r#"<wp:wrapSquare wrapText="bothSides"/>"#;
    let cases: [(&str, Vec<u8>, Vec<(&str, usize, f64, f64)>); 6] = [
        ("inl", header_picture_doc(false, false, None), vec![("HE end of", 1, 90.02, 85.82), ("B01 beta", 1, 90.02, 99.62)]),
        ("a_page", header_picture_doc(false, false, Some((&hp_axis("H", "page", "72"), &hp_axis("V", "page", "18"), 0, "<wp:wrapNone/>"))), vec![("HE end of", 1, 90.02, 61.08), ("B01 beta", 1, 90.02, 83.30)]),
        ("a_front", wrapped(("page", "80"), 0, "<wp:wrapNone/>"), vec![("B01 beta", 1, 90.02, 83.30), ("B03 delta", 1, 90.02, 110.90)]),
        ("a_square", wrapped(("page", "100"), 0, square), vec![("B02 gamma", 1, 90.02, 97.10), ("B03 delta", 1, 171.05, 110.90), ("B05 zeta", 1, 171.05, 138.50)]),
        ("a_tb", wrapped(("page", "100"), 0, "<wp:wrapTopAndBottom/>"), vec![("B02 gamma", 1, 90.02, 97.10), ("B03 delta", 1, 90.02, 147.26)]),
        ("a_square_para", wrapped(("paragraph", "40"), 0, square), vec![("B01 beta", 1, 171.05, 83.30), ("B03 delta", 1, 171.05, 110.90), ("B04 epsilon", 1, 90.02, 124.70)]),
    ];
    let mut failures = Vec::new();
    for (id, bytes, expected) in cases {
        let Some(scene) = product_scene(&bytes) else { return };
        failures.extend(column_balance_differences(id, &scene, &expected));
        // The header goes under the body: its picture comes before the body's first line in drawing order.
        let primitives = &scene.pages[0].primitives;
        let picture = primitives.iter().position(|p| matches!(p, Primitive::Image { .. }));
        let body = primitives.iter().position(|p| matches!(p, Primitive::Text { text, .. } if text.starts_with("B01")));
        if !matches!((picture, body), (Some(p), Some(b)) if p < b) {
            failures.push(format!("{id}: picture at {picture:?}, body text at {body:?}"));
        }
    }
    let behind = wrapped(("page", "80"), 1, "<wp:wrapNone/>");
    if let Some(scene) = product_scene(&behind) {
        let pictures = first_page_pictures(&scene);
        if !(pictures.len() == 1 && pictures[0].iter().zip([90.0, 80.0, 162.0, 116.0]).all(|(p, w): (&f64, f64)| (p - w).abs() <= 0.35)) {
            failures.push(format!("a_behind: {pictures:?}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The package of vml_cases.py's `write` (record 376): Letter, 1 in top and bottom and 1.25 in side margins, Arial 12, compatibility
/// mode 15, the header `HT object here ` `object` ` after` over `HE` (or `HT plain header text` when `in_body`), the body `B01`–`B60`
/// with `object` after `B01 before ` when `in_body`. `object` is a run (`vml_picture_run`); its picture is a 1 × 1 PNG.
fn vml_doc(in_body: bool, object: &str) -> Vec<u8> {
    vml_spaced_doc(if in_body { "body" } else { "header" }, object, None)
}

/// [`vml_doc`] with `object` in the header, after `B01 before ` (`body`) or as the whole of `B02` (`alone`); with `line`, the
/// body is Calibri 11 with 8 pt after and a `line` (240ths) multiple, as vml_cases.py's `m_*` cases.
fn vml_spaced_doc(place: &str, object: &str, line: Option<u32>) -> Vec<u8> {
    let in_body = place != "header";
    use crate::composer_clip_tests::{package_with_parts, word_content_type, Part};
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\rIDATx\x9cc\x00\x01\x00\x00\x05\x00\x01\r\n-\xb4\x00\x00\x00\x00IEND\xaeB`\x82";
    let run = |text: &str| format!(r#"<w:r><w:t xml:space="preserve">{text}</w:t></w:r>"#);
    let header = if in_body {
        format!("<w:p>{}</w:p>", run("HT plain header text"))
    } else {
        format!("<w:p>{}{object}{}</w:p><w:p>{}</w:p>", run("HT object here "), run(" after"), run("HE end of the header"))
    };
    let parts = [Part { name: "word/header1.xml", content_type: word_content_type("header"), rel_type: "header", rel_id: "rIdH", xml: format!("{XML_HEAD}<w:hdr {NS5} xmlns:w10=\"urn:schemas-microsoft-com:office:word\">{header}</w:hdr>") }];
    let mut body = String::new();
    for k in 1..61 {
        let text = hf_text(&format!("B{k:02}"), 9, k);
        let ppr = line.map_or(String::new(), |line| format!(r#"<w:pPr><w:spacing w:after="160" w:line="{line}" w:lineRule="auto"/></w:pPr>"#));
        if k == 1 && place == "body" {
            body.push_str(&format!("<w:p>{ppr}{}{object}{}</w:p>", run("B01 before "), run(&format!(" after{}", &text[3..]))));
        } else if k == 2 && place == "alone" {
            body.push_str(&format!("<w:p>{ppr}{object}</w:p>"));
        } else {
            body.push_str(&format!("<w:p>{ppr}{}</w:p>", run(&text)));
        }
    }
    let sect = r#"<w:sectPr><w:headerReference w:type="default" r:id="rIdH"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1800" w:bottom="1440" w:left="1800" w:header="720" w:footer="720" w:gutter="0"/><w:cols w:space="720"/></w:sectPr>"#;
    let document = format!("{XML_HEAD}<w:document {NS5} xmlns:w10=\"urn:schemas-microsoft-com:office:word\"><w:body>{body}{sect}</w:body></w:document>");
    let (font, size) = if line.is_some() { ("Calibri", 11) } else { ("Arial", 12) };
    let bytes = package_with_parts(&package_compat("", font, size, "", Some(15)), &document, &parts, None);
    let mut package = Package::open(&bytes).unwrap();
    let image = r#"<Relationship Id="rIdImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>"#;
    package.set_part("word/_rels/header1.xml.rels", format!(r#"{XML_HEAD}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{image}</Relationships>"#).into_bytes()).unwrap();
    let rels = String::from_utf8(package.part("word/_rels/document.xml.rels").unwrap().to_vec()).unwrap();
    package.set_part("word/_rels/document.xml.rels", rels.replace("</Relationships>", &format!("{image}</Relationships>")).into_bytes()).unwrap();
    package.set_part("word/media/image1.png", PNG.to_vec()).unwrap();
    let types = String::from_utf8(package.part("[Content_Types].xml").unwrap().to_vec()).unwrap();
    if !types.contains(r#"Extension="png""#) {
        package.set_part("[Content_Types].xml", types.replace("</Types>", r#"<Default Extension="png" ContentType="image/png"/></Types>"#).into_bytes()).unwrap();
    }
    package.encode().unwrap()
}

/// vml_cases.py's `picture`: a `w:pict` run with Word's picture shape type and a `v:shape` of `style` showing the picture, with
/// `imagedata` attributes and `wrap` (a `w10:wrap`) added.
fn vml_picture_run(style: &str, imagedata: &str, wrap: &str) -> String {
    format!(
        r##"<w:r><w:pict><v:shapetype id="_x0000_t75" coordsize="21600,21600" o:spt="75" o:preferrelative="t" path="m@4@5l@4@11@9@11@9@5xe" filled="f" stroked="f"/><v:shape id="_x0000_s1025" type="#_x0000_t75" style="{style}"><v:imagedata r:id="rIdImg" o:title="logo"{imagedata}/>{wrap}</v:shape></w:pict></w:r>"##
    )
}

/// vml_cases.py (Word 16, docs/office/word-layout-model.md §4.22, record 376): a VML picture (`v:imagedata`) is drawn where Word
/// draws it. In the line (`inl_body`, `inl_hdr`) it stands on the baseline at the pen and makes its line as tall as itself; placed
/// with `position:absolute` it takes no width in its line and stands from the page or the margins (`mso-position-*-relative`), by
/// default from the column and the paragraph (`abs_default`), or aligned (`abs_center`); Word's watermark picture is centred in the
/// margins (`pic_wm`). Word's picture rectangles (x, top, right, bottom; pt) and lines (x, baseline; pt).
#[test]
fn word_16_vml_pictures_stand_where_word_draws_them() {
    let abs = |x: i64, y: i64, relative: &str| format!("position:absolute;margin-left:{x}pt;margin-top:{y}pt;width:72pt;height:36pt;z-index:251659264;{relative}");
    let page = "mso-position-horizontal-relative:page;mso-position-vertical-relative:page";
    let margin = "mso-position-horizontal-relative:margin;mso-position-vertical-relative:margin";
    let center = "position:absolute;margin-left:0;margin-top:0;width:72pt;height:36pt;z-index:251659264;mso-position-horizontal:center;mso-position-horizontal-relative:page;mso-position-vertical:top;mso-position-vertical-relative:page";
    let watermark = "position:absolute;margin-left:0;margin-top:0;width:216pt;height:108pt;z-index:-251657216;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin";
    let washout = r#" gain="19661f" blacklevel="22938f""#;
    let cases: Vec<(&str, bool, String, [f64; 4], Vec<(&str, usize, f64, f64)>)> = vec![
        ("inl_body", true, vml_picture_run("width:72pt;height:36pt", "", ""), [152.05, 72.0, 224.05, 108.0], vec![("B01 before", 1, 90.02, 108.02), ("B02", 1, 90.02, 135.62)]),
        ("inl_hdr", false, vml_picture_run("width:72pt;height:36pt", "", ""), [172.1, 36.0, 244.1, 72.0], vec![("HE end of", 1, 90.02, 85.82), ("B01", 1, 90.02, 99.62)]),
        ("abs_page", false, vml_picture_run(&abs(72, 18, page), "", ""), [72.0, 18.0, 144.0, 54.0], vec![("HE end of", 1, 90.02, 61.08), ("B01", 1, 90.02, 83.30)]),
        ("abs_margin", false, vml_picture_run(&abs(36, 12, margin), "", ""), [126.0, 84.0, 198.0, 120.0], vec![]),
        ("abs_default", false, vml_picture_run(&abs(36, 6, ""), "", ""), [126.0, 42.0, 198.0, 78.0], vec![]),
        ("abs_center", false, vml_picture_run(center, "", ""), [270.0, 0.0, 342.0, 36.0], vec![]),
        ("pic_wm", false, vml_picture_run(watermark, washout, ""), [198.0, 342.0, 414.0, 450.0], vec![("B01", 1, 90.02, 83.30)]),
    ];
    let mut failures = Vec::new();
    for (id, in_body, object, word, lines) in cases {
        let Some(scene) = product_scene(&vml_doc(in_body, &object)) else { return };
        let pictures = first_page_pictures(&scene);
        if !(pictures.len() == 1 && pictures[0].iter().zip(word).all(|(p, w)| (p - w).abs() <= 0.35)) {
            failures.push(format!("{id}: {pictures:.2?} (Word {word:?})"));
        }
        failures.extend(column_balance_differences(id, &scene, &lines));
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// vml_cases.py `abs_body_none`, `abs_body_square`, `abs_body_behind`, `pic_wm`: a VML picture placed in the body takes no width
/// in its line (`B01 before  after` stays one line); body text goes around it only with `w10:wrap type="square"`, 9 pt from its
/// sides; with a negative `z-index` it is drawn under the text; Word's watermark washout draws the picture at 0.196 of its colour
/// (a red picture is (255, 205, 205)). Word's x and baseline (pt).
#[test]
fn word_16_body_text_goes_around_and_over_vml_pictures() {
    let style = |z: i64| format!("position:absolute;margin-left:0;margin-top:100pt;width:72pt;height:36pt;z-index:{z};mso-position-horizontal-relative:margin;mso-position-vertical-relative:page");
    let cases: [(&str, String, Vec<(&str, usize, f64, f64)>); 3] = [
        ("abs_body_none", vml_picture_run(&style(251659264), "", ""), vec![("B02", 1, 90.02, 97.10), ("B03", 1, 90.02, 110.90), ("B05", 1, 90.02, 138.50)]),
        ("abs_body_square", vml_picture_run(&style(251659264), "", r#"<w10:wrap type="square"/>"#), vec![("B02", 1, 90.02, 97.10), ("B03", 1, 171.05, 110.90), ("B05", 1, 171.05, 138.50)]),
        ("abs_body_behind", vml_picture_run(&style(-251659264), "", ""), vec![("B03", 1, 90.02, 110.90)]),
    ];
    let mut failures = Vec::new();
    for (id, object, lines) in cases {
        let Some(scene) = product_scene(&vml_doc(true, &object)) else { return };
        failures.extend(column_balance_differences(id, &scene, &lines));
        let primitives = &scene.pages[0].primitives;
        let picture = primitives.iter().position(|p| matches!(p, Primitive::Image { .. }));
        let body = primitives.iter().position(|p| matches!(p, Primitive::Text { text, .. } if text.starts_with("B02")));
        let pictures = first_page_pictures(&scene);
        if !(pictures.len() == 1 && pictures[0].iter().zip([90.0, 100.0, 162.0, 136.0]).all(|(p, w): (&f64, f64)| (p - w).abs() <= 0.35)) {
            failures.push(format!("{id}: {pictures:.2?}"));
        }
        let under = matches!((picture, body), (Some(p), Some(b)) if p < b);
        if under != (id == "abs_body_behind") {
            failures.push(format!("{id}: picture at {picture:?}, body text at {body:?}"));
        }
    }
    let washout = r#" gain="19661f" blacklevel="22938f""#;
    if let Some(scene) = product_scene(&vml_doc(false, &vml_picture_run("position:absolute;width:216pt;height:108pt;z-index:-251657216;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin", washout, ""))) {
        let opacity = scene.pages[0].primitives.iter().find_map(|p| match p {
            Primitive::Image { style, .. } => Some(style.as_ref().and_then(|s| s.opacity_milli)),
            _ => None,
        });
        if opacity != Some(Some(196)) {
            failures.push(format!("pic_wm opacity {opacity:?}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// vml_cases.py `m_*` (Word 16, record 376, word-layout-model.md §4.22): under a multiple line spacing a line of a picture alone
/// is the picture and, below it, the multiple's extra over the text's line, without the text's descent (`m_alone_*`); a picture
/// with text keeps the descent too (`m_text_*`). Word does the same for a DrawingML picture (`m_dml_*`); a DrawingML picture
/// alone in its paragraph is a picture block here, which takes no paragraph spacing (left open, record 376), so only its line
/// with text is checked. Calibri 11, 8 pt after; a 74.1 × 48.9 pt picture. Word's picture tops and baselines (pt).
#[test]
fn word_16_a_picture_alone_under_a_multiple_has_the_multiples_extra_below_it() {
    let vml = vml_picture_run("width:74.1pt;height:48.9pt", "", "");
    let dml = format!(
        r#"<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="941070" cy="621030"/><wp:docPr id="1" name="Picture 1"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="0" name="image1.png"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="941070" cy="621030"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
    );
    // A floating picture in the same paragraph (`m_anchor_259`) leaves the line a picture alone.
    let anchored = vml_picture_run("position:absolute;margin-left:300pt;margin-top:600pt;width:72pt;height:36pt;z-index:251659264;mso-position-horizontal-relative:page;mso-position-vertical-relative:page", "", "") + &vml;
    let cases: [(&str, &str, &str, u32, f64, Vec<(&str, usize, f64, f64)>); 9] = [
        ("m_alone_240", "alone", &vml, 240, 93.5, vec![("B03", 1, 90.0, 160.82), ("B04", 1, 90.0, 182.18)]),
        ("m_alone_259", "alone", &vml, 259, 94.45, vec![("B03", 1, 90.0, 162.86), ("B04", 1, 90.0, 185.42)]),
        ("m_alone_360", "alone", &vml, 360, 100.2, vec![("B03", 1, 90.0, 174.26), ("B04", 1, 90.0, 202.34)]),
        ("m_alone_480", "alone", &vml, 480, 106.8, vec![("B03", 1, 90.0, 187.58), ("B04", 1, 90.0, 222.5)]),
        ("m_text_259", "body", &vml, 259, 72.0, vec![("B01 before", 1, 90.0, 120.86), ("B02", 1, 90.0, 143.42)]),
        ("m_text_360", "body", &vml, 360, 72.0, vec![("B01 before", 1, 90.0, 120.98), ("B02", 1, 90.0, 149.18)]),
        ("m_text_480", "body", &vml, 480, 72.0, vec![("B01 before", 1, 90.0, 120.86), ("B02", 1, 90.0, 155.78)]),
        ("m_dml_text_259", "body", &dml, 259, 72.0, vec![("B01 before", 1, 90.0, 120.86), ("B02", 1, 90.0, 143.42)]),
        ("m_anchor_259", "alone", &anchored, 259, 94.3, vec![("B03", 1, 90.0, 162.86), ("B04", 1, 90.0, 185.42)]),
    ];
    let mut failures = Vec::new();
    for (id, place, object, line, top, lines) in cases {
        let Some(scene) = product_scene(&vml_spaced_doc(place, object, Some(line))) else { return };
        let pictures = first_page_pictures(&scene);
        if !(pictures.len() == 1 + usize::from(id == "m_anchor_259") && pictures.iter().any(|p| (p[1] - top).abs() <= 0.35)) {
            failures.push(format!("{id}: {pictures:.2?} (Word top {top})"));
        }
        failures.extend(column_balance_differences(id, &scene, &lines));
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The package of picture_block_cases.py's `write` (record 378): Letter, 1 in top and bottom and 1.25 in side margins, Calibri 11
/// with Word 2013's Normal (8 pt after, 1.08 lines) in the document defaults, compatibility mode 15, the body `B01`–`B60` with
/// paragraph `at` replaced by `<w:p><w:pPr>{ppr}</w:pPr>{picture}</w:p>` (`keep` adds `w:keepNext`), or by a one-cell table
/// holding it (`cell`). The picture is a 1 × 1 PNG.
fn picture_block_doc(ppr: &str, picture: &str, at: usize, keep: bool, cell: bool) -> Vec<u8> {
    use crate::composer_clip_tests::package_with_parts;
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\rIDATx\x9cc\x00\x01\x00\x00\x05\x00\x01\r\n-\xb4\x00\x00\x00\x00IEND\xaeB`\x82";
    let run = |text: &str| format!(r#"<w:r><w:t xml:space="preserve">{text}</w:t></w:r>"#);
    let keep = if keep { "<w:keepNext/>" } else { "" };
    let paragraph = format!("<w:p><w:pPr>{keep}{ppr}</w:pPr>{picture}</w:p>");
    let mut body = String::new();
    for k in 1..61 {
        if k != at {
            body.push_str(&format!("<w:p>{}</w:p>", run(&hf_text(&format!("B{k:02}"), 9, k))));
        } else if cell {
            let side = |name: &str| format!(r#"<w:{name} w:val="single" w:sz="4" w:space="0" w:color="000000"/>"#);
            body.push_str(&format!(
                r#"<w:tbl><w:tblPr><w:tblW w:w="3000" w:type="dxa"/><w:tblBorders>{}{}{}{}</w:tblBorders><w:tblLayout w:type="fixed"/><w:tblCellMar><w:left w:w="108" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar><w:tblLook w:val="0000"/></w:tblPr><w:tblGrid><w:gridCol w:w="3000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr>{paragraph}</w:tc></w:tr></w:tbl>"#,
                side("top"), side("left"), side("bottom"), side("right")
            ));
        } else {
            body.push_str(&paragraph);
        }
    }
    let sect = r#"<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1800" w:bottom="1440" w:left="1800" w:header="720" w:footer="720" w:gutter="0"/><w:cols w:space="720"/></w:sectPr>"#;
    let document = format!("{XML_HEAD}<w:document {NS5}><w:body>{body}{sect}</w:body></w:document>");
    let bytes = package_with_parts(&package_compat("", "Calibri", 11, "", Some(15)), &document, &[], None);
    let mut package = Package::open(&bytes).unwrap();
    let styles = format!(
        r#"{XML_HEAD}<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Calibri" w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="en-US"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    package.set_part("word/styles.xml", styles.into_bytes()).unwrap();
    let image = r#"<Relationship Id="rIdImg" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/>"#;
    let rels = String::from_utf8(package.part("word/_rels/document.xml.rels").unwrap().to_vec()).unwrap();
    package.set_part("word/_rels/document.xml.rels", rels.replace("</Relationships>", &format!("{image}</Relationships>")).into_bytes()).unwrap();
    package.set_part("word/media/image1.png", PNG.to_vec()).unwrap();
    let types = String::from_utf8(package.part("[Content_Types].xml").unwrap().to_vec()).unwrap();
    if !types.contains(r#"Extension="png""#) {
        package.set_part("[Content_Types].xml", types.replace("</Types>", r#"<Default Extension="png" ContentType="image/png"/></Types>"#).into_bytes()).unwrap();
    }
    package.encode().unwrap()
}

/// picture_block_cases.py's `drawing`: a DrawingML inline picture run of `width` × `height` pt with `wp:effectExtent` `effect` (EMU).
fn picture_block_run(width: f64, height: f64, effect: i64) -> String {
    let (cx, cy) = ((width * 12700.0).round() as i64, (height * 12700.0).round() as i64);
    format!(
        r#"<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="{effect}" t="{effect}" r="{effect}" b="{effect}"/><wp:docPr id="1" name="Picture 1"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="0" name="image1.png"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
    )
}

/// picture_block_cases.py (Word 16, docs/office/word-layout-model.md §4.23, record 378): a paragraph holding one picture and
/// nothing else is laid out as Word lays out the paragraph: its space before (against the paragraph above's space after, the
/// larger of the two) and after, the multiple's extra below the picture without a descent (record 376), an exact line that keeps
/// its height with the picture over it, an at-least line with its extra above the picture, its indents and alignment, the effect
/// extent around the picture, its spacing in a table cell, a picture wider than the column, and its keep with the next paragraph.
/// Word's picture (page, x, top) and lines (prefix, page, x, baseline; pt).
#[test]
fn word_16_a_picture_paragraph_is_laid_out_as_word_lays_out_the_paragraph() {
    let pic = picture_block_run(74.1, 48.9, 0);
    let b03 = |y: f64, b04: f64| vec![("B03", 1, 90.02, y), ("B04", 1, 90.02, b04)];
    let cases: Vec<(&str, &str, String, usize, bool, bool, (usize, f64, f64), Vec<(&str, usize, f64, f64)>)> = vec![
        ("base", "", pic.clone(), 2, false, false, (1, 90.0, 94.49), b03(162.86, 185.42)),
        ("before12", r#"<w:spacing w:before="240"/>"#, pic.clone(), 2, false, false, (1, 90.0, 98.49), b03(166.94, 189.38)),
        ("single0", r#"<w:spacing w:after="0" w:line="240" w:lineRule="auto"/>"#, pic.clone(), 2, false, false, (1, 90.0, 94.49), b03(153.86, 176.30)),
        ("m150", r#"<w:spacing w:line="360" w:lineRule="auto"/>"#, pic.clone(), 2, false, false, (1, 90.0, 94.49), b03(168.62, 191.06)),
        ("exact20", r#"<w:spacing w:line="400" w:lineRule="exact"/>"#, pic.clone(), 2, false, false, (1, 90.0, 61.59), b03(132.98, 155.42)),
        ("atleast20", r#"<w:spacing w:line="400" w:lineRule="atLeast"/>"#, pic.clone(), 2, false, false, (1, 90.0, 94.49), b03(161.90, 184.34)),
        ("atleast72", r#"<w:spacing w:line="1440" w:lineRule="atLeast"/>"#, pic.clone(), 2, false, false, (1, 90.0, 117.59), b03(184.94, 207.50)),
        ("ind_left", r#"<w:ind w:left="720"/>"#, pic.clone(), 2, false, false, (1, 126.0, 94.49), b03(162.86, 185.42)),
        ("ind_first", r#"<w:ind w:firstLine="720"/>"#, pic.clone(), 2, false, false, (1, 126.0, 94.49), b03(162.86, 185.42)),
        ("center", r#"<w:jc w:val="center"/>"#, pic.clone(), 2, false, false, (1, 268.95, 94.49), b03(162.86, 185.42)),
        ("right", r#"<w:ind w:right="720"/><w:jc w:val="right"/>"#, pic.clone(), 2, false, false, (1, 411.9, 94.49), b03(162.86, 185.42)),
        ("effect", "", picture_block_run(74.1, 48.9, 19050), 2, false, false, (1, 91.5, 95.99), b03(165.86, 188.42)),
        ("wide", "", picture_block_run(500.0, 50.0, 0), 2, false, false, (1, 90.0, 94.49), b03(164.06, 186.50)),
        ("cell", "", pic.clone(), 2, false, true, (1, 95.65, 94.99), b03(163.94, 186.38)),
        ("keep_off", "", picture_block_run(74.1, 90.0, 0), 25, false, false, (1, 90.0, 611.78), vec![("B24", 1, 90.02, 599.86), ("B26", 2, 90.02, 82.46)]),
        ("keep_on", "", picture_block_run(74.1, 90.0, 0), 25, true, false, (2, 90.0, 72.0), vec![("B24", 1, 90.02, 599.86), ("B26", 2, 90.02, 181.58)]),
    ];
    let pt = |v: i64| v as f64 / EMU_PER_PT as f64;
    let mut failures = Vec::new();
    for (id, ppr, picture, at, keep, cell, (page, x, top), lines) in cases {
        let Some(scene) = product_scene(&picture_block_doc(ppr, &picture, at, keep, cell)) else { return };
        let pictures: Vec<(usize, f64, f64)> = scene
            .pages
            .iter()
            .enumerate()
            .flat_map(|(n, p)| p.primitives.iter().filter_map(move |primitive| match primitive {
                Primitive::Image { bounds, .. } => Some((n + 1, pt(bounds.x), pt(bounds.y))),
                _ => None,
            }))
            .collect();
        if !(pictures.len() == 1 && pictures[0].0 == page && (pictures[0].1 - x).abs() <= 0.35 && (pictures[0].2 - top).abs() <= 0.35) {
            failures.push(format!("{id}: {pictures:.2?} (Word page {page}, {x}, {top})"));
        }
        failures.extend(column_balance_differences(id, &scene, &lines));
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// nested_cell_end_cases.py's paragraph: `text` (none: an empty paragraph) with `ppr` in its `w:pPr`.
fn ncell_para(text: &str, ppr: &str) -> String {
    let ppr = if ppr.is_empty() { String::new() } else { format!("<w:pPr>{ppr}</w:pPr>") };
    let run = if text.is_empty() { String::new() } else { format!(r#"<w:r><w:t xml:space="preserve">{text}</w:t></w:r>"#) };
    format!("<w:p>{ppr}{run}</w:p>")
}

/// nested_cell_end_cases.py's table: fixed columns `widths` (twips), single 0.5 pt borders (or the `TableGrid` style), the rows'
/// cells' content, and a row's `w:trPr`.
fn ncell_table(widths: &[u32], rows: &[(&str, Vec<String>)], style: bool) -> String {
    let side = |name: &str| format!(r#"<w:{name} w:val="single" w:sz="4" w:space="0" w:color="000000"/>"#);
    let borders = format!("<w:tblBorders>{}</w:tblBorders>", ["top", "left", "bottom", "right", "insideH", "insideV"].map(side).concat());
    let total: u32 = widths.iter().sum();
    let (style_ref, borders) = if style { (r#"<w:tblStyle w:val="TableGrid"/>"#, String::new()) } else { ("", borders) };
    let grid: String = widths.iter().map(|w| format!(r#"<w:gridCol w:w="{w}"/>"#)).collect();
    let body: String = rows
        .iter()
        .map(|(trpr, cells)| format!("<w:tr>{trpr}{}</w:tr>", widths.iter().zip(cells).map(|(w, c)| format!(r#"<w:tc><w:tcPr><w:tcW w:w="{w}" w:type="dxa"/></w:tcPr>{c}</w:tc>"#)).collect::<String>()))
        .collect();
    format!(r#"<w:tbl><w:tblPr>{style_ref}<w:tblW w:w="{total}" w:type="dxa"/>{borders}<w:tblLayout w:type="fixed"/><w:tblLook w:val="04A0"/></w:tblPr><w:tblGrid>{grid}</w:tblGrid>{body}</w:tbl>"#)
}

/// The package of nested_cell_end_cases.py's `write` (record 379): Letter, 1 in margins, Calibri 11 with single lines and no
/// spacing in the document defaults (`normal2013`: Word 2013's Normal, 8 pt after, 1.08 lines), compatibility mode `compat`, and
/// `body` (the body's blocks) and `header` (the header's, none for no header).
fn ncell_doc(body: &str, header: Option<&str>, compat: u32, normal2013: bool) -> Vec<u8> {
    use crate::composer_clip_tests::{package_with_parts, word_content_type, Part};
    let header_ref = if header.is_some() { r#"<w:headerReference w:type="default" r:id="rIdH"/>"# } else { "" };
    let sect = format!(r#"<w:sectPr>{header_ref}<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/><w:cols w:space="720"/></w:sectPr>"#);
    let document = format!("{XML_HEAD}<w:document {NS5}><w:body>{body}{sect}</w:body></w:document>");
    let parts: Vec<Part<'_>> = header
        .map(|xml| Part { name: "word/header1.xml", content_type: word_content_type("header"), rel_type: "header", rel_id: "rIdH", xml: format!("{XML_HEAD}<w:hdr {NS5}>{xml}</w:hdr>") })
        .into_iter()
        .collect();
    let bytes = package_with_parts(&package_compat("", "Calibri", 11, "", Some(compat)), &document, &parts, None);
    let mut package = Package::open(&bytes).unwrap();
    let spacing = if normal2013 { r#"<w:spacing w:after="160" w:line="259" w:lineRule="auto"/>"# } else { r#"<w:spacing w:after="0" w:line="240" w:lineRule="auto"/>"# };
    let side = |name: &str| format!(r#"<w:{name} w:val="single" w:sz="4" w:space="0" w:color="000000"/>"#);
    let grid_borders = ["top", "left", "bottom", "right", "insideH", "insideV"].map(side).concat();
    let styles = format!(
        r#"{XML_HEAD}<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Calibri" w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="en-US"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr>{spacing}</w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style><w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:tblPr><w:tblBorders>{grid_borders}</w:tblBorders><w:tblCellMar><w:left w:w="108" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style></w:styles>"#
    );
    package.set_part("word/styles.xml", styles.into_bytes()).unwrap();
    package.encode().unwrap()
}

/// nested_cell_end_cases.py's outer table: row 1 "A1" | `host` ("host" or none) + a nested 2 × 2 table (or none) + `tail`, row 2
/// "A2" | "B2"; `margin` gives the outer cells a 7.2 pt bottom margin.
fn ncell_outer(host: bool, nested: bool, tail: &[String], style: bool, margin: bool) -> String {
    let p = |text: &str| ncell_para(text, "");
    let inner = if nested { ncell_table(&[2000, 2000], &[("", vec![p("n00"), p("n01")]), ("", vec![p("n10"), p("n11")])], style) } else { String::new() };
    let host = if host { p("host") } else { String::new() };
    let table = ncell_table(&[2000, 5000], &[("", vec![p("A1"), format!("{host}{inner}{}", tail.concat())]), ("", vec![p("A2"), p("B2")])], style);
    if margin {
        table.replacen(r#"<w:tblLayout w:type="fixed"/>"#, r#"<w:tblLayout w:type="fixed"/><w:tblCellMar><w:bottom w:w="144" w:type="dxa"/></w:tblCellMar>"#, 1)
    } else {
        table
    }
}

/// nested_cell_end_cases.py (Word 16, docs/office/word-layout-model.md §4.24, record 379): the last paragraph of a table cell, right
/// after a nested table, that shows nothing (no text, a bookmark only) takes no room in compatibility modes 12, 14 and 15, in the
/// body and in a header: its space before and after, an exact line and a large mark do not count, and the row ends at the nested
/// table's bottom border and the cell's bottom margin. A character or a space there, an empty paragraph that is not the cell's last
/// or does not follow the table, and a body table's next empty paragraph (the document's last too) take their line. Word's page
/// and baseline (pt) of the lines after the table; the page count of the body table cases.
#[test]
fn word_16_a_cells_empty_last_paragraph_after_a_nested_table_takes_no_room() {
    let p = |text: &str, ppr: &str| ncell_para(text, ppr);
    let empty = || "<w:p/>".to_string();
    let base = |tail: Vec<String>| format!("{}{}{}{}", p("B01", ""), ncell_outer(true, true, &tail, false, false), p("B02", ""), p("B03", ""));
    let at_base = vec![("A2", 1, 138.62), ("B02", 1, 152.54)];
    let one_line = vec![("A2", 1, 152.06), ("B02", 1, 165.98)];
    let two_lines = vec![("A2", 1, 165.50), ("B02", 1, 179.42)];
    let doc = |body: String| ncell_doc(&body, None, 15, false);
    let mut cases: Vec<(&str, Vec<u8>, Vec<(&str, usize, f64)>)> = vec![
        ("base", doc(base(vec![empty()])), at_base.clone()),
        ("c14", ncell_doc(&base(vec![empty()]), None, 14, false), at_base.clone()),
        ("c12", ncell_doc(&base(vec![empty()]), None, 12, false), at_base.clone()),
        ("after12", doc(base(vec![p("", r#"<w:spacing w:after="240"/>"#)])), at_base.clone()),
        ("before12", doc(base(vec![p("", r#"<w:spacing w:before="240"/>"#)])), at_base.clone()),
        ("exact20", doc(base(vec![p("", r#"<w:spacing w:line="400" w:lineRule="exact"/>"#)])), at_base.clone()),
        ("mark20", doc(base(vec![p("", r#"<w:rPr><w:sz w:val="40"/><w:szCs w:val="40"/></w:rPr>"#)])), at_base.clone()),
        ("product", doc(base(vec![p("", r#"<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/><w:ind w:left="0" w:right="0"/><w:jc w:val="left"/>"#)])), at_base.clone()),
        ("bookmark", doc(base(vec![r#"<w:p><w:bookmarkStart w:id="0" w:name="_GoBack"/><w:bookmarkEnd w:id="0"/></w:p>"#.to_string()])), at_base.clone()),
        ("normal2013", ncell_doc(&base(vec![empty()]), None, 15, true), vec![("A2", 1, 174.98), ("B02", 1, 197.90)]),
        ("grid2013", ncell_doc(&format!("{}{}{}{}", p("B01", ""), ncell_outer(true, true, &[empty()], true, false), p("B02", ""), p("B03", "")), None, 15, true), vec![("A2", 1, 147.74), ("B02", 1, 161.66)]),
        ("first", doc(format!("{}{}{}", p("B01", ""), ncell_outer(false, true, &[empty()], false, false), p("B02", ""))), vec![("A2", 1, 125.18), ("B02", 1, 139.10)]),
        ("cell_margin", doc(format!("{}{}{}", p("B01", ""), ncell_outer(true, true, &[empty()], false, true), p("B02", ""))), vec![("A2", 1, 145.82), ("B02", 1, 166.94)]),
        ("char", doc(base(vec![p("x", "")])), vec![("x", 1, 138.14), ("A2", 1, 152.06), ("B02", 1, 165.98)]),
        ("space", doc(base(vec![p(" ", "")])), one_line.clone()),
        ("notlast_text", doc(base(vec![p("after nested", ""), p("more text", "")])), vec![("after", 1, 138.14), ("more", 1, 151.58), ("A2", 1, 165.50), ("B02", 1, 179.42)]),
        ("notlast_empty", doc(base(vec![empty(), p("more text", "")])), vec![("more", 1, 151.58), ("A2", 1, 165.50)]),
        ("two_empty", doc(base(vec![empty(), empty()])), two_lines.clone()),
        ("ctrl_no_nested", doc(format!("{}{}{}", p("B01", ""), ncell_outer(true, false, &[empty()], false, false), p("B02", ""))), vec![("A2", 1, 123.74), ("B02", 1, 137.66)]),
        ("body_mid", doc(format!("{}{}{}{}", p("B01", ""), ncell_table(&[7000], &[("", vec![p("T1", "")])], false), empty(), p("B03", ""))), vec![("B03", 1, 123.74)]),
    ];
    let header = format!("{}{}{}", p("H01", ""), ncell_outer(true, true, &[empty()], false, false), p("H02", ""));
    cases.push(("header", ncell_doc(&format!("{}{}", p("B01", ""), p("B02", "")), Some(&header), 15, false), vec![("A2", 1, 102.62), ("H02", 1, 116.54), ("B01", 1, 129.98)]));
    let pt = |v: i64| v as f64 / EMU_PER_PT as f64;
    let mut failures = Vec::new();
    for (id, bytes, lines) in cases {
        let Some(scene) = product_scene(&bytes) else { return };
        for (prefix, page, y) in lines {
            let found = scene.pages.iter().enumerate().find_map(|(n, pg)| {
                pg.primitives.iter().find_map(|primitive| match primitive {
                    Primitive::Text { text, origin, .. } if text.starts_with(prefix) => Some((n + 1, pt(origin.y))),
                    _ => None,
                })
            });
            if !matches!(found, Some((n, at)) if n == page && (at - y).abs() <= 0.35) {
                failures.push(format!("{id} {prefix}: {found:?} (Word page {page}, {y})"));
            }
        }
    }
    // A body table whose next block is the document's empty last paragraph: the paragraph takes its line, a new page when no room
    // is left (the row ends 3.96 pt above the bottom margin).
    for (id, height, pages) in [("body_fit", 12000, 1), ("body_over", 12600, 2)] {
        let row = format!(r#"<w:trPr><w:trHeight w:val="{height}" w:hRule="exact"/></w:trPr>"#);
        let body = format!("{}{}<w:p/>", p("B01", ""), ncell_table(&[7000], &[(row.as_str(), vec![p("T1", "")])], false));
        let Some(scene) = product_scene(&ncell_doc(&body, None, 15, false)) else { return };
        if scene.pages.len() != pages {
            failures.push(format!("{id}: {} pages (Word {pages})", scene.pages.len()));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// tracked_delete_cases.py's paragraph: `text` as plain runs or inside a tracked `kind` (`del`, `moveFrom`, `moveTo`), the mark's
/// revision `mark` in its `w:pPr/w:rPr`, and `ppr` before it.
fn tracked_para(text: &str, kind: Option<&str>, mark: Option<&str>, ppr: &str) -> String {
    const AUTH: &str = r#"w:author="A" w:date="2016-11-23T06:48:00Z""#;
    let mark = mark.map_or(String::new(), |kind| format!(r#"<w:rPr><w:{kind} w:id="901" {AUTH}/></w:rPr>"#));
    let ppr = if ppr.is_empty() && mark.is_empty() { String::new() } else { format!("<w:pPr>{ppr}{mark}</w:pPr>") };
    let runs = match (text, kind) {
        ("", _) => String::new(),
        (text, Some("del")) => format!(r#"<w:del w:id="902" {AUTH}><w:r><w:delText xml:space="preserve">{text}</w:delText></w:r></w:del>"#),
        (text, Some(kind)) => format!(r#"<w:{kind} w:id="903" {AUTH}><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:{kind}>"#),
        (text, None) => format!(r#"<w:r><w:t xml:space="preserve">{text}</w:t></w:r>"#),
    };
    format!("<w:p>{ppr}{runs}</w:p>")
}

/// tracked_delete_cases.py's table: two 3000-twip columns with borders, rows of `cells`, the rows `deleted` (`w:trPr/w:del`) with
/// their cells' text and marks deleted.
fn tracked_table(rows: &[[&str; 2]], deleted: &[usize]) -> String {
    let rows: Vec<(String, Vec<String>)> = rows
        .iter()
        .enumerate()
        .map(|(k, cells)| {
            let gone = deleted.contains(&k);
            let trpr = if gone { r#"<w:trPr><w:del w:id="904" w:author="A" w:date="2016-11-23T06:48:00Z"/></w:trPr>"#.to_string() } else { String::new() };
            (trpr, cells.iter().map(|text| if gone { tracked_para(text, Some("del"), Some("del"), "") } else { tracked_para(text, None, None, "") }).collect())
        })
        .collect();
    let rows: Vec<(&str, Vec<String>)> = rows.iter().map(|(trpr, cells)| (trpr.as_str(), cells.clone())).collect();
    ncell_table(&[3000, 3000], &rows, false)
}

/// tracked_delete_cases.py (Word 16, docs/office/word-layout-model.md §4.25, record 380): Word's PDF without markup (as the corpus
/// PDFs) leaves out what a tracked change deletes. A paragraph whose text and mark are deleted or moved away takes no room, its
/// spacing included; a deleted mark joins its paragraph to the next, which gives the joined paragraph its properties; deleted rows
/// take no room, and a table whose rows are all deleted is gone. A paragraph whose text alone is deleted keeps its empty line.
/// Word's x and baseline (pt) of the lines after the change.
#[test]
fn word_16_tracked_deletions_take_no_room_in_the_print_without_markup() {
    let p = |text: &str| tracked_para(text, None, None, "");
    let gone = |text: &str| tracked_para(text, Some("del"), Some("del"), "");
    let mark_del = |text: &str, ppr: &str| tracked_para(text, None, Some("del"), ppr);
    let centre = r#"<w:spacing w:before="240" w:after="480"/><w:jc w:val="center"/>"#;
    let moved_to = r#"<w:p><w:pPr><w:rPr><w:moveTo w:id="905" w:author="A" w:date="2016-11-23T06:48:00Z"/></w:rPr></w:pPr><w:moveToRangeStart w:id="1" w:author="A" w:date="2016-11-23T06:48:00Z" w:name="move1"/><w:moveTo w:id="906" w:author="A" w:date="2016-11-23T06:48:00Z"><w:r><w:t>M moved paragraph</w:t></w:r></w:moveTo><w:moveToRangeEnd w:id="1"/></w:p>"#;
    let moved_from = r#"<w:p><w:pPr><w:rPr><w:moveFrom w:id="907" w:author="A" w:date="2016-11-23T06:48:00Z"/></w:rPr></w:pPr><w:moveFromRangeStart w:id="2" w:author="A" w:date="2016-11-23T06:48:00Z" w:name="move1"/><w:moveFrom w:id="908" w:author="A" w:date="2016-11-23T06:48:00Z"><w:r><w:t>M moved paragraph</w:t></w:r></w:moveFrom><w:moveFromRangeEnd w:id="2"/></w:p>"#;
    let cell_join = ncell_table(&[3000, 3000], &[("", vec![format!("{}{}", mark_del("C1 first", ""), p("C1 second")), p("C2")])], false);
    let cases: Vec<(&str, String, bool, Vec<(&str, f64, f64)>)> = vec![
        ("base", [p("B02"), p("B03"), p("B04")].concat(), false, vec![("B03", 72.0, 109.34), ("B04", 72.0, 122.78), ("B05", 72.0, 136.10)]),
        ("para_del", [p("B02"), gone("X deleted text"), p("B03"), p("B04")].concat(), false, vec![("B03", 72.0, 109.34), ("B04", 72.0, 122.78)]),
        ("mark_del", [p("B02"), mark_del("J1 first part", ""), p("J2 second part"), p("B04")].concat(), false, vec![("J1", 72.0, 109.34), ("B04", 72.0, 122.78)]),
        ("mark_del_props", [p("B02"), mark_del("J1 first part", centre), p("J2 second part"), p("B04")].concat(), false, vec![("J1", 72.0, 109.34), ("B04", 72.0, 122.78)]),
        ("mark_del_props_next", [p("B02"), mark_del("J1 first part", ""), tracked_para("J2 second part", None, None, centre), p("B04")].concat(), false, vec![("J1", 248.7, 121.34), ("B04", 72.0, 158.78)]),
        ("empty_del", [p("B02"), mark_del("", ""), p("B03"), p("B04")].concat(), false, vec![("B03", 72.0, 109.34), ("B04", 72.0, 122.78)]),
        ("text_del_only", [p("B02"), tracked_para("X deleted text", Some("del"), None, ""), p("B03"), p("B04")].concat(), false, vec![("B03", 72.0, 122.78), ("B04", 72.0, 136.10)]),
        ("move", [p("B02"), moved_to.to_string(), p("B03"), moved_from.to_string(), p("B04")].concat(), false, vec![("M moved", 72.0, 109.34), ("B03", 72.0, 122.78), ("B04", 72.0, 136.10)]),
        ("del_before_table", [p("B02"), gone("X deleted text"), tracked_table(&[["T1", "T2"]], &[]), p("B04")].concat(), false, vec![("T1", 77.7, 109.82), ("B04", 72.0, 123.74)]),
        ("rows_del_all", [p("B02"), tracked_table(&[["R1a", "R1b"], ["R2a", "R2b"]], &[0, 1]), mark_del("", ""), p("B04")].concat(), false, vec![("B04", 72.0, 109.34), ("B05", 72.0, 122.78)]),
        ("row_del_mid", [p("B02"), tracked_table(&[["R1a", "R1b"], ["R2a", "R2b"], ["R3a", "R3b"]], &[1]), p("B04")].concat(), false, vec![("R1a", 77.7, 109.82), ("R3a", 77.7, 123.74), ("B04", 72.0, 137.66)]),
        ("cell_mark_del", [p("B02"), cell_join, p("B04")].concat(), false, vec![("C1 first", 77.7, 109.82), ("B04", 72.0, 123.74)]),
        ("two_marks_del", [p("B02"), mark_del("K1", ""), mark_del("K2", ""), p("K3"), p("B04")].concat(), false, vec![("K1", 72.0, 109.34), ("B04", 72.0, 122.78)]),
        ("normal2013_para_del", [p("B02"), gone("X deleted text"), p("B03"), p("B04")].concat(), true, vec![("B03", 72.0, 127.46), ("B04", 72.0, 149.90)]),
    ];
    let pt = |v: i64| v as f64 / EMU_PER_PT as f64;
    let mut failures = Vec::new();
    for (id, blocks, normal2013, lines) in cases {
        let body = format!("{}{blocks}{}{}", p("B01"), p("B05"), p("B06"));
        let Some(scene) = product_scene(&ncell_doc(&body, None, 15, normal2013)) else { return };
        for (prefix, x, y) in lines {
            let found = scene.pages[0].primitives.iter().find_map(|primitive| match primitive {
                Primitive::Text { text, origin, .. } if text.starts_with(prefix) => Some((pt(origin.x), pt(origin.y))),
                _ => None,
            });
            if !matches!(found, Some((at_x, at_y)) if (at_x - x).abs() <= 0.35 && (at_y - y).abs() <= 0.35) {
                failures.push(format!("{id} {prefix}: {found:?} (Word {x}, {y})"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// inline_shape_cases.py's run with a `wps` shape of `w` x `h` pt in its line: its fill (`None`: `a:noFill`), its outline (width pt,
/// colour), the paragraphs of its text box, its geometry, its `wp:effectExtent` top and bottom (pt) and its autofit element.
fn inline_shape(w: f64, h: f64, fill: Option<&str>, line: Option<(f64, &str)>, text: &[&str], geom: &str, effect: (f64, f64), fit: &str) -> String {
    let emu = |pt: f64| (pt * 12700.0).round() as i64;
    let (cx, cy) = (emu(w), emu(h));
    let fill = fill.map_or("<a:noFill/>".to_string(), |rgb| format!(r#"<a:solidFill><a:srgbClr val="{rgb}"/></a:solidFill>"#));
    let line = line.map_or("<a:ln><a:noFill/></a:ln>".to_string(), |(width, rgb)| format!(r#"<a:ln w="{}"><a:solidFill><a:srgbClr val="{rgb}"/></a:solidFill></a:ln>"#, emu(width)));
    let txbx = if text.is_empty() {
        String::new()
    } else {
        let paragraphs: String = text.iter().map(|t| format!(r#"<w:p><w:r><w:t xml:space="preserve">{t}</w:t></w:r></w:p>"#)).collect();
        format!("<wps:txbx><w:txbxContent>{paragraphs}</w:txbxContent></wps:txbx>")
    };
    format!(
        r#"<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="{}" r="0" b="{}"/><wp:docPr id="7" name="Shape 7"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="{geom}"><a:avLst/></a:prstGeom>{fill}{line}</wps:spPr>{txbx}<wps:bodyPr rot="0" vert="horz" wrap="square" lIns="91440" tIns="45720" rIns="91440" bIns="45720" anchor="t"><a:{fit}/></wps:bodyPr></wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#,
        emu(effect.0),
        emu(effect.1)
    )
}

/// inline_shape_cases.py (Word 16, docs/office/word-layout-model.md §4.26, record 381): a `wps` shape or text box in a text line
/// takes the room of its extent as a picture does (its bottom on the baseline, its effect extent added, an exact line keeping its
/// height, a table row holding it), whatever its outline, geometry or text; a text box with `a:spAutoFit` takes the height of its
/// text. A rectangle is drawn in that box, its text at the insets. Word's baselines and drawn boxes (pt).
#[test]
fn word_16_a_shape_in_a_text_line_takes_its_extent_as_a_picture_does() {
    let p = |text: &str| ncell_para(text, "");
    let para = |runs: &str, ppr: &str| if ppr.is_empty() { format!("<w:p>{runs}</w:p>") } else { format!("<w:p><w:pPr>{ppr}</w:pPr>{runs}</w:p>") };
    let text = |t: &str| format!(r#"<w:r><w:t xml:space="preserve">{t}</w:t></w:r>"#);
    let red = |w: f64, h: f64| inline_shape(w, h, Some("FF0000"), None, &[], "rect", (0.0, 0.0), "noAutofit");
    let four = ["Line one", "Line two", "Line three", "Line four"];
    let alternate = format!(
        r#"<w:r><mc:AlternateContent><mc:Choice Requires="wps">{}</mc:Choice><mc:Fallback><w:pict><v:rect style="width:200pt;height:100pt" fillcolor="red" stroked="f"/></w:pict></mc:Fallback></mc:AlternateContent></w:r>"#,
        red(200.0, 100.0).trim_start_matches("<w:r>").trim_end_matches("</w:r>")
    );
    let cell = ncell_table(&[4500, 4500], &[("", vec![para(&red(200.0, 100.0), ""), p("C2")])], false);
    let exact = r#"<w:spacing w:line="240" w:lineRule="exact"/>"#;
    type Case = (&'static str, String, Vec<(&'static str, f64, f64)>, Option<(&'static str, [f64; 4])>);
    let cases: Vec<Case> = vec![
        ("rect", para(&red(200.0, 100.0), ""), vec![("B03", 72.0, 195.86)], Some(("#FF0000", [72.0, 85.43, 272.0, 185.43]))),
        ("rect_line", para(&inline_shape(200.0, 100.0, Some("FF0000"), Some((6.0, "000000")), &[], "rect", (0.0, 0.0), "noAutofit"), ""), vec![("B03", 72.0, 195.86)], Some(("#FF0000", [72.0, 85.43, 272.0, 185.43]))),
        ("rect_effect", para(&inline_shape(200.0, 100.0, Some("FF0000"), None, &[], "rect", (6.0, 9.0), "noAutofit"), ""), vec![("B03", 72.0, 210.86)], Some(("#FF0000", [72.0, 91.43, 272.0, 191.43]))),
        ("rect_text", para(&[text("AA "), red(200.0, 100.0), text(" BB")].concat(), ""), vec![("AA", 72.0, 185.42), ("B03", 72.0, 198.86)], Some(("#FF0000", [87.22, 85.43, 287.22, 185.43]))),
        ("rect_small", para(&[text("AA "), red(40.0, 6.0), text(" BB")].concat(), ""), vec![("AA", 72.0, 95.90), ("B03", 72.0, 109.34)], Some(("#FF0000", [87.22, 89.9, 127.22, 95.9]))),
        ("textbox", para(&inline_shape(200.0, 100.0, Some("FFFF00"), None, &["Boxed one", "Boxed two"], "rect", (0.0, 0.0), "noAutofit"), ""), vec![("Boxed one", 79.2, 99.50), ("Boxed two", 79.2, 112.94), ("B03", 72.0, 195.86)], Some(("#FFFF00", [72.0, 85.43, 272.0, 185.43]))),
        ("textbox_over", para(&inline_shape(200.0, 30.0, Some("FFFF00"), None, &four, "rect", (0.0, 0.0), "noAutofit"), ""), vec![("Line one", 79.2, 99.50), ("B03", 72.0, 125.90)], Some(("#FFFF00", [72.0, 85.43, 272.0, 115.43]))),
        ("autofit", para(&inline_shape(200.0, 30.0, Some("FFFF00"), None, &four, "rect", (0.0, 0.0), "spAutoFit"), ""), vec![("Line four", 79.2, 139.82), ("B03", 72.0, 156.74)], Some(("#FFFF00", [72.0, 85.43, 272.0, 146.33]))),
        ("nofill", para(&inline_shape(200.0, 100.0, None, None, &[], "rect", (0.0, 0.0), "noAutofit"), ""), vec![("B03", 72.0, 195.86)], None),
        ("ellipse", para(&inline_shape(200.0, 100.0, Some("FF0000"), None, &[], "ellipse", (0.0, 0.0), "noAutofit"), ""), vec![("B03", 72.0, 195.86)], None),
        ("alternate", para(&alternate, ""), vec![("B03", 72.0, 195.86)], Some(("#FF0000", [72.0, 85.43, 272.0, 185.43]))),
        ("rect_exact", para(&red(200.0, 100.0), exact), vec![("B03", 72.0, 107.90)], Some(("#FF0000", [72.0, -4.97, 272.0, 95.03]))),
        ("rect_cell", cell, vec![("C2", 302.7, 96.38), ("B03", 72.0, 196.82)], Some(("#FF0000", [77.65, 85.93, 277.65, 185.93]))),
        ("rect_center", para(&red(200.0, 100.0), r#"<w:jc w:val="center"/>"#), vec![("B03", 72.0, 195.86)], Some(("#FF0000", [206.0, 85.43, 406.0, 185.43]))),
        ("rect_spacing", para(&red(200.0, 100.0), r#"<w:spacing w:before="240" w:after="480"/>"#), vec![("B03", 72.0, 231.89)], Some(("#FF0000", [72.0, 97.43, 272.0, 197.43]))),
    ];
    let pt = |v: i64| v as f64 / EMU_PER_PT as f64;
    let near = |a: f64, b: f64| (a - b).abs() <= 0.35;
    let mut failures = Vec::new();
    for (id, blocks, lines, shape) in cases {
        let body = format!("{}{blocks}{}{}", p("B01"), p("B03"), p("B04"));
        let Some(scene) = product_scene(&ncell_doc(&body, None, 15, false)) else { return };
        let primitives = &scene.pages[0].primitives;
        for (prefix, x, y) in lines {
            let found = primitives.iter().find_map(|primitive| match primitive {
                Primitive::Text { text, origin, .. } if text.starts_with(prefix) => Some((pt(origin.x), pt(origin.y))),
                _ => None,
            });
            if !matches!(found, Some((at_x, at_y)) if near(at_x, x) && near(at_y, y)) {
                failures.push(format!("{id} {prefix}: {found:?} (Word {x}, {y})"));
            }
        }
        if let Some((fill, [x0, y0, x1, y1])) = shape {
            let found = primitives.iter().find_map(|primitive| match primitive {
                Primitive::Shape { bounds, style, .. } if style.fill == fill => Some([pt(bounds.x), pt(bounds.y), pt(bounds.x + bounds.width), pt(bounds.y + bounds.height)]),
                _ => None,
            });
            if !matches!(found, Some(b) if near(b[0], x0) && near(b[1], y0) && near(b[2], x1) && near(b[3], y1)) {
                failures.push(format!("{id} shape: {found:?} (Word {x0}, {y0}, {x1}, {y1})"));
            }
        }
        if primitives.iter().any(|primitive| matches!(primitive, Primitive::Image { asset, .. } if asset.mime == crate::drawing::SHAPE_MIME)) {
            failures.push(format!("{id}: the stand-in picture is left on the page"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// contextual_spacing_cases.py's document: Letter, 1 in margins, Calibri 11, single lines with no spacing (`n13`: Word 2013's 8 pt
/// after and 1.08 lines), compatibility mode 15, `body`; styles S and T (12 pt before, 24 pt after, `w:contextualSpacing`), U (the
/// same without it), SL (1 line before, 2 after, with it), SD (based on S), List Paragraph (with it) and a two-level numbering.
fn cs_doc(body: &str, n13: bool) -> Vec<u8> {
    use crate::composer_clip_tests::{package_with_parts, word_content_type, Part};
    let sect = r#"<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/><w:cols w:space="720"/></w:sectPr>"#;
    let document = format!("{XML_HEAD}<w:document {NS5}><w:body>{body}{sect}</w:body></w:document>");
    let levels: String = (0..2)
        .map(|k| format!(r#"<w:lvl w:ilvl="{k}"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%{}."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{}" w:hanging="360"/></w:pPr></w:lvl>"#, k + 1, 720 * (k + 1)))
        .collect();
    let numbering = format!(r#"{XML_HEAD}<w:numbering {W}><w:abstractNum w:abstractNumId="0">{levels}</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#);
    let parts = vec![Part { name: "word/numbering.xml", content_type: word_content_type("numbering"), rel_type: "numbering", rel_id: "rIdN", xml: numbering }];
    let bytes = package_with_parts(&package_compat("", "Calibri", 11, "", Some(15)), &document, &parts, None);
    let mut package = Package::open(&bytes).unwrap();
    let spacing = if n13 { r#"<w:spacing w:after="160" w:line="259" w:lineRule="auto"/>"# } else { r#"<w:spacing w:after="0" w:line="240" w:lineRule="auto"/>"# };
    let style = |id: &str, ppr: &str, based: &str| format!(r#"<w:style w:type="paragraph" w:styleId="{id}"><w:name w:val="{id}"/><w:basedOn w:val="{based}"/><w:pPr>{ppr}</w:pPr></w:style>"#);
    let (sp, cs) = (r#"<w:spacing w:before="240" w:after="480"/>"#, "<w:contextualSpacing/>");
    let styles = [
        format!(r#"{XML_HEAD}<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Calibri" w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="en-US"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr>{spacing}</w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>"#),
        style("S", &format!("{sp}{cs}"), "Normal"),
        style("T", &format!("{sp}{cs}"), "Normal"),
        style("U", sp, "Normal"),
        style("SL", &format!(r#"<w:spacing w:beforeLines="100" w:afterLines="200"/>{cs}"#), "Normal"),
        style("SD", "", "S"),
        style("ListParagraph", &format!(r#"<w:ind w:left="720"/>{cs}"#), "Normal"),
        r#"<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style></w:styles>"#.to_string(),
    ]
    .concat();
    package.set_part("word/styles.xml", styles.into_bytes()).unwrap();
    package.encode().unwrap()
}

/// contextual_spacing_cases.py (Word 16, docs/office/word-layout-model.md §4.27, record 390): between two paragraphs of one style,
/// a paragraph with `w:contextualSpacing` lays no space after and the next one with it no space before; the space between is
/// `(c1 ? 0 : after1) + (c2 ? 0 : max(0, before2 - after1))`. Another style, a table between them or a cell's edge keeps the
/// spacing; the spacing in lines is dropped too. Word's baselines (pt; `p2` on page 2).
#[test]
fn word_16_contextual_spacing_drops_the_space_between_paragraphs_of_one_style() {
    let p = |text: &str, style: Option<&str>, ppr: &str| {
        let pstyle = style.map_or(String::new(), |s| format!(r#"<w:pStyle w:val="{s}"/>"#));
        let inner = format!("{pstyle}{ppr}");
        let ppr = if inner.is_empty() { inner } else { format!("<w:pPr>{inner}</w:pPr>") };
        let run = if text.is_empty() { String::new() } else { format!(r#"<w:r><w:t xml:space="preserve">{text}</w:t></w:r>"#) };
        format!("<w:p>{ppr}{run}</w:p>")
    };
    let s = |text: &str| p(text, Some("S"), "");
    let sp = |before: u32, after: u32, on: bool| format!(r#"<w:spacing w:before="{before}" w:after="{after}"/>{}"#, if on { "" } else { r#"<w:contextualSpacing w:val="0"/>"# });
    let li = |text: &str, level: u32| p(text, Some("ListParagraph"), &format!(r#"<w:numPr><w:ilvl w:val="{level}"/><w:numId w:val="1"/></w:numPr>"#));
    let table = |cells: &[Vec<String>]| {
        let side = |name: &str| format!(r#"<w:{name} w:val="single" w:sz="4" w:space="0" w:color="000000"/>"#);
        let borders = ["top", "left", "bottom", "right", "insideH", "insideV"].map(side).concat();
        let tcs: String = cells.iter().map(|blocks| format!(r#"<w:tc><w:tcPr><w:tcW w:w="4500" w:type="dxa"/></w:tcPr>{}</w:tc>"#, blocks.concat())).collect();
        let grid = r#"<w:gridCol w:w="4500"/>"#.repeat(cells.len());
        format!(r#"<w:tbl><w:tblPr><w:tblW w:w="0" w:type="auto"/><w:tblBorders>{borders}</w:tblBorders><w:tblLayout w:type="fixed"/></w:tblPr><w:tblGrid>{grid}</w:tblGrid><w:tr>{tcs}</w:tr></w:tbl>"#)
    };
    let normal = |text: &str| p(text, None, "");
    type Case = (&'static str, Vec<String>, bool, Vec<(&'static str, u32, f64)>);
    let cases: Vec<Case> = vec![
        ("none", vec![p("U1", Some("U"), ""), p("U2", Some("U"), "")], false, vec![("U1", 1, 107.90), ("U2", 1, 145.34), ("B09", 1, 182.78)]),
        ("same", vec![s("S1"), s("S2"), s("S3")], false, vec![("S1", 1, 107.90), ("S2", 1, 121.34), ("S3", 1, 134.78), ("B09", 1, 172.10)]),
        ("diff", vec![s("S1"), p("T1", Some("T"), ""), s("S2")], false, vec![("T1", 1, 145.34), ("S2", 1, 182.78)]),
        ("second_off", vec![s("S1"), p("S2", Some("S"), r#"<w:contextualSpacing w:val="0"/>"#)], false, vec![("S2", 1, 121.34), ("B09", 1, 158.78)]),
        ("first_off", vec![p("S1", Some("S"), r#"<w:contextualSpacing w:val="0"/>"#), s("S2")], false, vec![("S2", 1, 145.34)]),
        ("unequal", vec![p("S1", Some("S"), &sp(0, 120, true)), p("S2", Some("S"), &sp(360, 0, true)), p("U1", Some("U"), &sp(120, 0, true))], false, vec![("S1", 1, 95.90), ("S2", 1, 109.34), ("U1", 1, 128.78)]),
        ("table_between", vec![s("S1"), table(&[vec![normal("C1")]]), s("S2")], false, vec![("C1", 1, 145.82), ("S2", 1, 171.74)]),
        ("cell", vec![table(&[vec![s("S1"), s("S2"), s("S3")], vec![normal("C2")]])], false, vec![("S1", 1, 108.38), ("S2", 1, 121.82), ("S3", 1, 135.26), ("B09", 1, 173.18)]),
        ("lines", vec![p("L1", Some("SL"), ""), p("L2", Some("SL"), ""), p("U1", Some("U"), "")], false, vec![("L1", 1, 107.90), ("L2", 1, 121.34), ("U1", 1, 158.78)]),
        ("n13_list", vec![normal("N1"), li("I1", 0), li("I2", 0), li("I3", 1), li("I4", 0), normal("N2")], true, vec![("I1", 1, 127.46), ("I2", 1, 141.98), ("I3", 1, 156.38), ("I4", 1, 170.90), ("N2", 1, 193.46)]),
        ("empty_same", vec![s("S1"), p("", Some("S"), ""), s("S2")], false, vec![("S2", 1, 134.78)]),
        ("direct_normal", vec![p("N1", None, r#"<w:spacing w:after="480"/><w:contextualSpacing/>"#), p("N2", None, r#"<w:spacing w:before="240"/><w:contextualSpacing/>"#), p("N3", None, r#"<w:spacing w:before="240"/>"#)], false, vec![("N2", 1, 109.34), ("N3", 1, 134.78)]),
        ("based_on", vec![s("S1"), p("D1", Some("SD"), ""), s("S2")], false, vec![("D1", 1, 145.34), ("S2", 1, 182.78)]),
        ("page_break", vec![s("S1"), p("S2", Some("S"), "<w:pageBreakBefore/>")], false, vec![("S2", 2, 82.46), ("B09", 2, 119.90)]),
        ("off_small_on_large", vec![p("S1", Some("S"), &sp(0, 120, false)), p("S2", Some("S"), &sp(360, 0, true))], false, vec![("S2", 1, 115.34)]),
        ("on_small_off_large", vec![p("S1", Some("S"), &sp(0, 120, true)), p("S2", Some("S"), &sp(360, 0, false))], false, vec![("S2", 1, 121.34)]),
        ("on_equal_off", vec![p("S1", Some("S"), &sp(0, 240, true)), p("S2", Some("S"), &sp(240, 0, false))], false, vec![("S2", 1, 109.34)]),
        ("off_equal_on", vec![p("S1", Some("S"), &sp(0, 240, false)), p("S2", Some("S"), &sp(240, 0, true))], false, vec![("S2", 1, 121.34)]),
        ("r3_on_9_off_30", vec![p("S1", Some("S"), &sp(0, 180, true)), p("S2", Some("S"), &sp(600, 0, false))], false, vec![("S2", 1, 130.34)]),
        ("r3_three", vec![p("S1", Some("S"), &sp(0, 120, false)), p("S2", Some("S"), &sp(480, 120, true)), p("S3", Some("S"), &sp(360, 0, false))], false, vec![("S2", 1, 115.34), ("S3", 1, 140.78)]),
        ("r3_cell", vec![table(&[vec![p("S1", Some("S"), &sp(0, 120, true)), p("S2", Some("S"), &sp(360, 0, false))], vec![normal("C2")]])], false, vec![("S2", 1, 121.82)]),
    ];
    let pt = |v: i64| v as f64 / EMU_PER_PT as f64;
    let mut failures = Vec::new();
    for (id, blocks, n13, lines) in cases {
        let body = format!("{}{}{}", normal("B01"), blocks.concat(), normal("B09"));
        let Some(scene) = product_scene(&cs_doc(&body, n13)) else { return };
        for (prefix, page, y) in lines {
            let found = scene.pages.get(page as usize - 1).and_then(|pg| {
                pg.primitives.iter().find_map(|primitive| match primitive {
                    Primitive::Text { text, origin, .. } if text.starts_with(prefix) => Some(pt(origin.y)),
                    _ => None,
                })
            });
            if !matches!(found, Some(at) if (at - y).abs() <= 0.35) {
                failures.push(format!("{id} {prefix}: p{page} {found:?} (Word {y})"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// strict_textbox_cases.py's paragraph anchoring oxmlsdk__Strict01's "Text Box 2": a yellow text box of 185.9 × 110.6 pt with a
/// 0.75 pt black line and `a:spAutoFit`, centred on the column (or `pos_h`), 14.4 pt below its paragraph, `wrapSquare bothSides`,
/// distT/distB 3.6 and distL/distR 9 pt, `effect` its effectExtent (left, top, right, bottom; EMU), and its `wp14:sizeRelH` and
/// `wp14:sizeRelV` (reference, thousandths of a percent).
fn strict_box(fit: &str, rel_w: Option<(&str, i64)>, rel_h: Option<(&str, i64)>, effect: [i64; 4], pos_h: &str) -> String {
    const WP14: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing";
    let [l, t, r, b] = effect;
    let rel_w = rel_w.map_or(String::new(), |(from, share)| format!(r#"<wp14:sizeRelH xmlns:wp14="{WP14}" relativeFrom="{from}"><wp14:pctWidth>{share}</wp14:pctWidth></wp14:sizeRelH>"#));
    let rel_h = rel_h.map_or(String::new(), |(from, share)| format!(r#"<wp14:sizeRelV xmlns:wp14="{WP14}" relativeFrom="{from}"><wp14:pctHeight>{share}</wp14:pctHeight></wp14:sizeRelV>"#));
    format!(
        r#"<w:p><w:r><w:drawing><wp:anchor distT="45720" distB="45720" distL="114300" distR="114300" simplePos="0" relativeHeight="251659264" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column">{pos_h}</wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>182880</wp:posOffset></wp:positionV><wp:extent cx="2360930" cy="1404620"/><wp:effectExtent l="{l}" t="{t}" r="{r}" b="{b}"/><wp:wrapSquare wrapText="bothSides"/><wp:docPr id="31" name="Text Box 31"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr bwMode="auto"><a:xfrm><a:off x="0" y="0"/><a:ext cx="2360930" cy="1404620"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="FFFF00"/></a:solidFill><a:ln w="9525"><a:solidFill><a:srgbClr val="000000"/></a:solidFill><a:miter lim="800000"/></a:ln></wps:spPr><wps:txbx><w:txbxContent><w:p><w:r><w:t>Here is a text box.</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr rot="0" vert="horz" wrap="square" lIns="91440" tIns="45720" rIns="91440" bIns="45720" anchor="t" anchorCtr="0"><a:{fit}/></wps:bodyPr></wps:wsp></a:graphicData></a:graphic>{rel_w}{rel_h}</wp:anchor></w:drawing></w:r></w:p>"#
    )
}

/// strict_textbox_cases.py's paragraph with an inline picture of `w` × `h` pt (`rIdImg1`, [`sc_with_png21`]).
fn strict_picture(w: f64, h: f64) -> String {
    let (cx, cy) = ((w * 12700.0).round() as i64, (h * 12700.0).round() as i64);
    format!(
        r#"<w:p><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:docPr id="32" name="Picture 32"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="32" name="p.png"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg1"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#
    )
}

/// `bytes` as Word 16 saves them as Strict (`SaveAs2` FileFormat 24; strict_textbox_cases.py `*_strict`): the Strict namespaces
/// and relationship types, the `wps` shape's elements in the wordprocessingDrawing namespace, its text in `wne:txbxContent`, and
/// the `wp14` shares as percentages.
fn strict_of(bytes: &[u8]) -> Vec<u8> {
    const SPACES: [(&str, &str); 5] = [
        ("http://schemas.openxmlformats.org/wordprocessingml/2006/main", "http://purl.oclc.org/ooxml/wordprocessingml/main"),
        ("http://schemas.openxmlformats.org/officeDocument/2006/relationships", "http://purl.oclc.org/ooxml/officeDocument/relationships"),
        ("http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing", "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing"),
        ("http://schemas.openxmlformats.org/drawingml/2006/main", "http://purl.oclc.org/ooxml/drawingml/main"),
        ("http://schemas.openxmlformats.org/drawingml/2006/picture", "http://purl.oclc.org/ooxml/drawingml/picture"),
    ];
    let mut package = Package::open(bytes).unwrap();
    for name in package.names() {
        if !(name.ends_with(".xml") || name.ends_with(".rels")) {
            continue;
        }
        let mut text = String::from_utf8(package.part(&name).unwrap().to_vec()).unwrap();
        text = text
            .replace("http://schemas.openxmlformats.org/officeDocument/2006/relationships/", "http://purl.oclc.org/ooxml/officeDocument/relationships/")
            .replace("/extended-properties", "/extendedProperties");
        for (transitional, strict) in SPACES {
            text = text.replace(&format!("\"{transitional}\""), &format!("\"{strict}\""));
        }
        if name == "word/document.xml" {
            text = text
                .replace("<w:document ", r#"<w:document w:conformance="strict" "#)
                .replace("<wps:", "<wp:")
                .replace("</wps:", "</wp:")
                .replace("<w:txbxContent>", r#"<wne:txbxContent xmlns:wne="http://schemas.microsoft.com/office/word/2006/wordml">"#)
                .replace("</w:txbxContent>", "</wne:txbxContent>")
                .replace(">40000<", ">40%<")
                .replace(">20000<", ">20%<");
        }
        package.set_part(&name, text.into_bytes()).unwrap();
    }
    package.encode().unwrap()
}

/// strict_textbox_cases.py (Word 16, docs/office/word-layout-model.md §4.28, record 391): a line whose first word, an inline
/// picture or a word, fits neither side of a square-wrapped text box goes below the box's wrap (its bottom, distB and effectExtent
/// b); an alignment places the box's frame grown by its effectExtent, an offset its extent; `wp14:sizeRelH`/`wp14:sizeRelV` make
/// the frame a share of the margins or the page, a box with `a:spAutoFit` keeping the height of its text; Word's Strict file of
/// the box (`wp:wsp`, `wne:txbxContent`, "40%") lays out as the Transitional one. Word's baselines, box and picture (pt).
#[test]
fn word_16_a_square_text_box_moves_a_line_it_leaves_no_room_below_it_and_takes_its_relative_size() {
    let p = |text: &str| ncell_para(text, "");
    let fit = |rel_w: Option<(&str, i64)>, rel_h: Option<(&str, i64)>, effect: [i64; 4]| strict_box("spAutoFit", rel_w, rel_h, effect, "<wp:align>center</wp:align>");
    let fixed = |rel_h: Option<(&str, i64)>, effect: [i64; 4]| strict_box("noAutofit", None, rel_h, effect, "<wp:align>center</wp:align>");
    let strict01 = [0, 0, 22860, 11430];
    let wide = strict_picture(361.9, 145.9);
    let text_pic = wide.replacen("<w:p><w:r>", r#"<w:p><w:r><w:t xml:space="preserve">AA </w:t></w:r><w:r>"#, 1);
    let here = |x: f64| ("Here is", x, 114.26);
    type Case = (&'static str, String, bool, Vec<(&'static str, f64, f64)>, Option<[f64; 4]>, Option<[f64; 2]>);
    let cases: Vec<Case> = vec![
        ("nobox", format!("<w:p/>{wide}"), false, vec![("B03", 72.0, 255.29)], None, Some([72.0, 98.86])),
        ("wide", format!("{}{wide}", fit(None, None, strict01)), false, vec![here(219.77), ("B03", 72.0, 282.05)], Some([212.15, 99.83, 398.05, 121.18]), Some([72.0, 125.68])),
        ("wide_strict", format!("{}{wide}", fit(None, None, strict01)), true, vec![here(219.77), ("B03", 72.0, 282.05)], Some([212.15, 99.83, 398.05, 121.18]), Some([72.0, 125.68])),
        ("narrow", format!("{}{}", fit(None, None, strict01), strict_picture(100.0, 50.0)), false, vec![here(219.77), ("B03", 72.0, 159.26)], Some([212.15, 99.83, 398.05, 121.18]), Some([72.0, 98.86])),
        ("noeffect", format!("{}{wide}", fit(None, None, [0; 4])), false, vec![here(220.61), ("B03", 72.0, 281.21)], Some([213.05, 99.83, 398.95, 121.18]), Some([72.0, 124.78])),
        ("pct_margin", format!("{}{wide}", fit(Some(("margin", 40000)), None, [0; 4])), false, vec![here(220.01), ("B03", 72.0, 281.21)], Some([212.4, 99.83, 399.6, 121.18]), Some([72.0, 124.78])),
        ("pct_margin_strict", format!("{}{wide}", fit(Some(("margin", 40000)), None, [0; 4])), true, vec![here(220.01), ("B03", 72.0, 281.21)], Some([212.4, 99.83, 399.6, 121.18]), Some([72.0, 124.78])),
        ("pct_margin_eff", format!("{}{wide}", fit(Some(("margin", 40000)), None, strict01)), false, vec![here(220.01), ("B03", 72.0, 282.05)], Some([212.4, 99.83, 397.8, 121.18]), Some([72.0, 125.68])),
        ("pct_page", format!("{}{wide}", fit(Some(("page", 40000)), None, [0; 4])), false, vec![here(191.21), ("B03", 72.0, 281.21)], Some([183.6, 99.83, 428.4, 121.18]), Some([72.0, 124.78])),
        ("pct_zero", format!("{}{wide}", fit(Some(("margin", 0)), Some(("margin", 0)), [0; 4])), false, vec![here(220.61), ("B03", 72.0, 281.21)], Some([213.05, 99.83, 398.95, 121.18]), Some([72.0, 124.78])),
        ("pct_h_fit", format!("{}{wide}", fit(None, Some(("margin", 20000)), [0; 4])), false, vec![here(220.61), ("B03", 72.0, 281.21)], Some([213.05, 99.83, 398.95, 121.18]), Some([72.0, 124.78])),
        ("pct_h_margin", format!("{}{wide}", fixed(Some(("margin", 20000)), [0; 4])), false, vec![here(220.61), ("B03", 72.0, 389.47)], Some([213.05, 99.83, 398.95, 229.43]), Some([72.0, 233.03])),
        ("pct_h_page", format!("{}{wide}", fixed(Some(("page", 20000)), [0; 4])), false, vec![here(220.61), ("B03", 72.0, 418.27)], Some([213.05, 99.83, 398.95, 258.23]), Some([72.0, 261.83])),
        ("pct_h_eff", format!("{}{wide}", fixed(Some(("margin", 20000)), [0, 0, 0, 11430])), false, vec![here(220.61), ("B03", 72.0, 389.47)], Some([213.05, 99.83, 398.95, 228.53]), Some([72.0, 233.03])),
        ("strict01", format!("{}{wide}", fit(Some(("margin", 40000)), Some(("margin", 20000)), strict01)), false, vec![here(220.01), ("B03", 72.0, 282.05)], Some([212.4, 99.83, 397.8, 121.18]), Some([72.0, 125.68])),
        ("strict01_strict", format!("{}{wide}", fit(Some(("margin", 40000)), Some(("margin", 20000)), strict01)), true, vec![here(220.01), ("B03", 72.0, 282.05)], Some([212.4, 99.83, 397.8, 121.18]), Some([72.0, 125.68])),
        ("longword", format!("{}{}", fit(None, None, strict01), p(&"x".repeat(45))), false, vec![here(219.77), ("xxxxxxxx", 72.0, 136.10), ("B03", 72.0, 149.54)], Some([212.15, 99.83, 398.05, 121.18]), None),
        ("text_pic", format!("{}{text_pic}", fit(None, None, strict01)), false, vec![("AA", 72.0, 109.34), here(219.77), ("B03", 72.0, 282.05)], Some([212.15, 99.83, 398.05, 121.18]), Some([72.0, 125.68])),
        ("offset_eff", format!("{}{wide}", strict_box("spAutoFit", None, None, [228600, 0, 0, 0], "<wp:posOffset>1270000</wp:posOffset>")), false, vec![here(179.57), ("B03", 72.0, 281.21)], Some([172.0, 99.83, 357.9, 121.18]), Some([72.0, 124.78])),
        ("right_eff", format!("{}{wide}", strict_box("spAutoFit", None, None, [0, 0, 228600, 0], "<wp:align>right</wp:align>")), false, vec![here(343.75), ("B03", 72.0, 281.21)], Some([336.1, 99.83, 522.0, 121.18]), Some([72.0, 124.78])),
    ];
    let pt = |v: i64| v as f64 / EMU_PER_PT as f64;
    let near = |a: f64, b: f64| (a - b).abs() <= 0.35;
    let mut failures = Vec::new();
    for (id, blocks, strict, lines, shape, picture) in cases {
        let body = format!("{}{blocks}{}{}", p("B01"), p("B03"), p("B04"));
        let bytes = sc_with_png21(ncell_doc(&body, None, 15, false));
        let bytes = if strict { strict_of(&bytes) } else { bytes };
        let Some(scene) = product_scene(&bytes) else { return };
        let primitives = &scene.pages[0].primitives;
        for (prefix, x, y) in lines {
            let found = primitives.iter().find_map(|primitive| match primitive {
                Primitive::Text { text, origin, .. } if text.starts_with(prefix) => Some((pt(origin.x), pt(origin.y))),
                _ => None,
            });
            if !matches!(found, Some((at_x, at_y)) if near(at_x, x) && near(at_y, y)) {
                failures.push(format!("{id} {prefix}: {found:?} (Word {x}, {y})"));
            }
        }
        if let Some([x0, y0, x1, y1]) = shape {
            let found = primitives.iter().find_map(|primitive| match primitive {
                Primitive::Shape { bounds, style, .. } if style.fill == "#FFFF00" => Some([pt(bounds.x), pt(bounds.y), pt(bounds.x + bounds.width), pt(bounds.y + bounds.height)]),
                _ => None,
            });
            if !matches!(found, Some(b) if near(b[0], x0) && near(b[1], y0) && near(b[2], x1) && near(b[3], y1)) {
                failures.push(format!("{id} box: {found:?} (Word {x0}, {y0}, {x1}, {y1})"));
            }
        }
        if let Some([x, y]) = picture {
            let found = primitives.iter().find_map(|primitive| match primitive {
                Primitive::Image { bounds, .. } => Some((pt(bounds.x), pt(bounds.y))),
                _ => None,
            });
            if !matches!(found, Some((at_x, at_y)) if near(at_x, x) && near(at_y, y)) {
                failures.push(format!("{id} picture: {found:?} (Word {x}, {y})"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A floating object sends every paragraph of the layout through the line-by-line placement (`wrap::place_wrapped_paragraph`);
/// a boxed paragraph (`w:pBdr`, shaded) keeps there the room and the drawing of its borders and shading that it has in a layout
/// without the object (record 391: `oxmlsdk__Strict01` page 4, whose boxed first paragraph rose 1.5 pt once its Strict text box
/// was read). The object stands at the foot of the page, beside no line.
#[test]
fn a_boxed_paragraph_keeps_its_borders_in_a_layout_with_a_floating_object() {
    let p = |text: &str| ncell_para(text, "");
    let side = |name: &str, space: u32| format!(r#"<w:{name} w:val="single" w:sz="4" w:space="{space}" w:color="auto"/>"#);
    let boxed = ncell_para(
        &"Boxed text that runs over more than one line of the column so that the frame has a first, a middle and a last line. ".repeat(3),
        &format!(r#"<w:pBdr>{}{}{}{}</w:pBdr><w:shd w:val="clear" w:color="auto" w:fill="DDDDDD"/>"#, side("top", 1), side("left", 4), side("bottom", 1), side("right", 4)),
    );
    let anchored = strict_box("noAutofit", None, None, [0; 4], "<wp:posOffset>0</wp:posOffset>")
        .replace(r#"<wp:positionV relativeFrom="paragraph"><wp:posOffset>182880</wp:posOffset>"#, r#"<wp:positionV relativeFrom="page"><wp:posOffset>8890000</wp:posOffset>"#);
    let page = |with_object: bool| {
        let anchor = if with_object { anchored.clone() } else { "<w:p/>".to_string() };
        let body = format!("{}{anchor}{boxed}{}", p("B01"), p("B03"));
        let scene = product_scene(&ncell_doc(&body, None, 15, false))?;
        // The page without the object's own primitives (its box and its text), and without the node ids, which differ by run.
        let unnamed = |text: String| {
            let mut out = String::new();
            let mut rest = text.as_str();
            while let Some(at) = rest.find("node_id: \"") {
                out.push_str(&rest[..at]);
                rest = &rest[at + 10..];
                rest = rest.find('"').map_or("", |end| &rest[end + 1..]);
            }
            out + rest
        };
        Some(scene.pages[0].primitives.iter().map(|primitive| unnamed(format!("{primitive:?}"))).filter(|text| !text.contains("#FFFF00") && !text.contains("Here is")).collect::<Vec<_>>())
    };
    let (Some(without), Some(with)) = (page(false), page(true)) else { return };
    assert!(with.iter().any(|primitive| primitive.contains("DDDDDD")), "the shading is drawn: {with:#?}");
    assert_eq!(without, with);
}

/// body_frame_cases.py (Word 16, docs/office/word-layout-model.md §4.29, record 392): a paragraph with a `w:framePr` in the body
/// is out of the flow. The next paragraph starts where the frame's paragraph would have started, and its lines go beside the frame
/// (`hSpace`, at least 18 pt on a side: `gap17`, `gap19`) or below it (`notBeside`). The frame stands from its place in the flow
/// (the cursor after the space after of the paragraph before, `vAnchor="text"`), the top margin (no `w:vAnchor`) or the page, and
/// from the margin, the page or its column (no `w:hAnchor`). Its width is `w` or its text's width (`w_auto`); its height is its
/// text with its own spacing (`spacing`), at least `h` or `h` exactly. Equal frames of neighbouring paragraphs stack (`two_paras`),
/// different ones stand apart (`two_diff`). A frame fixed to the page wraps the lines laid out before it on that page
/// (`v_page_late`), a frame that would run off the page ends at its bottom edge (`bottom_page`), and a frame goes to the next page
/// with the paragraph after it (`page_end`). A table after a frame starts below it (`table_after0`). Word's baselines (pt): a text
/// prefix and where it starts; "|" is the leftmost text on that baseline.
#[test]
fn word_16_a_framed_body_paragraph_stands_out_of_the_flow_where_its_frame_puts_it() {
    let p = |text: &str| ncell_para(text, "");
    let frame = |text: &str, extra: &str, change: &[(&str, Option<&str>)]| {
        let mut attrs: Vec<(String, String)> =
            [("w", "3720"), ("hSpace", "180"), ("wrap", "around"), ("vAnchor", "text"), ("hAnchor", "margin"), ("x", "1440"), ("y", "289")]
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
        for (key, value) in change {
            attrs.retain(|(k, _)| k != key);
            if let Some(value) = value {
                attrs.push((key.to_string(), value.to_string()));
            }
        }
        let attrs: String = attrs.iter().map(|(k, v)| format!(r#" w:{k}="{v}""#)).collect();
        format!(r#"<w:p><w:pPr><w:framePr{attrs}/>{extra}</w:pPr><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
    };
    let tokens: Vec<String> = (1..=160).map(|n| format!("a{n:03}")).collect();
    let l = p(&tokens.join(" "));
    let ls = p(&["ii"; 300].join(" "));
    let tail = format!("{l}{}{}", p("B03"), p("B04"));
    let table = ncell_table(&[4680, 4680], &[("", vec![p("T1A"), p("T1B")])], false);
    let f = |change: &[(&str, Option<&str>)]| frame("Frame text", "", change);
    let b01 = p("B01");
    type Case = (&'static str, String, Vec<(&'static str, usize, f64, f64)>);
    let cases: Vec<Case> = vec![
        ("base", format!("{b01}{}{tail}", f(&[])), vec![("Frame", 1, 144.02, 110.3), ("a022", 1, 339.07, 109.34), ("B03", 1, 72.02, 230.21)]),
        ("h_page_center", format!("{b01}{}{tail}", f(&[("hAnchor", Some("page")), ("x", None), ("xAlign", Some("center"))])), vec![("Frame", 1, 213.05, 110.3), ("a025", 1, 408.1, 109.34), ("B03", 1, 72.02, 230.21)]),
        ("v_none", format!("{b01}{}{tail}", f(&[("vAnchor", None), ("y", Some("2880"))])), vec![("Frame", 1, 144.02, 226.37), ("B03", 1, 72.02, 216.74)]),
        ("v_margin_bottom", format!("{b01}{}{tail}", f(&[("vAnchor", Some("margin")), ("y", None), ("yAlign", Some("bottom"))])), vec![("Frame", 1, 144.02, 717.12), ("B03", 1, 72.02, 216.74)]),
        ("v_page_late", format!("{b01}{l}{}{tail}", f(&[("vAnchor", Some("page")), ("y", Some("1728"))])), vec![("Frame", 1, 144.02, 96.74), ("a003", 1, 339.07, 95.9), ("B03", 1, 72.02, 351.05)]),
        ("w_auto", format!("{b01}{}{tail}", f(&[("w", None)])), vec![("Frame", 1, 144.02, 110.3), ("a022", 1, 201.53, 109.34), ("B03", 1, 72.02, 216.74)]),
        ("h_exact", format!("{b01}{}{tail}", f(&[("h", Some("1440")), ("hRule", Some("exact"))])), vec![("Frame", 1, 144.02, 110.3), ("a022", 1, 339.07, 109.34), ("B03", 1, 72.02, 257.09)]),
        ("two_paras", format!("{b01}{}{}{tail}", f(&[]), frame("Frame two", "", &[])), vec![("Frame text", 1, 144.02, 110.3), ("Frame two", 1, 144.02, 123.74), ("B03", 1, 72.02, 230.21)]),
        ("two_diff", format!("{b01}{}{}{tail}", f(&[]), frame("Frame two", "", &[("x", Some("5040"))])), vec![("Frame text", 1, 144.02, 110.3), ("Frame two", 1, 324.07, 110.3), ("B03", 1, 72.02, 243.65)]),
        ("wrap_notbeside", format!("{b01}{}{tail}", f(&[("wrap", Some("notBeside"))])), vec![("Frame", 1, 144.02, 110.3), ("B03", 1, 72.02, 231.17)]),
        ("gap17", format!("{b01}{}{ls}{}{}", f(&[("x", Some("520"))]), p("B03"), p("B04")), vec![("Frame", 1, 97.94, 110.3), ("|", 1, 292.99, 109.34), ("B03", 1, 72.02, 176.42)]),
        ("gap19", format!("{b01}{}{ls}{}{}", f(&[("x", Some("560"))]), p("B03"), p("B04")), vec![("Frame", 1, 99.98, 110.3), ("|", 1, 72.02, 109.34), ("B03", 1, 72.02, 176.42)]),
        ("spacing", format!("{b01}{}{tail}", frame("Frame text", r#"<w:spacing w:before="240" w:after="240"/>"#, &[])), vec![("Frame", 1, 144.02, 122.3), ("a022", 1, 339.07, 109.34), ("B03", 1, 72.02, 230.21)]),
        ("bottom_page", format!("{b01}{}{tail}", f(&[("y", Some("14400")), ("h", Some("1440")), ("hRule", Some("exact"))])), vec![("Frame", 1, 144.02, 730.56), ("B03", 1, 72.02, 216.74)]),
        ("page_end", format!("{}{}{tail}", (1..=48).map(|n| p(&format!("B{n:02}"))).collect::<String>(), f(&[("y", Some("0"))])), vec![("Frame", 2, 144.02, 82.46), ("a003", 2, 339.07, 82.46)]),
        ("table_after0", format!("{b01}{}{table}{}{}", f(&[("y", Some("0"))]), p("B03"), p("B04")), vec![("Frame", 1, 144.02, 95.9), ("B03", 1, 72.02, 123.74)]),
    ];
    let pt = |v: i64| v as f64 / EMU_PER_PT as f64;
    let near = |a: f64, b: f64| (a - b).abs() <= 0.35;
    let mut failures = Vec::new();
    for (id, body, lines) in cases {
        let Some(scene) = product_scene(&ncell_doc(&body, None, 15, false)) else { return };
        for (prefix, page, x, y) in lines {
            let texts: Vec<(f64, f64)> = scene.pages.get(page - 1).map_or(Vec::new(), |page| {
                page.primitives
                    .iter()
                    .filter_map(|primitive| match primitive {
                        Primitive::Text { text, origin, .. } if prefix == "|" || text.starts_with(prefix) => Some((pt(origin.x), pt(origin.y))),
                        _ => None,
                    })
                    .collect()
            });
            let found = if prefix == "|" {
                texts.iter().filter(|(_, at_y)| near(*at_y, y)).map(|(at_x, _)| *at_x).reduce(f64::min).map(|at_x| (at_x, y))
            } else {
                texts.iter().copied().min_by(|a, b| ((a.0 - x).abs() + (a.1 - y).abs()).total_cmp(&((b.0 - x).abs() + (b.1 - y).abs())))
            };
            if !matches!(found, Some((at_x, at_y)) if near(at_x, x) && near(at_y, y)) {
                failures.push(format!("{id} {prefix}: page {page} {found:?} (Word {x}, {y})"));
            }
        }
        // A click in the frame's text lands in its paragraph ("Frame text": the caret before its first and after its last letter
        // spans the line drawn in the frame), and the caret is drawn where the click was.
        let page = &scene.pages[0];
        let Some(line) = page.primitives.iter().find_map(|primitive| match primitive {
            Primitive::Text { text, origin, bounds, .. } if text.starts_with("Frame") => Some((origin.x, origin.y, bounds.width)),
            _ => None,
        }) else {
            continue;
        };
        let point = designllm_contracts::Point { x: line.0 + 20 * EMU_PER_PT, y: line.1 - 3 * EMU_PER_PT };
        let hit = designllm_render::hit_test(page, point).unwrap().and_then(|hit| hit.position);
        let caret_at = |index: u32| {
            hit.as_ref().and_then(|position| designllm_render::caret_rect(page, &designllm_contracts::TextPosition { grapheme_index: index, ..position.clone() }).ok())
        };
        let (caret, start, end) = (hit.as_ref().and_then(|position| designllm_render::caret_rect(page, position).ok()), caret_at(0), caret_at(10));
        let close = |a: i64, b: i64, within: i64| (a - b).abs() <= within;
        let in_frame = matches!((caret, start, end), (Some(caret), Some(start), Some(end))
            if close(caret.x, point.x, 6 * EMU_PER_PT) && caret.y <= point.y && point.y <= caret.y + caret.height
            && close(start.x, line.0, EMU_PER_PT / 2) && close(end.x, line.0 + line.2, EMU_PER_PT / 2));
        if !in_frame {
            failures.push(format!("{id}: a click in the frame's text gives {hit:?}, caret {caret:?}, line {start:?} to {end:?} (text {line:?})"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// body_frame_cases.py (Word 16, docs/office/word-layout-model.md §4.29 D1–D5, record 392): a drop cap is a text frame at its
/// place, as wide as its letter and as tall as its own paragraph (its exact line), so the lines of the next paragraph that its
/// height meets go beside it, `hSpace` to its right; `w:lines` does not count (`drop3`: 42.2 pt tall, four lines beside; Word's own
/// drop cap of 40.25 pt, three). A drop cap in the margin ends `hSpace` left of the column (`margin3_hspace`). The letter stands on
/// the baseline of its exact line, lowered by `w:position`. `drop_word`, `drop_word_margin`: Word's own drop cap paragraphs
/// (`Paragraph.DropCap`). Word's baselines (pt).
#[test]
fn word_16_a_drop_cap_is_a_frame_as_tall_as_its_paragraph_beside_the_lines_it_meets() {
    let p = |text: &str| ncell_para(text, "");
    let drop = |letter: &str, kind: &str, hspace: Option<&str>, size: &str, line: &str, position: &str| {
        let h = hspace.map_or(String::new(), |h| format!(r#" w:hSpace="{h}""#));
        let anchor = if kind == "margin" { "page" } else { "text" };
        let rpr = format!(r#"<w:rFonts w:ascii="Cambria" w:hAnsi="Cambria"/><w:position w:val="{position}"/><w:sz w:val="{size}"/>"#);
        format!(
            r#"<w:p><w:pPr><w:keepNext/><w:framePr w:dropCap="{kind}" w:lines="3"{h} w:wrap="around" w:vAnchor="text" w:hAnchor="{anchor}"/><w:spacing w:line="{line}" w:lineRule="exact"/><w:rPr>{rpr}</w:rPr></w:pPr><w:r><w:rPr>{rpr}</w:rPr><w:t>{letter}</w:t></w:r></w:p>"#
        )
    };
    let word_drop = |kind: &str, anchor: &str| {
        let rpr = r#"<w:rPr><w:position w:val="-9"/><w:sz w:val="145"/></w:rPr>"#;
        format!(
            r#"<w:p><w:pPr><w:keepNext/><w:framePr w:dropCap="{kind}" w:lines="3" w:wrap="around" w:vAnchor="text" w:hAnchor="{anchor}"/><w:spacing w:line="805" w:lineRule="exact"/><w:textAlignment w:val="baseline"/>{rpr}</w:pPr><w:r>{rpr}<w:t>a</w:t></w:r></w:p>"#
        )
    };
    let tokens: Vec<String> = (1..=160).map(|n| format!("a{n:03}")).collect();
    let tail = format!("{}{}{}", p(&tokens.join(" ")), p("B03"), p("B04"));
    let word_tail = format!("{}{}{}", p(&format!("001 {}", tokens[1..].join(" "))), p("B03"), p("B04"));
    let b01 = p("B01");
    type Case = (&'static str, String, Vec<(&'static str, f64, f64)>);
    let cases: Vec<Case> = vec![
        ("drop3", format!("{b01}{}{tail}", drop("D", "drop", None, "112", "844", "-12")), vec![("D", 72.02, 125.3), ("a001", 109.1, 95.9), ("a052", 109.1, 136.1), ("a069", 72.02, 149.54)]),
        ("margin3_hspace", format!("{b01}{}{tail}", drop("D", "margin", Some("288"), "112", "844", "-12")), vec![("D", 20.52, 125.3), ("a001", 72.02, 95.9), ("a058", 72.02, 136.1)]),
        ("drop2_hspace", format!("{b01}{}{tail}", drop("L", "drop", Some("720"), "71", "551", "-6")), vec![("L", 72.02, 110.54), ("a001", 127.1, 95.9), ("a033", 127.1, 122.78), ("a049", 72.02, 136.1)]),
        ("drop_word", format!("{b01}{}{word_tail}", word_drop("drop", "text")), vec![("a", 72.02, 122.3), ("001", 106.82, 95.9), ("a036", 106.82, 122.78), ("a053", 72.02, 136.1)]),
        ("drop_word_margin", format!("{b01}{}{word_tail}", word_drop("margin", "page")), vec![("a", 37.2, 122.18), ("001", 72.02, 95.9), ("a039", 72.02, 122.78)]),
    ];
    let pt = |v: i64| v as f64 / EMU_PER_PT as f64;
    let near = |a: f64, b: f64| (a - b).abs() <= 0.35;
    let mut failures = Vec::new();
    for (id, body, lines) in cases {
        let Some(scene) = product_scene(&ncell_doc(&body, None, 15, false)) else { return };
        for (prefix, x, y) in lines {
            let found = scene.pages[0]
                .primitives
                .iter()
                .filter_map(|primitive| match primitive {
                    Primitive::Text { text, origin, .. } if text.starts_with(prefix) => Some((pt(origin.x), pt(origin.y))),
                    _ => None,
                })
                .min_by(|a, b| ((a.0 - x).abs() + (a.1 - y).abs()).total_cmp(&((b.0 - x).abs() + (b.1 - y).abs())));
            if !matches!(found, Some((at_x, at_y)) if near(at_x, x) && near(at_y, y)) {
                failures.push(format!("{id} {prefix}: {found:?} (Word {x}, {y})"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// column_break_cases.py (Word 16, docs/office/word-layout-model.md §4.30, record 400): a column break (`w:br w:type="column"`) ends
/// its line, which stays in its column, and the text after it starts at the top of the next column (the section's top on the page
/// in a continuous section), or of the next page after the last column or in a section of one column. A paragraph that ends with
/// one has its mark as an empty line at the top of the next column. A column break in a table cell breaks nothing. Two columns 18 pt
/// apart unless a case says otherwise. Word's baselines (pt): a text prefix, its page and where it starts.
#[test]
fn word_16_a_column_break_starts_the_next_column_or_page() {
    let t = |text: &str| format!(r#"<w:r><w:t xml:space="preserve">{text}</w:t></w:r>"#);
    let p = |parts: &[String]| format!("<w:p>{}</w:p>", parts.concat());
    let col = r#"<w:r><w:br w:type="column"/></w:r>"#.to_string();
    let cols = |num: u32| format!(r#"<w:cols w:num="{num}" w:space="360"/>"#);
    let page = r#"<w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/>"#;
    let section_end = |text: &str, columns: &str, continuous: bool| {
        let kind = if continuous { r#"<w:type w:val="continuous"/>"# } else { "" };
        format!(r#"<w:p><w:pPr><w:sectPr>{kind}{page}{columns}</w:sectPr></w:pPr>{}</w:p>"#, t(text))
    };
    let tokens: Vec<String> = (1..=40).map(|n| format!("a{n:03}")).collect();
    let l = p(&[t(&tokens.join(" "))]);
    let b = |text: &str| p(&[t(text)]);
    let table = format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/></w:tcPr>{}</w:tc></w:tr></w:tbl>"#,
        p(&[t("C1 "), col.clone(), t("C2")])
    );
    // (case, body, the last section's columns, whether it is continuous, Word's lines)
    type Case = (&'static str, String, String, bool, Vec<(&'static str, usize, f64, f64)>);
    let cases: Vec<Case> = vec![
        ("alone", format!("{}{}{l}{}", b("B01"), p(&[col.clone()]), b("B03")), cols(2), false, vec![("B01", 1, 72.02, 82.46), ("a001", 1, 315.07, 95.9)]),
        ("start_text", format!("{}{}{}", b("B01"), p(&[col.clone(), t("B02 after")]), b("B03")), cols(2), false, vec![("B02 after", 1, 315.07, 82.46), ("B03", 1, 315.07, 95.9)]),
        ("mid", format!("{}{}{}", b("B01"), p(&[t("B02 before "), col.clone(), t("B02 after")]), b("B03")), cols(2), false, vec![("B02 before", 1, 72.02, 95.9), ("B02 after", 1, 315.07, 82.46)]),
        ("end", format!("{}{}{}", b("B01"), p(&[t("B02 before"), col.clone()]), b("B03")), cols(2), false, vec![("B02 before", 1, 72.02, 95.9), ("B03", 1, 315.07, 95.9)]),
        ("last_col", format!("{}{}{}{}", b("B01"), p(&[col.clone(), t("B02")]), p(&[col.clone(), t("B03")]), b("B04")), cols(2), false, vec![("B02", 1, 315.07, 82.46), ("B03", 2, 72.02, 82.46)]),
        ("two", format!("{}{}{}", b("B01"), p(&[col.clone(), col.clone(), t("B02")]), b("B03")), cols(3), false, vec![("B02", 1, 396.07, 82.46)]),
        ("one_col_mid", format!("{}{}{}", b("B01"), p(&[t("B02 before "), col.clone(), t("B02 after")]), b("B03")), String::new(), false, vec![("B02 before", 1, 72.02, 95.9), ("B02 after", 2, 72.02, 82.46)]),
        (
            "continuous",
            format!("{}{}{l}{}{}{}", b("B01"), section_end("S1 end", "", false), p(&[col.clone(), t("B03")]), section_end("S2 end", &cols(2), true), b("B04")),
            String::new(),
            true,
            vec![("B03", 1, 315.07, 109.34), ("S2 end", 1, 315.07, 122.78), ("B04", 1, 72.02, 189.86)],
        ),
        ("col_before", format!("{}{}{}{}", b("B01"), p(&[col.clone()]), r#"<w:p><w:pPr><w:spacing w:before="240"/></w:pPr><w:r><w:t>B03</w:t></w:r></w:p>"#, b("B04")), cols(2), false, vec![("B03", 1, 315.07, 107.9)]),
        ("widths", format!("{}{}{}", b("B01"), p(&[col.clone(), t("B02")]), b("B03")), r#"<w:cols w:num="2" w:equalWidth="0"><w:col w:w="2880" w:space="720"/><w:col w:w="5760" w:space="0"/></w:cols>"#.to_string(), false, vec![("B02", 1, 252.05, 82.46)]),
        ("table", format!("{}{table}{}", b("B01"), b("B03")), cols(2), false, vec![("B03", 1, 72.02, 109.34)]),
    ];
    let pt = |v: i64| v as f64 / EMU_PER_PT as f64;
    let near = |a: f64, b: f64| (a - b).abs() <= 0.35;
    let mut failures = Vec::new();
    for (id, body, columns, continuous, lines) in cases {
        let bytes = ncell_doc(&body, None, 15, false);
        let mut package = Package::open(&bytes).unwrap();
        let xml = String::from_utf8(package.part("word/document.xml").unwrap().to_vec()).unwrap();
        let at = xml.rfind("<w:sectPr>").unwrap();
        let kind = if continuous { r#"<w:type w:val="continuous"/>"# } else { "" };
        let last = xml[at..].replacen("<w:sectPr>", &format!("<w:sectPr>{kind}"), 1).replacen(r#"<w:cols w:space="720"/>"#, &columns, 1);
        package.set_part("word/document.xml", format!("{}{last}", &xml[..at]).into_bytes()).unwrap();
        let Some(scene) = product_scene(&package.encode().unwrap()) else { return };
        for (prefix, page, x, y) in lines {
            let found = scene.pages.get(page - 1).and_then(|page| {
                page.primitives
                    .iter()
                    .filter_map(|primitive| match primitive {
                        Primitive::Text { text, origin, .. } if text.starts_with(prefix) => Some((pt(origin.x), pt(origin.y))),
                        _ => None,
                    })
                    .min_by(|a, b| ((a.0 - x).abs() + (a.1 - y).abs()).total_cmp(&((b.0 - x).abs() + (b.1 - y).abs())))
            });
            if !matches!(found, Some((at_x, at_y)) if near(at_x, x) && near(at_y, y)) {
                failures.push(format!("{id} {prefix}: page {page} {found:?} (Word {x}, {y}), {} page(s)", scene.pages.len()));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// watermark_cases.py and vml_cases.py `wm_*` (Word 16, word-layout-model.md §4.31, record 377): Word draws a text watermark
/// (`v:shape` with a `v:textpath`) as filled glyph outlines in Arial whatever the text path's family, at the box's height, its
/// advance run stretched to the box's width, its baseline the box's bottom less Arial's descent; `trim="t"` stretches the ink to the
/// box; `rotation` turns it about the box's centre. Word's ink box (pt) of the string, its fill and opacity. The turned case is off
/// 2.97 pt down in Word (not explained; §4.31), so it is held to 3.5 pt.
#[test]
fn word_16_a_text_watermark_is_its_string_in_arial_stretched_to_its_box() {
    let shape = |text: &str, size: &str, font: &str, extra: &str, fill: &str, inner: &str| {
        format!(
            r##"<w:r><w:rPr><w:noProof/></w:rPr><w:pict><v:shape id="PowerPlusWaterMarkObject1" o:spid="_x0000_s2049" type="#_x0000_t136" style="position:absolute;margin-left:0;margin-top:0;{size};z-index:-251657216;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin" o:allowincell="f" {fill}>{inner}<v:textpath style="font-family:&quot;{font}&quot;;font-size:1pt"{extra} string="{text}"/><w10:wrap anchorx="margin" anchory="margin"/></v:shape></w:pict></w:r>"##
        )
    };
    let silver = r#"fillcolor="silver" stroked="f""#;
    let half = r#"<v:fill opacity=".5"/>"#;
    let wide = "width:468pt;height:117pt";
    // (case, run, Word's ink box, fill, opacity, tolerance)
    let cases = [
        ("wm_horiz", shape("DRAFT", wide, "Calibri", "", silver, half), [82.83, 345.95, 537.19, 429.71], "#C0C0C0", Some(500), 0.5),
        ("wm_font", shape("SAMPLE", "width:300pt;height:60pt", "Times New Roman", "", silver, half), [159.32, 369.6, 452.03, 414.02], "#C0C0C0", Some(500), 0.5),
        ("wm_red", shape("DRAFT", wide, "Calibri", "", r##"fillcolor="#c00000" stroked="f""##, ""), [82.83, 345.95, 537.19, 429.71], "#C00000", None, 0.5),
        ("g_lower", shape("Draft copy", wide, "Calibri", "", silver, half), [79.92, 344.52, 539.09, 454.32], "#C0C0C0", Some(500), 0.5),
        ("g_narrow", shape("DRAFT", "width:234pt;height:117pt", "Calibri", "", silver, half), [194.41, 345.95, 421.59, 429.71], "#C0C0C0", Some(500), 0.5),
        ("g_trim", shape("DRAFT", wide, "Calibri", r#" trim="t" fitpath="t""#, silver, half), [72.4, 337.9, 540.33, 454.81], "#C0C0C0", Some(500), 0.5),
        ("wm_diag", shape("CONFIDENTIAL", "width:527.85pt;height:131.95pt;rotation:315", "Calibri", "", silver, half), [93.14, 192.2, 517.66, 599.67], "#C0C0C0", Some(500), 3.5),
    ];
    let pt = |v: i64| v as f64 / EMU_PER_PT as f64;
    let mut failures = Vec::new();
    for (id, run, ink, fill, opacity, tolerance) in cases {
        let Some(scene) = product_scene(&vml_doc(false, &run)) else { return };
        let paths: Vec<_> = scene.pages[0]
            .primitives
            .iter()
            .filter_map(|p| match p {
                Primitive::Path { bounds, style, .. } => Some(([pt(bounds.x), pt(bounds.y), pt(bounds.x + bounds.width), pt(bounds.y + bounds.height)], style.fill.clone(), style.opacity_milli)),
                _ => None,
            })
            .collect();
        let ok = paths.len() == 1
            && paths[0].0.iter().zip(ink).all(|(p, w)| (p - w).abs() <= tolerance)
            && paths[0].1 == fill
            && paths[0].2 == opacity;
        if !ok {
            failures.push(format!("{id}: {paths:?} (Word {ink:?} {fill} {opacity:?})"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

// ---- Bug 405: a row whose lines fit but whose cell paragraph space after does not (row_end_space_cases.py, §4.34) ----

/// ROWEND (row_end_space_cases.py; wordmade_ko_table): Letter 1 in, TNR 12, a spacer of exact height `h` above a borderless table
/// of `n` one-cell rows "Rk" with `lines` lines and `after` pt after. Word puts R26 of `a8_h80` on page 1 (708.24) but moves R26 of
/// `a8_h82` (its line ends at 712.8, its space after at 720.8) whole to page 2 (83.18), as two-line rows in `l2_h84` (R16); at the page
/// top a 46-line row with 16 pt after sends its last two lines on (`top_l46`: "R1 line 45" on page 2 at 83.18). Before, the product
/// kept the rows on page 1 without their space after and left line 45 on page 1.
#[test]
fn a_row_whose_space_after_does_not_fit_moves_whole_as_word_moves_it() {
    fn document(h: u32, n: u32, after: u32, lines: u32) -> Vec<u8> {
        let ppr = format!(r#"<w:pPr><w:spacing w:before="0" w:after="{}" w:line="240" w:lineRule="auto"/></w:pPr>"#, after * 20);
        let rows: String = (1..=n)
            .map(|k| {
                let text = (0..lines).map(|i| if i == 0 { format!("R{k}") } else { format!("R{k} line {}", i + 1) }).collect::<Vec<_>>().join("</w:t><w:br/><w:t>");
                format!(r#"<w:tr><w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/></w:tcPr><w:p>{ppr}<w:r><w:t>{text}</w:t></w:r></w:p></w:tc></w:tr>"#)
            })
            .collect();
        let spacer = if h > 0 { format!(r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="{}" w:lineRule="exact"/></w:pPr></w:p>"#, h * 20) } else { String::new() };
        let body = format!(
            r#"{spacer}<w:tbl><w:tblPr><w:tblW w:w="4000" w:type="dxa"/><w:tblLayout w:type="fixed"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="0" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="0" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid>{rows}</w:tbl><w:p><w:pPr><w:spacing w:before="0" w:after="0"/></w:pPr><w:r><w:t>END</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>"#
        );
        let styles = format!(
            r#"{XML_HEAD}<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let mut package = Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
        package.set_part("word/document.xml", format!("{XML_HEAD}<w:document {W}><w:body>{body}</w:body></w:document>").into_bytes()).unwrap();
        package.set_part("word/styles.xml", styles.into_bytes()).unwrap();
        package.encode().unwrap()
    }
    // (case, h, n, after, lines, line, Word page, Word baseline)
    let cases: [(&str, u32, u32, u32, u32, &str, u32, f64); 7] = [
        ("a8_h80", 80, 30, 8, 1, "R26", 1, 708.24),
        ("a8_h80", 80, 30, 8, 1, "R27", 2, 83.18),
        ("a8_h82", 82, 30, 8, 1, "R25", 1, 688.42),
        ("a8_h82", 82, 30, 8, 1, "R26", 2, 83.18),
        ("l2_h84", 84, 20, 8, 2, "R16", 2, 83.18),
        ("top_l46", 0, 1, 16, 46, "R1 line 44", 1, 676.66),
        ("top_l46", 0, 1, 16, 46, "R1 line 45", 2, 83.18),
    ];
    let mut misses = Vec::new();
    for (name, h, n, after, lines, key, page, y) in cases {
        let Some(scene) = product_scene(&document(h, n, after, lines)) else { return };
        let found = scene.pages.iter().enumerate().find_map(|(index, p)| {
            p.primitives.iter().find_map(|primitive| match primitive {
                Primitive::Text { text, origin, .. } if text.trim() == key => Some((index as u32 + 1, origin.y as f64 / EMU_PER_PT as f64)),
                _ => None,
            })
        });
        match found {
            Some((p, got)) if p == page && (got - y).abs() < 0.5 => {}
            other => misses.push(format!("{name} {key}: product {other:?}, Word ({page}, {y:.2})")),
        }
    }
    assert!(misses.is_empty(), "{misses:#?}");
}

/// The SmartArt Word made in `tests/word-oracle/smartart_cases.py` (`inline`, 300 x 150 pt, Basic Block List, three nodes), with
/// its stored drawing (`word/diagrams/drawing1.xml`) as Word saved it, less the attributes the product does not read
/// (word-layout-model.md §4.35, record 406). Word lays it out as a box of its extent in the line and draws the stored shapes.
#[test]
fn a_smartart_takes_its_extent_and_draws_its_stored_drawing_as_word_draws_it() {
    const DGM: &str = "http://schemas.openxmlformats.org/drawingml/2006/diagram";
    const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    fn sp(x: i64, y: i64, text: &str) -> String {
        node((x, y, 1464096, 878458), (x, y, 1464096, 878458), 118110, 118110, "ctr", "맑은 고딕", 3100, text)
    }
    #[allow(clippy::too_many_arguments)]
    fn node(shape: (i64, i64, i64, i64), area: (i64, i64, i64, i64), side: i64, top: i64, align: &str, face: &str, size: u32, text: &str) -> String {
        let (x, y, cx, cy) = shape;
        let (tx, ty, tcx, tcy) = area;
        format!(
            r#"<dsp:sp modelId="{text}"><dsp:nvSpPr><dsp:cNvPr id="0" name=""/><dsp:cNvSpPr/></dsp:nvSpPr><dsp:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:schemeClr val="accent1"><a:hueOff val="0"/><a:satOff val="0"/><a:lumOff val="0"/><a:alphaOff val="0"/></a:schemeClr></a:solidFill><a:ln w="12700" cap="flat" cmpd="sng" algn="ctr"><a:solidFill><a:schemeClr val="lt1"/></a:solidFill><a:prstDash val="solid"/></a:ln></dsp:spPr><dsp:style><a:lnRef idx="2"><a:scrgbClr r="0" g="0" b="0"/></a:lnRef><a:fillRef idx="1"><a:scrgbClr r="0" g="0" b="0"/></a:fillRef><a:effectRef idx="0"><a:scrgbClr r="0" g="0" b="0"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></dsp:style><dsp:txBody><a:bodyPr spcFirstLastPara="0" vert="horz" wrap="square" lIns="{side}" tIns="{top}" rIns="{side}" bIns="{top}" numCol="1" spcCol="1270" anchor="ctr" anchorCtr="0"><a:noAutofit/></a:bodyPr><a:lstStyle/><a:p><a:pPr marL="0" lvl="0" indent="0" algn="{align}" defTabSz="1377950"><a:lnSpc><a:spcPct val="90000"/></a:lnSpc><a:spcBef><a:spcPct val="0"/></a:spcBef><a:spcAft><a:spcPct val="35000"/></a:spcAft><a:buNone/></a:pPr><a:r><a:rPr lang="en-US" sz="{size}" kern="1200"><a:latin typeface="{face}"/></a:rPr><a:t>{text}</a:t></a:r></a:p></dsp:txBody><dsp:txXfrm><a:off x="{tx}" y="{ty}"/><a:ext cx="{tcx}" cy="{tcy}"/></dsp:txXfrm></dsp:sp>"#
        )
    }
    fn document(cache: bool, shapes: &str) -> Vec<u8> {
        let inline = format!(
            r#"<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"><wp:extent cx="3810000" cy="1905000"/><wp:effectExtent l="38100" t="0" r="57150" b="0"/><wp:docPr id="1" name="Diagram 1"/><wp:cNvGraphicFramePr/><a:graphic xmlns:a="{A}"><a:graphicData uri="{DGM}"><dgm:relIds xmlns:dgm="{DGM}" r:dm="rId104" r:lo="rId105" r:qs="rId106" r:cs="rId107"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
        );
        let body = format!(
            r#"<w:p><w:r><w:t>Before</w:t></w:r></w:p><w:p>{inline}</w:p><w:p><w:r><w:t>After</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>"#
        );
        let styles = format!(
            r#"{XML_HEAD}<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let ext = if cache { r#"<a:extLst><a:ext uri="http://schemas.microsoft.com/office/drawing/2008/diagram"><dsp:dataModelExt xmlns:dsp="http://schemas.microsoft.com/office/drawing/2008/diagram" relId="rId108" minVer="http://schemas.openxmlformats.org/drawingml/2006/diagram"/></a:ext></a:extLst>"# } else { "" };
        let data = format!(r#"{XML_HEAD}<dgm:dataModel xmlns:dgm="{DGM}" xmlns:a="{A}"><dgm:ptLst/><dgm:cxnLst/><dgm:bg/><dgm:whole/>{ext}</dgm:dataModel>"#);
        let drawing = format!(r#"{XML_HEAD}<dsp:drawing xmlns:dgm="{DGM}" xmlns:dsp="http://schemas.microsoft.com/office/drawing/2008/diagram" xmlns:a="{A}"><dsp:spTree><dsp:nvGrpSpPr><dsp:cNvPr id="0" name=""/><dsp:cNvGrpSpPr/></dsp:nvGrpSpPr><dsp:grpSpPr/>{shapes}</dsp:spTree></dsp:drawing>"#);
        let mut package = Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
        package.set_part("word/document.xml", format!("{XML_HEAD}<w:document {W}><w:body>{body}</w:body></w:document>").into_bytes()).unwrap();
        package.set_part("word/styles.xml", styles.into_bytes()).unwrap();
        package.set_part("word/diagrams/data1.xml", data.into_bytes()).unwrap();
        package.set_part("word/diagrams/drawing1.xml", drawing.into_bytes()).unwrap();
        let rels = String::from_utf8(package.part("word/_rels/document.xml.rels").unwrap().to_vec()).unwrap();
        let relationships = r#"<Relationship Id="rId104" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramData" Target="diagrams/data1.xml"/><Relationship Id="rId108" Type="http://schemas.microsoft.com/office/2007/relationships/diagramDrawing" Target="diagrams/drawing1.xml"/>"#;
        package.set_part("word/_rels/document.xml.rels", rels.replace("</Relationships>", &format!("{relationships}</Relationships>")).into_bytes()).unwrap();
        package.encode().unwrap()
    }
    let pt = |v: i64| v as f64 / EMU_PER_PT as f64;
    let blocks = [sp(367698, 837, "Item 1"), sp(1978104, 837, "Item 2"), sp(1172901, 1025704, "Item 3")].concat();
    let Some(scene) = product_scene(&document(true, &blocks)) else { return };
    let page = &scene.pages[0];
    let baseline = |key: &str| {
        page.primitives.iter().find_map(|p| match p {
            Primitive::Text { text, origin, .. } if text.trim() == key => Some((pt(origin.x), pt(origin.y))),
            _ => None,
        })
    };
    let mut misses = Vec::new();
    let mut near = |what: String, product: Option<f64>, word: f64| {
        if product.is_none_or(|v| (v - word).abs() >= 0.5) {
            misses.push(format!("{what}: product {product:?}, Word {word}"));
        }
    };
    // Word's PDF: "After" under the 150 pt box, the shapes at the frame's left (72 + effectExtent l 3 pt) and the line top
    // (85.80), the node text centred in its shape.
    near("After".into(), baseline("After").map(|b| b.1), 247.01);
    let boxes: Vec<Rect> = page
        .primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::Shape { bounds, style, .. } if style.fill.starts_with('#') => Some(*bounds),
            _ => None,
        })
        .collect();
    let word_boxes = [(103.95, 85.86), (230.76, 85.86), (167.36, 166.56)];
    for (k, (x, y)) in word_boxes.into_iter().enumerate() {
        near(format!("shape {k} x"), boxes.get(k).map(|b| pt(b.x)), x);
        near(format!("shape {k} y"), boxes.get(k).map(|b| pt(b.y)), y);
        near(format!("shape {k} width"), boxes.get(k).map(|b| pt(b.width)), 115.28);
    }
    for (key, x, y) in [("Item", 116.28, 131.57), ("3", 0.0, 212.28)] {
        let found = page.primitives.iter().filter_map(|p| match p {
            Primitive::Text { text, origin, .. } if text.trim() == key => Some((pt(origin.x), pt(origin.y))),
            _ => None,
        }).next();
        if x > 0.0 {
            near(format!("{key} x"), found.map(|f| f.0), x);
        }
        near(format!("{key} baseline"), found.map(|f| f.1), y);
    }
    // Without a stored drawing the box keeps its room, drawn as an outline and reported.
    let Some(bare) = product_scene(&document(false, &blocks)) else { return };
    let after = bare.pages[0].primitives.iter().find_map(|p| match p {
        Primitive::Text { text, origin, .. } if text.trim() == "After" => Some(pt(origin.y)),
        _ => None,
    });
    near("After without a drawing".into(), after, 247.01);
    // The node of `oxmlsdk__Strict01` (Vertical Bullet List, Calibri 24 pt, left aligned, no top and bottom inset): Word puts its
    // baseline 37.20 pt under the SmartArt's top (page 13: top 72.00, baseline 109.20), here under the box top 85.79.
    let calibri = node((274320, 32040, 3840480, 708480), (308905, 66625, 3771310, 639310), 145161, 0, "l", "Calibri", 2400, "Calibri");
    if let Some(strict) = product_scene(&document(true, &calibri)) {
        let found = strict.pages[0].primitives.iter().find_map(|p| match p {
            Primitive::Text { text, origin, .. } if text.trim() == "Calibri" => Some(pt(origin.y)),
            _ => None,
        });
        near("Calibri baseline".into(), found, 85.79 + 37.20);
    }
    assert!(bare.diagnostics.iter().any(|d| d.message.contains("SmartArt without a stored drawing")), "the undrawn SmartArt is reported");
    assert!(misses.is_empty(), "{misses:#?}");
}

/// A row inside a vertical merge that straddles the page bottom (`tests/word-oracle/vmerge_split_cases.py`, word-layout-model.md
/// §4.36, record 407): Word splits it by its lines as an ordinary row, unless it is cantSplit or none of a cell's lines fits; its rest
/// starts the next page at the top inset, a merged cell's text goes on beside it, and a centred cell's line is centred in the first
/// piece.
#[test]
fn a_row_inside_a_vertical_merge_splits_by_its_lines_as_word_splits_it() {
    // (h, merged paragraphs, cantSplit, cell margin twips, centred) as in the oracle.
    fn document(h: u32, mtext: u32, cant: bool, mar: u32, center: bool) -> Vec<u8> {
        let para = |text: &str| format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>");
        let cell = |width: u32, paras: String, merge: &str, valign: &str| format!(r#"<w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/>{merge}{valign}</w:tcPr>{paras}</w:tc>"#);
        let mut rows = String::new();
        for k in 1..=4 {
            let c1 = if k == 1 {
                let paras = if mtext > 0 { (1..=mtext).map(|i| para(&format!("m{i}"))).collect() } else { para("M") };
                cell(1500, paras, r#"<w:vMerge w:val="restart"/>"#, "")
            } else {
                cell(1500, "<w:p/>".into(), "<w:vMerge/>", "")
            };
            let c2 = cell(3000, if k == 2 { (1..=6).map(|i| para(&format!("a{i}"))).collect() } else { para(&format!("r{k}")) }, "", "");
            let c3 = if k == 2 && center { cell(1500, para("C"), "", r#"<w:vAlign w:val="center"/>"#) } else { cell(1500, para(&format!("x{k}")), "", "") };
            let trpr = if k == 2 && cant { "<w:trPr><w:cantSplit/></w:trPr>" } else { "" };
            rows.push_str(&format!("<w:tr>{trpr}{c1}{c2}{c3}</w:tr>"));
        }
        let border: String = ["top", "left", "bottom", "right", "insideH", "insideV"].iter().map(|s| format!(r#"<w:{s} w:val="single" w:sz="4" w:space="0" w:color="000000"/>"#)).collect();
        let body = format!(
            r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="{}" w:lineRule="exact"/></w:pPr></w:p><w:tbl><w:tblPr><w:tblW w:w="6000" w:type="dxa"/><w:tblLayout w:type="fixed"/><w:tblBorders>{border}</w:tblBorders><w:tblCellMar><w:top w:w="{mar}" w:type="dxa"/><w:left w:w="100" w:type="dxa"/><w:bottom w:w="{mar}" w:type="dxa"/><w:right w:w="100" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid><w:gridCol w:w="1500"/><w:gridCol w:w="3000"/><w:gridCol w:w="1500"/></w:tblGrid>{rows}</w:tbl>{}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>"#,
            h * 20,
            para("END")
        );
        let styles = format!(
            r#"{XML_HEAD}<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:widowControl w:val="0"/><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let mut package = Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
        package.set_part("word/document.xml", format!("{XML_HEAD}<w:document {W}><w:body>{body}</w:body></w:document>").into_bytes()).unwrap();
        package.set_part("word/styles.xml", styles.into_bytes()).unwrap();
        package.encode().unwrap()
    }
    // (case, document, line, Word page, Word baseline)
    let cases: Vec<(&str, (u32, u32, bool, u32, bool), &str, u32, f64)> = vec![
        ("vm_h590", (590, 0, false, 0, false), "a1", 1, 688.06),
        ("vm_h590", (590, 0, false, 0, false), "a3", 1, 715.68),
        ("vm_h590", (590, 0, false, 0, false), "a4", 2, 83.66),
        ("vm_h590", (590, 0, false, 0, false), "r3", 2, 125.54),
        ("mtext_h590", (590, 8, false, 0, false), "m4", 1, 715.2),
        ("mtext_h590", (590, 8, false, 0, false), "m5", 2, 83.66),
        ("mtext_h590", (590, 8, false, 0, false), "r3", 2, 125.54),
        ("center_h590", (590, 0, false, 0, true), "C", 1, 701.88),
        ("mar_h585", (585, 0, false, 57, false), "a3", 2, 86.54),
        ("mar_h585", (585, 0, false, 57, false), "r3", 2, 147.98),
        ("cant_h590", (590, 0, true, 0, false), "a1", 2, 83.66),
        ("one_h620", (620, 0, false, 0, false), "a1", 2, 83.66),
    ];
    let mut misses = Vec::new();
    for (name, (h, mtext, cant, mar, center), key, page, y) in cases {
        let Some(scene) = product_scene(&document(h, mtext, cant, mar, center)) else { return };
        let found = scene.pages.iter().enumerate().find_map(|(index, p)| {
            p.primitives.iter().find_map(|primitive| match primitive {
                Primitive::Text { text, origin, .. } if text.trim() == key => Some((index as u32 + 1, origin.y as f64 / EMU_PER_PT as f64)),
                _ => None,
            })
        });
        match found {
            Some((p, b)) if p == page && (b - y).abs() < 0.5 => {}
            other => misses.push(format!("{name} {key}: product {other:?}, Word ({page}, {y:.2})")),
        }
    }
    assert!(misses.is_empty(), "{misses:#?}");
}

/// A table row with an at-least height (`w:trHeight`) that straddles the page bottom (`tests/word-oracle/min_row_split_cases.py`,
/// word-layout-model.md §4.37, record 408): Word moves it whole when its at-least height and cell margins do not fit below its top,
/// whatever its lines, and otherwise splits it with every piece at least that tall inside its margins; in and out of a vertical merge.
#[test]
fn a_row_with_an_at_least_height_splits_or_moves_as_word_does() {
    // (lines in row 2, at-least pt, column 1 merged, top and bottom cell margin twips) as in the oracle, H = 590.
    fn document(n: u32, least: u32, merged: bool, mar: u32) -> Vec<u8> {
        let para = |text: &str| format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>");
        let cell = |width: u32, paras: String, merge: &str| format!(r#"<w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/>{merge}</w:tcPr>{paras}</w:tc>"#);
        let mut rows = String::new();
        for k in 1..=4 {
            let c1 = match (merged, k) {
                (true, 1) => cell(1500, para("M"), r#"<w:vMerge w:val="restart"/>"#),
                (true, _) => cell(1500, "<w:p/>".into(), "<w:vMerge/>"),
                _ => cell(1500, para(&format!("m{k}")), ""),
            };
            let c2 = cell(3000, if k == 2 { (1..=n).map(|i| para(&format!("a{i}"))).collect() } else { para(&format!("r{k}")) }, "");
            let c3 = cell(1500, para(&format!("x{k}")), "");
            let trpr = if k == 2 && least > 0 { format!(r#"<w:trPr><w:trHeight w:val="{}" w:hRule="atLeast"/></w:trPr>"#, least * 20) } else { String::new() };
            rows.push_str(&format!("<w:tr>{trpr}{c1}{c2}{c3}</w:tr>"));
        }
        let border: String = ["top", "left", "bottom", "right", "insideH", "insideV"].iter().map(|s| format!(r#"<w:{s} w:val="single" w:sz="4" w:space="0" w:color="000000"/>"#)).collect();
        let body = format!(
            r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="11800" w:lineRule="exact"/></w:pPr></w:p><w:tbl><w:tblPr><w:tblW w:w="6000" w:type="dxa"/><w:tblLayout w:type="fixed"/><w:tblBorders>{border}</w:tblBorders><w:tblCellMar><w:top w:w="{mar}" w:type="dxa"/><w:left w:w="100" w:type="dxa"/><w:bottom w:w="{mar}" w:type="dxa"/><w:right w:w="100" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid><w:gridCol w:w="1500"/><w:gridCol w:w="3000"/><w:gridCol w:w="1500"/></w:tblGrid>{rows}</w:tbl>{}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>"#,
            para("END")
        );
        let styles = format!(
            r#"{XML_HEAD}<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:widowControl w:val="0"/><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let mut package = Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
        package.set_part("word/document.xml", format!("{XML_HEAD}<w:document {W}><w:body>{body}</w:body></w:document>").into_bytes()).unwrap();
        package.set_part("word/styles.xml", styles.into_bytes()).unwrap();
        package.encode().unwrap()
    }
    // (case, (n, least, merged, margin), line, Word page, Word baseline)
    let cases: Vec<(&str, (u32, u32, bool, u32), &str, u32, f64)> = vec![
        ("n4_min30", (4, 30, false, 0), "a3", 1, 715.68),
        ("n4_min30", (4, 30, false, 0), "r3", 2, 114.14),
        ("n4_min40", (4, 40, false, 0), "r3", 2, 124.22),
        ("n4_min45", (4, 45, false, 0), "a1", 2, 83.66),
        ("n8_min60", (8, 60, false, 0), "a1", 2, 83.66),
        ("n8_min60", (8, 60, false, 0), "r3", 2, 194.54),
        ("vm_n4_min30", (4, 30, true, 0), "r3", 2, 114.14),
        ("vm_n4_min45", (4, 45, true, 0), "a1", 2, 83.66),
        ("mar_min30", (4, 30, false, 57), "r3", 2, 122.78),
        ("mar_min34", (4, 34, false, 57), "a1", 2, 86.54),
    ];
    let mut misses = Vec::new();
    for (name, (n, least, merged, mar), key, page, y) in cases {
        let Some(scene) = product_scene(&document(n, least, merged, mar)) else { return };
        let found = scene.pages.iter().enumerate().find_map(|(index, p)| {
            p.primitives.iter().find_map(|primitive| match primitive {
                Primitive::Text { text, origin, .. } if text.trim() == key => Some((index as u32 + 1, origin.y as f64 / EMU_PER_PT as f64)),
                _ => None,
            })
        });
        match found {
            Some((p, b)) if p == page && (b - y).abs() < 0.5 => {}
            other => misses.push(format!("{name} {key}: product {other:?}, Word ({page}, {y:.2})")),
        }
    }
    assert!(misses.is_empty(), "{misses:#?}");
}

/// A centred or bottom cell merged over rows that a page break divides (`tests/word-oracle/vmerge_center_cases.py`,
/// word-layout-model.md §4.38, record 409): Word aligns the lines the part above the break keeps in that part, not in the whole
/// merged cell, and the lines that do not fit go on at the top of the cell on the next page.
#[test]
fn a_merged_cell_divided_by_a_page_break_aligns_its_text_in_its_part_as_word_does() {
    // (rows, paragraphs, alignment, break after row K) as in the oracle.
    fn document(rows_n: u32, paras: u32, align: &str, k: u32) -> Vec<u8> {
        let para = |text: &str| format!("<w:p><w:r><w:t>{text}</w:t></w:r></w:p>");
        let h = if k == 0 { 100.0 } else { ((648.0 - 13.8 * k as f64 - 5.0 - 0.5 * k as f64) * 10.0_f64).round() / 10.0 };
        let mut rows = String::new();
        for r in 1..=rows_n {
            let c1 = if r == 1 {
                let text: String = (1..=paras).map(|i| para(&format!("c{i}"))).collect();
                format!(r#"<w:tc><w:tcPr><w:tcW w:w="1500" w:type="dxa"/><w:vMerge w:val="restart"/><w:vAlign w:val="{align}"/></w:tcPr>{text}</w:tc>"#)
            } else {
                r#"<w:tc><w:tcPr><w:tcW w:w="1500" w:type="dxa"/><w:vMerge/></w:tcPr><w:p/></w:tc>"#.to_string()
            };
            rows.push_str(&format!(r#"<w:tr>{c1}<w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr>{}</w:tc></w:tr>"#, para(&format!("r{r}"))));
        }
        let border: String = ["top", "left", "bottom", "right", "insideH", "insideV"].iter().map(|s| format!(r#"<w:{s} w:val="single" w:sz="4" w:space="0" w:color="000000"/>"#)).collect();
        let body = format!(
            r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="{}" w:lineRule="exact"/></w:pPr></w:p><w:tbl><w:tblPr><w:tblW w:w="4500" w:type="dxa"/><w:tblLayout w:type="fixed"/><w:tblBorders>{border}</w:tblBorders><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="100" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="100" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid><w:gridCol w:w="1500"/><w:gridCol w:w="3000"/></w:tblGrid>{rows}</w:tbl>{}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>"#,
            (h * 20.0).round() as i64,
            para("END")
        );
        let styles = format!(
            r#"{XML_HEAD}<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:widowControl w:val="0"/><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let mut package = Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
        package.set_part("word/document.xml", format!("{XML_HEAD}<w:document {W}><w:body>{body}</w:body></w:document>").into_bytes()).unwrap();
        package.set_part("word/styles.xml", styles.into_bytes()).unwrap();
        package.encode().unwrap()
    }
    // (case, (rows, paragraphs, alignment, K), line, Word page, Word baseline)
    let cases: Vec<(&str, (u32, u32, &str, u32), &str, u32, f64)> = vec![
        ("c_k0", (6, 3, "center", 0), "c1", 1, 205.58),
        ("c_k4", (6, 3, "center", 4), "c1", 1, 677.26),
        ("c_r10_k4", (10, 3, "center", 4), "c3", 1, 704.88),
        ("bottom_k4", (6, 3, "bottom", 4), "c1", 1, 684.82),
        ("c_p1_k2", (6, 1, "center", 2), "c1", 1, 705.36),
        ("c_k2", (6, 3, "center", 2), "c1", 1, 698.4),
        ("c_k2", (6, 3, "center", 2), "c3", 2, 83.66),
    ];
    let mut misses = Vec::new();
    for (name, (rows_n, paras, align, k), key, page, y) in cases {
        let Some(scene) = product_scene(&document(rows_n, paras, align, k)) else { return };
        let found = scene.pages.iter().enumerate().find_map(|(index, p)| {
            p.primitives.iter().find_map(|primitive| match primitive {
                Primitive::Text { text, origin, .. } if text.trim() == key => Some((index as u32 + 1, origin.y as f64 / EMU_PER_PT as f64)),
                _ => None,
            })
        });
        match found {
            Some((p, b)) if p == page && (b - y).abs() < 0.5 => {}
            other => misses.push(format!("{name} {key}: product {other:?}, Word ({page}, {y:.2})")),
        }
    }
    assert!(misses.is_empty(), "{misses:#?}");
}

/// Reduced NTS table, Word 16.0.10417 Korean PDF (word-corpus-roundtrip.md, record 335).
#[test]
fn word_16_one_dot_leader_rows_take_the_substitute_faces_height() {
    if !Product::new().has_fonts("one dot leader", &["Batang", "Malgun Gothic", "MS Gothic", "HCR Batang"]) {
        return;
    }
    let w = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
    let rows = ["․", "․", "․", "․", "․", "․", "․", "■", "■"].map(|mark| format!(
        r#"<w:tr><w:tc><w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:rPr><w:rFonts w:ascii="함초롬바탕" w:eastAsia="함초롬바탕"/><w:sz w:val="20"/></w:rPr><w:t>{mark}</w:t></w:r><w:r><w:rPr><w:rFonts w:ascii="신명 중명조" w:eastAsia="신명 중명조"/><w:sz w:val="20"/></w:rPr><w:t xml:space="preserve"> 신청인의 사업</w:t></w:r></w:p></w:tc></w:tr>"#
    )).concat();
    let params = serde_json::json!({"parts": {
        "document": format!(r#"<w:document {w}><w:body><w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid>{rows}</w:tbl><w:sectPr/></w:body></w:document>"#),
        "settings": format!(r#"<w:settings {w}><w:compat><w:spaceForUL/><w:balanceSingleByteDoubleByteWidth/><w:doNotLeaveBackslashAlone/><w:ulTrailSpace/><w:doNotExpandShiftReturn/><w:adjustLineHeightInTable/><w:useFELayout/></w:compat></w:settings>"#),
        "styles": format!(r#"<w:styles {w}/>"#)
    }});
    let Some(scene) = product_scene(&hwp_form_case("nts", &params)) else { return };
    let mut positions = Vec::new();
    for primitive in &scene.pages[0].primitives {
        if let Primitive::Text { origin, text, shaped, .. } = primitive {
            let face = match text.as_str() {
                "․" => "MS Gothic",
                "■" => "Malgun Gothic",
                _ => continue,
            };
            assert!(shaped.fonts_used.iter().any(|f| designllm_render::face_matches_family(f, face)));
            positions.push(pt(origin.y));
        }
    }
    let word = [95.90, 108.86, 121.94, 134.90, 147.98, 160.94, 173.90, 189.74, 207.02];
    assert_eq!(positions.len(), word.len());
    for (y, expected) in positions.iter().zip(word) {
        assert!((y - positions[0] - (expected - word[0])).abs() < 0.5, "{positions:?}");
    }
}

#[test]
fn word_16_auto_space_uses_the_left_runs_spacing_across_a_style_boundary() {
    if !Product::new().has_fonts("auto space across runs", &["Malgun Gothic"]) {
        return;
    }
    let w = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
    for (balance, width) in [("<w:balanceSingleByteDoubleByteWidth/>", 10.08), ("", 11.28)] {
        let params = serde_json::json!({"parts": {
            "document": format!(r#"<w:document {w}><w:body><w:p><w:r><w:rPr><w:spacing w:val="-20"/></w:rPr><w:t>漢</w:t></w:r><w:r><w:t>a</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#),
            "settings": format!(r#"<w:settings {w}><w:compat>{balance}</w:compat></w:settings>"#),
            "styles": format!(r#"<w:styles {w}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Malgun Gothic" w:eastAsia="Malgun Gothic"/><w:sz w:val="20"/></w:rPr></w:rPrDefault></w:docDefaults></w:styles>"#)
        }});
        let Some(text) = product_graphemes13(&hwp_form_case("split", &params)) else { return };
        assert!((text[1].1 - text[0].1 - width).abs() < 0.2, "{text:?}");
    }
}
