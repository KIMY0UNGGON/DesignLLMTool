//! Replay docs/office/word-axes.jsonl: crossed DOCX conditions whose every expected value Word measured
//! (tests/word-oracle/word_axes.py). No expected value is written by hand here.
//!
//! Each case carries a compact document description. [`build_parts`] serializes it exactly as the oracle did; the
//! SHA-256 of every part must equal the one the oracle stored, or the replay stops: a harness that builds another
//! document would compare answers to different questions.
//!
//! - `layout`: the product lays out the document (system fonts, as the application does). Page count, the page, line
//!   count, (two-column cases) column and start y of every marked paragraph, and the header, footer and footnote tokens
//!   drawn on each page are compared with Word's. The y of a paragraph is Word's `Information` of the line top, read on
//!   Word's y grid (see [`info_y`]). A table cell's line top is first moved to Word's screen position, which snaps the
//!   rows to device pixels ([`word_line_tops`], docs/office/word-y-drift.md 11). One key per case and measure, naming
//!   the first marker or page that differs.
//! - `edit`: the product makes the edit through its operations and saves. The body read back from the saved
//!   document.xml (paragraph text, effective run properties of interest, table cells with gridSpan and vMerge) is
//!   compared with the body Word saved after the same edit.
//!
//! Invariants: `save` (an unchanged save keeps document.xml byte for byte), `untouched` (blocks outside an edit keep
//! their structure), `roundtrip` (reopening the product's output and saving it again keeps the body).
//!
//! The default test is a ratchet over the exact set of known differences in `word_axes_known.txt`: a new difference
//! fails, and so does a listed difference that no longer occurs. `DLT_WRITE_KNOWN=1` rewrites the list after review.
//! The layout family needs Times New Roman and Malgun Gothic; without them it is skipped and its lines are not checked.
//! `DLT_WORD_AXES_OUT=DIR` writes every edited product file for `word_axes.py --reopen DIR`.
//! `DLT_WORD_AXES_Y_OUT=FILE` appends one JSON line per marked paragraph (product and Word y and page) for the drift study.
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Mutex;

use designllm_contracts::{
    sha256, Artifact, ArtifactKind, AssetRef, AssetStore, DltResult, EngineAdapter, EngineContext, FlowBlock, FlowDocument, OfficeEdit,
    OpenInput, Operation, Paragraph, ParagraphFormat, Primitive, RenderProvider, RenderScene, Style, StylePatch, Table, TableCell, TextRange,
    TextRun, EMU_PER_PT,
};
use designllm_flow as flow;
use designllm_package::Package;
use roxmltree::Node;
use serde_json::{json, Map, Value};

use crate::engine::{document_of, DocxEngine};
use crate::template::DOCX_MIME;

const CASES: &str = include_str!("../../../../docs/office/word-axes.jsonl");
const KNOWN: &str = include_str!("word_axes_known.txt");
const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const LATIN: &str = "alpha bravo charlie delta echo foxtrot golf hotel india juliet kilo lima mike november oscar papa quebec romeo sierra tango uniform victor whiskey xray yankee zulu";
const KOREAN: &str = "가을 하늘 바람 나무 구름 시냇물 들판 마을 노래 이야기 사람 햇살 저녁 아침 바다 산길 꽃잎 별빛 도서관 연구 문서 배치 시험 결과 문단 글꼴";
const XML_HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";

#[derive(Default)]
pub(crate) struct Assets(Mutex<BTreeMap<String, Vec<u8>>>);
impl AssetStore for Assets {
    fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef> {
        let asset = AssetRef { sha256: sha256(bytes), mime: mime.into(), bytes: bytes.len() as u64 };
        self.0.lock().unwrap().insert(asset.sha256.clone(), bytes.to_vec());
        Ok(asset)
    }
    fn read(&self, asset: &AssetRef) -> DltResult<Vec<u8>> {
        Ok(self.0.lock().unwrap()[&asset.sha256].clone())
    }
    fn lookup(&self, _: &str) -> DltResult<AssetRef> {
        unreachable!()
    }
}

// ---------------------------------------------------------------- document description -> parts (copy of word_axes.py)

pub(crate) fn st(v: &Value) -> &str {
    v.as_str().unwrap()
}

