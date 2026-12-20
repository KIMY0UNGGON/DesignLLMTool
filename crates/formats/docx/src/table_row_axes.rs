//! Table row geometry against Word 16 (tests/word-oracle/table_row_cases.py).
//!
//! The oracle writes a table of N one-line rows between two paragraphs and a control with the same paragraphs and the rows as
//! plain paragraphs. The values here are Word's PDF baselines (0.01 pt), reduced to the same three numbers as the script:
//! `pitch` (mean row-to-row distance), `lead` (first row minus BEFORE) and `tail` (AFTER minus last row), each minus the control.
//! The product's line tops are compared the same way. Only single-line rules are compared: an exact or 1.5 line spacing moves
//! the baseline inside a line, which the line tops here do not carry.
use std::collections::BTreeMap;

use designllm_contracts::{Primitive, EMU_PER_PT};
use designllm_flow as flow;
use designllm_package::Package;

use crate::engine::document_of;
use crate::word_axes::{Assets, Product};

#[derive(Clone, Copy)]
struct Cfg {
    korean: bool,
    malgun: bool,
    /// Border size in eighths of a point; None is a table with no borders.
    border: Option<u32>,
    /// Top and bottom cell margin in twips (`tblCellMar`); None keeps the table style's 0.
    cellmar: Option<i64>,
    /// The table style sets the cell paragraph spacing (`TableGrid` has `after=0 line=240`).
    table_ppr: bool,
    /// Document default paragraph spacing after, in twips.
    doc_after: i64,
    /// Two columns; the second column of each row has two lines.
    two_cols: bool,
}

impl Cfg {
    fn base() -> Cfg {
        Cfg { korean: false, malgun: false, border: Some(4), cellmar: None, table_ppr: true, doc_after: 0, two_cols: false }
    }
}

const W_NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
const TEXT_W: i64 = 11906 - 2 * 1440;

fn font(cfg: Cfg) -> &'static str {
    if cfg.malgun { "Malgun Gothic" } else { "Times New Roman" }
}

fn cell_text(cfg: Cfg, row: usize, col: usize, part: &str) -> String {
    let stem = format!("R{row:02}C{col}{part}");
    if cfg.korean { format!("한글 {stem}") } else { stem }
}

