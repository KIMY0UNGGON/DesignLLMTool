use super::*;
use crate::kept_records_tests::{append, first_paragraph, LETTER};
use crate::paragraph_keys_tests::{flow, Product};

fn example(product: &Product) -> (Artifact, Id) {
    let blank = product.open(BLANK_TEMPLATE);
    let FlowBlock::Paragraph(p) = &flow(&blank).sections[0].blocks[0] else { panic!() };
    let op = append(p, "한글𐐀ABC sample");
    (product.apply(&blank, vec![op]).unwrap(), p.id.clone())
}

fn reopen(product: &Product, artifact: &Artifact, name: &str) -> (Artifact, Core) {
    let bytes = product.save(artifact);
    let opened = product.open(&bytes);
    let scene = product.engine.layout(&opened, &product.ctx()).unwrap();
    assert!(!scene.pages.is_empty());
    assert!(!opened.diagnostics.iter().any(|d| d.code == "hwp_paragraphs_protected" || d.blocking), "{:?}", opened.diagnostics);
    assert_eq!(product.save(&opened), bytes);
    let core = edit::open_core(&bytes).unwrap();
    if let Ok(dir) = std::env::var("DLT_HWP_AUTHOR_OUT") {
        std::fs::write(std::path::Path::new(&dir).join(format!("{name}.hwp")), bytes).unwrap();
    }
    (opened, core)
}

#[test]
fn opening_columns_and_page_size() {
    let product = Product::new();
    let (a, _) = example(&product);
    let section = &flow(&a).sections[0];
    let set = |setup| Operation::SetPageSetup { section_id: section.id.clone(), setup };
    let mut setup = section.setup.clone();
    setup.size.width += 12700;
    setup.columns = Columns { count: 2, spacing: 127000, separator: true, ..Default::default() };
    let a = product.apply(&a, vec![set(setup.clone())]).unwrap();
    let (opened, _) = reopen(&product, &a, "columns");
    assert_eq!(json!(flow(&opened).sections[0].setup), json!(setup));
    let width = setup.size.width - setup.margin_left - setup.margin_right;
    setup.columns =
        Columns { count: 2, equal_width: false, widths: vec![width / 4, width * 5 / 8], spacings: vec![width / 8], ..Default::default() };
    let a = product.apply(&a, vec![set(setup.clone())]).unwrap();
    let (opened, _) = reopen(&product, &a, "unequal");
    assert_eq!(json!(flow(&opened).sections[0].setup), json!(setup));
    setup.columns.count = 256;
    assert!(product.apply(&a, vec![set(setup)]).is_err());
}

#[test]
fn first_page_visibility_changes_only_the_two_secd_bits() {
    let product = Product::new();
    let (mut a, _) = example(&product);
    let control = |bytes: &[u8]| {
        let file = inspect::open(bytes).unwrap();
        crate::kept_records_tests::records(&file).iter().find(|r| r.tag == inspect::TAG_CTRL_HEADER && r.payload.starts_with(b"dces")).unwrap().payload.clone()
    };
    let mut expected = control(&product.save(&a));
    for bits in [1, 3, 2, 0] {
        let section = &flow(&a).sections[0];
        let setup = PageSetup { hide_first_header: bits & 1 != 0, hide_first_footer: bits & 2 != 0, ..section.setup.clone() };
        let op = Operation::SetPageSetup { section_id: section.id.clone(), setup: setup.clone() };
        let changed = product.apply(&a, vec![op]).unwrap();
        let saved = product.save(&changed);
        expected[4] = expected[4] & !3 | bits;
        assert_eq!(control(&saved), expected);
        a = product.open(&saved);
        assert_eq!(json!(flow(&a).sections[0].setup), json!(setup));
    }
}

