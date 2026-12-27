//! Product half of the created-document check (tests/word-oracle/created_docs.py, docs/office/word-created-docs.md).
//!
//! Each case builds a new document the way an agent or a GUI user does: `artifact_create` (`DocxEngine::create`) and then
//! one `changes_apply` per step (`DocxEngine::prepare_change`, the only entry point that changes a DOCX document). A step
//! the product refuses is recorded and the next step goes on. The document is saved (`encode_native`) into `DLT_CREATED_OUT`
//! as `<name>.docx`, with `<name>.json`: the steps and their refusals, the text and structure the product holds, what the
//! product's reopen of its own save reads, the page count and the lines of each page as the product lays them out.
//!
//! Run: `DLT_CREATED_OUT=DIR cargo test -p designllm-docx --lib created_docs -- --ignored --nocapture`.
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;

use designllm_contracts::{
    Artifact, ArtifactKind, BorderMode, BorderSide, AssetStore, CellPadding, Columns, CreateRequest, EngineAdapter, EngineContext, FlowBlock, FlowDocument, LineRule, Node,
    NodeKind, OfficeEdit, Operation, PageSetup, Paragraph, ParagraphFormat, ParagraphList, Primitive, Rect, Size, StoryKind, StoryPart, Style,
    StylePatch, Table, TableCell, TextBaseline, TextListKind, TextRange, TextRun, EMU_PER_MM, EMU_PER_PT,
};
use designllm_flow as flow;
use serde_json::{json, Map, Value};

use crate::engine::{document_of, DocxEngine};
use crate::word_axes::{Assets, Product};

const KO: [&str; 12] = [
    "본 보고서는 2026년 하반기 사업 추진 현황과 주요 성과를 정리하고, 내년도 추진 방향을 제시하기 위하여 작성되었다.",
    "디지털 전환(Digital Transformation) 과제는 클라우드 이전, 데이터 플랫폼 구축, AI 기반 업무 자동화의 세 축으로 진행되었다.",
    "특히 고객 응대 업무에 LLM 기반 상담 보조 도구를 도입하여 평균 처리 시간이 18.4% 단축되었으며, 만족도는 4.2점에서 4.6점으로 올랐다.",
    "다만 일부 부서에서는 기존 ERP 시스템과의 연동 문제로 일정이 지연되었고, 이에 따라 2단계 사업의 착수 시점을 조정할 필요가 있다.",
    "예산 집행률은 계획 대비 92.7%로 양호한 수준이나, 외주 용역비 비중이 높아 내부 역량 강화 방안을 함께 검토하여야 한다.",
    "향후 추진 과제로는 데이터 거버넌스 체계 정비, 개인정보 보호 기준 강화, 그리고 KPI 기반 성과 관리 체계 고도화를 들 수 있다.",
    "각 부서는 붙임의 양식에 따라 세부 추진 계획을 작성하여 12월 31일(수)까지 기획조정실로 제출하여 주시기 바랍니다.",
    "The pilot covered 1,240 users across three regions, and the error rate fell from 3.1% to 0.8% after the second release.",
    "회의 결과 표준 API 규격(REST/JSON)을 우선 적용하고, 레거시 인터페이스는 2027년 상반기까지 단계적으로 폐지하기로 하였다.",
    "현장 의견 수렴 결과 교육 자료의 분량이 과다하다는 지적이 많아, 핵심 내용 위주의 요약본(A4 2쪽 분량)을 별도로 제작한다.",
    "보안 점검에서 발견된 취약점 27건 중 25건은 조치가 완료되었으며, 나머지 2건은 시스템 교체 시점에 함께 해결할 예정이다.",
    "Quarterly revenue reached KRW 48.2 billion, up 12% year over year, driven mainly by subscription services and overseas sales.",
];

fn ko(i: usize) -> &'static str {
    KO[i % KO.len()]
}

/// A short body text of `n` sentences starting at sentence `i`.
fn body(i: usize, n: usize) -> String {
    (0..n).map(|k| ko(i + k)).collect::<Vec<_>>().join(" ")
}

fn panic_text(e: Box<dyn std::any::Any + Send>) -> String {
    e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| (*s).to_owned())).unwrap_or_else(|| "panic".into())
}

fn guarded<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(e) => Err(format!("panic: {}", panic_text(e))),
    }
}

// ---------------------------------------------------------------- blocks as an agent writes them

/// A body paragraph as agents send it: no style, an explicit format (justified, 160 %, 6 pt after).
fn body_format() -> ParagraphFormat {
    ParagraphFormat { align: "justify".into(), space_after: 6 * EMU_PER_PT, line_spacing_percent: Some(160), ..ParagraphFormat::default() }
}

fn run(text: &str) -> TextRun {
    TextRun { id: String::new(), text: text.into(), style: Style::default(), protected: false }
}

fn para(id: &str, text: &str) -> Paragraph {
    Paragraph { id: id.into(), runs: vec![run(text)], style_ref: None, format: body_format() }
}

fn styled(id: &str, style: &str, text: &str) -> Paragraph {
    Paragraph { id: id.into(), runs: vec![run(text)], style_ref: Some(style.into()), format: ParagraphFormat::default() }
}

fn listed(id: &str, kind: TextListKind, level: u8, text: &str) -> Paragraph {
    let mut p = para(id, text);
    p.format.align = "left".into();
    p.format.space_after = 2 * EMU_PER_PT;
    p.format.list = Some(ParagraphList { kind, level, marker: None });
    p
}

fn cell_para(text: &str, align: &str) -> FlowBlock {
    let format = ParagraphFormat { align: align.into(), space_after: 0, ..ParagraphFormat::default() };
    FlowBlock::Paragraph(Paragraph { id: String::new(), runs: vec![run(text)], style_ref: None, format })
}

fn cell(text: &str) -> TableCell {
    TableCell { id: String::new(), blocks: vec![cell_para(text, "left")], column_span: 1, row_span: 1, fill: None, vertical_align: None, padding: CellPadding::default() }
}

fn head_cell(text: &str, fill: &str) -> TableCell {
    let mut c = cell(text);
    c.blocks = vec![cell_para(text, "center")];
    c.fill = Some(fill.into());
    c.vertical_align = Some("center".into());
    c
}

fn table(id: &str, widths_mm: &[i64], rows: Vec<Vec<TableCell>>) -> Table {
    let style = Style { stroke: "#000000".into(), stroke_width: EMU_PER_PT / 2, ..Style::default() };
    Table { id: id.into(), column_widths: widths_mm.iter().map(|w| w * EMU_PER_MM).collect(), rows, style }
}

/// An uncompressed RGB PNG (stored deflate blocks) of `w` x `h` pixels with a simple gradient.
fn png(w: u32, h: u32, tint: u8) -> Vec<u8> {
    fn crc(data: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for &b in data {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend(data);
        out.extend(&body);
        out.extend(crc(&body).to_be_bytes());
    }
    let mut raw = Vec::new();
    for y in 0..h {
        raw.push(0);
        for x in 0..w {
            raw.extend([(x * 255 / w) as u8, (y * 255 / h) as u8, tint]);
        }
    }
    let mut z = vec![0x78, 0x01];
    let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
    for (i, b) in blocks.iter().enumerate() {
        z.push(u8::from(i + 1 == blocks.len()));
        z.extend((b.len() as u16).to_le_bytes());
        z.extend((!(b.len() as u16)).to_le_bytes());
        z.extend(*b);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend(((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

// ---------------------------------------------------------------- the builder: one artifact, one change per step

struct Builder<'a> {
    product: &'a Product,
    assets: Assets,
    artifact: Artifact,
    steps: Vec<Value>,
    /// What the steps asked for that the counts alone do not show (columns, orientation, shading), for the Word half.
    expect: Map<String, Value>,
}

impl<'a> Builder<'a> {
    fn new(product: &'a Product, title: &str, size: Option<Size>) -> Self {
        let assets = Assets::default();
        let artifact = {
            let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
            DocxEngine.create(&CreateRequest { kind: ArtifactKind::Docx, title: title.into(), size, template: None }, &ctx).unwrap()
        };
        Builder { product, assets, artifact, steps: Vec::new(), expect: Map::new() }
    }

    fn doc(&self) -> &FlowDocument {
        document_of(&self.artifact).unwrap()
    }

    fn section(&self, i: usize) -> String {
        self.doc().sections[i].id.clone()
    }

    /// One `changes_apply`: every operation lands or none does.
    fn apply(&mut self, label: &str, ops: Vec<Operation>) -> bool {
        let result = {
            let ctx = EngineContext { assets: &self.assets, renderer: &self.product.renderer };
            let artifact = &self.artifact;
            guarded(|| DocxEngine.prepare_change(artifact, &ops, &ctx).map_err(|e| e.message))
        };
        match result {
            Ok(prepared) => {
                self.artifact = prepared.artifact;
                self.steps.push(json!({"step": label, "ok": true}));
                true
            }
            Err(e) => {
                self.steps.push(json!({"step": label, "ok": false, "error": e.chars().take(300).collect::<String>()}));
                false
            }
        }
    }

    /// Inserts `blocks` before the last block of the last section (the blank document's paragraph stays last).
    fn append(&mut self, label: &str, blocks: Vec<FlowBlock>) -> bool {
        let section = self.doc().sections.len() - 1;
        let section_id = self.section(section);
        let start = self.doc().sections[section].blocks.len() as u32 - 1;
        let ops = blocks.into_iter().enumerate().map(|(i, block)| Operation::InsertFlowBlock { section_id: section_id.clone(), index: start + i as u32, block }).collect();
        self.apply(label, ops)
    }

    fn picture(&self, id: &str, w_px: u32, h_px: u32, width_mm: i64, tint: u8, align: &str) -> FlowBlock {
        let asset = self.assets.put(&png(w_px, h_px, tint), "image/png").unwrap();
        let width = width_mm * EMU_PER_MM;
        let height = width * h_px as i64 / w_px as i64;
        FlowBlock::Image(Node {
            id: id.into(),
            kind: NodeKind::Image,
            bounds: Rect { x: 0, y: 0, width, height },
            text: format!("그림 {id}"),
            style: Style { align: align.into(), ..Style::default() },
            asset: Some(asset),
            children: Vec::new(),
            layout: None,
            interactions: Vec::new(),
            variants: Default::default(),
            ext: Default::default(),
        })
    }

    fn finish(self, name: &str, out: &std::path::Path) {
        let mut record = Map::new();
        record.insert("name".into(), json!(name));
        record.insert("steps".into(), json!(self.steps));
        record.insert("refused".into(), json!(self.steps.iter().filter(|s| s["ok"] == false).count()));
        record.insert("expect".into(), Value::Object(self.expect.clone()));
        let document = self.doc().clone();
        record.insert("model".into(), structure(&document));
        match guarded(|| self.product.save(&self.artifact, &self.assets)) {
            Ok(bytes) => {
                std::fs::write(out.join(format!("{name}.docx")), &bytes).unwrap();
                record.insert("saved".into(), json!(true));
                let again = Assets::default();
                match guarded(|| self.product.open(&bytes, &again)) {
                    Ok(reopened) => {
                        record.insert("reopen".into(), structure(document_of(&reopened).unwrap()));
                    }
                    Err(e) => {
                        record.insert("reopen_error".into(), json!(e));
                    }
                }
            }
            Err(e) => {
                record.insert("saved".into(), json!(false));
                record.insert("save_error".into(), json!(e));
            }
        }
        match guarded(|| self.product.layout(&self.artifact, &self.assets)) {
            Ok(scene) => {
                record.insert("pages".into(), json!(scene.pages.len()));
                let pages: Vec<Vec<String>> = scene.pages.iter().map(|page| page_lines(&page.primitives)).collect();
                record.insert("page_lines".into(), json!(pages));
                record.insert("page_items".into(), json!(page_items(&scene)));
            }
            Err(e) => {
                record.insert("layout_error".into(), json!(e));
            }
        }
        eprintln!("{name}: refused {} pages {}", record["refused"], record.get("pages").unwrap_or(&Value::Null));
        std::fs::write(out.join(format!("{name}.json")), serde_json::to_string_pretty(&Value::Object(record)).unwrap()).unwrap();
    }
}

/// Each text primitive of each page as [x, baseline y, width] in pt, its node, its text, its caret stops in pt from x (one per
/// grapheme boundary), its font and size in pt (tests/word-oracle/created_breaks.py; also corpus_roundtrip.rs).
pub(crate) fn page_items(scene: &designllm_contracts::RenderScene) -> Vec<Vec<Value>> {
    let pt = |v: i64| (v as f64 / EMU_PER_PT as f64 * 100.0).round() / 100.0;
    scene
        .pages
        .iter()
        .map(|page| {
            page.primitives
                .iter()
                .filter_map(|p| match p {
                    Primitive::Text { node_id, origin, text, bounds, style, shaped } => {
                        let carets: Vec<f64> = shaped.caret_x.iter().map(|&c| pt(c)).collect();
                        Some(json!([pt(bounds.x), pt(origin.y), pt(bounds.width), node_id, text, carets, style.font_family, pt(style.font_size)]))
                    }
                    _ => None,
                })
                .collect()
        })
        .collect()
}

/// The lines of one page in reading order: text primitives on one baseline (within 1 pt) joined left to right.
fn page_lines(primitives: &[Primitive]) -> Vec<String> {
    use unicode_segmentation::UnicodeSegmentation;

    let mut items = Vec::new();
    for p in primitives {
        let Primitive::Text { origin, text, bounds, shaped, .. } = p else { continue };
        if !text.contains('\t') {
            items.push((origin.y, bounds.x, text.as_str()));
            continue;
        }
        // A tab's leader is a separate primitive between the text on either side (349).
        let mut stop = 0;
        for part in text.split('\t') {
            if !part.is_empty() {
                items.push((origin.y, origin.x + shaped.caret_x[stop], part));
            }
            stop += part.graphemes(true).count() + 1;
        }
    }
    items.sort_by_key(|(y, x, _)| (*y, *x));
    let mut lines: Vec<(i64, Vec<(i64, &str)>)> = Vec::new();
    for (y, x, text) in items {
        match lines.last_mut() {
            Some((ly, parts)) if (y - *ly).abs() <= EMU_PER_PT => parts.push((x, text)),
            _ => lines.push((y, vec![(x, text)])),
        }
    }
    lines
        .into_iter()
        .map(|(_, mut parts)| {
            parts.sort_by_key(|(x, _)| *x);
            parts.into_iter().map(|(_, t)| t).collect::<Vec<_>>().join(" ")
        })
        .collect()
}

/// Text and structure of a flow document as Word counts them.
fn structure(document: &FlowDocument) -> Value {
    let mut text = String::new();
    let mut paragraphs = 0;
    let mut list_paragraphs = 0;
    flow::tree::for_each_paragraph(document, |p| {
        paragraphs += 1;
        if p.format.list.is_some() {
            list_paragraphs += 1;
        }
        for run in &p.runs {
            text.extend(run.text.chars().filter(|c| *c != '\u{FFFC}'));
        }
        text.push('\n');
    });
    fn walk(blocks: &[FlowBlock], tables: &mut Vec<Value>, images: &mut usize, shaded: &mut usize, merged: &mut usize) {
        for block in blocks {
            match block {
                FlowBlock::Table(t) => {
                    // The top-left corner of each cell as Word's Cell.RowIndex and Cell.ColumnIndex give it (1-based; a cell covered
                    // from above counts in its row).
                    let spans: Vec<Vec<(usize, usize)>> = t.rows.iter().map(|r| r.iter().map(|c| (c.column_span as usize, c.row_span as usize)).collect()).collect();
                    let mut cells: Vec<[usize; 2]> = crate::styles::table_places(&spans, t.column_widths.len()).iter().flatten().map(|p| [p.row + 1, p.index + 1]).collect();
                    cells.sort();
                    tables.push(json!({"rows": t.rows.len(), "columns": t.column_widths.len(), "cells": cells}));
                    for row in &t.rows {
                        for c in row {
                            if c.fill.as_deref().is_some_and(|f| !f.eq_ignore_ascii_case("#FFFFFF")) {
                                *shaded += 1;
                            }
                            if c.column_span > 1 || c.row_span > 1 {
                                *merged += 1;
                            }
                            walk(&c.blocks, tables, images, shaded, merged);
                        }
                    }
                }
                FlowBlock::Image(_) => *images += 1,
                _ => {}
            }
        }
    }
    let (mut tables, mut images, mut shaded, mut merged) = (Vec::new(), 0, 0, 0);
    for s in &document.sections {
        walk(&s.blocks, &mut tables, &mut images, &mut shaded, &mut merged);
    }
    let sections: Vec<Value> = document
        .sections
        .iter()
        .map(|s| json!({"landscape": s.setup.size.width > s.setup.size.height, "columns": s.setup.columns.count.max(1),
            "width_mm": s.setup.size.width as f64 / EMU_PER_MM as f64, "height_mm": s.setup.size.height as f64 / EMU_PER_MM as f64}))
        .collect();
    json!({"text": text, "paragraphs": paragraphs, "list_paragraphs": list_paragraphs, "tables": tables, "images": images,
        "shaded_cells": shaded, "merged_cells": merged, "sections": sections})
}

// ---------------------------------------------------------------- the documents

fn report_ko(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "2026년 하반기 사업 추진 보고", None);
    b.append("title", vec![FlowBlock::Paragraph(styled("t0", "Title", "2026년 하반기 디지털 전환 사업 추진 보고")), FlowBlock::Paragraph(styled("t1", "Subtitle", "기획조정실 · 2026. 12. 19."))]);
    let mut blocks = Vec::new();
    for h in 0..4 {
        blocks.push(FlowBlock::Paragraph(styled(&format!("h{h}"), "Heading1", &format!("{}. {}", h + 1, ["추진 배경", "주요 성과", "문제점 및 개선 방안", "향후 계획"][h]))));
        for k in 0..2 {
            blocks.push(FlowBlock::Paragraph(styled(&format!("h{h}s{k}"), "Heading2", &format!("{}.{} {}", h + 1, k + 1, ["현황", "세부 내용"][k]))));
            blocks.push(FlowBlock::Paragraph(para(&format!("b{h}{k}"), &body(h * 3 + k, 3))));
        }
        for n in 0..3 {
            blocks.push(FlowBlock::Paragraph(listed(&format!("n{h}{n}"), TextListKind::Numbered, 0, ko(h + n))));
            if n == 1 {
                blocks.push(FlowBlock::Paragraph(listed(&format!("n{h}{n}a"), TextListKind::Numbered, 1, "세부 항목: 일정 및 담당 부서 확정 (Owner: PMO)")));
            }
        }
        for n in 0..2 {
            blocks.push(FlowBlock::Paragraph(listed(&format!("u{h}{n}"), TextListKind::Bullet, 0, ko(h + n + 5))));
        }
    }
    b.append("body", blocks);
    b.apply("emphasis", vec![
        Operation::SetTextStyleRange { range: TextRange { paragraph_id: "b10".into(), start: 0, end: 10 }, patch: StylePatch { bold: Some(true), ..Default::default() } },
        Operation::SetTextStyleRange { range: TextRange { paragraph_id: "b11".into(), start: 4, end: 20 }, patch: StylePatch { italic: Some(true), color: Some("#C00000".into()), ..Default::default() } },
    ]);
    b.apply("replace", vec![Operation::ReplaceText { range: TextRange { paragraph_id: "b20".into(), start: 0, end: 2 }, text: "이번".into() }]);
    b.finish("01_report_ko", out);
}

fn gongmun_tables(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "공문", None);
    b.expect.insert("shaded_cells".into(), json!(true));
    let mut title = styled("t0", "Title", "행 정 안 전 부");
    title.format.align = "center".into();
    b.append("head", vec![
        FlowBlock::Paragraph(title),
        FlowBlock::Paragraph(para("r0", "수신  수신자 참조")),
        FlowBlock::Paragraph(para("r1", "제목  2027년도 정보화 사업 예산 요구서 제출 요청")),
        FlowBlock::Paragraph(para("r2", &body(6, 2))),
    ]);
    let mut header = vec![head_cell("구분", "#D9D9D9"), head_cell("사업명", "#D9D9D9"), head_cell("2026 예산(백만원)", "#D9D9D9"), head_cell("2027 요구(백만원)", "#D9D9D9"), head_cell("증감률", "#D9D9D9")];
    header[0].padding = CellPadding { top: Some(EMU_PER_MM), bottom: Some(EMU_PER_MM), ..Default::default() };
    let mut rows = vec![header];
    for i in 0..12 {
        rows.push(vec![cell(&format!("{}", i + 1)), cell(&format!("{} 고도화 사업", ["행정포털", "전자결재", "민원24", "인사정보"][i % 4])), cell(&format!("{}", 1200 + i * 37)), cell(&format!("{}", 1300 + i * 41)), cell(&format!("{:.1}%", 3.0 + i as f64 * 0.7))]);
    }
    // A total row whose label spans two columns.
    let mut total = cell("합계");
    total.column_span = 2;
    total.fill = Some("#F2F2F2".into());
    rows.push(vec![total, cell("16,842"), cell("18,306"), cell("8.7%")]);
    b.append("budget table", vec![FlowBlock::Table(table("tb1", &[14, 62, 32, 32, 30], rows))]);
    b.apply("merge cells (vertical)", vec![Operation::EditOfficeObject { object_id: "tb1".into(), edit: OfficeEdit::Merge { row: 1, column: 0, row_span: 2, column_span: 1 } }]);
    b.apply("column widths", vec![Operation::SetTableDimensions { table_id: "tb1".into(), column_widths: [14, 58, 34, 34, 30].iter().map(|w| w * EMU_PER_MM).collect() }]);
    b.append("붙임", vec![FlowBlock::Paragraph(para("r3", "붙임  1. 사업별 세부 내역 1부.  2. 작성 요령 1부.  끝."))]);
    // A long table that runs over the page: Word's "repeat header row" has no operation; the product writes none.
    let mut rows = vec![vec![head_cell("번호", "#DEEAF6"), head_cell("기관명", "#DEEAF6"), head_cell("담당자", "#DEEAF6"), head_cell("연락처", "#DEEAF6")]];
    for i in 0..45 {
        rows.push(vec![cell(&format!("{}", i + 1)), cell(&format!("{}시청 정보통신과", ["서울", "부산", "대구", "인천", "광주"][i % 5])), cell(&format!("주무관 {}", ["김", "이", "박", "최"][i % 4])), cell(&format!("02-{:04}-{:04}", 2100 + i, 5000 + i * 3))]);
    }
    b.append("contact table", vec![FlowBlock::Table(table("tb2", &[16, 64, 40, 50], rows))]);
    b.finish("02_gongmun_tables", out);
}

fn images_captions(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "그림 보고서", None);
    let mut blocks = vec![FlowBlock::Paragraph(styled("h0", "Heading1", "1. 시스템 구성도"))];
    for i in 0..4 {
        blocks.push(FlowBlock::Paragraph(para(&format!("b{i}"), &body(i, 2))));
        blocks.push(b.picture(&format!("img{i}"), 320, 180 + i as u32 * 20, 120 + i as i64 * 10, 40 * i as u8, "center"));
        let mut caption = styled(&format!("c{i}"), "Caption", &format!("그림 {}. 시스템 구성 예시 (Figure {})", i + 1, i + 1));
        caption.format.align = "center".into();
        blocks.push(FlowBlock::Paragraph(caption));
    }
    b.append("figures", blocks);
    b.apply("resize picture", vec![Operation::SetGeometry { node_id: "img1".into(), bounds: Rect { x: 0, y: 0, width: 80 * EMU_PER_MM, height: 50 * EMU_PER_MM } }]);
    b.finish("03_images_captions", out);
}

fn header_footer(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "머리글 바닥글", None);
    b.expect.insert("header_text".into(), json!("사내 대외비"));
    b.expect.insert("footer_page_numbers".into(), json!(true));
    b.expect.insert("footer_fields".into(), json!(["PAGE", "NUMPAGES"]));
    let blocks = (0..30).map(|i| FlowBlock::Paragraph(para(&format!("b{i}"), &body(i, 3)))).collect();
    b.append("body", blocks);
    b.apply("header text", vec![Operation::SetStoryText { section: 0, kind: StoryKind::Default, part: StoryPart::Header, paragraph: 0, text: "사내 대외비".into(), unlink: false, fields: false }]);
    b.apply("footer page number", vec![Operation::SetStoryText { section: 0, kind: StoryKind::Default, part: StoryPart::Footer, paragraph: 0, text: "- {PAGE} / {NUMPAGES} -".into(), unlink: false, fields: true }]);
    b.finish("04_header_footer", out);
}

fn footnote(paragraph_id: &str, offset: u32, text: &str) -> Operation {
    Operation::InsertFootnote { paragraph_id: paragraph_id.into(), offset, text: text.into() }
}

/// The text before grapheme `offset` of `text` (the created bodies have one char per grapheme).
fn before(text: &str, offset: usize) -> String {
    text.chars().take(offset).collect()
}

/// Two notes, the later one first: the earlier note takes number 1 and the later one becomes 2 (record 262).
fn footnotes(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "각주", None);
    let blocks = (0..6).map(|i| FlowBlock::Paragraph(para(&format!("b{i}"), &body(i, 2)))).collect();
    b.append("body", blocks);
    let end = body(4, 2).chars().count();
    b.apply("footnote at the end of b4", vec![footnote("b4", end as u32, "두 번째 각주: 출처는 2026년 연차 보고서.")]);
    b.apply("footnote inside b1", vec![footnote("b1", 10, "첫 번째 각주입니다.")]);
    b.expect.insert("footnotes".into(), json!(2));
    b.expect.insert("footnote_list".into(), json!([
        {"text": "첫 번째 각주입니다.", "before": before(&body(1, 2), 10)},
        {"text": "두 번째 각주: 출처는 2026년 연차 보고서.", "before": body(4, 2)},
    ]));
    b.finish("05_footnotes", out);
}