fn para(text: &str) -> String {
    format!(r#"<w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
}

fn plain(text: &str) -> String {
    format!(r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#)
}

fn table_styles() -> String {
    let edges = ["top", "left", "bottom", "right", "insideH", "insideV"];
    let mut out = String::new();
    // Size 4 is TableGrid itself, defined in `styles()` with its pPr; it is not redefined here.
    for size in [2u32, 8, 12, 18] {
        let id = format!("TableGrid{size}");
        let b: String = edges.iter().map(|e| format!(r#"<w:{e} w:val="single" w:sz="{size}" w:space="0" w:color="auto"/>"#)).collect();
        out += &format!(r#"<w:style w:type="table" w:styleId="{id}"><w:name w:val="{id}"/><w:basedOn w:val="TableNormal"/><w:tblPr><w:tblBorders>{b}</w:tblBorders></w:tblPr></w:style>"#);
    }
    out
}

fn styles(cfg: Cfg) -> String {
    let f = font(cfg);
    let table_pp = if cfg.table_ppr { r#"<w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>"# } else { "" };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="{f}" w:hAnsi="{f}" w:eastAsia="{f}" w:cs="{f}"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:before="0" w:after="{after}" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style><w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/>{table_pp}<w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:left w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:right w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="auto"/></w:tblBorders></w:tblPr></w:style>{more}</w:styles>"#,
        after = cfg.doc_after,
        more = table_styles(),
    )
}

fn document(cfg: Cfg, rows: usize, table: bool) -> String {
    let mut body = para("BEFORE");
    if table {
        let cols: usize = if cfg.two_cols { 2 } else { 1 };
        let width = TEXT_W / cols as i64;
        let grid: String = (0..cols).map(|_| format!(r#"<w:gridCol w:w="{width}"/>"#)).collect();
        let mut tblpr = match cfg.border {
            Some(4) => r#"<w:tblStyle w:val="TableGrid"/>"#.to_owned(),
            Some(size) => format!(r#"<w:tblStyle w:val="TableGrid{size}"/>"#),
            None => String::new(),
        };
        tblpr += r#"<w:tblW w:w="0" w:type="auto"/>"#;
        if let Some(m) = cfg.cellmar {
            tblpr += &format!(r#"<w:tblCellMar><w:top w:w="{m}" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="{m}" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar>"#);
        }
        let mut trs = String::new();
        for r in 1..=rows {
            let mut tcs = String::new();
            for c in 1..=cols {
                let paras = if cfg.two_cols && c == 2 {
                    para(&cell_text(cfg, r, c, "a")) + &para(&cell_text(cfg, r, c, "b"))
                } else {
                    para(&cell_text(cfg, r, c, ""))
                };
                tcs += &format!(r#"<w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/></w:tcPr>{paras}</w:tc>"#);
            }
            trs += &format!("<w:tr>{tcs}</w:tr>");
        }
        body += &format!("<w:tbl><w:tblPr>{tblpr}</w:tblPr><w:tblGrid>{grid}</w:tblGrid>{trs}</w:tbl>");
    } else {
        // The control: one plain paragraph with no spacing per line of each row (the tallest cell has two lines in the two-column
        // case), as the oracle's control does.
        for r in 1..=rows {
            body += &plain(&cell_text(cfg, r, 1, ""));
            if cfg.two_cols {
                body += &plain(&cell_text(cfg, r, 2, "b"));
            }
        }
    }
    body += &para("AFTER");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {W_NS}><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="31680"/><w:pgMar w:top="1440" w:right="1440" w:bottom="720" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    )
}

fn docx_bytes(cfg: Cfg, rows: usize, table: bool) -> Vec<u8> {
    package_bytes(document(cfg, rows, table), styles(cfg), false)
}

/// The DOCX package with the given document and style parts. `compat15` adds the settings part of the script's header-page
/// documents (`write_pages_docx`: compatibility mode 15); the other documents of the script have no settings part.
fn package_bytes(document: String, styles: String, compat15: bool) -> Vec<u8> {
    let (settings_type, settings_rel) = if compat15 {
        (
            r#"<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>"#,
            r#"<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>"#,
        )
    } else {
        ("", "")
    };
    let mut parts: Vec<(&str, String)> = vec![
        ("[Content_Types].xml", format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>{settings_type}</Types>"#)),
        ("_rels/.rels", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#.to_owned()),
        ("word/_rels/document.xml.rels", format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>{settings_rel}</Relationships>"#)),
        ("word/document.xml", document),
        ("word/styles.xml", styles),
    ];
    if compat15 {
        parts.push(("word/settings.xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:defaultTabStop w:val="720"/><w:characterSpacingControl w:val="doNotCompress"/><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#.to_owned()));
    }
    let mut package = Package::new();
    for (name, xml) in parts {
        package.set_part(name, xml.into_bytes()).unwrap();
    }
    package.encode().unwrap()
}

/// Word's numbers (pt) of one case, as the oracle script prints them: the mean row pitch over all rows, and the lead, tail and
/// table extra measured against the control.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Geometry {
    pitch: f64,
    lead: f64,
    tail: f64,
}

/// The line tops of BEFORE, the rows' first column and AFTER on page 1 of the product, in pt.
fn tops(product: &Product, cfg: Cfg, rows: usize, table: bool) -> Option<(f64, Vec<f64>, f64)> {
    let assets = Assets::default();
    let artifact = product.open(&docx_bytes(cfg, rows, table), &assets).ok()?;
    let scene = product.layout(&artifact, &assets).ok()?;
    let mut marker_of: BTreeMap<String, String> = BTreeMap::new();
    flow::tree::for_each_paragraph(document_of(&artifact).ok()?, |p| {
        let text = flow::logical_text(p);
        let text = text.trim();
        let key = if text == "BEFORE" || text == "AFTER" {
            Some(text.to_owned())
        } else {
            (1..=rows).map(|r| format!("R{r:02}C1")).find(|m| text.ends_with(m.as_str()))
        };
        if let Some(key) = key {
            marker_of.insert(p.id.clone(), key);
        }
    });
    let mut found: BTreeMap<String, f64> = BTreeMap::new();
    for region in &scene.pages.first()?.source_map {
        let Some(range) = region.logical_range.as_ref() else { continue };
        if let Some(key) = marker_of.get(&range.paragraph_id) {
            found.entry(key.clone()).or_insert(region.bounds.y as f64 / EMU_PER_PT as f64);
        }
    }
    let row_tops = (1..=rows).map(|r| found.get(&format!("R{r:02}C1")).copied()).collect::<Option<Vec<f64>>>()?;
    Some((*found.get("BEFORE")?, row_tops, *found.get("AFTER")?))
}

fn geometry(product: &Product, cfg: Cfg, rows: usize) -> Option<Geometry> {
    let (before, row_tops, after) = tops(product, cfg, rows, true)?;
    let (c_before, c_rows, c_after) = tops(product, cfg, rows, false)?;
    let last = *row_tops.last()?;
    let c_last = *c_rows.last()?;
    let pitch = if rows > 1 { (last - row_tops[0]) / (rows - 1) as f64 } else { 0.0 };
    let c_pitch = if rows > 1 { (c_last - c_rows[0]) / (rows - 1) as f64 } else { 0.0 };
    Some(Geometry {
        pitch: pitch - c_pitch,
        lead: (row_tops[0] - before) - (c_rows[0] - c_before),
        tail: (after - last) - (c_after - c_last),
    })
}

/// Word 16 measurements (tests/word-oracle/table_row_cases.py, run 2026-12-15), as extras over the control. `pitch` is the mean
/// of 20 rows, so its tolerance is small; `lead` and `tail` are noisy by about 0.1 pt in Word, so their tolerance is wider.
const PITCH_TOL: f64 = 0.03;
const EDGE_TOL: f64 = 0.12;

fn word_cases() -> Vec<(&'static str, Cfg, f64, f64, f64)> {
    let base = Cfg::base();
    vec![
        // name, config, Word pitch extra over the control's line, Word lead extra, Word tail extra (20 rows)
        ("tnr_sz4", base, 0.50, 0.48, 0.48),
        ("ko_malgun_sz4", Cfg { korean: true, malgun: true, ..base }, 0.50, 0.48, 0.48),
        ("no_borders", Cfg { border: None, ..base }, 0.0, 0.0, 0.0),
        ("sz2", Cfg { border: Some(2), ..base }, 0.25, 0.24, 0.36),
        ("sz8", Cfg { border: Some(8), ..base }, 1.00, 0.96, 1.08),
        ("sz12", Cfg { border: Some(12), ..base }, 1.50, 1.44, 1.44),
        ("sz18", Cfg { border: Some(18), ..base }, 2.25, 2.28, 2.28),
        ("cellmar_100", Cfg { cellmar: Some(100), ..base }, 10.50, 5.52, 5.52),
        ("doc_after_160_no_table_ppr", Cfg { table_ppr: false, doc_after: 160, ..base }, 8.50, 0.48, 8.52),
        ("two_cols_mixed", Cfg { two_cols: true, ..base }, 0.50, 0.48, 0.48),
    ]
}

#[test]
fn table_rows_match_word_16() {
    let product = Product::new();
    if !product.layout_fonts {
        eprintln!("table_rows_match_word_16 skipped: Times New Roman and Malgun Gothic are needed");
        return;
    }
    let mut failures = Vec::new();
    for (name, cfg, pitch, lead, tail) in word_cases() {
        let rows = 20;
        let Some(g) = geometry(&product, cfg, rows) else {
            failures.push(format!("{name}: no layout"));
            continue;
        };
        if (g.pitch - pitch).abs() > PITCH_TOL {
            failures.push(format!("{name}: pitch extra product {:.3}, Word {:.3}", g.pitch, pitch));
        }
        if (g.lead - lead).abs() > EDGE_TOL {
            failures.push(format!("{name}: lead extra product {:.3}, Word {:.3}", g.lead, lead));
        }
        if (g.tail - tail).abs() > EDGE_TOL {
            failures.push(format!("{name}: tail extra product {:.3}, Word {:.3}", g.tail, tail));
        }
    }
    assert!(failures.is_empty(), "table row geometry differs from Word:\n{}", failures.join("\n"));
}

/// Measurement-only helper, not a check: lays out every `*.docx` of `DLT_SPLIT_MANIFEST` (a directory written by
/// tests/word-oracle/table_split_gen.py gen) and appends each marked line as `{"id","t","page","y"}` to `DLT_SPLIT_OUT`. `y` is the product's
/// text origin (pt from the page top). Run with `cargo test -- --ignored product_split_lines`.
#[test]
#[ignore = "measurement helper for the split-row study; writes DLT_SPLIT_OUT"]
fn product_split_lines() {
    let (Some(dir), Some(out)) = (std::env::var_os("DLT_SPLIT_MANIFEST"), std::env::var_os("DLT_SPLIT_OUT")) else { return };
    let product = Product::new();
    let mut file = std::fs::File::create(out).unwrap();
    let mut names: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "docx")).collect();
    names.sort();
    for path in names {
        let id = path.file_stem().unwrap().to_string_lossy().into_owned();
        let bytes = std::fs::read(&path).unwrap();
        let assets = Assets::default();
        let artifact = product.open(&bytes, &assets).unwrap();
        let scene = product.layout(&artifact, &assets).unwrap();
        let mut lines = Vec::new();
        for page in &scene.pages {
            for primitive in &page.primitives {
                if let Primitive::Text { origin, text, .. } = primitive {
                    let t = text.trim();
                    let marked = t == "AFTER" || t == "H01" || (t.len() == 3 && t.starts_with('B')) || (t.len() == 7 && t.starts_with('R') && t.as_bytes()[3] == b'L');
                    if marked {
                        lines.push(serde_json::json!({"t": t, "page": page.page_index + 1, "y": origin.y as f64 / EMU_PER_PT as f64}));
                    }
                }
            }
        }
        use std::io::Write;
        writeln!(file, "{}", serde_json::json!({"id": id, "lines": lines})).unwrap();
    }
}

/// Word 16 in compatibility mode 15 (`tests/word-oracle/table_row_cases.py --header-pages`, run 2026-12-15): the first line of R01,
/// R02, R03 and AFTER as (page, baseline pt) for every occurrence. A repeated header is listed on each page it is repeated on. Each
/// case is a table after `before` paragraphs on A4, with 8 pt paragraph spacing; row 2 has `lines` lines, rows 1 and 3 one line.
struct PageCase { name: &'static str, korean: bool, before: usize, lines: usize, header: bool, cant: bool, marks: [&'static [(usize, f64)]; 4] }

const PAGE_CASES: &[PageCase] = &[
    PageCase { name: "la/h/c/L03/B28", korean: false, before: 28, lines: 3, header: true, cant: true, marks: [&[(1, 694.18)], &[(1, 708.46)], &[(1, 750.34)], &[(1, 764.62)]] },
    PageCase { name: "la/h/c/L03/B30", korean: false, before: 30, lines: 3, header: true, cant: true, marks: [&[(2, 83.64)], &[(2, 97.94)], &[(2, 139.82)], &[(2, 154.22)]] },
    PageCase { name: "la/h/c/L20/B18", korean: false, before: 18, lines: 20, header: true, cant: true, marks: [&[(1, 476.11), (2, 83.64)], &[(1, 490.39)], &[(2, 97.94)], &[(2, 112.22)]] },
    PageCase { name: "la/h/c/L20/B20", korean: false, before: 20, lines: 20, header: true, cant: true, marks: [&[(2, 83.64)], &[(2, 97.94)], &[(2, 374.45)], &[(2, 388.73)]] },
    PageCase { name: "la/h/c/L38/B06", korean: false, before: 6, lines: 38, header: true, cant: true, marks: [&[(1, 214.46)], &[(1, 228.74)], &[(1, 753.70)], &[(2, 83.16)]] },
    PageCase { name: "la/h/c/L38/B08", korean: false, before: 8, lines: 38, header: true, cant: true, marks: [&[(2, 83.64)], &[(2, 97.94)], &[(2, 622.87)], &[(2, 637.15)]] },
    PageCase { name: "la/h/c/L60/B00", korean: false, before: 0, lines: 60, header: true, cant: true, marks: [&[(1, 83.64), (3, 83.64)], &[(2, 83.64)], &[(3, 236.42)], &[(3, 250.82)]] },
    PageCase { name: "la/h/c/L60/B02", korean: false, before: 2, lines: 60, header: true, cant: true, marks: [&[(2, 83.64), (4, 83.64)], &[(3, 83.64)], &[(4, 236.42)], &[(4, 250.82)]] },
    PageCase { name: "la/h/s/L60/B24", korean: false, before: 24, lines: 60, header: true, cant: false, marks: [&[(1, 606.91), (2, 83.64), (3, 83.64)], &[(1, 621.19)], &[(3, 97.94)], &[(3, 112.22)]] },
    PageCase { name: "la/n/c/L60/B00", korean: false, before: 0, lines: 60, header: false, cant: true, marks: [&[(1, 83.64)], &[(2, 83.64)], &[(3, 222.14)], &[(3, 236.42)]] },
    PageCase { name: "ko/h/c/L03/B21", korean: true, before: 21, lines: 3, header: true, cant: true, marks: [&[(1, 691.90), (2, 87.98)], &[(1, 713.14)], &[(2, 109.22)], &[(2, 130.46)]] },
    PageCase { name: "ko/h/c/L20/B09", korean: true, before: 9, lines: 20, header: true, cant: true, marks: [&[(1, 346.85), (2, 87.98)], &[(1, 368.09)], &[(2, 109.22)], &[(2, 130.46)]] },
    PageCase { name: "ko/h/c/L37/B03", korean: true, before: 3, lines: 37, header: true, cant: true, marks: [&[(2, 87.98), (4, 87.98)], &[(3, 87.98)], &[(4, 192.74)], &[(4, 213.98)]] },
];

/// Largest difference between a product baseline and Word's (pt). Word's PDF baselines sit 0.3 to 0.4 pt below the product's
/// origin on every line measured here (the cause is not measured); the page and the order of the lines match exactly.
const PAGE_TOL: f64 = 0.5;

/// The DOCX of one page case (see [`PageCase`]).
fn page_case_docx(case: &PageCase) -> Vec<u8> {
    let cfg = Cfg { korean: case.korean, malgun: case.korean, doc_after: 160, ..Cfg::base() };
    let mut body: String = (1..=case.before).map(|k| para(&format!("B{k:02}"))).collect();
    let mut rows = String::new();
    for r in 1..=3usize {
        let lines = if r == 2 { case.lines } else { 1 };
        let mut trpr = String::new();
        if case.cant {
            trpr += "<w:cantSplit/>";
        }
        if case.header && r == 1 {
            trpr += "<w:tblHeader/>";
        }
        let trpr = if trpr.is_empty() { String::new() } else { format!("<w:trPr>{trpr}</w:trPr>") };
        let paras: String = (1..=lines).map(|k| plain(&format!("R{r:02}C1L{k:02}"))).collect();
        rows += &format!(r#"<w:tr>{trpr}<w:tc><w:tcPr><w:tcW w:w="{TEXT_W}" w:type="dxa"/></w:tcPr>{paras}</w:tc></w:tr>"#);
    }
    body += &format!(r#"<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="{TEXT_W}"/></w:tblGrid>{rows}</w:tbl>"#);
    body += &para("AFTER");
    let document = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {W_NS}><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    );
    package_bytes(document, styles(cfg), true)
}

/// The product's (page, baseline pt) of every line in `markers`, from the first page on.
fn page_marks(product: &Product, bytes: &[u8], markers: &[&str]) -> Option<Vec<(String, usize, f64)>> {
    let assets = Assets::default();
    let artifact = product.open(bytes, &assets).ok()?;
    let scene = product.layout(&artifact, &assets).ok()?;
    let mut out = Vec::new();
    for page in &scene.pages {
        for primitive in &page.primitives {
            if let Primitive::Text { origin, text, .. } = primitive {
                let text = text.trim();
                if markers.contains(&text) {
                    out.push((text.to_owned(), page.page_index as usize + 1, origin.y as f64 / EMU_PER_PT as f64));
                }
            }
        }
    }
    Some(out)
}

#[test]
fn table_header_rows_match_word_16() {
    let product = Product::new();
    if !product.layout_fonts {
        eprintln!("table_header_rows_match_word_16 skipped: Times New Roman and Malgun Gothic are needed");
        return;
    }
    let markers = ["R01C1L01", "R02C1L01", "R03C1L01", "AFTER"];
    let mut failures = Vec::new();
    for case in PAGE_CASES {
        let Some(found) = page_marks(&product, &page_case_docx(case), &markers) else {
            failures.push(format!("{}: no layout", case.name));
            continue;
        };
        for (k, marker) in markers.iter().enumerate() {
            let mut got: Vec<(usize, f64)> = found.iter().filter(|(m, _, _)| m == marker).map(|(_, page, y)| (*page, *y)).collect();
            got.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
            let want = case.marks[k];
            let same = got.len() == want.len() && got.iter().zip(want.iter()).all(|(g, w)| g.0 == w.0 && (g.1 - w.1).abs() <= PAGE_TOL);
            if !same {
                failures.push(format!("{} {marker}: product {got:?}, Word {want:?}", case.name));
            }
        }
    }
    assert!(failures.is_empty(), "header rows and page breaks differ from Word:\n{}", failures.join("\n"));
}

/// Word 16 PDF (2026-12-15, the `word_axes` case la many_rows/split/noheader/26, Times New Roman 12, TableGrid, 26 paragraphs of
/// 8 pt spacing before a 40-row table, A4): page 2 starts with R10 at its top (baseline 83.64), R11 at 97.94 and R12 at 112.22.
/// The gap after the first row of a continuing page is the standard row pitch (14.30), not 14.55: the product used to add the
/// border half of the page top to that row's height as well as its top.
#[test]
fn continuation_page_first_row_keeps_the_row_pitch() {
    let product = Product::new();
    if !product.layout_fonts {
        eprintln!("continuation_page_first_row_keeps_the_row_pitch skipped: Times New Roman is needed");
        return;
    }
    let cfg = Cfg { doc_after: 160, ..Cfg::base() };
    let mut body: String = (1..=26).map(|k| para(&format!("B{k:02}"))).collect();
    // Cells with spacing 0 written in each paragraph (as the oracle writes them), not from the table style.
    let rows: String = (1..=40).map(|r| format!(r#"<w:tr><w:tc><w:tcPr><w:tcW w:w="{TEXT_W}" w:type="dxa"/></w:tcPr>{}</w:tc></w:tr>"#, plain(&format!("R{r:02}C1")))).collect();
    body += &format!(r#"<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid><w:gridCol w:w="{TEXT_W}"/></w:tblGrid>{rows}</w:tbl>"#);
    body += &para("AFTER");
    let document = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {W_NS}><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    );
    let bytes = package_bytes(document, styles(cfg), true);
    let found = page_marks(&product, &bytes, &["B01", "B26", "R01C1", "R08C1", "R09C1", "R10C1", "R11C1", "R12C1"]).expect("layout");
    let line = |m: &str| found.iter().find(|(k, _, _)| k == m).map(|(_, page, y)| (*page, *y)).expect(m);
    assert!(line("R09C1").0 == 1 && line("R10C1").0 == 2, "page breaks differ: {found:?}");
    let (r10, r11, r12) = (line("R10C1").1, line("R11C1").1, line("R12C1").1);
    // The product's text origin sits 0.19 pt above Word's PDF baseline here (the origin offset of the page cases, not measured).
    assert!((r10 - 83.64).abs() <= 0.25, "R10 baseline {r10:.2}, Word 83.64");
    assert!(((r11 - r10) - 14.30).abs() <= PITCH_TOL, "R10 to R11 {:.2}, Word 14.30", r11 - r10);
    assert!(((r12 - r11) - 14.28).abs() <= PITCH_TOL, "R11 to R12 {:.2}, Word 14.28", r12 - r11);
}

// ---------------------------------------------------------------- widow and orphan control in a split row (record 265)

/// One case of tests/word-oracle/table_cell_widow_cases.py (`W_*`): row 2's first cell holds one paragraph of `n` lines joined by
/// `w:br` (after a one-line paragraph `R2P1` when `two`), a filler leaves room for `room` of them on page 1, and the document
/// defaults set widow control `widow` ("on", "off", or "omit" for none). `pages` are Word 16's pages of R2C2, R2P1 (0 when none),
/// R2L01.., and R3L01.
struct WidowCase {
    name: &'static str,
    n: usize,
    room: usize,
    widow: &'static str,
    two: bool,
    pages: &'static [usize],
}

#[rustfmt::skip]
const WIDOW_CASES: &[WidowCase] = &[
    WidowCase { name: "W_n3_r2_on", n: 3, room: 2, widow: "on", two: false, pages: &[2, 0, 2, 2, 2, 2] },
    WidowCase { name: "W_n3_r2_off", n: 3, room: 2, widow: "off", two: false, pages: &[1, 0, 1, 1, 2, 2] },
    WidowCase { name: "W_n3_r2_omit", n: 3, room: 2, widow: "omit", two: false, pages: &[2, 0, 2, 2, 2, 2] },
    WidowCase { name: "W_n3_r1_on", n: 3, room: 1, widow: "on", two: false, pages: &[2, 0, 2, 2, 2, 2] },
    WidowCase { name: "W_n3_r1_off", n: 3, room: 1, widow: "off", two: false, pages: &[1, 0, 1, 2, 2, 2] },
    WidowCase { name: "W_n2_r1_omit", n: 2, room: 1, widow: "omit", two: false, pages: &[2, 0, 2, 2, 2] },
    WidowCase { name: "W_n2_r1_off", n: 2, room: 1, widow: "off", two: false, pages: &[1, 0, 1, 2, 2] },
    WidowCase { name: "W_n5_r4_on", n: 5, room: 4, widow: "on", two: false, pages: &[1, 0, 1, 1, 1, 2, 2, 2] },
    WidowCase { name: "W_n5_r4_off", n: 5, room: 4, widow: "off", two: false, pages: &[1, 0, 1, 1, 1, 1, 2, 2] },
    WidowCase { name: "W_n5_r2_on", n: 5, room: 2, widow: "on", two: false, pages: &[1, 0, 1, 1, 2, 2, 2, 2] },
    WidowCase { name: "W_n5_r1_omit", n: 5, room: 1, widow: "omit", two: false, pages: &[2, 0, 2, 2, 2, 2, 2, 2] },
    WidowCase { name: "W_n4_r3_on", n: 4, room: 3, widow: "on", two: false, pages: &[1, 0, 1, 1, 2, 2, 2] },
    WidowCase { name: "W_n4_r3_off", n: 4, room: 3, widow: "off", two: false, pages: &[1, 0, 1, 1, 1, 2, 2] },
    WidowCase { name: "W_p2_n3_r3_on", n: 3, room: 3, widow: "on", two: true, pages: &[1, 1, 2, 2, 2, 2] },
    WidowCase { name: "W_p2_n3_r3_off", n: 3, room: 3, widow: "off", two: true, pages: &[1, 1, 1, 1, 2, 2] },
];

/// The DOCX of one widow case, as tests/word-oracle/table_cell_widow_cases.py writes it.
fn widow_case_docx(case: &WidowCase) -> Vec<u8> {
    const TBL_W: i64 = 11906 - 2 * 1440;
    let p = |lines: &[String]| format!("<w:p>{}</w:p>", lines.iter().map(|t| format!(r#"<w:r><w:t xml:space="preserve">{t}</w:t></w:r>"#)).collect::<Vec<_>>().join("<w:r><w:br/></w:r>"));
    let one = |t: &str| p(&[t.to_owned()]);
    let half = TBL_W / 2;
    let tc = |w: i64, content: &str| format!(r#"<w:tc><w:tcPr><w:tcW w:w="{w}" w:type="dxa"/></w:tcPr>{content}</w:tc>"#);
    let lines: Vec<String> = (1..=case.n).map(|k| format!("R2L{k:02}")).collect();
    let cell = if case.two { one("R2P1") + &p(&lines) } else { p(&lines) };
    let rows = [(one("R1L01"), one("R1C2")), (cell, one("R2C2")), (one("R3L01"), one("R3C2"))];
    let trs: String = rows.iter().map(|(a, b)| format!("<w:tr>{}{}</w:tr>", tc(half, a), tc(TBL_W - half, b))).collect();
    let borders: String = ["top", "left", "bottom", "right", "insideH", "insideV"].iter().map(|e| format!(r#"<w:{e} w:val="single" w:sz="4" w:space="0" w:color="auto"/>"#)).collect();
    let filler = 769.9 - 6.0 - 0.48 - 14.76 - 72.0 - 13.8 * case.room as f64;
    let fill = format!(r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="{}" w:lineRule="exact"/></w:pPr><w:r><w:t>FILL</w:t></w:r></w:p>"#, (filler * 20.0).round() as i64);
    let body = format!(
        r#"{fill}<w:tbl><w:tblPr><w:tblW w:w="{TBL_W}" w:type="dxa"/><w:tblBorders>{borders}</w:tblBorders></w:tblPr><w:tblGrid><w:gridCol w:w="{half}"/><w:gridCol w:w="{}"/></w:tblGrid>{trs}</w:tbl>{}"#,
        TBL_W - half,
        one("AFTER")
    );
    let document = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {W_NS}><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    );
    let widow = match case.widow {
        "on" => "<w:widowControl/>",
        "off" => r#"<w:widowControl w:val="0"/>"#,
        _ => "",
    };
    let styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/><w:szCs w:val="24"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr>{widow}<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    package_bytes(document, styles, true)
}

/// Word keeps widow and orphan control for a paragraph in a table cell where a row splits at a page bottom (record 265,
/// word-layout-model.md §4.3 CW): a cut that would leave one line of a paragraph on either page moves lines, and a cell that would keep
/// no line on the first page moves the whole row, its other cells too.
#[test]
fn split_row_cells_keep_widow_control_as_word_16() {
    let product = Product::new();
    if !product.layout_fonts {
        eprintln!("split_row_cells_keep_widow_control_as_word_16 skipped: Times New Roman is needed");
        return;
    }
    for case in WIDOW_CASES {
        let mut marks: Vec<String> = vec!["R2C2".into(), "R2P1".into()];
        marks.extend((1..=case.n).map(|k| format!("R2L{k:02}")));
        marks.push("R3L01".into());
        let names: Vec<&str> = marks.iter().map(String::as_str).collect();
        let found = page_marks(&product, &widow_case_docx(case), &names).unwrap_or_else(|| panic!("{}: no layout", case.name));
        let page_of = |mark: &str| found.iter().find(|(t, ..)| t == mark).map_or(0, |(_, page, _)| *page);
        let got: Vec<usize> = names.iter().map(|m| page_of(m)).collect();
        assert_eq!(got, case.pages, "{}: pages of {names:?}", case.name);
    }
}
