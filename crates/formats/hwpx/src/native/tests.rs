//! Every package edit is applied, saved, verified and opened again; the text, the ids and the layout are checked after it.
use designllm_contracts::*;
use designllm_flow::tree::block_id;

use crate::hangul_axes::Product;
use crate::template::{blank_package, A4_HEIGHT_HU, A4_WIDTH_HU, DEFAULT_MARGINS_HU};
use crate::HwpxEngine;

const PT: i64 = 12_700;

/// A document under edit.
struct Doc {
    product: Product,
    artifact: Artifact,
}

impl Doc {
    fn open(bytes: &[u8]) -> Self {
        let product = Product::new();
        let artifact = product.open(bytes).unwrap();
        Doc { product, artifact }
    }

    /// The blank document of the product with a paragraph for each of `texts`.
    fn of(texts: &[&str]) -> Self {
        let mut doc = Doc::open(&blank_package(A4_WIDTH_HU, A4_HEIGHT_HU, DEFAULT_MARGINS_HU).unwrap());
        let section_id = doc.flow().sections[0].id.clone();
        let paragraph = |text: &str| FlowBlock::Paragraph(Paragraph { id: new_id(), runs: vec![TextRun::new(new_id(), text)], style_ref: None, format: ParagraphFormat::default() });
        let first = block_id(&doc.flow().sections[0].blocks[0]).to_string();
        let mut ops = vec![Operation::ReplaceText { range: range(&first, 0, 0), text: texts[0].into() }];
        ops.extend(texts[1..].iter().enumerate().map(|(i, text)| Operation::InsertFlowBlock { section_id: section_id.clone(), index: i as u32 + 1, block: paragraph(text) }));
        doc.apply(ops);
        doc
    }

    /// A paragraph, a table of empty cells, and a paragraph.
    fn table(rows: usize, columns: usize) -> Self {
        let mut doc = Doc::of(&["앞 문단", "뒤 문단"]);
        let paragraph = || FlowBlock::Paragraph(Paragraph { id: new_id(), runs: Vec::new(), style_ref: None, format: ParagraphFormat::default() });
        let cell = || TableCell { fill: None, vertical_align: None, padding: Default::default(), id: new_id(), blocks: vec![paragraph()], column_span: 1, row_span: 1 };
        let table = Table { id: new_id(), column_widths: vec![2_540_000; columns], rows: (0..rows).map(|_| (0..columns).map(|_| cell()).collect()).collect(), style: Style::default() };
        let section_id = doc.flow().sections[0].id.clone();
        let id = table.id.clone();
        doc.apply(vec![Operation::InsertFlowBlock { section_id, index: 1, block: FlowBlock::Table(table) }]);
        let texts = (0..rows).flat_map(|r| (0..columns).map(move |c| (r, c)));
        doc.apply(texts.map(|(row, column)| edit(&id, OfficeEdit::TableText { row: row as u32, column: column as u32, text: format!("{row}{column}") })).collect());
        doc
    }

    fn flow(&self) -> &FlowDocument {
        crate::body(&self.artifact).unwrap()
    }

    fn id(&self, index: usize) -> String {
        block_id(&self.flow().sections[0].blocks[index]).to_string()
    }

    fn the_table(&self) -> &Table {
        self.flow().sections[0].blocks.iter().find_map(|b| if let FlowBlock::Table(t) = b { Some(t) } else { None }).unwrap()
    }

    fn try_apply(&mut self, ops: Vec<Operation>) -> DltResult<PreparedChange> {
        let prepared = HwpxEngine.prepare_change(&self.artifact, &ops, &self.product.ctx())?;
        self.artifact = prepared.artifact.clone();
        Ok(prepared)
    }

    fn apply(&mut self, ops: Vec<Operation>) -> PreparedChange {
        self.try_apply(ops).unwrap_or_else(|e| panic!("{}", e.message))
    }

    fn refused(&mut self, op: Operation) -> String {
        let before = serde_json::to_string(&self.artifact).unwrap();
        let error = self.try_apply(vec![op]).expect_err("the edit is refused").message;
        assert_eq!(serde_json::to_string(&self.artifact).unwrap(), before);
        error
    }

    /// Saves and verifies the document, and opens it again: the text and the shape of it are those of the document.
    fn save(&self) -> (Vec<u8>, Doc) {
        let ctx = self.product.ctx();
        let saved = HwpxEngine.encode_native(&self.artifact, &ctx).unwrap();
        let report = HwpxEngine.verify_saved(&self.artifact, &saved.bytes, &ctx).unwrap();
        let blocking: Vec<&str> = saved.diagnostics.iter().chain(&report.diagnostics).filter(|d| d.blocking).map(|d| d.message.as_str()).collect();
        assert!(blocking.is_empty(), "{blocking:?}");
        let reopened = Doc::open(&saved.bytes);
        assert_eq!(outline(reopened.flow()), outline(self.flow()));
        assert_eq!(drawn(&reopened.scene()), drawn(&self.scene()));
        (saved.bytes, reopened)
    }

    fn scene(&self) -> RenderScene {
        HwpxEngine.layout(&self.artifact, &self.product.ctx()).unwrap()
    }

    /// The first section of the saved file.
    fn xml(&self) -> String {
        part(&self.save().0, "Contents/section0.xml")
    }
}

fn part(bytes: &[u8], name: &str) -> String {
    let package = designllm_package::Package::open(bytes).unwrap();
    String::from_utf8(package.part(name).unwrap().to_vec()).unwrap()
}

fn range(id: &str, start: u32, end: u32) -> TextRange {
    TextRange { paragraph_id: id.into(), start, end }
}

fn edit(id: &str, edit: OfficeEdit) -> Operation {
    Operation::EditOfficeObject { object_id: id.into(), edit }
}

fn text(p: &Paragraph) -> String {
    designllm_flow::LogicalParagraph::new(p).text
}

/// The kinds, texts, spans, alignments and colours of the blocks, without ids.
fn outline(flow: &FlowDocument) -> Vec<String> {
    fn walk(blocks: &[FlowBlock], out: &mut Vec<String>) {
        for block in blocks {
            match block {
                FlowBlock::Paragraph(p) => out.push(text(p)),
                FlowBlock::Table(t) => {
                    out.push(format!("table {:?}", t.column_widths));
                    for (r, row) in t.rows.iter().enumerate() {
                        for cell in row {
                            out.push(format!("cell {r} {}x{} {:?} {:?}", cell.row_span, cell.column_span, cell.vertical_align, cell.fill));
                            walk(&cell.blocks, out);
                        }
                    }
                }
                other => out.push(format!("other {}", matches!(other, FlowBlock::Image(_)))),
            }
        }
    }
    let mut out = Vec::new();
    flow.sections.iter().for_each(|s| walk(&s.blocks, &mut out));
    out
}

/// Everything drawn, without ids.
fn drawn(scene: &RenderScene) -> Vec<String> {
    scene.pages.iter().enumerate().flat_map(|(page, p)| p.primitives.iter().map(move |primitive| match primitive {
        Primitive::Text { origin, text, .. } => format!("{page} text {text} {origin:?}"),
        Primitive::Shape { bounds, shape, style, .. } => format!("{page} {shape} {bounds:?} {} {}", style.fill, style.stroke),
        Primitive::Line { from, to, arrow, .. } => format!("{page} line {from:?} {to:?} {arrow}"),
        Primitive::Path { bounds, .. } => format!("{page} path {bounds:?}"),
        Primitive::Image { bounds, .. } => format!("{page} image {bounds:?}"),
    })).collect()
}

