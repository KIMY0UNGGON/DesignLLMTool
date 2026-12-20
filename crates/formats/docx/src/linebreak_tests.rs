//! Word 16 Latin line breaks measured by tests/word-oracle/linebreak_punct_cases.py (docs/office/word-linebreak-model.md): a
//! line breaks after a dash before a digit (record 354).
//!
//! The documents are the script's: Letter, 72 pt margins, paragraphs `Q000 aaaa bbbb ... <target> cover pages ...` whose right
//! indent puts the line end `line` pt from the left margin. Without the fonts the check returns early.

use designllm_contracts::{Primitive, EMU_PER_PT};
use designllm_package::Package;

use crate::word_axes::{Assets, Product};

const XML_HEAD: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;
const PREFIX: &str = "Q000 aaaa bbbb cccc dddd eeee ffff gggg hhhh iiii jjjj kkkk llll mmmm nnnn oooo pppp qqqq rrrr ssss tttt uuuu";
const TAIL: &str = " cover pages and more words after it.";
/// The text width of the script's page (Letter less two 72 pt margins).
const TEXT_W: f64 = 468.0;

/// The script's document: one paragraph of `words` prefix words, `target` and the tail, in `font` at `size` pt, its line end `line`
/// pt from the left margin, in compatibility mode `compat` (11: no `w:compat`, as the script writes it).
fn document(target: &str, words: usize, font: &str, size: u32, line: f64, compat: u32) -> Vec<u8> {
    let right = ((TEXT_W - line) * 20.0).round() as i64;
    let head: Vec<&str> = PREFIX.split(' ').take(words).collect();
    let text = format!("{} {target}{TAIL}", head.join(" "));
    let sz = size * 2;
    let body = format!(
        r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/><w:ind w:left="0" w:right="{right}"/></w:pPr><w:r><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:eastAsia="{font}" w:cs="{font}"/><w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/></w:rPr><w:t xml:space="preserve">{text}</w:t></w:r></w:p>"#
    );
    let sect = r#"<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>"#;
    let styles = format!(
        r#"{XML_HEAD}<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:lang w:val="en-US" w:eastAsia="en-US"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let compat = if compat == 11 {
        String::new()
    } else {
        format!(r#"<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="{compat}"/></w:compat>"#)
    };
    let parts = [
        ("[Content_Types].xml", format!(r#"{XML_HEAD}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/></Types>"#)),
        ("_rels/.rels", format!(r#"{XML_HEAD}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#)),
        ("word/_rels/document.xml.rels", format!(r#"{XML_HEAD}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/></Relationships>"#)),
        ("word/document.xml", format!("{XML_HEAD}<w:document {W}><w:body>{body}{sect}</w:body></w:document>")),
        ("word/styles.xml", styles),
        ("word/settings.xml", format!("{XML_HEAD}<w:settings {W}>{compat}</w:settings>")),
    ];
    let mut package = Package::new();
    for (name, xml) in parts {
        package.set_part(name, xml.into_bytes()).unwrap();
    }
    package.encode().unwrap()
}

/// The text of the first line the product lays out, its pieces in x order; `None` without the fonts.
fn first_line(bytes: &[u8]) -> Option<String> {
    let product = Product::new();
    if !product.layout_fonts {
        eprintln!("linebreak_tests: the layout fonts are not installed; the check is skipped");
        return None;
    }
    let assets = Assets::default();
    let artifact = product.open(bytes, &assets).expect("the product opens the document");
    let scene = product.layout(&artifact, &assets).expect("the product lays out the document");
    let mut pieces: Vec<(i64, i64, &str)> = scene.pages[0]
        .primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::Text { origin, text, .. } => Some((origin.y, origin.x, text.as_str())),
            _ => None,
        })
        .collect();
    let top = pieces.iter().map(|(y, _, _)| *y).min()?;
    pieces.retain(|(y, _, _)| (y - top).abs() <= EMU_PER_PT);
    pieces.sort_by_key(|(_, x, _)| *x);
    Some(pieces.iter().map(|(_, _, t)| *t).collect::<String>().trim_end().to_string())
}

/// `hy_*` (record 354): Word ends the first line after the dash of the target when the line end lies between the dash and the
/// target's end; the line end is the middle of the widths at which Word did so (Word 16, 0.5-1 pt sweeps). U+2011 does not break.
#[test]
fn word_16_line_breaks_after_a_dash_before_a_digit() {
    // (experiment, target, its part before the break, words of the prefix, font, size, compatibility mode, line end, Word breaks)
    let cases: [(&str, &str, &str, usize, &str, u32, u32, f64, bool); 10] = [
        ("hy_dd", "1234567-1234567", "1234567-", 22, "Calibri", 11, 15, 554.2, true), // Word cut 535.2-573.2
        ("hy_dl", "1234567-abcdefg", "1234567-", 22, "Calibri", 11, 15, 552.7, true), // 535.2-570.2
        ("hy_ld", "abcdefg-1234567", "abcdefg-", 22, "Calibri", 11, 15, 550.7, true), // 531.7-569.7
        ("hy_ll", "abcdefg-abcdefg", "abcdefg-", 22, "Calibri", 11, 15, 549.2, true), // 531.7-566.7
        ("hy_2010", "1234567\u{2010}1234567", "1234567\u{2010}", 22, "Calibri", 11, 15, 554.2, true), // 535.2-573.2
        ("hy_2011", "1234567\u{2011}1234567", "1234567\u{2011}", 22, "Calibri", 11, 15, 555.3, false), // none 535.3-575.3
        ("hy_2013", "1234567\u{2013}1234567", "1234567\u{2013}", 22, "Calibri", 11, 15, 556.4, true), // 537.4-575.4
        ("hy_2014", "1234567\u{2014}1234567", "1234567\u{2014}", 22, "Calibri", 11, 15, 561.8, true), // 541.8-581.8
        ("hy_lead", "-1234567", "-", 22, "Calibri", 11, 15, 515.2, true), // 496.2-534.2
        ("hy_ari11", "8-12", "8-", 16, "Arial", 12, 11, 446.7, true), // 440.7-452.7
    ];
    let mut differences = Vec::new();
    for (id, target, cut, words, font, size, compat, line, word) in cases {
        let Some(first) = first_line(&document(target, words, font, size, line, compat)) else { return };
        let product = first.ends_with(cut) && !first.ends_with(target);
        if product != word {
            differences.push(format!("{id}: Word {} after the dash, the product's first line ends {first:?}", if word { "breaks" } else { "does not break" }));
        }
    }
    assert!(differences.is_empty(), "{} of {}: {differences:#?}", differences.len(), cases.len());
}

/// The script's `pu_*` document: `words` prefix words, `word` (in Malgun Gothic when `hangul`) and `mark`, then the tail, Calibri 11,
/// w:jc `jc`, compatibility mode `compat`, the line end `line` pt from the left margin.
fn mark_document(word: &str, mark: &str, hangul: bool, jc: Option<&str>, compat: u32, line: f64) -> Vec<u8> {
    let (jc, overflow) = match jc {
        Some("no_overflow") => (None, r#"<w:overflowPunct w:val="0"/>"#),
        jc => (jc, ""),
    };
    let right = ((TEXT_W - line) * 20.0).round() as i64;
    let rpr = |font: &str| format!(r#"<w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:eastAsia="{font}" w:cs="{font}"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr>"#);
    let jc = jc.map(|jc| format!(r#"<w:jc w:val="{jc}"/>"#)).unwrap_or_default();
    let runs = if hangul {
        format!(
            r#"<w:r>{}<w:t xml:space="preserve">{PREFIX} </w:t></w:r><w:r>{}<w:t>{word}</w:t></w:r><w:r>{}<w:t xml:space="preserve">{mark}{TAIL}</w:t></w:r>"#,
            rpr("Calibri"),
            rpr("Malgun Gothic"),
            rpr("Calibri")
        )
    } else {
        format!(r#"<w:r>{}<w:t xml:space="preserve">{PREFIX} {word}{mark}{TAIL}</w:t></w:r>"#, rpr("Calibri"))
    };
    let body = format!(r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/><w:ind w:left="0" w:right="{right}"/>{overflow}{jc}</w:pPr>{runs}</w:p>"#);
    let bytes = document("", 0, "Calibri", 11, line, compat);
    let mut package = Package::open(&bytes).unwrap();
    let xml = String::from_utf8(package.part("word/document.xml").unwrap().to_vec()).unwrap();
    let (head, rest) = xml.split_once("<w:body>").unwrap();
    let sect = &rest[rest.find("<w:sectPr>").unwrap()..];
    package.set_part("word/document.xml", format!("{head}<w:body>{body}{sect}").into_bytes()).unwrap();
    if hangul {
        let styles = String::from_utf8(package.part("word/styles.xml").unwrap().to_vec()).unwrap().replace(r#"w:eastAsia="en-US""#, r#"w:eastAsia="ko-KR""#);
        package.set_part("word/styles.xml", styles.into_bytes()).unwrap();
    }
    package.encode().unwrap()
}

/// `pu_*` (record 355): before compatibility mode 15 a closing mark that ends a word (the no-line-start list) hangs past the line
/// end, left-aligned or justified: the word stays on the line while its letters fit. Not in mode 15 (left), not a letter or a
/// hyphen, and of two marks only the last. Per experiment the line ends 0.3-0.6 pt on either side of Word's boundary (0.2 pt
/// sweeps): where Word left the word for the next line and where it kept it. `w:overflowPunct w:val="0"` stops the hanging.
#[test]
fn word_16_line_hangs_a_closing_mark_before_compatibility_mode_15() {
    // (experiment, word, mark, Hangul word, w:jc, mode, line end where Word moved the word, line end where it kept it)
    let cases: [(&str, &str, &str, bool, Option<&str>, u32, f64, f64); 17] = [
        ("pu_comma", "lists", ",", false, None, 14, 509.78, 510.58), // Word: moved <= 509.98, kept >= 510.18
        ("pu_period", "lists", ".", false, None, 14, 509.78, 510.58),
        ("pu_semi", "lists", ";", false, None, 14, 509.78, 510.58),
        ("pu_colon", "lists", ":", false, None, 14, 509.78, 510.58),
        ("pu_excl", "lists", "!", false, None, 14, 509.78, 510.58),
        ("pu_quest", "lists", "?", false, None, 14, 509.78, 510.58),
        ("pu_paren", "lists", ")", false, None, 14, 509.78, 510.58),
        ("pu_pct", "lists", "%", false, None, 14, 509.78, 510.58),
        ("pu_rdq", "lists", "\u{201D}", false, None, 14, 509.78, 510.58),
        ("pu_both", "lists", ",", false, Some("both"), 14, 509.78, 510.58),
        ("pu_m11", "lists", ",", false, None, 11, 509.78, 510.58),
        ("pu_ko", "\u{BAA9}\u{B85D}", ",", true, None, 14, 514.25, 515.25), // moved <= 514.65, kept >= 514.85
        ("pu_two", "lists)", ",", false, None, 14, 513.18, 513.98), // moved <= 513.38, kept >= 513.58: only `,` hangs
        ("pu_dash", "lists", "-", false, None, 14, 513.18, 513.98), // a hyphen does not hang
        ("pu_letter", "lists", "a", false, None, 14, 514.98, 515.78), // moved <= 515.18, kept >= 515.38
        ("pu_m15", "lists", ",", false, None, 15, 512.38, 513.38), // moved <= 512.78, kept >= 512.98: no hanging in mode 15
        ("pu_nooverflow", "lists", ",", false, Some("no_overflow"), 14, 512.38, 513.38), // w:overflowPunct 0: as mode 15
    ];
    let mut differences = Vec::new();
    for (id, word, mark, hangul, jc, compat, moved, kept) in cases {
        for (line, word_keeps) in [(moved, false), (kept, true)] {
            let Some(first) = first_line(&mark_document(word, mark, hangul, jc, compat, line)) else { return };
            let keeps = first.ends_with(&format!("{word}{mark}"));
            if keeps != word_keeps {
                differences.push(format!("{id} at {line}: Word {} the word, the product's first line ends {:?}", if word_keeps { "kept" } else { "moved" }, &first[first.len().saturating_sub(24)..]));
            }
        }
    }
    assert!(differences.is_empty(), "{} of {}: {differences:#?}", differences.len(), 2 * cases.len());
}
