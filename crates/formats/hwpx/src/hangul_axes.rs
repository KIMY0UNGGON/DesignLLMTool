//! Replay docs/office/hangul-axes.jsonl: crossed conditions whose every expected value Hancom Hangul measured
//! (tests/hangul-oracle/hangul_axes.py). No expected value is written by hand here.
//!
//! This module owns the HWPX families: `layout`, `table`, and `convert` from HWPX to HWP. Each input is built from its
//! spec as plain HWPX XML (`build`), and the hash of its header and section parts must equal the hash of the file Hangul
//! measured, so the replay runs on the same input. Compared with Hangul:
//! - layout: page count and the page each block starts on, with the bundled fonts only (`Renderer::bundled_only`), so
//!   the result does not depend on the fonts installed on the machine;
//! - table: every cell's address, spans and text, and the paragraphs around the table, in the saved file;
//! - convert: the product's refusal or the converted text and tables.
//!
//! Invariants on every case:
//! - `reopen`: the product opens its own saved file and reads the same table structure and text as that file holds;
//! - `untouched`: the paragraphs outside the edit keep their text;
//! - `repeat` (layout): a layout-neutral edit (one Hangul syllable replaced by another) keeps every page;
//! - `hangul-read`: Hangul opens the file the product saved and reads what the product meant to write. The oracle
//!   records this for the file's hash; a different saved file is reported as `stale` until it is measured again.
//!
//! The default test is a ratchet over the exact set in `hangul_axes_known.txt`: a new difference fails, and so does a
//! listed difference that no longer occurs. `DLT_WRITE_KNOWN=1` rewrites the list after review. `hangul_axes_write_inputs`
//! (ignored) writes the inputs and product files that the oracle measures (`DLT_HANGUL_WORK`).
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Mutex;

use designllm_contracts::{
    sha256, ArtifactKind, AssetRef, AssetStore, DltError, DltResult, EngineAdapter, EngineContext, ErrorCode, FlowBlock,
    FlowDocument, OfficeEdit, OpenInput, Operation, TextRange,
};
use designllm_render::Renderer;
use serde_json::{json, Value};

use crate::HwpxEngine;

const CASES: &str = include_str!("../../../../docs/office/hangul-axes.jsonl");
/// What Hangul read (`product_read`) in the files that the product has saved otherwise since `CASES` was measured, by case. Measured
/// with the same script; a full measurement of `CASES` takes them in.
const REMEASURED: &str = include_str!("hangul_axes_remeasured.jsonl");
const KNOWN: &str = include_str!("hangul_axes_known.txt");
const HP: &str = "http://www.hancom.co.kr/hwpml/2011/paragraph";
const NS: &str = r#"xmlns:ha="http://www.hancom.co.kr/hwpml/2011/app" xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph" xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section" xmlns:hc="http://www.hancom.co.kr/hwpml/2011/core" xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head""#;
/// Height of a table row in the inputs (HWPUNIT).
const ROW_HU: i64 = 1800;

#[derive(Default)]
pub(crate) struct Mem(Mutex<BTreeMap<String, Vec<u8>>>);

impl AssetStore for Mem {
    fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef> {
        let hash = sha256(bytes);
        self.0.lock().unwrap().insert(hash.clone(), bytes.to_vec());
        Ok(AssetRef { sha256: hash, mime: mime.to_string(), bytes: bytes.len() as u64 })
    }
    fn read(&self, asset: &AssetRef) -> DltResult<Vec<u8>> {
        self.0.lock().unwrap().get(&asset.sha256).cloned().ok_or_else(|| DltError::new(ErrorCode::NotFound, "asset not stored"))
    }
    fn lookup(&self, hash: &str) -> DltResult<AssetRef> {
        let bytes = self.0.lock().unwrap().get(hash).cloned().ok_or_else(|| DltError::new(ErrorCode::NotFound, "asset not stored"))?;
        Ok(AssetRef { sha256: hash.to_string(), mime: crate::package::MIMETYPE.into(), bytes: bytes.len() as u64 })
    }
}

pub(crate) fn esc(text: &str) -> String {
    designllm_package::xml::escape_text(text).unwrap()
}

// ---------------------------------------------------------------- inputs from the spec

const WORDS: [&str; 24] = ["한글", "문서의", "쪽", "나눔을", "비교한다", "Layout", "page", "break", "글꼴", "크기와", "줄", "간격을", "2026년", "HWPX",
    "표와", "단락이", "이어진다", "measured", "by", "Hangul", "가나다라", "마바사", "아자차카", "타파하"];

/// `para_text` of the oracle: the text a spec block `{"gen": [i, length]}` stands for.
pub(crate) fn generated(i: usize, length: usize) -> String {
    let (mut out, mut k) = (format!("P{i:02} 한"), i * 7);
    while out.chars().count() < length {
        out.push(' ');
        out.push_str(WORDS[k % WORDS.len()]);
        k += 3;
    }
    out
}

/// The text of a paragraph block of the spec; empty for a table.
fn block_text(block: &Value) -> String {
    match (block.get("gen"), block["p"].as_str()) {
        (Some(g), _) => generated(g[0].as_u64().unwrap() as usize, g[1].as_u64().unwrap() as usize),
        (None, Some(text)) => text.to_string(),
        (None, None) => String::new(),
    }
}

fn int(v: &Value, key: &str) -> i64 {
    v[key].as_i64().unwrap_or_else(|| panic!("{key} missing in {v}"))
}