/// Two endnotes, the later one first, a footnote between them and a next-page section break after b2: the endnotes take i and ii
/// in document order apart from the footnote's 1, and both Word and the product draw them at the end of the document, after the
/// last section's text (record 430).
fn endnotes(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "미주", None);
    let blocks = (0..6).map(|i| FlowBlock::Paragraph(para(&format!("b{i}"), &body(i, 2)))).collect();
    b.append("body", blocks);
    let end = body(4, 2).chars().count();
    b.apply("endnote at the end of b4", vec![endnote("b4", end as u32, "두 번째 미주: 출처는 2026년 연차 보고서.")]);
    b.apply("endnote inside b1", vec![endnote("b1", 10, "첫 번째 미주입니다.")]);
    b.apply("footnote inside b2", vec![footnote("b2", 6, "각주 하나.")]);
    let section = b.section(0);
    let index = b.doc().sections[0].blocks.iter().position(|block| matches!(block, FlowBlock::Paragraph(p) if p.id == "b3")).expect("b3") as u32;
    b.apply("section break before b3", vec![Operation::InsertSectionBreak { section_id: section, index }]);
    b.expect.insert("sections".into(), json!(2));
    b.expect.insert("endnotes".into(), json!(2));
    b.expect.insert("endnote_list".into(), json!([
        {"text": "첫 번째 미주입니다.", "before": before(&body(1, 2), 10)},
        {"text": "두 번째 미주: 출처는 2026년 연차 보고서.", "before": body(4, 2)},
    ]));
    b.expect.insert("footnotes".into(), json!(1));
    b.expect.insert("footnote_list".into(), json!([{"text": "각주 하나.", "before": before(&body(2, 2), 6)}]));
    b.finish("27_endnotes", out);
}

/// A document saved with one note and opened again: a note before it and one after it (record 262).
fn footnotes_added(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "각주 추가", None);
    let blocks = (0..4).map(|i| FlowBlock::Paragraph(para(&format!("b{i}"), &body(i, 2)))).collect();
    b.append("body", blocks);
    b.apply("footnote in b2", vec![footnote("b2", 5, "처음 있던 각주.")]);
    let bytes = product.save(&b.artifact, &b.assets).expect("save");
    b.artifact = product.open(&bytes, &b.assets).expect("reopen");
    let ids: Vec<String> = b.doc().sections[0].blocks.iter().filter_map(|block| match block { FlowBlock::Paragraph(p) => Some(p.id.clone()), _ => None }).collect();
    b.apply("footnote in b0", vec![footnote(&ids[0], 3, "앞에 넣은 각주.")]);
    b.apply("footnote in b3", vec![footnote(&ids[3], 7, "뒤에 넣은 각주.")]);
    b.expect.insert("footnotes".into(), json!(3));
    b.expect.insert("footnote_list".into(), json!([
        {"text": "앞에 넣은 각주.", "before": before(&body(0, 2), 3)},
        {"text": "처음 있던 각주.", "before": before(&body(2, 2), 5)},
        {"text": "뒤에 넣은 각주.", "before": before(&body(3, 2), 7)},
    ]));
    b.finish("16_footnotes_added", out);
}

fn landscape_sections(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "가로 페이지", None);
    b.expect.insert("sections".into(), json!(2));
    b.expect.insert("landscape".into(), json!([false, true]));
    b.expect.insert("section_headers".into(), json!(["가로 페이지 시험", "가로 페이지 시험"]));
    let blocks = (0..8).map(|i| FlowBlock::Paragraph(para(&format!("b{i}"), &body(i, 3)))).collect();
    b.append("portrait body", blocks);
    b.apply("header", vec![story(StoryPart::Header, "가로 페이지 시험", false)]);
    let section = b.section(0);
    let index = b.doc().sections[0].blocks.len() as u32 - 1;
    // Word's Insert > Breaks > Next Page before the blank last paragraph; the new section turns landscape.
    b.apply("section break", vec![Operation::InsertSectionBreak { section_id: section, index }]);
    let section = b.section(b.doc().sections.len() - 1);
    b.apply("landscape", vec![Operation::SetPageSetup { section_id: section, setup: PageSetup { size: Size { width: 297 * EMU_PER_MM, height: 210 * EMU_PER_MM }, margin_left: 25 * EMU_PER_MM, margin_right: 25 * EMU_PER_MM, margin_top: 20 * EMU_PER_MM, margin_bottom: 20 * EMU_PER_MM, ..PageSetup::default() } }]);
    let mut rows = vec![(0..8).map(|c| head_cell(&format!("{}월", c + 1), "#E2EFDA")).collect::<Vec<_>>()];
    for r in 0..6 {
        rows.push((0..8).map(|c| cell(&format!("{}", (r + 1) * 100 + c * 7))).collect());
    }
    b.append("wide table", vec![FlowBlock::Table(table("wide", &[30; 8], rows))]);
    b.finish("06_landscape_sections", out);
}

fn two_columns(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "2단", None);
    b.expect.insert("columns".into(), json!(2));
    let mut blocks = vec![FlowBlock::Paragraph(styled("h0", "Heading1", "뉴스레터 2026년 12월호"))];
    for i in 0..14 {
        blocks.push(FlowBlock::Paragraph(para(&format!("b{i}"), &body(i, 2))));
    }
    b.append("body", blocks);
    let section = b.section(0);
    let columns = Columns { count: 2, spacing: 10 * EMU_PER_MM, equal_width: true, widths: Vec::new(), spacings: Vec::new(), ..Default::default() };
    b.apply("two columns", vec![Operation::SetPageSetup { section_id: section, setup: PageSetup { columns, ..PageSetup::default() } }]);
    b.finish("07_two_columns", out);
}

fn styles_changed(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "스타일", None);
    b.apply("Normal", vec![Operation::SetNamedStyle { name: "Normal".into(), patch: StylePatch { font_size: Some(11 * EMU_PER_PT), font_family: Some("맑은 고딕".into()), ..Default::default() }, clear_overrides: false }]);
    b.apply("Heading 1", vec![Operation::SetNamedStyle { name: "heading 1".into(), patch: StylePatch { font_size: Some(18 * EMU_PER_PT), color: Some("#1F3864".into()), ..Default::default() }, clear_overrides: false }]);
    b.apply("Heading 2", vec![Operation::SetNamedStyle { name: "heading 2".into(), patch: StylePatch { color: Some("#2E74B5".into()), align: Some("left".into()), ..Default::default() }, clear_overrides: false }]);
    let mut blocks = Vec::new();
    for h in 0..3 {
        blocks.push(FlowBlock::Paragraph(styled(&format!("h{h}"), "Heading1", &format!("제{}장 개요", h + 1))));
        blocks.push(FlowBlock::Paragraph(styled(&format!("s{h}"), "Heading2", "목적 및 범위")));
        for k in 0..3 {
            blocks.push(FlowBlock::Paragraph(styled(&format!("n{h}{k}"), "Normal", &body(h + k, 2))));
        }
        blocks.push(FlowBlock::Paragraph(styled(&format!("q{h}"), "Quote", "“데이터는 새로운 석유가 아니라 새로운 토양이다.”")));
    }
    b.append("body", blocks);
    b.apply("Normal again", vec![Operation::SetNamedStyle { name: "Normal".into(), patch: StylePatch { font_size: Some(10 * EMU_PER_PT), ..Default::default() }, clear_overrides: false }]);
    b.finish("08_styles_changed", out);
}

fn page_breaks(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "쪽 나눔", None);
    let mut blocks = Vec::new();
    for i in 0..5 {
        let mut h = styled(&format!("h{i}"), "Heading1", &format!("{}장", i + 1));
        h.format.page_break_before = i > 0 && i % 2 == 0;
        blocks.push(FlowBlock::Paragraph(h));
        blocks.push(FlowBlock::Paragraph(para(&format!("b{i}"), &body(i, 2))));
    }
    // A form feed in a run is the product's page break run.
    blocks.push(FlowBlock::Paragraph(para("ff", "쪽 나눔 앞 문장.\u{000C}쪽 나눔 뒤 문장.")));
    blocks.push(FlowBlock::Paragraph(para("end", "마지막 문단.")));
    b.append("body", blocks);
    b.apply("break on", vec![Operation::SetParagraphFormat { paragraph_id: "h1".into(), format: ParagraphFormat { page_break_before: true, ..ParagraphFormat::default() } }]);
    b.finish("09_page_breaks", out);
}

fn long_doc(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "장문", None);
    for chapter in 0..10 {
        let mut blocks = vec![FlowBlock::Paragraph(styled(&format!("c{chapter}"), "Heading1", &format!("제{}장 {}", chapter + 1, ["총칙", "조직", "인사", "예산", "회계", "계약", "정보화", "보안", "감사", "부칙"][chapter])))];
        for s in 0..3 {
            blocks.push(FlowBlock::Paragraph(styled(&format!("c{chapter}s{s}"), "Heading2", &format!("{}.{} 세부 규정", chapter + 1, s + 1))));
            for k in 0..3 {
                blocks.push(FlowBlock::Paragraph(para(&format!("c{chapter}s{s}b{k}"), &body(chapter + s + k, 3))));
            }
            for k in 0..2 {
                blocks.push(FlowBlock::Paragraph(listed(&format!("c{chapter}s{s}l{k}"), TextListKind::Numbered, 0, ko(chapter + k))));
            }
        }
        if chapter % 3 == 1 {
            let mut rows = vec![vec![head_cell("항목", "#D9E2F3"), head_cell("기준", "#D9E2F3"), head_cell("비고", "#D9E2F3")]];
            for r in 0..6 {
                rows.push(vec![cell(&format!("항목 {}", r + 1)), cell(ko(r)), cell("-")]);
            }
            blocks.push(FlowBlock::Table(table(&format!("t{chapter}"), &[30, 110, 30], rows)));
        }
        b.append(&format!("chapter {}", chapter + 1), blocks);
    }
    b.finish("10_long_doc", out);
}

fn run_formatting(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "글자 서식", None);
    let mut mixed = para("m", "");
    mixed.runs = vec![
        run("기본 글자, "),
        TextRun { id: String::new(), text: "굵게".into(), style: Style { bold: true, ..Style::default() }, protected: false },
        run(", "),
        TextRun { id: String::new(), text: "기울임".into(), style: Style { italic: true, ..Style::default() }, protected: false },
        run(", "),
        TextRun { id: String::new(), text: "밑줄".into(), style: Style { underline: Some(true), ..Style::default() }, protected: false },
        run(", "),
        TextRun { id: String::new(), text: "취소선".into(), style: Style { strikethrough: Some(true), ..Style::default() }, protected: false },
        run(", E=mc"),
        TextRun { id: String::new(), text: "2".into(), style: Style { baseline: Some(TextBaseline::Superscript), ..Style::default() }, protected: false },
        run(", H"),
        TextRun { id: String::new(), text: "2".into(), style: Style { baseline: Some(TextBaseline::Subscript), ..Style::default() }, protected: false },
        run("O, "),
        TextRun { id: String::new(), text: "Times New Roman 14pt".into(), style: Style { font_family: "Times New Roman".into(), font_size: 14 * EMU_PER_PT, ..Style::default() }, protected: false },
        run(", "),
        TextRun { id: String::new(), text: "바탕체 빨강".into(), style: Style { font_family: "바탕".into(), color: "#FF0000".into(), ..Style::default() }, protected: false },
    ];
    let mut blocks = vec![FlowBlock::Paragraph(mixed)];
    for (i, align) in ["left", "center", "right", "justify"].iter().enumerate() {
        let mut p = para(&format!("a{i}"), &body(i, 2));
        p.format.align = (*align).into();
        blocks.push(FlowBlock::Paragraph(p));
    }
    let mut exact = para("exact", &body(4, 2));
    exact.format.line_spacing_percent = None;
    exact.format.line_spacing = 20 * EMU_PER_PT;
    exact.format.line_rule = Some(LineRule::Exact);
    let mut at_least = para("atleast", &body(5, 2));
    at_least.format.line_spacing_percent = None;
    at_least.format.line_spacing = 24 * EMU_PER_PT;
    at_least.format.line_rule = Some(LineRule::AtLeast);
    let mut indented = para("ind", &body(6, 2));
    indented.format.left_indent = 15 * EMU_PER_MM;
    indented.format.right_indent = 10 * EMU_PER_MM;
    indented.format.indent = 8 * EMU_PER_MM;
    let mut hanging = para("hang", &body(7, 2));
    hanging.format.left_indent = 12 * EMU_PER_MM;
    hanging.format.indent = -12 * EMU_PER_MM;
    blocks.extend([exact, at_least, indented, hanging].into_iter().map(FlowBlock::Paragraph));
    b.append("body", blocks);
    b.apply("range styles", vec![
        Operation::SetTextStyleRange { range: TextRange { paragraph_id: "a0".into(), start: 0, end: 6 }, patch: StylePatch { underline: Some(true), font_size: Some(16 * EMU_PER_PT), ..Default::default() } },
        Operation::SetTextStyleRange { range: TextRange { paragraph_id: "a3".into(), start: 3, end: 9 }, patch: StylePatch { strikethrough: Some(true), ..Default::default() } },
    ]);
    b.apply("paragraph format", vec![Operation::SetParagraphFormat { paragraph_id: "a1".into(), format: ParagraphFormat { align: "center".into(), space_before: 12 * EMU_PER_PT, space_after: 12 * EMU_PER_PT, line_spacing_percent: Some(200), ..ParagraphFormat::default() } }]);
    b.finish("11_run_formatting", out);
}

fn edit_ops(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "편집", None);
    let blocks = (0..10).map(|i| FlowBlock::Paragraph(para(&format!("b{i}"), &body(i, 2)))).collect();
    b.append("body", blocks);
    let rows = (0..4).map(|r| (0..3).map(|c| cell(&format!("R{r}C{c}"))).collect()).collect();
    b.append("table", vec![FlowBlock::Table(table("t", &[50, 50, 50], rows))]);
    b.apply("set text", vec![Operation::SetText { node_id: "b2".into(), text: "SetText로 바꾼 문단입니다.".into() }]);
    b.apply("replace middle", vec![Operation::ReplaceText { range: TextRange { paragraph_id: "b3".into(), start: 5, end: 15 }, text: "[교체됨]".into() }]);
    b.apply("remove paragraph", vec![Operation::RemoveNode { node_id: "b5".into() }]);
    let section = b.section(0);
    b.apply("insert at top", vec![Operation::InsertFlowBlock { section_id: section.clone(), index: 0, block: FlowBlock::Paragraph(styled("top", "Heading1", "맨 앞에 넣은 제목")) }]);
    b.apply("insert middle", vec![Operation::InsertFlowBlock { section_id: section, index: 4, block: FlowBlock::Paragraph(para("mid", "중간에 넣은 문단.")) }]);
    let cell_paragraph = match &b.doc().sections[0].blocks.iter().find_map(|x| match x { FlowBlock::Table(t) => Some(t.clone()), _ => None }).unwrap().rows[1][1].blocks[0] {
        FlowBlock::Paragraph(p) => p.id.clone(),
        _ => unreachable!(),
    };
    b.apply("cell text", vec![Operation::ReplaceText { range: TextRange { paragraph_id: cell_paragraph, start: 0, end: 4 }, text: "셀 내용 수정".into() }]);
    b.apply("update fields", vec![Operation::UpdateFields]);
    let blank = match b.doc().sections[0].blocks.last().unwrap() { FlowBlock::Paragraph(p) => p.id.clone(), _ => unreachable!() };
    b.apply("remove last blank paragraph", vec![Operation::RemoveNode { node_id: blank }]);
    b.finish("12_edit_ops", out);
}

fn lists_nested(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "목록", None);
    let mut blocks = vec![FlowBlock::Paragraph(styled("h0", "Heading1", "중첩 목록"))];
    for i in 0..4 {
        blocks.push(FlowBlock::Paragraph(listed(&format!("n{i}"), TextListKind::Numbered, 0, &format!("상위 항목 {}", i + 1))));
        for j in 0..2 {
            blocks.push(FlowBlock::Paragraph(listed(&format!("n{i}{j}"), TextListKind::Numbered, 1, &format!("하위 항목 {}-{}", i + 1, j + 1))));
            if j == 0 {
                blocks.push(FlowBlock::Paragraph(listed(&format!("n{i}{j}x"), TextListKind::Numbered, 2, "3수준 항목")));
            }
        }
    }
    blocks.push(FlowBlock::Paragraph(para("mid", "목록 사이의 본문 문단.")));
    for i in 0..3 {
        blocks.push(FlowBlock::Paragraph(listed(&format!("u{i}"), TextListKind::Bullet, 0, &format!("글머리 기호 {}", i + 1))));
        blocks.push(FlowBlock::Paragraph(listed(&format!("u{i}a"), TextListKind::Bullet, 1, "하위 글머리")));
    }
    let mut custom = listed("c0", TextListKind::Bullet, 0, "사용자 기호 ※");
    custom.format.list.as_mut().unwrap().marker = Some("※".into());
    blocks.push(FlowBlock::Paragraph(custom));
    let mut roman = listed("c1", TextListKind::Numbered, 0, "괄호 번호 목록");
    roman.format.list.as_mut().unwrap().marker = Some("(%1)".into());
    blocks.push(FlowBlock::Paragraph(roman));
    b.append("lists", blocks);
    b.apply("make list", vec![Operation::SetParagraphFormat { paragraph_id: "mid".into(), format: ParagraphFormat { list: Some(ParagraphList { kind: TextListKind::Bullet, level: 0, marker: None }), ..ParagraphFormat::default() } }]);
    b.finish("13_lists_nested", out);
}

fn nested_table(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "표 안의 표", None);
    let inner = table("inner", &[30, 30], (0..2).map(|r| (0..2).map(|c| cell(&format!("안{r}{c}"))).collect()).collect());
    let mut host = cell("바깥 셀");
    host.blocks.push(FlowBlock::Table(inner));
    let mut host2 = cell("표 다음 문단이 있는 셀");
    host2.blocks.insert(0, FlowBlock::Table(table("inner2", &[25, 25], vec![vec![cell("가"), cell("나")]])));
    let rows = vec![vec![cell("왼쪽"), host], vec![host2, cell("오른쪽")]];
    b.append("nested", vec![FlowBlock::Table(table("outer", &[60, 80], rows)), FlowBlock::Paragraph(para("after", "표 다음 문단."))]);
    let mut list_cell = cell("셀 안 목록");
    if let FlowBlock::Paragraph(p) = &mut list_cell.blocks[0] {
        p.format.list = Some(ParagraphList { kind: TextListKind::Bullet, level: 0, marker: None });
    }
    let mut picture_cell = cell("셀 안 그림");
    picture_cell.blocks.push(b.picture("cellimg", 200, 100, 40, 90, "center"));
    picture_cell.blocks.push(cell_para("그림 아래", "center"));
    b.append("cell content", vec![FlowBlock::Table(table("t2", &[70, 70], vec![vec![list_cell, picture_cell]]))]);
    b.finish("14_nested_table", out);
}

fn page_setup(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "용지", Some(Size { width: 216 * EMU_PER_MM, height: 279 * EMU_PER_MM }));
    let blocks = (0..12).map(|i| FlowBlock::Paragraph(para(&format!("b{i}"), &body(i, 3)))).collect();
    b.append("body", blocks);
    let section = b.section(0);
    b.apply("B5 narrow margins", vec![Operation::SetPageSetup { section_id: section, setup: PageSetup { size: Size { width: 182 * EMU_PER_MM, height: 257 * EMU_PER_MM }, margin_left: 15 * EMU_PER_MM, margin_right: 15 * EMU_PER_MM, margin_top: 30 * EMU_PER_MM, margin_bottom: 25 * EMU_PER_MM, ..PageSetup::default() } }]);
    b.finish("15_page_setup", out);
}

/// Word's Home > 텍스트 강조 색 (then 색 없음 on another range), the style gallery on a title and two headings (one with direct
/// indents, which the style takes away), and Review > 변경 내용 추적 on with one tracked insertion (records 323–325).
fn review_tools(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "검토 도구", None);
    let mut blocks = vec![
        FlowBlock::Paragraph(para("t", "2026년 하반기 사업 보고서")),
        FlowBlock::Paragraph(para("h1", "1. 사업 개요")),
    ];
    blocks.extend((0..3).map(|i| FlowBlock::Paragraph(para(&format!("b{i}"), ko(i)))));
    blocks.push(FlowBlock::Paragraph(para("h2", "1.1 추진 경과")));
    blocks.extend((3..6).map(|i| FlowBlock::Paragraph(para(&format!("b{i}"), ko(i)))));
    b.append("body", blocks);
    let yellow = |paragraph: &str, end: u32| Operation::SetTextStyleRange {
        range: TextRange { paragraph_id: paragraph.into(), start: 0, end },
        patch: StylePatch { fill: Some("#FFFF00".into()), ..Default::default() },
    };
    b.apply("highlight", vec![yellow("b0", 6), yellow("b1", 6)]);
    b.apply("highlight none", vec![Operation::SetTextStyleRange {
        range: TextRange { paragraph_id: "b1".into(), start: 0, end: 6 },
        patch: StylePatch { clear: [designllm_contracts::StyleField::Fill].into_iter().collect(), ..Default::default() },
    }]);
    b.apply("direct indent", vec![Operation::SetParagraphFormat { paragraph_id: "h1".into(), format: ParagraphFormat { left_indent: 20 * EMU_PER_MM, ..body_format() } }]);
    b.apply("styles", vec![
        Operation::SetParagraphStyle { paragraph_id: "t".into(), style: "Title".into() },
        Operation::SetParagraphStyle { paragraph_id: "h1".into(), style: "heading 1".into() },
        Operation::SetParagraphStyle { paragraph_id: "h2".into(), style: "heading 2".into() },
    ]);
    b.apply("track changes on", vec![Operation::SetTrackChanges { on: true }]);
    b.apply("tracked insertion", vec![Operation::ReplaceText { range: TextRange { paragraph_id: "b2".into(), start: 0, end: 0 }, text: "(추가) ".into() }]);
    b.expect.insert("highlights".into(), json!([[before(ko(0), 6), 7], [before(ko(1), 6), 0]]));
    // Word's built-in style numbers: -63 Title, -2 Heading 1, -3 Heading 2, -1 Normal.
    b.expect.insert("paragraph_styles".into(), json!([["2026년 하반기", -63], ["1. 사업 개요", -2], ["1.1 추진 경과", -3], [before(ko(3), 8), -1]]));
    b.expect.insert("left_indents".into(), json!([["1. 사업 개요", 0.0]]));
    b.expect.insert("track_revisions".into(), json!(true));
    b.expect.insert("revisions".into(), json!(1));
    b.finish("17_review_tools", out);
}

/// Word's Heading N styles on the paragraphs named.
fn headings(levels: &[(&str, u32)]) -> Vec<Operation> {
    levels.iter().map(|(id, level)| Operation::SetParagraphStyle { paragraph_id: (*id).into(), style: format!("heading {level}") }).collect()
}

/// Review > 새 메모 on two ranges and 삭제 on the first, then References > 목차 at the start of a document with headings of three
/// levels (records 343–345).
fn review_references(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "메모와 목차", None);
    let mut blocks = vec![FlowBlock::Paragraph(para("h1", "1. 사업 개요"))];
    blocks.extend((0..2).map(|i| FlowBlock::Paragraph(para(&format!("b{i}"), ko(i)))));
    blocks.push(FlowBlock::Paragraph(para("h2", "1.1 추진 경과")));
    blocks.extend((2..4).map(|i| FlowBlock::Paragraph(para(&format!("b{i}"), ko(i)))));
    blocks.push(FlowBlock::Paragraph(para("h3", "1.1.1 세부 일정")));
    blocks.push(FlowBlock::Paragraph(para("h4", "2. 향후 계획")));
    blocks.extend((4..6).map(|i| FlowBlock::Paragraph(para(&format!("b{i}"), ko(i)))));
    b.append("body", blocks);
    b.apply("headings", headings(&[("h1", 1), ("h2", 2), ("h3", 3), ("h4", 1)]));
    let comment = |paragraph: &str, start: u32, end: u32, text: &str| Operation::InsertComment {
        range: TextRange { paragraph_id: paragraph.into(), start, end },
        text: text.into(),
        author: Some("검토자".into()),
        initials: None,
    };
    b.apply("comment 1", vec![comment("b0", 0, 7, "지울 메모")]);
    b.apply("comment 2", vec![comment("b2", 3, 10, "일정 근거를 붙여 주세요.\n둘째 줄")]);
    let first = b.artifact.native.as_ref().and_then(|n| n.preserved.get(designllm_contracts::DOCX_COMMENTS_KEY)).and_then(|c| c[0]["id"].as_str().map(str::to_string));
    b.apply("delete comment 1", vec![Operation::RemoveComment { comment_id: first.unwrap_or_default() }]);
    let section = b.section(0);
    b.apply("table of contents", vec![Operation::InsertTableOfContents { section_id: section, index: 0 }]);
    b.expect.insert("comments".into(), json!([{"author": "검토자", "initials": "검", "text": "일정 근거를 붙여 주세요.\r둘째 줄", "scope": before(&ko(2).chars().skip(3).collect::<String>(), 7)}]));
    b.expect.insert("toc".into(), json!({"code": "TOC \\o \"1-3\" \\h \\z \\u", "entries": ["1. 사업 개요", "1.1 추진 경과", "1.1.1 세부 일정", "2. 향후 계획"]}));
    b.finish("18_review_references", out);
}