/// The texts of a page from the top down, the pieces of a line joined.
fn lines(scene: &RenderScene, page: usize) -> Vec<String> {
    let mut lines: std::collections::BTreeMap<i64, Vec<(i64, &str)>> = Default::default();
    for primitive in &scene.pages[page].primitives {
        if let Primitive::Text { origin, text, .. } = primitive {
            lines.entry(origin.y).or_default().push((origin.x, text));
        }
    }
    lines.into_values().map(|mut line| { line.sort(); line.into_iter().map(|(_, text)| text).collect() }).collect()
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/page_stories").join(name)).unwrap()
}

#[test]
fn memory_audit_mixed_hwpx_edits_preserve_order_and_identity() {
    let mut doc = Doc::of(&["가나다라", "둘째"]);
    let (first, second) = (doc.id(0), doc.id(1));
    let id = doc.artifact.id.clone();
    let change = doc.apply(vec![
        replace(&first, 0, 1, "첫"),
        Operation::InsertFootnote { paragraph_id: first.clone(), offset: 2, text: "각주".into() },
        replace(&second, 0, 2, "마지막"),
    ]);
    assert_eq!(doc.artifact.id, id);
    assert_eq!(change.changed_ids.iter().filter(|value| **value == first).count(), 1);
    assert!(change.changed_ids.contains(&second));
    assert_eq!(text_of(&doc, 0), "첫나다라");
    assert_eq!(text_of(&doc, 1), "마지막");
    assert!(doc.xml().contains("각주"));
}

#[test]
fn notes_go_into_the_text_and_are_drawn() {
    let mut doc = Doc::of(&["가나다라", "둘째"]);
    let (first, second) = (doc.id(0), doc.id(1));
    doc.apply(vec![Operation::InsertFootnote { paragraph_id: first.clone(), offset: 2, text: "각주 <글>".into() }]);
    doc.apply(vec![Operation::InsertEndnote { paragraph_id: second.clone(), offset: 2, text: "미주 글".into() }]);
    assert_eq!((doc.id(0), doc.id(1)), (first.clone(), second), "the ids stay");
    let xml = doc.xml();
    assert!(xml.contains("가나</hp:t><hp:ctrl><hp:footNote number=\"1\""), "{xml}");
    assert!(xml.contains("각주 &lt;글&gt;") && xml.contains("<hp:endNote number=\"1\""));
    let drawn: Vec<String> = (0..doc.scene().pages.len()).flat_map(|page| lines(&doc.scene(), page)).collect();
    assert!(drawn.iter().any(|line| line.contains("각주 <글>")) && drawn.iter().any(|line| line.contains("미주 글")), "{drawn:?}");
    // A second note before the first one, and an edit of the text around them.
    doc.apply(vec![Operation::InsertFootnote { paragraph_id: first.clone(), offset: 1, text: "먼저".into() }, Operation::ReplaceText { range: range(&first, 0, 0), text: "새 ".into() }]);
    assert_eq!(text_of(&doc, 0), "새 가나다라");
    let xml = doc.xml();
    let (a, b) = (xml.find("먼저").unwrap(), xml.find("각주 &lt;").unwrap());
    assert!(a < b);
    let drawn = lines(&doc.scene(), 0);
    let notes: Vec<&String> = drawn.iter().filter(|line| line.contains("먼저") || line.contains("각주 <")).collect();
    assert!(notes[0].starts_with('1') && notes[1].starts_with('2'), "{notes:?}");
    assert!(doc.refused(Operation::InsertFootnote { paragraph_id: first, offset: 99, text: "x".into() }).contains("past the end"));
}

/// The ids and texts of the paragraphs of a cell.
fn content(cell: &TableCell) -> Vec<(String, String)> {
    cell.blocks.iter().map(|b| if let FlowBlock::Paragraph(p) = b { (p.id.clone(), text(p)) } else { panic!("no paragraph") }).collect()
}

fn text_of(doc: &Doc, block: usize) -> String {
    match &doc.flow().sections[0].blocks[block] {
        FlowBlock::Paragraph(p) => text(p),
        _ => panic!("no paragraph"),
    }
}

