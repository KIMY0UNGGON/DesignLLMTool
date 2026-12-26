//! Replay docs/office/hangul-axes2.jsonl: editing and formatting under crossed conditions, every expected value measured
//! by Hancom Hangul (tests/hangul-oracle/hangul_axes2.py). No expected value is written by hand here.
//!
//! Each input is built from its spec and the meta line (character shapes, paragraph shapes, styles, numberings) as plain
//! HWPX XML (`build`); the hash of its parts must equal the hash of the file Hangul measured. Hangul read every input back
//! as written (the oracle's setup check), applied the same edit with its own actions and saved; both saved files are read
//! into the same observation (`observe`, the mirror of the oracle's `observe`): blocks with text, character-shape runs,
//! paragraph shape, style, page break, section start, tables and drawing objects, plus header, footer and footnote text.
//!
//! Compared with Hangul, per aspect (`text`, `runs`, `para`, `break`, `style`, `table`, `object`, `section`): the product's
//! saved file against Hangul's. Layout families also compare the first and last page of every block as the product lays
//! out its file (`pages`, bundled fonts) and as Hangul lays out the product's file (`pages-hangul`), and the anchor page of
//! every picture (`objects`, `objects-hangul`). Style and numbering compare the label Hangul shows on the product's file
//! (`label`). An edit the product has no operation for is `unsupported`; one it refuses is `refused`.
//!
//! Invariants: `untouched` (blocks outside the edit keep their observation), `reopen` (the product opens its file),
//! `repeat` (an unrelated edit after reopening keeps every other block and page), `hangul-read` (Hangul re-saves the
//! product's file with the same observation), `reader` (the oracle's reading of the product's file equals this module's,
//! by hash) and `stale` (the product still saves the measured file).
//!
//! The default test is a ratchet over `hangul_axes2_known.txt` (see hangul_axes.rs); `hangul_axes2_strict` lists every
//! difference; `hangul_axes2_write_inputs` writes the inputs and product files for the oracle (`DLT_HANGUL_WORK`).
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

use designllm_contracts::{
    new_id, sha256, AssetStore, EngineAdapter, FlowBlock, FlowDocument, NodeKind, Operation, Paragraph, ParagraphList, Rect, Style,
    Table, TableCell, TextListKind, TextRange, TextRun, EMU_PER_HWPUNIT,
};
use serde_json::{json, Value};

use crate::hangul_axes::{esc, generated, ratchet, table_ids, Product};
use crate::HwpxEngine;

const CASES: &str = include_str!("../../../../docs/office/hangul-axes2.jsonl");
const KNOWN: &str = include_str!("hangul_axes2_known.txt");
const HP: &str = "http://www.hancom.co.kr/hwpml/2011/paragraph";
const HH: &str = "http://www.hancom.co.kr/hwpml/2011/head";
const HC: &str = "http://www.hancom.co.kr/hwpml/2011/core";
const NS: &str = r#"xmlns:ha="http://www.hancom.co.kr/hwpml/2011/app" xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph" xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section" xmlns:hc="http://www.hancom.co.kr/hwpml/2011/core" xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head""#;
/// The layout-neutral edit of `swap` cases: the character at this offset of the last paragraph, `한` to `환`.
const SWAP_AT: u32 = 5;
const SWAP: (&str, &str) = ("한", "환");
/// The product's unrelated edit for `repeat`: the first character of the last paragraph.
const REPEAT: (&str, &str) = ("끝", "끗");
const TEXT_WIDTH_HU: i64 = 42520;

fn int(v: &Value) -> i64 {
    v.as_i64().unwrap_or_else(|| panic!("integer expected: {v}"))
}

/// A run's text in the spec: a string, or `[i, length]` for the oracle's generated paragraph.
fn run_text(text: &Value) -> String {
    match text {
        Value::Array(g) => generated(int(&g[0]) as usize, int(&g[1]) as usize),
        other => other.as_str().unwrap().to_string(),
    }
}

// ---------------------------------------------------------------- inputs from the spec