/// References > 목차 in a document without headings: Word's "no entries" text as the field's result (record 345).
fn toc_without_headings(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "제목 없는 목차", None);
    b.append("body", (0..3).map(|i| FlowBlock::Paragraph(para(&format!("b{i}"), ko(i)))).collect());
    let section = b.section(0);
    b.apply("table of contents", vec![Operation::InsertTableOfContents { section_id: section, index: 0 }]);
    b.expect.insert("toc".into(), json!({"code": "TOC \\o \"1-3\" \\h \\z \\u", "entries": ["목차 항목을 찾을 수 없습니다."]}));
    b.finish("19_toc_without_headings", out);
}

/// Home > 테두리 (아래쪽, 바깥쪽 on two paragraphs, 테두리 없음, a box on characters), Home > 음영 on a paragraph and on characters,
/// and Insert > 링크 on two ranges, one with a ScreenTip (records 358–360).
fn borders_links(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "테두리 음영 링크", None);
    let mut blocks = vec![FlowBlock::Paragraph(para("h", "1. 사업 개요"))];
    blocks.extend((0..5).map(|i| FlowBlock::Paragraph(para(&format!("b{i}"), ko(i)))));
    blocks.push(FlowBlock::Paragraph(para("l", "자세한 내용은 누리집과 안내 문서를 참고하십시오.")));
    b.append("body", blocks);
    let paragraphs = |ids: &[&str]| ids.iter().map(|id| (*id).to_string()).collect::<Vec<_>>();
    let borders = |ids: &[&str], sides: &[BorderSide], mode: BorderMode| Operation::SetBordersShading {
        paragraph_ids: paragraphs(ids), range: None, borders: Some(sides.to_vec()), border_mode: mode, shading: None,
    };
    b.apply("bottom border", vec![borders(&["h"], &[BorderSide::Bottom], BorderMode::Toggle)]);
    b.apply("outside borders", vec![borders(&["b0", "b1"], &[BorderSide::Top, BorderSide::Left, BorderSide::Bottom, BorderSide::Right], BorderMode::Toggle)]);
    b.apply("box then none", vec![borders(&["b4"], &[BorderSide::Top, BorderSide::Bottom], BorderMode::Add)]);
    b.apply("no border", vec![borders(&["b4"], &[], BorderMode::Replace)]);
    b.apply("paragraph shading", vec![Operation::SetBordersShading { paragraph_ids: paragraphs(&["b2"]), range: None, borders: None, border_mode: BorderMode::Add, shading: Some("#FFFF00".into()) }]);
    let chars = |paragraph: &str, start: u32, end: u32| Some(TextRange { paragraph_id: paragraph.into(), start, end });
    b.apply("text shading", vec![Operation::SetBordersShading { paragraph_ids: Vec::new(), range: chars("b3", 0, 6), borders: None, border_mode: BorderMode::Add, shading: Some("#D9D9D9".into()) }]);
    b.apply("text box", vec![Operation::SetBordersShading { paragraph_ids: Vec::new(), range: chars("b3", 7, 13), borders: Some(vec![BorderSide::Bottom]), border_mode: BorderMode::Add, shading: None }]);
    let link = |start: u32, end: u32, url: &str, tooltip: Option<&str>| Operation::InsertHyperlink {
        range: TextRange { paragraph_id: "l".into(), start, end }, url: url.into(), tooltip: tooltip.map(str::to_string),
    };
    b.apply("link", vec![link(8, 11, "https://www.example.com/", None)]);
    b.apply("link with tip", vec![link(13, 18, "https://www.example.com/guide?id=1&lang=ko", Some("안내 문서"))]);
    // A later model edit keeps what the edits wrote.
    b.apply("centre heading", vec![Operation::SetParagraphFormat { paragraph_id: "h".into(), format: ParagraphFormat { align: "center".into(), ..body_format() } }]);
    b.expect.insert("paragraph_borders".into(), json!([
        ["1. 사업 개요", ["bottom"]], [before(ko(0), 8), ["top", "left", "bottom", "right"]], [before(ko(1), 8), ["top", "left", "bottom", "right"]], [before(ko(4), 8), []],
    ]));
    // Word's colours as BGR integers: yellow 0x00FFFF, 25% gray 0xD9D9D9.
    b.expect.insert("paragraph_shading".into(), json!([[before(ko(2), 8), 0x00FFFF], [before(ko(0), 8), -16777216]]));
    b.expect.insert("text_shading".into(), json!([[before(ko(3), 6), 0xD9D9D9]]));
    b.expect.insert("text_borders".into(), json!([[ko(3).chars().skip(7).take(6).collect::<String>(), true]]));
    b.expect.insert("hyperlinks".into(), json!([["누리집", "https://www.example.com/", ""], ["안내 문서", "https://www.example.com/guide?id=1&lang=ko", "안내 문서"]]));
    b.finish("20_borders_links", out);
}

/// The word around `at` (letters and digits), as the desktop's caret target takes it.
fn word_around(paragraph: &Paragraph, at: u32) -> Option<(u32, u32)> {
    let chars: Vec<char> = paragraph.runs.iter().flat_map(|run| run.text.chars()).collect();
    let is_word = |i: usize| chars.get(i).is_some_and(|c| !c.is_whitespace());
    let at = at as usize;
    let seed = if is_word(at.wrapping_sub(1)) { at - 1 } else if is_word(at) { at } else { return None };
    let start = (0..=seed).rev().take_while(|&i| is_word(i)).last()?;
    let end = (seed..chars.len()).take_while(|&i| is_word(i)).last()? + 1;
    Some((start as u32, end as u32))
}

/// Home > 서식 복사: the source paragraphs carry a style, direct paragraph formatting, a list and direct character formatting;
/// each target (`t*`) is painted with `designllm_flow::painter` as the desktop's button paints, and its twin (`r*`) is left
/// for Word's own painter in the check, which compares the two (record 363).
fn format_painter(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "서식 복사", None);
    let target = "대상 하나 둘 셋";
    let mut blocks = vec![
        FlowBlock::Paragraph(para("s", "원본 굵은 글자 문단")),
        FlowBlock::Paragraph(para("l", "목록 항목 문단")),
        FlowBlock::Paragraph(para("p", "보통 문단 글자")),
    ];
    for i in 1..=4 {
        blocks.push(FlowBlock::Paragraph(para(&format!("t{i}"), &format!("{i}{target}"))));
        blocks.push(FlowBlock::Paragraph(para(&format!("r{i}"), &format!("{}{target}", char::from(b'@' + i as u8)))));
    }
    b.append("body", blocks);
    let range = |paragraph: &str, start: u32, end: u32| TextRange { paragraph_id: paragraph.into(), start, end };
    b.apply("source", vec![
        Operation::SetParagraphStyle { paragraph_id: "s".into(), style: "heading 2".into() },
        Operation::SetParagraphFormat { paragraph_id: "s".into(), format: ParagraphFormat { align: "center".into(), space_after: 18 * EMU_PER_PT, left_indent: 36 * EMU_PER_PT, ..body_format() } },
        Operation::SetTextStyleRange { range: range("s", 3, 5), patch: StylePatch { bold: Some(true), italic: Some(true), color: Some("#FF0000".into()), font_size: Some(16 * EMU_PER_PT), font_family: Some("Arial".into()), fill: Some("#00FF00".into()), ..Default::default() } },
        Operation::SetParagraphFormat { paragraph_id: "l".into(), format: ParagraphFormat { list: Some(ParagraphList { kind: TextListKind::Bullet, level: 0, marker: None }), space_before: 6 * EMU_PER_PT, ..body_format() } },
    ]);
    // The targets start with direct formatting of their own, which a plain source takes away.
    let own = |id: &str| vec![
        Operation::SetParagraphFormat { paragraph_id: id.into(), format: ParagraphFormat { align: "right".into(), ..body_format() } },
        Operation::SetTextStyleRange { range: range(id, 4, 6), patch: StylePatch { underline: Some(true), ..Default::default() } },
    ];
    b.apply("target formatting", ["t4", "r4"].iter().flat_map(|id| own(id)).collect());
    // (source, target) as the check repeats them with Word's painter: a caret in 굵은 on a caret in 하나; the characters 굵은 on
    // 하나; the whole list paragraph on the whole target; a caret in the plain paragraph on the whole formatted target.
    let cases = [(range("s", 4, 4), range("t1", 5, 5)), (range("s", 3, 5), range("t2", 4, 6)), (range("l", 0, 8), range("t3", 0, 10)), (range("p", 1, 1), range("t4", 0, 10))];
    for (source, target) in &cases {
        let paint = flow::painter::copy_paint(b.doc(), source).expect("the source is in the document");
        let operations = flow::painter::paint_operations(b.doc(), &paint, target, word_around).expect("the target is in the document");
        b.apply(&format!("paint {}", target.paragraph_id), operations);
    }
    let text_of = |id: &str| flow::find_paragraph(b.doc(), id).map(|p| p.runs.iter().map(|r| r.text.as_str()).collect::<String>()).unwrap_or_default();
    let painter: Vec<Value> = cases
        .iter()
        .enumerate()
        .map(|(i, (source, target))| {
            let twin = format!("r{}", i + 1);
            json!({"source": [text_of(&source.paragraph_id), source.start, source.end], "product": [text_of(&target.paragraph_id), target.start, target.end], "word": [text_of(&twin), target.start, target.end], "word_chars": [4, 6]})
        })
        .collect();
    b.expect.insert("painter".into(), json!(painter));
    b.finish("21_format_painter", out);
}

/// Two numbered lists read from a Word file (the document is saved and opened again, so neither is a list DesignLLMTool
/// made), each followed by a plain paragraph: `1…` is painted from the first list's second item with
/// `designllm_flow::painter`, and `2…` is left for Word's painter from the second list's second item. Then a third plain
/// paragraph is numbered as the ribbon's 번호 매기기 numbers it (record 365).
fn painted_list_doc(product: &Product) -> Builder<'_> {
    let mut b = Builder::new(product, "목록 서식 복사", None);
    let numbered = |marker: &str| ParagraphFormat { list: Some(ParagraphList { kind: TextListKind::Numbered, level: 0, marker: Some(marker.into()) }), ..body_format() };
    let mut blocks = Vec::new();
    for (list, marker, target) in [("가", "%1.", "1대상 문단"), ("나", "%1)", "2대상 문단")] {
        for item in ["하나", "둘"] {
            let mut p = para(&format!("{list}{item}"), &format!("{list} 목록 {item}"));
            p.format = numbered(marker);
            blocks.push(FlowBlock::Paragraph(p));
        }
        blocks.push(FlowBlock::Paragraph(para(target, target)));
    }
    blocks.push(FlowBlock::Paragraph(para("ribbon", "3리본 번호")));
    assert!(b.append("body", blocks), "{:?}", b.steps);
    let bytes = b.product.save(&b.artifact, &b.assets).unwrap();
    b.artifact = b.product.open(&bytes, &b.assets).unwrap();
    let id = |b: &Builder<'_>, text: &str| {
        b.doc().sections.iter().flat_map(|s| &s.blocks).find_map(|block| match block {
            FlowBlock::Paragraph(p) if p.runs.iter().map(|r| r.text.as_str()).collect::<String>() == text => Some(p.id.clone()),
            _ => None,
        }).unwrap_or_else(|| panic!("{text} is not in the document"))
    };
    let (source, target) = (id(&b, "가 목록 둘"), id(&b, "1대상 문단"));
    let paint = flow::painter::copy_paint(b.doc(), &TextRange { paragraph_id: source.clone(), start: 0, end: 6 }).expect("the source");
    let operations = flow::painter::paint_operations(b.doc(), &paint, &TextRange { paragraph_id: target, start: 0, end: 6 }, word_around).expect("the target");
    assert!(operations.iter().any(|op| matches!(op, Operation::JoinList { list_of, .. } if *list_of == source)), "{operations:?}");
    assert!(b.apply("paint 1대상", operations), "{:?}", b.steps);
    let ribbon = id(&b, "3리본 번호");
    assert!(b.apply("ribbon numbering", vec![Operation::SetParagraphFormat { paragraph_id: ribbon, format: numbered("%1.") }]), "{:?}", b.steps);
    b.expect.insert("painter".into(), json!([{
        "source": ["가 목록 둘", 0, 6], "word_source": ["나 목록 둘", 0, 6], "product": ["1대상 문단", 0, 6], "word": ["2대상 문단", 0, 6],
        "word_chars": [0, 1], "lists": true,
    }]));
    b
}

fn painted_list(product: &Product, out: &std::path::Path) {
    painted_list_doc(product).finish("23_painted_list", out);
}

/// 서식 복사 from an item of a list read from a file: the painted paragraph takes the source's `w:numId` and level, so it
/// numbers on as in Word; the ribbon's numbering on a plain paragraph still starts a list of its own (record 365).
#[test]
fn created_painted_file_list_joins_the_source_list() {
    let product = Product::new();
    let b = painted_list_doc(&product);
    let (xml, reopened) = saved_document_xml(&b);
    let num_id = |text: &str| {
        let p = paragraph_xml(&xml, text);
        let at = p.find("<w:numId w:val=\"").unwrap_or_else(|| panic!("no list in {p}"));
        p[at + 16..].split('"').next().unwrap().to_string()
    };
    assert_eq!(num_id("1대상 문단"), num_id("가 목록 둘"), "the painted paragraph joins the source's list");
    assert!(paragraph_xml(&xml, "1대상 문단").contains(r#"<w:ilvl w:val="0"/>"#));
    assert_ne!(num_id("3리본 번호"), num_id("가 목록 둘"), "the ribbon's numbering is unchanged: a list of its own");
    assert_ne!(num_id("나 목록 둘"), num_id("가 목록 둘"));
    let lists = |doc: &FlowDocument| -> Vec<Option<ParagraphList>> {
        doc.sections.iter().flat_map(|s| &s.blocks).filter_map(|block| match block {
            FlowBlock::Paragraph(p) => Some(p.format.list.clone()),
            _ => None,
        }).collect()
    };
    assert_eq!(lists(&reopened), lists(b.doc()), "the model reads back as written");
}

/// Home > 번호 매기기 on a plain paragraph (record 366): right after an item of the same list kind it joins that list; after a
/// plain paragraph it starts a list of its own. `reopen` saves and opens the document first, so the lists are read from a
/// file. Product paragraphs start with a digit; each twin (`A…`) is left for Word's button in the check.
fn list_buttons_doc(product: &Product, reopen: bool) -> Builder<'_> {
    let mut b = Builder::new(product, "번호 매기기", None);
    let numbered = ParagraphFormat { list: Some(ParagraphList { kind: TextListKind::Numbered, level: 0, marker: None }), ..body_format() };
    let mut blocks = Vec::new();
    for (list, next, gap, later) in [("가", "1다음 문단", "1사이 문단", "1떨어진 문단"), ("나", "A다음 문단", "A사이 문단", "A떨어진 문단")] {
        for item in ["하나", "둘"] {
            blocks.push(FlowBlock::Paragraph(para(&format!("{list}{item}"), &format!("{list} 목록 {item}"))));
        }
        for text in [next, gap, later] {
            blocks.push(FlowBlock::Paragraph(para(text, text)));
        }
    }
    assert!(b.append("body", blocks), "{:?}", b.steps);
    // Numbered one by one as the button numbers them, so 나 (after a plain paragraph) is a list apart from 가.
    let items = ["가하나", "가둘", "나하나", "나둘"].map(|id| Operation::SetParagraphFormat { paragraph_id: id.into(), format: numbered.clone() });
    assert!(b.apply("lists", items.to_vec()), "{:?}", b.steps);
    if reopen {
        let bytes = b.product.save(&b.artifact, &b.assets).unwrap();
        b.artifact = b.product.open(&bytes, &b.assets).unwrap();
    }
    for text in ["1다음 문단", "1떨어진 문단"] {
        let id = b.doc().sections.iter().flat_map(|s| &s.blocks).find_map(|block| match block {
            FlowBlock::Paragraph(p) if p.runs.iter().map(|r| r.text.as_str()).collect::<String>() == text => Some(p.id.clone()),
            _ => None,
        }).expect("the paragraph");
        assert!(b.apply(&format!("번호 매기기 {text}"), vec![Operation::SetParagraphFormat { paragraph_id: id, format: numbered.clone() }]), "{:?}", b.steps);
    }
    b.expect.insert("list_buttons".into(), json!([["1다음 문단", "A다음 문단", "Numbering"], ["1떨어진 문단", "A떨어진 문단", "Numbering"]]));
    b
}

fn list_buttons(product: &Product, out: &std::path::Path) {
    list_buttons_doc(product, true).finish("24_list_buttons", out);
}

/// 번호 매기기 joins the list just above, whether DesignLLMTool made it or it was read from a file, and starts a list of its
/// own after a plain paragraph (record 366).
#[test]
fn created_numbering_button_joins_the_list_just_above() {
    let product = Product::new();
    for reopen in [false, true] {
        let b = list_buttons_doc(&product, reopen);
        let (xml, reopened) = saved_document_xml(&b);
        let num_id = |text: &str| {
            let p = paragraph_xml(&xml, text);
            let at = p.find("<w:numId w:val=\"").unwrap_or_else(|| panic!("no list in {p}"));
            p[at + 16..].split('"').next().unwrap().to_string()
        };
        assert_eq!(num_id("1다음 문단"), num_id("가 목록 둘"), "reopen {reopen}: right after the list it joins it");
        assert_ne!(num_id("1떨어진 문단"), num_id("가 목록 둘"), "reopen {reopen}: after a plain paragraph it starts a list");
        assert_ne!(num_id("1떨어진 문단"), num_id("나 목록 둘"), "reopen {reopen}");
        assert_eq!(reopened.sections[0].blocks.len(), b.doc().sections[0].blocks.len());
    }
}

/// Home > 다단계 목록 (record 367): for each gallery entry 1 to 4, three product paragraphs (`{entry}…`) take the entry at
/// level 0 in one change; the document is saved and opened again, so the list is read from a file; then 목록 수준 변경 moves
/// the second to level 1 and the third to level 2. Their twins (`A…` to `D…`) are left for Word's gallery in the check.
fn multilevel_doc(product: &Product) -> Builder<'_> {
    let mut b = Builder::new(product, "다단계 목록", None);
    let text = |head: String, i: usize| format!("{head}{} 다단계 항목", ["가", "나", "다"][i]);
    let mut blocks = Vec::new();
    for entry in 1..=4u8 {
        for i in 0..3 {
            blocks.push(FlowBlock::Paragraph(para(&format!("m{entry}{i}"), &text(entry.to_string(), i))));
        }
        for i in 0..3 {
            blocks.push(FlowBlock::Paragraph(para(&format!("w{entry}{i}"), &text(char::from(b'@' + entry).to_string(), i))));
        }
    }
    assert!(b.append("body", blocks), "{:?}", b.steps);
    for entry in 1..=4u8 {
        let ops = (0..3).map(|i| Operation::ApplyListTemplate { paragraph_id: format!("m{entry}{i}"), template: Some(entry), level: 0 }).collect();
        assert!(b.apply(&format!("gallery {entry}"), ops), "{:?}", b.steps);
    }
    let bytes = b.product.save(&b.artifact, &b.assets).unwrap();
    b.artifact = b.product.open(&bytes, &b.assets).unwrap();
    let mut cases = Vec::new();
    for entry in 1..=4u8 {
        for (i, level) in [(1, 1u8), (2, 2)] {
            let wanted = text(entry.to_string(), i);
            let id = b.doc().sections.iter().flat_map(|s| &s.blocks).find_map(|block| match block {
                FlowBlock::Paragraph(p) if p.runs.iter().map(|r| r.text.as_str()).collect::<String>() == wanted => Some(p.id.clone()),
                _ => None,
            }).expect("the paragraph");
            assert!(b.apply(&format!("level {wanted}"), vec![Operation::ApplyListTemplate { paragraph_id: id, template: None, level }]), "{:?}", b.steps);
        }
        let product: Vec<String> = (0..3).map(|i| text(entry.to_string(), i)).collect();
        let word: Vec<String> = (0..3).map(|i| text(char::from(b'@' + entry).to_string(), i)).collect();
        cases.push(json!({"entry": entry, "product": product, "word": word, "levels": [0, 1, 2]}));
    }
    b.expect.insert("multilevel".into(), json!(cases));
    b
}

fn multilevel(product: &Product, out: &std::path::Path) {
    multilevel_doc(product).finish("25_multilevel", out);
}

/// 다단계 목록 writes Word's definition of the entry as a new list; the three items share one `w:numId`, and 목록 수준 변경 on
/// the list read back from the file keeps it and changes only `w:ilvl`; the model reads back as written (record 367).
#[test]
fn created_multilevel_list_keeps_its_list_across_levels() {
    let product = Product::new();
    let b = multilevel_doc(&product);
    let (xml, reopened) = saved_document_xml(&b);
    let num = |text: &str| {
        let p = paragraph_xml(&xml, text);
        let level = p.find("<w:ilvl w:val=\"").map(|at| p[at + 15..].split('"').next().unwrap().to_string());
        let at = p.find("<w:numId w:val=\"").unwrap_or_else(|| panic!("no list in {p}"));
        (p[at + 16..].split('"').next().unwrap().to_string(), level)
    };
    for entry in 1..=4 {
        let items: Vec<_> = ["가", "나", "다"].iter().map(|n| num(&format!("{entry}{n} 다단계 항목"))).collect();
        assert!(items.iter().all(|(id, _)| *id == items[0].0), "entry {entry}: one list {items:?}");
        let levels: Vec<_> = items.iter().map(|(_, level)| level.clone().unwrap_or_default()).collect();
        assert_eq!(levels, ["0", "1", "2"], "entry {entry}");
        assert!(!paragraph_xml(&xml, &format!("{entry}나 다단계 항목")).contains("<w:ind "), "the level's indents apply");
    }
    assert_ne!(num("1가 다단계 항목").0, num("2가 다단계 항목").0, "each entry is a list of its own");
    let lists = |doc: &FlowDocument| -> Vec<(Option<ParagraphList>, i64, i64)> {
        doc.sections.iter().flat_map(|s| &s.blocks).filter_map(|block| match block {
            FlowBlock::Paragraph(p) => Some((p.format.list.clone(), p.format.left_indent, p.format.indent)),
            _ => None,
        }).collect()
    };
    assert_eq!(lists(&reopened), lists(b.doc()), "the model reads back as written");
}

/// The 들여쓰기 늘림/줄임 sequences of `list_indent_doc`: the gallery entry of the list and the (item, step) pairs in order.
const LIST_INDENT: [(u8, &[(usize, i8)]); 4] = [
    (2, &[(0, 1), (0, 1), (1, 1)]),
    (4, &[(0, 1), (2, 1), (0, -1)]),
    (2, &[(1, 1), (2, 1), (2, 1), (1, -1), (0, -1)]),
    (2, &[(1, 1), (0, 1), (2, 1), (0, -1)]),
];

/// Home > 들여쓰기 늘림/줄임 on list items (record 368): three lists of three items (`{n}…`) from 다단계 목록 entries, saved
/// and opened again so the lists are read from a file, then each sequence of `LIST_INDENT` as one change per press. Their twins
/// (`A…` to `D…`) are left for Word's buttons in the check.
fn list_indent_doc(product: &Product) -> Builder<'_> {
    let mut b = Builder::new(product, "들여쓰기", None);
    let text = |head: String, i: usize| format!("{head}{} 들여쓰기 항목", ["가", "나", "다"][i]);
    let mut blocks = Vec::new();
    for n in 1..=LIST_INDENT.len() {
        for (head, id) in [(n.to_string(), "i"), (char::from(b'@' + n as u8).to_string(), "t")] {
            for i in 0..3 {
                blocks.push(FlowBlock::Paragraph(para(&format!("{id}{n}{i}"), &text(head.clone(), i))));
            }
        }
    }
    assert!(b.append("body", blocks), "{:?}", b.steps);
    for (n, (entry, _)) in LIST_INDENT.iter().enumerate() {
        let ops = (0..3).map(|i| Operation::ApplyListTemplate { paragraph_id: format!("i{}{i}", n + 1), template: Some(*entry), level: 0 }).collect();
        assert!(b.apply(&format!("list {}", n + 1), ops), "{:?}", b.steps);
    }
    let bytes = b.product.save(&b.artifact, &b.assets).unwrap();
    b.artifact = b.product.open(&bytes, &b.assets).unwrap();
    let mut cases = Vec::new();
    for (n, (entry, steps)) in LIST_INDENT.iter().enumerate() {
        let head = (n + 1).to_string();
        for (item, step) in steps.iter() {
            let wanted = text(head.clone(), *item);
            let id = b.doc().sections.iter().flat_map(|s| &s.blocks).find_map(|block| match block {
                FlowBlock::Paragraph(p) if p.runs.iter().map(|r| r.text.as_str()).collect::<String>() == wanted => Some(p.id.clone()),
                _ => None,
            }).expect("the paragraph");
            assert!(b.apply(&format!("indent {wanted} {step}"), vec![Operation::ListIndent { paragraph_id: id, step: *step, selection: Vec::new() }]), "{:?}", b.steps);
        }
        let product: Vec<String> = (0..3).map(|i| text(head.clone(), i)).collect();
        let word: Vec<String> = (0..3).map(|i| text(char::from(b'A' + n as u8).to_string(), i)).collect();
        cases.push(json!({"entry": entry, "product": product, "word": word, "steps": steps}));
    }
    b.expect.insert("list_indent".into(), json!(cases));
    b
}

