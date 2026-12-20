//! Word 16 paragraph borders and shading (docs/office/word-borders-model.md §2, case `bdr/one`): the document Word drew, and every
//! rectangle of its PDF. The product must paint the same colour as Word at the centre of each rectangle and just inside and just
//! outside each of its edges.
use designllm_contracts::{Primitive, RenderScene, EMU_PER_PT};
use designllm_package::Package;

use crate::word_axes::{Assets, Product};

/// Tolerance (pt): Word's PDF puts a border up to 0.26 pt off the line box it follows (word-borders-model.md §2).
const TOL: f64 = 0.3;
const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
const RPR: &str = r#"<w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/><w:sz w:val="22"/></w:rPr>"#;
const YELLOW: &str = r#"<w:shd w:val="clear" w:color="auto" w:fill="FFFF00"/>"#;
const GREY: &str = r#"<w:shd w:val="clear" w:color="auto" w:fill="D9D9D9"/>"#;
const INDENTS: &str = r#"<w:ind w:left="720" w:right="360"/>"#;

fn side(name: &str, sz: u32, space: u32) -> String {
    format!(r#"<w:{name} w:val="single" w:sz="{sz}" w:space="{space}" w:color="000000"/>"#)
}

fn framed(sz: u32, top_bottom: u32, left_right: u32, between: Option<u32>) -> String {
    let between = between.map_or(String::new(), |sz| side("between", sz, 1));
    format!("<w:pBdr>{}{}{}{}{between}</w:pBdr>", side("top", sz, top_bottom), side("left", sz, left_right), side("bottom", sz, top_bottom), side("right", sz, left_right))
}

fn para(text: &str, pbdr: &str, shd: &str, ind: &str, after: u32) -> String {
    format!(
        r#"<w:p><w:pPr>{pbdr}{shd}<w:spacing w:before="0" w:after="{after}" w:line="240" w:lineRule="auto"/>{ind}{RPR}</w:pPr><w:r>{RPR}<w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#
    )
}

fn run(text: &str, extra: &str) -> String {
    format!(r#"<w:r><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/>{extra}<w:sz w:val="22"/></w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

/// The document of `bdr/one` (tests/word-oracle/borders_model.py): Letter, 1 in margins, Arial 11 pt, no styles part.
fn document() -> Vec<u8> {
    let box4 = framed(4, 1, 4, None);
    let body = [
        para("plain0", "", "", "", 0),
        para("bottom1", &format!("<w:pBdr>{}</w:pBdr>", side("bottom", 4, 1)), "", "", 0),
        para("plain1", "", "", "", 0),
        para("boxtwo", &framed(8, 1, 4, None), "", INDENTS, 0),
        para("plain2", "", "", "", 0),
        para("joinA", &box4, "", "", 200),
        para("joinB", &box4, "", "", 200),
        para("plain3", "", "", "", 0),
        para("betA", &framed(4, 1, 4, Some(4)), "", "", 0),
        para("betB", &framed(4, 1, 4, Some(4)), "", "", 0),
        para("plain4", "", "", "", 0),
        para("shadeA", "", YELLOW, INDENTS, 200),
        para("shadeB", "", YELLOW, INDENTS, 200),
        para("plain5", "", "", "", 0),
        para("thick", &framed(24, 10, 10, None), GREY, "", 0),
        para("plain6", "", "", "", 0),
        format!(
            r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="360" w:lineRule="auto"/>{RPR}</w:pPr>{}{}{}{}{}</w:p>"#,
            run("aaa ", ""),
            run("SHADE", GREY),
            run(" bbb ", ""),
            run("BORD", r#"<w:bdr w:val="single" w:sz="4" w:space="0" w:color="000000"/>"#),
            run(" ccc", "")
        ),
    ]
    .concat();
    let sect = r#"<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>"#;
    let head = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
    let parts = [
        ("[Content_Types].xml", format!(r#"{head}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/></Types>"#)),
        ("_rels/.rels", format!(r#"{head}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#)),
        ("word/_rels/document.xml.rels", format!(r#"{head}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/></Relationships>"#)),
        ("word/settings.xml", format!(r#"{head}<w:settings {W}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#)),
        ("word/document.xml", format!("{head}<w:document {W}><w:body>{body}{sect}</w:body></w:document>")),
    ];
    let mut package = Package::new();
    for (name, xml) in parts {
        package.set_part(name, xml.into_bytes()).unwrap();
    }
    package.encode().unwrap()
}

/// Every rectangle of Word's PDF of `bdr/one` (pt: x0, y0, x1, y1, colour), in the order Word drew them.
const WORD: &[(f64, f64, f64, f64, &str)] = &[
    (70.584, 98.18, 541.564, 98.66, "#000000"),
    (101.66, 111.62, 102.62, 112.58, "#000000"),
    (102.62, 111.62, 527.52, 112.58, "#000000"),
    (527.52, 111.62, 528.48, 112.58, "#000000"),
    (101.66, 126.98, 102.62, 127.94, "#000000"),
    (102.62, 126.98, 527.52, 127.94, "#000000"),
    (527.52, 126.98, 528.48, 127.94, "#000000"),
    (101.66, 112.58, 102.62, 126.98, "#000000"),
    (527.52, 112.58, 528.48, 126.98, "#000000"),
    (66.144, 140.9, 66.624, 141.38, "#000000"),
    (66.624, 140.9, 545.524, 141.38, "#000000"),
    (545.52, 140.9, 546.0, 141.38, "#000000"),
    (66.144, 141.38, 66.624, 164.9, "#000000"),
    (545.52, 141.38, 546.0, 164.9, "#000000"),
    (66.144, 178.46, 66.624, 178.94, "#000000"),
    (66.624, 178.46, 545.524, 178.94, "#000000"),
    (545.52, 178.46, 546.0, 178.94, "#000000"),
    (66.144, 164.9, 66.624, 178.46, "#000000"),
    (545.52, 164.9, 546.0, 178.46, "#000000"),
    (66.144, 201.86, 66.624, 202.34, "#000000"),
    (66.624, 201.86, 545.524, 202.34, "#000000"),
    (545.52, 201.86, 546.0, 202.34, "#000000"),
    (66.144, 202.34, 66.624, 216.86, "#000000"),
    (545.52, 202.34, 546.0, 216.86, "#000000"),
    (66.144, 216.86, 66.624, 217.34, "#000000"),
    (66.624, 216.86, 545.524, 217.34, "#000000"),
    (545.52, 216.86, 546.0, 217.34, "#000000"),
    (66.144, 232.01, 66.624, 232.49, "#000000"),
    (66.624, 232.01, 545.524, 232.49, "#000000"),
    (545.52, 232.01, 546.0, 232.49, "#000000"),
    (66.144, 217.346, 66.624, 232.01, "#000000"),
    (545.52, 217.346, 546.0, 232.01, "#000000"),
    (106.58, 245.21, 523.56, 267.89, "#FFFF00"),
    (106.58, 267.89, 523.56, 280.49, "#FFFF00"),
    (60.624, 306.17, 551.524, 338.81, "#D9D9D9"),
    (57.624, 303.17, 60.624, 306.17, "#000000"),
    (60.624, 303.17, 551.524, 306.17, "#000000"),
    (551.52, 303.17, 554.52, 306.17, "#000000"),
    (57.624, 338.81, 60.624, 341.81, "#000000"),
    (60.624, 338.81, 551.524, 341.81, "#000000"),
    (551.52, 338.81, 554.52, 341.81, "#000000"),
    (57.624, 306.17, 60.624, 338.81, "#000000"),
    (551.52, 306.17, 554.52, 338.81, "#000000"),
];

/// The colour of the last rectangle of `rects` holding (x, y).
fn colour_at<'a>(rects: &[(f64, f64, f64, f64, &'a str)], x: f64, y: f64) -> Option<&'a str> {
    rects.iter().rev().find(|r| r.0 <= x && x <= r.2 && r.1 <= y && y <= r.3).map(|r| r.4)
}

/// The frame rectangles of the first page of `scene` (pt).
fn product_rects(scene: &RenderScene) -> Vec<(f64, f64, f64, f64, &str)> {
    let pt = |emu: i64| emu as f64 / EMU_PER_PT as f64;
    scene.pages[0]
        .primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::Shape { node_id, bounds: b, style, .. } if node_id.ends_with(designllm_flow::FRAME) => {
                Some((pt(b.x), pt(b.y), pt(b.x + b.width), pt(b.y + b.height), style.fill.as_str()))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn word_16_paragraph_borders_and_shading_lie_where_word_draws_them() {
    const FONTS: &[&str] = &["Arial"];
    if !Product::new().has_fonts("word_16_paragraph_borders_and_shading_lie_where_word_draws_them", FONTS) {
        return;
    }
    let product = Product::new();
    let assets = Assets::default();
    let artifact = product.open(&document(), &assets).expect("the product opens the document");
    let scene = product.layout(&artifact, &assets).expect("the product lays it out");
    let rects = product_rects(&scene);
    let mut misses = Vec::new();
    for &(x0, y0, x1, y1, _) in WORD {
        let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
        // The centre, and each edge's middle just inside and just outside (inside only when the rectangle is wider than that).
        let mut points = vec![(cx, cy), (x0 - TOL, cy), (x1 + TOL, cy), (cx, y0 - TOL), (cx, y1 + TOL)];
        if x1 - x0 > 2.0 * TOL {
            points.extend([(x0 + TOL, cy), (x1 - TOL, cy)]);
        }
        if y1 - y0 > 2.0 * TOL {
            points.extend([(cx, y0 + TOL), (cx, y1 - TOL)]);
        }
        for (x, y) in points {
            let (word, ours) = (colour_at(WORD, x, y), colour_at(&rects, x, y));
            if word != ours {
                misses.push(format!("({x:.2}, {y:.2}): Word {word:?}, product {ours:?}"));
            }
        }
    }
    assert!(misses.is_empty(), "{} points differ:\n{}", misses.len(), misses.join("\n"));
    // The room of the borders: the baselines after each framed paragraph lie where Word's do.
    let baselines: Vec<(&str, f64)> = scene.pages[0]
        .primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::Text { text, origin, .. } => Some((text.as_str(), origin.y as f64 / EMU_PER_PT as f64)),
            _ => None,
        })
        .collect();
    let word = [("bottom1", 94.94), ("plain1", 109.1), ("boxtwo", 123.86), ("plain2", 138.38), ("joinA", 152.66), ("joinB", 175.22), ("plain3", 199.34), ("betA", 213.62), ("betB", 228.77), ("plain4", 242.81), ("shadeB", 278.33), ("plain5", 300.77), ("thick", 326.57), ("plain6", 352.13)];
    for (text, y) in word {
        let ours = baselines.iter().find(|(t, _)| t.starts_with(text)).map(|(_, y)| *y);
        assert!(ours.is_some_and(|ours| (ours - y).abs() <= TOL), "{text}: Word's baseline {y}, the product's {ours:?}");
    }
    // A run's shading spans its text (Word: x 93.504 to 131.304), and its box starts where the run starts (155.9); Word also moves the
    // run's text and the line by the box (word-borders-model.md B12, not modelled).
    let fill = rects.iter().find(|r| r.4 == "#D9D9D9" && r.1 > 350.0).expect("the run's shading");
    assert!((fill.0 - 93.504).abs() <= TOL && (fill.2 - 131.304).abs() <= TOL, "run shading {fill:?}");
    let left = rects.iter().filter(|r| r.4 == "#000000" && r.1 > 350.0).map(|r| r.0).fold(f64::MAX, f64::min);
    assert!((left - 155.9).abs() <= TOL, "run box starts at {left}");
}