fn header_xml(doc: &Value) -> String {
    let (hangul, latin) = (doc["font"]["hangul"].as_str().unwrap(), doc["font"]["latin"].as_str().unwrap());
    let type_info = crate::header::DEFAULT_TYPE_INFO;
    let font = |id: u32, face: &str| format!(r#"<hh:font id="{id}" face="{}" type="TTF" isEmbedded="0">{type_info}</hh:font>"#, esc(face));
    let fonts = if hangul == latin { font(0, hangul) } else { font(0, hangul) + &font(1, latin) };
    let count = if hangul == latin { 1 } else { 2 };
    let faces: String = crate::header::LANGS.iter().map(|lang| format!(r#"<hh:fontface lang="{lang}" fontCnt="{count}">{fonts}</hh:fontface>"#)).collect();
    let latin_ref = if hangul == latin { 0 } else { 1 };
    let side = |tag: &str| format!(r##"<hh:{tag} type="NONE" width="0.1 mm" color="#000000"/>"##);
    let solid = |tag: &str| format!(r##"<hh:{tag} type="SOLID" width="0.12 mm" color="#000000"/>"##);
    let border = |id: u32, s: &dyn Fn(&str) -> String| {
        format!(
            r##"<hh:borderFill id="{id}" threeD="0" shadow="0" centerLine="NONE" breakCellSeparateLine="0"><hh:slash type="NONE" Crooked="0" isCounter="0"/><hh:backSlash type="NONE" Crooked="0" isCounter="0"/>{}{}{}{}<hh:diagonal type="SOLID" width="0.1 mm" color="#000000"/></hh:borderFill>"##,
            s("leftBorder"), s("rightBorder"), s("topBorder"), s("bottomBorder")
        )
    };
    let size = int(doc, "size");
    let char_pr = format!(
        r##"<hh:charPr id="0" height="{size}" textColor="#000000" shadeColor="none" useFontSpace="0" useKerning="0" symMark="NONE" borderFillIDRef="1"><hh:fontRef hangul="0" latin="{latin_ref}" hanja="0" japanese="0" other="0" symbol="0" user="0"/><hh:ratio hangul="100" latin="100" hanja="100" japanese="100" other="100" symbol="100" user="100"/><hh:spacing hangul="0" latin="0" hanja="0" japanese="0" other="0" symbol="0" user="0"/><hh:relSz hangul="100" latin="100" hanja="100" japanese="100" other="100" symbol="100" user="100"/><hh:offset hangul="0" latin="0" hanja="0" japanese="0" other="0" symbol="0" user="0"/><hh:underline type="NONE" shape="SOLID" color="#000000"/><hh:strikeout shape="NONE" color="#000000"/><hh:outline type="NONE"/><hh:shadow type="NONE" color="#C0C0C0" offsetX="10" offsetY="10"/></hh:charPr>"##
    );
    let (line_type, line_value) = (doc["line"][0].as_str().unwrap(), doc["line"][1].as_i64().unwrap());
    let after = int(doc, "after");
    let margin = format!(
        r#"<hh:margin><hc:intent value="0" unit="HWPUNIT"/><hc:left value="0" unit="HWPUNIT"/><hc:right value="0" unit="HWPUNIT"/><hc:prev value="0" unit="HWPUNIT"/><hc:next value="{after}" unit="HWPUNIT"/></hh:margin><hh:lineSpacing type="{line_type}" value="{line_value}" unit="HWPUNIT"/>"#
    );
    let para_pr = format!(
        r#"<hh:paraPr id="0" tabPrIDRef="0" condense="0" fontLineHeight="0" snapToGrid="1" suppressLineNumbers="0" checked="0" textDir="LTR"><hh:align horizontal="JUSTIFY" vertical="BASELINE"/><hh:heading type="NONE" idRef="0" level="0"/><hh:breakSetting breakLatinWord="KEEP_WORD" breakNonLatinWord="KEEP_WORD" widowOrphan="0" keepWithNext="0" keepLines="0" pageBreakBefore="0" lineWrap="BREAK"/><hh:autoSpacing eAsianEng="0" eAsianNum="0"/><hp:switch><hp:case hp:required-namespace="http://www.hancom.co.kr/hwpml/2016/HwpUnitChar">{margin}</hp:case><hp:default>{margin}</hp:default></hp:switch><hh:border borderFillIDRef="1" offsetLeft="0" offsetRight="0" offsetTop="0" offsetBottom="0" connect="0" ignoreMargin="0"/></hh:paraPr>"#
    );
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes" ?><hh:head {NS} version="1.5" secCnt="1"><hh:beginNum page="1" footnote="1" endnote="1" pic="1" tbl="1" equation="1"/><hh:refList><hh:fontfaces itemCnt="{langs}">{faces}</hh:fontfaces><hh:borderFills itemCnt="2">{b1}{b2}</hh:borderFills><hh:charProperties itemCnt="1">{char_pr}</hh:charProperties><hh:tabProperties itemCnt="1"><hh:tabPr id="0" autoTabLeft="0" autoTabRight="0"/></hh:tabProperties><hh:paraProperties itemCnt="1">{para_pr}</hh:paraProperties><hh:styles itemCnt="1"><hh:style id="0" type="PARA" name="바탕글" engName="Normal" paraPrIDRef="0" charPrIDRef="0" nextStyleIDRef="0" langID="1042" lockForm="0"/></hh:styles></hh:refList><hh:compatibleDocument targetProgram="HWP201X"><hh:layoutCompatibility/></hh:compatibleDocument><hh:docOption><hh:linkinfo path="" pageInherit="0" footnoteInherit="0"/></hh:docOption><hh:trackchageConfig flags="56"/></hh:head>"#,
        langs = crate::header::LANGS.len(),
        b1 = border(1, &side),
        b2 = border(2, &solid),
    )
}

fn sub_list(text_width: i64, text_height: i64, paras: &str) -> String {
    format!(r#"<hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="TOP" linkListIDRef="0" linkListNextIDRef="0" textWidth="{text_width}" textHeight="{text_height}" hasTextRef="0" hasNumRef="0">{paras}</hp:subList>"#)
}

fn plain_p(text: &str) -> String {
    format!(r#"<hp:p id="0" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0"><hp:run charPrIDRef="0"><hp:t>{}</hp:t></hp:run></hp:p>"#, esc(text))
}

fn table_xml(table: &Value, text_width: i64) -> String {
    let (rows, cols) = (int(table, "rows"), int(table, "cols"));
    let width = text_width / cols;
    let mut trs = String::new();
    for r in 0..rows {
        let mut tcs = String::new();
        for cell in table["cells"].as_array().unwrap().iter().filter(|c| c[0].as_i64() == Some(r)) {
            let (c, rs, cs, text) = (cell[1].as_i64().unwrap(), cell[2].as_i64().unwrap(), cell[3].as_i64().unwrap(), cell[4].as_str().unwrap());
            let run = if text.is_empty() { r#"<hp:run charPrIDRef="0"/>"#.to_string() } else { format!(r#"<hp:run charPrIDRef="0"><hp:t>{}</hp:t></hp:run>"#, esc(text)) };
            let p = format!(r#"<hp:p id="0" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0">{run}</hp:p>"#);
            tcs.push_str(&format!(
                r#"<hp:tc name="" header="0" hasMargin="0" protect="0" editable="0" dirty="0" borderFillIDRef="2"><hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="CENTER" linkListIDRef="0" linkListNextIDRef="0" textWidth="0" textHeight="0" hasTextRef="0" hasNumRef="0">{p}</hp:subList><hp:cellAddr colAddr="{c}" rowAddr="{r}"/><hp:cellSpan colSpan="{cs}" rowSpan="{rs}"/><hp:cellSz width="{w}" height="{h}"/><hp:cellMargin left="510" right="510" top="141" bottom="141"/></hp:tc>"#,
                w = width * cs,
                h = ROW_HU * rs,
            ));
        }
        trs.push_str(&format!("<hp:tr>{tcs}</hp:tr>"));
    }
    format!(
        r#"<hp:tbl id="1000" zOrder="0" numberingType="TABLE" textWrap="TOP_AND_BOTTOM" textFlow="BOTH_SIDES" lock="0" dropcapstyle="None" pageBreak="CELL" repeatHeader="0" rowCnt="{rows}" colCnt="{cols}" cellSpacing="0" borderFillIDRef="2" noAdjust="0"><hp:sz width="{tw}" widthRelTo="ABSOLUTE" height="{th}" heightRelTo="ABSOLUTE" protect="0"/><hp:pos treatAsChar="{inline}" affectLSpacing="0" flowWithText="1" allowOverlap="0" holdAnchorAndSO="0" vertRelTo="PARA" horzRelTo="COLUMN" vertAlign="TOP" horzAlign="LEFT" vertOffset="0" horzOffset="0"/><hp:outMargin left="283" right="283" top="283" bottom="283"/><hp:inMargin left="510" right="510" top="141" bottom="141"/>{trs}</hp:tbl>"#,
        tw = width * cols,
        th = ROW_HU * rows,
        inline = if table["float"] == json!(true) { 0 } else { 1 },
    )
}

fn section_xml(doc: &Value) -> String {
    let page = &doc["page"];
    let text_width = int(page, "width") - int(page, "left") - int(page, "right");
    let columns = int(doc, "columns");
    let gap = if columns > 1 { 1134 } else { 0 };
    let note = r##"<hp:autoNumFormat type="DIGIT" userChar="" prefixChar="" suffixChar=")" supscript="0"/><hp:noteLine length="-1" type="SOLID" width="0.12 mm" color="#000000"/><hp:noteSpacing betweenNotes="283" belowLine="567" aboveLine="850"/><hp:numbering type="CONTINUOUS" newNum="1"/><hp:placement place="EACH_COLUMN" beneathText="0"/>"##;
    let end_note = r##"<hp:autoNumFormat type="DIGIT" userChar="" prefixChar="" suffixChar=")" supscript="0"/><hp:noteLine length="14692344" type="SOLID" width="0.12 mm" color="#000000"/><hp:noteSpacing betweenNotes="0" belowLine="567" aboveLine="850"/><hp:numbering type="CONTINUOUS" newNum="1"/><hp:placement place="END_OF_DOCUMENT" beneathText="0"/>"##;
    let borders: String = ["BOTH", "EVEN", "ODD"]
        .iter()
        .map(|kind| format!(r#"<hp:pageBorderFill type="{kind}" borderFillIDRef="1" textBorder="PAPER" headerInside="0" footerInside="0" fillArea="PAPER"><hp:offset left="1417" right="1417" top="1417" bottom="1417"/></hp:pageBorderFill>"#))
        .collect();
    let sec_pr = format!(
        r#"<hp:secPr id="" textDirection="HORIZONTAL" spaceColumns="1134" tabStop="8000" tabStopVal="4000" tabStopUnit="HWPUNIT" outlineShapeIDRef="0" memoShapeIDRef="0" textVerticalWidthHead="0" masterPageCnt="0"><hp:grid lineGrid="0" charGrid="0" wonggojiFormat="0"/><hp:startNum pageStartsOn="BOTH" page="0" pic="0" tbl="0" equation="0"/><hp:visibility hideFirstHeader="0" hideFirstFooter="0" hideFirstMasterPage="0" border="SHOW_ALL" fill="SHOW_ALL" hideFirstPageNum="0" hideFirstEmptyLine="0" showLineNumber="0"/><hp:lineNumberShape restartType="0" countBy="0" distance="0" startNumber="0"/><hp:pagePr landscape="WIDELY" width="{w}" height="{h}" gutterType="LEFT_ONLY"><hp:margin header="{hd}" footer="{ft}" gutter="0" left="{l}" right="{r}" top="{t}" bottom="{b}"/></hp:pagePr><hp:footNotePr>{note}</hp:footNotePr><hp:endNotePr>{end_note}</hp:endNotePr>{borders}</hp:secPr><hp:ctrl><hp:colPr id="" type="NEWSPAPER" layout="LEFT" colCount="{columns}" sameSz="1" sameGap="{gap}"/></hp:ctrl>"#,
        w = int(page, "width"),
        h = int(page, "height"),
        hd = int(page, "header"),
        ft = int(page, "footer"),
        l = int(page, "left"),
        r = int(page, "right"),
        t = int(page, "top"),
        b = int(page, "bottom"),
    );
    let mut head = sec_pr;
    for (kind, id) in [("header", 1), ("footer", 2)] {
        if let Some(text) = doc[kind].as_str() {
            head.push_str(&format!(
                r#"<hp:ctrl><hp:{kind} id="{id}" applyPageType="BOTH">{}</hp:{kind}></hp:ctrl>"#,
                sub_list(text_width, int(page, kind), &plain_p(text))
            ));
        }
    }
    let mut body = String::new();
    for (i, block) in doc["blocks"].as_array().unwrap().iter().enumerate() {
        let lead = if i == 0 { head.as_str() } else { "" };
        let page_break = if block["break"] == json!(true) { 1 } else { 0 };
        let open = format!(r#"<hp:p id="0" paraPrIDRef="0" styleIDRef="0" pageBreak="{page_break}" columnBreak="0" merged="0">"#);
        if let Some(table) = block.get("table") {
            let lead_run = if lead.is_empty() { String::new() } else { format!(r#"<hp:run charPrIDRef="0">{lead}</hp:run>"#) };
            body.push_str(&format!(r#"{open}{lead_run}<hp:run charPrIDRef="0">{}<hp:t/></hp:run></hp:p>"#, table_xml(table, text_width)));
            continue;
        }
        let text = block_text(block);
        let text = text.as_str();
        let note = match block["note"].as_str() {
            Some(note) => {
                let auto = r#"<hp:ctrl><hp:autoNum num="1" numType="FOOTNOTE"><hp:autoNumFormat type="DIGIT" userChar="" prefixChar="" suffixChar=")" supscript="0"/></hp:autoNum></hp:ctrl>"#;
                let p = format!(r#"<hp:p id="0" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0"><hp:run charPrIDRef="0">{auto}<hp:t> {}</hp:t></hp:run></hp:p>"#, esc(note));
                format!(r#"<hp:ctrl><hp:footNote number="1" suffixChar="41" instId="{}">{}</hp:footNote></hp:ctrl><hp:t/>"#, 2000 + i, sub_list(0, 0, &p))
            }
            None => String::new(),
        };
        body.push_str(&format!(r#"{open}<hp:run charPrIDRef="0">{lead}<hp:t>{}</hp:t>{note}</hp:run></hp:p>"#, esc(text)));
    }
    format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes" ?><hs:sec {NS}>{body}</hs:sec>"#)
}

/// The input file of a spec, and the hash of its header and section parts (what the oracle checks).
pub(crate) fn build(doc: &Value) -> (Vec<u8>, String) {
    let page = &doc["page"];
    let blank = crate::template::blank_package_as(crate::template::MEASURED_APP_VERSION, int(page, "width"), int(page, "height"), (int(page, "left"), int(page, "right"), int(page, "top"), int(page, "bottom"))).unwrap();
    let (header, section) = (header_xml(doc), section_xml(doc));
    let mut pkg = designllm_package::Package::open(&blank).unwrap();
    pkg.set_part(crate::package::HEADER, header.clone().into_bytes()).unwrap();
    pkg.set_part("Contents/section0.xml", section.clone().into_bytes()).unwrap();
    let mut hashed = header.into_bytes();
    hashed.push(0);
    hashed.extend(section.into_bytes());
    (pkg.encode().unwrap(), sha256(&hashed))
}

// ---------------------------------------------------------------- reading a saved file as the oracle does

fn hp<'a, 'i>(node: roxmltree::Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = roxmltree::Node<'a, 'i>> + use<'a, 'i> {
    node.children().filter(move |n| n.tag_name().namespace() == Some(HP) && n.tag_name().name() == name)
}

fn para_text(p: roxmltree::Node<'_, '_>) -> String {
    let mut out = String::new();
    for run in hp(p, "run") {
        for t in hp(run, "t") {
            out.extend(t.descendants().filter(|n| n.is_text()).map(|n| n.text().unwrap_or("")));
        }
    }
    out
}

fn table_value(tbl: roxmltree::Node<'_, '_>) -> Value {
    let mut cells = Vec::new();
    for tr in hp(tbl, "tr") {
        for tc in hp(tr, "tc") {
            let addr = hp(tc, "cellAddr").next().unwrap();
            let span = hp(tc, "cellSpan").next().unwrap();
            let num = |n: roxmltree::Node<'_, '_>, a: &str| n.attribute(a).unwrap().parse::<i64>().unwrap();
            let text = hp(tc, "subList").next().map(|list| hp(list, "p").map(para_text).collect::<Vec<_>>().join("\n")).unwrap_or_default();
            cells.push((num(addr, "rowAddr"), num(addr, "colAddr"), num(span, "rowSpan"), num(span, "colSpan"), text));
        }
    }
    cells.sort_by_key(|c| (c.0, c.1));
    let num = |a: &str| tbl.attribute(a).unwrap().parse::<i64>().unwrap();
    json!({"rows": num("rowCnt"), "cols": num("colCnt"), "cells": cells.into_iter().map(|(r, c, rs, cs, t)| json!([r, c, rs, cs, t])).collect::<Vec<_>>()})
}

/// Body paragraphs and top-level tables of the sections, as `read_hwpx` of the oracle reads them.
fn read_saved(bytes: &[u8]) -> Value {
    let pkg = designllm_package::Package::open(bytes).unwrap();
    let mut names: Vec<String> = pkg.names().iter().filter(|n| n.starts_with("Contents/section") && n.ends_with(".xml")).cloned().collect();
    names.sort();
    let (mut paras, mut tables) = (Vec::new(), Vec::new());
    for name in names {
        let xml = String::from_utf8(pkg.part(&name).unwrap().to_vec()).unwrap();
        let doc = roxmltree::Document::parse(&xml).unwrap();
        for p in hp(doc.root_element(), "p") {
            paras.push(json!(para_text(p)));
            for run in hp(p, "run") {
                tables.extend(hp(run, "tbl").map(table_value));
            }
        }
    }
    json!({"paras": paras, "tables": tables})
}

// ---------------------------------------------------------------- the product

pub(crate) struct Product {
    pub(crate) assets: Mem,
    pub(crate) renderer: Renderer,
}

impl Product {
    pub(crate) fn new() -> Self {
        let dir = designllm_render::bundled_font_directory().unwrap();
        // `DLT_HANGUL_SYSTEM_FONTS=1` lays out with the installed fonts too (Hangul's own, where installed): for the strict
        // test only, to tell font substitution from the line model. The ratchet always runs with the bundled fonts.
        let renderer = if std::env::var_os("DLT_HANGUL_SYSTEM_FONTS").is_some() { Renderer::new(&dir) } else { Renderer::bundled_only(&dir) };
        Product { assets: Mem::default(), renderer: renderer.unwrap() }
    }

    pub(crate) fn ctx(&self) -> EngineContext<'_> {
        EngineContext { assets: &self.assets, renderer: &self.renderer }
    }

    pub(crate) fn open(&self, bytes: &[u8]) -> DltResult<designllm_contracts::Artifact> {
        let asset = self.assets.put(bytes, crate::package::MIMETYPE)?;
        HwpxEngine.open(&OpenInput { kind: ArtifactKind::Hwpx, title: "Hangul axes".into(), asset }, &self.ctx())
    }

    /// Applies `ops` and saves; a blocking verification of the save is a refusal too.
    pub(crate) fn change(&self, bytes: &[u8], ops: impl FnOnce(&FlowDocument) -> Vec<Operation>) -> Result<Vec<u8>, String> {
        let artifact = self.open(bytes).map_err(|e| e.message)?;
        let ops = ops(crate::body(&artifact).unwrap());
        let changed = HwpxEngine.prepare_change(&artifact, &ops, &self.ctx()).map_err(|e| e.message)?.artifact;
        let saved = HwpxEngine.encode_native(&changed, &self.ctx()).map_err(|e| e.message)?;
        let report = HwpxEngine.verify_saved(&changed, &saved.bytes, &self.ctx()).map_err(|e| e.message)?;
        let blocking: Vec<String> = saved.diagnostics.iter().chain(&report.diagnostics).filter(|d| d.blocking).map(|d| d.message.clone()).collect();
        if !blocking.is_empty() {
            return Err(format!("save verification: {}", blocking.join("; ")));
        }
        Ok(saved.bytes)
    }

    /// Page count and the 1-based page each spec block starts on.
    fn pages(&self, bytes: &[u8], doc: &Value) -> DltResult<(usize, Vec<Option<usize>>)> {
        let artifact = self.open(bytes)?;
        let scene = HwpxEngine.layout(&artifact, &self.ctx())?;
        let flow = crate::body(&artifact)?;
        let mut starts = Vec::new();
        for (i, block) in doc["blocks"].as_array().unwrap().iter().enumerate() {
            let ids = if block.get("table").is_some() {
                flow_tables(flow).first().map(|t| table_ids(t)).unwrap_or_default()
            } else {
                let marker = format!("P{i:02}");
                flow_paragraphs(flow).into_iter().filter(|(_, text)| text.starts_with(&marker)).map(|(id, _)| id).take(1).collect()
            };
            starts.push(scene.pages.iter().position(|page| page.source_map.iter().any(|r| ids.contains(&r.node_id))).map(|p| p + 1));
        }
        Ok((scene.pages.len(), starts))
    }
}

fn flow_paragraphs(flow: &FlowDocument) -> Vec<(String, String)> {
    flow.sections
        .iter()
        .flat_map(|s| s.blocks.iter())
        .filter_map(|b| match b {
            FlowBlock::Paragraph(p) => Some((p.id.clone(), crate::text::plain_text(&p.runs))),
            _ => None,
        })
        .collect()
}

pub(crate) fn flow_tables(flow: &FlowDocument) -> Vec<&designllm_contracts::Table> {
    flow.sections
        .iter()
        .flat_map(|s| s.blocks.iter())
        .filter_map(|b| match b {
            FlowBlock::Table(t) => Some(t),
            _ => None,
        })
        .collect()
}

pub(crate) fn table_ids(t: &designllm_contracts::Table) -> BTreeSet<String> {
    let mut ids = BTreeSet::from([t.id.clone()]);
    for cell in t.rows.iter().flatten() {
        ids.insert(cell.id.clone());
        for block in &cell.blocks {
            if let FlowBlock::Paragraph(p) = block {
                ids.insert(p.id.clone());
            }
        }
    }
    ids
}

/// The first table of the flow model as the oracle writes tables: rows, columns and cells in reading order.
fn model_table(t: &designllm_contracts::Table) -> Value {
    let spans: Vec<Vec<(u32, u32)>> = t.rows.iter().map(|row| row.iter().map(|c| (c.column_span, c.row_span)).collect()).collect();
    let placed = match crate::table_edit::place(&spans, t.column_widths.len()) {
        Ok(placed) => placed,
        Err(e) => return json!({"error": e.message}),
    };
    let mut cells = Vec::new();
    for (r, row) in t.rows.iter().enumerate() {
        for (i, cell) in row.iter().enumerate() {
            let text: Vec<String> = cell
                .blocks
                .iter()
                .map(|b| match b {
                    FlowBlock::Paragraph(p) => crate::text::plain_text(&p.runs),
                    _ => String::new(),
                })
                .collect();
            let (c, cs, rs) = placed[r][i];
            cells.push(json!([r, c, rs, cs, text.join("\n")]));
        }
    }
    json!({"rows": t.rows.len(), "cols": t.column_widths.len(), "cells": cells})
}

fn table_edit(op: &Value) -> OfficeEdit {
    let n = |key: &str| op[key].as_u64().unwrap() as u32;
    match op["kind"].as_str().unwrap() {
        "merge" => OfficeEdit::Merge { row: n("row"), column: n("col"), row_span: n("rows"), column_span: n("cols") },
        "split" => OfficeEdit::Split { row: n("row"), column: n("col"), into: None },
        "insert_rows" => OfficeEdit::InsertRows { row: n("at"), count: n("count"), above: false },
        "delete_rows" => OfficeEdit::DeleteRows { row: n("at"), count: n("count") },
        "insert_cols" => OfficeEdit::InsertColumns { column: n("at"), count: n("count") },
        "delete_cols" => OfficeEdit::DeleteColumns { column: n("at"), count: n("count") },
        "text" => OfficeEdit::TableText { row: n("row"), column: n("col"), text: op["text"].as_str().unwrap().into() },
        other => panic!("unknown table op {other}"),
    }
}

/// The layout-neutral edit of a layout case: the first syllable after the marker of the last paragraph becomes another.
const SWAP: (&str, &str) = ("한", "환");

fn swap_edit(flow: &FlowDocument) -> Vec<Operation> {
    let (id, text) = flow_paragraphs(flow).into_iter().rfind(|(_, t)| t.starts_with('P')).expect("a marked paragraph");
    assert_eq!(text.chars().nth(4).map(String::from).as_deref(), Some(SWAP.0), "the marked paragraph starts with {SWAP:?}");
    vec![Operation::ReplaceText { range: TextRange { paragraph_id: id, start: 4, end: 5 }, text: SWAP.1.into() }]
}

#[test]
fn gate_files_export_as_verified_hwp() {
    let product = Product::new();
    for input in [include_bytes!("../../hwp/tests/fixtures/g01-text.hwpx").as_slice(), include_bytes!("../../hwp/tests/fixtures/g02-table.hwpx")] {
        let artifact = product.open(input).unwrap();
        let request = designllm_contracts::ExportRequest {
            artifact_id: artifact.id.clone(), expected_revision: artifact.revision, format: "hwp".into(),
            required_editability: designllm_contracts::Editability::NativeData, allowed_losses: vec![],
            profile: Default::default(), page_indices: None, node_ids: None,
        };
        let saved = HwpxEngine.export(&artifact, &request, &product.ctx()).unwrap();
        let report = HwpxEngine.verify_saved(&artifact, &saved.bytes, &product.ctx()).unwrap();
        for d in saved.diagnostics.iter().chain(&report.diagnostics) { assert!(!d.blocking, "{}", d.message); }
    }
}

/// What the product does with one case: Ok(saved file) or Err(refusal), plus layout observations for layout cases.
fn product_output(product: &Product, case: &Value, input: &[u8]) -> Result<Vec<u8>, String> {
    match case["family"].as_str().unwrap() {
        "layout" => product.change(input, swap_edit),
        "table" => {
            let artifact = product.open(input).map_err(|e| e.message)?;
            if flow_tables(crate::body(&artifact).unwrap()).is_empty() {
                return Err("the product models no table in this document".into());
            }
            product.change(input, |flow| {
                let id = flow_tables(flow)[0].id.clone();
                vec![Operation::EditOfficeObject { object_id: id, edit: table_edit(&case["op"]) }]
            })
        }
        "convert" => {
            let artifact = product.open(input).map_err(|e| e.message)?;
            let native = HwpxEngine.encode_native(&artifact, &product.ctx()).map_err(|e| e.message)?;
            designllm_hwp::convert::hwpx_to_hwp(&native.bytes).map_err(|e| e.message)
        }
        family => panic!("unknown family {family}"),
    }
}

fn mine(case: &Value) -> bool {
    match case["family"].as_str() {
        Some("layout" | "table") => true,
        Some("convert") => case["axes"]["direction"] == "hwpx-to-hwp",
        _ => false,
    }
}

fn expected_paras(doc: &Value) -> Vec<Value> {
    doc["blocks"].as_array().unwrap().iter().map(|b| json!(block_text(b))).collect()
}

/// Differences to Hangul and invariant breaks of one case.
fn observe(product: &Product, case: &Value) -> BTreeMap<String, String> {
    let id = case["id"].as_str().unwrap();
    let family = case["family"].as_str().unwrap();
    let doc = &case["doc"];
    let hangul = &case["hangul"];
    let mut found = BTreeMap::new();
    let (input, sha) = build(doc);
    if case["input_sha"].as_str() != Some(sha.as_str()) {
        found.insert(format!("input {id}"), "the input built from the spec is not the one Hangul measured: measure again".into());
        return found;
    }
    if hangul.get("hang").is_some() {
        found.insert(format!("hang {id}"), "Hangul hung on this case".into());
        return found;
    }
    let output = product_output(product, case, &input);
    if family == "layout" {
        match product.pages(&input, doc) {
            Ok((pages, starts)) => {
                if hangul["pages"].as_u64() != Some(pages as u64) {
                    found.insert(format!("layout {id} pages"), format!("Hangul {}, product {pages}", hangul["pages"]));
                }
                let theirs: Vec<Option<u64>> = hangul["starts"].as_array().unwrap().iter().map(Value::as_u64).collect();
                let ours: Vec<Option<u64>> = starts.iter().map(|s| s.map(|p| p as u64)).collect();
                if theirs != ours {
                    let differ: Vec<String> = theirs.iter().zip(&ours).enumerate().filter(|(_, (a, b))| a != b).map(|(i, (a, b))| format!("block {i}: {a:?}/{b:?}")).collect();
                    found.insert(format!("layout {id} starts"), format!("Hangul/product {}", differ.join(", ")));
                }
                if let Ok(saved) = &output {
                    match product.pages(saved, doc) {
                        Ok(again) if again == (pages, starts) => {}
                        Ok(again) => {
                            found.insert(format!("repeat {id}"), format!("layout-neutral edit moved pages: {:?} then {:?}", (pages, &ours), again));
                        }
                        Err(e) => {
                            found.insert(format!("repeat {id}"), format!("saved file cannot be laid out: {}", e.message));
                        }
                    }
                }
            }
            Err(e) => {
                found.insert(format!("layout {id} refused"), e.message);
            }
        }
    }
    let saved = match output {
        Ok(saved) => saved,
        Err(_) if hangul.get("refused").is_some() => return found,
        Err(message) => {
            found.insert(format!("{family} {id} refused"), format!("Hangul applied it, product refused: {message}"));
            return found;
        }
    };
    if family == "convert" {
        // An accepted HWP is read back as HWPX by the product's converter and compared with Hangul's own conversion.
        let back = designllm_hwp::convert::hwp_to_hwpx(&saved).map(|hwpx| read_saved(&hwpx));
        match back {
            Ok(read) if read == hangul["converted"] => {}
            Ok(read) => {
                found.insert(format!("convert {id}"), format!("Hangul {}, product {read}", hangul["converted"]));
            }
            Err(e) => {
                found.insert(format!("convert {id} unreadable"), e.message);
            }
        }
        return found;
    }
    let read = read_saved(&saved);
    if family == "table" {
        let ours = (&read["paras"], read["tables"].get(0).unwrap_or(&Value::Null));
        let theirs = (&hangul["paras"], &hangul["table"]);
        if ours.1["rows"] != theirs.1["rows"] || ours.1["cols"] != theirs.1["cols"] || spans(ours.1) != spans(theirs.1) {
            found.insert(format!("table {id} spans"), format!("Hangul {}, product {}", theirs.1, ours.1));
        } else if ours.1 != theirs.1 {
            found.insert(format!("table {id} text"), format!("Hangul {}, product {}", theirs.1, ours.1));
        }
        if ours.0 != theirs.0 {
            found.insert(format!("table {id} paragraphs"), format!("Hangul {}, product {}", theirs.0, ours.0));
        }
    }
    // The paragraphs outside the edit keep their text (layout: all but the swapped one).
    let mut expected = expected_paras(doc);
    if family == "layout" {
        let last = expected.iter().rposition(|p| p.as_str().is_some_and(|t| t.starts_with('P'))).unwrap();
        expected[last] = json!(expected[last].as_str().unwrap().replacen(SWAP.0, SWAP.1, 1));
    }
    if read["paras"].as_array() != Some(&expected) {
        found.insert(format!("untouched {id}"), format!("expected {}, saved {}", json!(expected), read["paras"]));
    }
    // The product reads its own file as the file holds it.
    match product.open(&saved) {
        Ok(artifact) => {
            let flow = crate::body(&artifact).unwrap();
            let model: Vec<Value> = flow_tables(flow).into_iter().map(model_table).collect();
            if json!(model) != read["tables"] {
                found.insert(format!("reopen {id}"), format!("file {}, model {}", read["tables"], json!(model)));
            }
        }
        Err(e) => {
            found.insert(format!("reopen {id}"), format!("the saved file does not open: {}", e.message));
        }
    }
    // Hangul reads the product's file as the product meant it.
    let read_by_hangul = &hangul["product_read"];
    if read_by_hangul["sha"].as_str() != Some(sha256(&saved).as_str()) {
        found.insert(format!("stale {id}"), "the product saves a different file than Hangul opened: measure again".into());
    } else if let Some(error) = read_by_hangul.get("error") {
        found.insert(format!("hangul-read {id}"), format!("Hangul cannot read the product's file: {error}"));
    } else {
        let mut differ = Vec::new();
        // "as-intended": Hangul read the paragraphs the product meant to write (the oracle keeps only that fact).
        let intended = json!(expected);
        let hangul_paras = if read_by_hangul["paras"] == "as-intended" { &intended } else { &read_by_hangul["paras"] };
        if hangul_paras != &read["paras"] {
            differ.push(format!("paragraphs {hangul_paras} / {}", read["paras"]));
        }
        if read_by_hangul["tables"] != read["tables"] {
            differ.push(format!("tables {} / {}", read_by_hangul["tables"], read["tables"]));
        }
        if family == "layout" && (read_by_hangul["pages"] != hangul["pages"] || read_by_hangul["starts"] != hangul["starts"]) {
            differ.push(format!("pages {} {} / input {} {}", read_by_hangul["pages"], read_by_hangul["starts"], hangul["pages"], hangul["starts"]));
        }
        if !differ.is_empty() {
            found.insert(format!("hangul-read {id}"), format!("Hangul reads / product wrote: {}", differ.join("; ")));
        }
    }
    found
}

fn spans(table: &Value) -> Vec<Value> {
    table["cells"].as_array().map(|cells| cells.iter().map(|c| json!([c[0], c[1], c[2], c[3]])).collect()).unwrap_or_default()
}

fn cases() -> Vec<Value> {
    let mut lines = CASES.lines().filter(|l| !l.trim().is_empty()).map(|line| serde_json::from_str::<Value>(line).unwrap());
    let meta = lines.next().expect("meta line");
    let mut cases: Vec<Value> = lines.collect();
    assert_eq!(meta["meta"]["cases"].as_u64().unwrap() as usize, cases.len());
    for line in REMEASURED.lines() {
        let again: Value = serde_json::from_str(line).unwrap();
        let case = cases.iter_mut().find(|c| c["id"] == again["id"]).expect("a measured case");
        case["hangul"]["product_read"] = again["product_read"].clone();
    }
    cases
}

fn replay() -> BTreeMap<String, String> {
    let product = Product::new();
    let mut found = BTreeMap::new();
    for case in cases().iter().filter(|c| mine(c)) {
        found.extend(observe(&product, case));
    }
    found
}

/// The found keys must equal the listed keys exactly. `DLT_WRITE_KNOWN=1` rewrites the list, keeping its comment head.
pub(crate) fn ratchet(found: &BTreeMap<String, String>, known_text: &str, file: &str) {
    let known: BTreeSet<String> = known_text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_owned).collect();
    let new: Vec<_> = found.iter().filter(|(k, _)| !known.contains(*k)).map(|(k, v)| format!("{k}  ({v})")).collect();
    let gone: Vec<_> = known.iter().filter(|k| !found.contains_key(*k)).cloned().collect();
    eprintln!("{file}: {} differences and invariant breaks, {} listed", found.len(), known.len());
    if std::env::var_os("DLT_WRITE_KNOWN").is_some() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src").join(file);
        let head: String = known_text.lines().take_while(|l| l.starts_with('#')).map(|l| format!("{l}\n")).collect();
        let body: String = found.keys().map(|k| format!("{k}\n")).collect();
        std::fs::write(path, head + &body).unwrap();
    }
    assert!(new.is_empty() && gone.is_empty(), "new:\n{}\n\nno longer differs (remove from {file}):\n{}", new.join("\n"), gone.join("\n"));
}

#[test]
fn a_split_keeps_the_direct_latin_face_and_kerning() {
    use crate::character_spacing_tests::replace_part;
    let product = Product::new();
    let mut doc = cases().into_iter().find(|c| c["id"] == "layout/A4/batang+times/1000/pct160/short").unwrap()["doc"].take();
    doc["blocks"] = json!([{"p": "한글AV가나"}]);
    let bytes = replace_part(&build(&doc).0, "Contents/header.xml", |xml| {
        let start = xml.find("<hh:charPr ").unwrap();
        let end = xml.find("</hh:charProperties>").unwrap();
        let direct = xml[start..end].replacen("id=\"0\"", "id=\"1\"", 1).replace("useKerning=\"0\"", "useKerning=\"1\"");
        xml.replace("latin=\"1\"", "latin=\"0\"").replace("charProperties itemCnt=\"1\"", "charProperties itemCnt=\"2\"")
            .replace("</hh:charProperties>", &format!("{direct}</hh:charProperties>"))
    });
    let bytes = replace_part(&bytes, "Contents/section0.xml", |xml| xml.replace("charPrIDRef=\"0\"", "charPrIDRef=\"1\""));
    let saved = product.change(&bytes, |flow| vec![Operation::SplitParagraph {
        paragraph_id: flow_paragraphs(flow)[0].0.clone(), offset: 2, new_paragraph_id: "tail".into(),
    }]).unwrap();
    let reopened = product.open(&saved).unwrap();
    let scene = HwpxEngine.layout(&reopened, &product.ctx()).unwrap();
    assert!(scene.pages[0].primitives.iter().any(|item| matches!(item,
        designllm_contracts::Primitive::Text { text, style, .. } if text == "AV가나" && style.font_family == "Times New Roman" && style.shaping.unwrap().kerns(style.font_size)
    )));
}

/// Line positions saved by Hangul 11, docs/office/hangul-layout-fix-model.md.
#[test]
#[ignore = "DLT_HANGUL_SYSTEM_FONTS=1 with 함초롬돋움, 함초롬바탕 and Times New Roman"]
fn hangul_script_faces_and_line_positions() {
    use designllm_contracts::{Primitive, EMU_PER_HWPUNIT};

    let product = Product::new();
    let cases = cases();
    for (font, index, count) in [("dotum", 20, 118), ("batang+times", 0, 100)] {
        let id = format!("layout/A4/{font}/1000/pct160/short");
        let case = cases.iter().find(|c| c["id"] == id).unwrap();
        let artifact = product.open(&build(&case["doc"]).0).unwrap();
        let scene = HwpxEngine.layout(&artifact, &product.ctx()).unwrap();
        let paragraphs = flow_paragraphs(crate::body(&artifact).unwrap());
        let regions: Vec<_> = scene.pages.iter().flat_map(|page| &page.source_map).filter(|r| r.logical_range.is_some()).collect();
        assert_eq!(regions.len(), count, "{font}");
        let paragraph = &paragraphs[index].0;
        let lines: Vec<_> = regions.iter().filter(|r| r.logical_range.as_ref().unwrap().paragraph_id == *paragraph).collect();
        if font == "dotum" {
            assert_eq!(lines.len(), 2);
            assert_eq!(lines[1].logical_range.as_ref().unwrap().start, 54);
            assert_eq!(lines[1].bounds.y - lines[0].bounds.y, 1600 * EMU_PER_HWPUNIT);
        } else {
            assert_eq!(lines.len(), 1);
            let first = scene.pages[0].primitives.iter().find_map(|item| match item {
                Primitive::Text { text, shaped, .. } if text.starts_with("P00") => Some(shaped),
                _ => None,
            }).unwrap();
            let face = |i: usize| &first.fonts_used.iter().find(|f| f.key == first.glyphs[i].font_key).unwrap().postscript_name;
            assert_eq!(face(0), "TimesNewRomanPSMT");
            assert_eq!(face(1), face(0));
            assert!(face(4).starts_with("HCRBatang"));
        }
    }
}

#[test]
fn hangul_axes_known_differences_only() {
    ratchet(&replay(), KNOWN, "hangul_axes_known.txt");
}

#[test]
#[ignore = "Strict Hangul equality and invariants over crossed conditions; open issues are listed in hangul_axes_known.txt"]
fn hangul_axes_strict() {
    let found = replay();
    assert!(found.is_empty(), "{}", found.iter().map(|(k, v)| format!("{k}  ({v})")).collect::<Vec<_>>().join("\n"));
}

/// Writes the inputs and product files of the HWPX cases in `$DLT_HANGUL_WORK/specs.jsonl` for the oracle to measure.
#[test]
#[ignore = "oracle step: DLT_HANGUL_WORK=<dir> after `hangul_axes.py specs <dir>`"]
fn hangul_axes_write_inputs() {
    let work = PathBuf::from(std::env::var("DLT_HANGUL_WORK").expect("DLT_HANGUL_WORK"));
    let dir = work.join("hwpx");
    std::fs::create_dir_all(&dir).unwrap();
    let product = Product::new();
    let specs = std::fs::read_to_string(work.join("specs.jsonl")).unwrap();
    let mut lines = String::new();
    for (n, case) in specs.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()).enumerate().filter(|(_, c)| mine(c)) {
        let (input, sha) = build(&case["doc"]);
        let input_file = dir.join(format!("{n:03}.in.hwpx"));
        std::fs::write(&input_file, &input).unwrap();
        let mut record = json!({"id": case["id"], "input_file": input_file, "input_sha": sha, "output_file": null, "output_sha": null, "refused": null});
        match product_output(&product, &case, &input) {
            Ok(output) => {
                let ext = if case["family"] == "convert" { "hwp" } else { "hwpx" };
                let output_file = dir.join(format!("{n:03}.out.{ext}"));
                std::fs::write(&output_file, &output).unwrap();
                record["output_file"] = json!(output_file);
                record["output_sha"] = json!(sha256(&output));
            }
            Err(message) => record["refused"] = json!(message),
        }
        lines.push_str(&format!("{record}\n"));
    }
    std::fs::write(work.join("product-hwpx.jsonl"), lines).unwrap();
}