#[test]
fn cells_and_paragraphs_share_interned_fills() {
    let product = Product::new();
    let a = product.open(LETTER);
    let p = first_paragraph(&a).id.clone();
    let table = flow(&a).sections[0].blocks.iter().find_map(|b| if let FlowBlock::Table(t) = b { Some(t) } else { None }).unwrap();
    let cell = table.rows[1][1].id.clone();
    let set = |paragraph_ids, borders, border_mode, shading: Option<&str>| Operation::SetBordersShading {
        paragraph_ids,
        range: None,
        borders: Some(borders),
        border_mode,
        shading: shading.map(String::from),
    };
    let fill = set(vec![cell.clone(), p.clone()], vec![BorderSide::Left, BorderSide::Bottom], BorderMode::Replace, Some("#ffee00"));
    let a = product.apply(&a, vec![fill.clone()]).unwrap();
    let (opened, core) = reopen(&product, &a, "borders");
    let table = flow(&opened).sections[0].blocks.iter().find_map(|b| if let FlowBlock::Table(t) = b { Some(t) } else { None }).unwrap();
    assert_eq!(table.rows[1][1].fill.as_deref(), Some("#FFEE00"));
    let doc = core.document();
    let ps = &doc.sections[0].paragraphs;
    let t = ps.iter().flat_map(|p| &p.controls).find_map(|c| if let Control::Table(t) = c { Some(t) } else { None }).unwrap();
    let info = &doc.doc_info;
    let border = |id: u16| &info.border_fills[id as usize - 1];
    let has =
        |i: usize| border(t.cells[i].border_fill_id).borders.each_ref().map(|l| l.line_type != rhwp::model::style::BorderLineType::None);
    assert_eq!(has(4), [true, false, false, true]);
    assert!(has(3)[1] && has(7)[2]);
    let pid = ps.iter().find(|p| !p.text.trim().is_empty()).unwrap().para_shape_id;
    assert_eq!(border(info.para_shapes[pid as usize].border_fill_id).fill.solid.unwrap().background_color, 0xeeff);
    let a = product.apply(&a, vec![fill]).unwrap();
    let again = edit::open_core(&product.save(&a)).unwrap();
    assert_eq!(info.border_fills.len(), again.document().doc_info.border_fills.len());
    let clear = set(vec![cell], vec![BorderSide::Bottom], BorderMode::Toggle, Some("none"));
    let a = product.apply(&a, vec![clear]).unwrap();
    let (opened, _) = reopen(&product, &a, "cleared");
    assert!(flow(&opened).sections[0].blocks.iter().any(|b| matches!(b,FlowBlock::Table(t) if t.rows[1][1].fill.is_none())));
}