fn header_xml(meta: &Value) -> String {
    let faces = meta["faces"].as_array().unwrap();
    let type_info = crate::header::DEFAULT_TYPE_INFO;
    let fonts: String = faces.iter().enumerate().map(|(i, f)| format!(r#"<hh:font id="{i}" face="{}" type="TTF" isEmbedded="0">{type_info}</hh:font>"#, esc(f.as_str().unwrap()))).collect();
    let fontfaces: String = crate::header::LANGS.iter().map(|lang| format!(r#"<hh:fontface lang="{lang}" fontCnt="{}">{fonts}</hh:fontface>"#, faces.len())).collect();
    let side = |tag: &str| format!(r##"<hh:{tag} type="NONE" width="0.1 mm" color="#000000"/>"##);
    let solid = |tag: &str| format!(r##"<hh:{tag} type="SOLID" width="0.12 mm" color="#000000"/>"##);
    let border = |id: u32, s: &dyn Fn(&str) -> String| {
        format!(
            r##"<hh:borderFill id="{id}" threeD="0" shadow="0" centerLine="NONE" breakCellSeparateLine="0"><hh:slash type="NONE" Crooked="0" isCounter="0"/><hh:backSlash type="NONE" Crooked="0" isCounter="0"/>{}{}{}{}<hh:diagonal type="SOLID" width="0.1 mm" color="#000000"/></hh:borderFill>"##,
            s("leftBorder"), s("rightBorder"), s("topBorder"), s("bottomBorder")
        )
    };
    let cs = meta["cs"].as_array().unwrap();
    let char_prs: String = cs
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let f = int(&c["f"]);
            let italic = if int(&c["i"]) == 1 { "<hh:italic/>" } else { "" };
            let bold = if int(&c["b"]) == 1 { "<hh:bold/>" } else { "" };
            format!(
                r##"<hh:charPr id="{i}" height="{h}" textColor="#000000" shadeColor="none" useFontSpace="0" useKerning="0" symMark="NONE" borderFillIDRef="1"><hh:fontRef hangul="{f}" latin="{f}" hanja="{f}" japanese="{f}" other="{f}" symbol="{f}" user="{f}"/><hh:ratio hangul="100" latin="100" hanja="100" japanese="100" other="100" symbol="100" user="100"/><hh:spacing hangul="0" latin="0" hanja="0" japanese="0" other="0" symbol="0" user="0"/><hh:relSz hangul="100" latin="100" hanja="100" japanese="100" other="100" symbol="100" user="100"/><hh:offset hangul="0" latin="0" hanja="0" japanese="0" other="0" symbol="0" user="0"/>{italic}{bold}<hh:underline type="NONE" shape="SOLID" color="#000000"/><hh:strikeout shape="NONE" color="#000000"/><hh:outline type="NONE"/><hh:shadow type="NONE" color="#C0C0C0" offsetX="10" offsetY="10"/></hh:charPr>"##,
                h = int(&c["h"])
            )
        })
        .collect();
    let pp = meta["pp"].as_array().unwrap();
    let para_prs: String = pp
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let (kind, value) = (p["ls"][0].as_str().unwrap(), int(&p["ls"][1]));
            // Hangul writes the HwpUnitChar values in hp:case and twice them in hp:default (a percent stays).
            let margin = |k: i64| {
                let dv = if kind == "FIXED" { 2 * value } else { value };
                format!(
                    r#"<hh:margin><hc:intent value="{}" unit="HWPUNIT"/><hc:left value="{}" unit="HWPUNIT"/><hc:right value="{}" unit="HWPUNIT"/><hc:prev value="{}" unit="HWPUNIT"/><hc:next value="{}" unit="HWPUNIT"/></hh:margin><hh:lineSpacing type="{kind}" value="{}" unit="HWPUNIT"/>"#,
                    k * int(&p["in"]), k * int(&p["l"]), k * int(&p["r"]), k * int(&p["pv"]), k * int(&p["nx"]), if k == 1 { value } else { dv }
                )
            };
            format!(
                r#"<hh:paraPr id="{i}" tabPrIDRef="0" condense="0" fontLineHeight="0" snapToGrid="1" suppressLineNumbers="0" checked="0"><hh:align horizontal="{al}" vertical="BASELINE"/><hh:heading type="{ht}" idRef="{hi}" level="{hl}"/><hh:breakSetting breakLatinWord="KEEP_WORD" breakNonLatinWord="KEEP_WORD" widowOrphan="{wo}" keepWithNext="{kn}" keepLines="0" pageBreakBefore="0" lineWrap="BREAK"/><hh:autoSpacing eAsianEng="0" eAsianNum="0"/><hp:switch><hp:case hp:required-namespace="http://www.hancom.co.kr/hwpml/2016/HwpUnitChar">{case}</hp:case><hp:default>{default}</hp:default></hp:switch><hh:border borderFillIDRef="1" offsetLeft="0" offsetRight="0" offsetTop="0" offsetBottom="0" connect="0" ignoreMargin="0"/></hh:paraPr>"#,
                al = p["al"].as_str().unwrap(),
                ht = p["hd"][0].as_str().unwrap(),
                hi = int(&p["hd"][1]),
                hl = int(&p["hd"][2]),
                wo = int(&p["wo"]),
                kn = int(&p["kn"]),
                case = margin(1),
                default = margin(2),
            )
        })
        .collect();
    let styles = meta["styles"].as_array().unwrap();
    let style_xml: String = styles
        .iter()
        .enumerate()
        .map(|(i, s)| {
            format!(
                r#"<hh:style id="{i}" type="PARA" name="{}" engName="{}" paraPrIDRef="{}" charPrIDRef="{}" nextStyleIDRef="{i}" langID="1042" lockForm="0"/>"#,
                esc(s[0].as_str().unwrap()),
                esc(s[1].as_str().unwrap()),
                int(&s[2]),
                int(&s[3])
            )
        })
        .collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes" ?><hh:head {NS} version="1.5" secCnt="1"><hh:beginNum page="1" footnote="1" endnote="1" pic="1" tbl="1" equation="1"/><hh:refList><hh:fontfaces itemCnt="{langs}">{fontfaces}</hh:fontfaces><hh:borderFills itemCnt="2">{b1}{b2}</hh:borderFills><hh:charProperties itemCnt="{ncs}">{char_prs}</hh:charProperties><hh:tabProperties itemCnt="1"><hh:tabPr id="0" autoTabLeft="0" autoTabRight="0"/></hh:tabProperties>{numberings}{bullets}<hh:paraProperties itemCnt="{npp}">{para_prs}</hh:paraProperties><hh:styles itemCnt="{nst}">{style_xml}</hh:styles></hh:refList><hh:compatibleDocument targetProgram="HWP201X"><hh:layoutCompatibility/></hh:compatibleDocument><hh:docOption><hh:linkinfo path="" pageInherit="0" footnoteInherit="0"/></hh:docOption><hh:trackchageConfig flags="56"/></hh:head>"#,
        langs = crate::header::LANGS.len(),
        b1 = border(1, &side),
        b2 = border(2, &solid),
        ncs = cs.len(),
        npp = pp.len(),
        nst = styles.len(),
        numberings = meta["numberings"].as_str().unwrap(),
        bullets = meta["bullets"].as_str().unwrap(),
    )
}

fn runs_xml(runs: &Value, lead: &str, obj: &str, note: &str) -> String {
    let runs = runs.as_array().unwrap();
    let mut out = String::new();
    if !lead.is_empty() {
        out.push_str(&format!(r#"<hp:run charPrIDRef="{}">{lead}</hp:run>"#, int(&runs[0][1])));
    }
    for (k, run) in runs.iter().enumerate() {
        let first = if k == 0 { obj } else { "" };
        let last = if k + 1 == runs.len() { note } else { "" };
        out.push_str(&format!(r#"<hp:run charPrIDRef="{}">{first}<hp:t>{}</hp:t>{last}</hp:run>"#, int(&run[1]), esc(&run_text(&run[0]))));
    }
    out
}

fn sub_list(text_width: i64, text_height: i64, paras: &str) -> String {
    format!(r#"<hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="TOP" linkListIDRef="0" linkListNextIDRef="0" textWidth="{text_width}" textHeight="{text_height}" hasTextRef="0" hasNumRef="0">{paras}</hp:subList>"#)
}

fn p_xml(pp: i64, st: i64, runs: &str) -> String {
    format!(r#"<hp:p id="0" paraPrIDRef="{pp}" styleIDRef="{st}" pageBreak="0" columnBreak="0" merged="0">{runs}</hp:p>"#)
}

fn table_xml(table: &Value) -> String {
    let (rows, cols) = (int(&table["rows"]), int(&table["cols"]));
    let width = TEXT_WIDTH_HU / cols;
    let mut trs = String::new();
    for r in 0..rows {
        let mut tcs = String::new();
        for cell in table["cells"].as_array().unwrap().iter().filter(|c| int(&c[0]) == r) {
            let c = int(&cell[1]);
            let p = p_xml(0, 0, &runs_xml(&cell[2], "", "", ""));
            tcs.push_str(&format!(
                r#"<hp:tc name="" header="0" hasMargin="0" protect="0" editable="0" dirty="0" borderFillIDRef="2"><hp:subList id="" textDirection="HORIZONTAL" lineWrap="BREAK" vertAlign="CENTER" linkListIDRef="0" linkListNextIDRef="0" textWidth="0" textHeight="0" hasTextRef="0" hasNumRef="0">{p}</hp:subList><hp:cellAddr colAddr="{c}" rowAddr="{r}"/><hp:cellSpan colSpan="1" rowSpan="1"/><hp:cellSz width="{width}" height="1800"/><hp:cellMargin left="510" right="510" top="141" bottom="141"/></hp:tc>"#
            ));
        }
        trs.push_str(&format!("<hp:tr>{tcs}</hp:tr>"));
    }
    format!(
        r#"<hp:tbl id="1000" zOrder="0" numberingType="TABLE" textWrap="TOP_AND_BOTTOM" textFlow="BOTH_SIDES" lock="0" dropcapstyle="None" pageBreak="CELL" repeatHeader="0" rowCnt="{rows}" colCnt="{cols}" cellSpacing="0" borderFillIDRef="2" noAdjust="0"><hp:sz width="{tw}" widthRelTo="ABSOLUTE" height="{th}" heightRelTo="ABSOLUTE" protect="0"/><hp:pos treatAsChar="1" affectLSpacing="0" flowWithText="1" allowOverlap="0" holdAnchorAndSO="0" vertRelTo="PARA" horzRelTo="COLUMN" vertAlign="TOP" horzAlign="LEFT" vertOffset="0" horzOffset="0"/><hp:outMargin left="283" right="283" top="283" bottom="283"/><hp:inMargin left="510" right="510" top="141" bottom="141"/>{trs}</hp:tbl>"#,
        tw = width * cols,
        th = 1800 * rows,
    )
}

/// A picture as Hangul 11 writes an inserted one, with the spec's position.
fn pic_xml(meta: &Value, obj: &Value) -> String {
    let (w, h) = (int(&meta["pic"][0]), int(&meta["pic"][1]));
    let floating = int(&obj["inline"]) == 0;
    format!(
        r#"<hp:pic id="5000" zOrder="1" numberingType="PICTURE" textWrap="{wrap}" textFlow="BOTH_SIDES" lock="0" dropcapstyle="None" href="" groupLevel="0" instid="5001" reverse="0"><hp:offset x="0" y="0"/><hp:orgSz width="{w}" height="{h}"/><hp:curSz width="0" height="0"/><hp:flip horizontal="0" vertical="0"/><hp:rotationInfo angle="0" centerX="{cx}" centerY="{cy}" rotateimage="1"/><hp:renderingInfo><hc:transMatrix e1="1" e2="0" e3="0" e4="0" e5="1" e6="0"/><hc:scaMatrix e1="1" e2="0" e3="0" e4="0" e5="1" e6="0"/><hc:rotMatrix e1="1" e2="0" e3="0" e4="0" e5="1" e6="0"/></hp:renderingInfo><hp:imgRect><hc:pt0 x="0" y="0"/><hc:pt1 x="{w}" y="0"/><hc:pt2 x="{w}" y="{h}"/><hc:pt3 x="0" y="{h}"/></hp:imgRect><hp:imgClip left="0" right="0" top="0" bottom="0"/><hp:inMargin left="0" right="0" top="0" bottom="0"/><hp:imgDim dimwidth="0" dimheight="0"/><hc:img binaryItemIDRef="image1" bright="0" contrast="0" effect="REAL_PIC" alpha="0"/><hp:effects/><hp:sz width="{w}" widthRelTo="ABSOLUTE" height="{h}" heightRelTo="ABSOLUTE" protect="0"/><hp:pos treatAsChar="{inline}" affectLSpacing="0" flowWithText="{flow}" allowOverlap="{overlap}" holdAnchorAndSO="0" vertRelTo="{vrel}" horzRelTo="{hrel}" vertAlign="TOP" horzAlign="LEFT" vertOffset="{voff}" horzOffset="{hoff}"/><hp:outMargin left="0" right="0" top="0" bottom="0"/></hp:pic>"#,
        wrap = obj["wrap"].as_str().unwrap(),
        cx = w / 2,
        cy = h / 2,
        inline = int(&obj["inline"]),
        flow = if obj["vrel"] == "PAPER" { 0 } else { 1 },
        overlap = if floating { 1 } else { 0 },
        vrel = obj["vrel"].as_str().unwrap(),
        hrel = obj["hrel"].as_str().unwrap(),
        voff = int(&obj["voff"]),
        hoff = int(&obj["hoff"]),
    )
}

fn section_xml(meta: &Value, doc: &Value) -> String {
    let page = &doc["page"];
    let note = r##"<hp:autoNumFormat type="DIGIT" userChar="" prefixChar="" suffixChar=")" supscript="0"/><hp:noteLine length="-1" type="SOLID" width="0.12 mm" color="#000000"/><hp:noteSpacing betweenNotes="283" belowLine="567" aboveLine="850"/><hp:numbering type="CONTINUOUS" newNum="1"/><hp:placement place="EACH_COLUMN" beneathText="0"/>"##;
    let end_note = r##"<hp:autoNumFormat type="DIGIT" userChar="" prefixChar="" suffixChar=")" supscript="0"/><hp:noteLine length="14692344" type="SOLID" width="0.12 mm" color="#000000"/><hp:noteSpacing betweenNotes="0" belowLine="567" aboveLine="850"/><hp:numbering type="CONTINUOUS" newNum="1"/><hp:placement place="END_OF_DOCUMENT" beneathText="0"/>"##;
    let borders: String = ["BOTH", "EVEN", "ODD"]
        .iter()
        .map(|kind| format!(r#"<hp:pageBorderFill type="{kind}" borderFillIDRef="1" textBorder="PAPER" headerInside="0" footerInside="0" fillArea="PAPER"><hp:offset left="1417" right="1417" top="1417" bottom="1417"/></hp:pageBorderFill>"#))
        .collect();
    let g = |k: &str| int(&page[k]);
    let mut lead = format!(
        r#"<hp:secPr id="" textDirection="HORIZONTAL" spaceColumns="1134" tabStop="8000" tabStopVal="4000" tabStopUnit="HWPUNIT" outlineShapeIDRef="1" memoShapeIDRef="0" textVerticalWidthHead="0" masterPageCnt="0"><hp:grid lineGrid="0" charGrid="0" wonggojiFormat="0"/><hp:startNum pageStartsOn="BOTH" page="0" pic="0" tbl="0" equation="0"/><hp:visibility hideFirstHeader="0" hideFirstFooter="0" hideFirstMasterPage="0" border="SHOW_ALL" fill="SHOW_ALL" hideFirstPageNum="0" hideFirstEmptyLine="0" showLineNumber="0"/><hp:lineNumberShape restartType="0" countBy="0" distance="0" startNumber="0"/><hp:pagePr landscape="WIDELY" width="{}" height="{}" gutterType="LEFT_ONLY"><hp:margin header="{}" footer="{}" gutter="0" left="{}" right="{}" top="{}" bottom="{}"/></hp:pagePr><hp:footNotePr>{note}</hp:footNotePr><hp:endNotePr>{end_note}</hp:endNotePr>{borders}</hp:secPr><hp:ctrl><hp:colPr id="" type="NEWSPAPER" layout="LEFT" colCount="1" sameSz="1" sameGap="0"/></hp:ctrl>"#,
        g("width"), g("height"), g("header"), g("footer"), g("left"), g("right"), g("top"), g("bottom")
    );
    let text_width = g("width") - g("left") - g("right");
    for (kind, id) in [("header", 1), ("footer", 2)] {
        if let Some(text) = doc[kind].as_str() {
            let p = p_xml(0, 0, &format!(r#"<hp:run charPrIDRef="0"><hp:t>{}</hp:t></hp:run>"#, esc(text)));
            lead.push_str(&format!(r#"<hp:ctrl><hp:{kind} id="{id}" applyPageType="BOTH">{}</hp:{kind}></hp:ctrl>"#, sub_list(text_width, g(kind), &p)));
        }
    }
    let mut body = String::new();
    for (i, block) in doc["blocks"].as_array().unwrap().iter().enumerate() {
        let lead = if i == 0 { lead.as_str() } else { "" };
        if let Some(table) = block.get("table") {
            let lead_run = if lead.is_empty() { String::new() } else { format!(r#"<hp:run charPrIDRef="0">{lead}</hp:run>"#) };
            body.push_str(&p_xml(0, 0, &format!(r#"{lead_run}<hp:run charPrIDRef="0">{}<hp:t/></hp:run>"#, table_xml(table))));
            continue;
        }
        let obj = block.get("obj").map(|o| pic_xml(meta, o)).unwrap_or_default();
        let note = match block["note"].as_str() {
            Some(text) => {
                let auto = r#"<hp:ctrl><hp:autoNum num="1" numType="FOOTNOTE"><hp:autoNumFormat type="DIGIT" userChar="" prefixChar="" suffixChar=")" supscript="0"/></hp:autoNum></hp:ctrl>"#;
                let p = p_xml(0, 0, &format!(r#"<hp:run charPrIDRef="0">{auto}<hp:t> {}</hp:t></hp:run>"#, esc(text)));
                format!(r#"<hp:ctrl><hp:footNote number="1" suffixChar="41" instId="2000">{}</hp:footNote></hp:ctrl><hp:t/>"#, sub_list(0, 0, &p))
            }
            None => String::new(),
        };
        body.push_str(&p_xml(int(&block["pp"]), int(&block["st"]), &runs_xml(&block["runs"], lead, &obj, &note)));
    }
    format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes" ?><hs:sec {NS}>{body}</hs:sec>"#)
}

fn png(meta: &Value) -> Vec<u8> {
    let hex = meta["png"].as_str().unwrap();
    (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
}

/// Hash of every part of a package by name, as the oracle's `parts_sha`.
fn parts_sha(bytes: &[u8]) -> String {
    let pkg = designllm_package::Package::open(bytes).unwrap();
    let mut names = pkg.names();
    names.sort();
    let mut all = Vec::new();
    for name in names {
        all.extend(name.as_bytes());
        all.push(0);
        all.extend(pkg.part(&name).unwrap());
        all.push(0);
    }
    sha256(&all)
}

/// The input file of a spec and the hash of its parts.
fn build(meta: &Value, doc: &Value) -> (Vec<u8>, String) {
    let page = &doc["page"];
    let g = |k: &str| int(&page[k]);
    let blank = crate::template::blank_package_as(crate::template::MEASURED_APP_VERSION, g("width"), g("height"), (g("left"), g("right"), g("top"), g("bottom"))).unwrap();
    let mut pkg = designllm_package::Package::open(&blank).unwrap();
    pkg.set_part(crate::package::HEADER, header_xml(meta).into_bytes()).unwrap();
    pkg.set_part("Contents/section0.xml", section_xml(meta, doc).into_bytes()).unwrap();
    if doc["blocks"].as_array().unwrap().iter().any(|b| b.get("obj").is_some()) {
        let hpf = String::from_utf8(pkg.part(crate::package::CONTENT_HPF).unwrap().to_vec()).unwrap();
        let item = r#"<opf:item id="image1" href="BinData/image1.png" media-type="image/png" isEmbeded="1"/>"#;
        pkg.set_part(crate::package::CONTENT_HPF, hpf.replacen("</opf:manifest>", &format!("{item}</opf:manifest>"), 1).into_bytes()).unwrap();
        pkg.set_part("BinData/image1.png", png(meta)).unwrap();
    }
    let bytes = pkg.encode().unwrap();
    let sha = parts_sha(&bytes);
    (bytes, sha)
}

// ---------------------------------------------------------------- the observation (mirror of the oracle's `observe`)

type XNode<'a, 'i> = roxmltree::Node<'a, 'i>;

fn is(n: XNode<'_, '_>, ns: &str, name: &str) -> bool {
    n.is_element() && n.tag_name().namespace() == Some(ns) && n.tag_name().name() == name
}

fn child<'a, 'i>(n: XNode<'a, 'i>, ns: &str, name: &str) -> Option<XNode<'a, 'i>> {
    n.children().find(|c| is(*c, ns, name))
}

fn first<'a, 'i>(n: XNode<'a, 'i>, ns: &str, name: &str) -> Option<XNode<'a, 'i>> {
    n.descendants().find(|c| is(*c, ns, name))
}

fn num(n: Option<XNode<'_, '_>>, attr: &str) -> i64 {
    n.and_then(|n| n.attribute(attr)).and_then(|v| v.parse().ok()).unwrap_or(0)
}

fn flag(v: Option<&str>) -> i64 {
    matches!(v, Some("1" | "true")) as i64
}

struct Head {
    cs: HashMap<String, Value>,
    pp: HashMap<String, (Value, i64)>,
    st: HashMap<String, String>,
}

fn read_head(root: XNode<'_, '_>) -> Head {
    let mut faces: HashMap<String, HashMap<String, String>> = HashMap::new();
    for face in root.descendants().filter(|n| is(*n, HH, "fontface")) {
        let map = face.children().filter(|f| is(*f, HH, "font")).map(|f| (f.attribute("id").unwrap_or("").to_string(), f.attribute("face").unwrap_or("").to_string())).collect();
        faces.insert(face.attribute("lang").unwrap_or("").to_string(), map);
    }
    let face = |lang: &str, id: &str| faces.get(lang).and_then(|m| m.get(id)).cloned().unwrap_or_default();
    let mut cs = HashMap::new();
    for c in root.descendants().filter(|n| is(*n, HH, "charPr")) {
        let font_ref = child(c, HH, "fontRef");
        let underline = child(c, HH, "underline");
        let value = json!([
            num(Some(c), "height"),
            child(c, HH, "bold").is_some() as i64,
            child(c, HH, "italic").is_some() as i64,
            underline.is_some_and(|u| u.attribute("type").unwrap_or("NONE") != "NONE") as i64,
            face("HANGUL", font_ref.and_then(|f| f.attribute("hangul")).unwrap_or("0")),
            face("LATIN", font_ref.and_then(|f| f.attribute("latin")).unwrap_or("0")),
        ]);
        cs.insert(c.attribute("id").unwrap_or("").to_string(), value);
    }
    let mut pp = HashMap::new();
    for p in root.descendants().filter(|n| is(*n, HH, "paraPr")) {
        let (align, head, brk) = (child(p, HH, "align"), child(p, HH, "heading"), child(p, HH, "breakSetting"));
        let line = first(p, HH, "lineSpacing");
        let mut v = vec![json!(align.and_then(|a| a.attribute("horizontal")).unwrap_or("JUSTIFY"))];
        for k in ["intent", "left", "right", "prev", "next"] {
            v.push(json!(num(first(p, HC, k), "value")));
        }
        v.push(json!(line.and_then(|l| l.attribute("type")).unwrap_or("PERCENT")));
        v.push(json!(if line.is_some() { num(line, "value") } else { 160 }));
        v.push(json!(flag(brk.and_then(|b| b.attribute("keepWithNext")))));
        v.push(json!(flag(brk.and_then(|b| b.attribute("widowOrphan")))));
        v.push(json!(head.and_then(|h| h.attribute("type")).unwrap_or("NONE")));
        v.push(json!(num(head, "level")));
        pp.insert(p.attribute("id").unwrap_or("").to_string(), (Value::Array(v), flag(brk.and_then(|b| b.attribute("pageBreakBefore")))));
    }
    let st = root.descendants().filter(|n| is(*n, HH, "style")).map(|s| (s.attribute("id").unwrap_or("").to_string(), s.attribute("name").unwrap_or("").to_string())).collect();
    Head { cs, pp, st }
}

fn merge_runs(runs: Vec<(usize, Value)>) -> Value {
    let mut out: Vec<(usize, Value)> = Vec::new();
    for (n, cs) in runs {
        if n == 0 {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.1 == cs => last.0 += n,
            _ => out.push((n, cs)),
        }
    }
    Value::Array(out.into_iter().map(|(n, cs)| json!([n, cs])).collect())
}

fn obj_obs(el: XNode<'_, '_>) -> Value {
    let (pos, sz) = (child(el, HP, "pos"), child(el, HP, "sz"));
    let s = |a: &str| pos.and_then(|p| p.attribute(a)).unwrap_or("").to_string();
    json!([el.tag_name().name(), num(pos, "treatAsChar"), s("vertRelTo"), s("horzRelTo"), num(pos, "vertOffset"), num(pos, "horzOffset"), el.attribute("textWrap"), num(sz, "width"), num(sz, "height")])
}

fn sub_paras(sub: Option<XNode<'_, '_>>, head: &Head) -> Vec<Value> {
    let Some(sub) = sub else { return Vec::new() };
    sub.children().filter(|c| is(*c, HP, "p")).map(|p| {
        let o = para_obs(p, head, None);
        json!([o["t"], o["runs"]])
    }).collect()
}

fn table_obs(tbl: XNode<'_, '_>, head: &Head) -> Value {
    let mut cells = Vec::new();
    for tr in tbl.children().filter(|c| is(*c, HP, "tr")) {
        for tc in tr.children().filter(|c| is(*c, HP, "tc")) {
            let (addr, span) = (child(tc, HP, "cellAddr"), child(tc, HP, "cellSpan"));
            cells.push((num(addr, "rowAddr"), num(addr, "colAddr"), num(span, "rowSpan"), num(span, "colSpan"), sub_paras(child(tc, HP, "subList"), head)));
        }
    }
    cells.sort_by_key(|c| (c.0, c.1));
    json!({"rows": num(Some(tbl), "rowCnt"), "cols": num(Some(tbl), "colCnt"), "cells": cells.into_iter().map(|(r, c, rs, cs, p)| json!([r, c, rs, cs, p])).collect::<Vec<_>>()})
}

fn para_obs(p: XNode<'_, '_>, head: &Head, mut subs: Option<&mut BTreeMap<&'static str, Vec<Value>>>) -> Value {
    let (mut text, mut runs, mut tables, mut objs, mut sec) = (String::new(), Vec::new(), Vec::new(), Vec::new(), false);
    for run in p.children().filter(|c| is(*c, HP, "run")) {
        let cs = head.cs[run.attribute("charPrIDRef").unwrap_or("0")].clone();
        for ch in run.children().filter(|c| c.is_element()) {
            if is(ch, HP, "t") {
                let s: String = ch.descendants().filter(|n| n.is_text()).map(|n| n.text().unwrap_or("")).collect();
                runs.push((s.chars().count(), cs.clone()));
                text.push_str(&s);
            } else if is(ch, HP, "tbl") {
                tables.push(table_obs(ch, head));
            } else if is(ch, HP, "secPr") {
                sec = true;
            } else if is(ch, HP, "ctrl") {
                for c in ch.children().filter(|c| c.is_element()) {
                    let kind = match c.tag_name().name() {
                        "header" if is(c, HP, "header") => "header",
                        "footer" if is(c, HP, "footer") => "footer",
                        "footNote" if is(c, HP, "footNote") => "note",
                        _ => continue,
                    };
                    if let Some(subs) = subs.as_deref_mut() {
                        subs.get_mut(kind).unwrap().extend(sub_paras(child(c, HP, "subList"), head));
                    }
                }
            } else if child(ch, HP, "pos").is_some() {
                objs.push(obj_obs(ch));
            }
        }
    }
    let (shape, pbb) = head.pp[p.attribute("paraPrIDRef").unwrap_or("0")].clone();
    let mut out = json!({
        "t": text,
        "runs": merge_runs(runs),
        "pp": shape,
        "st": head.st.get(p.attribute("styleIDRef").unwrap_or("0")).cloned().unwrap_or_default(),
        "pb": (flag(p.attribute("pageBreak")) == 1 || pbb == 1) as i64,
    });
    if !tables.is_empty() {
        out["tbl"] = Value::Array(tables);
    }
    if !objs.is_empty() {
        out["obj"] = Value::Array(objs);
    }
    if sec {
        out["sec"] = json!(1);
    }
    out
}

/// The observation of a saved HWPX, as the oracle's `observe` reads it.
fn observe(bytes: &[u8]) -> Value {
    let pkg = designllm_package::Package::open(bytes).unwrap();
    let header = String::from_utf8(pkg.part(crate::package::HEADER).unwrap().to_vec()).unwrap();
    let header = roxmltree::Document::parse(&header).unwrap();
    let head = read_head(header.root_element());
    let mut names: Vec<(i64, String)> = pkg
        .names()
        .into_iter()
        .filter(|n| n.starts_with("Contents/section") && n.ends_with(".xml"))
        .map(|n| (n["Contents/section".len()..n.len() - 4].parse().unwrap(), n))
        .collect();
    names.sort();
    let (mut secs, mut blocks) = (Vec::new(), Vec::new());
    let mut subs: BTreeMap<&'static str, Vec<Value>> = BTreeMap::from([("header", Vec::new()), ("footer", Vec::new()), ("note", Vec::new())]);
    for (_, name) in names {
        let xml = String::from_utf8(pkg.part(&name).unwrap().to_vec()).unwrap();
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let root = doc.root_element();
        let page = first(root, HP, "pagePr");
        secs.push(match page {
            Some(page) => {
                let margin = child(page, HP, "margin");
                json!([num(Some(page), "width"), num(Some(page), "height"), page.attribute("landscape"), num(margin, "left"), num(margin, "right"), num(margin, "top"), num(margin, "bottom")])
            }
            None => json!([]),
        });
        for p in root.children().filter(|c| is(*c, HP, "p")) {
            blocks.push(para_obs(p, &head, Some(&mut subs)));
        }
    }
    json!({"secs": secs, "blocks": blocks, "subs": subs})
}

/// JSON with sorted keys and no spaces: the oracle's `canonical` (json.dumps(sort_keys=True, separators=(",", ":"))).
fn canonical(v: &Value) -> String {
    match v {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            format!("{{{}}}", keys.iter().map(|k| format!("{}:{}", serde_json::to_string(k).unwrap(), canonical(&map[*k]))).collect::<Vec<_>>().join(","))
        }
        Value::Array(items) => format!("[{}]", items.iter().map(canonical).collect::<Vec<_>>().join(",")),
        other => serde_json::to_string(other).unwrap(),
    }
}

fn obs_sha(obs: &Value) -> String {
    sha256(canonical(obs).as_bytes())
}

/// The observation split into the aspects that are compared and reported one by one.
fn aspects(obs: &Value) -> Vec<(&'static str, Value)> {
    let blocks = obs["blocks"].as_array().unwrap();
    let map = |f: &dyn Fn(&Value) -> Value| Value::Array(blocks.iter().map(f).collect());
    let cells = |what: usize| {
        map(&|b| match b.get("tbl") {
            Some(tables) => Value::Array(tables.as_array().unwrap().iter().map(|t| Value::Array(t["cells"].as_array().unwrap().iter().map(|c| Value::Array(c[4].as_array().unwrap().iter().map(|p| p[what].clone()).collect())).collect())).collect()),
            None => Value::Null,
        })
    };
    let subs = |what: usize| {
        let s = &obs["subs"];
        json!(["header", "footer", "note"].iter().map(|k| Value::Array(s[k].as_array().unwrap().iter().map(|p| p[what].clone()).collect())).collect::<Vec<_>>())
    };
    vec![
        ("text", json!([map(&|b| b["t"].clone()), cells(0), subs(0)])),
        ("runs", json!([map(&|b| b["runs"].clone()), cells(1), subs(1)])),
        ("para", map(&|b| b["pp"].clone())),
        ("break", map(&|b| b["pb"].clone())),
        ("style", map(&|b| b["st"].clone())),
        ("table", map(&|b| match b.get("tbl") {
            Some(tables) => Value::Array(tables.as_array().unwrap().iter().map(|t| json!([t["rows"], t["cols"], t["cells"].as_array().unwrap().iter().map(|c| json!([c[0], c[1], c[2], c[3]])).collect::<Vec<_>>()])).collect()),
            None => Value::Null,
        })),
        ("object", map(&|b| b.get("obj").cloned().unwrap_or(Value::Null))),
        ("section", json!([obs["secs"], map(&|b| b.get("sec").cloned().unwrap_or(json!(0)))])),
    ]
}

fn short(v: &Value) -> String {
    let s = v.to_string();
    if s.chars().count() > 360 { format!("{}…", s.chars().take(360).collect::<String>()) } else { s }
}

/// Where two values first differ: the index path and both values there.
fn where_differ(a: &Value, b: &Value) -> String {
    match (a, b) {
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
            for (i, (p, q)) in x.iter().zip(y).enumerate() {
                if p != q {
                    return format!("[{i}]{}", where_differ(p, q));
                }
            }
            String::new()
        }
        _ => format!(": {} / {}", short(a), short(b)),
    }
}

// ---------------------------------------------------------------- the product

enum Outcome {
    /// The product's engine or its save verification refused the edit.
    Refused(String),
}

/// The blocks as the cases count them: a floating object belongs to the paragraph that holds it, whose id begins the object's id,
/// and is not a block of its own.
fn flat(flow: &FlowDocument) -> Vec<&FlowBlock> {
    let mut out = Vec::new();
    let mut host = None;
    for block in flow.sections.iter().flat_map(|s| s.blocks.iter()) {
        let id = match block {
            FlowBlock::Paragraph(p) => {
                host = Some(format!("{}/", p.id));
                &p.id
            }
            FlowBlock::Table(t) => &t.id,
            FlowBlock::Image(node) => &node.id,
            FlowBlock::Opaque { id, .. } => id,
        };
        if !host.as_ref().is_some_and(|host| id.starts_with(host.as_str())) {
            out.push(block);
        }
    }
    out
}

fn paragraph_at<'a>(blocks: &[&'a FlowBlock], i: usize) -> Result<&'a Paragraph, Outcome> {
    match blocks.get(i) {
        Some(FlowBlock::Paragraph(p)) => Ok(p),
        other => Err(Outcome::Refused(format!("the product models block {i} as {}", other.map(|b| kind_of(b)).unwrap_or("nothing")))),
    }
}

fn kind_of(b: &FlowBlock) -> &'static str {
    match b {
        FlowBlock::Paragraph(_) => "a paragraph",
        FlowBlock::Table(_) => "a table",
        FlowBlock::Image(_) => "a picture",
        FlowBlock::Opaque { .. } => "an opaque block",
    }
}

fn last_paragraph(flow: &FlowDocument) -> Option<&Paragraph> {
    flat(flow).into_iter().rev().find_map(|b| match b {
        FlowBlock::Paragraph(p) => Some(p),
        _ => None,
    })
}

fn style_names(meta: &Value) -> Vec<String> {
    meta["styles"].as_array().unwrap().iter().map(|s| s[0].as_str().unwrap().to_string()).collect()
}

/// A new paragraph as the product's client writes one: the format, style and character style of the document's last
/// paragraph (plain 바탕글 in every input), with the spec's text, style and page break. A named style's character
/// style, which the model lists in `styles`, is the run's style; the model has no paragraph format for a named style.
fn new_paragraph(flow: &FlowDocument, model: &Paragraph, text: &str, style: Option<String>, page_break: bool) -> Paragraph {
    let named = style.as_ref().and_then(|name| flow.styles.get(name)).cloned();
    let run_style = named.or_else(|| model.runs.first().map(|r| r.style.clone())).unwrap_or_default();
    let mut format = model.format.clone();
    format.page_break_before = page_break;
    Paragraph { id: new_id(), runs: vec![TextRun { id: new_id(), text: text.into(), style: run_style, protected: false }], style_ref: style.or(model.style_ref.clone()), format }
}

fn edit_ops(product: &Product, meta: &Value, case: &Value, artifact: &designllm_contracts::Artifact) -> Result<Vec<Operation>, Outcome> {
    let flow = crate::body(artifact).unwrap();
    let e = &case["edit"];
    let blocks = flat(flow);
    let n = |v: &Value| int(v) as usize;
    let model = last_paragraph(flow).ok_or_else(|| Outcome::Refused("no paragraph in the model".into()))?;
    match e["kind"].as_str().unwrap() {
        "text" => {
            let paragraph_id = match e["where"].as_str().unwrap() {
                "body" => paragraph_at(&blocks, n(&e["block"]))?.id.clone(),
                "cell" => match blocks.get(n(&e["block"])) {
                    Some(FlowBlock::Table(t)) => match t.rows[n(&e["cell"][0])][n(&e["cell"][1])].blocks.first() {
                        Some(FlowBlock::Paragraph(p)) => p.id.clone(),
                        _ => return Err(Outcome::Refused("the cell has no paragraph".into())),
                    },
                    _ => return Err(Outcome::Refused("the product models no table there".into())),
                },
                place => {
                    let tag = if place == "note" { "footNote" } else { place };
                    let scene = HwpxEngine.layout(artifact, &product.ctx()).map_err(|e| Outcome::Refused(e.message))?;
                    scene.pages.iter().flat_map(|p| &p.primitives).find_map(|p| {
                        let designllm_contracts::Primitive::Text { node_id, .. } = p else { return None };
                        let (id, _) = node_id.rsplit_once("#r")?;
                        id.contains(&format!("hp:{tag}")).then(|| id.to_owned())
                    }).ok_or_else(|| Outcome::Refused(format!("no drawn {place} paragraph")))?
                }
            };
            // The oracle types over the selection: Hangul deletes it, then inserts the text at the caret.
            // The oracle starts after the automatic number. The layout includes it as one grapheme.
            let offset = u32::from(e["where"] == "note");
            let (start, end, text) = (offset + n(&e["start"]) as u32, offset + n(&e["end"]) as u32, e["text"].as_str().unwrap().to_string());
            let replace = |end: u32, text: String| Operation::ReplaceText { range: TextRange { paragraph_id: paragraph_id.clone(), start, end }, text };
            Ok(if start < end && !text.is_empty() { vec![replace(end, String::new()), replace(start, text)] } else { vec![replace(end, text)] })
        }
        "swap" => Ok(vec![Operation::ReplaceText { range: TextRange { paragraph_id: model.id.clone(), start: SWAP_AT, end: SWAP_AT + 1 }, text: SWAP.1.into() }]),
        "para" => {
            let mut ops = Vec::new();
            for b in e["blocks"].as_array().unwrap() {
                let p = paragraph_at(&blocks, n(b))?;
                let mut f = p.format.clone();
                for (key, value) in e["set"].as_object().unwrap() {
                    let hu = |v: &Value| int(v) * EMU_PER_HWPUNIT;
                    match key.as_str() {
                        "al" => f.align = value.as_str().unwrap().to_ascii_lowercase(),
                        "l" => f.left_indent = hu(value),
                        "r" => f.right_indent = hu(value),
                        "in" => f.indent = hu(value),
                        "pv" => f.space_before = hu(value),
                        "nx" => f.space_after = hu(value),
                        "ls" if value[0] == "PERCENT" => {
                            f.line_spacing_percent = Some(int(&value[1]) as u32);
                        }
                        "ls" => {
                            f.line_spacing_percent = None;
                            f.line_spacing = hu(&value[1]);
                        }
                        "pb" => f.page_break_before = true,
                        other => panic!("unknown paragraph change {other}"),
                    }
                }
                ops.push(Operation::SetParagraphFormat { paragraph_id: p.id.clone(), format: f });
            }
            Ok(ops)
        }
        "style" => {
            let style = &style_names(meta)[n(&e["style"])];
            e["blocks"].as_array().unwrap().iter().map(|b| Ok(Operation::SetParagraphStyle { paragraph_id: paragraph_at(&blocks, n(b))?.id.clone(), style: style.clone() })).collect()
        }
        // An outline level is a named style (개요 n).
        "level" if e["list"] == "outline" => {
            Ok(vec![Operation::SetParagraphStyle { paragraph_id: paragraph_at(&blocks, n(&e["block"]))?.id.clone(), style: format!("개요 {}", int(&e["level"]) + 1) }])
        }
        "level" => {
            let p = paragraph_at(&blocks, n(&e["block"]))?;
            let mut f = p.format.clone();
            f.list = Some(ParagraphList { kind: TextListKind::Numbered, level: int(&e["level"]) as u8, marker: None });
            Ok(vec![Operation::SetParagraphFormat { paragraph_id: p.id.clone(), format: f }])
        }
        "insert" => {
            let block = &e["block"];
            let names = style_names(meta);
            let new = if let Some(text) = block.get("p") {
                let style = block.get("st").map(|s| names[n(s)].clone());
                FlowBlock::Paragraph(new_paragraph(flow, model, &run_text(text), style, block.get("pb").is_some_and(|v| int(v) == 1)))
            } else if let Some(table) = block.get("table") {
                let (rows, cols) = (n(&table["rows"]), n(&table["cols"]));
                let mut grid: Vec<Vec<TableCell>> = Vec::new();
                for r in 0..rows {
                    let mut row = Vec::new();
                    for c in 0..cols {
                        let cell = table["cells"].as_array().unwrap().iter().find(|x| n(&x[0]) == r && n(&x[1]) == c).unwrap();
                        let text: String = cell[2].as_array().unwrap().iter().map(|run| run_text(&run[0])).collect();
                        row.push(TableCell { id: new_id(), blocks: vec![FlowBlock::Paragraph(new_paragraph(flow, model, &text, None, false))], column_span: 1, row_span: 1, fill: None, vertical_align: None, padding: Default::default() });
                    }
                    grid.push(row);
                }
                FlowBlock::Table(Table { id: new_id(), column_widths: vec![TEXT_WIDTH_HU / cols as i64 * EMU_PER_HWPUNIT; cols], rows: grid, style: Style::default() })
            } else if block.get("pic").is_some() {
                let asset = product.assets.put(&png(meta), "image/png").map_err(|e| Outcome::Refused(e.message))?;
                let (w, h) = (int(&meta["pic"][0]), int(&meta["pic"][1]));
                FlowBlock::Image(designllm_contracts::Node {
                    id: new_id(),
                    kind: NodeKind::Image,
                    bounds: Rect { x: 0, y: 0, width: w * EMU_PER_HWPUNIT, height: h * EMU_PER_HWPUNIT },
                    text: String::new(),
                    style: Style::default(),
                    asset: Some(asset),
                    children: vec![],
                    layout: None,
                    interactions: vec![],
                    variants: Default::default(),
                    ext: Default::default(),
                })
            } else {
                panic!("unknown block {block}")
            };
            let section_id = flow.sections[0].id.clone();
            let index = n(&e["at"]) as u32;
            let mut operations = vec![Operation::InsertFlowBlock { section_id: section_id.clone(), index, block: new }];
            if block.get("section").is_some() {
                operations.push(Operation::InsertSectionBreak { section_id, index });
            }
            Ok(operations)
        }
        other => panic!("unknown edit {other}"),
    }
}

/// Opens `bytes`, applies the operations `ops` builds from the model, saves and verifies the save.
fn change(product: &Product, bytes: &[u8], ops: impl FnOnce(&designllm_contracts::Artifact) -> Result<Vec<Operation>, Outcome>) -> Result<Vec<u8>, Outcome> {
    let artifact = product.open(bytes).map_err(|e| Outcome::Refused(format!("open: {}", e.message)))?;
    let ops = ops(&artifact)?;
    let ctx = product.ctx();
    let changed = HwpxEngine.prepare_change(&artifact, &ops, &ctx).map_err(|e| Outcome::Refused(e.message))?.artifact;
    save(product, &changed)
}

fn save(product: &Product, changed: &designllm_contracts::Artifact) -> Result<Vec<u8>, Outcome> {
    let ctx = product.ctx();
    let saved = HwpxEngine.encode_native(changed, &ctx).map_err(|e| Outcome::Refused(e.message))?;
    let report = HwpxEngine.verify_saved(changed, &saved.bytes, &ctx).map_err(|e| Outcome::Refused(e.message))?;
    let blocking: Vec<String> = saved.diagnostics.iter().chain(&report.diagnostics).filter(|d| d.blocking).map(|d| d.message.clone()).collect();
    if !blocking.is_empty() {
        return Err(Outcome::Refused(format!("save verification: {}", blocking.join("; "))));
    }
    Ok(saved.bytes)
}

fn product_output(product: &Product, meta: &Value, case: &Value, input: &[u8]) -> Result<Vec<u8>, Outcome> {
    let e = &case["edit"];
    let flag = |key: &str| e["set"].get(key).map(|value| int(value) != 0);
    if flag("kn").is_some() || flag("wo").is_some() {
        let artifact = product.open(input).map_err(|e| Outcome::Refused(e.message))?;
        let blocks = flat(crate::body(&artifact).unwrap());
        let ids = e["blocks"].as_array().unwrap().iter().map(|b| Ok(paragraph_at(&blocks, int(b) as usize)?.id.clone())).collect::<Result<Vec<_>, Outcome>>()?;
        let changed = HwpxEngine.set_paragraph_pagination(&artifact, &ids, flag("kn"), flag("wo"), &product.ctx()).map_err(|e| Outcome::Refused(e.message))?;
        return save(product, &changed.artifact);
    }
    let bytes = change(product, input, |artifact| edit_ops(product, meta, case, artifact))?;
    if e["block"]["section"]["landscape"] == 1 {
        return change(product, &bytes, |artifact| {
            let new = &crate::body(artifact).unwrap().sections[1];
            let mut setup = new.setup.clone();
            std::mem::swap(&mut setup.size.width, &mut setup.size.height);
            Ok(vec![Operation::SetPageSetup { section_id: new.id.clone(), setup }])
        });
    }
    Ok(bytes)
}

/// First and last page (1-based) of every block as the product lays out its file, or why there is none.
fn product_pages(product: &Product, bytes: &[u8]) -> Result<Value, String> {
    let artifact = product.open(bytes).map_err(|e| e.message)?;
    let scene = HwpxEngine.layout(&artifact, &product.ctx()).map_err(|e| e.message)?;
    let flow = crate::body(&artifact).map_err(|e| e.message)?;
    let mut out = Vec::new();
    for block in flat(flow) {
        let ids: BTreeSet<String> = match block {
            FlowBlock::Paragraph(p) => BTreeSet::from([p.id.clone()]),
            FlowBlock::Table(t) => table_ids(t),
            FlowBlock::Image(node) => BTreeSet::from([node.id.clone()]),
            FlowBlock::Opaque { id, .. } => BTreeSet::from([id.clone()]),
        };
        let pages: Vec<usize> = scene.pages.iter().enumerate().filter(|(_, page)| page.source_map.iter().any(|r| ids.contains(&r.node_id))).map(|(i, _)| i + 1).collect();
        out.push(match (pages.first(), pages.last()) {
            (Some(a), Some(b)) => json!([a, b]),
            _ => Value::Null,
        });
    }
    Ok(Value::Array(out))
}

// ---------------------------------------------------------------- replay

fn layout_family(case: &Value) -> bool {
    matches!(case["family"].as_str(), Some("para" | "object" | "insert"))
}

/// Input blocks the edit changes, and where blocks were inserted (output index, count).
fn touched(case: &Value, input_blocks: usize) -> (BTreeSet<usize>, Option<(usize, usize)>) {
    let e = &case["edit"];
    let n = |v: &Value| int(v) as usize;
    match e["kind"].as_str().unwrap() {
        "text" if matches!(e["where"].as_str(), Some("note" | "header" | "footer")) => (BTreeSet::new(), None),
        "text" | "level" => (e.get("block").filter(|b| !b.is_null()).map(|b| BTreeSet::from([n(b)])).unwrap_or_default(), None),
        "swap" => (BTreeSet::from([input_blocks - 1]), None),
        "para" | "style" => (e["blocks"].as_array().unwrap().iter().map(n).collect(), None),
        "insert" => (BTreeSet::new(), Some((n(&e["at"]), 1))),
        other => panic!("unknown edit {other}"),
    }
}

fn unmarked(block: &Value) -> Value {
    let mut out = block.clone();
    if let Some(map) = out.as_object_mut() {
        map.remove("sec");
    }
    out
}

fn compare(found: &mut BTreeMap<String, String>, prefix: &str, theirs: &Value, ours: &Value) {
    for ((name, a), (_, b)) in aspects(theirs).into_iter().zip(aspects(ours)) {
        if a != b {
            found.insert(format!("{prefix} {name}"), format!("Hangul/product {}", where_differ(&a, &b)));
        }
    }
}

/// The observation after the `repeat` edit is the first one with the last paragraph's first character replaced.
fn repeated(obs: &Value) -> Value {
    let mut out = obs.clone();
    let last = out["blocks"].as_array_mut().unwrap().last_mut().unwrap();
    let text = last["t"].as_str().unwrap().replacen(REPEAT.0, REPEAT.1, 1);
    last["t"] = json!(text);
    out
}

fn observe_case(product: &Product, meta: &Value, case: &Value) -> BTreeMap<String, String> {
    let id = case["id"].as_str().unwrap();
    let family = case["family"].as_str().unwrap();
    let hangul = &case["hangul"];
    let mut found = BTreeMap::new();
    let (input, sha) = build(meta, &case["doc"]);
    if case["input_sha"].as_str() != Some(sha.as_str()) {
        found.insert(format!("input {id}"), "the input built from the spec is not the one Hangul measured: measure again".into());
        return found;
    }
    if hangul.get("hang").is_some() {
        found.insert(format!("hang {id}"), "Hangul hung on this case".into());
        return found;
    }
    let saved = match product_output(product, meta, case, &input) {
        Ok(saved) => saved,
        Err(Outcome::Refused(_)) if hangul.get("refused").is_some() => return found,
        Err(Outcome::Refused(why)) => {
            found.insert(format!("{family} {id} refused"), format!("Hangul applied it, product refused: {why}"));
            return found;
        }
    };
    if let Some(why) = hangul.get("refused") {
        found.insert(format!("{family} {id} hangul-refused"), format!("Hangul refused ({why}), the product applied it"));
    }
    let ours = observe(&saved);
    let theirs = &hangul["obs"];
    if hangul.get("refused").is_none() {
        compare(&mut found, &format!("{family} {id}"), theirs, &ours);
    }
    let read = &hangul["product_read"];
    // Layout: the product's own pages, and Hangul's pages and labels on the product's file.
    if layout_family(case) {
        match product_pages(product, &saved) {
            Ok(pages) if pages == hangul["pages"] => {}
            Ok(pages) => {
                found.insert(format!("{family} {id} pages"), format!("Hangul/product {}", where_differ(&hangul["pages"], &pages)));
            }
            Err(e) => {
                found.insert(format!("{family} {id} pages"), format!("the product cannot lay out its file: {e}"));
            }
        }
        if let Ok(pages) = product_pages(product, &saved) {
            let ours_objects: Vec<Value> = ours["blocks"].as_array().unwrap().iter().enumerate()
                .flat_map(|(i, b)| std::iter::repeat_n(i, b.get("obj").and_then(Value::as_array).map(Vec::len).unwrap_or(0)))
                .map(|i| json!([i, pages.get(i).and_then(|p| p.get(0)).cloned().unwrap_or(Value::Null)]))
                .collect();
            if json!(ours_objects) != hangul["objects"] {
                found.insert(format!("{family} {id} objects"), format!("Hangul/product {}", where_differ(&hangul["objects"], &json!(ours_objects))));
            }
        }
        for (key, name) in [("pages", "pages-hangul"), ("objects", "objects-hangul")] {
            if read.get("error").is_none() && read[key] != hangul[key] {
                found.insert(format!("{family} {id} {name}"), format!("on Hangul's result / on the product's file {}", where_differ(&hangul[key], &read[key])));
            }
        }
    }
    if hangul.get("labels").is_some() && read.get("error").is_none() && read["labels"] != hangul["labels"] {
        found.insert(format!("{family} {id} label"), format!("on Hangul's result / on the product's file {}", where_differ(&hangul["labels"], &read["labels"])));
    }
    // Invariants.
    let before = observe(&input);
    let (touched, inserted) = touched(case, before["blocks"].as_array().unwrap().len());
    let mut moved = Vec::new();
    let out_blocks = ours["blocks"].as_array().unwrap();
    for (i, block) in before["blocks"].as_array().unwrap().iter().enumerate() {
        if touched.contains(&i) {
            continue;
        }
        let j = match inserted {
            Some((at, count)) if i >= at => i + count,
            _ => i,
        };
        // The section mark moves to a paragraph inserted before the first one, in Hangul too; `section` compares it.
        let (a, b) = (unmarked(block), unmarked(out_blocks.get(j).unwrap_or(&Value::Null)));
        if a != b {
            moved.push(format!("block {i}{}", where_differ(&a, &b)));
        }
    }
    let mut subs = before["subs"].clone();
    if let Some(place @ ("note" | "header" | "footer")) = case["edit"]["where"].as_str() {
        subs[place][0] = theirs["subs"][place][0].clone();
    }
    let mut sections = before["secs"].clone();
    if case["edit"]["block"].get("section").is_some() {
        sections.as_array_mut().unwrap().push(theirs["secs"][1].clone());
    }
    if sections != ours["secs"] || subs != ours["subs"] {
        moved.push(format!("sections or header, footer, notes: {} / {}", short(&json!([&before["secs"], &before["subs"]])), short(&json!([&ours["secs"], &ours["subs"]]))));
    }
    if out_blocks.len() != before["blocks"].as_array().unwrap().len() + inserted.map(|x| x.1).unwrap_or(0) {
        moved.push(format!("{} blocks", out_blocks.len()));
    }
    if !moved.is_empty() {
        found.insert(format!("untouched {id}"), moved.join("; "));
    }
    match product.open(&saved) {
        Ok(_) => {
            let again = change(product, &saved, |artifact| {
                let p = last_paragraph(crate::body(artifact).unwrap()).ok_or_else(|| Outcome::Refused("no paragraph".into()))?;
                Ok(vec![Operation::ReplaceText { range: TextRange { paragraph_id: p.id.clone(), start: 0, end: 1 }, text: REPEAT.1.into() }])
            });
            match again {
                Ok(bytes) => {
                    let after = observe(&bytes);
                    if after != repeated(&ours) {
                        let mut differ = BTreeMap::new();
                        compare(&mut differ, "", &repeated(&ours), &after);
                        found.insert(format!("repeat {id}"), format!("an unrelated edit changed {}", differ.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join("; ")));
                    } else if layout_family(case) && product_pages(product, &bytes) != product_pages(product, &saved) {
                        found.insert(format!("repeat {id}"), "an unrelated layout-neutral edit moved pages".into());
                    }
                }
                Err(Outcome::Refused(why)) => {
                    found.insert(format!("repeat {id}"), format!("the unrelated edit was refused: {why}"));
                }
            }
        }
        Err(e) => {
            found.insert(format!("reopen {id}"), format!("the saved file does not open: {}", e.message));
        }
    }
    if read["sha"].as_str() != Some(sha256(&saved).as_str()) {
        found.insert(format!("stale {id}"), "the product saves a different file than Hangul opened: measure again".into());
        return found;
    }
    if read["obs_sha"].as_str() != Some(obs_sha(&ours).as_str()) {
        found.insert(format!("reader {id}"), "the oracle reads the product's file differently from this module".into());
    }
    if let Some(error) = read.get("error") {
        found.insert(format!("hangul-read {id}"), format!("Hangul cannot read the product's file: {error}"));
    } else if read["obs"] != "same" {
        let mut differ = BTreeMap::new();
        compare(&mut differ, &format!("hangul-read {id}"), &read["obs"], &ours);
        if differ.is_empty() {
            differ.insert(format!("hangul-read {id}"), "Hangul's re-save differs outside the compared aspects".into());
        }
        found.extend(differ.into_iter().map(|(k, v)| (k, v.replacen("Hangul/product", "Hangul re-save/product file", 1))));
    }
    found
}

fn cases() -> (Value, Vec<Value>) {
    let mut lines = CASES.lines().filter(|l| !l.trim().is_empty()).map(|line| serde_json::from_str::<Value>(line).unwrap());
    let meta = lines.next().expect("meta line")["meta"].clone();
    let cases: Vec<Value> = lines.collect();
    assert_eq!(meta["cases"].as_u64().unwrap() as usize, cases.len());
    (meta, cases)
}

fn replay() -> BTreeMap<String, String> {
    let (meta, cases) = cases();
    let product = Product::new();
    let mut found = BTreeMap::new();
    for case in &cases {
        found.extend(observe_case(&product, &meta, case));
    }
    found
}

#[test]
fn a_page_break_needs_a_preceding_paragraph() {
    let (meta, cases) = cases();
    let product = Product::new();
    let case = cases.iter().find(|c| c["id"] == "insert/pagebreak/0").unwrap();
    let (input, _) = build(&meta, &case["doc"]);
    let result = product_output(&product, &meta, case, &input);
    assert!(matches!(result, Err(Outcome::Refused(why)) if why.contains(case["hangul"]["refused"].as_str().unwrap())));
    let after = cases.iter().find(|c| c["id"] == "insert/pagebreak/1").unwrap();
    assert!(product_output(&product, &meta, after, &input).is_ok());
}

#[test]
fn hangul_axes2_known_differences_only() {
    ratchet(&replay(), KNOWN, "hangul_axes2_known.txt");
}

#[test]
#[ignore = "Strict Hangul equality and invariants for editing and formatting; open issues are listed in hangul_axes2_known.txt"]
fn hangul_axes2_strict() {
    let found = replay();
    assert!(found.is_empty(), "{} differences\n{}", found.len(), found.iter().map(|(k, v)| format!("{k}  ({v})")).collect::<Vec<_>>().join("\n"));
}

/// Writes the inputs and product files of `$DLT_HANGUL_WORK/specs.jsonl` for the oracle to measure.
#[test]
#[ignore = "oracle step: DLT_HANGUL_WORK=<dir> after `hangul_axes2.py specs <dir>`"]
fn hangul_axes2_write_inputs() {
    let work = PathBuf::from(std::env::var("DLT_HANGUL_WORK").expect("DLT_HANGUL_WORK"));
    let dir = work.join("hwpx2");
    std::fs::create_dir_all(&dir).unwrap();
    let product = Product::new();
    let specs = std::fs::read_to_string(work.join("specs.jsonl")).unwrap();
    let mut lines = specs.lines().map(|l| serde_json::from_str::<Value>(l).unwrap());
    let meta = lines.next().unwrap()["meta"].clone();
    let mut out = String::new();
    for (n, case) in lines.enumerate() {
        let (input, sha) = build(&meta, &case["doc"]);
        let input_file = dir.join(format!("{n:03}.in.hwpx"));
        std::fs::write(&input_file, &input).unwrap();
        let mut record = json!({"id": case["id"], "input_file": input_file, "input_sha": sha, "output_file": null, "output_sha": null, "outcome": null});
        match product_output(&product, &meta, &case, &input) {
            Ok(output) => {
                let output_file = dir.join(format!("{n:03}.out.hwpx"));
                std::fs::write(&output_file, &output).unwrap();
                record["output_file"] = json!(output_file);
                record["output_sha"] = json!(sha256(&output));
            }
            Err(Outcome::Refused(why)) => record["outcome"] = json!(format!("refused: {why}")),
        }
        out.push_str(&format!("{record}\n"));
    }
    std::fs::write(work.join("product-hwpx.jsonl"), out).unwrap();
}
