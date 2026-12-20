//! Word 16 East Asian face of text whose `w:rFonts` name none (`w:eastAsia`, word-layout-model.md §4.42, record 423,
//! tests/word-oracle/ea_fallback_cases.py): 맑은 고딕 without a theme part whatever the default `w:lang w:eastAsia`, else the theme's
//! minor East Asian face (`a:ea`, else the Hangul face), 바탕 when it names neither. The values are Word's PDF baselines in pt.
use designllm_contracts::{EngineAdapter, EngineContext, FlowBlock, Operation, TextRange};
use designllm_package::Package;

use crate::engine::DocxEngine;
use crate::word_axes::{Assets, Product};

const W: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
const THEME_PART: &str = "word/theme/theme1.xml";
const RELS_PART: &str = "word/_rels/document.xml.rels";

/// A theme part whose major and minor fonts are Calibri with `a:ea` `ea` and, unless empty, the Hangul face `hang`.
fn theme(ea: &str, hang: &str) -> String {
    let hang = if hang.is_empty() { String::new() } else { format!(r#"<a:font script="Hang" typeface="{hang}"/>"#) };
    let fonts = format!(r#"<a:latin typeface="Calibri"/><a:ea typeface="{ea}"/><a:cs typeface=""/>{hang}"#);
    format!(
        r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Office"><a:themeElements><a:fontScheme name="Office"><a:majorFont>{fonts}</a:majorFont><a:minorFont>{fonts}</a:minorFont></a:fontScheme></a:themeElements></a:theme>"#
    )
}

/// The document of a case of ea_fallback_cases.py: Letter, 1 in margins, default font TNR 12 (`w:ascii`, `w:hAnsi`, `w:cs`) with
/// the default `w:lang` attributes `lang`, the paragraphs `first` and "Xyz", and the theme part `theme` (None: no theme part).
fn document(first: &str, lang: &str, theme: Option<String>) -> Vec<u8> {
    let lang = if lang.is_empty() { String::new() } else { format!("<w:lang {lang}/>") };
    let body = format!(
        r#"<w:document {W}><w:body><w:p><w:r><w:t xml:space="preserve">{first}</w:t></w:r></w:p><w:p><w:r><w:t>Xyz</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/>{lang}</w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:widowControl w:val="0"/><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings {W}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#);
    let mut package = Package::open(&crate::template::blank_package(None, "EastAsia").unwrap()).unwrap();
    package.set_part("word/document.xml", body.into_bytes()).unwrap();
    package.set_part("word/styles.xml", styles.into_bytes()).unwrap();
    package.set_part("word/settings.xml", settings.into_bytes()).unwrap();
    match theme {
        Some(theme) => package.set_part(THEME_PART, theme.into_bytes()).unwrap(),
        None => {
            // Without the theme part and the relationship to it.
            let rels = String::from_utf8(package.part(RELS_PART).unwrap().to_vec()).unwrap();
            let kept: String = rels
                .split_inclusive("/>")
                .filter(|piece| !piece.contains("relationships/theme\""))
                .collect();
            package.set_part(RELS_PART, kept.into_bytes()).unwrap();
            package.remove_part(THEME_PART).unwrap();
        }
    }
    package.encode().unwrap()
}

/// Baselines in pt of the first two lines of page 1.
fn baselines(scene: &designllm_contracts::RenderScene) -> Vec<f64> {
    let mut ys: Vec<f64> = crate::created_docs::page_items(scene)[0]
        .iter()
        .map(|item| item[1].as_f64().unwrap())
        .collect();
    ys.dedup();
    ys.truncate(2);
    ys
}

#[test]
fn word_16_draws_hangul_no_font_names_in_its_fallback_face_and_sizes_the_line_by_it() {
    const FONTS: &[&str] = &["Times New Roman", "Malgun Gothic", "Batang"];
    if !Product::new().has_fonts("word_16_draws_hangul_no_font_names_in_its_fallback_face_and_sizes_the_line_by_it", FONTS) {
        return;
    }
    // case, default w:lang, theme part, Word baselines of "Abc 가나다 Abc" and "Xyz".
    let cases: [(&str, &str, Option<String>, [f64; 2]); 7] = [
        // No theme part: 맑은 고딕, as if w:eastAsia named it; the language of the default run does not change it.
        ("base", "", None, [87.5, 103.94]),
        ("lang_en", r#"w:eastAsia="en-US""#, None, [87.5, 103.94]),
        ("lang_ja", r#"w:eastAsia="ja-JP""#, None, [87.5, 103.94]),
        // A theme part: its minor East Asian face, a:ea before the Hangul face, else 바탕.
        ("theme_hang", "", Some(theme("", "맑은 고딕")), [87.5, 103.94]),
        ("theme_hang_batang", "", Some(theme("", "바탕")), [84.14, 98.78]),
        ("theme_noea", "", Some(theme("", "")), [84.14, 98.78]),
        ("theme_ea_gulim", "", Some(theme("Gulim", "")), [84.14, 98.78]),
    ];
    let product = Product::new();
    if !product.layout_fonts {
        eprintln!("skipped: Times New Roman or Malgun Gothic is not installed");
        return;
    }
    let mut failures = Vec::new();
    for (case, lang, theme, word) in cases {
        let assets = Assets::default();
        let artifact = product.open(&document("Abc 가나다 Abc", lang, theme.clone()), &assets).unwrap();
        let got = baselines(&product.layout(&artifact, &assets).unwrap());
        if got.len() != 2 || got.iter().zip(word).any(|(g, w)| (g - w).abs() > 0.5) {
            failures.push(format!("{case}: Word {word:?}, product {got:?}"));
        }
        // Hangul typed into the same document without it lays out as Word lays out the saved file (its text is the case's), and
        // the saved file names no East Asian face.
        if case == "base" || case == "theme_noea" {
            let artifact = product.open(&document("Abc Abc", lang, theme), &assets).unwrap();
            let document = crate::engine::document_of(&artifact).unwrap();
            let FlowBlock::Paragraph(first) = &document.sections[0].blocks[0] else { panic!("first paragraph") };
            let ops = vec![Operation::ReplaceText { range: TextRange { paragraph_id: first.id.clone(), start: 4, end: 4 }, text: "가나다 ".into() }];
            let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
            let edited = DocxEngine.prepare_change(&artifact, &ops, &ctx).map_err(|e| e.message).unwrap().artifact;
            let got = baselines(&product.layout(&edited, &assets).unwrap());
            if got.len() != 2 || got.iter().zip(word).any(|(g, w)| (g - w).abs() > 0.5) {
                failures.push(format!("{case} typed: Word {word:?}, product {got:?}"));
            }
            let bytes = product.save(&edited, &assets).unwrap();
            let saved = Package::open(&bytes).unwrap();
            for part in ["word/document.xml", "word/styles.xml"] {
                let xml = String::from_utf8(saved.part(part).unwrap().to_vec()).unwrap();
                if xml.split("<w:rFonts").skip(1).any(|fonts| fonts.split("/>").next().unwrap_or("").contains("w:eastAsia=")) {
                    failures.push(format!("{case} typed: the saved {part} names an East Asian face"));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