fn drawn(product: &Product, a: &Artifact) -> String {
    product
        .engine
        .layout(a, &product.ctx())
        .unwrap()
        .pages
        .into_iter()
        .flat_map(|p| p.primitives)
        .filter_map(|p| match p {
            Primitive::Text { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

#[test]
fn auto_numbered_notes_at_grapheme_boundaries() {
    let product = Product::new();
    let (a, id) = example(&product);
    let ops = vec![
        Operation::InsertFootnote { paragraph_id: id.clone(), offset: 3, text: "FootText".into() },
        Operation::InsertEndnote { paragraph_id: id.clone(), offset: 5, text: "EndText".into() },
    ];
    let a = product.apply(&a, ops).unwrap();
    let (opened, core) = reopen(&product, &a, "notes");
    let p = &core.document().sections[0].paragraphs[0];
    assert_eq!(project::atoms_of(p), [(3, 2), (4, 3)]);
    assert!(matches!(&p.controls[2],Control::Footnote(n) if matches!(&n.paragraphs[0].controls[0],Control::AutoNumber(_))));
    assert!(matches!(&p.controls[3],Control::Endnote(n) if matches!(&n.paragraphs[0].controls[0],Control::AutoNumber(_))));
    for doc in [&a, &opened] {
        let text = drawn(&product, doc);
        assert!(text.contains("FootText") && text.contains("EndText"), "{text}");
    }
    assert!(product.apply(&a, vec![Operation::InsertEndnote { paragraph_id: id, offset: 99, text: "Oops".into() }]).is_err());
}

fn story(part: StoryPart, kind: StoryKind, text: &str) -> Operation {
    Operation::SetStoryText { section: 0, kind, part, paragraph: 0, text: text.into(), fields: true, unlink: false }
}

#[test]
fn stories_replace_text_and_keep_page_fields() {
    use StoryKind::*;
    use StoryPart::*;
    let product = Product::new();
    let (a, _) = example(&product);
    let err = product.apply(&a, vec![story(Header, First, "only")]).unwrap_err();
    assert_eq!(err.code, ErrorCode::UnsupportedOperation);
    assert!(err.message.contains("page break"));
    let ops = vec![
        story(Header, Default, "before"),
        story(Footer, Even, "even foot"),
        story(Header, Even, "even head"),
        story(Footer, Default, "odd foot"),
        story(Header, Default, "Head {PAGE}/{NUMPAGES}"),
    ];
    let a = product.apply(&a, ops).unwrap();
    let (opened, core) = reopen(&product, &a, "stories");
    let controls = &core.document().sections[0].paragraphs[0].controls;
    assert_eq!(controls.len(), 6);
    assert!(matches!(&controls[2],Control::Header(h) if h.paragraphs[0].controls.len()==2));
    assert!(matches!(&controls[3],Control::Footer(h) if h.apply_to==rhwp::model::header_footer::HeaderFooterApply::Even));
    assert!(matches!(&controls[5],Control::Footer(h) if h.apply_to==rhwp::model::header_footer::HeaderFooterApply::Odd));
    for doc in [&a, &opened] {
        let text = drawn(&product, doc);
        assert!(text.replace(' ', "").contains("Head1/1") && text.contains("odd foot") && !text.contains("even"), "{text}");
    }
}

#[test]
fn first_story_keeps_running_fields_and_even_pages() {
    use StoryKind::*;
    use StoryPart::*;
    let product = Product::new();
    let (a, _) = example(&product);
    let a = product.apply(&a, vec![story(Header, Default, "본문 {PAGE}"), story(Header, Even, "짝수")]).unwrap();
    assert!(product.apply(&a, vec![story(Header, First, "표지")]).is_err());
    let section_id = flow(&a).sections[0].id.clone();
    let mut ops = Vec::new();
    for (index, text) in [(1, "TWO"), (2, "THREE")] {
        let p = Paragraph { id: new_id(), runs: vec![TextRun::new(new_id(), text)], style_ref: None,
            format: ParagraphFormat { page_break_before: true, ..ParagraphFormat::default() } };
        ops.push(Operation::InsertFlowBlock { section_id: section_id.clone(), index, block: FlowBlock::Paragraph(p) });
    }
    ops.extend([story(Header, First, "표지"), story(Footer, First, "끝"), story(Header, First, "새 표지")]);
    let a = product.apply(&a, ops).unwrap();
    let a = product.open(&product.save(&a));
    let check = |doc: &Artifact, expected: [&str; 3]| {
        let scene = product.engine.layout(doc, &product.ctx()).unwrap();
        assert_eq!(scene.pages.len(), 3);
        for (i, page) in scene.pages.iter().enumerate() {
            let text: String = page.primitives.iter().filter_map(|p| match p {
                Primitive::Text { text, .. } => Some(text.as_str()),
                _ => None,
            }).collect();
            assert!(text.replace(' ', "").contains(expected[i]), "{i}: {text}");
            assert_eq!(text.contains("끝"), i == 0);
            assert_eq!(text.contains("표지"), i == 0);
        }
    };
    check(&a, ["새표지", "짝수", "본문3"]);
    let a = product.apply(&a, vec![story(Header, Default, "홀수"), story(Header, Even, "짝")]).unwrap();
    check(&product.open(&product.save(&a)), ["새표지", "짝", "홀수"]);
}

#[test]
fn first_story_restores_an_inherited_header_on_an_automatic_second_page() {
    let product = Product::new();
    let a = product.open(include_bytes!("../../hwpx/tests/fixtures/page_stories/en_sections_section.hwp"));
    let FlowBlock::Paragraph(p) = &flow(&a).sections[1].blocks[1] else { panic!() };
    let mut cover = story(StoryPart::Header, StoryKind::First, "COVER");
    let Operation::SetStoryText { section, .. } = &mut cover else { unreachable!() };
    *section = 1;
    let a = product.apply(&a, vec![append(p, &"한글 ".repeat(1000)), story(StoryPart::Header, StoryKind::Default, "BODY"), cover]).unwrap();
    let opened = product.open(&product.save(&a));
    let scene = product.engine.layout(&opened, &product.ctx()).unwrap();
    assert_eq!(scene.pages.len(), 3);
    for (index, page) in scene.pages.iter().enumerate() {
        let shows = |s| page.primitives.iter().any(|p| matches!(p, Primitive::Text { text, .. } if text == s));
        assert_eq!(shows("COVER"), index == 1);
        assert_eq!(shows("BODY"), index != 1);
    }
}

#[test]
fn bookmarks_and_hyperlink_keep_unicode_and_styles() {
    let product = Product::new();
    let (a, id) = example(&product);
    let range = |start, end| TextRange { paragraph_id: id.clone(), start, end };
    let url = "https://example.org/page?q=1;2#here";
    let link = Operation::InsertHyperlink { range: range(2, 5), url: url.into(), tooltip: None };
    let bookmark = Operation::InsertBookmark { range: range(1, 1), name: "지점".into() };
    let a = product
        .apply(&a, vec![bookmark.clone(), link.clone(), Operation::InsertBookmark { range: range(6, 10), name: "범위".into() }])
        .unwrap();
    let (opened, core) = reopen(&product, &a, "fields");
    let p = &core.document().sections[0].paragraphs[0];
    assert!(matches!(&p.controls[2],Control::Bookmark(b) if b.name=="지점"));
    assert!(matches!(&p.controls[4],Control::Field(f) if f.field_type==FieldType::Bookmark && f.ctrl_data_name.as_deref()==Some("범위")));
    for doc in [&a, &opened] {
        let spans = product.engine.text_link_spans(doc, &product.ctx()).unwrap();
        assert_eq!(spans.len(), 1);
        assert_eq!((spans[0].start, spans[0].end, spans[0].url.as_str()), (2, 5, url));
        let p = first_paragraph(doc);
        assert!(p.runs.iter().any(|r| r.text == "𐐀AB" && r.style.underline == Some(true) && r.style.color == "#0000FF"), "{:?}", p.runs);
        assert!(p.runs.last().unwrap().style.underline != Some(true));
    }
    for op in [bookmark, link, Operation::InsertHyperlink { range: range(0, 1), url: "javascript:bad".into(), tooltip: None }] {
        assert!(product.apply(&a, vec![op]).is_err());
    }
}

#[test]
fn four_drawing_types_and_text_boxes() {
    use rhwp::model::shape::{ShapeObject, TextWrap};
    let product = Product::new();
    let (a, id) = example(&product);
    let shape = |shape, width, height, left| Operation::InsertShape {
        paragraph_id: id.clone(),
        offset: 2,
        shape,
        width: width * 12700i64,
        height: height * 12700i64,
        left: left * 12700i64,
        top: 100 * 12700,
    };
    let textbox = |wrap, text: &str, top| Operation::InsertTextBox {
        paragraph_id: id.clone(),
        offset: 1,
        text: text.into(),
        width: 144 * 12700,
        height: 50 * 12700,
        wrap,
        left: 0,
        top: top * 12700i64,
    };
    let ops = vec![
        shape(ShapeKind::Rectangle, 72, 48, 0),
        shape(ShapeKind::Ellipse, 50, 50, 90),
        shape(ShapeKind::Line, 72, 0, 165),
        shape(ShapeKind::Arrow, 85, 42, 255),
    ];
    let a = product.apply(&a, ops).unwrap();
    let (opened, core) = reopen(&product, &a, "shapes");
    let controls = &core.document().sections[0].paragraphs[0].controls;
    let get = |i: usize| match &controls[i] {
        Control::Shape(s) => s.as_ref(),
        _ => panic!(),
    };
    assert!(matches!(get(2), ShapeObject::Rectangle(_)));
    assert!(matches!(get(3), ShapeObject::Ellipse(_)));
    assert!(matches!(get(4),ShapeObject::Line(l) if l.end.y==0));
    assert!(matches!(get(5),ShapeObject::Line(l) if l.drawing.border_line.attr & (1<<16)!=0));
    for doc in [&a, &opened] {
        let scene = product.engine.layout(doc, &product.ctx()).unwrap();
        assert!(
            scene.pages[0]
                .primitives
                .iter()
                .filter(|p| matches!(p, Primitive::Shape { .. } | Primitive::Path { .. } | Primitive::Line { .. }))
                .count()
                >= 4
        );
    }
    assert!(product.apply(&a, vec![shape(ShapeKind::Triangle, 72, 72, 0)]).is_err());
    let ops = vec![
        textbox(None, "Inline", 0),
        textbox(Some(TextBoxWrap::Square), "Square\nSecond", 180),
        textbox(Some(TextBoxWrap::TopAndBottom), "Above", 260),
        textbox(Some(TextBoxWrap::Behind), "Behind", 340),
        textbox(Some(TextBoxWrap::InFront), "Front", 420),
    ];
    let a = product.apply(&a, ops).unwrap();
    let (opened, core) = reopen(&product, &a, "boxes");
    let controls = &core.document().sections[0].paragraphs[0].controls;
    let wraps: Vec<_> = controls
        .iter()
        .filter_map(|c| match c {
            Control::Shape(s) if s.drawing()?.text_box.is_some() => Some((s.common().treat_as_char, s.common().text_wrap)),
            _ => None,
        })
        .collect();
    assert_eq!(wraps.len(), 5);
    for item in [
        (true, TextWrap::Square),
        (false, TextWrap::Square),
        (false, TextWrap::TopAndBottom),
        (false, TextWrap::InFrontOfText),
        (false, TextWrap::BehindText),
    ] {
        assert!(wraps.contains(&item));
    }
    for doc in [&a, &opened] {
        let text = drawn(&product, doc);
        for word in ["Inline", "Square", "Second", "Above", "Behind", "Front"] {
            assert!(text.contains(word), "{text}");
        }
    }
}

#[test]
fn cell_controls_survive_another_save_and_keep_their_ids() {
    let product = Product::new();
    let a = product.open(LETTER);
    let p = crate::kept_records_tests::first_cell_paragraph(&a);
    let id = &p.id;
    let ops = vec![
        Operation::InsertHyperlink {
            range: TextRange { paragraph_id: id.clone(), start: 0, end: 1 },
            url: "mailto:a@example.org".into(),
            tooltip: None,
        },
        Operation::InsertFootnote { paragraph_id: id.clone(), offset: 2, text: "CellNote".into() },
        story(StoryPart::Header, StoryKind::Default, "Report {PAGE}"),
        Operation::InsertBookmark { range: TextRange { paragraph_id: id.clone(), start: 1, end: 1 }, name: "Cell".into() },
    ];
    let a = product.apply(&a, ops).unwrap();
    let p = designllm_flow::find_paragraph(flow(&a), id).unwrap();
    assert!(p.runs.iter().any(|r| r.protected));
    let a = product.apply(&a, vec![append(first_paragraph(&a), " Edit")]).unwrap();
    let (opened, _) = reopen(&product, &a, "cell");
    let spans = product.engine.text_link_spans(&opened, &product.ctx()).unwrap();
    assert_eq!(spans[0].url, "mailto:a@example.org");
    let text = drawn(&product, &opened);
    assert!(text.contains("CellNote") && text.contains("Report") && text.contains("Edit"), "{text}");
}

#[test]
fn inserting_before_a_shape_preserves_the_anchor_and_nested_records() {
    let product = Product::new();
    let (a, id) = example(&product);
    let a = product
        .apply(
            &a,
            vec![
                Operation::InsertShape {
                    paragraph_id: id.clone(),
                    offset: 4,
                    shape: ShapeKind::Rectangle,
                    width: 900000,
                    height: 450000,
                    left: -12700,
                    top: 25400,
                },
                Operation::InsertBookmark { range: TextRange { paragraph_id: id.clone(), start: 0, end: 0 }, name: "Start".into() },
                Operation::InsertFootnote { paragraph_id: id.clone(), offset: 3, text: "first".into() },
                Operation::InsertFootnote { paragraph_id: id.clone(), offset: 2, text: "earlier".into() },
                Operation::InsertHyperlink {
                    range: TextRange { paragraph_id: id.clone(), start: 8, end: 11 },
                    url: "https://example.org".into(),
                    tooltip: None,
                },
                story(StoryPart::Footer, StoryKind::Default, "{PAGE}/{NUMPAGES}"),
            ],
        )
        .unwrap();
    let op = append(first_paragraph(&a), " Edit");
    let a = product.apply(&a, vec![op]).unwrap();
    let (opened, core) = reopen(&product, &a, "combined");
    let p = &core.document().sections[0].paragraphs[0];
    let (k, shape) = p
        .controls
        .iter()
        .enumerate()
        .find_map(|(k, c)| match c {
            Control::Shape(s) => Some((k, s)),
            _ => None,
        })
        .unwrap();
    assert_eq!(p.control_text_positions()[k], 4);
    assert_eq!(shape.common().horizontal_offset as i32, -100);
    let text = drawn(&product, &opened);
    assert!(text.contains("earlier") && text.contains("first") && text.contains("Edit"), "{text}");
}

#[test]
fn picture_size_keeps_the_image_and_original_coordinates() {
    let product = Product::new();
    let input = include_bytes!("../../../../fixtures/hwp/test-image.hwp");
    let a = product.open(input);
    let image = flow(&a).sections[0].blocks.iter().find_map(|b| match b {
        FlowBlock::Image(n) => Some(n),
        _ => None,
    }).unwrap();
    let size = |node_id: &Id, x, w, h| Operation::SetGeometry {
        node_id: node_id.clone(),
        bounds: Rect { x, y: 0, width: w * EMU_PER_HWPUNIT, height: h * EMU_PER_HWPUNIT },
    };
    for op in [size(&image.id, 1, 10, 10), size(&image.id, 0, 0, 10), size(&flow(&a).sections[0].id, 0, 10, 10)] {
        assert!(product.apply(&a, vec![op]).is_err());
    }
    let ids = IdMap::from_mappings(&a.native.as_ref().unwrap().mappings).unwrap();
    let &[s, p, c] = ids.loc(&image.id).unwrap().path.as_slice() else { panic!() };
    let original = inspect::open(input).unwrap();
    let old = original.picture_at(s, p, c).unwrap();
    for at in [36, 40] {
        let mut rs = original.records["/BodyText/Section0"].clone();
        let shape = rs.iter_mut().find(|r| r.tag == inspect::TAG_SHAPE_COMPONENT).unwrap();
        shape.payload[at] |= 1;
        assert!(edit::resize_picture(&mut rs, p, c, &image.bounds).is_err());
    }
    let changed = product.apply(&a, vec![size(&image.id, 0, 12345, 4321), size(&image.id, 0, 7401, 9342)]).unwrap();
    let (opened, _) = reopen(&product, &changed, "resized");
    let saved = inspect::open(&product.save(&opened)).unwrap();
    let new = saved.picture_at(s, p, c).unwrap();
    assert_eq!((new.width, new.height), (7401, 9342));
    assert_eq!(new.current, (7401, 9342));
    assert_eq!(new.rotation_center, (3700, 4671));
    assert_eq!(new.matrices[1], [7401. / 15900., 0., 0., 0., 9342. / 15180., 0.]);
    assert_eq!((new.original, new.points, new.crop, new.bin_id), (old.original, old.points, old.crop, old.bin_id));
    assert_eq!(image_hashes(flow(&a)), image_hashes(flow(&opened)));
}

#[test]
fn editing_existing_notes_preserves_number_and_format() {
    let product = Product::new();
    let (a, id) = example(&product);
    let a = product.apply(&a, vec![
        Operation::InsertFootnote { paragraph_id: id.clone(), offset: 3, text: "FootText".into() },
        Operation::InsertEndnote { paragraph_id: id, offset: 5, text: "EndText".into() },
    ]).unwrap();
    let (opened, before) = reopen(&product, &a, "note_source");
    let scene = product.engine.layout(&opened, &product.ctx()).unwrap();
    let edit = |body: &str, start, end, value: &str| {
        let paragraph_id = scene.pages.iter().flat_map(|page| &page.primitives).find_map(|p| match p {
            Primitive::Text { node_id, text, .. } if text.contains(body) => node_id.rsplit_once(".r").map(|(id, _)| id.to_owned()),
            _ => None,
        }).unwrap();
        Operation::ReplaceText { range: TextRange { paragraph_id, start, end }, text: value.into() }
    };
    for op in [edit("Foot", 0, 1, "X"), edit("End", 2, 20, "X"), edit("Foot", 2, 3, "x\n")] {
        assert!(product.apply(&opened, vec![op]).is_err());
    }
    let changed = product.apply(&opened, vec![
        edit("Foot", 2, 6, "각주"), edit("End", 2, 5, ""), edit("End", 2, 2, "미주"),
    ]).unwrap();
    let (opened, after) = reopen(&product, &changed, "note_edit");
    let text = drawn(&product, &opened);
    assert!(text.contains("각주Text") && text.contains("미주Text"), "{text}");
    for i in [2, 3] {
        let note = |core: &Core| match &core.document().sections[0].paragraphs[0].controls[i] {
            Control::Footnote(n) => n.paragraphs[0].clone(),
            Control::Endnote(n) => n.paragraphs[0].clone(),
            _ => panic!(),
        };
        let (a, b) = (note(&before), note(&after));
        assert_eq!(a.para_shape_id, b.para_shape_id);
        assert_eq!(a.char_shapes[0].char_shape_id, b.char_shapes[0].char_shape_id);
        assert!(matches!((&a.controls[0], &b.controls[0]), (Control::AutoNumber(x), Control::AutoNumber(y)) if x.number == y.number && x.number_type == y.number_type));
    }
}

#[test]
fn an_inserted_picture_can_be_resized_in_the_same_change() {
    let product = Product::new();
    let (a, _) = example(&product);
    let asset = product.ctx().assets.put(include_bytes!("../../../../fixtures/assets/pixel.png"), "image/png").unwrap();
    let bounds = Rect { x: 0, y: 0, width: 8504 * EMU_PER_HWPUNIT, height: 5669 * EMU_PER_HWPUNIT };
    let image = Node {
        id: new_id(), kind: NodeKind::Image, bounds, text: String::new(), style: Style::default(), asset: Some(asset),
        children: vec![], layout: None, interactions: vec![], variants: Default::default(), ext: Default::default(),
    };
    let node_id = image.id.clone();
    let output = product.apply(&a, vec![
        Operation::InsertFlowBlock { section_id: flow(&a).sections[0].id.clone(), index: 1, block: FlowBlock::Image(image) },
        Operation::SetGeometry { node_id, bounds: Rect { width: 12345 * EMU_PER_HWPUNIT, height: 4321 * EMU_PER_HWPUNIT, ..bounds } },
    ]).unwrap();
    let (opened, _) = reopen(&product, &output, "resized_new");
    let pic = inspect::open(&product.save(&opened)).unwrap().picture_at(0, 1, 0).unwrap();
    assert_eq!((pic.original, pic.current), ((8504, 5669), (12345, 4321)));
    assert_eq!(pic.rotation_center, (6172, 2160));
}