fn list_indent(product: &Product, out: &std::path::Path) {
    list_indent_doc(product).finish("26_list_indent", out);
}

/// 들여쓰기 늘림 on a list's first item moves every item of the list, its number by the hanging indent up to the next tab stop;
/// on a later item it moves a level and keeps the list's shift; a decrease stops at the margin; the model reads back as
/// written (record 368).
#[test]
fn created_list_indent_moves_levels_and_lists_as_word() {
    let product = Product::new();
    let b = list_indent_doc(&product);
    let (xml, reopened) = saved_document_xml(&b);
    let level = |text: &str| {
        let p = paragraph_xml(&xml, text);
        p.find("<w:ilvl w:val=\"").map(|at| p[at + 15..].split('"').next().unwrap().to_string()).unwrap_or_default()
    };
    let left = |text: &str| {
        b.doc().sections.iter().flat_map(|s| &s.blocks).find_map(|block| match block {
            FlowBlock::Paragraph(p) if p.runs.iter().map(|r| r.text.as_str()).collect::<String>() == text => Some(p.format.left_indent),
            _ => None,
        }).expect("the paragraph")
    };
    let pt = designllm_contracts::EMU_PER_PT;
    // List 1 (entry 2: level 0 at 21.25 pt, hanging 21.25 pt; tab stops every 36 pt) moved twice, its number from the margin
    // to 21.25 pt (one hanging indent) and then to 36 pt (the tab stop comes first); then its second item a level down.
    assert_eq!([level("1가 들여쓰기 항목"), level("1나 들여쓰기 항목"), level("1다 들여쓰기 항목")], ["0", "1", "0"]);
    assert_eq!(left("1가 들여쓰기 항목") - left("3가 들여쓰기 항목"), 36 * pt, "the number goes to the tab stop");
    assert_eq!(left("1나 들여쓰기 항목") - left("1가 들여쓰기 항목"), (567 - 425) * pt / 20, "the moved item keeps the list's shift");
    // List 3: no shift, back to its levels; the first item's decrease stops at the margin.
    assert_eq!([level("3가 들여쓰기 항목"), level("3나 들여쓰기 항목"), level("3다 들여쓰기 항목")], ["0", "0", "2"]);
    assert_eq!(left("3가 들여쓰기 항목"), left("3나 들여쓰기 항목"));
    let lists = |doc: &FlowDocument| -> Vec<(Option<ParagraphList>, i64, i64)> {
        doc.sections.iter().flat_map(|s| &s.blocks).filter_map(|block| match block {
            FlowBlock::Paragraph(p) => Some((p.format.list.clone(), p.format.left_indent, p.format.indent)),
            _ => None,
        }).collect()
    };
    assert_eq!(lists(&reopened), lists(b.doc()), "the model reads back as written");
}

/// 들여쓰기 늘림/줄임 on a selection of several paragraphs acts on the selection as a whole, as Word 16's button does
/// (record 384, measured with Word's own button on the same paragraphs): `texts` are the paragraphs, `lists` the ranges made
/// into lists (gallery entry 2), and the selection runs from `from` to `to`. Returns each paragraph's list level (`None`
/// outside lists) and left indent.
fn indent_selection(texts: &[&str], lists: &[(usize, usize)], from: usize, to: usize, step: i8) -> (Vec<Option<u8>>, Vec<i64>, Vec<i64>) {
    let product = Product::new();
    let mut b = Builder::new(&product, "선택 들여쓰기", None);
    let blocks = texts.iter().enumerate().map(|(i, text)| FlowBlock::Paragraph(para(&format!("s{i}"), text))).collect();
    assert!(b.append("body", blocks), "{:?}", b.steps);
    for &(first, last) in lists {
        let ops = (first..=last).map(|i| Operation::ApplyListTemplate { paragraph_id: format!("s{i}"), template: Some(2), level: 0 }).collect();
        assert!(b.apply("list", ops), "{:?}", b.steps);
    }
    let bytes = b.product.save(&b.artifact, &b.assets).unwrap();
    b.artifact = b.product.open(&bytes, &b.assets).unwrap();
    let ids: Vec<String> = texts
        .iter()
        .map(|text| find_text(b.doc(), text).map(|p| p.id.clone()).expect("the paragraph"))
        .collect();
    let read = |doc: &FlowDocument| -> (Vec<Option<u8>>, Vec<i64>) {
        texts.iter().map(|text| {
            let p = find_text(doc, text).expect("the paragraph");
            (p.format.list.as_ref().map(|list| list.level), p.format.left_indent)
        }).unzip()
    };
    let (_, before) = read(b.doc());
    let selection = ids[from + 1..=to].to_vec();
    assert!(b.apply("indent", vec![Operation::ListIndent { paragraph_id: ids[from].clone(), step, selection }]), "{:?}", b.steps);
    let (levels, after) = read(b.doc());
    let (_, reopened) = saved_document_xml(&b);
    assert_eq!(read(&reopened), (levels.clone(), after.clone()), "the model reads back as written");
    (levels, before, after)
}

#[test]
fn indenting_a_selection_acts_on_it_as_word() {
    let texts = ["plain A", "one", "two", "three", "plain B"];
    let moved = |before: &[i64], after: &[i64]| before.iter().zip(after).map(|(b, a)| a - b).collect::<Vec<_>>();
    // Later items only: each moves a level.
    let (levels, _, _) = indent_selection(&texts, &[(1, 3)], 2, 3, 1);
    assert_eq!(levels, [None, Some(0), Some(1), Some(1), None]);
    // From the list's first item: the whole list moves, the unselected third item too, and no level changes.
    let (levels, before, after) = indent_selection(&texts, &[(1, 3)], 1, 2, 1);
    assert_eq!(levels, [None, Some(0), Some(0), Some(0), None]);
    let shift = moved(&before, &after);
    assert!(shift[1] > 0 && shift[1..4].iter().all(|s| *s == shift[1]), "{shift:?}");
    assert_eq!([shift[0], shift[4]], [0, 0], "the plain paragraphs stay");
    // The whole story, and a selection from a plain paragraph: every list item moves a level, the first too; plain paragraphs stay.
    for (from, to) in [(0, 4), (0, 1)] {
        let (levels, before, after) = indent_selection(&texts, &[(1, 3)], from, to, 1);
        let wanted: Vec<Option<u8>> = (0..5).map(|i| match i { 0 | 4 => None, i if i <= to => Some(1), _ => Some(0) }).collect();
        assert_eq!(levels, wanted, "selection {from}..{to}");
        assert_eq!(moved(&before, &after)[0], 0);
    }
    // Decrease on the whole story: nothing is past level 1.
    let (levels, before, after) = indent_selection(&texts, &[(1, 3)], 0, 4, -1);
    assert_eq!(levels, [None, Some(0), Some(0), Some(0), None]);
    assert_eq!(before, after);
    // Two lists, from the first one's first item: that list moves, the second stays.
    let texts = ["plain A", "a1", "a2", "plain B", "b1", "b2"];
    let (levels, before, after) = indent_selection(&texts, &[(1, 2), (4, 5)], 1, 5, 1);
    assert_eq!(levels, [None, Some(0), Some(0), None, Some(0), Some(0)]);
    let shift = moved(&before, &after);
    assert!(shift[1] > 0 && shift[2] == shift[1] && shift[3..].iter().all(|s| *s == 0), "{shift:?}");
    // No list items: each paragraph's left indent moves by 0.5 inch (not measured in Word).
    let (_, before, after) = indent_selection(&["p1", "p2", "p3"], &[], 0, 2, 1);
    assert_eq!(moved(&before, &after), [36 * designllm_contracts::EMU_PER_PT; 3]);
}

/// The 글꼴 box's edits in the order the check repeats them: a Latin font, a Korean font, a Korean then a Latin font, and a
/// Latin then a Korean font, each on the whole of a mixed 가나다 ABC paragraph (record 364).
const FONT_BOX: [&[(&str, bool)]; 4] = [&[("Arial", false)], &[("바탕", true)], &[("바탕", true), ("Arial", false)], &[("Times New Roman", false), ("맑은 고딕", true)]];

/// Home > 글꼴 on mixed Korean and Latin text: each product paragraph (`1…`) takes the fonts as the desktop's box sends them
/// (a Korean font as the East Asian face too), and its twin (`A…`) is left for Word's own box in the check, which compares
/// the faces of their Hangul and Latin characters (record 364).
fn font_slots(product: &Product, out: &std::path::Path) {
    let mut b = Builder::new(product, "글꼴 칸", None);
    let text = "가나다 ABC 가나다 ABC";
    let mut blocks = Vec::new();
    for i in 0..FONT_BOX.len() {
        blocks.push(FlowBlock::Paragraph(para(&format!("p{i}"), &format!("{}{text}", i + 1))));
        blocks.push(FlowBlock::Paragraph(para(&format!("w{i}"), &format!("{}{text}", char::from(b'A' + i as u8)))));
    }
    b.append("body", blocks);
    let mut cases = Vec::new();
    for (i, fonts) in FONT_BOX.iter().enumerate() {
        for (font, east) in fonts.iter() {
            let patch = StylePatch { font_family: Some((*font).into()), east_asia_family: east.then(|| (*font).into()), ..Default::default() };
            b.apply(&format!("{font} on p{i}"), vec![Operation::SetTextStyleRange { range: TextRange { paragraph_id: format!("p{i}"), start: 0, end: 16 }, patch }]);
        }
        let names: Vec<&str> = fonts.iter().map(|(font, _)| *font).collect();
        cases.push(json!({"product": format!("{}{text}", i + 1), "word": format!("{}{text}", char::from(b'A' + i as u8)), "fonts": names}));
    }
    b.expect.insert("font_box".into(), json!(cases));
    b.finish("22_font_slots", out);
}

#[test]
#[ignore = "writes created documents for tests/word-oracle/created_docs.py; needs DLT_CREATED_OUT"]
fn created_docs() {
    let Some(out) = std::env::var_os("DLT_CREATED_OUT") else {
        eprintln!("created_docs: set DLT_CREATED_OUT");
        return;
    };
    let out = PathBuf::from(out);
    std::fs::create_dir_all(&out).unwrap();
    let only = std::env::var("DLT_CREATED_ONLY").ok();
    let product = Product::new();
    type Create = fn(&Product, &std::path::Path);
    let cases: [(&str, Create); 27] = [
        ("01", report_ko), ("02", gongmun_tables), ("03", images_captions), ("04", header_footer), ("05", footnotes),
        ("06", landscape_sections), ("07", two_columns), ("08", styles_changed), ("09", page_breaks), ("10", long_doc),
        ("11", run_formatting), ("12", edit_ops), ("13", lists_nested), ("14", nested_table), ("15", page_setup), ("16", footnotes_added),
        ("17", review_tools), ("18", review_references), ("19", toc_without_headings), ("20", borders_links), ("21", format_painter),
        ("22", font_slots), ("23", painted_list), ("24", list_buttons),
        ("25", multilevel),
        ("26", list_indent),
        ("27", endnotes),
    ];
    for (key, case) in cases {
        if only.as_deref().is_some_and(|o| !o.split(',').any(|k| k == key)) {
            continue;
        }
        if let Err(e) = guarded(|| {
            case(&product, &out);
            Ok(())
        }) {
            eprintln!("{key}: {e}");
            std::fs::write(out.join(format!("{key}_crash.json")), json!({"name": key, "crash": e}).to_string()).unwrap();
        }
    }
}

// ---------------------------------------------------------------- regressions found by the created-document check

fn saved_document_xml(b: &Builder<'_>) -> (String, FlowDocument) {
    let bytes = b.product.save(&b.artifact, &b.assets).unwrap();
    let package = designllm_package::Package::open(&bytes).unwrap();
    let xml = String::from_utf8(package.part("word/document.xml").unwrap().to_vec()).unwrap();
    let reopened = b.product.open(&bytes, &Assets::default()).unwrap();
    (xml, document_of(&reopened).unwrap().clone())
}

/// A new table whose cell ends with a nested table gets the cell's mark paragraph after it; Word reports a cell that ends
/// with a table as a damaged file (bugs/docx-created-nested-table-cell-end.md).
#[test]
fn created_nested_table_cell_ends_with_paragraph() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    let mut host = cell("바깥");
    host.blocks.push(FlowBlock::Table(table("inner", &[30, 30], vec![vec![cell("가"), cell("나")]])));
    assert!(b.append("nested", vec![FlowBlock::Table(table("outer", &[60, 80], vec![vec![cell("왼쪽"), host]]))]));
    let FlowBlock::Table(outer) = &b.doc().sections[0].blocks[0] else { panic!("no table") };
    assert!(matches!(outer.rows[0][1].blocks.last(), Some(FlowBlock::Paragraph(p)) if p.runs.is_empty()), "the model has no mark paragraph after the nested table");
    let (xml, _) = saved_document_xml(&b);
    assert!(!xml.contains("</w:tbl></w:tc>"), "a cell of the saved file ends with a table");
}

