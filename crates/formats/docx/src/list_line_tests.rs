//! Line heights of list bullets and inline pictures against Word 16 (record 357, bugs/docx-list-marker-line-height.md,
//! docs/office/word-linebreak-model.md §3). The documents are those of tests/word-oracle/list_line_cases.py: Letter, 90 pt side
//! margins, 10 pt Arial text over a Times New Roman default, no `w:compat` (mode 11) unless said. The expected values are the
//! baselines and picture boxes in Word's PDF (pt from the page top).

use designllm_contracts::{Primitive, EMU_PER_PT};
use designllm_package::Package;

use crate::word_axes::{Assets, Product};

const XML_HEAD: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture""#;
const ARIAL: &str = r#"<w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/>"#;
const LONG: &str = "Alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa quebec romeo sierra tango uniform victor whiskey xray yankee zulu alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa quebec romeo sierra tango uniform";
/// A 1 × 1 PNG.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\rIDATx\x9cc\x00\x01\x00\x00\x05\x00\x01\r\n-\xb4\x00\x00\x00\x00IEND\xaeB`\x82";
/// Word's baselines and the product's may differ by this much (pt).
const TOLERANCE: f64 = 0.3;

fn picture(cx: i64, cy: i64, [l, t, r, b]: [i64; 4]) -> String {
    format!(
        r#"<w:r><w:rPr><w:noProof/></w:rPr><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="{l}" t="{t}" r="{r}" b="{b}"/><wp:docPr id="5" name="Picture 5"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="0" name="p.png"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
    )
}