pub(crate) fn int(v: &Value) -> i64 {
    v.as_i64().unwrap()
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

fn words(script: &str, seed: u64, count: u64) -> String {
    let pool: Vec<&str> = if script == "ko" { KOREAN } else { LATIN }.split(' ').collect();
    (0..count).map(|i| pool[((seed * 7 + i) % pool.len() as u64) as usize]).collect::<Vec<_>>().join(" ")
}

fn esc(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn para_text(p: &Value) -> String {
    if let Some(runs) = p.get("runs") {
        return runs.as_array().unwrap().iter().map(|r| st(&r[0])).collect();
    }
    let marker = st(&p["m"]);
    let seed = marker.chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0);
    let count = p["w"].as_u64().unwrap();
    if count > 0 { format!("{marker} {}", words(st(&p["s"]), seed, count)) } else { marker.to_owned() }
}

fn rpr(props: &Value) -> String {
    let mut out = String::new();
    if truthy(props.get("b")) {
        out += "<w:b/>";
    }
    if truthy(props.get("i")) {
        out += "<w:i/>";
    }
    if let Some(color) = props.get("color") {
        out += &format!(r#"<w:color w:val="{}"/>"#, st(color));
    }
    if let Some(size) = props.get("sz") {
        out += &format!(r#"<w:sz w:val="{}"/>"#, int(size));
    }
    if out.is_empty() { out } else { format!("<w:rPr>{out}</w:rPr>") }
}

fn run(text: &str, props: &Value) -> String {
    format!(r#"<w:r>{}<w:t xml:space="preserve">{}</w:t></w:r>"#, rpr(props), esc(text))
}

fn expand(blocks: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for b in blocks.as_array().unwrap() {
        match b.get("range") {
            Some(r) => {
                let (first, count) = (int(&r[0]), int(&r[1]));
                out.extend((first..first + count).map(|n| json!({"m": format!("P{n:03}"), "w": r[2], "s": r[3]})));
            }
            None => out.push(b.clone()),
        }
    }
    out
}

fn paragraph_xml(p: &Value, sect: &str) -> String {
    let brk = p.get("brk").and_then(Value::as_str);
    let mut ppr = String::new();
    if brk == Some("before") {
        ppr += "<w:pageBreakBefore/>";
    }
    if let Some(jc) = p.get("jc") {
        ppr += &format!(r#"<w:jc w:val="{}"/>"#, st(jc));
    }
    ppr += sect;
    let mut body = String::new();
    if brk == Some("start") {
        body += r#"<w:r><w:br w:type="page"/></w:r>"#;
    }
    match p.get("runs") {
        Some(runs) => runs.as_array().unwrap().iter().for_each(|r| body += &run(st(&r[0]), &r[1])),
        None => body += &run(&para_text(p), &json!({})),
    }
    if let Some(note) = p.get("note") {
        body += &format!(r#"<w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="{}"/></w:r>"#, int(note));
    }
    if brk == Some("end") {
        body += r#"<w:r><w:br w:type="page"/></w:r>"#;
    }
    let ppr = if ppr.is_empty() { String::new() } else { format!("<w:pPr>{ppr}</w:pPr>") };
    format!("<w:p>{ppr}{body}</w:p>")
}

fn table_xml(t: &Value) -> String {
    let grid: Vec<i64> = t["grid"].as_array().unwrap().iter().map(int).collect();
    let columns: String = grid.iter().map(|w| format!(r#"<w:gridCol w:w="{w}"/>"#)).collect();
    let mut rows = String::new();
    for (r, row) in t["rows"].as_array().unwrap().iter().enumerate() {
        let mut trpr = String::new();
        if truthy(t.get("cant_split")) {
            trpr += "<w:cantSplit/>";
        }
        if truthy(t.get("header")) && r == 0 {
            trpr += "<w:tblHeader/>";
        }
        let mut cells = String::new();
        let mut col = 0;
        for c in row.as_array().unwrap() {
            let span = c.get("span").map_or(1, int) as usize;
            let width: i64 = grid[col.min(grid.len())..(col + span).min(grid.len())].iter().sum();
            col += span;
            let mut tcpr = format!(r#"<w:tcW w:w="{width}" w:type="dxa"/>"#);
            if span > 1 {
                tcpr += &format!(r#"<w:gridSpan w:val="{span}"/>"#);
            }
            let vmerge = c.get("vmerge").and_then(Value::as_str);
            match vmerge {
                Some("restart") => tcpr += r#"<w:vMerge w:val="restart"/>"#,
                Some("continue") => tcpr += "<w:vMerge/>",
                _ => {}
            }
            let content = if vmerge != Some("continue") { paragraph_xml(c, "") } else { "<w:p/>".to_owned() };
            cells += &format!("<w:tc><w:tcPr>{tcpr}</w:tcPr>{content}</w:tc>");
        }
        let trpr = if trpr.is_empty() { String::new() } else { format!("<w:trPr>{trpr}</w:trPr>") };
        rows += &format!("<w:tr>{trpr}{cells}</w:tr>");
    }
    format!(r#"<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tblGrid>{columns}</w:tblGrid>{rows}</w:tbl>"#)
}

const KINDS: [&str; 3] = ["default", "first", "even"];

fn kind_token(kind: &str) -> &'static str {
    match kind {
        "default" => "DEF",
        "first" => "FIRST",
        _ => "EVEN",
    }
}

fn hf_xml(tag: &str, token: &str, lines: i64) -> String {
    let paras: String = (1..=lines).map(|k| format!(r#"<w:p><w:r><w:t xml:space="preserve">{token} {k}</w:t></w:r></w:p>"#)).collect();
    format!(r#"{XML_HEAD}<w:{tag} xmlns:w="{W}" xmlns:r="{R}">{paras}</w:{tag}>"#)
}

fn sect_xml(sec: &Value, refs: &[(String, String, String)]) -> String {
    let mut out: String = refs.iter().map(|(tag, kind, rid)| format!(r#"<w:{tag}Reference w:type="{kind}" r:id="{rid}"/>"#)).collect();
    if let Some(kind) = sec.get("type").and_then(Value::as_str).filter(|t| !t.is_empty()) {
        out += &format!(r#"<w:type w:val="{kind}"/>"#);
    }
    let m: Vec<i64> = sec["margins"].as_array().unwrap().iter().map(int).collect();
    out += &format!(r#"<w:pgSz w:w="{}" w:h="{}"/>"#, int(&sec["page"][0]), int(&sec["page"][1]));
    out += &format!(r#"<w:pgMar w:top="{}" w:right="{}" w:bottom="{}" w:left="{}" w:header="{}" w:footer="{}" w:gutter="0"/>"#, m[0], m[1], m[2], m[3], m[4], m[5]);
    out += if sec.get("cols").map_or(1, int) == 2 { r#"<w:cols w:num="2" w:space="720"/>"# } else { r#"<w:cols w:space="720"/>"# };
    if truthy(sec.get("title_pg")) {
        out += "<w:titlePg/>";
    }
    out += r#"<w:docGrid w:linePitch="360"/>"#;
    format!("<w:sectPr>{out}</w:sectPr>")
}

/// The package parts of a document description, as `word_axes.py` `build_parts` writes them.
fn build_parts(doc: &Value) -> BTreeMap<String, Vec<u8>> {
    let (ascii, east_asia) = (st(&doc["font"][0]), st(&doc["font"][1]));
    let size = int(&doc["size"]);
    let sp = &doc["spacing"];
    let (before, after, line, rule) = (int(&sp[0]), int(&sp[1]), int(&sp[2]), st(&sp[3]));
    let mut rels = vec![
        format!(r#"<Relationship Id="rId1" Type="{R}/styles" Target="styles.xml"/>"#),
        format!(r#"<Relationship Id="rId2" Type="{R}/settings" Target="settings.xml"/>"#),
    ];
    let mut overrides = vec![
        r#"<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>"#.to_owned(),
        r#"<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>"#.to_owned(),
        r#"<Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/>"#.to_owned(),
    ];
    let mut parts: BTreeMap<String, String> = BTreeMap::new();
    let notes = doc.get("notes").and_then(Value::as_array).cloned().unwrap_or_default();
    if !notes.is_empty() {
        rels.push(format!(r#"<Relationship Id="rId3" Type="{R}/footnotes" Target="footnotes.xml"/>"#));
        overrides.push(r#"<Override PartName="/word/footnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml"/>"#.to_owned());
        let sep = concat!(
            r#"<w:footnote w:type="separator" w:id="-1"><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:separator/></w:r></w:p></w:footnote>"#,
            r#"<w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>"#
        );
        let body: String = notes
            .iter()
            .map(|n| {
                let id = int(&n["id"]);
                let tokens = (1..=int(&n["w"])).map(|k| format!("N{id}w{k:03}")).collect::<Vec<_>>().join(" ");
                format!(
                    r#"<w:footnote w:id="{id}"><w:p><w:pPr><w:pStyle w:val="FootnoteText"/></w:pPr><w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteRef/></w:r>{}</w:p></w:footnote>"#,
                    run(&format!(" {tokens}"), &json!({}))
                )
            })
            .collect();
        parts.insert("word/footnotes.xml".into(), format!(r#"{XML_HEAD}<w:footnotes xmlns:w="{W}" xmlns:r="{R}">{sep}{body}</w:footnotes>"#));
    }
    let mut body = String::new();
    let mut hf_number = 0;
    let sections = doc["sections"].as_array().unwrap();
    for (si, sec) in sections.iter().enumerate() {
        let mut refs = Vec::new();
        for (tag, key, token) in [("header", "headers", "HDR"), ("footer", "footers", "FTR")] {
            for kind in KINDS {
                let lines = sec.get(key).and_then(|h| h.get(kind)).map_or(0, int);
                if lines == 0 {
                    continue;
                }
                hf_number += 1;
                let name = format!("{tag}{hf_number}.xml");
                let rid = format!("rIdH{hf_number}");
                parts.insert(format!("word/{name}"), hf_xml(if tag == "header" { "hdr" } else { "ftr" }, &format!("{token}{}", kind_token(kind)), lines));
                rels.push(format!(r#"<Relationship Id="{rid}" Type="{R}/{tag}" Target="{name}"/>"#));
                overrides.push(format!(r#"<Override PartName="/word/{name}" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.{tag}+xml"/>"#));
                refs.push((tag.to_owned(), kind.to_owned(), rid));
            }
        }
        let blocks = expand(&sec["blocks"]);
        let last = si == sections.len() - 1;
        for (bi, b) in blocks.iter().enumerate() {
            if b.get("grid").is_some() {
                body += &table_xml(b);
            } else if !last && bi == blocks.len() - 1 {
                body += &paragraph_xml(b, &sect_xml(sec, &refs));
            } else {
                body += &paragraph_xml(b, "");
            }
        }
        if last {
            body += &sect_xml(sec, &refs);
        }
    }
    parts.insert("word/document.xml".into(), format!(r#"{XML_HEAD}<w:document xmlns:w="{W}" xmlns:r="{R}"><w:body>{body}</w:body></w:document>"#));
    let widow = match doc.get("widow") {
        Some(Value::Bool(true)) => "<w:widowControl/>",
        Some(Value::Bool(false)) => r#"<w:widowControl w:val="0"/>"#,
        _ => "",
    };
    let borders: String = ["top", "left", "bottom", "right", "insideH", "insideV"]
        .iter()
        .map(|e| format!(r#"<w:{e} w:val="single" w:sz="4" w:space="0" w:color="auto"/>"#))
        .collect();
    let styles = format!(
        concat!(
            r#"{head}<w:styles xmlns:w="{w}"><w:docDefaults><w:rPrDefault><w:rPr>"#,
            r#"<w:rFonts w:ascii="{a}" w:eastAsia="{e}" w:hAnsi="{a}" w:cs="{a}"/><w:sz w:val="{s}"/><w:szCs w:val="{s}"/>"#,
            r#"<w:lang w:val="en-US" w:eastAsia="ko-KR" w:bidi="ar-SA"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr>{widow}"#,
            r#"<w:spacing w:before="{before}" w:after="{after}" w:line="{line}" w:lineRule="{rule}"/></w:pPr></w:pPrDefault></w:docDefaults>"#,
            r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style>"#,
            r#"<w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/><w:semiHidden/><w:unhideWhenUsed/></w:style>"#,
            r#"<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/>"#,
            r#"<w:tblPr><w:tblInd w:w="0" w:type="dxa"/><w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>"#,
            r#"<w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/><w:uiPriority w:val="39"/>"#,
            r#"<w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:tblPr><w:tblBorders>{borders}</w:tblBorders></w:tblPr></w:style>"#,
            r#"<w:style w:type="paragraph" w:styleId="FootnoteText"><w:name w:val="footnote text"/><w:basedOn w:val="Normal"/>"#,
            r#"<w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:rPr><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr></w:style>"#,
            r#"<w:style w:type="character" w:styleId="FootnoteReference"><w:name w:val="footnote reference"/><w:basedOn w:val="DefaultParagraphFont"/>"#,
            r#"<w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style></w:styles>"#
        ),
        head = XML_HEAD, w = W, a = ascii, e = east_asia, s = size, widow = widow, before = before, after = after, line = line, rule = rule, borders = borders
    );
    parts.insert("word/styles.xml".into(), styles);
    let mut settings = r#"<w:defaultTabStop w:val="720"/>"#.to_owned();
    if truthy(doc.get("even_odd")) {
        settings += "<w:evenAndOddHeaders/>";
    }
    settings += r#"<w:characterSpacingControl w:val="doNotCompress"/>"#;
    if !notes.is_empty() {
        settings += r#"<w:footnotePr><w:footnote w:id="-1"/><w:footnote w:id="0"/></w:footnotePr>"#;
    }
    settings += r#"<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat>"#;
    parts.insert("word/settings.xml".into(), format!(r#"{XML_HEAD}<w:settings xmlns:w="{W}">{settings}</w:settings>"#));
    parts.insert(
        "word/_rels/document.xml.rels".into(),
        format!(r#"{XML_HEAD}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{}</Relationships>"#, rels.concat()),
    );
    parts.insert(
        "_rels/.rels".into(),
        format!(
            r#"{XML_HEAD}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{R}/officeDocument" Target="word/document.xml"/></Relationships>"#
        ),
    );
    parts.insert(
        "[Content_Types].xml".into(),
        format!(
            r#"{XML_HEAD}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/>{}</Types>"#,
            overrides.concat()
        ),
    );
    parts.into_iter().map(|(name, text)| (name, text.into_bytes())).collect()
}

/// The case's package. Panics when a part differs from the one Word measured.
fn source(case: &Value) -> Vec<u8> {
    let id = st(&case["id"]);
    let parts = build_parts(&case["doc"]);
    let measured: BTreeMap<String, String> = case["word"]["parts"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), st(v).to_owned())).collect();
    let built: BTreeMap<String, String> = parts.iter().map(|(k, v)| (k.clone(), sha256(v))).collect();
    assert_eq!(built, measured, "{id}: the replay builds other parts than the oracle measured");
    pack(parts)
}

fn pack(parts: BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    let mut package = Package::new();
    for (name, bytes) in parts {
        package.set_part(&name, bytes).unwrap();
    }
    package.encode().unwrap()
}

// ---------------------------------------------------------------- reading a saved document.xml (copy of word_axes.py)

fn is_w(n: Node, name: &str) -> bool {
    n.is_element() && n.tag_name().namespace() == Some(W) && n.tag_name().name() == name
}

fn child<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| is_w(*c, name))
}

fn children<'a, 'i>(n: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    n.children().filter(move |c| is_w(*c, name))
}

fn val<'a>(n: Node<'a, '_>) -> Option<&'a str> {
    n.attribute((W, "val"))
}

fn props_of(rpr: Option<Node>) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(rpr) = rpr else { return out };
    for name in ["b", "i", "strike"] {
        if let Some(el) = child(rpr, name) {
            out.insert(name.into(), Value::Bool(!matches!(val(el), Some("0" | "false" | "off"))));
        }
    }
    for name in ["sz", "color", "highlight", "vertAlign", "u"] {
        if let Some(el) = child(rpr, name) {
            out.insert(name.into(), val(el).map_or(Value::Null, |v| json!(v)));
        }
    }
    if let Some(shd) = child(rpr, "shd") {
        out.insert("shd".into(), shd.attribute((W, "fill")).map_or(Value::Null, |v| json!(v)));
    }
    out
}

#[derive(Default)]
struct Styles {
    defaults: Map<String, Value>,
    styles: BTreeMap<String, (Option<String>, Map<String, Value>)>,
    default_para: Option<String>,
}

impl Styles {
    fn parse(xml: Option<&[u8]>) -> Self {
        let mut out = Styles::default();
        let Some(xml) = xml else { return out };
        let text = std::str::from_utf8(xml).unwrap();
        let doc = roxmltree::Document::parse(text).unwrap();
        let root = doc.root_element();
        let rpr = child(root, "docDefaults").and_then(|d| child(d, "rPrDefault")).and_then(|d| child(d, "rPr"));
        out.defaults = props_of(rpr);
        for s in children(root, "style") {
            let id = s.attribute((W, "styleId")).unwrap_or_default().to_owned();
            let based = child(s, "basedOn").and_then(val).map(str::to_owned);
            out.styles.insert(id.clone(), (based, props_of(child(s, "rPr"))));
            if s.attribute((W, "type")) == Some("paragraph") && matches!(s.attribute((W, "default")), Some("1" | "true")) {
                out.default_para = Some(id);
            }
        }
        out
    }

    fn chain(&self, id: Option<&str>) -> Map<String, Value> {
        let mut out = Map::new();
        let mut seen = BTreeSet::new();
        let mut id = id.map(str::to_owned);
        while let Some(current) = id {
            let Some((based, props)) = self.styles.get(&current) else { break };
            if !seen.insert(current.clone()) {
                break;
            }
            for (k, v) in props {
                out.entry(k.clone()).or_insert_with(|| v.clone());
            }
            id = based.clone();
        }
        out
    }
}

fn effective(styles: &Styles, pstyle: Option<&str>, rpr: Option<Node>) -> Map<String, Value> {
    let mut props = styles.defaults.clone();
    props.extend(styles.chain(pstyle.or(styles.default_para.as_deref())));
    if let Some(rstyle) = rpr.and_then(|r| child(r, "rStyle")).and_then(val) {
        props.extend(styles.chain(Some(rstyle)));
    }
    props.extend(props_of(rpr));
    let mut clean = Map::new();
    for (k, v) in props {
        let skip = matches!(v, Value::Bool(false) | Value::Null)
            || matches!((k.as_str(), v.as_str()), ("u", Some("none")) | ("vertAlign", Some("baseline")) | ("shd", Some("auto")) | ("highlight", Some("none")));
        if skip {
            continue;
        }
        let v = match (k.as_str(), v.as_str()) {
            ("color" | "shd", Some(s)) => json!(s.to_uppercase()),
            _ => v,
        };
        clean.insert(k, v);
    }
    clean
}

fn run_text(r: Node) -> String {
    let mut out = String::new();
    for c in r.children().filter(|c| c.is_element() && c.tag_name().namespace() == Some(W)) {
        match c.tag_name().name() {
            "t" => out += c.text().unwrap_or(""),
            "tab" => out.push('\t'),
            "br" => out.push(if c.attribute((W, "type")) == Some("page") { '\u{000C}' } else { '\n' }),
            "footnoteReference" => out.push('#'),
            _ => {}
        }
    }
    out
}

fn runs_in<'a, 'i>(el: Node<'a, 'i>, out: &mut Vec<Node<'a, 'i>>) {
    for c in el.children().filter(|c| c.is_element() && c.tag_name().namespace() == Some(W)) {
        match c.tag_name().name() {
            "del" | "moveFrom" | "rPr" | "pPr" => {}
            "r" => out.push(c),
            "hyperlink" | "ins" | "moveTo" | "smartTag" | "fldSimple" | "sdt" | "sdtContent" | "customXml" => runs_in(c, out),
            _ => {}
        }
    }
}

fn paragraph_struct(p: Node, styles: &Styles) -> Value {
    let ppr = child(p, "pPr");
    let pstyle = ppr.and_then(|n| child(n, "pStyle")).and_then(val);
    let jc = ppr.and_then(|n| child(n, "jc")).and_then(val);
    let mut runs = Vec::new();
    runs_in(p, &mut runs);
    let mut segs: Vec<(String, Map<String, Value>)> = Vec::new();
    for r in runs {
        let text = run_text(r);
        if text.is_empty() {
            continue;
        }
        let props = effective(styles, pstyle, child(r, "rPr"));
        match segs.last_mut() {
            Some(last) if last.1 == props => last.0 += &text,
            _ => segs.push((text, props)),
        }
    }
    json!({"t": "p", "style": pstyle, "jc": jc, "segs": segs.into_iter().map(|(t, p)| json!([t, p])).collect::<Vec<_>>()})
}

/// The body of a saved package as `word_axes.py` `body_struct` reads it.
pub(crate) fn package_struct(bytes: &[u8]) -> Value {
    let package = Package::open(bytes).unwrap();
    let styles = Styles::parse(package.part("word/styles.xml").ok());
    let text = std::str::from_utf8(package.part("word/document.xml").unwrap()).unwrap();
    let doc = roxmltree::Document::parse(text).unwrap();
    let body = child(doc.root_element(), "body").unwrap();
    let mut out = Vec::new();
    for el in body.children() {
        if is_w(el, "p") {
            out.push(paragraph_struct(el, &styles));
        } else if is_w(el, "tbl") {
            let rows: Vec<Value> = children(el, "tr")
                .map(|tr| {
                    let cells: Vec<Value> = children(tr, "tc")
                        .map(|tc| {
                            let tcpr = child(tc, "tcPr");
                            let span = tcpr.and_then(|t| child(t, "gridSpan")).and_then(val).map_or(1, |v| v.parse::<i64>().unwrap());
                            let vmerge = tcpr.and_then(|t| child(t, "vMerge")).map(|v| if val(v) == Some("restart") { "restart" } else { "continue" });
                            json!({"span": span, "vmerge": vmerge, "paras": children(tc, "p").map(|p| paragraph_struct(p, &styles)).collect::<Vec<_>>()})
                        })
                        .collect();
                    json!(cells)
                })
                .collect();
            out.push(json!({"t": "tbl", "rows": rows}));
        }
    }
    json!(out)
}

/// The body with only the text of each paragraph, for edits whose new content takes its run formatting from the client.
pub(crate) fn text_only(body: &Value) -> Value {
    fn para(p: &Value) -> Value {
        json!({"t": "p", "text": p["segs"].as_array().unwrap().iter().map(|s| st(&s[0])).collect::<String>()})
    }
    json!(body
        .as_array()
        .unwrap()
        .iter()
        .map(|b| match st(&b["t"]) {
            "p" => para(b),
            _ => json!({"t": "tbl", "rows": b["rows"].as_array().unwrap().iter().map(|row| row.as_array().unwrap().iter().map(|c| json!({
                "span": c["span"], "vmerge": c["vmerge"], "paras": c["paras"].as_array().unwrap().iter().map(para).collect::<Vec<_>>()
            })).collect::<Vec<_>>()).collect::<Vec<_>>()}),
        })
        .collect::<Vec<_>>())
}

// ---------------------------------------------------------------- product side

pub(crate) struct Product {
    pub(crate) renderer: designllm_render::Renderer,
    pub(crate) layout_fonts: bool,
}

impl Product {
    pub(crate) fn new() -> Self {
        let fonts = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts");
        // System fonts as the application uses them (`designllm_application` builds `Renderer::new`).
        let renderer = designllm_render::Renderer::new(&fonts).unwrap();
        let available: BTreeSet<String> = renderer.available_fonts().iter().map(|f| f.to_lowercase()).collect();
        let layout_fonts = available.contains("times new roman") && (available.contains("malgun gothic") || available.contains("맑은 고딕"));
        Product { renderer, layout_fonts }
    }

    /// Whether every font in `families` is installed: a run in it is drawn with a face of that name, not a substitute or a
    /// fallback. A test that compares the product with Word's measurements names the fonts its cases need and returns when
    /// this is false: with other faces the product lays the cases out differently than Word did (bugs/release-ci-tests.md).
    /// The missing fonts are printed.
    pub(crate) fn has_fonts(&self, test: &str, families: &[&str]) -> bool {
        let installed = |family: &str| {
            let style = Style { font_family: family.into(), ..Style::default() };
            self.renderer.shape_text("A", &style).is_ok_and(|shaped| shaped.fonts_used.iter().any(|face| designllm_render::face_matches_family(face, family)))
        };
        let missing: Vec<&str> = families.iter().copied().filter(|family| !installed(family)).collect();
        if !missing.is_empty() {
            eprintln!("{test}: skipped, the fonts Word drew its cases with are not installed: {}", missing.join(", "));
        }
        missing.is_empty()
    }

    pub(crate) fn open(&self, bytes: &[u8], assets: &Assets) -> Result<Artifact, String> {
        let ctx = EngineContext { assets, renderer: &self.renderer };
        let asset = assets.put(bytes, DOCX_MIME).unwrap();
        DocxEngine.open(&OpenInput { kind: ArtifactKind::Docx, title: "Word axes".into(), asset }, &ctx).map_err(|e| e.message)
    }

    pub(crate) fn save(&self, artifact: &Artifact, assets: &Assets) -> Result<Vec<u8>, String> {
        let ctx = EngineContext { assets, renderer: &self.renderer };
        DocxEngine.encode_native(artifact, &ctx).map(|o| o.bytes).map_err(|e| e.message)
    }

    pub(crate) fn layout(&self, artifact: &Artifact, assets: &Assets) -> Result<RenderScene, String> {
        let ctx = EngineContext { assets, renderer: &self.renderer };
        DocxEngine.layout(artifact, &ctx).map_err(|e| e.message)
    }
}

/// The marker of a body paragraph (`P001`, `R01C1`) and its character offset, after a leading page break.
pub(crate) fn layout_marker(text: &str) -> Option<(String, usize)> {
    let lead = text.chars().take_while(|c| matches!(c, '\u{FFFC}' | '\u{000C}')).count();
    let token: String = text.chars().skip(lead).take_while(|c| *c != ' ').collect();
    let b = token.as_bytes();
    let paragraph = b.len() == 4 && b[0] == b'P' && b[1..].iter().all(u8::is_ascii_digit);
    let cell = b.len() == 5 && b[0] == b'R' && b[1].is_ascii_digit() && b[2].is_ascii_digit() && b[3] == b'C' && b[4].is_ascii_digit();
    (paragraph || cell).then_some((token, lead))
}

/// Header, footer and footnote tokens, as `TOKEN` in word_axes.py finds them.
pub(crate) fn tokens(text: &str, out: &mut BTreeSet<String>) {
    for t in text.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
        let hf = t.len() > 3 && (t.starts_with("HDR") || t.starts_with("FTR")) && t[3..].bytes().all(|b| b.is_ascii_uppercase());
        let note = t.strip_prefix('N').and_then(|r| r.split_once('w')).is_some_and(|(a, b)| {
            !a.is_empty() && a.bytes().all(|c| c.is_ascii_digit()) && b.len() == 3 && b.bytes().all(|c| c.is_ascii_digit())
        });
        if hf || note {
            out.insert(t.to_owned());
        }
    }
}

struct Laid {
    markers: Vec<String>,
    page: Vec<i64>,
    lines: Vec<i64>,
    column: Vec<i64>,
    y: Vec<f64>,
    continued: BTreeMap<i64, f64>,
    marks: Vec<BTreeSet<String>>,
}

fn measure(document: &FlowDocument, scene: &RenderScene) -> Laid {
    let mut paragraphs = Vec::new();
    flow::tree::for_each_paragraph(document, |p| {
        if let Some((marker, offset)) = layout_marker(&flow::logical_text(p)) {
            paragraphs.push((marker, offset, p.id.clone()));
        }
    });
    let mut laid = Laid { markers: Vec::new(), page: Vec::new(), lines: Vec::new(), column: Vec::new(), y: Vec::new(), continued: BTreeMap::new(), marks: Vec::new() };
    for (marker, offset, id) in paragraphs {
        let mut page = 0;
        let mut column = 0;
        let mut y = f64::NAN;
        let mut lines = BTreeSet::new();
        for (index, rendered) in scene.pages.iter().enumerate() {
            for region in &rendered.source_map {
                let Some(range) = region.logical_range.as_ref().filter(|r| r.paragraph_id == id) else { continue };
                // A line is counted once per (page, column side, y): two columns can share a y, and one line has several regions.
                lines.insert((index, if region.bounds.x < rendered.size.width / 2 { 1 } else { 2 }, region.bounds.y));
                if page == 0 && (range.start as usize) <= offset && offset < range.end as usize {
                    page = index as i64 + 1;
                    column = if region.bounds.x < rendered.size.width / 2 { 1 } else { 2 };
                    y = region.bounds.y as f64 / EMU_PER_PT as f64;
                }
            }
        }
        // A split cell's first line on a later page has no new marker. It starts the body below any repeated header.
        if is_table_row(&marker) {
            for &(index, _, top) in &lines {
                if index as i64 + 1 > page {
                    laid.continued.entry(index as i64 + 1).or_insert(top as f64 / EMU_PER_PT as f64);
                }
            }
        }
        laid.markers.push(marker);
        laid.page.push(page);
        laid.lines.push(lines.len() as i64);
        laid.column.push(column);
        laid.y.push(y);
    }
    for rendered in &scene.pages {
        let mut found = BTreeSet::new();
        for primitive in &rendered.primitives {
            if let Primitive::Text { text, .. } = primitive {
                tokens(text, &mut found);
            }
        }
        laid.marks.push(found);
    }
    laid
}

/// The first marker whose value differs, with a count: `(marker, "Word a, product b; n of N differ")`.
fn first_difference(markers: &[String], word: &[i64], product: &[i64]) -> Option<(String, String)> {
    let differing: Vec<usize> = (0..markers.len()).filter(|&i| word[i] != product[i]).collect();
    let &first = differing.first()?;
    Some((markers[first].clone(), format!("Word {}, product {}; {} of {} differ", word[first], product[first], differing.len(), markers.len())))
}

fn ints(v: &Value) -> Vec<i64> {
    v.as_array().unwrap().iter().map(int).collect()
}

/// The start y of each marked paragraph (pt from the page top), as `word_axes.py` records it.
fn floats(v: &Value) -> Vec<f64> {
    v.as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect()
}

/// Word's `Range.Information(6)` of a line whose top is `top_pt` (pt from the page top), on the device grid `grid_pt`
/// (72 / dpi pt). The line top is rounded half up to the grid (ties go up). Measured by
/// `tests/word-oracle/info_position_cases.py` at 144 dpi (grid 0.5 pt) on single, 1.5, exact and Calibri/Malgun lines:
/// every reading matches with the line top taken as the font's own line height times the spacing, with no 1/600 in
/// snap. The at-least line reads the glyph top instead and is not replayed here. Details: docs/office/word-y-drift.md.
/// The 96 dpi recording (grid 0.75 pt) is replayed with the same rule; that grid was not measured on this machine.
pub(crate) fn info_y(top_pt: f64, grid_pt: f64) -> f64 {
    (top_pt / grid_pt + 0.5 + 1e-9).floor() * grid_pt
}

/// Table cell borders of `table_xml`: `TableGrid` with `w:sz="4"` (0.5 pt), and the `TableNormal` top cell margin of 0.
const TABLE_BORDER_PT: f64 = 0.5;
const TABLE_MARGIN_PT: f64 = 0.0;

/// Word's screen position of table row text, from the product's unsnapped text tops (docs/office/word-y-drift.md 10-2).
/// `line_tops_pt` are the text tops of consecutive rows of one page fragment, `dpi` the display (72 * P).
///
/// Word snaps the cumulative offset `D` of each row (device pixels, from the fragment's first row) and the cell offset
/// `c = (border + margin) P` to whole pixels, so the snapped top is `unsnapped + (round(D) - D + round(c) - c) / P`. The
/// rule's first-border term `b` and inner offset `x` cancel: `b` is whole, so `round(D + b) = b + round(D)`.
/// The result is not rounded to the grid; [`info_y`] reads it.
pub(crate) fn screen_row_tops(line_tops_pt: &[f64], dpi: f64, border_pt: f64, margin_pt: f64) -> Vec<f64> {
    let p = dpi / 72.0;
    let snap_error = |v: f64| (v + 0.5 + 1e-9).floor() - v;
    let Some(&first) = line_tops_pt.first() else { return Vec::new() };
    let cell = snap_error((border_pt + margin_pt) * p);
    line_tops_pt.iter().map(|&top| top + (snap_error((top - first) * p) + cell) / p).collect()
}

/// A table cell marker (`R01C1`): the row and column of a cell of a table.
fn is_table_row(marker: &str) -> bool {
    let b = marker.as_bytes();
    b.len() == 5 && b[0] == b'R' && b[1].is_ascii_digit() && b[2].is_ascii_digit() && b[3] == b'C' && b[4].is_ascii_digit()
}

/// Word's reading of each marked paragraph's line top, from the product's line tops. The cell markers of one page
/// fragment (one table, or its part on one page: a new fragment starts at `R01C1` and at each page) are screen-snapped
/// with [`screen_row_tops`]; every other paragraph keeps the product's top (a paragraph is not snapped). A marker the
/// product did not place (NaN) is left as it is.
fn word_line_tops(markers: &[String], pages: &[i64], product: &[f64], dpi: f64, continued: &BTreeMap<i64, f64>) -> Vec<f64> {
    let mut out = product.to_vec();
    let mut start = 0;
    while start < markers.len() {
        if !is_table_row(&markers[start]) || !product[start].is_finite() {
            start += 1;
            continue;
        }
        let mut end = start + 1;
        while end < markers.len()
            && is_table_row(&markers[end])
            && markers[end] != "R01C1"
            && pages[end] == pages[start]
            && product[end].is_finite()
        {
            end += 1;
        }
        let mut rows = Vec::new();
        if markers[start] != "R01C1" {
            rows.extend(continued.get(&pages[start]));
        }
        let skip = rows.len();
        rows.extend_from_slice(&product[start..end]);
        out[start..end].copy_from_slice(&screen_row_tops(&rows, dpi, TABLE_BORDER_PT, TABLE_MARGIN_PT)[skip..]);
        start = end;
    }
    out
}

/// The grid of a file's recorded y values. The meta line's `grid_pt` (written by the oracle from `dpi`) is checked against
/// the values. A file recorded before the grid was written has no `grid_pt`: the grid is then the coarsest device grid
/// (96, 120, 144 or 192 dpi) that every value sits on. Every value must sit on the grid within 0.011 pt, the rounding of
/// the two decimals the oracle writes.
pub(crate) fn y_grid(meta: &Value, ys: &[f64]) -> f64 {
    let fits = |g: f64| ys.iter().all(|y| (y / g - (y / g).round()).abs() * g < 0.011);
    match meta["meta"]["grid_pt"].as_f64() {
        Some(g) => {
            assert!(fits(g), "the recorded grid {g} pt does not hold for every recorded y");
            g
        }
        None => [72.0 / 96.0, 72.0 / 120.0, 72.0 / 144.0, 72.0 / 192.0]
            .into_iter()
            .find(|&g| fits(g))
            .expect("no device grid (96, 120, 144, 192 dpi) fits every recorded y"),
    }
}

/// Every `y` array in a case record, for `y_grid`.
pub(crate) fn y_values(value: &Value, out: &mut Vec<f64>) {
    match value {
        Value::Object(map) => {
            for (key, v) in map {
                match (key.as_str(), v) {
                    ("y", Value::Array(items)) => out.extend(items.iter().filter_map(Value::as_f64)),
                    _ => y_values(v, out),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|v| y_values(v, out)),
        _ => {}
    }
}

/// The first marker whose Word value differs from `info_y` of Word's line top (`word_line_tops`) of the product's line top,
/// with a count, as `first_difference`.
pub(crate) fn first_y_difference(markers: &[String], pages: &[i64], word: &[f64], product: &[f64], grid_pt: f64, continued: &BTreeMap<i64, f64>) -> Option<(String, String)> {
    let reading = word_line_tops(markers, pages, product, 72.0 / grid_pt, continued);
    let differs = |i: usize| (info_y(reading[i], grid_pt) - word[i]).abs() > 1e-6;
    let differing: Vec<usize> = (0..markers.len()).filter(|&i| differs(i)).collect();
    let &first = differing.first()?;
    Some((
        markers[first].clone(),
        format!(
            "Word {:.2}, product line top {:.2} (Word's line top {:.2}, reads {:.2}); {} of {} differ",
            word[first],
            product[first],
            reading[first],
            info_y(reading[first], grid_pt),
            differing.len(),
            markers.len()
        ),
    ))
}

fn observe_layout(case: &Value, product: &Product, grid: f64, found: &mut BTreeMap<String, String>) {
    let id = st(&case["id"]);
    let bytes = source(case);
    let assets = Assets::default();
    let artifact = match product.open(&bytes, &assets) {
        Ok(a) => a,
        Err(message) => {
            found.insert(format!("layout {id} open"), message);
            return;
        }
    };
    // An unchanged save keeps document.xml byte for byte.
    match product.save(&artifact, &assets) {
        Ok(saved) => {
            let before = Package::open(&bytes).unwrap().part("word/document.xml").unwrap().to_vec();
            if Package::open(&saved).unwrap().part("word/document.xml").unwrap() != before.as_slice() {
                found.insert(format!("save {id} unchanged"), "document.xml changed on an unchanged save".into());
            }
        }
        Err(message) => {
            found.insert(format!("save {id} unchanged"), format!("refused: {message}"));
        }
    }
    if !product.layout_fonts {
        return;
    }
    let scene = match product.layout(&artifact, &assets) {
        Ok(s) => s,
        Err(message) => {
            found.insert(format!("layout {id} refused"), message);
            return;
        }
    };
    let laid = measure(document_of(&artifact).unwrap(), &scene);
    let word = &case["word"];
    let markers: Vec<String> = case["markers"].as_array().unwrap().iter().map(|m| st(m).to_owned()).collect();
    let (word_pages, product_pages) = (int(&word["pages"]), scene.pages.len() as i64);
    if word_pages != product_pages {
        found.insert(format!("layout {id} pages"), format!("Word {word_pages}, product {product_pages}"));
    }
    if laid.markers != markers {
        found.insert(format!("layout {id} markers"), format!("{} marked paragraphs, product {}", markers.len(), laid.markers.len()));
        return;
    }
    if let Some((m, v)) = first_difference(&markers, &ints(&word["page"]), &laid.page) {
        found.insert(format!("layout {id} page {m}"), v);
    }
    if let Some((m, v)) = first_difference(&markers, &ints(&word["lines"]), &laid.lines) {
        found.insert(format!("layout {id} lines {m}"), v);
    }
    if id.starts_with("columns/") {
        if let Some((m, v)) = first_difference(&markers, &ints(&word["column"]), &laid.column) {
            found.insert(format!("layout {id} column {m}"), v);
        }
    }
    if let Some((m, v)) = first_y_difference(&markers, &laid.page, &floats(&word["y"]), &laid.y, grid, &laid.continued) {
        found.insert(format!("layout {id} y {m}"), v);
    }
    if let Some(path) = std::env::var_os("DLT_WORD_AXES_Y_OUT") {
        // Every marked paragraph's pair, for the error-distribution study: one JSON object per line, appended.
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
        let (wy, wp) = (floats(&word["y"]), ints(&word["page"]));
        for (i, m) in markers.iter().enumerate() {
            let row = json!({"id": id, "marker": m, "word_page": wp[i], "product_page": laid.page[i], "word_y": wy[i], "product_y": laid.y[i]});
            writeln!(file, "{row}").unwrap();
        }
    }
    let word_marks: Vec<BTreeSet<String>> =
        word["marks"].as_array().unwrap().iter().map(|p| p.as_array().unwrap().iter().map(|t| st(t).to_owned()).collect()).collect();
    let pages = word_marks.len().max(laid.marks.len());
    let empty = BTreeSet::new();
    let differing: Vec<usize> = (0..pages).filter(|&i| word_marks.get(i).unwrap_or(&empty) != laid.marks.get(i).unwrap_or(&empty)).collect();
    if let Some(&first) = differing.first() {
        let show = |set: Option<&BTreeSet<String>>| summary(set.unwrap_or(&empty));
        found.insert(
            format!("layout {id} marks p{}", first + 1),
            format!("Word {}, product {}; {} of {pages} pages differ", show(word_marks.get(first)), show(laid.marks.get(first)), differing.len()),
        );
    }
}

/// Header and footer tokens in full; footnote tokens as `N1 w001-w040` ranges.
pub(crate) fn summary(set: &BTreeSet<String>) -> String {
    let mut notes: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut out = Vec::new();
    for t in set {
        match t.strip_prefix('N').and_then(|r| r.split_once('w')) {
            Some((n, w)) => notes.entry(n).or_default().push(w),
            None => out.push(t.clone()),
        }
    }
    for (n, w) in notes {
        out.push(format!("N{n} w{}-w{} ({})", w[0], w[w.len() - 1], w.len()));
    }
    format!("[{}]", out.join(" "))
}

// ---------------------------------------------------------------- edits

pub(crate) fn first_token(text: &str) -> &str {
    text.split(' ').next().unwrap_or("")
}

pub(crate) fn find_paragraph<'a>(document: &'a FlowDocument, marker: &str) -> &'a Paragraph {
    let mut found = None;
    flow::tree::for_each_paragraph(document, |p| {
        if found.is_none() && first_token(&flow::logical_text(p)) == marker {
            found = Some(p);
        }
    });
    found.unwrap_or_else(|| panic!("no paragraph {marker}"))
}

/// The section and the block index after the top-level paragraph `marker`.
pub(crate) fn block_after(document: &FlowDocument, marker: &str) -> (String, u32) {
    for section in &document.sections {
        for (index, block) in section.blocks.iter().enumerate() {
            if let FlowBlock::Paragraph(p) = block {
                if first_token(&flow::logical_text(p)) == marker {
                    return (section.id.clone(), index as u32 + 1);
                }
            }
        }
    }
    panic!("no top-level paragraph {marker}")
}

/// A new paragraph formatted like `like`, as a client copies the paragraph it inserts after. A derived pitch is dropped
/// when the spacing is proportional: the operation takes one of the two.
pub(crate) fn new_paragraph(like: &Paragraph, text: &str) -> Paragraph {
    let mut format = like.format.clone();
    if format.line_spacing_percent.is_some() {
        format.line_spacing = 0;
    }
    let style = like.runs.first().map(|r| r.style.clone()).unwrap_or_default();
    Paragraph { id: String::new(), runs: vec![TextRun { style, ..TextRun::new(String::new(), text) }], style_ref: like.style_ref.clone(), format }
}

fn edit_operation(document: &FlowDocument, op: &Value) -> Operation {
    let range = |target: &str| {
        let p = find_paragraph(document, target);
        let len = flow::logical_text(p).chars().count() as i64;
        let at = |v: &Value| if int(v) == -1 { len as u32 } else { int(v) as u32 };
        TextRange { paragraph_id: p.id.clone(), start: at(&op["start"]), end: at(&op["end"]) }
    };
    match st(&op["op"]) {
        "replace" => Operation::ReplaceText { range: range(st(&op["target"])), text: st(&op["text"]).into() },
        "set_text" => Operation::SetText { node_id: find_paragraph(document, st(&op["target"])).id.clone(), text: st(&op["text"]).into() },
        "style" => {
            let mut patch = StylePatch::default();
            let p = &op["patch"];
            patch.bold = p.get("bold").and_then(Value::as_bool);
            patch.italic = p.get("italic").and_then(Value::as_bool);
            patch.font_size = p.get("size").map(|s| int(s) * EMU_PER_PT);
            patch.color = p.get("color").map(|c| format!("#{}", st(c)));
            // A text highlight has no other field in the product's style patch than the fill.
            patch.fill = p.get("highlight").map(|h| match st(h) {
                "yellow" => "#FFFF00".to_owned(),
                other => panic!("highlight {other}"),
            });
            Operation::SetTextStyleRange { range: range(st(&op["target"])), patch }
        }
        "align" => {
            let p = find_paragraph(document, st(&op["target"]));
            Operation::SetParagraphFormat { paragraph_id: p.id.clone(), format: ParagraphFormat { align: st(&op["align"]).into(), ..p.format.clone() } }
        }
        "insert_para" => {
            let after = st(&op["after"]);
            let (section_id, index) = block_after(document, after);
            let block = FlowBlock::Paragraph(new_paragraph(find_paragraph(document, after), st(&op["text"])));
            Operation::InsertFlowBlock { section_id, index, block }
        }
        "remove" => Operation::RemoveNode { node_id: find_paragraph(document, st(&op["target"])).id.clone() },
        "insert_table" => {
            let after = st(&op["after"]);
            let (section_id, index) = block_after(document, after);
            let like = find_paragraph(document, after);
            let section = document.sections.iter().find(|s| s.id == section_id).unwrap();
            let texts = op["texts"].as_array().unwrap();
            let columns = texts[0].as_array().unwrap().len() as i64;
            let width = section.setup.size.width - section.setup.margin_left - section.setup.margin_right;
            let rows = texts
                .iter()
                .map(|row| {
                    row.as_array()
                        .unwrap()
                        .iter()
                        .map(|t| TableCell {
                            id: String::new(),
                            blocks: vec![FlowBlock::Paragraph(new_paragraph(like, st(t)))],
                            column_span: 1,
                            row_span: 1,
                            fill: None,
                            vertical_align: None,
                            padding: Default::default(),
                        })
                        .collect()
                })
                .collect();
            let table = Table { id: String::new(), column_widths: vec![width / columns; columns as usize], rows, style: Style::default() };
            Operation::InsertFlowBlock { section_id, index, block: FlowBlock::Table(table) }
        }
        "merge" => {
            let mut table = None;
            for section in &document.sections {
                table = table.or(section.blocks.iter().find_map(|b| match b {
                    FlowBlock::Table(t) => Some(t.id.clone()),
                    _ => None,
                }));
            }
            let edit = OfficeEdit::Merge {
                row: int(&op["row"]) as u32,
                column: int(&op["col"]) as u32,
                row_span: int(&op["row_span"]) as u32,
                column_span: int(&op["col_span"]) as u32,
            };
            Operation::EditOfficeObject { object_id: table.unwrap(), edit }
        }
        other => panic!("unknown edit {other}"),
    }
}

/// Whether an input block holds the paragraph an edit targets (a table is the target of a merge).
fn holds_target(block: &Value, op: &Value) -> bool {
    if st(&op["op"]) == "merge" {
        return st(&block["t"]) == "tbl";
    }
    let Some(target) = op.get("target").and_then(Value::as_str) else { return false };
    let para_has = |p: &Value| first_token(&p["segs"].as_array().unwrap().iter().map(|s| st(&s[0])).collect::<String>()) == target;
    match st(&block["t"]) {
        "p" => para_has(block),
        _ => block["rows"].as_array().unwrap().iter().flat_map(|r| r.as_array().unwrap()).flat_map(|c| c["paras"].as_array().unwrap()).any(para_has),
    }
}

/// Short form of the first block where two bodies differ.
pub(crate) fn body_difference(word: &Value, product: &Value) -> String {
    let (w, p) = (word.as_array().unwrap(), product.as_array().unwrap());
    let index = (0..w.len().max(p.len())).find(|&i| w.get(i) != p.get(i)).unwrap_or(0);
    let cut = |v: Option<&Value>| {
        let text = v.map_or("none".to_owned(), Value::to_string);
        if text.chars().count() > 300 { format!("{}...", text.chars().take(300).collect::<String>()) } else { text }
    };
    format!("block {index}: Word {} | product {}", cut(w.get(index)), cut(p.get(index)))
}

fn observe_edit(case: &Value, product: &Product, found: &mut BTreeMap<String, String>, out_dir: Option<&PathBuf>) {
    let id = st(&case["id"]);
    let op = &case["op"];
    let bytes = source(case);
    // The reader agrees with the oracle's reading of the same input, or the comparison is not of like with like.
    assert_eq!(package_struct(&bytes), case["word"]["input"], "{id}: the replay reads the input body differently from the oracle");
    let assets = Assets::default();
    let artifact = product.open(&bytes, &assets).unwrap_or_else(|e| panic!("{id}: open {e}"));
    let operation = edit_operation(document_of(&artifact).unwrap(), op);
    let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
    let word_refused = case["word"].get("refused").and_then(Value::as_str);
    let changed = match DocxEngine.prepare_change(&artifact, &[operation], &ctx) {
        Ok(prepared) => prepared.artifact,
        Err(error) => {
            if word_refused.is_none() {
                found.insert(format!("edit {id} refused"), format!("Word applied it, product refused: {}", error.message));
            }
            return;
        }
    };
    let output = match product.save(&changed, &assets) {
        Ok(o) => o,
        Err(message) => {
            found.insert(format!("edit {id} save"), message);
            return;
        }
    };
    let body = package_struct(&output);
    if let Some(dir) = out_dir {
        let name = id.replace('/', "__");
        std::fs::write(dir.join(format!("{name}.docx")), &output).unwrap();
        std::fs::write(dir.join(format!("{name}.json")), json!({"id": id, "body": body}).to_string()).unwrap();
    }
    match word_refused {
        Some(message) => {
            found.insert(format!("edit {id} applied"), format!("Word refused it ({message}), product applied it"));
        }
        None => {
            let text = op.get("compare").and_then(Value::as_str) == Some("text");
            let (word, mine) = if text { (text_only(&case["word"]["body"]), text_only(&body)) } else { (case["word"]["body"].clone(), body.clone()) };
            if word != mine {
                found.insert(format!("edit {id} body"), body_difference(&word, &mine));
            }
        }
    }
    // Blocks outside the edit keep their structure.
    let blocks = body.as_array().unwrap();
    for (index, block) in case["word"]["input"].as_array().unwrap().iter().enumerate() {
        if !holds_target(block, op) && !blocks.contains(block) {
            found.insert(format!("invariant {id} untouched"), format!("input block {index} is not in the output: {}", block));
            break;
        }
    }
    // Reopening the output and saving it again keeps the body.
    let again = Assets::default();
    match product.open(&output, &again).and_then(|a| product.save(&a, &again)) {
        Ok(resaved) => {
            if package_struct(&resaved) != body {
                found.insert(format!("invariant {id} roundtrip"), body_difference(&body, &package_struct(&resaved)));
            }
        }
        Err(message) => {
            found.insert(format!("invariant {id} roundtrip"), format!("reopen or save refused: {message}"));
        }
    }
}

fn replay() -> (BTreeMap<String, String>, bool) {
    let mut lines = CASES.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    let meta = lines.next().unwrap();
    let cases: Vec<Value> = lines.collect();
    assert_eq!(meta["meta"]["cases"].as_u64().unwrap() as usize, cases.len());
    let mut ys = Vec::new();
    cases.iter().for_each(|case| y_values(&case["word"], &mut ys));
    let grid = y_grid(&meta, &ys);
    eprintln!("word_axes: Word's y grid {grid} pt");
    let product = Product::new();
    if !product.layout_fonts {
        eprintln!("word_axes: Times New Roman or Malgun Gothic is not installed; the layout family is skipped");
    }
    let out_dir = std::env::var_os("DLT_WORD_AXES_OUT").map(PathBuf::from);
    if let Some(dir) = &out_dir {
        std::fs::create_dir_all(dir).unwrap();
    }
    let mut found = BTreeMap::new();
    for case in &cases {
        match st(&case["family"]) {
            "layout" => observe_layout(case, &product, grid, &mut found),
            "edit" => observe_edit(case, &product, &mut found, out_dir.as_ref()),
            family => panic!("unknown family {family}"),
        }
    }
    (found, product.layout_fonts)
}

/// The found keys must equal the listed keys exactly. Without the layout fonts the `layout` lines are not checked.
fn ratchet(found: &BTreeMap<String, String>, known_text: &str, file: &str, layout_measured: bool) {
    let known: BTreeSet<String> = known_text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter(|l| layout_measured || !l.starts_with("layout "))
        .map(str::to_owned)
        .collect();
    let new: Vec<_> = found.iter().filter(|(k, _)| !known.contains(*k)).map(|(k, v)| format!("{k}  ({v})")).collect();
    let gone: Vec<_> = known.iter().filter(|k| !found.contains_key(*k)).cloned().collect();
    eprintln!("{file}: {} differences and invariant breaks, {} listed", found.len(), known.len());
    if std::env::var_os("DLT_WRITE_KNOWN").is_some() && layout_measured {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(file);
        let head: String = known_text.lines().take_while(|l| l.starts_with('#')).map(|l| format!("{l}\n")).collect();
        let body: String = found.keys().map(|k| format!("{k}\n")).collect();
        std::fs::write(path, head + &body).unwrap();
    }
    assert!(new.is_empty() && gone.is_empty(), "new:\n{}\n\nno longer differs (remove from {file}):\n{}", new.join("\n"), gone.join("\n"));
}

#[test]
fn word_axes_known_differences_only() {
    let (found, layout_measured) = replay();
    ratchet(&found, KNOWN, "word_axes_known.txt", layout_measured);
}

#[test]
fn y_grid_comes_from_the_meta_line_or_the_values() {
    // 96 dpi recording (13,664 values, all 0.75 multiples) and 144 dpi recording (all 0.5 multiples), without a recorded grid.
    assert_eq!(y_grid(&json!({"meta": {}}), &[0.0, 0.75, 13.5, 36.75]), 0.75);
    assert_eq!(y_grid(&json!({"meta": {}}), &[36.0, 50.0, 63.5, 77.0]), 0.5);
    // Word's value is the line top rounded half up to the grid: ties go up.
    assert_eq!(info_y(72.25, 0.5), 72.5);
    assert_eq!(info_y(72.24, 0.5), 72.0);
    assert_eq!(info_y(85.8, 0.5), 86.0);
    assert_eq!(info_y(99.6, 0.5), 99.5);
    assert_eq!(info_y(72.375, 0.75), 72.75);
    assert_eq!(info_y(72.36, 0.75), 72.0);
    // A recorded grid is used as written and checked against the values.
    assert_eq!(y_grid(&json!({"meta": {"grid_pt": 0.5}}), &[36.0, 50.0]), 0.5);
}

#[test]
#[should_panic(expected = "does not hold")]
fn a_recorded_grid_that_the_values_break_is_refused() {
    y_grid(&json!({"meta": {"grid_pt": 0.75}}), &[36.0, 50.0]);
}

const TABLE_DPI: &str = include_str!("../../../../docs/office/word-table-dpi.jsonl");

/// Line height in pt of a `table_dpi_cases.py` font: the hhea sum, Times New Roman 2355/2048 em, Malgun Gothic 3542/2048 em.
fn table_line_pt(font: &str) -> f64 {
    match font.strip_prefix("tnr") {
        Some(size) => 2355.0 / 2048.0 * size.parse::<f64>().unwrap(),
        None => 3542.0 / 2048.0 * font.strip_prefix("malgun").unwrap().parse::<f64>().unwrap(),
    }
}

/// (line height, border, cell top margin) in pt of a configuration such as `tnr12/sz4/m100`: `szN` is N/8 pt, `mN` is N twip.
fn table_config_pt(config: &str) -> (f64, f64, f64) {
    let parts: Vec<&str> = config.split('/').collect();
    let border = match parts[1] {
        "none" => 0.0,
        sz => sz.strip_prefix("sz").unwrap().parse::<f64>().unwrap() / 8.0,
    };
    let margin = parts[2].strip_prefix('m').unwrap().parse::<f64>().unwrap() / 20.0;
    (table_line_pt(parts[0]), border, margin)
}

#[test]
fn screen_rows_match_the_144_dpi_recording() {
    // Record 186 (144 dpi, P = 2): P010 is at 268.15-268.20 pt, the table follows after 8 pt, TNR 12 single rows.
    let line = table_line_pt("tnr12");
    let table_top = 268.175 + line + 8.0;
    let rows: Vec<f64> = (0..40).map(|k| table_top + 0.5 + k as f64 * (line + 0.5)).collect();
    let screen = screen_row_tops(&rows, 144.0, 0.5, 0.0);
    assert!((290.45..=290.50).contains(&screen[0]), "R01C1 {}", screen[0]);
    assert!((screen[1] - 304.98).abs() <= 0.01, "R02C1 {}", screen[1]);
    assert!((screen[9] - 418.98).abs() <= 0.01, "R10C1 {}", screen[9]);
}

#[test]
fn table_rows_of_the_96_dpi_recording_follow_the_screen_rule() {
    // Every configuration row of table_dpi_cases.py at 96 dpi (grid 0.75 pt). The table top is not measured, so each page
    // fragment's first row top is searched in a 2 pt window (step 0.002 pt); the rule must fit all its rows.
    let mut checked = 0;
    for line in TABLE_DPI.lines().skip(1) {
        let record: Value = serde_json::from_str(line).unwrap();
        // The flow records carry `info_y`; the PDF records of the same configurations carry `pages` and baselines instead.
        let Some(config) = record["config"].as_str().filter(|_| record.get("pages").is_none()) else { continue };
        let mut rows: Vec<(String, i64, f64)> = record["found"]
            .as_object()
            .unwrap()
            .iter()
            .filter(|(key, _)| is_table_row(key))
            .map(|(key, v)| (key.clone(), int(&v["page"]), v["info_y"].as_f64().unwrap()))
            .collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        let (line_pt, border, margin) = table_config_pt(config);
        let pitch = line_pt + border + 2.0 * margin;
        let mut start = 0;
        while start < rows.len() {
            let end = start + rows[start..].iter().take_while(|r| r.1 == rows[start].1).count();
            let wanted: Vec<f64> = rows[start..end].iter().map(|r| r.2).collect();
            let fits = |first: f64| {
                let tops: Vec<f64> = (0..wanted.len()).map(|j| first + j as f64 * pitch).collect();
                screen_row_tops(&tops, 96.0, border, margin).iter().zip(&wanted).all(|(s, w)| (info_y(*s, 0.75) - w).abs() < 1e-6)
            };
            assert!(
                (0..1000).any(|k| fits(wanted[0] - 1.0 + k as f64 * 0.002)),
                "{config} rows {}..{} on page {}: no table top fits the screen rule",
                rows[start].0,
                rows[end - 1].0,
                rows[start].1
            );
            checked += wanted.len();
            start = end;
        }
    }
    assert_eq!(checked, 60_000, "1,500 records of 40 rows");
}

#[test]
fn table_cells_restart_per_fragment_and_paragraphs_keep_the_product_top() {
    let markers: Vec<String> = ["P001", "R01C1", "R02C1", "R01C1", "R02C1"].iter().map(|m| m.to_string()).collect();
    let pages = [1, 1, 1, 2, 2];
    let product = [72.0, 90.1, 104.5, 118.9, 140.0];
    let reading = word_line_tops(&markers, &pages, &product, 144.0, &BTreeMap::new());
    assert_eq!(reading[0], 72.0);
    assert_eq!(reading[1..3], screen_row_tops(&product[1..3], 144.0, 0.5, 0.0)[..]);
    // A new page is a new fragment: its first row is the base, so it reads its own product top with no offset.
    assert_eq!(reading[3..], screen_row_tops(&product[3..], 144.0, 0.5, 0.0)[..]);
    assert!((reading[3] - product[3]).abs() < 1e-9);
}

#[test]
fn repeated_header_and_continued_row_have_separate_screen_offsets() {
    // Word 16 at 144 dpi, long_rows/split/header with 14, 18 and 22 paragraphs above the table.
    let product = Product::new();
    if !product.layout_fonts { return; }
    for (lang, expected) in [("ko", [[592.5, 696.5], [717.0, 157.0], [157.0, 260.5]]),
                             ("la", [[239.5, 87.0], [322.0, 156.5], [418.5, 253.0]])] {
        let id = format!("table/{lang}/long_rows/split/header/10");
        let mut case = CASES.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()).find(|c| c["id"] == id).unwrap();
        for (before, wanted) in [14, 18, 22].into_iter().zip(expected) {
            let blocks = &mut case["doc"]["sections"][0]["blocks"];
            blocks[0]["range"][1] = json!(before);
            blocks[2]["range"][0] = json!(before + 1);
            let assets = Assets::default();
            let artifact = product.open(&pack(build_parts(&case["doc"])), &assets).unwrap();
            let laid = measure(document_of(&artifact).unwrap(), &product.layout(&artifact, &assets).unwrap());
            let tops = word_line_tops(&laid.markers, &laid.page, &laid.y, 144.0, &laid.continued);
            for (marker, y) in ["R03C1", "R04C1"].into_iter().zip(wanted) {
                let i = laid.markers.iter().position(|m| m == marker).unwrap();
                assert_eq!(info_y(tops[i], 0.5), y, "{lang}/{before} {marker}");
            }
        }
    }
}

#[test]
fn automatic_spacing_keeps_the_native_multiple_between_integer_percentages() {
    let product = Product::new();
    if !product.layout_fonts { return; }
    for (font, expected) in [("Malgun Gothic", [640.5, 642.5, 645.0, 685.5, 688.0, 690.5]),
                             ("Times New Roman", [450.0, 451.5, 453.0, 480.0, 481.5, 483.0])] {
        for (units, y) in [239, 240, 241, 258, 259, 260].into_iter().zip(expected) {
            let doc = json!({"font": [font, font], "size": 22, "spacing": [0, 0, units, "auto"],
                "sections": [{"page": [11906, 16838], "margins": [1440, 1440, 1440, 1440, 708, 708],
                    "blocks": [{"range": [1, 31, 1, "la"]}]}]});
            let assets = Assets::default();
            let artifact = product.open(&pack(build_parts(&doc)), &assets).unwrap();
            let laid = measure(document_of(&artifact).unwrap(), &product.layout(&artifact, &assets).unwrap());
            assert_eq!(info_y(laid.y[30], 0.5), y, "{font} {units}");
        }
    }
}

#[test]
#[ignore = "Strict Word equality and invariants over crossed conditions; open issues are listed in word_axes_known.txt"]
fn word_axes_strict() {
    let (found, _) = replay();
    assert!(found.is_empty(), "{} differences:\n{}", found.len(), found.iter().map(|(k, v)| format!("{k}  ({v})")).collect::<Vec<_>>().join("\n"));
}

/// Diagnosis of one layout case (`DLT_DEBUG_CASE=<id>`): Word's page, top (pt) and line count of each marked paragraph
/// beside the product's (page, line top in pt) of its first lines. Use it before blaming the product for a difference.
#[test]
#[ignore = "diagnosis of one case named by DLT_DEBUG_CASE"]
fn word_axes_debug_positions() {
    let Ok(wanted) = std::env::var("DLT_DEBUG_CASE") else { return };
    let product = Product::new();
    for case in CASES.lines().skip(1).map(|l| serde_json::from_str::<Value>(l).unwrap()).filter(|c| st(&c["id"]) == wanted) {
        let assets = Assets::default();
        let artifact = product.open(&source(&case), &assets).unwrap();
        let scene = product.layout(&artifact, &assets).unwrap();
        let mut ys = BTreeMap::new();
        flow::tree::for_each_paragraph(document_of(&artifact).unwrap(), |p| {
            if let Some((m, _)) = layout_marker(&flow::logical_text(p)) {
                for (i, page) in scene.pages.iter().enumerate() {
                    for r in &page.source_map {
                        if r.logical_range.as_ref().is_some_and(|x| x.paragraph_id == p.id) {
                            ys.entry(m.clone()).or_insert_with(Vec::new).push((i + 1, r.bounds.y as f64 / EMU_PER_PT as f64));
                        }
                    }
                }
            }
        });
        let markers: Vec<&str> = case["markers"].as_array().unwrap().iter().map(st).collect();
        for (i, m) in markers.iter().enumerate() {
            let mut lines: Vec<(usize, f64)> = ys.get(*m).cloned().unwrap_or_default();
            lines.dedup();
            eprintln!("{m} word p{} y{} lines{} | product {:?}", case["word"]["page"][i], case["word"]["y"][i], case["word"]["lines"][i], &lines[..lines.len().min(3)]);
        }
    }
}