/// A new table writes each cell's fill, padding and vertical alignment (bugs/docx-created-table-cell-format.md).
#[test]
fn created_table_cell_fill_padding_valign_are_saved() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    let mut head = head_cell("구분", "#D9D9D9");
    head.padding = CellPadding { top: Some(EMU_PER_MM), bottom: Some(EMU_PER_MM), ..Default::default() };
    assert!(b.append("table", vec![FlowBlock::Table(table("t", &[40, 40], vec![vec![head, cell("값")]]))]));
    let (xml, reopened) = saved_document_xml(&b);
    assert!(xml.contains(r#"<w:shd w:val="clear" w:color="auto" w:fill="D9D9D9"/><w:tcMar><w:top w:w="57" w:type="dxa"/><w:bottom w:w="57" w:type="dxa"/></w:tcMar><w:vAlign w:val="center"/>"#), "{xml}");
    let FlowBlock::Table(t) = &reopened.sections[0].blocks[0] else { panic!("no table") };
    assert_eq!(t.rows[0][0].fill.as_deref(), Some("#D9D9D9"));
    assert_eq!(t.rows[0][0].vertical_align.as_deref(), Some("center"));
    assert_eq!(t.rows[0][0].padding.top, Some(57 * 635));
}

/// set_page_setup keeps the requested columns and section start, and the save writes them (bugs/docx-created-section-columns.md).
#[test]
fn created_section_columns_are_saved() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    let section = b.section(0);
    let columns = Columns { count: 2, spacing: 10 * EMU_PER_MM, ..Default::default() };
    assert!(b.apply("columns", vec![Operation::SetPageSetup { section_id: section, setup: PageSetup { columns, ..PageSetup::default() } }]));
    assert_eq!(b.doc().sections[0].setup.columns.count, 2);
    let (xml, reopened) = saved_document_xml(&b);
    assert!(xml.contains(r#"<w:pgMar w:top="1134" w:right="1134" w:bottom="1134" w:left="1134" w:header="708" w:footer="708" w:gutter="0"/><w:cols w:num="2" w:space="567"/></w:sectPr>"#), "{xml}");
    assert_eq!(reopened.sections[0].setup.columns.count, 2);
    assert_eq!(reopened.sections[0].setup.columns.spacing, 567 * 635);
}

/// Cells of a table inserted by the same change merge as in a table of the file: the save writes `w:vMerge` and
/// `w:gridSpan`, and the reopen reads the same cells (bugs/docx-created-table-merge.md).
#[test]
fn created_table_cells_merge_in_the_same_edit() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    let section = b.section(0);
    let rows = (0..3).map(|r| (0..3).map(|c| cell(&format!("{r}{c}"))).collect()).collect();
    let merge = |row, column, row_span, column_span| Operation::EditOfficeObject { object_id: "m".into(), edit: OfficeEdit::Merge { row, column, row_span, column_span } };
    let ok = b.apply("table and merges", vec![
        Operation::InsertFlowBlock { section_id: section, index: 0, block: FlowBlock::Table(table("m", &[30, 30, 30], rows)) },
        merge(0, 0, 2, 1),
        merge(1, 1, 1, 2),
    ]);
    assert!(ok, "{:?}", b.steps);
    let spans = |t: &Table| t.rows.iter().map(|r| r.iter().map(|c| (c.row_span, c.column_span)).collect::<Vec<_>>()).collect::<Vec<_>>();
    let FlowBlock::Table(t) = &b.doc().sections[0].blocks[0] else { panic!("no table") };
    let model = spans(t);
    assert_eq!(model, vec![vec![(2, 1), (1, 1), (1, 1)], vec![(1, 2)], vec![(1, 1), (1, 1), (1, 1)]]);
    let before = structure(b.doc());
    let (xml, reopened) = saved_document_xml(&b);
    assert!(xml.contains(r#"<w:vMerge w:val="restart"/>"#) && xml.contains(r#"<w:vMerge/>"#) && xml.contains(r#"<w:gridSpan w:val="2"/>"#), "{xml}");
    let FlowBlock::Table(r) = &reopened.sections[0].blocks[0] else { panic!("no table") };
    assert_eq!(spans(r), model);
    assert_eq!(structure(&reopened), before);
}

fn story(part: StoryPart, text: &str, fields: bool) -> Operation {
    Operation::SetStoryText { section: 0, kind: StoryKind::Default, part, paragraph: 0, text: text.into(), unlink: false, fields }
}

/// A document with no header or footer gets new parts for set_story_text, and `fields: true` writes PAGE and NUMPAGES
/// fields; the product draws them on each page, and its reopen draws the same pages (bugs/docx-created-header-footer.md).
#[test]
fn created_header_footer_with_page_fields() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    assert!(b.append("body", (0..30).map(|i| FlowBlock::Paragraph(para(&format!("b{i}"), &body(i, 3)))).collect()));
    assert!(b.apply("header", vec![story(StoryPart::Header, "사내 대외비", false)]), "{:?}", b.steps);
    assert!(b.apply("footer", vec![story(StoryPart::Footer, "- {PAGE} / {NUMPAGES} -", true)]), "{:?}", b.steps);
    // The footer paragraph with its fields can be edited again.
    assert!(b.apply("footer again", vec![story(StoryPart::Footer, "{PAGE} / {NUMPAGES}", true)]), "{:?}", b.steps);
    let bytes = product.save(&b.artifact, &b.assets).unwrap();
    let package = designllm_package::Package::open(&bytes).unwrap();
    let document = String::from_utf8(package.part("word/document.xml").unwrap().to_vec()).unwrap();
    assert!(document.contains(r#"<w:headerReference w:type="default" r:id="#) && document.contains(r#"<w:footerReference w:type="default" r:id="#), "{document}");
    let footer = String::from_utf8(package.part("word/footer1.xml").unwrap().to_vec()).unwrap();
    assert!(footer.contains(r#"<w:fldSimple w:instr=" PAGE ">"#) && footer.contains(r#"<w:fldSimple w:instr=" NUMPAGES ">"#), "{footer}");
    assert!(String::from_utf8_lossy(package.part("word/header1.xml").unwrap()).contains("사내 대외비"));
    let lines = |artifact: &Artifact, assets: &Assets| -> Vec<Vec<String>> {
        product.layout(artifact, assets).unwrap().pages.iter().map(|p| page_lines(&p.primitives)).collect()
    };
    let mine = lines(&b.artifact, &b.assets);
    let pages = mine.len();
    assert!(pages > 1);
    assert_eq!(mine[0].first().map(String::as_str), Some("사내 대외비"));
    let last = mine[pages - 1].last().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "));
    assert_eq!(last, Some(format!("{pages} / {pages}")));
    let again = Assets::default();
    let reopened = product.open(&bytes, &again).unwrap();
    assert_eq!(lines(&reopened, &again), mine);
}

/// insert_section_break makes a new section that set_page_setup turns landscape. The section before keeps its `w:sectPr`
/// (with the header reference) at its new last paragraph; the new section's copy has no reference, so it shows the same
/// header. The reopen reads the same sections and draws the same pages (bugs/docx-created-section-break.md).
#[test]
fn created_section_break_makes_a_landscape_section() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    assert!(b.append("body", (0..3).map(|i| FlowBlock::Paragraph(para(&format!("b{i}"), &body(i, 1)))).collect()));
    assert!(b.apply("header", vec![story(StoryPart::Header, "머리글", false)]), "{:?}", b.steps);
    let first = b.section(0);
    let refused = b.apply("break at 0", vec![Operation::InsertSectionBreak { section_id: first.clone(), index: 0 }]);
    assert!(!refused);
    assert!(b.apply("break", vec![Operation::InsertSectionBreak { section_id: first.clone(), index: 3 }]), "{:?}", b.steps);
    let second = b.section(1);
    assert_ne!(first, second);
    let mut setup = b.doc().sections[1].setup.clone();
    setup.size = Size { width: setup.size.height, height: setup.size.width };
    assert!(b.apply("landscape", vec![Operation::SetPageSetup { section_id: second.clone(), setup }]), "{:?}", b.steps);
    // A break after a table: a new empty paragraph after it carries the break.
    assert!(b.apply("table", vec![Operation::InsertFlowBlock { section_id: second.clone(), index: 0, block: FlowBlock::Table(table("t", &[40, 40], vec![vec![cell("가"), cell("나")]])) }]), "{:?}", b.steps);
    assert!(b.apply("break after table", vec![Operation::InsertSectionBreak { section_id: second.clone(), index: 1 }]), "{:?}", b.steps);
    assert_eq!(b.doc().sections.len(), 3);
    assert!(matches!(b.doc().sections[1].blocks.as_slice(), [FlowBlock::Table(_), FlowBlock::Paragraph(p)] if p.runs.is_empty()));
    let before = structure(b.doc());
    let (xml, reopened) = saved_document_xml(&b);
    assert_eq!(xml.matches("<w:sectPr").count(), 3, "{xml}");
    assert_eq!(xml.matches("<w:headerReference").count(), 1, "{xml}");
    assert_eq!(xml.matches("w:orient=\"landscape\"").count(), 2, "{xml}");
    assert_eq!(structure(&reopened), before);
    let setups = |d: &FlowDocument| d.sections.iter().map(|s| (s.setup.size.width, s.setup.size.height)).collect::<Vec<_>>();
    assert_eq!(setups(&reopened), setups(b.doc()));
    let lines = |artifact: &Artifact, assets: &Assets| -> Vec<Vec<String>> {
        product.layout(artifact, assets).unwrap().pages.iter().map(|p| page_lines(&p.primitives)).collect()
    };
    let mine = lines(&b.artifact, &b.assets);
    assert_eq!(mine.len(), 3);
    assert!(mine.iter().all(|page| page.first().map(String::as_str) == Some("머리글")), "{mine:?}");
    let bytes = product.save(&b.artifact, &b.assets).unwrap();
    let again = Assets::default();
    let reopened = product.open(&bytes, &again).unwrap();
    assert_eq!(lines(&reopened, &again), mine);
}

/// insert_footnote numbers the notes in document order, writes the reference runs, the notes part with Word's separators, its
/// relationship and content type, and the note styles; the product draws the notes at the page bottom before and after the save,
/// and a note added to the reopened file keeps the note it had byte for byte (record 262).
#[test]
fn created_footnotes_number_in_document_order_and_round_trip() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    assert!(b.append("body", (0..3).map(|i| FlowBlock::Paragraph(para(&format!("b{i}"), &body(i, 1)))).collect()));
    assert!(b.apply("later", vec![footnote("b2", 4, "둘째 각주")]), "{:?}", b.steps);
    assert!(b.apply("earlier", vec![footnote("b0", 2, "첫째 각주")]), "{:?}", b.steps);
    assert!(!b.apply("empty", vec![footnote("b1", 0, " ")]));
    assert!(!b.apply("past the end", vec![footnote("b1", 10_000, "x")]));
    let marks = |d: &FlowDocument| -> Vec<String> {
        let mut out = Vec::new();
        flow::tree::for_each_paragraph(d, |p| out.extend(p.runs.iter().filter(|r| r.protected).map(|r| r.text.clone())));
        out
    };
    assert_eq!(marks(b.doc()), ["1", "2"]);
    let FlowBlock::Paragraph(p0) = &b.doc().sections[0].blocks[0] else { panic!("no paragraph") };
    assert_eq!(p0.runs.iter().position(|r| r.protected), Some(1));
    assert_eq!(p0.runs[0].text, before(&body(0, 1), 2));
    assert_eq!(p0.runs[1].style.baseline, Some(TextBaseline::Superscript));
    let lines = |artifact: &Artifact, assets: &Assets| -> Vec<Vec<String>> {
        product.layout(artifact, assets).unwrap().pages.iter().map(|p| page_lines(&p.primitives)).collect()
    };
    let mine = lines(&b.artifact, &b.assets);
    assert_eq!(mine.len(), 1);
    // The superscript mark is a line of its own for page_lines (another baseline).
    let tail = |page: &[String], n: usize| -> Vec<String> { page.iter().rev().take(n).rev().map(|l| l.trim().to_string()).collect() };
    assert_eq!(tail(&mine[0], 4), ["1", "첫째 각주", "2", "둘째 각주"], "{mine:?}");
    let before_save = structure(b.doc());
    let bytes = product.save(&b.artifact, &b.assets).unwrap();
    let package = designllm_package::Package::open(&bytes).unwrap();
    let part = |name: &str| String::from_utf8(package.part(name).unwrap().to_vec()).unwrap();
    let document = part("word/document.xml");
    assert!(document.contains(r#"<w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="1"/></w:r>"#), "{document}");
    let notes = part("word/footnotes.xml");
    assert!(notes.contains(r#"<w:footnote w:type="separator" w:id="-1">"#) && notes.contains(r#"<w:footnote w:type="continuationSeparator" w:id="0">"#), "{notes}");
    assert!(notes.find("첫째 각주").unwrap() < notes.find("둘째 각주").unwrap());
    assert!(part("word/_rels/document.xml.rels").contains(r#"Target="footnotes.xml""#));
    assert!(part("[Content_Types].xml").contains("wordprocessingml.footnotes+xml"));
    assert!(part("word/styles.xml").contains(r#"w:styleId="FootnoteReference""#));
    let again = Assets::default();
    let reopened = product.open(&bytes, &again).unwrap();
    assert_eq!(structure(document_of(&reopened).unwrap()), before_save);
    assert_eq!(lines(&reopened, &again), mine);

    // A note before the kept ones: they keep their notes and take the next numbers.
    let mut c = Builder::new(&product, "t", None);
    c.artifact = reopened;
    c.assets = again;
    let first = c.doc().sections[0].blocks[0].clone();
    let FlowBlock::Paragraph(first) = first else { panic!("no paragraph") };
    assert!(c.apply("before all", vec![footnote(&first.id, 0, "새 각주")]), "{:?}", c.steps);
    assert_eq!(marks(c.doc()), ["1", "2", "3"]);
    let saved = product.save(&c.artifact, &c.assets).unwrap();
    let package = designllm_package::Package::open(&saved).unwrap();
    let new_notes = String::from_utf8(package.part("word/footnotes.xml").unwrap().to_vec()).unwrap();
    assert!(new_notes.starts_with(notes.trim_end_matches("</w:footnotes>")), "{new_notes}");
    assert!(new_notes.contains(r#"<w:footnote w:id="3">"#));
    let reread = product.open(&saved, &Assets::default()).unwrap();
    assert_eq!(marks(document_of(&reread).unwrap()), ["1", "2", "3"]);
    let page = lines(&c.artifact, &c.assets);
    assert_eq!(tail(&page[0], 6), ["1", "새 각주", "2", "첫째 각주", "3", "둘째 각주"], "{page:?}");
}

fn endnote(paragraph_id: &str, offset: u32, text: &str) -> Operation {
    Operation::InsertEndnote { paragraph_id: paragraph_id.into(), offset, text: text.into() }
}

/// insert_endnote numbers the endnotes i, ii, ... in document order apart from the footnotes, writes Word's reference run, the
/// endnotes part with its separators, relationship and content type, and the endnote styles Word 16 adds; the product draws the
/// endnotes at the end of the document, above the footnotes of the page, before and after the save, and an endnote added to the
/// reopened file keeps the notes it had byte for byte (record 430, docs/office/word-endnote-insert.md).
#[test]
fn created_endnotes_number_in_roman_apart_from_footnotes_and_round_trip() {
    const FONTS: &[&str] = &["Calibri"];
    if !Product::new().has_fonts("created_endnotes_number_in_roman_apart_from_footnotes_and_round_trip", FONTS) {
        return;
    }
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    assert!(b.append("body", (0..3).map(|i| FlowBlock::Paragraph(para(&format!("b{i}"), &body(i, 1)))).collect()));
    assert!(b.apply("later", vec![endnote("b2", 4, "둘째 미주")]), "{:?}", b.steps);
    assert!(b.apply("earlier", vec![endnote("b0", 2, "첫째 미주")]), "{:?}", b.steps);
    assert!(b.apply("footnote", vec![footnote("b1", 1, "각주 글")]), "{:?}", b.steps);
    assert!(!b.apply("empty", vec![endnote("b1", 0, " ")]));
    assert!(!b.apply("past the end", vec![endnote("b1", 10_000, "x")]));
    let marks = |d: &FlowDocument| -> Vec<String> {
        let mut out = Vec::new();
        flow::tree::for_each_paragraph(d, |p| out.extend(p.runs.iter().filter(|r| r.protected).map(|r| r.text.clone())));
        out
    };
    assert_eq!(marks(b.doc()), ["i", "1", "ii"]);
    let FlowBlock::Paragraph(p0) = &b.doc().sections[0].blocks[0] else { panic!("no paragraph") };
    assert_eq!(p0.runs.iter().position(|r| r.protected), Some(1));
    assert_eq!(p0.runs[1].style.baseline, Some(TextBaseline::Superscript));
    let lines = |artifact: &Artifact, assets: &Assets| -> Vec<Vec<String>> {
        product.layout(artifact, assets).unwrap().pages.iter().map(|p| page_lines(&p.primitives)).collect()
    };
    let mine = lines(&b.artifact, &b.assets);
    assert_eq!(mine.len(), 1);
    let tail = |page: &[String], n: usize| -> Vec<String> { page.iter().rev().take(n).rev().map(|l| l.trim().to_string()).collect() };
    assert_eq!(tail(&mine[0], 6), ["i", "첫째 미주", "ii", "둘째 미주", "1", "각주 글"], "{mine:?}");
    let before_save = structure(b.doc());
    let bytes = product.save(&b.artifact, &b.assets).unwrap();
    let package = designllm_package::Package::open(&bytes).unwrap();
    let part = |name: &str| String::from_utf8(package.part(name).unwrap().to_vec()).unwrap();
    let document = part("word/document.xml");
    assert!(document.contains(r#"<w:r><w:rPr><w:rStyle w:val="EndnoteReference"/></w:rPr><w:endnoteReference w:id="1"/></w:r>"#), "{document}");
    assert!(document.contains(r#"<w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="1"/></w:r>"#), "{document}");
    let notes = part("word/endnotes.xml");
    assert!(notes.contains(r#"<w:endnote w:type="separator" w:id="-1"><w:p><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr><w:r><w:separator/></w:r></w:p></w:endnote>"#), "{notes}");
    assert!(notes.contains(r#"<w:endnote w:type="continuationSeparator" w:id="0">"#), "{notes}");
    assert!(notes.contains(r#"<w:endnote w:id="1"><w:p><w:pPr><w:pStyle w:val="EndnoteText"/></w:pPr><w:r><w:rPr><w:rStyle w:val="EndnoteReference"/></w:rPr><w:endnoteRef/></w:r><w:r><w:t xml:space="preserve"> </w:t>"#), "{notes}");
    assert!(notes.find("첫째 미주").unwrap() < notes.find("둘째 미주").unwrap());
    assert!(!part("word/footnotes.xml").contains("미주"), "the endnotes stay out of the footnotes part");
    let rels = part("word/_rels/document.xml.rels");
    assert!(rels.contains(r#"relationships/endnotes" Target="endnotes.xml""#), "{rels}");
    assert!(part("[Content_Types].xml").contains(r#"PartName="/word/endnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.endnotes+xml""#));
    let styles = part("word/styles.xml");
    assert!(styles.contains(r#"w:styleId="EndnoteText"><w:name w:val="endnote text"/>"#) && styles.contains(r#"<w:pPr><w:snapToGrid w:val="0"/><w:jc w:val="left"/></w:pPr>"#), "{styles}");
    assert!(styles.contains(r#"w:styleId="EndnoteReference"><w:name w:val="endnote reference"/>"#), "{styles}");
    let again = Assets::default();
    let reopened = product.open(&bytes, &again).unwrap();
    assert_eq!(structure(document_of(&reopened).unwrap()), before_save);
    assert_eq!(lines(&reopened, &again), mine);

    // An endnote before the kept ones: they keep their notes and take the next numbers; the footnote keeps 1.
    let mut c = Builder::new(&product, "t", None);
    c.artifact = reopened;
    c.assets = again;
    let FlowBlock::Paragraph(first) = c.doc().sections[0].blocks[0].clone() else { panic!("no paragraph") };
    assert!(c.apply("before all", vec![endnote(&first.id, 0, "새 미주")]), "{:?}", c.steps);
    assert_eq!(marks(c.doc()), ["i", "ii", "1", "iii"]);
    let saved = product.save(&c.artifact, &c.assets).unwrap();
    let package = designllm_package::Package::open(&saved).unwrap();
    let new_notes = String::from_utf8(package.part("word/endnotes.xml").unwrap().to_vec()).unwrap();
    assert!(new_notes.starts_with(notes.trim_end_matches("</w:endnotes>")), "{new_notes}");
    assert!(new_notes.contains(r#"<w:endnote w:id="3">"#));
    let reread = product.open(&saved, &Assets::default()).unwrap();
    assert_eq!(marks(document_of(&reread).unwrap()), ["i", "ii", "1", "iii"]);
    let page = lines(&c.artifact, &c.assets);
    assert_eq!(tail(&page[0], 8), ["i", "새 미주", "ii", "첫째 미주", "iii", "둘째 미주", "1", "각주 글"], "{page:?}");
}

/// The part `name` of the saved package, as text.
fn saved_part(b: &Builder<'_>, name: &str) -> Option<String> {
    let bytes = b.product.save(&b.artifact, &b.assets).unwrap();
    let package = designllm_package::Package::open(&bytes).unwrap();
    package.part(name).ok().map(|part| String::from_utf8(part.to_vec()).unwrap())
}

fn highlight(paragraph: &str, end: u32, patch: StylePatch) -> Operation {
    Operation::SetTextStyleRange { range: TextRange { paragraph_id: paragraph.into(), start: 0, end }, patch }
}

/// Home > 텍스트 강조 색 writes `w:highlight` on the range, and 색 없음 (a cleared fill) removes it (record 323).
#[test]
fn created_highlight_is_written_and_cleared() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    assert!(b.append("body", vec![FlowBlock::Paragraph(para("a", "강조할 글자")), FlowBlock::Paragraph(para("c", "지울 강조"))]));
    let yellow = || StylePatch { fill: Some("#FFFF00".into()), ..Default::default() };
    assert!(b.apply("highlight", vec![highlight("a", 3, yellow()), highlight("c", 2, yellow())]), "{:?}", b.steps);
    let clear = StylePatch { clear: [designllm_contracts::StyleField::Fill].into_iter().collect(), ..Default::default() };
    assert!(b.apply("no colour", vec![highlight("c", 2, clear)]), "{:?}", b.steps);
    assert!(!b.apply("not a highlight colour", vec![highlight("a", 3, StylePatch { fill: Some("#123456".into()), ..Default::default() })]));
    let (xml, reopened) = saved_document_xml(&b);
    assert_eq!(xml.matches(r#"<w:highlight w:val="yellow"/>"#).count(), 1, "{xml}");
    let fills: Vec<(String, String)> = reopened.sections[0]
        .blocks
        .iter()
        .filter_map(|block| match block {
            FlowBlock::Paragraph(p) => Some(p.runs.iter().map(|run| (run.text.clone(), run.style.fill.clone())).collect::<Vec<_>>()),
            _ => None,
        })
        .flatten()
        .filter(|(_, fill)| *fill != Style::default().fill)
        .collect();
    assert_eq!(fills, [("강조할".to_string(), "#FFFF00".to_string())]);
}

/// The style gallery gives a paragraph a paragraph style by its name and takes its direct paragraph formatting away, as Word's
/// Range.Style does; a character style is refused (record 324).
#[test]
fn created_paragraph_style_replaces_direct_paragraph_formatting() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    assert!(b.append("body", vec![FlowBlock::Paragraph(para("h", "1. 개요")), FlowBlock::Paragraph(para("p", "본문"))]));
    assert!(b.apply("direct", vec![
        Operation::SetParagraphFormat { paragraph_id: "h".into(), format: ParagraphFormat { left_indent: 20 * EMU_PER_MM, align: "center".into(), ..body_format() } },
        Operation::SetTextStyleRange { range: TextRange { paragraph_id: "h".into(), start: 0, end: 2 }, patch: StylePatch { bold: Some(true), ..Default::default() } },
    ]));
    assert!(b.apply("heading", vec![Operation::SetParagraphStyle { paragraph_id: "h".into(), style: "heading 1".into() }]), "{:?}", b.steps);
    assert!(!b.apply("character style", vec![Operation::SetParagraphStyle { paragraph_id: "p".into(), style: "Default Paragraph Font".into() }]));
    assert!(!b.apply("unknown style", vec![Operation::SetParagraphStyle { paragraph_id: "p".into(), style: "없는 스타일".into() }]));
    let FlowBlock::Paragraph(h) = &b.doc().sections[0].blocks[0] else { panic!("no paragraph") };
    let id = h.style_ref.clone().expect("a style");
    let heading = b.doc().styles.get(&id).expect("the style is listed").clone();
    assert_eq!(h.format.left_indent, 0, "the direct indent is gone");
    assert!(h.runs[0].style.bold, "the direct character formatting stays");
    assert_eq!(h.runs.last().unwrap().style.font_size, heading.font_size, "the text takes the heading's size");
    let (xml, reopened) = saved_document_xml(&b);
    let start = xml.find("개요").unwrap();
    let paragraph = &xml[xml[..start].rfind("<w:p>").or_else(|| xml[..start].rfind("<w:p ")).unwrap()..start];
    assert!(paragraph.contains(&format!(r#"<w:pStyle w:val="{id}"/>"#)) && !paragraph.contains("<w:ind") && !paragraph.contains("<w:jc"), "{paragraph}");
    let FlowBlock::Paragraph(again) = &reopened.sections[0].blocks[0] else { panic!("no paragraph") };
    assert_eq!(again.style_ref.as_deref(), Some(id.as_str()));
}

/// Review > 변경 내용 추적 writes `w:trackRevisions` to the settings, the next text edit is a tracked insertion, and off removes
/// the setting (record 325).
#[test]
fn created_track_changes_turns_on_and_off() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    assert!(b.append("body", vec![FlowBlock::Paragraph(para("p", "본문 글"))]));
    assert!(b.apply("on", vec![Operation::SetTrackChanges { on: true }]), "{:?}", b.steps);
    let settings = saved_part(&b, "word/settings.xml").expect("a settings part");
    assert_eq!(settings.matches("<w:trackRevisions/>").count(), 1, "{settings}");
    let tracked = |b: &Builder<'_>| b.artifact.native.as_ref().unwrap().preserved.get(crate::engine::TRACK_REVISIONS).cloned();
    assert_eq!(tracked(&b), Some(json!(true)));
    assert!(b.apply("edit", vec![Operation::ReplaceText { range: TextRange { paragraph_id: "p".into(), start: 0, end: 0 }, text: "새 ".into() }]));
    let (xml, _) = saved_document_xml(&b);
    assert!(xml.contains("<w:ins ") && xml.contains("새 "), "{xml}");
    assert!(b.apply("off", vec![Operation::SetTrackChanges { on: false }]), "{:?}", b.steps);
    let settings = saved_part(&b, "word/settings.xml").expect("a settings part");
    assert!(!settings.contains("trackRevisions"), "{settings}");
    assert_eq!(tracked(&b), None);
    assert!(b.apply("plain edit", vec![Operation::ReplaceText { range: TextRange { paragraph_id: "p".into(), start: 0, end: 0 }, text: "더 ".into() }]));
    let (xml, _) = saved_document_xml(&b);
    assert_eq!(xml.matches("<w:ins ").count(), 1, "only the edit made while tracking is tracked: {xml}");
}

/// Record 327: a Normal font edit names the ascii, hAnsi and cs slots as Word's Modify Style does and keeps the East Asian one,
/// so a © (hAnsi face) typed after it reads back in the new font and the edit is not refused by the saved-file check.
#[test]
fn created_normal_font_edit_gives_non_ascii_latin_text_the_new_face() {
    use designllm_contracts::{StyleField, TextBaseline};
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    assert!(b.append("body", vec![FlowBlock::Paragraph(para("p", "첫째 문단"))]));
    let r = |s, e| TextRange { paragraph_id: "p".into(), start: s, end: e };
    let pt = designllm_contracts::EMU_PER_PT;
    let clear_all = [StyleField::FontFamily, StyleField::FontSize, StyleField::Color, StyleField::Bold, StyleField::Italic, StyleField::Underline, StyleField::Strikethrough, StyleField::Baseline];
    let steps: Vec<(&str, Operation)> = vec![
        ("sup", Operation::SetTextStyleRange { range: r(0, 2), patch: StylePatch { baseline: Some(TextBaseline::Superscript), ..Default::default() } }),
        ("clear", Operation::SetTextStyleRange { range: r(0, 2), patch: StylePatch { clear: clear_all.into_iter().collect(), ..Default::default() } }),
        ("size", Operation::SetTextStyleRange { range: r(0, 2), patch: StylePatch { font_size: Some(12 * pt), ..Default::default() } }),
        ("space", Operation::SetParagraphFormat { paragraph_id: "p".into(), format: ParagraphFormat { space_before: 12 * pt, ..body_format() } }),
        ("normal", Operation::SetNamedStyle { name: "Normal".into(), patch: StylePatch { font_family: Some("Arial".into()), italic: Some(true), ..Default::default() }, clear_overrides: false }),
        ("symbol", Operation::ReplaceText { range: r(2, 2), text: "©".into() }),
    ];
    for (label, op) in steps {
        assert!(b.apply(label, vec![op]), "{:?}", b.steps);
        let bytes = b.product.save(&b.artifact, &b.assets).unwrap();
        let verified = crate::verify::verify_output(&b.artifact, &bytes);
        assert!(verified.diagnostics.is_empty(), "{label}: {:?}", verified.diagnostics.iter().map(|d| &d.message).collect::<Vec<_>>());
    }
    let FlowBlock::Paragraph(p) = &b.doc().sections[0].blocks[0] else { panic!("no paragraph") };
    assert!(p.runs.iter().any(|run| run.text == "첫째©" && run.style.font_family == "Arial"), "{:?}", p.runs);
    let styles = saved_part(&b, "word/styles.xml").expect("a styles part");
    let normal = &styles[styles.find(r#"w:styleId="a""#).or_else(|| styles.find(r#"w:styleId="Normal""#)).expect("Normal")..];
    let rfonts = &normal[normal.find("<w:rFonts").expect("Normal names a font")..];
    let rfonts = &rfonts[..rfonts.find("/>").unwrap()];
    assert!(rfonts.contains(r#"w:ascii="Arial""#) && rfonts.contains(r#"w:hAnsi="Arial""#) && rfonts.contains(r#"w:cs="Arial""#), "{rfonts}");
    assert!(!rfonts.contains(r#"w:eastAsia="Arial""#), "the East Asian slot stays: {rfonts}");
}

fn comments_of(b: &Builder<'_>) -> Vec<Value> {
    b.artifact.native.as_ref().and_then(|n| n.preserved.get(designllm_contracts::DOCX_COMMENTS_KEY)).and_then(Value::as_array).cloned().unwrap_or_default()
}

/// Review > 새 메모 writes the comments part with its relationship, content type and annotation styles, marks the range and puts
/// the reference after it; the paragraph keeps its id and text; a second comment takes the next id; 삭제 takes one out and leaves
/// the other (records 343, 344).
#[test]
fn created_comment_is_added_listed_and_removed() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    assert!(b.append("body", vec![FlowBlock::Paragraph(para("p", "첫째 문단 alpha beta gamma")), FlowBlock::Paragraph(para("q", "둘째 문단"))]));
    let range = |paragraph: &str, start, end| TextRange { paragraph_id: paragraph.into(), start, end };
    assert!(b.apply("comment", vec![Operation::InsertComment { range: range("p", 12, 16), text: "메모 내용".into(), author: Some("Tester".into()), initials: None }]), "{:?}", b.steps);
    let FlowBlock::Paragraph(p) = &b.doc().sections[0].blocks[0] else { panic!("no paragraph") };
    assert_eq!(p.id, "p");
    assert_eq!(p.runs.iter().map(|r| r.text.as_str()).collect::<String>(), "첫째 문단 alpha beta gamma");
    let (xml, _) = saved_document_xml(&b);
    let marked = r#"<w:commentRangeStart w:id="0"/><w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr>"#;
    assert!(!xml.contains(marked), "the range start is not inside a run: {xml}");
    let start = xml.find(r#"<w:commentRangeStart w:id="0"/>"#).expect("range start");
    let end = xml.find(r#"<w:commentRangeEnd w:id="0"/>"#).expect("range end");
    let reference = xml.find(r#"<w:commentReference w:id="0"/>"#).expect("reference");
    assert!(start < end && end < reference, "{xml}");
    assert!(xml[start..end].contains(">beta<"), "{xml}");
    let comments = saved_part(&b, "word/comments.xml").expect("a comments part");
    assert!(comments.contains(r#"w:author="Tester""#) && comments.contains(r#"w:initials="T""#) && comments.contains("<w:annotationRef/>") && comments.contains("메모 내용"), "{comments}");
    let types = saved_part(&b, "[Content_Types].xml").unwrap();
    assert!(types.contains(r#"PartName="/word/comments.xml""#), "{types}");
    let rels = saved_part(&b, "word/_rels/document.xml.rels").unwrap();
    assert!(rels.contains(r#"Target="comments.xml""#), "{rels}");
    let styles = saved_part(&b, "word/styles.xml").unwrap();
    for name in ["annotation reference", "annotation text", "annotation subject"] {
        assert_eq!(styles.matches(&format!(r#"<w:name w:val="{name}"/>"#)).count(), 1, "{name}");
    }
    let listed = comments_of(&b);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["anchor"], "beta");
    assert_eq!(listed[0]["text"], "메모 내용");

    assert!(b.apply("second", vec![Operation::InsertComment { range: range("q", 0, 2), text: "두번째".into(), author: None, initials: None }]), "{:?}", b.steps);
    let listed = comments_of(&b);
    assert_eq!(listed.iter().map(|c| c["id"].as_str().unwrap()).collect::<Vec<_>>(), ["0", "1"]);
    assert_eq!(listed[1]["author"], crate::model::REVISION_AUTHOR);
    let styles = saved_part(&b, "word/styles.xml").unwrap();
    assert_eq!(styles.matches(r#"<w:name w:val="annotation text"/>"#).count(), 1, "the styles are added once");

    assert!(b.apply("delete", vec![Operation::RemoveComment { comment_id: "0".into() }]), "{:?}", b.steps);
    let listed = comments_of(&b);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["text"], "두번째");
    let (xml, reopened) = saved_document_xml(&b);
    assert!(!xml.contains(r#"w:id="0""#) || !xml.contains("commentReference w:id=\"0\""), "{xml}");
    let FlowBlock::Paragraph(p) = &reopened.sections[0].blocks[0] else { panic!("no paragraph") };
    assert_eq!(p.runs.iter().map(|r| r.text.as_str()).collect::<String>(), "첫째 문단 alpha beta gamma");
    assert!(!b.apply("mixed", vec![
        Operation::RemoveComment { comment_id: "1".into() },
        Operation::ReplaceText { range: range("q", 0, 0), text: "x".into() },
    ]));
    assert!(!b.apply("missing", vec![Operation::RemoveComment { comment_id: "9".into() }]));
}

/// References > 목차 writes Word's automatic table of contents: the content control, the heading, the TOC field and one entry
/// per heading of levels 1 to 3 in the "toc N" styles with the page after a tab; Update Fields gives the same entries
/// (record 345).
#[test]
fn created_table_of_contents_lists_the_headings() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    assert!(b.append("body", vec![
        FlowBlock::Paragraph(para("h1", "1장 개요")),
        FlowBlock::Paragraph(para("b1", ko(0))),
        FlowBlock::Paragraph(para("h2", "1.1 배경")),
        FlowBlock::Paragraph(para("h3", "1.1.1 세부")),
        FlowBlock::Paragraph(para("h4", "넷째 수준")),
        FlowBlock::Paragraph(para("h5", "2장 결론")),
    ]), "{:?}", b.steps);
    assert!(b.apply("headings", headings(&[("h1", 1), ("h2", 2), ("h3", 3), ("h4", 4), ("h5", 1)])), "{:?}", b.steps);
    let section = b.section(0);
    assert!(b.apply("toc", vec![Operation::InsertTableOfContents { section_id: section.clone(), index: 0 }]), "{:?}", b.steps);
    let texts = |document: &FlowDocument| -> Vec<(String, Option<String>)> {
        document.sections[0].blocks.iter().filter_map(|block| match block {
            FlowBlock::Paragraph(p) => Some((p.runs.iter().map(|r| r.text.as_str()).collect(), p.style_ref.clone())),
            _ => None,
        }).collect()
    };
    let before = texts(b.doc());
    assert_eq!(before[0].0, "내용");
    assert_eq!(before[1..5].iter().map(|(t, _)| t.split('\t').next().unwrap().to_string()).collect::<Vec<_>>(), ["1장 개요", "1.1 배경", "1.1.1 세부", "2장 결론"]);
    assert!(before[1..5].iter().all(|(t, _)| t.ends_with("\t1")), "{before:?}");
    let lines = page_lines(&product.layout(&b.artifact, &b.assets).unwrap().pages[0].primitives);
    for (entry, _) in &before[1..5] {
        let (title, number) = entry.split_once('\t').unwrap();
        let line = lines.iter().find(|line| line.starts_with(title)).unwrap();
        assert!(line.starts_with(&format!("{title} ...")) && line.ends_with(&format!("... {number}")), "{line}");
    }
    assert_eq!(before[1..5].iter().map(|(_, s)| s.clone().unwrap_or_default()).collect::<Vec<_>>(), ["TOC1", "TOC2", "TOC3", "TOC1"]);
    assert_eq!(before[6].0, "1장 개요");
    assert!(b.doc().sections[0].blocks.iter().any(|block| matches!(block, FlowBlock::Paragraph(p) if p.id == "h1")), "the headings keep their ids");
    let (xml, reopened) = saved_document_xml(&b);
    assert!(xml.contains(r#"<w:docPartGallery w:val="Table of Contents"/>"#), "{xml}");
    assert!(xml.contains(r#"<w:instrText xml:space="preserve"> TOC \o &quot;1-3&quot; \h \z \u </w:instrText>"#) || xml.contains(r#"<w:instrText xml:space="preserve"> TOC \o "1-3" \h \z \u </w:instrText>"#), "{xml}");
    // The text width of the blank document is 11906 - 2 x 1134 twips; the stop is 10 twips inside it, as Word sets it.
    assert_eq!(xml.matches(r#"<w:tab w:val="right" w:leader="dot" w:pos="9628"/>"#).count(), 4, "{xml}");
    assert_eq!(texts(&reopened), before);
    let styles = saved_part(&b, "word/styles.xml").unwrap();
    for name in ["TOC Heading", "toc 1", "toc 2", "toc 3"] {
        assert_eq!(styles.matches(&format!(r#"<w:name w:val="{name}"/>"#)).count(), 1, "{name}");
    }
    assert!(b.apply("update", vec![Operation::UpdateFields]), "{:?}", b.steps);
    assert_eq!(texts(b.doc()), before, "Update Fields gives the same entries");
    assert!(!b.apply("track", vec![Operation::SetTrackChanges { on: true }]) || !b.apply("toc while tracking", vec![Operation::InsertTableOfContents { section_id: section, index: 0 }]));
}

/// Review > 모두 적용 keeps a tracked insertion and drops a tracked deletion; 모두 거절 does the reverse; both leave no revision
/// marks and clear the count the window shows (record 346).
#[test]
fn created_accept_and_reject_all_resolve_tracked_text() {
    let product = Product::new();
    let run_case = |accept: bool| -> (String, Builder<'_>) {
        let mut b = Builder::new(&product, "t", None);
        assert!(b.append("body", vec![FlowBlock::Paragraph(para("p", "가나다 라마바"))]));
        assert!(b.apply("on", vec![Operation::SetTrackChanges { on: true }]));
        assert!(b.apply("insert", vec![Operation::ReplaceText { range: TextRange { paragraph_id: "p".into(), start: 0, end: 0 }, text: "새 ".into() }]), "{:?}", b.steps);
        assert!(b.apply("delete", vec![Operation::ReplaceText { range: TextRange { paragraph_id: "p".into(), start: 6, end: 9 }, text: String::new() }]), "{:?}", b.steps);
        let count = b.artifact.native.as_ref().unwrap().preserved.get(designllm_contracts::DOCX_REVISION_COUNT_KEY).cloned();
        assert_eq!(count, Some(json!(2)), "{:?}", b.steps);
        assert!(b.apply("resolve", vec![Operation::ResolveAllRevisions { accept }]), "{:?}", b.steps);
        let (xml, reopened) = saved_document_xml(&b);
        assert!(!xml.contains("<w:ins ") && !xml.contains("<w:del ") && !xml.contains("delText"), "{xml}");
        assert_eq!(b.artifact.native.as_ref().unwrap().preserved.get(designllm_contracts::DOCX_REVISION_COUNT_KEY), None);
        let FlowBlock::Paragraph(p) = &reopened.sections[0].blocks[0] else { panic!("no paragraph") };
        (p.runs.iter().map(|r| r.text.as_str()).collect(), b)
    };
    let (accepted, b) = run_case(true);
    assert_eq!(accepted, "새 가나다 ");
    let FlowBlock::Paragraph(p) = &b.doc().sections[0].blocks[0] else { panic!("no paragraph") };
    assert_eq!(p.id, "p");
    let (rejected, _) = run_case(false);
    assert_eq!(rejected, "가나다 라마바");
}

/// Product half of tests/word-oracle/revision_cases.py (record 346): every `<name>.docx` of `DLT_REVISION_DIR` that Word made
/// with tracked changes is opened and saved with all changes accepted (`<name>.product_accept.docx`) and with all rejected
/// (`<name>.product_reject.docx`); `<name>.product.json` records the refusals.
#[test]
#[ignore = "resolves Word's tracked-change files for tests/word-oracle/revision_cases.py; needs DLT_REVISION_DIR"]
fn revision_cases() {
    let Some(dir) = std::env::var_os("DLT_REVISION_DIR") else {
        eprintln!("revision_cases: set DLT_REVISION_DIR");
        return;
    };
    let dir = PathBuf::from(dir);
    let product = Product::new();
    let mut names: Vec<String> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()?.file_name().into_string().ok()).filter(|n| n.ends_with(".docx") && !n.contains(".product_") && !n.contains(".word_") && !n.starts_with("~$")).collect();
    names.sort();
    for name in names {
        let stem = name.trim_end_matches(".docx").to_string();
        let bytes = std::fs::read(dir.join(&name)).unwrap();
        let mut record = Map::new();
        for (accept, label) in [(true, "accept"), (false, "reject")] {
            let assets = Assets::default();
            let result = guarded(|| {
                let artifact = product.open(&bytes, &assets)?;
                let count = artifact.native.as_ref().and_then(|n| n.preserved.get(designllm_contracts::DOCX_REVISION_COUNT_KEY)).cloned();
                let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
                let prepared = DocxEngine.prepare_change(&artifact, &[Operation::ResolveAllRevisions { accept }], &ctx).map_err(|e| e.message)?;
                let saved = product.save(&prepared.artifact, &assets)?;
                Ok((count, saved))
            });
            match result {
                Ok((count, saved)) => {
                    std::fs::write(dir.join(format!("{stem}.product_{label}.docx")), saved).unwrap();
                    record.insert(label.into(), json!({"ok": true, "revisions": count}));
                }
                Err(e) => {
                    record.insert(label.into(), json!({"ok": false, "error": e}));
                }
            }
        }
        // A new comment on the first two characters of the first paragraph that has them; the file's own comments stay.
        let assets = Assets::default();
        let result = guarded(|| {
            let artifact = product.open(&bytes, &assets)?;
            let mut target = None;
            flow::tree::for_each_paragraph(document_of(&artifact).map_err(|e| e.message)?, |p| {
                if target.is_none() && p.runs.iter().map(|r| r.text.chars().count()).sum::<usize>() >= 2 {
                    target = Some(p.id.clone());
                }
            });
            let paragraph_id = target.ok_or("no paragraph with text")?;
            let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
            let op = Operation::InsertComment { range: TextRange { paragraph_id, start: 0, end: 2 }, text: "제품 메모".into(), author: Some("Product".into()), initials: None };
            let prepared = DocxEngine.prepare_change(&artifact, &[op], &ctx).map_err(|e| e.message)?;
            product.save(&prepared.artifact, &assets)
        });
        match result {
            Ok(saved) => {
                std::fs::write(dir.join(format!("{stem}.product_comment.docx")), saved).unwrap();
                record.insert("comment".into(), json!({"ok": true}));
            }
            Err(e) => {
                record.insert("comment".into(), json!({"ok": false, "error": e}));
            }
        }
        std::fs::write(dir.join(format!("{stem}.product.json")), Value::Object(record).to_string()).unwrap();
    }
}

/// The `w:p` element of `xml` whose text holds `text`.
fn paragraph_xml<'x>(xml: &'x str, text: &str) -> &'x str {
    let at = xml.find(text).unwrap_or_else(|| panic!("{text} is not in {xml}"));
    let start = xml[..at].rfind("<w:p>").into_iter().chain(xml[..at].rfind("<w:p ")).max().expect("a paragraph start");
    let end = at + xml[at..].find("</w:p>").expect("a paragraph end");
    &xml[start..end]
}

fn paragraph_texts(document: &FlowDocument) -> Vec<String> {
    let mut out = Vec::new();
    flow::tree::for_each_paragraph(document, |p| out.push(p.runs.iter().map(|r| r.text.as_str()).collect::<String>()));
    out
}

/// Insert > Text Box writes Word's inline text box (`mc:AlternateContent` > `wps` text box in `wp:inline`) holding the typed
/// lines at the caret, declares the prefixes on the document element, gives each box its own `wp:docPr` id, and the layout
/// draws the box's text; the file opens again with the box (record 433, docs/office/word-text-box-insert.md).
#[test]
fn created_text_boxes_are_written_as_word_writes_an_inline_box() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    assert!(b.append("body", vec![FlowBlock::Paragraph(para("a", "Alpha beta."))]));
    let first = paragraph_texts(b.doc()).iter().position(|t| t == "Alpha beta.").unwrap();
    let id_at = |b: &Builder<'_>, i: usize| {
        let mut ids = Vec::new();
        flow::tree::for_each_paragraph(b.doc(), |p| ids.push(p.id.clone()));
        ids[i].clone()
    };
    let text_box = |paragraph: String, offset: u32, text: &str| Operation::InsertTextBox { paragraph_id: paragraph, offset, text: text.into(), width: 1_828_800, height: 457_200, wrap: None, left: 0, top: 0 };
    assert!(!b.apply("too small", vec![Operation::InsertTextBox { paragraph_id: id_at(&b, first), offset: 0, text: "x".into(), width: 10, height: 457_200, wrap: None, left: 0, top: 0 }]));
    assert!(b.apply("box", vec![text_box(id_at(&b, first), 6, "상자 글\n둘째 줄")]), "{:?}", b.steps);
    assert!(b.apply("second box", vec![text_box(id_at(&b, first), 0, "앞")]), "{:?}", b.steps);
    let document = saved_part(&b, "word/document.xml").unwrap();
    let root = &document[document.find("<w:document").unwrap()..];
    let root = &root[..root.find('>').unwrap()];
    assert!(root.contains(r#"xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#) && root.contains(r#"xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape""#), "{root}");
    assert!(
        document.contains(r#"<w:r><w:rPr><w:noProof/></w:rPr><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="1828800" cy="457200"/><wp:effectExtent l="0" t="0" r="19050" b="19050"/><wp:docPr id="1" name="Text Box 1"/>"#),
        "{document}"
    );
    assert!(document.contains(r#"<wps:txbx><w:txbxContent><w:p><w:r><w:t xml:space="preserve">상자 글</w:t></w:r></w:p><w:p><w:r><w:t xml:space="preserve">둘째 줄</w:t></w:r></w:p></w:txbxContent></wps:txbx>"#), "{document}");
    assert!(document.contains(r#"<wp:docPr id="2" name="Text Box 2"/>"#), "each box its own id: {document}");
    // Word's VML fallback (record 438): the text box type once, the box in the line, its own spid.
    assert_eq!(document.matches(r#"<v:shapetype id="_x0000_t202""#).count(), 1, "{document}");
    assert!(
        document.contains(r##"<v:shape id="Text Box 1" o:spid="_x0000_s1026" type="#_x0000_t202" style="width:144pt;height:36pt;visibility:visible;mso-wrap-style:square;mso-left-percent:-10001;"##)
            && document.contains(r#"o:spid="_x0000_s1027""#),
        "{document}"
    );
    assert_eq!(document.matches("<w10:anchorlock/></v:shape></w:pict></mc:Fallback></mc:AlternateContent></w:r>").count(), 2, "{document}");
    assert!(root.contains(r#"xmlns:v="urn:schemas-microsoft-com:vml""#) && root.contains(r#"xmlns:w10="urn:schemas-microsoft-com:office:word""#), "{root}");
    let before_box = &document[..document.find(r#"name="Text Box 1""#).unwrap()];
    assert!(before_box.ends_with_text_before("Alpha "), "the first box is after \"Alpha \"");
    let texts: Vec<String> = product.layout(&b.artifact, &b.assets).unwrap().pages.iter().flat_map(|p| page_lines(&p.primitives)).collect();
    assert!(texts.iter().any(|l| l.contains("상자")) && texts.iter().any(|l| l.contains("둘째")), "the box's text is drawn: {texts:?}");
    let bytes = product.save(&b.artifact, &b.assets).unwrap();
    let assets = Assets::default();
    let reopened = product.open(&bytes, &assets).unwrap();
    let again = designllm_package::Package::open(&product.save(&reopened, &assets).unwrap()).unwrap();
    assert_eq!(String::from_utf8(again.part("word/document.xml").unwrap().to_vec()).unwrap().matches("<wps:txbx>").count(), 2, "both boxes stay");
    if let Some(dir) = std::env::var_os("DLT_TEXT_BOX_OUT") {
        std::fs::write(std::path::Path::new(&dir).join("created_text_boxes.docx"), &bytes).unwrap();
    }
}

/// Insert > Text Box with Track Changes on writes Word's tracked box (record 425, tests/word-oracle/tracked_insert_cases.py box;
/// before, it was refused): the box's run inside a `w:ins`, the run of each line of its text inside a `w:ins` of its own, the
/// marks of the box's paragraphs untracked, every `w:id` its own, in the DrawingML and again in the VML fallback; a floating
/// box the same (boxfloat, record 438). The box is drawn in its line with its text as without tracking; Reject All takes the
/// boxes out, Accept All keeps them with no change left.
#[test]
fn created_text_box_with_track_changes_on_is_a_tracked_insertion() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    assert!(b.append("body", vec![FlowBlock::Paragraph(para("a", "Alpha beta."))]));
    assert!(b.apply("track changes on", vec![Operation::SetTrackChanges { on: true }]), "{:?}", b.steps);
    let first = |b: &Builder<'_>| {
        let mut id = None;
        flow::tree::for_each_paragraph(b.doc(), |p| {
            if p.runs.iter().map(|r| r.text.as_str()).collect::<String>().starts_with("Alpha") {
                id.get_or_insert(p.id.clone());
            }
        });
        id.expect("the paragraph")
    };
    let text_box = Operation::InsertTextBox { paragraph_id: first(&b), offset: 6, text: "상자 글\n\n둘째 줄".into(), width: 1_828_800, height: 457_200, wrap: None, left: 0, top: 0 };
    assert!(b.apply("box", vec![text_box]), "{:?}", b.steps);
    let document = saved_part(&b, "word/document.xml").unwrap();
    let at = document.find(r#"<w:r><w:rPr><w:noProof/></w:rPr><mc:AlternateContent>"#).expect("the box's run");
    let before = &document[..at];
    assert!(before[before.rfind('<').unwrap()..].starts_with("<w:ins "), "the box's run in a w:ins: {document}");
    assert!(before.ends_with_text_before("Alpha "), "{document}");
    let content = &document[document.find("<w:txbxContent>").unwrap()..document.find("</w:txbxContent>").unwrap()];
    assert_eq!(content.matches("<w:ins ").count(), 2, "one insertion for each line of text: {content}");
    assert!(content.contains(r#"<w:t xml:space="preserve">상자 글</w:t></w:r></w:ins></w:p><w:p/><w:p><w:ins "#), "{content}");
    assert!(!content.contains("<w:pPr>"), "the box's marks are not tracked: {content}");
    assert!(document[at..].contains("</mc:AlternateContent></w:r></w:ins>"), "{document}");
    let fallback = &document[document.find("<v:textbox><w:txbxContent>").unwrap()..];
    let fallback = &fallback[..fallback.find("</w:txbxContent>").unwrap()];
    assert_eq!(fallback.matches("<w:ins ").count(), 2, "the fallback's text tracked as well: {fallback}");
    let mut ids: Vec<&str> = document.match_indices("<w:ins w:id=\"").map(|(i, tag)| document[i + tag.len()..].split('"').next().unwrap()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 5, "the box's run and the two lines in the DrawingML and the fallback: {document}");
    let texts: Vec<String> = product.layout(&b.artifact, &b.assets).unwrap().pages.iter().flat_map(|p| page_lines(&p.primitives)).collect();
    assert!(texts.iter().any(|l| l.contains("상자")) && texts.iter().any(|l| l.contains("둘째")), "the box's text is drawn: {texts:?}");
    assert!(texts.iter().any(|l| l.starts_with("Alpha") && !l.contains("상자")), "the box's text is not in the line: {texts:?}");

    let bytes = product.save(&b.artifact, &b.assets).unwrap();
    if let Some(dir) = std::env::var_os("DLT_TEXT_BOX_OUT") {
        std::fs::write(std::path::Path::new(&dir).join("created_tracked_text_box.docx"), &bytes).unwrap();
    }
    let floating = Operation::InsertTextBox {
        paragraph_id: first(&b),
        offset: 0,
        text: "떠 있는 상자".into(),
        width: 1_828_800,
        height: 457_200,
        wrap: Some(designllm_contracts::TextBoxWrap::Square),
        left: 0,
        top: 0,
    };
    assert!(b.apply("floating box", vec![floating]), "{:?}", b.steps);
    let document = saved_part(&b, "word/document.xml").unwrap();
    let anchor = document.find("<wp:anchor ").expect("the floating box");
    let run_at = document[..anchor].rfind("<w:r><w:rPr><w:noProof/></w:rPr><mc:AlternateContent>").expect("its run");
    assert!(document[..run_at].ends_with('>') && document[..run_at][document[..run_at].rfind('<').unwrap()..].starts_with("<w:ins "), "the floating box's run in a w:ins: {document}");
    let mut ids: Vec<&str> = document.match_indices("<w:ins w:id=\"").map(|(i, tag)| document[i + tag.len()..].split('"').next().unwrap()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 8, "{document}");
    let bytes = product.save(&b.artifact, &b.assets).unwrap();
    if let Some(dir) = std::env::var_os("DLT_TEXT_BOX_OUT") {
        std::fs::write(std::path::Path::new(&dir).join("created_tracked_floating_text_box.docx"), &bytes).unwrap();
    }
    for (accept, boxes) in [(false, 0), (true, 2)] {
        let mut r = Builder::new(&product, "t", None);
        r.artifact = product.open(&bytes, &r.assets).unwrap();
        assert!(r.apply("resolve", vec![Operation::ResolveAllRevisions { accept }]), "{:?}", r.steps);
        let resolved = saved_part(&r, "word/document.xml").unwrap();
        assert_eq!(resolved.matches("<wps:txbx>").count(), boxes, "accept {accept}: {resolved}");
        assert!(!resolved.contains("<w:ins "), "accept {accept}: {resolved}");
        assert_eq!(paragraph_texts(r.doc()).iter().filter(|t| t.contains("Alpha")).count(), 1);
    }
}

/// A floating text box (record 438, docs/office/word-text-box-float.md) is written as Word writes one: `wp:anchor` from the
/// column and the paragraph with Word's distances, z order and wrap, and the VML fallback; text wraps around a square box and
/// runs under a box in front of it.
#[test]
fn created_floating_text_boxes_are_written_as_word_writes_them() {
    use designllm_contracts::TextBoxWrap;
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    let paragraphs: Vec<FlowBlock> = ["Alpha beta.", "B.", "C.", "D.", "E.", "End."].iter().enumerate().map(|(i, t)| FlowBlock::Paragraph(para(&format!("p{i}"), t))).collect();
    assert!(b.append("body", paragraphs));
    let id_at = |b: &Builder<'_>, text: &str| {
        let mut id = None;
        flow::tree::for_each_paragraph(b.doc(), |p| {
            if p.runs.iter().map(|r| r.text.as_str()).collect::<String>() == text {
                id = Some(p.id.clone());
            }
        });
        id.unwrap()
    };
    let text_box = |paragraph: String, wrap, left: i64, top: i64| Operation::InsertTextBox { paragraph_id: paragraph, offset: 0, text: "상자".into(), width: 1_828_800, height: 457_200, wrap, left, top };
    assert!(!b.apply("inline with a place", vec![text_box(id_at(&b, "Alpha beta."), None, 12_700, 0)]));
    assert!(b.apply("square", vec![text_box(id_at(&b, "Alpha beta."), Some(TextBoxWrap::Square), 0, 0)]), "{:?}", b.steps);
    let x_of = |b: &Builder<'_>, word: &str| {
        let pages = product.layout(&b.artifact, &b.assets).unwrap().pages;
        pages[0].primitives.iter().find_map(|p| match p {
            Primitive::Text { text, bounds, .. } if text.contains(word) => Some(bounds.x),
            _ => None,
        })
    };
    let margin = x_of(&b, "End.").unwrap();
    // 144 pt of box and Word's 9 pt (114300 EMU) on its right.
    assert!(x_of(&b, "Alpha").unwrap() - margin >= 153 * EMU_PER_PT - EMU_PER_PT / 2, "text wraps right of the square box");
    assert!(b.apply("behind", vec![text_box(id_at(&b, "D."), Some(TextBoxWrap::Behind), 457_200, 228_600)]), "{:?}", b.steps);
    assert!(b.apply("front", vec![text_box(id_at(&b, "End."), Some(TextBoxWrap::InFront), 0, 0)]), "{:?}", b.steps);
    assert_eq!(x_of(&b, "D.").unwrap(), margin, "text runs over a box behind it");
    assert_eq!(x_of(&b, "End.").unwrap(), margin, "text runs under a box in front of it");
    let document = saved_part(&b, "word/document.xml").unwrap();
    assert!(
        document.contains(concat!(
            r#"<w:r><w:rPr><w:noProof/></w:rPr><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor distT="0" distB="0" distL="114300" distR="114300" simplePos="0" relativeHeight="251659264" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">"#,
            r#"<wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>"#,
            r#"<wp:extent cx="1828800" cy="457200"/><wp:effectExtent l="0" t="0" r="19050" b="19050"/><wp:wrapSquare wrapText="bothSides"/><wp:docPr id="1" name="Text Box 1"/>"#
        )),
        "{document}"
    );
    assert!(
        document.contains(r#"relativeHeight="251660288" behindDoc="1""#)
            && document.contains(r#"<wp:posOffset>457200</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>228600</wp:posOffset>"#)
            && document.contains(r#"relativeHeight="251661312" behindDoc="0""#),
        "the next boxes over the first, the one behind the text marked so: {document}"
    );
    assert_eq!(document.matches("<wp:wrapNone/>").count(), 2, "{document}");
    assert_eq!(document.matches(r#"<v:shapetype id="_x0000_t202""#).count(), 1, "{document}");
    assert!(
        document.contains(r##"<v:shape id="Text Box 1" o:spid="_x0000_s1026" type="#_x0000_t202" style="position:absolute;left:0;text-align:left;margin-left:0;margin-top:0;width:144pt;height:36pt;z-index:251659264;visibility:visible;mso-wrap-style:square;mso-wrap-distance-left:9pt;"##)
            && document.contains(r#"<w10:wrap type="square"/></v:shape>"#)
            && document.contains(r#"margin-left:36pt;margin-top:18pt;width:144pt;height:36pt;z-index:-251658240;"#)
            && document.contains(r#"o:spid="_x0000_s1028""#),
        "{document}"
    );
    let bytes = product.save(&b.artifact, &b.assets).unwrap();
    let assets = Assets::default();
    let reopened = product.open(&bytes, &assets).unwrap();
    let again = designllm_package::Package::open(&product.save(&reopened, &assets).unwrap()).unwrap();
    assert_eq!(String::from_utf8(again.part("word/document.xml").unwrap().to_vec()).unwrap().matches("<wp:anchor ").count(), 3, "the boxes stay");
    if let Some(dir) = std::env::var_os("DLT_TEXT_BOX_OUT") {
        std::fs::write(std::path::Path::new(&dir).join("created_floating_text_boxes.docx"), &bytes).unwrap();
    }
}

/// Whether the text of the last `w:t` of `self` ends with `text`.
trait EndsWithText {
    fn ends_with_text_before(&self, text: &str) -> bool;
}

impl EndsWithText for str {
    fn ends_with_text_before(&self, text: &str) -> bool {
        self.rfind("<w:t").map(|at| &self[at..]).and_then(|t| t.split('>').nth(1)).and_then(|t| t.split('<').next()).is_some_and(|t| t.ends_with(text))
    }
}

/// References > Insert Caption writes Word's caption: a new paragraph of the caption style below a picture (the picture's
/// paragraph keeps with it) or above a table (the caption keeps with the table), the label, the field `SEQ label \* ARABIC`
/// and the title; at a caret the caption goes into the text and the paragraph takes the caption style; the captions of a label
/// are numbered again in document order; "exclude label" leaves the field alone (record 432,
/// docs/office/word-caption-insert.md).
#[test]
fn created_captions_are_written_and_numbered_as_word_does() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    let picture = b.picture("pic", 40, 20, 40, 90, "center");
    let grid = table("tbl", &[30, 30], vec![vec![cell("a"), cell("b")], vec![cell("c"), cell("d")]]);
    assert!(b.append("body", vec![FlowBlock::Paragraph(para("a", "Alpha beta.")), picture, FlowBlock::Table(grid), FlowBlock::Paragraph(para("e", "End."))]));
    // The body's blocks: a paragraph as its text and style, a table as "[table]", a picture as "[picture]".
    let blocks = |b: &Builder<'_>| -> Vec<(String, Option<String>, String)> {
        b.doc().sections[0]
            .blocks
            .iter()
            .map(|block| match block {
                FlowBlock::Paragraph(p) => (p.runs.iter().map(|r| r.text.as_str()).collect(), p.style_ref.clone(), p.id.clone()),
                FlowBlock::Table(t) => ("[table]".into(), None, t.id.clone()),
                FlowBlock::Image(n) => ("[picture]".into(), None, n.id.clone()),
                FlowBlock::Opaque { id, .. } => ("[opaque]".into(), None, id.clone()),
            })
            .collect()
    };
    let id_of = |b: &Builder<'_>, text: &str| blocks(b).into_iter().find(|(t, _, _)| t == text).map(|(_, _, id)| id).expect(text);
    let caption = |target: String, offset: u32, label: &str, title: &str, above: bool, exclude: bool| Operation::InsertCaption {
        target_id: target,
        offset,
        label: label.into(),
        title: title.into(),
        above,
        exclude_label: exclude,
        number_format: None,
    };
    let picture = id_of(&b, "[picture]");
    assert!(b.apply("picture below", vec![caption(picture, 0, "그림", ": 설명", false, false)]), "{:?}", b.steps);
    let table_id = id_of(&b, "[table]");
    assert!(!b.apply("two words", vec![caption(table_id.clone(), 0, "My label", "", true, false)]));
    assert!(b.apply("table above", vec![caption(table_id, 0, "표", "", true, false)]), "{:?}", b.steps);
    let first = id_of(&b, "Alpha beta.");
    assert!(b.apply("caret", vec![caption(first, 11, "그림", "", false, false)]), "{:?}", b.steps);
    let table_id = id_of(&b, "[table]");
    assert!(b.apply("table below, no label", vec![caption(table_id, 0, "표", "", false, true)]), "{:?}", b.steps);
    let shown: Vec<(String, Option<String>)> = blocks(&b).into_iter().map(|(text, style, _)| (text, style)).filter(|(t, _)| !t.is_empty()).collect();
    let cap = Some("Caption".to_string());
    assert_eq!(
        shown,
        vec![
            ("Alpha beta.그림 1".into(), cap.clone()),
            ("[picture]".into(), None),
            ("그림 2: 설명".into(), cap.clone()),
            ("표 1".into(), cap.clone()),
            ("[table]".into(), None),
            ("2".into(), cap.clone()),
            ("End.".into(), None),
        ],
        "the captions are numbered again in document order"
    );
    let document = saved_part(&b, "word/document.xml").unwrap();
    assert!(
        document.contains(r#"<w:pPr><w:pStyle w:val="Caption"/></w:pPr><w:r><w:t xml:space="preserve">그림 </w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> SEQ 그림 \* ARABIC </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:rPr><w:noProof/></w:rPr><w:t xml:space="preserve">2</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:t xml:space="preserve">: 설명</w:t></w:r></w:p>"#),
        "{document}"
    );
    assert!(document.contains(r#"<w:pPr><w:pStyle w:val="Caption"/><w:keepNext/></w:pPr><w:r><w:t xml:space="preserve">표 </w:t></w:r>"#), "the caption above keeps with its table: {document}");
    assert_eq!(document.matches("<w:keepNext/>").count(), 3, "the picture, the caption above and the last cell keep with the next: {document}");
    let bytes = product.save(&b.artifact, &b.assets).unwrap();
    let reopened = product.open(&bytes, &Assets::default()).unwrap();
    assert_eq!(paragraph_texts(document_of(&reopened).unwrap()).iter().filter(|t| t.contains("그림 ") || t.starts_with("표 ")).count(), 3);
    if let Some(dir) = std::env::var_os("DLT_CAPTION_OUT") {
        std::fs::write(std::path::Path::new(&dir).join("created_captions.docx"), &bytes).unwrap();
    }
}

/// Insert > Bookmark writes Word's `w:bookmarkStart`/`w:bookmarkEnd` around the range, a name added again moves, and names
/// Word refuses are refused; References > Cross-reference writes Word's `REF name \h` field (or `w:fldSimple` without the
/// hyperlink box) whose result is the bookmark's text in its first run's formatting; the product shows the result before and
/// after the save (record 431, docs/office/word-bookmark-cross-reference.md).
#[test]
fn created_bookmarks_and_cross_references_are_written_as_word_writes_them() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    assert!(b.append("body", vec![FlowBlock::Paragraph(para("a", "Alpha beta gamma.")), FlowBlock::Paragraph(para("c", "See "))]));
    let ids = |b: &Builder<'_>| -> Vec<String> {
        let mut out = Vec::new();
        flow::tree::for_each_paragraph(b.doc(), |p| out.push(p.id.clone()));
        out
    };
    let mark = |paragraph: &str, start: u32, end: u32, name: &str| Operation::InsertBookmark {
        range: TextRange { paragraph_id: paragraph.into(), start, end },
        name: name.into(),
    };
    let first = ids(&b).into_iter().find(|id| id == "a").expect("paragraph a");
    assert!(b.apply("bookmark", vec![mark(&first, 6, 10, "Target")]), "{:?}", b.steps);
    let listed = |b: &Builder<'_>| b.artifact.native.as_ref().and_then(|n| n.preserved.get(designllm_contracts::DOCX_BOOKMARKS_KEY)).cloned();
    assert_eq!(listed(&b), Some(json!([{ "name": "Target", "text": "beta" }])));
    let document = saved_part(&b, "word/document.xml").unwrap();
    assert!(
        document.contains(r#"<w:t xml:space="preserve">Alpha </w:t></w:r><w:bookmarkStart w:id="0" w:name="Target"/><w:r><w:t xml:space="preserve">beta</w:t></w:r><w:bookmarkEnd w:id="0"/>"#),
        "{document}"
    );
    for bad in ["1abc", "a b", "a-b", "_x", ""] {
        assert!(!b.apply("refused name", vec![mark(&first, 0, 1, bad)]), "{bad:?} is refused");
    }
    let first = ids(&b)[0].clone();
    assert!(b.apply("again", vec![mark(&first, 11, 16, "Target")]), "{:?}", b.steps);
    assert_eq!(listed(&b), Some(json!([{ "name": "Target", "text": "gamma" }])), "the name moves");
    assert_eq!(saved_part(&b, "word/document.xml").unwrap().matches("<w:bookmarkStart").count(), 1);
    let long = "가".repeat(41);
    assert!(b.apply("long", vec![mark(&first, 0, 5, &long)]), "{:?}", b.steps);
    assert_eq!(listed(&b).unwrap()[0]["name"], json!("가".repeat(40)), "Word keeps 40 characters");

    let second = ids(&b)[1].clone();
    let reference = |paragraph: &str, hyperlink: bool| Operation::InsertCrossReference { paragraph_id: paragraph.into(), offset: 4, bookmark: "Target".into(), hyperlink };
    assert!(!b.apply("missing", vec![Operation::InsertCrossReference { paragraph_id: second.clone(), offset: 4, bookmark: "Nope".into(), hyperlink: true }]));
    assert!(b.apply("cross-reference", vec![reference(&second, true)]), "{:?}", b.steps);
    assert_eq!(paragraph_texts(b.doc())[1], "See gamma", "the field shows the bookmark's text");
    let document = saved_part(&b, "word/document.xml").unwrap();
    assert!(
        document.contains(r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> REF Target \h </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t xml:space="preserve">gamma</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#),
        "{document}"
    );
    let second = ids(&b)[1].clone();
    assert!(b.apply("plain cross-reference", vec![reference(&second, false)]), "{:?}", b.steps);
    assert_eq!(paragraph_texts(b.doc())[1], "See gammagamma");
    let document = saved_part(&b, "word/document.xml").unwrap();
    assert!(document.contains(r#"<w:fldSimple w:instr=" REF Target "><w:r><w:t xml:space="preserve">gamma</w:t></w:r></w:fldSimple>"#), "{document}");
    let lines: Vec<String> = product.layout(&b.artifact, &b.assets).unwrap().pages.iter().flat_map(|p| page_lines(&p.primitives)).collect();
    assert!(lines.iter().any(|l| l.replace(' ', "") == "Seegammagamma"), "the results are drawn: {lines:?}");
    let bytes = product.save(&b.artifact, &b.assets).unwrap();
    let reopened = product.open(&bytes, &Assets::default()).unwrap();
    assert_eq!(paragraph_texts(document_of(&reopened).unwrap())[1], "See gammagamma");
    if let Some(dir) = std::env::var_os("DLT_BOOKMARK_OUT") {
        std::fs::write(std::path::Path::new(&dir).join("created_bookmark_ref.docx"), &bytes).unwrap();
    }
}

/// Home > 테두리 and 음영 write Word's markup: a side toggles, 바깥쪽 gives four sides, 테두리 없음 takes `w:pBdr` away, characters
/// take the box `w:bdr` and `w:shd`; the text is unchanged and a later model edit keeps them (records 358, 359).
#[test]
fn created_borders_and_shading_are_written_as_word_writes_them() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    let texts = ["제목 문단", "첫째 상자 문단", "둘째 상자 문단", "음영 문단", "글자 음영과 상자"];
    let ids = ["h", "a", "c", "s", "t"];
    assert!(b.append("body", ids.iter().zip(texts).map(|(id, text)| FlowBlock::Paragraph(para(id, text))).collect()));
    let before_texts = paragraph_texts(b.doc());
    let on = |ids: &[&str], sides: &[BorderSide], mode: BorderMode| Operation::SetBordersShading {
        paragraph_ids: ids.iter().map(|id| (*id).to_string()).collect(), range: None, borders: Some(sides.to_vec()), border_mode: mode, shading: None,
    };
    let bottom = r#"<w:bottom w:val="single" w:sz="4" w:space="1" w:color="auto"/>"#;
    assert!(b.apply("bottom", vec![on(&["h"], &[BorderSide::Bottom], BorderMode::Toggle)]), "{:?}", b.steps);
    let (xml, _) = saved_document_xml(&b);
    assert!(paragraph_xml(&xml, "제목 문단").contains(&format!("<w:pPr><w:pBdr>{bottom}</w:pBdr>")), "{xml}");
    assert!(b.apply("bottom again", vec![on(&["h"], &[BorderSide::Bottom], BorderMode::Toggle)]), "{:?}", b.steps);
    let (xml, _) = saved_document_xml(&b);
    assert!(!paragraph_xml(&xml, "제목 문단").contains("pBdr"), "the second click takes the side away: {xml}");
    let four = [BorderSide::Top, BorderSide::Left, BorderSide::Bottom, BorderSide::Right];
    assert!(b.apply("outside", vec![on(&["a", "c"], &four, BorderMode::Toggle)]), "{:?}", b.steps);
    assert!(b.apply("none", vec![on(&["c"], &[], BorderMode::Replace)]), "{:?}", b.steps);
    assert!(b.apply("shade", vec![Operation::SetBordersShading { paragraph_ids: vec!["s".into()], range: None, borders: None, border_mode: BorderMode::Add, shading: Some("#ffff00".into()) }]), "{:?}", b.steps);
    let chars = |start, end| Some(TextRange { paragraph_id: "t".into(), start, end });
    assert!(b.apply("text shade", vec![Operation::SetBordersShading { paragraph_ids: vec![], range: chars(0, 2), borders: None, border_mode: BorderMode::Add, shading: Some("#D9D9D9".into()) }]), "{:?}", b.steps);
    assert!(b.apply("text box", vec![Operation::SetBordersShading { paragraph_ids: vec![], range: chars(6, 8), borders: Some(vec![BorderSide::Bottom]), border_mode: BorderMode::Add, shading: None }]), "{:?}", b.steps);
    assert!(!b.apply("both targets", vec![Operation::SetBordersShading { paragraph_ids: vec!["s".into()], range: chars(0, 1), borders: None, border_mode: BorderMode::Add, shading: Some("none".into()) }]));
    assert!(!b.apply("bad colour", vec![Operation::SetBordersShading { paragraph_ids: vec!["s".into()], range: None, borders: None, border_mode: BorderMode::Add, shading: Some("yellow".into()) }]));
    // Model edits after them keep the markup.
    assert!(b.apply("model edits", vec![
        Operation::SetParagraphFormat { paragraph_id: "a".into(), format: ParagraphFormat { align: "center".into(), ..body_format() } },
        Operation::SetTextStyleRange { range: TextRange { paragraph_id: "t".into(), start: 0, end: 8 }, patch: StylePatch { bold: Some(true), ..Default::default() } },
        Operation::ReplaceText { range: TextRange { paragraph_id: "s".into(), start: 0, end: 0 }, text: "새 ".into() },
    ]), "{:?}", b.steps);
    let (xml, reopened) = saved_document_xml(&b);
    let a = paragraph_xml(&xml, "첫째 상자");
    assert!(a.contains(&format!(r#"<w:pBdr><w:top w:val="single" w:sz="4" w:space="1" w:color="auto"/><w:left w:val="single" w:sz="4" w:space="4" w:color="auto"/>{bottom}<w:right w:val="single" w:sz="4" w:space="4" w:color="auto"/></w:pBdr>"#)) && a.contains(r#"<w:jc w:val="center"/>"#), "{a}");
    assert!(!paragraph_xml(&xml, "둘째 상자").contains("pBdr"), "{xml}");
    assert!(paragraph_xml(&xml, "음영 문단").contains(r#"<w:pPr><w:shd w:val="clear" w:color="auto" w:fill="FFFF00"/>"#), "{xml}");
    let t = paragraph_xml(&xml, "글자</w:t>");
    assert_eq!(t.matches(r#"<w:shd w:val="clear" w:color="auto" w:fill="D9D9D9"/>"#).count(), 1, "{t}");
    assert_eq!(t.matches(r#"<w:bdr w:val="single" w:sz="4" w:space="0" w:color="auto"/>"#).count(), 1, "{t}");
    assert!(!xml.contains("dltRange") && !xml.contains('\u{E003}'), "{xml}");
    // The screen shows them (word-borders-model.md): the box of 첫째, the yellow of 음영, the grey and the box of the two runs.
    let scene = product.layout(&b.artifact, &b.assets).expect("the edited document lays out");
    let frames: Vec<(&str, &str)> = scene.pages[0]
        .primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::Shape { node_id, style, .. } => node_id.strip_suffix(designllm_flow::FRAME).map(|node| (node, style.fill.as_str())),
            _ => None,
        })
        .collect();
    let of = |node: &str, fill: &str| frames.iter().filter(|f| f.0 == node && f.1 == fill).count();
    assert_eq!(of("a", "#000000"), 4, "the four sides of 첫째: {frames:?}");
    assert_eq!(of("c", "#000000") + of("h", "#000000"), 0, "{frames:?}");
    assert_eq!(of("s", "#FFFF00"), 1, "{frames:?}");
    assert!(frames.iter().any(|f| f.0 != "t" && f.1 == "#D9D9D9"), "the grey of the run: {frames:?}");
    assert_eq!(frames.iter().filter(|f| !["a", "s"].contains(&f.0) && f.1 == "#000000").count(), 4, "the box of the run: {frames:?}");
    let mut expected = before_texts;
    expected[3] = format!("새 {}", expected[3]);
    assert_eq!(paragraph_texts(&reopened), expected);
    assert_eq!(paragraph_texts(b.doc()), expected);
}

/// Home > 서식 복사 paints with the existing operations: no step is refused; a caret target takes the source's style, alignment
/// and character formatting, characters take only the latter, a list source gives its list, and a plain source clears the
/// target's own formatting (record 363; the Word check of case 21 compares each target with Word's own painter).
#[test]
fn created_format_painter_paints_as_word_does() {
    let out = std::env::temp_dir().join(format!("dlt_format_painter_{}", std::process::id()));
    std::fs::create_dir_all(&out).unwrap();
    format_painter(&Product::new(), &out);
    let record: Value = serde_json::from_slice(&std::fs::read(out.join("21_format_painter.json")).unwrap()).unwrap();
    let bytes = std::fs::read(out.join("21_format_painter.docx")).unwrap();
    let _ = std::fs::remove_dir_all(&out);
    assert_eq!(record["refused"], 0, "{}", record["steps"]);
    let package = designllm_package::Package::open(&bytes).unwrap();
    let xml = String::from_utf8(package.part("word/document.xml").unwrap().to_vec()).unwrap();
    let t1 = paragraph_xml(&xml, "1대상");
    // Heading 2 is bold already, so the bold is left to the style, as Word leaves it.
    assert!(t1.contains("<w:pStyle ") && t1.contains(r#"<w:jc w:val="center"/>"#) && !t1.contains("<w:b/>") && t1.contains("<w:i/>") && t1.contains("<w:highlight "), "{t1}");
    let t2 = paragraph_xml(&xml, "2대상");
    assert!(!t2.contains("<w:pStyle ") && !t2.contains(r#"<w:jc w:val="center"/>"#) && t2.contains("<w:b/>"), "{t2}");
    assert!(paragraph_xml(&xml, "3대상").contains("<w:numPr>"), "{xml}");
    let t4 = paragraph_xml(&xml, "4대상");
    assert!(!t4.contains("<w:u ") && !t4.contains(r#"<w:jc w:val="right"/>"#), "{t4}");
}

/// Home > 글꼴 on mixed 가나다 ABC text writes the slots Word's box writes (record 364): a Latin font to ascii, hAnsi and cs and
/// a Korean font to ascii, hAnsi and eastAsia, so a Latin font leaves the Hangul face; the model reads back as written, and a
/// later edit of a run read from the file keeps its slots.
#[test]
fn created_font_box_writes_word_s_font_slots() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    let texts = ["가나다 ABC 하나", "가나다 DEF 둘", "가나다 GHI 셋"];
    assert!(b.append("body", texts.iter().enumerate().map(|(i, text)| FlowBlock::Paragraph(para(&format!("p{i}"), text))).collect()));
    let default_east = b.doc().sections[0].blocks.iter().find_map(|block| match block {
        FlowBlock::Paragraph(p) => p.runs.first().and_then(|run| run.style.east_asia_family.clone()),
        _ => None,
    });
    let font = |i: usize, family: &str, east: bool| Operation::SetTextStyleRange {
        range: TextRange { paragraph_id: format!("p{i}"), start: 0, end: texts[i].chars().count() as u32 },
        patch: StylePatch { font_family: Some(family.into()), east_asia_family: east.then(|| family.into()), ..Default::default() },
    };
    assert!(b.apply("latin", vec![font(0, "Arial", false)]), "{:?}", b.steps);
    assert!(b.apply("korean", vec![font(1, "바탕", true)]), "{:?}", b.steps);
    assert!(b.apply("korean then latin", vec![font(2, "바탕", true), font(2, "Arial", false)]), "{:?}", b.steps);
    let (xml, reopened) = saved_document_xml(&b);
    let r_fonts = |text: &str| {
        let p = paragraph_xml(&xml, text);
        let at = p.find("<w:rFonts ").unwrap_or_else(|| panic!("no w:rFonts in {p}"));
        p[at..at + p[at..].find("/>").unwrap()].to_string()
    };
    let has = |tag: &str, slot: &str, face: &str| tag.contains(&format!(r#"w:{slot}="{face}""#));
    let a = r_fonts("ABC");
    assert!(has(&a, "ascii", "Arial") && has(&a, "hAnsi", "Arial") && has(&a, "cs", "Arial") && !a.contains("w:eastAsia"), "{a}");
    let k = r_fonts("DEF");
    assert!(has(&k, "ascii", "바탕") && has(&k, "hAnsi", "바탕") && has(&k, "eastAsia", "바탕") && !k.contains("w:cs"), "{k}");
    let c = r_fonts("GHI");
    assert!(has(&c, "ascii", "Arial") && has(&c, "cs", "Arial") && has(&c, "eastAsia", "바탕"), "{c}");
    let faces = |doc: &FlowDocument| -> Vec<(String, Option<String>)> {
        doc.sections[0].blocks.iter().filter_map(|block| match block {
            FlowBlock::Paragraph(p) => p.runs.first().map(|run| (run.style.font_family.clone(), run.style.east_asia_family.clone())),
            _ => None,
        }).collect()
    };
    assert_eq!(faces(b.doc())[0], ("Arial".to_string(), default_east), "a Latin font leaves the Hangul face");
    assert_eq!(faces(&reopened), faces(b.doc()), "the model reads back as written");
    // Bold on the run read back from the file keeps its slots.
    let bytes = b.product.save(&b.artifact, &b.assets).unwrap();
    b.artifact = b.product.open(&bytes, &b.assets).unwrap();
    let third = b.doc().sections[0].blocks.iter().find_map(|block| match block {
        FlowBlock::Paragraph(p) if p.runs.iter().map(|r| r.text.as_str()).collect::<String>() == texts[2] => Some(p.id.clone()),
        _ => None,
    });
    let bold = Operation::SetTextStyleRange { range: TextRange { paragraph_id: third.expect("the third paragraph"), start: 0, end: 3 }, patch: StylePatch { bold: Some(true), ..Default::default() } };
    assert!(b.apply("bold", vec![bold]), "{:?}", b.steps);
    let (xml, _) = saved_document_xml(&b);
    let p = paragraph_xml(&xml, "GHI");
    assert_eq!(p.matches(r#"w:eastAsia="바탕""#).count(), 2, "both runs keep the Hangul face: {p}");
    assert!(!p.contains(r#"w:eastAsia="Arial""#), "{p}");
}

/// Insert > 링크 wraps the range's runs in a `w:hyperlink` to an external relationship with the "Hyperlink" style, as Word does;
/// a range that starts inside a link is refused and the text stays as it was (record 360).
#[test]
fn created_hyperlink_wraps_the_range_as_word_does() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    assert!(b.append("body", vec![FlowBlock::Paragraph(para("p", "자세한 내용은 누리집과 안내 문서를 보세요."))]));
    let link = |start, end, url: &str, tooltip: Option<&str>| Operation::InsertHyperlink {
        range: TextRange { paragraph_id: "p".into(), start, end }, url: url.into(), tooltip: tooltip.map(str::to_string),
    };
    assert!(b.apply("link", vec![link(8, 11, "https://www.example.com/", None)]), "{:?}", b.steps);
    assert!(b.apply("tip", vec![link(13, 18, "https://www.example.com/a?b=1&c=2", Some("안내 \"문서\""))]), "{:?}", b.steps);
    assert!(!b.apply("inside a link", vec![link(9, 12, "https://x.example/", None)]));
    assert!(!b.apply("empty", vec![link(3, 3, "https://x.example/", None)]));
    assert!(!b.apply("spaces", vec![link(0, 2, "https://x.example/a b", None)]));
    assert!(b.apply("edit after", vec![Operation::ReplaceText { range: TextRange { paragraph_id: "p".into(), start: 0, end: 3 }, text: "더 많은".into() }]), "{:?}", b.steps);
    let (xml, reopened) = saved_document_xml(&b);
    let rels = saved_part(&b, "word/_rels/document.xml.rels").unwrap();
    let id_of = |target: &str| {
        let at = rels.find(&format!(r#"Target="{target}""#)).unwrap_or_else(|| panic!("{target} in {rels}"));
        let tag = &rels[rels[..at].rfind('<').unwrap()..at + rels[at..].find('>').unwrap()];
        assert!(tag.contains(r#"TargetMode="External""#) && tag.contains("/relationships/hyperlink\""), "{tag}");
        tag.split("Id=\"").nth(1).unwrap().split('"').next().unwrap().to_string()
    };
    let first = id_of("https://www.example.com/");
    let second = id_of("https://www.example.com/a?b=1&amp;c=2");
    assert!(xml.contains(&format!(r#"<w:hyperlink r:id="{first}" w:history="1"><w:r><w:rPr><w:rStyle w:val="Hyperlink"/></w:rPr>"#)), "{xml}");
    assert!(xml.contains(&format!(r#"<w:hyperlink r:id="{second}" w:tooltip="안내 &quot;문서&quot;" w:history="1">"#)), "{xml}");
    assert_eq!(paragraph_texts(&reopened)[0], "더 많은 내용은 누리집과 안내 문서를 보세요.");
    assert!(!xml.contains("dltRange"), "{xml}");
}

/// An edit of the left indent alone, on a paragraph read from a file, is saved: the canonical form leaves the indent out, so
/// the writer copied the original paragraph (record 368, found with 들여쓰기 on a list's first item).
#[test]
fn a_left_indent_alone_on_a_file_paragraph_is_saved() {
    let product = Product::new();
    let mut b = Builder::new(&product, "들여쓰기", None);
    assert!(b.append("body", vec![FlowBlock::Paragraph(para("pp", "들여쓸 문단"))]), "{:?}", b.steps);
    let bytes = b.product.save(&b.artifact, &b.assets).unwrap();
    b.artifact = b.product.open(&bytes, &b.assets).unwrap();
    let id = b.doc().sections.iter().flat_map(|s| &s.blocks).find_map(|block| match block {
        FlowBlock::Paragraph(p) if p.runs.iter().map(|r| r.text.as_str()).collect::<String>() == "들여쓸 문단" => Some(p.id.clone()),
        _ => None,
    }).expect("the paragraph");
    assert!(b.apply("들여쓰기", vec![Operation::ListIndent { paragraph_id: id, step: 1, selection: Vec::new() }]), "{:?}", b.steps);
    let (xml, reopened) = saved_document_xml(&b);
    assert!(paragraph_xml(&xml, "들여쓸 문단").contains(r#"w:left="720""#), "{}", paragraph_xml(&xml, "들여쓸 문단"));
    let left = |doc: &FlowDocument| doc.sections.iter().flat_map(|s| &s.blocks).filter_map(|block| match block {
        FlowBlock::Paragraph(p) => Some(p.format.left_indent),
        _ => None,
    }).collect::<Vec<_>>();
    assert_eq!(left(&reopened), left(b.doc()));
}

/// A paragraph of the product's document, saved and opened again: the builder, and the id of the paragraph with `text`.
fn reopened_with<'a>(product: &'a Product, paragraph: Paragraph) -> (Builder<'a>, String) {
    let mut b = Builder::new(product, "저장 확인", None);
    let text: String = paragraph.runs.iter().map(|r| r.text.as_str()).collect();
    assert!(b.append("body", vec![FlowBlock::Paragraph(paragraph)]), "{:?}", b.steps);
    let bytes = b.product.save(&b.artifact, &b.assets).unwrap();
    b.artifact = b.product.open(&bytes, &b.assets).unwrap();
    let id = find_text(b.doc(), &text).expect("the paragraph").id;
    (b, id)
}

/// The first paragraph of `doc` (in a table cell too) whose text is `text`.
fn find_text(doc: &FlowDocument, text: &str) -> Option<Paragraph> {
    let mut found = None;
    flow::tree::for_each_paragraph(doc, |p| {
        if found.is_none() && p.runs.iter().map(|r| r.text.as_str()).collect::<String>() == text {
            found = Some(p.clone());
        }
    });
    found
}

/// 글꼴 상자의 한글 글꼴 on the whole of a one-run paragraph read from a file is saved: the canonical form had no East Asian
/// face, so the writer kept the original paragraph (record 369).
#[test]
fn an_east_asian_font_alone_on_a_file_run_is_saved() {
    let product = Product::new();
    let (mut b, id) = reopened_with(&product, para("ea", "한글 글꼴 문단"));
    let end = "한글 글꼴 문단".chars().count() as u32;
    let patch = StylePatch { east_asia_family: Some("바탕".into()), ..Default::default() };
    assert!(b.apply("한글 글꼴", vec![Operation::SetTextStyleRange { range: TextRange { paragraph_id: id, start: 0, end }, patch }]), "{:?}", b.steps);
    let (xml, reopened) = saved_document_xml(&b);
    assert!(paragraph_xml(&xml, "한글 글꼴 문단").contains(r#"w:eastAsia="바탕""#), "{}", paragraph_xml(&xml, "한글 글꼴 문단"));
    let face = |doc: &FlowDocument| find_text(doc, "한글 글꼴 문단").map(|p| p.runs[0].style.east_asia_family.clone());
    assert_eq!(face(&reopened), Some(Some("바탕".into())));
    assert_eq!(face(&reopened), face(b.doc()), "the model reads back as written");
}

/// 줄 간격 '고정' to '최소' at the same pitch, on a paragraph read from a file, is saved: the canonical form had no line rule
/// (record 369).
#[test]
fn a_line_rule_alone_on_a_file_paragraph_is_saved() {
    let product = Product::new();
    let mut exact = para("lr", "줄 간격 규칙 문단");
    exact.format.line_spacing = 20 * EMU_PER_PT;
    exact.format.line_spacing_percent = None;
    exact.format.line_rule = Some(LineRule::Exact);
    let (mut b, id) = reopened_with(&product, exact);
    let mut format = find_text(b.doc(), "줄 간격 규칙 문단").unwrap().format.clone();
    assert_eq!((format.line_spacing, format.line_rule), (20 * EMU_PER_PT, None), "exact is read as no rule");
    format.line_rule = Some(LineRule::AtLeast);
    assert!(b.apply("최소", vec![Operation::SetParagraphFormat { paragraph_id: id, format }]), "{:?}", b.steps);
    let (xml, reopened) = saved_document_xml(&b);
    assert!(paragraph_xml(&xml, "줄 간격 규칙 문단").contains(r#"w:lineRule="atLeast""#), "{}", paragraph_xml(&xml, "줄 간격 규칙 문단"));
    let rule = |doc: &FlowDocument| find_text(doc, "줄 간격 규칙 문단").map(|p| (p.format.line_spacing, p.format.line_rule));
    assert_eq!(rule(&reopened), Some((20 * EMU_PER_PT, Some(LineRule::AtLeast))));
}

/// 오른쪽 들여쓰기 alone on a paragraph read from a file is saved and reads back as the model (record 369; the left side: 368).
#[test]
fn a_right_indent_alone_on_a_file_paragraph_is_saved() {
    let product = Product::new();
    let (mut b, id) = reopened_with(&product, para("ri", "오른쪽 들여쓰기 문단"));
    let mut format = find_text(b.doc(), "오른쪽 들여쓰기 문단").unwrap().format.clone();
    format.right_indent = 18 * EMU_PER_PT;
    // The model holds the pitch of a percentage as well; the request gives one of them.
    if format.line_spacing_percent.is_some() {
        format.line_spacing = 0;
    }
    assert!(b.apply("오른쪽", vec![Operation::SetParagraphFormat { paragraph_id: id, format }]), "{:?}", b.steps);
    let (xml, reopened) = saved_document_xml(&b);
    assert!(paragraph_xml(&xml, "오른쪽 들여쓰기 문단").contains(r#"w:right="360""#), "{}", paragraph_xml(&xml, "오른쪽 들여쓰기 문단"));
    assert_eq!(find_text(&reopened, "오른쪽 들여쓰기 문단").map(|p| p.format.right_indent), Some(18 * EMU_PER_PT));
}

/// The paragraphs (`<w:p …</w:p>`, outermost) of a `document.xml`.
fn paragraph_xmls(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(at) = rest.find("<w:p>").into_iter().chain(rest.find("<w:p ")).min() {
        let end = rest[at..].find("</w:p>").map(|e| at + e + 6).unwrap_or(rest.len());
        out.push(rest[at..end].to_string());
        rest = &rest[end..];
    }
    out
}

/// The canonical form carries the East Asian face, an at-least pitch and the side indents (records 368, 369); paragraphs
/// with them that an edit does not touch are still copied from the file byte for byte, and a save without edits keeps
/// `document.xml`.
#[test]
fn untouched_paragraphs_with_the_new_canonical_fields_keep_their_bytes() {
    let product = Product::new();
    let mut b = Builder::new(&product, "그대로", None);
    let mut blocks = vec![FlowBlock::Paragraph(para("edit", "고칠 문단"))];
    let mut at_least = para("al", "최소 줄 간격 문단");
    at_least.format.line_spacing_percent = None;
    at_least.format.line_spacing = 24 * EMU_PER_PT;
    at_least.format.line_rule = Some(LineRule::AtLeast);
    let mut indented = para("ind", "양쪽 들여쓰기 문단");
    indented.format.left_indent = 15 * EMU_PER_MM;
    indented.format.right_indent = 10 * EMU_PER_MM;
    indented.format.indent = -5 * EMU_PER_MM;
    blocks.extend([at_least, indented, para("ea", "가나다 ABC 한글 글꼴")].into_iter().map(FlowBlock::Paragraph));
    for i in 0..3 {
        blocks.push(FlowBlock::Paragraph(para(&format!("l{i}"), &format!("목록 항목 {i}"))));
    }
    blocks.push(FlowBlock::Table(table("t", &[60, 60], vec![vec![cell("셀 하나"), cell("셀 둘")]])));
    assert!(b.append("body", blocks), "{:?}", b.steps);
    let patch = StylePatch { font_family: Some("바탕".into()), east_asia_family: Some("바탕".into()), ..Default::default() };
    assert!(b.apply("한글 글꼴", vec![Operation::SetTextStyleRange { range: TextRange { paragraph_id: "ea".into(), start: 0, end: 4 }, patch }]), "{:?}", b.steps);
    let items = (0..3).map(|i| Operation::ApplyListTemplate { paragraph_id: format!("l{i}"), template: Some(2), level: 0 }).collect();
    assert!(b.apply("다단계", items), "{:?}", b.steps);
    assert!(b.apply("목록 이동", vec![Operation::ListIndent { paragraph_id: "l0".into(), step: 1, selection: Vec::new() }]), "{:?}", b.steps);
    assert!(b.apply("수준", vec![Operation::ListIndent { paragraph_id: "l1".into(), step: 1, selection: Vec::new() }]), "{:?}", b.steps);
    let first = b.product.save(&b.artifact, &b.assets).unwrap();
    let xml_of = |bytes: &[u8]| String::from_utf8(designllm_package::Package::open(bytes).unwrap().part("word/document.xml").unwrap().to_vec()).unwrap();
    let before = xml_of(&first);
    for needle in [r#"w:eastAsia="바탕""#, r#"w:lineRule="atLeast""#, r#"w:right="567""#, r#"<w:ilvl w:val="1"/>"#] {
        assert!(before.contains(needle), "the file has {needle}: {}", paragraph_xml(&before, "최소 줄 간격 문단"));
    }
    b.artifact = b.product.open(&first, &b.assets).unwrap();
    assert_eq!(xml_of(&b.product.save(&b.artifact, &b.assets).unwrap()), before, "a save without edits keeps document.xml");
    let id = find_text(b.doc(), "고칠 문단").expect("the paragraph").id;
    assert!(b.apply("고침", vec![Operation::ReplaceText { range: TextRange { paragraph_id: id, start: 0, end: 2 }, text: "바꾼".into() }]), "{:?}", b.steps);
    let after = xml_of(&b.product.save(&b.artifact, &b.assets).unwrap());
    let (old, new) = (paragraph_xmls(&before), paragraph_xmls(&after));
    assert_eq!(old.len(), new.len());
    let changed: Vec<usize> = (0..old.len()).filter(|&i| old[i] != new[i]).collect();
    assert_eq!(changed.len(), 1, "only the edited paragraph is written again: {changed:?}");
    assert!(new[changed[0]].contains("바꾼 문단"));
}

/// 각주 및 미주 > 미주 위치 구역 끝 writes Word's `<w:pos w:val="sectEnd"/>` first in the settings' `w:endnotePr`, and the
/// layout places each section's endnotes, under their own separator, at the end of that section: with a next-page break the
/// first section's endnote is on page 1 and the second's on page 2 (Word: both 34.5 pt below the last body line); 문서 끝 takes
/// `w:pos` out and both endnotes go to the end of the document (record 440, docs/office/word-endnote-section-end.md).
#[test]
fn endnotes_at_the_end_of_each_section_are_written_and_placed_as_word_does() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    let paragraphs = ["One a.", "One b.", "Two a.", "Two b."].iter().enumerate().map(|(i, t)| FlowBlock::Paragraph(para(&format!("p{i}"), t))).collect();
    assert!(b.append("body", paragraphs));
    assert!(b.apply("note one", vec![endnote("p0", 6, "Note one")]), "{:?}", b.steps);
    assert!(b.apply("note two", vec![endnote("p2", 6, "Note two")]), "{:?}", b.steps);
    let section = b.section(0);
    let index = b.doc().sections[0].blocks.iter().position(|block| matches!(block, FlowBlock::Paragraph(p) if p.id == "p2")).expect("p2") as u32;
    assert!(b.apply("section break", vec![Operation::InsertSectionBreak { section_id: section, index }]), "{:?}", b.steps);
    // The page of each line holding `text`, in reading order.
    let pages_of = |b: &Builder<'_>, text: &str| -> Vec<usize> {
        let layout = product.layout(&b.artifact, &b.assets).unwrap();
        layout.pages.iter().enumerate().filter(|(_, p)| page_lines(&p.primitives).iter().any(|l| l.contains(text))).map(|(i, _)| i).collect()
    };
    assert_eq!((pages_of(&b, "Note one"), pages_of(&b, "Note two")), (vec![1], vec![1]), "at the end of the document by default");
    assert!(!b.apply("already at the end", vec![Operation::SetEndnotePosition { section_end: false }]));
    assert!(b.apply("section end", vec![Operation::SetEndnotePosition { section_end: true }]), "{:?}", b.steps);
    assert_eq!((pages_of(&b, "Note one"), pages_of(&b, "Note two")), (vec![0], vec![1]), "each section's endnote at its end");
    let settings = saved_part(&b, "word/settings.xml").unwrap();
    assert!(settings.contains(r#"<w:endnotePr><w:pos w:val="sectEnd"/>"#), "{settings}");
    let layout = product.layout(&b.artifact, &b.assets).unwrap();
    let lines = |page: usize| -> usize { layout.pages[page].primitives.iter().filter(|p| matches!(p, Primitive::Line { node_id, .. } if node_id.starts_with("endnote-separator"))).count() };
    assert_eq!((lines(0), lines(1)), (1, 1), "a separator over each section's endnotes");
    let bytes = product.save(&b.artifact, &b.assets).unwrap();
    let assets = Assets::default();
    let reopened = product.open(&bytes, &assets).unwrap();
    let first_page = product.layout(&reopened, &assets).unwrap().pages[0].primitives.clone();
    assert!(page_lines(&first_page).iter().any(|l| l.contains("Note one")), "the reopened file places them so");
    if let Some(dir) = std::env::var_os("DLT_ENDNOTE_OUT") {
        std::fs::write(std::path::Path::new(&dir).join("endnotes_section_end.docx"), &bytes).unwrap();
    }
    assert!(b.apply("document end", vec![Operation::SetEndnotePosition { section_end: false }]), "{:?}", b.steps);
    assert_eq!(pages_of(&b, "Note one"), vec![1], "back at the end of the document");
    assert!(!saved_part(&b, "word/settings.xml").unwrap().contains("sectEnd"));
}

/// 디자인 > 페이지 색, 워터마크, 페이지 테두리 write the document as it stands: a paragraph put in after the document was made
/// stays through each of them and is in the saved file (record 442; before, they rewrote the package the document was opened
/// from and dropped the edits made since).
#[test]
fn design_package_operations_keep_the_edits_made_since_opening() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    assert!(b.append("body", vec![FlowBlock::Paragraph(para("a", "Alpha beta."))]));
    let border = designllm_contracts::PageBorder { style: "single".into(), size: 4, color: None, space: 24, from_text: false };
    for (name, operation) in [
        ("page colour", Operation::SetPageColor { color: Some("FFFF00".into()) }),
        ("watermark", Operation::SetWatermark { text: Some("초안".into()), horizontal: false }),
        ("page border", Operation::SetPageBorders { border: Some(border) }),
    ] {
        assert!(b.apply(name, vec![operation]), "{name}: {:?}", b.steps);
        assert!(paragraph_texts(b.doc()).iter().any(|t| t == "Alpha beta."), "{name} keeps the paragraph: {:?}", paragraph_texts(b.doc()));
    }
    let document = saved_part(&b, "word/document.xml").unwrap();
    assert!(document.contains("Alpha beta.") && document.contains("<w:background ") && document.contains("<w:pgBorders "), "{document}");
    if let Some(dir) = std::env::var_os("DLT_DESIGN_OUT") {
        std::fs::write(std::path::Path::new(&dir).join("design_after_edit.docx"), b.product.save(&b.artifact, &b.assets).unwrap()).unwrap();
    }
}

/// Captions of a picture in a table cell and of a table in a table cell go in that cell, below or above it, as Word puts a
/// cell picture's caption (the picture's paragraph keeps with a caption below); a caption number format sets the `\*` switch
/// of the new field and of the label's captions already there, which are numbered again in it (record 441,
/// docs/office/word-caption-more.md).
#[test]
fn created_captions_in_cells_and_number_formats_are_written_as_word_does() {
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    let mut held = cell("x");
    held.blocks = vec![b.picture("pic", 40, 20, 30, 90, "left")];
    let mut nest = cell("y");
    nest.blocks = vec![FlowBlock::Table(table("inner", &[20, 20], vec![vec![cell("n1"), cell("n2")]]))];
    let grid = table("tbl", &[50, 50], vec![vec![held, cell("b")], vec![cell("c"), nest]]);
    assert!(b.append("body", vec![FlowBlock::Paragraph(para("a", "Alpha beta.")), FlowBlock::Table(grid), FlowBlock::Paragraph(para("e", "End."))]));
    let outer = |b: &Builder<'_>| -> Table {
        b.doc().sections[0].blocks.iter().find_map(|block| match block {
            FlowBlock::Table(t) => Some(t.clone()),
            _ => None,
        })
        .expect("the table")
    };
    let texts = |blocks: &[FlowBlock]| -> Vec<String> {
        blocks
            .iter()
            .map(|block| match block {
                FlowBlock::Paragraph(p) => p.runs.iter().map(|r| r.text.as_str()).collect(),
                FlowBlock::Table(_) => "[table]".into(),
                FlowBlock::Image(_) => "[picture]".into(),
                FlowBlock::Opaque { .. } => "[opaque]".into(),
            })
            .collect()
    };
    let caption = |target: String, label: &str, above: bool, number_format: Option<&str>| Operation::InsertCaption {
        target_id: target,
        offset: 0,
        label: label.into(),
        title: String::new(),
        above,
        exclude_label: false,
        number_format: number_format.map(str::to_owned),
    };
    let picture = outer(&b).rows[0][0].blocks.iter().find_map(|block| match block {
        FlowBlock::Image(n) => Some(n.id.clone()),
        _ => None,
    });
    assert!(b.apply("cell picture below", vec![caption(picture.expect("the cell picture"), "그림", false, None)]), "{:?}", b.steps);
    assert!(!b.apply("unknown format", vec![caption(id_of_text(&b, "End."), "그림", false, Some("HEX"))]));
    let inner = outer(&b).rows[1][1].blocks.iter().find_map(|block| match block {
        FlowBlock::Table(t) => Some(t.id.clone()),
        _ => None,
    });
    assert!(b.apply("inner table above", vec![caption(inner.expect("the inner table"), "표", true, Some("ROMAN"))]), "{:?}", b.steps);
    assert!(b.apply("caret, alphabetic", vec![caption(id_of_text(&b, "End."), "그림", false, Some("alphabetic"))]), "{:?}", b.steps);
    let grid = outer(&b);
    assert_eq!(texts(&grid.rows[0][0].blocks), ["[picture]", "그림 a"], "the caption below the picture, in its cell, in the new format");
    // The cell ends with the empty paragraph Word requires after a table in a cell.
    assert_eq!(texts(&grid.rows[1][1].blocks), ["표 I", "[table]", ""], "the caption above the inner table, in its cell");
    assert!(paragraph_texts(b.doc()).iter().any(|t| t == "그림 bEnd."), "{:?}", paragraph_texts(b.doc()));
    let document = saved_part(&b, "word/document.xml").unwrap();
    assert!(document.contains(r#"<w:instrText xml:space="preserve"> SEQ 그림 \* alphabetic </w:instrText>"#), "{document}");
    assert!(!document.contains(r#"SEQ 그림 \* ARABIC"#), "the first 그림 caption takes the new format: {document}");
    assert!(document.contains(r#"<w:instrText xml:space="preserve"> SEQ 표 \* ROMAN </w:instrText>"#), "{document}");
    let cell_xml = &document[document.find("<w:tc>").unwrap()..document.find("</w:tc>").unwrap()];
    assert!(cell_xml.contains("<w:keepNext/>") && cell_xml.contains(r#"<w:pStyle w:val="Caption"/>"#), "the picture's paragraph keeps with its caption: {cell_xml}");
    let bytes = product.save(&b.artifact, &b.assets).unwrap();
    let assets = Assets::default();
    let reopened = product.open(&bytes, &assets).unwrap();
    assert!(paragraph_texts(document_of(&reopened).unwrap()).iter().any(|t| t == "그림 a"), "the reopened file keeps the captions");
    if let Some(dir) = std::env::var_os("DLT_CAPTION_OUT") {
        std::fs::write(std::path::Path::new(&dir).join("captions_in_cells.docx"), &bytes).unwrap();
    }
}

/// The id of the paragraph whose text is `text`.
fn id_of_text(b: &Builder<'_>, text: &str) -> String {
    let mut id = None;
    flow::tree::for_each_paragraph(b.doc(), |p| {
        if id.is_none() && p.runs.iter().map(|r| r.text.as_str()).collect::<String>() == text {
            id = Some(p.id.clone());
        }
    });
    id.expect(text)
}

/// 삽입 > 도형 writes Word's rectangle, oval, line and arrow (record 470, docs/office/word-shapes-insert.md): a `wp:anchor` in
/// front of the text named as Korean Word names it, the `wps:wsp` with no fill or line of its own and Word's `wps:style`, the
/// VML fallback; the layout draws them from the style in the theme's accent 1 (the rectangle and oval filled, with a 1 pt
/// darker outline; the lines 0.5 pt, the arrow with its head); the reopened file keeps them.
#[test]
fn created_shapes_are_written_and_drawn_as_word_does() {
    use designllm_contracts::ShapeKind;
    let product = Product::new();
    let mut b = Builder::new(&product, "t", None);
    assert!(b.append("body", vec![FlowBlock::Paragraph(para("a", "Alpha beta.")), FlowBlock::Paragraph(para("e", "End."))]));
    let pt = EMU_PER_PT;
    // The paragraph's text takes the anchors' places once a shape is in: its id is taken before.
    let alpha = id_of_text(&b, "Alpha beta.");
    let shape = |_b: &Builder<'_>, shape: ShapeKind, height: i64, left: i64| Operation::InsertShape {
        paragraph_id: alpha.clone(),
        offset: 0,
        shape,
        width: 144 * pt,
        height,
        left,
        top: 0,
    };
    assert!(!b.apply("flat rectangle", vec![shape(&b, ShapeKind::Rectangle, 0, 0)]));
    for (kind, height, left) in [(ShapeKind::Rectangle, 72 * pt, 0), (ShapeKind::Ellipse, 72 * pt, 160 * pt), (ShapeKind::Line, 0, 0), (ShapeKind::Arrow, 72 * pt, 160 * pt)] {
        let op = shape(&b, kind, height, left);
        assert!(b.apply("shape", vec![op]), "{kind:?}: {:?}", b.steps);
    }
    let document = saved_part(&b, "word/document.xml").unwrap();
    for name in ["직사각형 1", "타원 2", "직선 연결선 3", "직선 연결선 4"] {
        assert!(document.contains(&format!(r#"name="{name}"/>"#)), "{name}: {document}");
    }
    assert!(document.contains(r#"<wp:effectExtent l="0" t="0" r="76200" b="57150"/><wp:wrapNone/><wp:docPr id="4""#), "{document}");
    assert!(document.contains(r#"<a:prstGeom prst="ellipse"><a:avLst/></a:prstGeom></wps:spPr><wps:style><a:lnRef idx="2"><a:schemeClr val="accent1"><a:shade val="50000"/></a:schemeClr></a:lnRef>"#), "{document}");
    assert!(document.contains(r#"<a:prstGeom prst="line"><a:avLst/></a:prstGeom><a:ln><a:tailEnd type="triangle"/></a:ln></wps:spPr>"#), "{document}");
    assert!(document.contains(r##"<v:rect id="직사각형 1" o:spid="_x0000_s1026""##) && document.contains(r##"fillcolor="#4472c4 [3204]" strokecolor="#1f3763 [1604]" strokeweight="1pt""##), "{document}");
    assert!(document.contains("<v:oval ") && document.contains(r#"<v:stroke endarrow="block" joinstyle="miter"/></v:line>"#), "{document}");
    for z in [251_659_264, 251_660_288, 251_661_312, 251_662_336] {
        assert!(document.contains(&format!(r#"relativeHeight="{z}""#)), "{z}");
    }
    let layout = product.layout(&b.artifact, &b.assets).unwrap();
    let page = &layout.pages[0].primitives;
    let shapes: Vec<(&str, &str, &str, i64)> = page
        .iter()
        .filter_map(|p| match p {
            Primitive::Shape { shape, style, .. } if shape == "rect" || shape == "ellipse" => Some((shape.as_str(), style.fill.as_str(), style.stroke.as_str(), style.stroke_width)),
            _ => None,
        })
        .filter(|(_, fill, _, _)| *fill == "#4472C4")
        .collect();
    assert_eq!(shapes.len(), 2, "{shapes:?}");
    assert!(shapes.iter().all(|(_, _, stroke, width)| stroke.starts_with("#2F52") && *width == 12_700), "accent 1 shaded 50 %, 1 pt: {shapes:?}");
    let mut lines: Vec<(Rect, bool, i64)> = page
        .iter()
        .filter_map(|p| match p {
            Primitive::Line { from, to, style, arrow, .. } if style.stroke == "#4472C4" => {
                Some((Rect { x: from.x, y: from.y, width: to.x - from.x, height: to.y - from.y }, *arrow, style.stroke_width))
            }
            _ => None,
        })
        .collect();
    lines.sort_by_key(|(at, _, _)| at.x);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!((lines[0].0.width, lines[0].0.height, lines[0].1, lines[0].2), (144 * pt, 0, false, 6_350), "a flat 0.5 pt line");
    assert_eq!((lines[1].0.width, lines[1].0.height, lines[1].1), (144 * pt, 72 * pt, true), "the arrow down to the right, with its head");
    assert_eq!(lines[1].0.x - lines[0].0.x, 160 * pt, "the arrow 160 pt right of the line");
    let bytes = product.save(&b.artifact, &b.assets).unwrap();
    if let Some(dir) = std::env::var_os("DLT_SHAPE_OUT") {
        std::fs::write(std::path::Path::new(&dir).join("created_shapes.docx"), &bytes).unwrap();
    }
    let assets = Assets::default();
    let reopened = product.open(&bytes, &assets).unwrap();
    let again = designllm_package::Package::open(&product.save(&reopened, &assets).unwrap()).unwrap();
    assert_eq!(String::from_utf8(again.part("word/document.xml").unwrap().to_vec()).unwrap().matches("<wp:anchor ").count(), 4, "the shapes stay");
}