#[test]
fn a_note_joins_the_notes_of_a_file_of_hangul() {
    let mut doc = Doc::open(&fixture("fn_two-in-line.hwpx"));
    let id = doc.id(0);
    let before = text_of(&doc, 0);
    let end = designllm_flow::LogicalParagraph::new(&paragraph(&doc, 0)).graphemes.len() as u32;
    doc.apply(vec![Operation::InsertFootnote { paragraph_id: id.clone(), offset: end, text: "셋째".into() }]);
    assert_eq!((doc.id(0), text_of(&doc, 0)), (id, before));
    assert!(doc.xml().contains(r#"<hp:footNote number="3" suffixChar="41""#));
    assert!(lines(&doc.scene(), 0).iter().any(|line| line.starts_with('3') && line.contains("셋째")));
}

fn paragraph(doc: &Doc, block: usize) -> Paragraph {
    match &doc.flow().sections[0].blocks[block] {
        FlowBlock::Paragraph(p) => p.clone(),
        _ => panic!("no paragraph"),
    }
}

fn story(section: u32, kind: StoryKind, part: StoryPart, text: &str) -> Operation {
    Operation::SetStoryText { section, kind, part, paragraph: 0, text: text.into(), unlink: false, fields: true }
}

#[test]
fn first_page_visibility_preserves_other_attributes_and_creates_a_missing_element() {
    let bytes = blank_package(A4_WIDTH_HU, A4_HEIGHT_HU, DEFAULT_MARGINS_HU).unwrap();
    for missing in [false, true] {
        let source = crate::character_spacing_tests::replace_part(&bytes, "Contents/section0.xml", |mut xml| {
            if missing {
                let start = xml.find("<hp:visibility ").unwrap();
                let end = start + xml[start..].find("/>").unwrap() + 2;
                xml.replace_range(start..end, "");
                xml
            } else {
                xml.replace("hideFirstMasterPage=\"0\"", "hideFirstMasterPage=\"1\"").replace("hideFirstPageNum=\"0\"", "hideFirstPageNum=\"1\"")
            }
        });
        let mut doc = Doc::open(&source);
        let section = &doc.flow().sections[0];
        let mut setup = section.setup.clone();
        setup.hide_first_header = true;
        setup.columns = Columns { count: 2, spacing: 10 * PT, ..Default::default() };
        doc.apply(vec![Operation::SetPageSetup { section_id: section.id.clone(), setup: setup.clone() }]);
        let (bytes, mut reopened) = doc.save();
        let ArtifactBody::Flow(old) = &mut reopened.artifact.body else { panic!() };
        old.sections[0].setup.hide_first_header = false;
        let (unchanged, reopened) = reopened.save();
        assert!(unchanged == bytes, "older snapshots recover first-page visibility from the native source");
        assert_eq!(serde_json::to_value(&reopened.flow().sections[0].setup).unwrap(), serde_json::to_value(setup).unwrap());
        let xml = part(&bytes, "Contents/section0.xml");
        assert_eq!(xml.matches("<hp:visibility ").count(), 1);
        let kept = u8::from(!missing);
        for name in ["hideFirstPageNum", "hideFirstMasterPage"] { assert!(xml.contains(&format!("{name}=\"{kept}\""))); }
        assert!(xml.contains(r#"border="SHOW_ALL" fill="SHOW_ALL""#));
    }
}

#[test]
fn headers_and_footers_are_made_and_changed() {
    let mut doc = Doc::of(&["본문"]);
    let section = doc.flow().sections[0].id.clone();
    let next = FlowBlock::Paragraph(Paragraph { id: new_id(), runs: vec![TextRun::new(new_id(), "다음")], style_ref: None, format: ParagraphFormat { page_break_before: true, ..Default::default() } });
    doc.apply(vec![Operation::InsertFlowBlock { section_id: section, index: 1, block: next }]);
    doc.apply(vec![story(0, StoryKind::Default, StoryPart::Header, "머리글"), story(0, StoryKind::Default, StoryPart::Footer, "{PAGE} / {NUMPAGES} 쪽")]);
    let xml = doc.xml();
    assert!(xml.contains(r#"applyPageType="BOTH""#) && xml.contains(r#"numType="TOTAL_PAGE""#), "{xml}");
    assert!(xml.find("<hp:colPr").unwrap() < xml.find("<hp:footer").unwrap());
    let scene = doc.scene();
    for (page, footer) in [(0, "1 / 2 쪽"), (1, "2 / 2 쪽")] {
        let lines = lines(&scene, page);
        assert_eq!((lines.first().unwrap().as_str(), lines.last().unwrap().as_str()), ("머리글", footer));
    }
    // A change keeps the one definition; the even pages get their own.
    doc.apply(vec![story(0, StoryKind::Default, StoryPart::Header, "바뀐 글")]);
    assert_eq!(doc.xml().matches("<hp:header ").count(), 1);
    doc.apply(vec![story(0, StoryKind::Even, StoryPart::Header, "짝수 쪽")]);
    let scene = doc.scene();
    assert_eq!((lines(&scene, 0)[0].as_str(), lines(&scene, 1)[0].as_str()), ("바뀐 글", "짝수 쪽"));
    doc.apply(vec![story(0, StoryKind::First, StoryPart::Header, "표지")]);
    let scene = doc.save().1.scene();
    assert_eq!((lines(&scene, 0)[0].as_str(), lines(&scene, 1)[0].as_str()), ("표지", "짝수 쪽"));
    assert!(doc.refused(story(7, StoryKind::Default, StoryPart::Header, "x")).contains("section 7"));
}

#[test]
fn first_story_requires_a_second_page_and_restores_running_fields_after_reflow() {
    use StoryKind::*;
    let header = |kind, text| story(0, kind, StoryPart::Header, text);
    let mut doc = Doc::of(&["ONE"]);
    assert!(doc.refused(header(First, "표지")).contains("page break"));
    doc.apply(vec![header(Default, "본문")]);
    assert!(doc.refused(header(First, "표지")).contains("page break"));
    assert_eq!(lines(&doc.scene(), 0)[0], "본문");
    doc.apply(vec![header(First, "")]);
    assert_eq!(lines(&doc.scene(), 0), ["ONE"]);

    let mut doc = Doc::of(&["본문 줄"; 100]);
    doc.apply(vec![header(Default, "쪽 {PAGE}"), header(First, "표지"), header(First, "새 표지")]);
    let mut doc = doc.save().1;
    let scene = doc.scene();
    assert!(scene.pages.len() >= 3);
    for (page, text) in ["새 표지", "쪽 2", "쪽 3"].iter().enumerate() {
        assert_eq!(lines(&scene, page)[0], *text);
    }
    doc.apply(vec![header(Even, "짝수"), header(Default, "홀수")]);
    let scene = doc.save().1.scene();
    for (page, text) in ["새 표지", "짝수", "홀수"].iter().enumerate() {
        assert_eq!(lines(&scene, page)[0], *text);
    }
}

#[test]
fn first_story_inherits_each_slot_and_leaves_later_changes_intact() {
    use StoryKind::*;
    use StoryPart::*;
    let mut doc = Doc::open(&fixture("hf_sections_odd-over-both.hwpx"));
    doc.apply(vec![story(1, First, Header, "표지"), story(1, First, Footer, "끝")]);
    let scene = doc.save().1.scene();
    assert_eq!(lines(&scene, 0)[0], "앞 구역 머리말");
    assert_eq!(lines(&scene, 2)[0], "표지");
    assert_eq!(lines(&scene, 2).last().unwrap(), "끝");
    assert_eq!(lines(&scene, 3)[0], "앞 구역 머리말");
    assert!(!lines(&scene, 3).contains(&"끝".into()));

    let mut doc = Doc::open(&fixture("hf_change-page-mid.hwpx"));
    doc.apply(vec![story(0, First, Header, "표지"), story(0, Default, Header, "본문")]);
    let scene = doc.save().1.scene();
    for (page, text) in ["표지", "본문", "둘째", "둘째"].iter().enumerate() {
        assert_eq!(lines(&scene, page)[0], *text);
    }
}

#[test]
fn first_story_does_not_use_a_break_on_page_three() {
    let mut doc = Doc::of(&[&"긴 문단 ".repeat(1600), "나중 문단"]);
    let format = ParagraphFormat { page_break_before: true, ..Default::default() };
    doc.apply(vec![Operation::SetParagraphFormat { paragraph_id: doc.id(1), format }]);
    assert!(doc.scene().pages.len() > 2);
    assert!(doc.refused(story(0, StoryKind::First, StoryPart::Header, "표지")).contains("page break"));
}

#[test]
fn a_section_shares_the_header_before_it_or_takes_a_copy() {
    let source = fixture("en_sections_section.hwpx");
    let sections = Doc::open(&source).flow().sections.len();
    assert!(sections > 1);
    let mut doc = Doc::open(&source);
    doc.apply(vec![story(0, StoryKind::Default, StoryPart::Header, "첫 구역")]);
    let shared = doc.apply(vec![story(1, StoryKind::Default, StoryPart::Header, "함께")]);
    assert!(shared.diagnostics.iter().any(|d| d.code == "STORY_SHARED"));
    let (bytes, _) = doc.save();
    assert!(part(&bytes, "Contents/section0.xml").contains("함께") && !part(&bytes, "Contents/section1.xml").contains("함께"));
    let Operation::SetStoryText { section, kind, part: story_part, paragraph, text, fields, .. } = story(1, StoryKind::Default, StoryPart::Header, "둘째만") else { unreachable!() };
    doc.apply(vec![Operation::SetStoryText { section, kind, part: story_part, paragraph, text, unlink: true, fields }]);
    let (bytes, _) = doc.save();
    assert!(part(&bytes, "Contents/section0.xml").contains("함께") && part(&bytes, "Contents/section1.xml").contains("둘째만"));
}

#[test]
fn links_are_written_as_fields_and_read_back() {
    let mut doc = Doc::of(&["누리집 주소"]);
    let id = doc.id(0);
    let url = "https://example.com/a?b=1&c=2;d";
    doc.apply(vec![Operation::InsertHyperlink { range: range(&id, 1, 3), url: url.into(), tooltip: None }]);
    assert_eq!((doc.id(0), text_of(&doc, 0).as_str()), (id.clone(), "누리집 주소"));
    let xml = doc.xml();
    assert!(xml.contains(r"https\://example.com/a\?b=1&amp;c=2\;d;1;0;0;"), "{xml}");
    let p = paragraph(&doc, 0);
    let linked: Vec<(&str, bool, &str)> = p.runs.iter().map(|r| (r.text.as_str(), r.style.underline.unwrap_or(false), r.style.color.as_str())).collect();
    assert_eq!(linked[1], ("리집", true, "#0000FF"), "{linked:?}");
    let header = part(&doc.save().0, "Contents/header.xml");
    assert!(header.contains(r##"<hh:underline type="BOTTOM" shape="SOLID" color="#0000FF"/>"##));
    let links = doc.scene().links;
    assert!(!links.is_empty() && serde_json::to_string(&links).unwrap().contains("example.com/a?b=1&c=2;d"), "{links:?}");
    // The text of the link is edited, and text beside it.
    doc.apply(vec![Operation::ReplaceText { range: range(&id, 2, 2), text: "새".into() }]);
    assert_eq!(text_of(&doc, 0), "누리새집 주소");
    assert_eq!(text_of(&doc.save().1, 0), "누리새집 주소");
    assert!(doc.refused(Operation::InsertHyperlink { range: range(&id, 0, 2), url: "https://b.kr".into(), tooltip: None }).contains("already has a link"));
    assert!(doc.refused(Operation::InsertHyperlink { range: range(&id, 0, 1), url: "https://b.kr".into(), tooltip: Some("말".into()) }).contains("tooltip"));
    assert!(doc.refused(Operation::InsertHyperlink { range: range(&id, 1, 1), url: "https://b.kr".into(), tooltip: None }).contains("empty"));
}

#[test]
fn a_bookmark_names_a_place_or_a_range_and_moves() {
    let mut doc = Doc::of(&["가나다라", "마바사"]);
    let (first, second) = (doc.id(0), doc.id(1));
    doc.apply(vec![Operation::InsertBookmark { range: range(&first, 2, 2), name: "표시".into() }]);
    assert!(doc.xml().contains(r#"가나</hp:t><hp:ctrl><hp:bookmark name="표시"/></hp:ctrl><hp:t>다라"#));
    doc.apply(vec![Operation::InsertBookmark { range: range(&second, 1, 3), name: "표시".into() }]);
    let xml = doc.xml();
    assert!(!xml.contains("<hp:bookmark ") && xml.matches(r#"type="BOOKMARK""#).count() == 1, "{xml}");
    let (begin, inside, end) = (xml.find("<hp:fieldBegin").unwrap(), xml.find("바사").unwrap(), xml.find("<hp:fieldEnd").unwrap());
    assert!(begin < inside && inside < end);
    doc.apply(vec![Operation::InsertBookmark { range: range(&second, 0, 2), name: "표시".into() }]);
    let xml = doc.xml();
    assert_eq!((xml.matches("<hp:fieldBegin").count(), xml.matches("<hp:fieldEnd").count()), (1, 1));
    assert!(doc.refused(Operation::InsertBookmark { range: range(&second, 1, 3), name: "다른 이름".into() }).contains("inside a field"));
    // Hangul keeps the fields of a link inside those of the bookmark.
    doc.apply(vec![Operation::InsertHyperlink { range: range(&second, 0, 2), url: "mailto:a@b.kr".into(), tooltip: None }]);
    assert_eq!(doc.xml().matches("<hp:fieldEnd").count(), 2);
}

#[test]
fn columns_are_written_read_and_laid_out() {
    let mut doc = Doc::of(&["한 단의 글이 두 단으로 나뉘면 줄이 짧아진다. 그래서 같은 글이 더 많은 줄이 된다. 줄의 수를 센다."]);
    let section_id = doc.flow().sections[0].id.clone();
    let setup = doc.flow().sections[0].setup.clone();
    let width = setup.size.width - setup.margin_left - setup.margin_right;
    let one = lines(&doc.scene(), 0).len();
    let set = |columns: Columns| Operation::SetPageSetup { section_id: section_id.clone(), setup: PageSetup { columns, ..setup.clone() } };
    doc.apply(vec![set(Columns { count: 2, spacing: 2268 * 127, separator: true, ..Columns::default() })]);
    let xml = doc.xml();
    assert!(xml.contains(r##"colCount="2" sameSz="1" sameGap="2268"><hp:colLine type="SOLID" width="0.12 mm" color="#000000"/></hp:colPr>"##), "{xml}");
    assert!(lines(&doc.scene(), 0).len() > one);
    let (_, reopened) = doc.save();
    let columns = &reopened.flow().sections[0].setup.columns;
    assert_eq!((columns.count, columns.spacing, columns.separator), (2, 2268 * 127, true));
    // Two columns of their own width, then one.
    let widths = vec![width / 4, width / 2];
    doc.apply(vec![set(Columns { count: 2, equal_width: false, widths: widths.clone(), spacings: vec![width - width / 4 - width / 2], ..Columns::default() })]);
    let columns = doc.save().1.flow().sections[0].setup.columns.clone();
    assert!(!columns.equal_width && (columns.widths[0] - widths[0]).abs() < 600, "{columns:?}");
    // A margin changes with the columns as they are.
    let mut wide = doc.flow().sections[0].setup.clone();
    wide.margin_left += 127 * 100;
    doc.apply(vec![Operation::SetPageSetup { section_id: section_id.clone(), setup: wide }]);
    assert!(doc.xml().contains(r#"colCount="2" sameSz="0""#));
    doc.apply(vec![set(Columns::default())]);
    assert!(doc.xml().contains(r#"colCount="1" sameSz="1" sameGap="0"/>"#));
    assert_eq!(lines(&doc.scene(), 0).len(), one);
    assert!(doc.refused(set(Columns { count: 3, spacing: width, ..Columns::default() })).contains("no width"));
}

#[test]
fn shapes_are_drawn_and_leave_the_text() {
    let mut doc = Doc::of(&["도형 앞 글", "뒤"]);
    let id = doc.id(0);
    let place = lines(&doc.scene(), 0);
    let shape = |shape, width, height, left, top| Operation::InsertShape { paragraph_id: id.clone(), offset: 2, shape, width, height, left, top };
    let kinds = [(ShapeKind::Rectangle, 100 * PT, 50 * PT), (ShapeKind::Ellipse, 80 * PT, 40 * PT), (ShapeKind::Line, 90 * PT, 0), (ShapeKind::Arrow, 60 * PT, 30 * PT)];
    for (at, (kind, width, height)) in kinds.into_iter().enumerate() {
        let before = doc.scene().pages[0].primitives.len();
        doc.apply(vec![shape(kind, width, height, 20 * PT, 30 * PT * at as i64 - 10 * PT)]);
        assert!(doc.scene().pages[0].primitives.len() > before, "shape {at} is drawn");
        doc.save();
    }
    assert_eq!((doc.id(0), lines(&doc.scene(), 0)), (id.clone(), place));
    let xml = doc.xml();
    assert!(xml.contains(r#"tailStyle="ARROW""#) && xml.contains(&format!(r#"vertOffset="{}""#, -1000i32 as u32)), "{xml}");
    // A box without height makes Hangul drop the line.
    assert!(xml.contains(r#"<hp:orgSz width="9000" height="1"/>"#) && xml.contains(r#"<hc:endPt x="9000" y="0"/>"#), "{xml}");
    assert_eq!((0..4).filter(|order| xml.contains(&format!(r#"zOrder="{order}""#))).count(), 4);
    assert!(doc.refused(shape(ShapeKind::Rectangle, 10, 10, 0, 0)).contains("22 inches"));
    assert!(doc.refused(shape(ShapeKind::Line, 0, 0, 0, 0)).contains("22 inches"));
    // Word's other presets are not written to HWPX.
    for kind in [ShapeKind::RoundedRectangle, ShapeKind::Triangle, ShapeKind::Diamond, ShapeKind::RightArrow, ShapeKind::LeftArrow, ShapeKind::RectangleCallout, ShapeKind::Star5] {
        assert!(doc.refused(shape(kind, 100 * PT, 50 * PT, 0, 0)).contains("rectangle, ellipse, line and arrow"));
    }
}

#[test]
fn text_boxes_stand_in_the_line_or_beside_the_text() {
    let mut doc = Doc::of(&["글 상자"]);
    let id = doc.id(0);
    let text_box = |text: &str, wrap, left| Operation::InsertTextBox { paragraph_id: id.clone(), offset: 1, text: text.into(), width: 144 * PT, height: 60 * PT, wrap, left, top: 0 };
    doc.apply(vec![text_box("줄 안\n둘째 줄", None, 0)]);
    assert_eq!(text_of(&doc, 0), "글\u{fffc} 상자");
    let shown = lines(&doc.scene(), 0);
    assert!(shown.iter().any(|line| line.contains("줄 안")) && shown.iter().any(|line| line.contains("둘째 줄")), "{shown:?}");
    // The text around the object is edited afterwards.
    doc.apply(vec![Operation::ReplaceText { range: range(&id, 0, 1), text: "말".into() }]);
    assert_eq!(text_of(&doc.save().1, 0), "말\u{fffc} 상자");
    for (wrap, written) in [(TextBoxWrap::Square, "SQUARE"), (TextBoxWrap::TopAndBottom, "TOP_AND_BOTTOM"), (TextBoxWrap::InFront, "IN_FRONT_OF_TEXT"), (TextBoxWrap::Behind, "BEHIND_TEXT")] {
        doc.apply(vec![text_box(written, Some(wrap), 100 * PT)]);
        assert!(doc.xml().contains(&format!(r#"textWrap="{written}""#)));
        assert!(lines(&doc.scene(), 0).iter().any(|line| line.contains(written)), "{written}");
    }
    assert!(doc.refused(text_box("x", None, 5)).contains("give wrap"));
}

#[test]
fn a_cell_splits_and_keeps_the_grid() {
    for (rows, columns) in [(1, 3), (3, 1), (2, 2)] {
        let mut doc = Doc::table(3, 3);
        let table = doc.the_table().clone();
        let total: i64 = table.column_widths.iter().sum();
        doc.apply(vec![edit(&table.id, OfficeEdit::Split { row: 1, column: 1, into: Some(SplitInto { rows, columns }) })]);
        let after = doc.the_table().clone();
        assert_eq!((after.rows.len() as u32, after.column_widths.len() as u32), (2 + rows, 2 + columns));
        assert!((after.column_widths.iter().sum::<i64>() - total).abs() <= 127 * 3);
        let area: u32 = after.rows.iter().flatten().map(|cell| cell.row_span * cell.column_span).sum();
        assert_eq!(area, (2 + rows) * (2 + columns), "every place has a cell");
        assert!(after.rows.iter().all(|row| !row.is_empty()));
        assert_eq!(after.id, table.id);
        // The cells that were there keep their ids and their text.
        for cell in table.rows.iter().flatten() {
            let now = after.rows.iter().flatten().find(|c| c.id == cell.id).expect("the cell stays");
            assert_eq!(content(now), content(cell));
        }
        let (bytes, _) = doc.save();
        assert!(part(&bytes, "Contents/section0.xml").contains(&format!(r#"rowCnt="{}" colCnt="{}""#, 2 + rows, 2 + columns)));
        // A new cell takes text, and splits again.
        doc.apply(vec![edit(&table.id, OfficeEdit::TableText { row: rows, column: columns, text: "새 칸".into() })]);
        doc.apply(vec![edit(&table.id, OfficeEdit::Split { row: rows, column: columns, into: Some(SplitInto { rows: 2, columns: 1 }) })]);
        assert!(outline(doc.save().1.flow()).contains(&"새 칸".to_string()));
    }
}

#[test]
fn a_merged_cell_is_not_cut_and_reaches_over_the_new_lines() {
    let mut doc = Doc::table(3, 3);
    let id = doc.the_table().id.clone();
    doc.apply(vec![edit(&id, OfficeEdit::Merge { row: 0, column: 1, row_span: 1, column_span: 2 })]);
    let into = Some(SplitInto { rows: 2, columns: 2 });
    assert!(doc.refused(edit(&id, OfficeEdit::Split { row: 0, column: 1, into })).contains("merged"));
    doc.apply(vec![edit(&id, OfficeEdit::Split { row: 2, column: 1, into })]);
    assert_eq!(doc.the_table().rows[0].iter().map(|c| c.column_span).collect::<Vec<_>>(), [1, 3]);
    doc.save();
    // A merge of the new cells afterwards.
    doc.apply(vec![edit(&id, OfficeEdit::Merge { row: 2, column: 1, row_span: 2, column_span: 1 })]);
    doc.save();
}

#[test]
fn a_row_takes_a_height() {
    let mut doc = Doc::table(3, 2);
    let id = doc.the_table().id.clone();
    let y = |doc: &Doc, text: &str| doc.scene().pages[0].primitives.iter().find_map(|p| match p { Primitive::Text { text: t, origin, .. } if t == text => Some(origin.y), _ => None }).unwrap();
    let before = y(&doc, "20") - y(&doc, "10");
    doc.apply(vec![edit(&id, OfficeEdit::RowHeight { row: 1, height: 60.0 })]);
    assert!(doc.xml().contains(r#"height="6000""#));
    let after = y(&doc, "20") - y(&doc, "10");
    assert!(after > before && (after - 60 * PT).abs() < PT, "{before} {after}");
    // A cell over two rows grows with its row.
    doc.apply(vec![edit(&id, OfficeEdit::Merge { row: 0, column: 0, row_span: 2, column_span: 1 })]);
    doc.apply(vec![edit(&id, OfficeEdit::RowHeight { row: 1, height: 80.0 })]);
    doc.save();
    assert!(doc.refused(edit(&id, OfficeEdit::RowHeight { row: 9, height: 10.0 })).contains("row 9"));
    assert!(doc.refused(edit(&id, OfficeEdit::RowHeight { row: 0, height: 0.0 })).contains("1584"));
}

#[test]
fn cells_align_their_text() {
    let mut doc = Doc::table(2, 2);
    let table = doc.the_table().clone();
    doc.apply(vec![edit(&table.id, OfficeEdit::RowHeight { row: 0, height: 80.0 })]);
    let cell = table.rows[0][1].id.clone();
    let align = |id: &str, to| Operation::SetStyle { node_ids: vec![id.into()], patch: StylePatch { vertical_align: Some(to), ..StylePatch::default() } };
    let y = |doc: &Doc| doc.scene().pages[0].primitives.iter().find_map(|p| match p { Primitive::Text { text, origin, .. } if text == "01" => Some(origin.y), _ => None }).unwrap();
    let mut places = Vec::new();
    for (to, written) in [(VerticalAlign::Top, None), (VerticalAlign::Middle, Some("center")), (VerticalAlign::Bottom, Some("bottom"))] {
        doc.apply(vec![align(&cell, to)]);
        assert_eq!(doc.the_table().rows[0][1].vertical_align.as_deref(), written);
        doc.save();
        places.push(y(&doc));
    }
    assert!(places[0] < places[1] && places[1] < places[2], "{places:?}");
    doc.apply(vec![align(&table.id, VerticalAlign::Middle)]);
    assert!(doc.the_table().rows.iter().flatten().all(|c| c.vertical_align.as_deref() == Some("center")));
    let paragraph = doc.id(0);
    assert!(doc.refused(align(&paragraph, VerticalAlign::Top)).contains("table cells"));
}

fn lines_of_cell(xml: &str, header: &str, row: usize, column: usize) -> [bool; 4] {
    let (xml, header) = (roxmltree::Document::parse(xml).unwrap(), roxmltree::Document::parse(header).unwrap());
    let named = |n: &roxmltree::Node<'_, '_>, name: &str| n.tag_name().name() == name;
    let cell = xml.descendants().filter(|n| named(n, "tc")).find(|n| n.children().any(|a| named(&a, "cellAddr") && a.attribute("rowAddr") == Some(&row.to_string()) && a.attribute("colAddr") == Some(&column.to_string()))).unwrap();
    let fill = header.descendants().find(|n| named(n, "borderFill") && n.attribute("id") == cell.attribute("borderFillIDRef")).unwrap();
    ["leftBorder", "rightBorder", "topBorder", "bottomBorder"].map(|side| fill.children().find(|n| named(n, side)).unwrap().attribute("type") != Some("NONE"))
}

#[test]
fn cells_and_paragraphs_take_lines_and_colour() {
    let mut doc = Doc::table(3, 3);
    let table = doc.the_table().clone();
    let cell = table.rows[1][1].id.clone();
    let set = |ids: &[&String], borders: Option<Vec<BorderSide>>, border_mode, shading: Option<&str>| Operation::SetBordersShading {
        paragraph_ids: ids.iter().map(|id| id.to_string()).collect(), range: None, borders, border_mode, shading: shading.map(str::to_string),
    };
    let of = |doc: &Doc, row, column| {
        let (bytes, _) = doc.save();
        lines_of_cell(&part(&bytes, "Contents/section0.xml"), &part(&bytes, "Contents/header.xml"), row, column)
    };
    doc.apply(vec![set(&[&table.id], Some(vec![]), BorderMode::Replace, None)]);
    assert_eq!(of(&doc, 0, 0), [false; 4]);
    doc.apply(vec![set(&[&cell], Some(vec![BorderSide::Left, BorderSide::Bottom]), BorderMode::Add, Some("#ffee00"))]);
    assert_eq!(of(&doc, 1, 1), [true, false, false, true]);
    assert_eq!((of(&doc, 1, 0), of(&doc, 2, 1), of(&doc, 0, 1)), ([false, true, false, false], [false, false, true, false], [false; 4]), "the cells beside it share the line");
    assert_eq!(doc.the_table().rows[1][1].fill.as_deref(), Some("#FFEE00"));
    let all = vec![BorderSide::Left, BorderSide::Bottom];
    doc.apply(vec![set(&[&cell], Some(all.clone()), BorderMode::Toggle, Some("none"))]);
    assert_eq!((of(&doc, 1, 1), of(&doc, 1, 0), doc.the_table().rows[1][1].fill.clone()), ([false; 4], [false; 4], None));
    doc.apply(vec![set(&[&cell], Some(all), BorderMode::Toggle, None)]);
    assert_eq!(of(&doc, 1, 1), [true, false, false, true]);

    let paragraph = doc.id(0);
    let shapes = |doc: &Doc| part(&doc.save().0, "Contents/header.xml").matches("<hh:borderFill ").count();
    doc.apply(vec![set(&[&paragraph], Some(vec![BorderSide::Top, BorderSide::Bottom]), BorderMode::Add, Some("#DDEEFF"))]);
    let header = part(&doc.save().0, "Contents/header.xml");
    assert!(header.contains(r##"faceColor="#DDEEFF""##));
    let count = shapes(&doc);
    // The same look again uses the entries there are.
    let last = doc.id(2);
    doc.apply(vec![set(&[&last], Some(vec![BorderSide::Top, BorderSide::Bottom]), BorderMode::Add, Some("DDEEFF"))]);
    assert_eq!(shapes(&doc), count);
    assert!(doc.refused(set(&[&paragraph], None, BorderMode::Add, Some("red"))).contains("colour"));
    assert!(doc.refused(set(&[&paragraph], None, BorderMode::Add, None)).contains("borders or shading"));
}

/// The paragraphs of the notes that the pages show, by the id of the text drawn, each with its text.
fn note_texts(doc: &Doc) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for primitive in doc.scene().pages.iter().flat_map(|page| &page.primitives) {
        let Primitive::Text { node_id, text, .. } = primitive else { continue };
        let Some((id, _)) = node_id.rsplit_once("#r").filter(|(id, _)| id.contains("footNote") || id.contains("endNote") || id.starts_with("hwpx-note:")) else { continue };
        match out.iter_mut().find(|(known, _)| known == id) {
            Some((_, all)) => all.push_str(text),
            None => out.push((id.to_string(), text.clone())),
        }
    }
    out
}

fn note_id(doc: &Doc, text: &str) -> String {
    let notes = note_texts(doc);
    notes.iter().find(|(_, shown)| shown.contains(text)).unwrap_or_else(|| panic!("no note {text:?} in {notes:?}")).0.clone()
}

/// The source of each note of a file.
fn note_sources(bytes: &[u8]) -> Vec<String> {
    let package = designllm_package::Package::open(bytes).unwrap();
    let notes = |name: String| {
        let xml = part(bytes, &name);
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let notes = doc.descendants().filter(|n| matches!(n.tag_name().name(), "footNote" | "endNote"));
        notes.map(|n| xml[n.range()].to_string()).collect::<Vec<_>>()
    };
    crate::package::section_parts(&package).into_iter().flat_map(notes).collect()
}

fn replace(id: &str, start: u32, end: u32, text: &str) -> Operation {
    Operation::ReplaceText { range: range(id, start, end), text: text.into() }
}

#[test]
fn the_text_of_a_note_is_edited() {
    let mut doc = Doc::of(&["가나다라", "둘째"]);
    let (first, second) = (doc.id(0), doc.id(1));
    doc.apply(vec![
        Operation::InsertFootnote { paragraph_id: first.clone(), offset: 2, text: "각주 <글>".into() },
        Operation::InsertEndnote { paragraph_id: second, offset: 2, text: "미주 글".into() },
    ]);
    let (foot, end) = (note_id(&doc, "각주"), note_id(&doc, "미주"));
    let body = outline(doc.flow());
    // The number is the first character, a space the second.
    let prepared = doc.try_apply(vec![replace(&foot, 5, 8, "& 새 글")]).unwrap();
    assert_eq!(prepared.changed_ids, std::slice::from_ref(&foot));
    assert_eq!((note_id(&doc, "각주 & 새 글"), note_id(&doc, "미주 글")), (foot.clone(), end.clone()));
    let sources = note_sources(&doc.save().0);
    assert!(sources[0].contains("<hp:t> 각주 &amp; 새 글</hp:t>") && sources[0].contains(r#"numType="FOOTNOTE""#), "{}", sources[0]);
    assert_eq!(outline(doc.flow()), body);

    // At the end, in the middle and before the number; then all of the text.
    doc.apply(vec![replace(&end, 6, 6, " 끝"), replace(&end, 2, 2, "긴 "), replace(&end, 0, 0, "앞")]);
    assert!(note_sources(&doc.save().0)[1].contains("<hp:t>앞</hp:t><hp:ctrl><hp:autoNum"));
    note_id(&doc, " 긴 미주 글 끝");
    doc.apply(vec![replace(&foot, 1, 10, "")]);
    assert!(note_sources(&doc.save().0)[0].contains("<hp:t></hp:t>"));
    doc.apply(vec![replace(&foot, 1, 1, " 다시")]);
    assert_eq!(note_id(&doc, "다시"), foot);

    assert!(doc.refused(replace(&foot, 0, 2, "x")).contains("the number of the note"));
    assert!(doc.refused(replace(&foot, 0, 99, "x")).contains("outside paragraph"));
    assert!(doc.refused(replace(&foot, 1, 1, "가\n나")).contains("line break"));
    let nowhere = foot.replace("footNote", "endNote");
    assert!(doc.refused(replace(&nowhere, 0, 0, "x")).contains("was not found"));
}

/// An id read from the pages names the same note after edits that move the notes in the file.
#[test]
fn a_note_keeps_its_id_when_the_document_changes() {
    let mut doc = Doc::of(&["가나다라", "둘째 문단"]);
    let (first, second) = (doc.id(0), doc.id(1));
    doc.apply(vec![
        Operation::InsertFootnote { paragraph_id: first.clone(), offset: 3, text: "하나".into() },
        Operation::InsertFootnote { paragraph_id: second.clone(), offset: 2, text: "둘".into() },
    ]);
    let (one, two) = (note_id(&doc, "하나"), note_id(&doc, "둘"));
    // A new note right before the first one, which takes its place in the file, and a paragraph before the second one.
    doc.apply(vec![
        Operation::InsertFootnote { paragraph_id: first.clone(), offset: 1, text: "먼저".into() },
        Operation::SplitParagraph { paragraph_id: first, offset: 2, new_paragraph_id: new_id() },
        replace(&one, 2, 4, "첫째"),
        replace(&two, 2, 3, "둘째"),
    ]);
    assert_eq!((note_id(&doc, "첫째"), note_id(&doc, "둘째")), (one.clone(), two.clone()));
    let new = note_id(&doc, "먼저");
    assert!(new != one && new != two);
    doc.apply(vec![replace(&new, 2, 4, "새것")]);
    let (bytes, mut reopened) = doc.save();
    let sources = note_sources(&bytes);
    assert!(["새것", "첫째", "둘째"].iter().zip(&sources).all(|(text, note)| note.contains(text)), "{sources:?}");
    let id = note_id(&reopened, "첫째");
    reopened.apply(vec![replace(&id, 4, 4, "!")]);
    assert_eq!(note_id(&reopened, "첫째!"), id);
}

#[test]
fn a_note_of_a_table_cell_is_edited() {
    let mut doc = Doc::table(2, 2);
    let (inside, _) = content(&doc.the_table().rows[1][0]).remove(0);
    doc.apply(vec![Operation::InsertFootnote { paragraph_id: inside, offset: 1, text: "칸의 각주".into() }]);
    let id = note_id(&doc, "칸의 각주");
    doc.apply(vec![replace(&id, 2, 4, "표")]);
    assert!(note_sources(&doc.save().0)[0].contains(" 표 각주"));
    assert_eq!(note_id(&doc, "표 각주"), id);
}

/// Each note that Hangul wrote takes text at its end, and every other byte of the notes stays.
#[test]
fn the_notes_of_files_of_hangul_are_edited() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/page_stories");
    let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).filter(|name| name.ends_with(".hwpx")).collect();
    names.sort();
    let mut edited = 0;
    for name in names {
        let bytes = fixture(&name);
        let sources = note_sources(&bytes);
        let mut doc = Doc::open(&bytes);
        let notes = note_texts(&doc);
        for (id, _) in notes.iter().take(2) {
            // The place after the number and the space of the text.
            doc.apply(vec![replace(id, 1, 1, "고침")]);
            edited += 1;
        }
        if notes.is_empty() {
            continue;
        }
        let (saved, _) = doc.save();
        let now = note_sources(&saved);
        assert_eq!(now.len(), sources.len(), "{name}");
        let changed: Vec<_> = sources.iter().zip(&now).filter(|(a, b)| a != b).collect();
        assert_eq!(changed.len(), notes.len().min(2), "{name}");
        for (a, b) in changed {
            assert_eq!(b.replacen("고침", "", 1).len(), a.len() - lines_of(a), "{name}");
        }
        dump(&name, &saved);
    }
    assert!(edited > 10, "{edited}");
}

/// The bytes of the first line cache of a note.
fn lines_of(note: &str) -> usize {
    let end = "</hp:linesegarray>";
    note.find("<hp:linesegarray>").map_or(0, |from| note[from..].find(end).unwrap() + end.len())
}

/// Writes a saved file for a look with Hangul (`office floating_edits --open`).
fn dump(name: &str, bytes: &[u8]) {
    if let Some(dir) = std::env::var_os("DLT_FLOAT_DUMP") {
        std::fs::write(std::path::Path::new(&dir).join(format!("note_{name}")), bytes).unwrap();
    }
}

#[test]
fn edits_follow_each_other_in_one_change() {
    let mut doc = Doc::table(2, 2);
    let (first, table) = (doc.id(0), doc.the_table().clone());
    let inside = match &table.rows[0][0].blocks[0] { FlowBlock::Paragraph(p) => p.id.clone(), _ => unreachable!() };
    doc.apply(vec![
        Operation::ReplaceText { range: range(&first, 0, 1), text: "맨 앞".into() },
        Operation::InsertFootnote { paragraph_id: inside.clone(), offset: 1, text: "칸의 각주".into() },
        edit(&table.id, OfficeEdit::Split { row: 0, column: 0, into: Some(SplitInto { rows: 1, columns: 2 }) }),
        Operation::ReplaceText { range: range(&inside, 0, 0), text: "칸 ".into() },
        Operation::InsertBookmark { range: range(&first, 0, 0), name: "처음".into() },
        Operation::SplitParagraph { paragraph_id: first.clone(), offset: 2, new_paragraph_id: new_id() },
    ]);
    let shown = outline(doc.flow());
    assert_eq!(&shown[..2], ["맨 ", "앞 문단"], "{shown:?}");
    assert!(shown.contains(&"칸 00".to_string()));
    let (bytes, reopened) = doc.save();
    assert!(part(&bytes, "Contents/section0.xml").contains("칸의 각주"));
    // The reopened file has ids of its own and takes edits too.
    let mut reopened = reopened;
    let first = reopened.id(0);
    reopened.apply(vec![Operation::InsertEndnote { paragraph_id: first, offset: 0, text: "끝".into() }]);
    reopened.save();
}

/// Writes a sample of every edit to `DLT_NATIVE_SAMPLES` for a check in Hangul itself.
#[test]
#[ignore = "writes files for the check in Hangul"]
fn write_samples() {
    let Some(dir) = std::env::var_os("DLT_NATIVE_SAMPLES") else { return };
    let write = |name: &str, doc: &Doc| {
        let (bytes, _) = doc.save();
        std::fs::write(std::path::Path::new(&dir).join(format!("{name}.hwpx")), bytes).unwrap();
        println!("{name}: {:?}", (0..doc.scene().pages.len()).map(|page| lines(&doc.scene(), page)).collect::<Vec<_>>());
    };
    let mut doc = Doc::of(&["가나다라", "둘째 문단", "셋째 문단"]);
    let (first, second) = (doc.id(0), doc.id(1));
    doc.apply(vec![
        Operation::InsertFootnote { paragraph_id: first.clone(), offset: 3, text: "나중 각주".into() },
        Operation::InsertFootnote { paragraph_id: first.clone(), offset: 1, text: "먼저 각주".into() },
        Operation::InsertEndnote { paragraph_id: second.clone(), offset: 2, text: "미주 글".into() },
    ]);
    write("notes", &doc);
    let mut doc = Doc::of(&["누리집 주소와 표시"]);
    let id = doc.id(0);
    doc.apply(vec![
        story(0, StoryKind::Default, StoryPart::Header, "머리글"),
        story(0, StoryKind::Default, StoryPart::Footer, "{PAGE} / {NUMPAGES}"),
        Operation::InsertHyperlink { range: range(&id, 0, 3), url: "https://example.com/a?b=1&c=2".into(), tooltip: None },
        Operation::InsertBookmark { range: range(&id, 5, 5), name: "점".into() },
        Operation::InsertBookmark { range: range(&id, 4, 6), name: "범위".into() },
    ]);
    write("references", &doc);
    let text = "두 단으로 나뉘는 글이다. ".repeat(80);
    let mut doc = Doc::of(&[&text]);
    let (section_id, setup) = (doc.flow().sections[0].id.clone(), doc.flow().sections[0].setup.clone());
    let columns = Columns { count: 2, spacing: 2268 * 127, separator: true, ..Columns::default() };
    doc.apply(vec![Operation::SetPageSetup { section_id: section_id.clone(), setup: PageSetup { columns, ..setup.clone() } }]);
    write("columns", &doc);
    let width = setup.size.width - setup.margin_left - setup.margin_right;
    let columns = Columns { count: 2, equal_width: false, widths: vec![width / 4, width / 2], spacings: vec![width - width / 4 - width / 2], ..Columns::default() };
    doc.apply(vec![Operation::SetPageSetup { section_id, setup: PageSetup { columns, ..setup } }]);
    write("columns_own", &doc);
    let mut doc = Doc::of(&["도형이 있는 문단", "뒤 문단"]);
    let id = doc.id(0);
    let shape = |shape, width, height, left| Operation::InsertShape { paragraph_id: id.clone(), offset: 2, shape, width: width * PT, height: height * PT, left: left * PT, top: 100 * PT };
    let text_box = |text: &str, wrap, top: i64| Operation::InsertTextBox { paragraph_id: id.clone(), offset: 1, text: text.into(), width: 144 * PT, height: 40 * PT, wrap, left: 0, top: top * PT };
    doc.apply(vec![
        shape(ShapeKind::Rectangle, 80, 40, 0), shape(ShapeKind::Ellipse, 80, 40, 100), shape(ShapeKind::Line, 80, 0, 200), shape(ShapeKind::Arrow, 80, 40, -20),
        text_box("줄 안", None, 0), text_box("네모\n두 줄", Some(TextBoxWrap::Square), 200),
    ]);
    write("shapes", &doc);
    let mut doc = Doc::table(3, 3);
    let table = doc.the_table().clone();
    let (cell, paragraph) = (table.rows[0][1].id.clone(), doc.id(0));
    let paint = |id: &str, borders, shading: &str| Operation::SetBordersShading { paragraph_ids: vec![id.into()], range: None, borders: Some(borders), border_mode: BorderMode::Add, shading: Some(shading.into()) };
    doc.apply(vec![
        edit(&table.id, OfficeEdit::Split { row: 1, column: 1, into: Some(SplitInto { rows: 2, columns: 2 }) }),
        edit(&table.id, OfficeEdit::RowHeight { row: 0, height: 60.0 }),
        Operation::SetStyle { node_ids: vec![cell.clone()], patch: StylePatch { vertical_align: Some(VerticalAlign::Bottom), ..StylePatch::default() } },
        paint(&cell, vec![BorderSide::Left, BorderSide::Bottom], "#FFEE00"),
        paint(&paragraph, vec![BorderSide::Top, BorderSide::Bottom], "#DDEEFF"),
    ]);
    write("table", &doc);
}

#[test]
fn paragraph_pagination_clones_shared_shapes_and_keeps_unspecified_flags() {
    let mut doc = Doc::of(&["first", "second"]);
    let id = doc.id(0);
    for (keep, widow) in [(Some(true), Some(true)), (Some(false), None)] {
        doc.artifact = HwpxEngine.set_paragraph_pagination(&doc.artifact, std::slice::from_ref(&id), keep, widow, &doc.product.ctx()).unwrap().artifact;
    }
    let (_, opened) = doc.save();
    let (_, loaded) = super::load(&opened.artifact, &opened.product.ctx()).unwrap();
    for (index, block) in loaded.sections[0].blocks.iter().enumerate() {
        let super::PBlock::Para(p) = block else { panic!() };
        let brk = loaded.header.para_pr(p.para_pr).unwrap().elements.iter().find(|e| e.name == "breakSetting").unwrap();
        assert_eq!(brk.attrs["keepWithNext"], "0");
        assert_eq!(brk.attrs["widowOrphan"], if index == 0 { "1" } else { "0" });
    }
}

#[test]
fn breaks_keep_block_ids_section_order_and_note_text() {
    let mut doc = Doc::of(&["one", "two", "three", "four"]);
    let ids: Vec<_> = (0..4).map(|i| doc.id(i)).collect();
    let section_id = doc.flow().sections[0].id.clone();
    let split = |index| Operation::InsertSectionBreak { section_id: section_id.clone(), index };
    doc.refused(split(0));
    doc.refused(split(4));
    doc.apply(vec![Operation::InsertFootnote { paragraph_id: ids[3].clone(), offset: 2, text: "note".into() }]);
    let note = note_id(&doc, "note");
    let first = doc.apply(vec![split(2)]).changed_ids[0].clone();
    assert_eq!(first, doc.flow().sections[1].id);
    let second = doc.apply(vec![split(1)]).changed_ids[0].clone();
    assert_eq!(first, doc.flow().sections[2].id);
    assert_eq!(second, doc.flow().sections[1].id);
    assert_eq!(ids, doc.flow().sections.iter().flat_map(|s| s.blocks.iter().map(block_id)).collect::<Vec<_>>());
    doc.apply(vec![replace(&note, 2, 6, "updated")]);
    let (bytes, reopened) = doc.save();
    assert_eq!(reopened.flow().sections.len(), 3);
    assert_eq!(reopened.scene().pages.len(), 3);
    assert!(part(&bytes, crate::package::HEADER).contains(r#"secCnt="3""#));
    note_id(&reopened, "updated");
}

#[test]
fn numbering_does_not_restore_a_cleared_margin() {
    let mut doc = Doc::of(&["one"]);
    let FlowBlock::Paragraph(p) = &doc.flow().sections[0].blocks[0] else { panic!() };
    let set = |left_indent, list| Operation::SetParagraphFormat {
        paragraph_id: p.id.clone(), format: ParagraphFormat { left_indent, list, ..p.format.clone() },
    };
    let list = ParagraphList { kind: TextListKind::Numbered, level: 0, marker: None };
    doc.apply(vec![set(2000 * EMU_PER_HWPUNIT, None), set(0, Some(list))]);
    let (_, reopened) = doc.save();
    let FlowBlock::Paragraph(p) = &reopened.flow().sections[0].blocks[0] else { panic!() };
    assert_eq!(p.format.left_indent, 0);
    assert!(p.format.list.is_some());
}