fn text(text: &str) -> String {
    format!(r#"<w:r><w:rPr>{ARIAL}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

fn para(runs: &str, ppr: &str) -> String {
    format!(r#"<w:p><w:pPr>{ppr}<w:rPr>{ARIAL}</w:rPr></w:pPr>{runs}</w:p>"#)
}

/// The package of `body`, with `numbering` (the `w:lvl` of list 1's level 0) and `compat` (11: no `w:compat`).
fn package(body: &str, numbering: Option<String>, compat: u32) -> Vec<u8> {
    let sect = r#"<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1800" w:bottom="1440" w:left="1800" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>"#;
    let styles = format!(
        r#"{XML_HEAD}<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:eastAsia="Times New Roman" w:hAnsi="Times New Roman" w:cs="Times New Roman"/><w:lang w:val="en-US" w:eastAsia="en-US" w:bidi="ar-SA"/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let compat = if compat == 11 {
        String::new()
    } else {
        format!(r#"<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="{compat}"/></w:compat>"#)
    };
    let rel = |id: &str, kind: &str, target: &str| format!(r#"<Relationship Id="{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{kind}" Target="{target}"/>"#);
    let mut rels = rel("rId1", "styles", "styles.xml") + &rel("rId2", "settings", "settings.xml") + &rel("rIdImg", "image", "media/p.png");
    let main = "application/vnd.openxmlformats-officedocument.wordprocessingml";
    let mut types = format!(
        r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{main}.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="{main}.styles+xml"/><Override PartName="/word/settings.xml" ContentType="{main}.settings+xml"/>"#
    );
    let mut package = Package::new();
    if let Some(level) = numbering {
        rels += &rel("rId3", "numbering", "numbering.xml");
        types += &format!(r#"<Override PartName="/word/numbering.xml" ContentType="{main}.numbering+xml"/>"#);
        let xml = format!(r#"{XML_HEAD}<w:numbering {W}><w:abstractNum w:abstractNumId="0">{level}</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#);
        package.set_part("word/numbering.xml", xml.into_bytes()).unwrap();
    }
    let parts = [
        ("[Content_Types].xml", format!(r#"{XML_HEAD}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">{types}</Types>"#)),
        ("_rels/.rels", format!(r#"{XML_HEAD}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#)),
        ("word/_rels/document.xml.rels", format!(r#"{XML_HEAD}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>"#)),
        ("word/document.xml", format!("{XML_HEAD}<w:document {W}><w:body>{body}{sect}</w:body></w:document>")),
        ("word/styles.xml", styles),
        ("word/settings.xml", format!(r#"{XML_HEAD}<w:settings {W}><w:defaultTabStop w:val="720"/>{compat}</w:settings>"#)),
    ];
    for (name, xml) in parts {
        package.set_part(name, xml.into_bytes()).unwrap();
    }
    package.set_part("word/media/p.png", PNG.to_vec()).unwrap();
    package.encode().unwrap()
}

/// The baselines of page 1 (pt, top down, one per line) and its pictures (x, top, right, bottom in pt); `None` without the fonts.
fn measure(bytes: &[u8]) -> Option<(Vec<f64>, Vec<[f64; 4]>)> {
    let product = Product::new();
    if !product.layout_fonts {
        eprintln!("list_line_tests: the layout fonts are not installed; the check is skipped");
        return None;
    }
    let assets = Assets::default();
    let artifact = product.open(bytes, &assets).expect("the product opens the document");
    let scene = product.layout(&artifact, &assets).expect("the product lays out the document");
    let pt = |v: i64| v as f64 / EMU_PER_PT as f64;
    let mut ys: Vec<f64> = Vec::new();
    let mut images = Vec::new();
    for primitive in &scene.pages[0].primitives {
        match primitive {
            Primitive::Text { origin, text, .. } if !text.trim().is_empty() => ys.push(pt(origin.y)),
            Primitive::Image { bounds, .. } => images.push([pt(bounds.x), pt(bounds.y), pt(bounds.x + bounds.width), pt(bounds.y + bounds.height)]),
            _ => {}
        }
    }
    ys.sort_by(f64::total_cmp);
    ys.dedup_by(|a, b| (*a - *b).abs() < 0.05);
    Some((ys, images))
}

fn assert_near(case: &str, what: &str, product: &[f64], word: &[f64]) {
    assert_eq!(product.len(), word.len(), "{case}: {what} {product:?}, Word {word:?}");
    for (p, w) in product.iter().zip(word) {
        assert!((p - w).abs() <= TOLERANCE, "{case}: {what} {product:?}, Word {word:?}");
    }
}

/// `l_*`: "Before the list", list items, "After the list". A bullet whose level names its own font (Symbol, 1.005 em above the
/// baseline) makes the first line of each item as tall above its baseline as that font at the bullet's size, the text's descent
/// below (10 pt: 12.17 pt lines; 20 pt: 22.2); Wingdings (0.899 em) is lower than Arial and changes nothing, nor does a number.
/// The other lines of an item keep the text's pitch, and mode 15 is the same.
#[test]
fn word_16_list_first_line_is_as_tall_as_the_bullet_font() {
    type BulletCase<'a> = (&'a str, &'a str, &'a str, Option<&'a str>, Option<u32>, u32, usize, &'a str, &'a [f64]);
    let cases: [BulletCase<'_>; 7] = [
        ("l_num", "decimal", "%1.", None, None, 11, 4, "", &[81.38, 92.9, 104.3, 115.82, 127.34, 138.86]),
        ("l_sym", "bullet", "\u{F0B7}", Some("Symbol"), None, 11, 4, "", &[81.38, 93.62, 105.74, 117.98, 130.1, 141.5]),
        ("l_sym20", "bullet", "\u{F0B7}", Some("Symbol"), Some(40), 11, 4, "", &[81.38, 103.58, 125.78, 147.98, 170.18, 181.82]),
        ("l_sym15", "bullet", "\u{F0B7}", Some("Symbol"), None, 15, 4, "", &[81.38, 93.62, 105.74, 117.98, 130.1, 141.5]),
        ("l_wing", "bullet", "\u{F0A7}", Some("Wingdings"), None, 11, 4, "", &[81.38, 92.9, 104.3, 115.82, 127.34, 138.86]),
        ("l_sym3", "bullet", "\u{F0B7}", Some("Symbol"), None, 11, 2, LONG, &[81.38, 93.62, 105.02, 116.54, 128.06, 140.3, 151.7, 163.22, 174.74, 186.14]),
        ("l_num3", "decimal", "%1.", None, None, 11, 2, LONG, &[81.38, 92.9, 104.3, 115.82, 127.34, 138.86, 150.38, 161.9, 173.3, 184.82]),
    ];
    for (case, fmt, lvl_text, font, size, compat, items, body, word) in cases {
        let font = font.map(|f| format!(r#"<w:rFonts w:ascii="{f}" w:hAnsi="{f}" w:hint="default"/>"#)).unwrap_or_default();
        let size = size.map(|s| format!(r#"<w:sz w:val="{s}"/>"#)).unwrap_or_default();
        let rpr = if font.is_empty() && size.is_empty() { String::new() } else { format!("<w:rPr>{font}{size}</w:rPr>") };
        let level = format!(
            r#"<w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="{fmt}"/><w:lvlText w:val="{lvl_text}"/><w:lvlJc w:val="left"/><w:pPr><w:tabs><w:tab w:val="num" w:pos="720"/></w:tabs><w:ind w:left="720" w:hanging="360"/></w:pPr>{rpr}</w:lvl>"#
        );
        let ppr = r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr>"#;
        let list: String = (1..=items).map(|k| para(&text(&if body.is_empty() { format!("Item number {k}") } else { body.to_string() }), ppr)).collect();
        let doc = format!("{}{list}{}", para(&text("Before the list"), ""), para(&text("After the list"), ""));
        let Some((ys, _)) = measure(&package(&doc, Some(level), compat)) else { return };
        assert_near(case, "baselines", &ys, word);
    }
}

/// `p_*`: May_12_04's heading ("CALL FOR ABSTRACTS", two spaces, two tabs, 80 spaces, a 15.75 pt picture, "TOP" in superscript)
/// between two paragraphs. With `wp:effectExtent` l 1.5 pt, r 0.75 pt the picture is drawn 1.5 pt in and "TOP" no longer fits;
/// without it "TOP" stays; t and b 1.5 pt raise the picture's box by 3 pt.
#[test]
fn word_16_inline_picture_lays_out_with_its_effect_extent() {
    type ExtentCase<'a> = (&'a str, [i64; 4], &'a [f64], [f64; 4]);
    let cases: [ExtentCase<'_>; 3] = [
        ("p_ext", [19050, 0, 9525, 0], &[81.38, 99.26, 107.3, 122.18], [493.77, 83.5, 509.52, 99.25]),
        ("p_noext", [0; 4], &[81.38, 95.78, 99.26, 110.78], [492.27, 83.5, 508.02, 99.25]),
        ("p_extt", [0, 19050, 0, 19050], &[81.38, 98.78, 102.26, 113.78], [492.27, 85.0, 508.02, 100.75]),
    ];
    let heading = |rpr: &str, inner: &str| format!(r#"<w:r><w:rPr>{ARIAL}{rpr}</w:rPr>{inner}</w:r>"#);
    for (case, effect, word, word_picture) in cases {
        let bu = r#"<w:b/><w:u w:val="single"/>"#;
        let runs = heading(bu, "<w:t>CALL FOR ABSTRACTS</w:t>")
            + &heading(bu, r#"<w:t xml:space="preserve">  </w:t>"#)
            + &heading(bu, "<w:tab/>")
            + &heading(bu, &format!(r#"<w:tab/><w:t xml:space="preserve">{}</w:t>"#, " ".repeat(80)))
            + &picture(200025, 200025, effect)
            + &heading(r#"<w:b/><w:vertAlign w:val="superscript"/>"#, "<w:t>TOP</w:t>");
        let doc = format!(
            r#"{}<w:p><w:pPr><w:keepNext/><w:rPr>{ARIAL}{bu}</w:rPr></w:pPr>{runs}</w:p>{}"#,
            para(&text("Before the heading"), ""),
            para(&text("After the heading"), "")
        );
        let Some((ys, images)) = measure(&package(&doc, None, 11)) else { return };
        assert_near(case, "baselines", &ys, word);
        assert_near(case, "picture", images.first().map(|b| b.as_slice()).unwrap_or(&[]), &word_picture);
    }
}

/// `o_*`: a centred paragraph of a 63 pt high picture (450 pt wide with l 1.5 pt, or 400 pt), maybe a break and a line of 11 pt
/// Verdana, then a 10 pt Arial paragraph. A line of pictures and no text has nothing below them; a break after a picture wider
/// than the 432 pt line makes an empty line of its own; a picture wider than the line is drawn at its size from the margin.
#[test]
fn word_16_picture_lines_have_no_text_below_and_a_wide_one_keeps_its_size() {
    type PictureCase<'a> = (&'a str, i64, bool, bool, [i64; 4], &'a [f64], [f64; 4]);
    let cases: [PictureCase<'_>; 7] = [
        ("o_wide", 5715000, true, true, [19050, 0, 0, 0], &[157.58, 169.22], [91.5, 72.0, 541.5, 135.0]),
        ("o_wide0", 5715000, true, true, [0; 4], &[157.58, 169.22], [90.0, 72.0, 540.0, 135.0]),
        ("o_narrow", 5080000, true, true, [19050, 0, 0, 0], &[146.06, 157.7], [106.75, 72.0, 506.75, 135.0]),
        ("o_widenobr", 5715000, false, true, [19050, 0, 0, 0], &[146.06, 157.7], [91.5, 72.0, 541.5, 135.0]),
        ("o_alone", 5080000, false, false, [19050, 0, 0, 0], &[144.38], [106.75, 72.0, 506.75, 135.0]),
        ("o_alonebr", 5080000, true, false, [19050, 0, 0, 0], &[155.9], [106.75, 72.0, 506.75, 135.0]),
        ("o_widealone", 5715000, false, false, [19050, 0, 0, 0], &[144.38], [91.5, 72.0, 541.5, 135.0]),
    ];
    for (case, cx, br, with_text, effect, word, word_picture) in cases {
        let mut runs = picture(cx, 800100, effect);
        if br {
            runs += "<w:r><w:br/></w:r>";
        }
        if with_text {
            runs += r#"<w:r><w:rPr><w:rFonts w:ascii="Verdana" w:hAnsi="Verdana"/><w:sz w:val="22"/></w:rPr><w:t>Listserv Announcements</w:t></w:r>"#;
        }
        let doc = format!(r#"<w:p><w:pPr><w:jc w:val="center"/><w:rPr>{ARIAL}<w:b/></w:rPr></w:pPr>{runs}</w:p>{}"#, para(&text("After the masthead"), ""));
        let Some((ys, images)) = measure(&package(&doc, None, 11)) else { return };
        assert_near(case, "baselines", &ys, word);
        // A picture alone in its paragraph is a picture block, which takes no effect extent (left open, record 357): only its top
        // and bottom are checked.
        let picture = images.first().copied().unwrap_or_default();
        let checked: &[usize] = if with_text || br { &[0, 1, 2, 3] } else { &[1, 3] };
        let pick = |b: [f64; 4]| checked.iter().map(|&k| b[k]).collect::<Vec<f64>>();
        assert_near(case, "picture", &pick(picture), &pick(word_picture));
    }
}
