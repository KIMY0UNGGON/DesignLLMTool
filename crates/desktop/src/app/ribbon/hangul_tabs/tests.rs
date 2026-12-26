//! 입력, 쪽 and 표 레이아웃 in HWP and HWPX documents, driven through the window: the drawn buttons are clicked, and the document
//! and the file saved and opened again are read back.

use super::super::hangul::tests::{click_button, control, controls, filled, flow, paragraph_id, save_and_reopen, save_and_reopen_id, scratch, select, KINDS};
use super::*;
use crate::app::doc_tree::paragraph_text;
use crate::app::test_support::{drawn_text, Host, Window};
use crate::commands::CommandScope;
use designllm_contracts::{FlowBlock, FlowDocument, Paragraph, Table, TableCell, TextRun, EMU_PER_MM};

/// Every operation of the changes the window sent from call `from` on, by its name.
fn operations(window: &Window, from: usize) -> Vec<String> {
    let changes = window.calls[from..].iter().filter(|(method, _, _)| method == "changes.apply");
    changes
        .flat_map(|(_, params, _)| params["operations"].as_array().cloned().unwrap_or_default())
        .map(|op| op["op"].as_str().unwrap_or_default().to_owned())
        .collect()
}

fn table(rows: &[&[&str]]) -> FlowBlock {
    let cell = |text: &str| TableCell {
        id: designllm_contracts::new_id(),
        fill: None,
        vertical_align: None,
        padding: Default::default(),
        column_span: 1,
        row_span: 1,
        blocks: vec![FlowBlock::Paragraph(Paragraph {
            id: designllm_contracts::new_id(),
            style_ref: None,
            format: Default::default(),
            runs: vec![TextRun::new(designllm_contracts::new_id(), text)],
        })],
    };
    FlowBlock::Table(Table {
        id: designllm_contracts::new_id(),
        column_widths: vec![40 * EMU_PER_MM; rows[0].len()],
        rows: rows.iter().map(|row| row.iter().map(|text| cell(text)).collect()).collect(),
        style: Default::default(),
    })
}

fn open(host: &mut Host, kind: &str, rows: &[&[&str]]) -> (String, Window) {
    let (id, mut window) = filled(host, kind, &["본문 문단"], Some(table(rows)));
    window.width = 1600.0;
    (id, window)
}

fn first_table(document: &FlowDocument) -> Option<&Table> {
    document.sections.iter().flat_map(|section| &section.blocks).find_map(|block| match block {
        FlowBlock::Table(table) => Some(table),
        _ => None,
    })
}

/// The text of a cell, its paragraphs joined by "|".
fn cell_text(cell: &TableCell) -> String {
    let texts = cell.blocks.iter().filter_map(|block| match block {
        FlowBlock::Paragraph(paragraph) => Some(paragraph_text(paragraph)),
        _ => None,
    });
    texts.collect::<Vec<_>>().join("|")
}

fn cells(document: &FlowDocument) -> Vec<Vec<String>> {
    first_table(document).expect("a table").rows.iter().map(|row| row.iter().map(cell_text).collect()).collect()
}

/// The first paragraph of the cell whose text is `text`.
fn cell_paragraph(host: &mut Host, id: &str, text: &str) -> String {
    let document = flow(host, id);
    let found = first_table(&document).expect("a table").rows.iter().flatten().find(|cell| cell_text(cell) == text);
    match found.and_then(|cell| cell.blocks.first()) {
        Some(FlowBlock::Paragraph(paragraph)) => paragraph.id.clone(),
        _ => panic!("a cell {text:?}"),
    }
}

fn open_tab(window: &mut Window, host: &mut Host, tab: &str) {
    window.step(host, "nav.ribbon_tab", json!({ "tab": tab })).expect("the tab opens");
    window.settled_draw(host, 1.0);
}

/// Puts the caret in the cell `text` and opens 표 레이아웃.
fn caret_in(window: &mut Window, host: &mut Host, id: &str, text: &str) {
    let paragraph = cell_paragraph(host, id, text);
    select(window, host, &paragraph, 1, 1);
    open_tab(window, host, "word_table");
}

/// Clicks `label`, which must send exactly `expected` and leave no error notice.
fn click(window: &mut Window, host: &mut Host, label: &str, expected: &[&str]) {
    window.app.notices.clear();
    let from = window.calls.len();
    click_button(window, host, label);
    assert_eq!(operations(window, from), expected, "{label}: {:?}", window.message());
    let notice = window.app.notices.current(std::time::Instant::now());
    assert!(notice.is_none_or(|notice| notice.severity != crate::notice::Severity::Error), "{label}: {:?}", notice.map(|n| &n.text));
    window.settled_draw(host, 1.0);
}

fn reopened(host: &mut Host, id: &str, kind: &str) -> FlowDocument {
    let dir = scratch("tabs");
    let document = save_and_reopen(host, id, kind, &dir);
    let _ = std::fs::remove_dir_all(&dir);
    document
}

#[test]
fn the_hangul_tab_commands_are_registered_and_scoped_to_the_kinds_whose_engine_runs_them() {
    let mut host = Host::start();
    for (kind, hangul) in [("hwp", true), ("hwpx", true), ("docx", false)] {
        let id = host.create(kind, "문서");
        let mut window = Window::open(&mut host, &id);
        window.app.screen = crate::app::Screen::Editor;
        window.settled_draw(&mut host, 1.0);
        for id in HANGUL_TAB_COMMANDS {
            let spec = crate::commands::find(id).unwrap_or_else(|| panic!("{id} is registered"));
            assert!(crate::commands::available(id) && crate::commands::core_calls(id).is_some(), "{id} is wired");
            let on = window.app.command_enabled_for_current_kind(id);
            assert_eq!(on, hangul || spec.scope != CommandScope::Hangul, "{kind}: {id} ({:?})", spec.scope);
        }
        for id in AUTHOR_COMMANDS {
            assert!(crate::commands::available(id) && crate::commands::core_calls(id).is_some(), "{id} is wired");
            assert!(window.app.command_enabled_for_current_kind(id), "{kind}: {id}");
        }
        // The operations only the DOCX engine has. The borders and shading of a paragraph or of characters are not drawn in HWPX.
        for id in ["add.page_break", "doc.column_break"] {
            assert_eq!(window.app.command_enabled_for_current_kind(id), !hangul, "{kind}: {id}");
        }
    }
    for (id, scope) in [
        ("doc.table.insert_rows_above", CommandScope::Flow),
        ("doc.table.delete_columns", CommandScope::Flow),
        ("doc.table.merge_cells", CommandScope::Flow),
        ("doc.table.unmerge_cell", CommandScope::Hangul),
        ("doc.page_break", CommandScope::Hangul),
        ("doc.table.split_cell", CommandScope::Flow),
        ("doc.table.cell_borders", CommandScope::Flow),
        ("doc.column_break", CommandScope::Docx),
    ] {
        assert_eq!(crate::commands::find(id).expect("registered").scope, scope, "{id}");
    }
}

#[test]
fn hwp_and_hwpx_show_the_hangul_tabs_and_the_table_tab_only_in_a_table() {
    for kind in KINDS {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &[&["a1", "a2"], &["b1", "b2"]]);
        let tabs = |window: &mut Window, host: &mut Host| -> Vec<String> {
            // The frames of one draw each record the tabs, and the title bar's ribbon button has a label of its own.
            let mut found: Vec<String> = Vec::new();
            for label in controls(window, host).into_iter().map(|c| c.label).filter(|label| label.starts_with("리본 ") && !label.contains("Ctrl")) {
                if !found.contains(&label) {
                    found.push(label);
                }
            }
            found
        };
        let body = paragraph_id(&mut host, &id, "본문 문단");
        select(&mut window, &mut host, &body, 1, 1);
        assert_eq!(tabs(&mut window, &mut host), ["리본 홈", "리본 삽입", "리본 쪽", "리본 보기"], "{kind}");
        caret_in(&mut window, &mut host, &id, "a1");
        assert_eq!(tabs(&mut window, &mut host), ["리본 홈", "리본 삽입", "리본 쪽", "리본 보기", "리본 표 레이아웃"], "{kind}");
        let output = egui::FullOutput { shapes: window.shapes.clone(), ..Default::default() };
        for label in ["입력", "쪽", "표 레이아웃"] {
            assert!(drawn_text(&output).iter().any(|text| text == label), "{kind}: the tab {label}");
        }
        // Leaving the table leaves the tab.
        select(&mut window, &mut host, &body, 1, 1);
        assert!(!controls(&mut window, &mut host).iter().any(|c| c.label == "위에 줄 추가"), "{kind}: no table buttons outside a table");
    }
}

#[test]
fn hwp_and_hwpx_rows_and_columns_are_added_and_deleted_and_saved() {
    let rows = |rows: &[&[&str]]| -> Vec<Vec<String>> { rows.iter().map(|row| row.iter().map(|text| text.to_string()).collect()).collect() };
    let cases: [(&str, &str, Vec<Vec<String>>); 6] = [
        ("위에 줄 추가", "b1", rows(&[&["a1", "a2"], &["", ""], &["b1", "b2"]])),
        ("아래에 줄 추가", "b1", rows(&[&["a1", "a2"], &["b1", "b2"], &["", ""]])),
        ("왼쪽에 칸 추가", "a2", rows(&[&["a1", "", "a2"], &["b1", "", "b2"]])),
        ("오른쪽에 칸 추가", "a2", rows(&[&["a1", "a2", ""], &["b1", "b2", ""]])),
        ("줄 지우기", "a1", rows(&[&["b1", "b2"]])),
        ("칸 지우기", "a1", rows(&[&["a2"], &["b2"]])),
    ];
    for kind in KINDS {
        for (label, caret, expected) in &cases {
            let mut host = Host::start();
            let (id, mut window) = open(&mut host, kind, &[&["a1", "a2"], &["b1", "b2"]]);
            caret_in(&mut window, &mut host, &id, caret);
            click(&mut window, &mut host, label, &["edit_office_object"]);
            assert_eq!(&cells(&flow(&mut host, &id)), expected, "{kind}: {label}");
            // The caret is still in the table, so the next click has a target.
            assert!(window.app.word_table_cells().is_some(), "{kind}: {label} keeps the caret in the table");
            assert_eq!(&cells(&reopened(&mut host, &id, kind)), expected, "{kind}: {label}, saved and opened again");
        }
    }
}

#[test]
fn hwp_and_hwpx_delete_is_off_on_the_last_line_and_the_table_goes_with_its_own_button() {
    for kind in KINDS {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &[&["a1", "a2"]]);
        caret_in(&mut window, &mut host, &id, "a1");
        assert!(!control(&mut window, &mut host, "줄 지우기").enabled, "{kind}: the only row stays");
        assert!(control(&mut window, &mut host, "칸 지우기").enabled, "{kind}: one of two columns can go");
        click(&mut window, &mut host, "표 지우기", &["remove_node"]);
        assert!(first_table(&flow(&mut host, &id)).is_none(), "{kind}: the table is gone");
        assert!(first_table(&reopened(&mut host, &id, kind)).is_none(), "{kind}: and stays gone in the file");
    }
}

#[test]
fn hwp_and_hwpx_merge_and_unmerge_cells() {
    for kind in KINDS {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &[&["a1", "a2"], &["b1", "b2"], &["c1", "c2"]]);
        caret_in(&mut window, &mut host, &id, "a1");
        for label in ["셀 합치기", "병합 해제"] {
            assert!(!control(&mut window, &mut host, label).enabled, "{kind}: {label} needs more than one plain cell");
        }
        let (a1, b1) = (cell_paragraph(&mut host, &id, "a1"), cell_paragraph(&mut host, &id, "b1"));
        crate::app::story_range_tests::select(&mut window, &mut host, (&a1, 0), (&b1, 1));
        window.settled_draw(&mut host, 1.0);
        click(&mut window, &mut host, "셀 합치기", &["edit_office_object"]);
        let merged = |document: &FlowDocument| {
            let cell = &first_table(document).expect("a table").rows[0][0];
            (cell_text(cell), cell.row_span, cell.column_span)
        };
        assert_eq!(merged(&flow(&mut host, &id)), ("a1|b1".into(), 2, 1), "{kind}: merged");
        assert_eq!(merged(&reopened(&mut host, &id, kind)), ("a1|b1".into(), 2, 1), "{kind}: merged in the file");

        // A line edit from the merged cell acts past the whole cell, as Hangul's does.
        select(&mut window, &mut host, &a1, 1, 1);
        click(&mut window, &mut host, "아래에 줄 추가", &["edit_office_object"]);
        let texts = cells(&flow(&mut host, &id));
        assert_eq!(texts.last().expect("rows"), &["c1", "c2"], "{kind}: {texts:?}");
        assert_eq!((texts.len(), texts[2].as_slice()), (4, &[String::new(), String::new()][..]), "{kind}: the new row follows the merged cell");

        select(&mut window, &mut host, &a1, 1, 1);
        click(&mut window, &mut host, "병합 해제", &["edit_office_object"]);
        assert_eq!(merged(&flow(&mut host, &id)), ("a1|b1".into(), 1, 1), "{kind}: unmerged");
        assert_eq!(merged(&reopened(&mut host, &id, kind)), ("a1|b1".into(), 1, 1), "{kind}: unmerged in the file");
    }
}

/// 개체 > 표 편집 in HWPX: the window lists the document's tables, and its edits land and are listed again.
#[test]
fn the_hwpx_table_window_lists_the_tables_and_edits_a_cell() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, "hwpx", &[&["a1", "a2"], &["b1", "b2"]]);
    open_tab(&mut window, &mut host, "home");
    window.width = 2000.0;
    window.settled_draw(&mut host, 1.0);
    let from = window.calls.len();
    window.app.open_office_editor();
    window.settle(&mut host);
    window.settled_draw(&mut host, 1.0);
    assert!(window.calls[from..].iter().all(|(_, params, _)| params["office_objects"] != true), "the HWPX engine has no object listing to ask for");
    let texts = |window: &Window| drawn_text(&egui::FullOutput { shapes: window.shapes.clone(), ..Default::default() });
    let drawn = texts(&window);
    for text in ["표 1 · 2 × 2", "a1", "a2", "b1", "b2"] {
        assert!(drawn.iter().any(|shown| shown == text), "{text} is listed: {drawn:?}");
    }
    let object_id = first_table(&flow(&mut host, &id)).expect("a table").id.clone();
    let edit = designllm_contracts::OfficeEdit::TableText { row: 1, column: 0, text: "새 글".into() };
    let operation = designllm_contracts::Operation::EditOfficeObject { object_id, edit };
    let (intents, revision) = (operation.intents(), host.artifact(&id).revision);
    window.app.apply_changes(vec![operation], intents, revision, crate::app::PendingAction::OfficeEdit { artifact_id: id.clone() });
    window.settle(&mut host);
    window.settled_draw(&mut host, 1.0);
    assert_eq!(cells(&flow(&mut host, &id)), [["a1", "a2"], ["새 글", "b2"]]);
    assert!(texts(&window).iter().any(|shown| shown == "새 글"), "the window lists the new text");
}

#[test]
fn hwp_and_hwpx_page_break_splits_at_the_caret() {
    for kind in KINDS {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &[&["a1", "a2"]]);
        caret_in(&mut window, &mut host, &id, "a1");
        open_tab(&mut window, &mut host, "page_layout");
        assert!(!control(&mut window, &mut host, "쪽 나누기").enabled, "{kind}: a cell takes no page break");
        assert!(window.step(&mut host, "doc.page_break", json!({})).is_err(), "{kind}: and the command says so");

        for (tab, caret, before, after) in [("page_layout", 2, "본문", " 문단"), ("insert", 1, "본", "문")] {
            let paragraph = paragraph_id(&mut host, &id, if tab == "insert" { "본문" } else { "본문 문단" });
            select(&mut window, &mut host, &paragraph, caret, caret);
            open_tab(&mut window, &mut host, tab);
            click(&mut window, &mut host, "쪽 나누기", &["split_paragraph", "set_paragraph_format"]);
            for document in [flow(&mut host, &id), reopened(&mut host, &id, kind)] {
                let paragraphs: Vec<(String, bool)> = document.sections[0].blocks.iter().filter_map(|block| match block {
                    FlowBlock::Paragraph(p) => Some((paragraph_text(p), p.format.page_break_before)),
                    _ => None,
                }).collect();
                assert!(paragraphs.contains(&(before.into(), false)), "{kind} {tab}: {paragraphs:?}");
                assert!(paragraphs.contains(&(after.into(), true)), "{kind} {tab}: {paragraphs:?}");
            }
            let caret = window.app.selection_anchor();
            assert_eq!(caret, Some(paragraph_id(&mut host, &id, after)), "{kind} {tab}: the caret starts the new page");
        }
    }
}

#[test]
fn hwp_and_hwpx_section_break_requires_a_body_caret_and_reopens_three_sections() {
    for kind in KINDS {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &[&["cell"]]);
        caret_in(&mut window, &mut host, &id, "cell");
        open_tab(&mut window, &mut host, "page_layout");
        assert!(window.step(&mut host, "doc.section_break", json!({})).is_err());
        assert!(!control(&mut window, &mut host, "구역 나누기").enabled);

        let (id, mut window) = filled(&mut host, kind, &["하나", "둘"], None);
        open_tab(&mut window, &mut host, "page_layout");
        assert!(!control(&mut window, &mut host, "구역 나누기").enabled);
        for (text, ops) in [("하나", &["insert_section_break"][..]), ("둘", &["insert_flow_block", "insert_section_break"][..])] {
            let paragraph = paragraph_id(&mut host, &id, text);
            select(&mut window, &mut host, &paragraph, 1, 1);
            assert!(window.step(&mut host, "doc.section_break", json!({"start":"continuous"})).is_err());
            click(&mut window, &mut host, "구역 나누기", ops);
        }
        for doc in [flow(&mut host, &id), reopened(&mut host, &id, kind)] {
            let texts: Vec<_> = doc.sections.iter().map(|s| match &s.blocks[..] {
                [FlowBlock::Paragraph(p)] => paragraph_text(p),
                _ => panic!("expected one paragraph per section"),
            }).collect();
            assert_eq!(texts, ["하나", "둘", ""], "{kind}");
        }
    }
}

#[test]
fn hangul_multi_paragraph_selection_uses_its_own_margins_and_disables_symbol_replacement() {
    let mut host = Host::start();
    let (id, mut w) = filled(&mut host, "hwpx", &["A", "B", "C"], None);
    w.width = 1800.0;
    let [a, b, c] = ["A", "B", "C"].map(|s| paragraph_id(&mut host, &id, s));
    w.step(&mut host, "doc.paragraph_format", json!({"paragraph_id": a, "left_indent": 20})).unwrap();
    w.app.set_selection(designllm_contracts::Selection { node_ids: vec![b.clone(), c.clone()], text_range: None });
    w.settle(&mut host);
    click(&mut w, &mut host, "문단 간격·첫 줄", &[]);
    click(&mut w, &mut host, "왼쪽 여백 넣기", &["set_paragraph_format", "set_paragraph_format"]);
    let document = flow(&mut host, &id);
    let margins = [a, b, c].map(|p| {
        let f = &designllm_flow::tree::find_paragraph(&document, &p).unwrap().format;
        f.left_indent / designllm_contracts::EMU_PER_PT
    });
    assert_eq!(margins, [20, 10, 10]);
    open_tab(&mut w, &mut host, "insert");
    assert!(!control(&mut w, &mut host, "기호").enabled);
}

#[test]
fn hangul_symbol_gallery_inserts_at_the_caret_and_replaces_a_selection() {
    for kind in KINDS {
        let mut host = Host::start();
        let (id, mut w) = filled(&mut host, kind, &["가나"], None);
        open_tab(&mut w, &mut host, "insert");
        assert!(!control(&mut w, &mut host, "기호").enabled);
        let body = paragraph_id(&mut host, &id, "가나");
        for (from, to, symbol) in [(1, 1, "※"), (2, 3, "㈜")] {
            select(&mut w, &mut host, &body, from, to);
            click(&mut w, &mut host, "기호", &[]);
            let items = controls(&mut w, &mut host);
            for label in SYMBOLS {
                assert!(items.iter().any(|item| item.label == label && item.enabled), "{kind}: {label}");
            }
            click(&mut w, &mut host, symbol, &["replace_text"]);
        }
        assert!(reopened(&mut host, &id, kind).sections[0].blocks.iter().any(|block|
            matches!(block, FlowBlock::Paragraph(p) if paragraph_text(p) == "가※㈜")));
    }
}

/// 입력 > 그림 크기 starts with the current dimensions and saves the new size in both Hangul formats.
#[test]
fn hangul_picture_size_dialog_resizes_and_saves() {
    for kind in KINDS {
        let mut host = Host::start();
        let folder = scratch("picture");
        let path = folder.join("picture.png");
        image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 80, 40, 255])).save(&path).expect("the picture is written");
        let asset = host.call("asset.import", json!({ "path": path.to_string_lossy() })).expect("imported");
        let _ = std::fs::remove_dir_all(&folder);
        let picture = FlowBlock::Image(designllm_contracts::Node {
            id: designllm_contracts::new_id(),
            kind: designllm_contracts::NodeKind::Image,
            bounds: designllm_contracts::Rect { x: 0, y: 0, width: 30 * EMU_PER_MM, height: 30 * EMU_PER_MM },
            text: String::new(),
            style: Default::default(),
            asset: Some(serde_json::from_value(asset).expect("an asset")),
            children: vec![],
            layout: None,
            interactions: vec![],
            variants: Default::default(),
            ext: Default::default(),
        });
        let (id, mut window) = filled(&mut host, kind, &["본문 문단"], Some(picture));
        window.width = 1600.0;
        let image = |document: &FlowDocument| {
            let found = document.sections[0].blocks.iter().find_map(|block| match block {
                FlowBlock::Image(image) => Some((image.id.clone(), mm(image.bounds.width).round() as i64, mm(image.bounds.height).round() as i64)),
                _ => None,
            });
            found.expect("a picture")
        };
        let (picture, width, height) = image(&flow(&mut host, &id));
        assert_eq!((width, height), (30, 30), "{kind}");
        open_tab(&mut window, &mut host, "insert");
        assert!(window.app.command_enabled_for_current_kind("doc.picture_size"), "{kind}");
        let button = |window: &mut Window, host: &mut Host| controls(window, host).into_iter().rfind(|control| control.label == "그림 크기");
        assert!(!button(&mut window, &mut host).expect("drawn").enabled, "no picture is selected");
        window.app.set_selection(designllm_contracts::Selection { node_ids: vec![picture.clone()], text_range: None });
        window.settle(&mut host);
        window.settled_draw(&mut host, 1.0);
        click(&mut window, &mut host, "그림 크기", &[]);
        let dialog = super::super::docx_tabs::open_docx_dialog(&window.ctx);
        let Some(DocxDialog::PictureSize { image_id, width, height }) = dialog else { panic!("the dialog opens: {dialog:?}") };
        assert_eq!((image_id.as_str(), width.round(), height.round()), (picture.as_str(), 30.0, 30.0));
        super::super::docx_tabs::open_dialog(&window.ctx, DocxDialog::PictureSize { image_id, width: 50.0, height: 20.0 });
        window.settled_draw(&mut host, 1.0);
        click(&mut window, &mut host, "확인", &["set_geometry"]);
        assert_eq!(image(&flow(&mut host, &id)), (picture, 50, 20));
        let (_, width, height) = image(&reopened(&mut host, &id, kind));
        assert_eq!((width, height), (50, 20), "the file keeps the size");
    }
}

/// 보기 > 편집 기호 and 눈금자 by their check boxes, and 홈 > 모양 복사: a click copies the shape at the caret, and the next click in the
/// text would put it down. 배분 정렬 is saved in both formats.
#[test]
fn hwp_and_hwpx_view_checks_painter_and_distribute_buttons() {
    for kind in KINDS {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &[&["a1", "a2"]]);
        window.width = 2000.0;
        open_tab(&mut window, &mut host, "view");
        for on in [true, false] {
            click(&mut window, &mut host, "편집 기호 표시", &[]);
            click(&mut window, &mut host, "눈금자", &[]);
            let texts = drawn_text(&egui::FullOutput { shapes: window.shapes.clone(), ..Default::default() });
            assert_eq!(texts.iter().any(|text| text == "¶"), on, "{kind}: the marks");
            assert_eq!(window.app.view_ref().ruler, on, "{kind}: the ruler");
        }
        let body = paragraph_id(&mut host, &id, "본문 문단");
        select(&mut window, &mut host, &body, 1, 1);
        open_tab(&mut window, &mut host, "home");
        assert!(window.app.doc_painter.is_none(), "{kind}");
        click(&mut window, &mut host, "모양 복사", &[]);
        assert!(window.app.doc_painter.is_some(), "{kind}: 모양 복사 holds the shape");
        click(&mut window, &mut host, "모양 복사", &[]);
        assert!(window.app.doc_painter.is_none(), "{kind}: pressed again it lets go");
        click(&mut window, &mut host, "배분 정렬", &["set_paragraph_format"]);
        let aligned = |document: &FlowDocument| document.sections[0].blocks.iter().find_map(|block| match block {
            FlowBlock::Paragraph(p) if paragraph_text(p) == "본문 문단" => Some(p.format.align.clone()),
            _ => None,
        });
        assert_eq!(aligned(&reopened(&mut host, &id, kind)).as_deref(), Some("distribute"), "{kind}: in the file");
    }
}

#[test]
fn hwp_and_hwpx_orientation_paper_and_margins_are_saved() {
    for kind in KINDS {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &[&["a1", "a2"]]);
        // The caret in a cell names the section that holds the table.
        caret_in(&mut window, &mut host, &id, "a1");
        open_tab(&mut window, &mut host, "page_layout");
        let size = |document: &FlowDocument| {
            let size = &document.sections[0].setup.size;
            (mm(size.width).round() as i64, mm(size.height).round() as i64)
        };
        assert_eq!(size(&flow(&mut host, &id)), (210, 297), "{kind}: a new document is A4");
        click(&mut window, &mut host, "가로", &["set_page_setup"]);
        assert_eq!(size(&flow(&mut host, &id)), (297, 210), "{kind}: 가로");
        assert_eq!(size(&reopened(&mut host, &id, kind)), (297, 210), "{kind}: 가로 in the file");
        click(&mut window, &mut host, "세로", &["set_page_setup"]);
        click(&mut window, &mut host, "용지 크기", &[]);
        click(&mut window, &mut host, "A3", &["set_page_setup"]);
        assert_eq!(size(&reopened(&mut host, &id, kind)), (297, 420), "{kind}: A3 in the file");

        click(&mut window, &mut host, "쪽 여백", &[]);
        assert!(matches!(super::super::docx_tabs::open_docx_dialog(&window.ctx), Some(DocxDialog::Margins { .. })), "{kind}: 쪽 여백 opens its dialog");
        window.step(&mut host, "doc.page_setup", json!({ "margin_top": 40, "margin_bottom": 35, "margin_left": 20, "margin_right": 25 })).expect("the margins");
        let setup = reopened(&mut host, &id, kind).sections[0].setup.clone();
        let margins = [setup.margin_top, setup.margin_bottom, setup.margin_left, setup.margin_right].map(|margin| mm(margin).round() as i64);
        assert_eq!(margins, [40, 35, 20, 25], "{kind}: the margins in the file");

        window.step(&mut host, "doc.page_setup", json!({"columns": 2})).expect("columns");
        assert_eq!(reopened(&mut host, &id, kind).sections[0].setup.columns.count, 2);
        let revision = host.artifact(&id).revision;
        assert!(window.step(&mut host, "doc.page_setup", json!({"section_start": "continuous"})).is_err());
        assert_eq!(host.artifact(&id).revision, revision, "{kind}: a refused setup changes nothing");
    }
}

/// The document's file as saved now: the section part and the header part.
fn saved_parts(host: &mut Host, id: &str) -> (String, String) {
    let dir = scratch("parts");
    let path = dir.join("saved.hwpx");
    let revision = host.artifact(id).revision;
    host.call("artifact.save", json!({
        "request_id": designllm_contracts::new_id(), "artifact_id": id, "expected_revision": revision,
        "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
    }))
    .expect("saved");
    let package = designllm_package::Package::open(&std::fs::read(&path).expect("the file")).expect("a package");
    let _ = std::fs::remove_dir_all(&dir);
    let part = |name: &str| String::from_utf8(package.part(name).expect(name).to_vec()).expect("UTF-8");
    (part("Contents/section0.xml"), part("Contents/header.xml"))
}

/// Puts `dialog` in the open dialog's place, as typing in its fields does, and clicks 확인.
fn confirm(window: &mut Window, host: &mut Host, dialog: DocxDialog, expected: &str) {
    open_dialog(&window.ctx, dialog);
    window.settled_draw(host, 1.0);
    click(window, host, "확인", &[expected]);
    assert_eq!(super::super::docx_tabs::open_docx_dialog(&window.ctx), None, "the dialog closes");
}

/// 입력 > 참조 and 개체 in HWPX: each button opens its dialog or menu and the file keeps the result.
#[test]
fn hwpx_notes_links_bookmarks_shapes_and_text_boxes_are_inserted_and_saved() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, "hwpx", &[&["a1", "a2"]]);
    let body = paragraph_id(&mut host, &id, "본문 문단");
    select(&mut window, &mut host, &body, 2, 2);
    open_tab(&mut window, &mut host, "insert");
    click(&mut window, &mut host, "각주", &[]);
    confirm(&mut window, &mut host, DocxDialog::Footnote { text: "각주 글".into() }, "insert_footnote");
    select(&mut window, &mut host, &body, 3, 3);
    click(&mut window, &mut host, "미주", &[]);
    confirm(&mut window, &mut host, DocxDialog::Endnote { text: "미주 글".into() }, "insert_endnote");
    select(&mut window, &mut host, &body, 0, 2);
    click(&mut window, &mut host, "하이퍼링크", &[]);
    assert!(!controls(&mut window, &mut host).iter().any(|c| c.label == "화면 설명"), "a Hangul link has no tooltip");
    confirm(&mut window, &mut host, DocxDialog::Hyperlink { url: "https://example.com/".into(), tooltip: String::new() }, "insert_hyperlink");
    select(&mut window, &mut host, &body, 0, 2);
    click(&mut window, &mut host, "책갈피", &[]);
    confirm(&mut window, &mut host, DocxDialog::Bookmark { name: "자리".into() }, "insert_bookmark");
    let (section, _) = saved_parts(&mut host, &id);
    for part in ["<hp:footNote", "각주 글", "<hp:endNote", "미주 글", r#"type="HYPERLINK""#, "example.com", r#"type="BOOKMARK" name="자리""#] {
        assert!(section.contains(part), "{part}: {section}");
    }

    for (label, element) in [("직사각형", "<hp:rect"), ("타원", "<hp:ellipse"), ("직선", "<hp:line "), ("화살표", "tailStyle=")] {
        select(&mut window, &mut host, &body, 1, 1);
        click(&mut window, &mut host, "도형", &[]);
        click(&mut window, &mut host, label, &["insert_shape"]);
        assert!(saved_parts(&mut host, &id).0.contains(element), "{label}");
    }
    select(&mut window, &mut host, &body, 1, 1);
    click(&mut window, &mut host, "글상자", &[]);
    confirm(&mut window, &mut host, DocxDialog::TextBox { text: "상자 글".into(), wrap: "inline" }, "insert_text_box");
    let (section, _) = saved_parts(&mut host, &id);
    assert!(section.contains("<hp:drawText") && section.contains("상자 글"), "{section}");
    let revision = host.artifact(&id).revision;
    for shape in ["rounded_rectangle", "triangle", "diamond", "right_arrow", "left_arrow", "rectangle_callout", "star5"] {
        let refused = window.step(&mut host, "doc.shape", json!({ "shape": shape })).expect_err(shape);
        assert!(refused.contains("한글 문서에는"), "{shape}: {refused}");
    }
    assert_eq!(host.artifact(&id).revision, revision, "a refused shape changes nothing");
    assert_eq!(cells(&reopened(&mut host, &id, "hwpx")), [["a1", "a2"]], "the file opens again");

    // With a selection over several paragraphs it goes in at the end of the selection, not in the first paragraph of the document.
    let (id, mut window, [_, second, third]) = crate::app::story_range_hangul_tests::three(&mut host, "hwpx");
    crate::app::story_range_tests::select(&mut window, &mut host, (&second, 1), (&third, 2));
    window.step(&mut host, "doc.shape", json!({ "shape": "rectangle" })).expect("a shape");
    let (section, _) = saved_parts(&mut host, &id);
    let places = ["가나다라", "마바사", "아자", "<hp:rect", "차<"].map(|part| section.find(part).unwrap_or_else(|| panic!("{part}: {section}")));
    assert!(places.is_sorted(), "{section}");

    for (command, args) in [
        ("doc.shading", json!({"color":"#ffee00"})), ("doc.borders", json!({"sides":["left"]})),
        ("doc.footnote", json!({ "text": "글" })), ("doc.endnote", json!({ "text": "글" })),
        ("doc.hyperlink", json!({ "url": "https://example.com/" })), ("doc.bookmark", json!({ "name": "자리" })),
        ("doc.shape", json!({ "shape": "rectangle" })), ("doc.text_box", json!({ "text": "글" })),
        ("doc.header_footer", json!({ "part": "header", "text": "글 {PAGE}", "fields": true })),
        ("doc.table.cell_borders", json!({ "borders": "all" })), ("doc.table.cell_shading", json!({ "color": "#FFFF00" })),
    ] {
        let (id, mut window) = open(&mut host, "hwp", &[&["a1", "a2"]]);
        let body = if command.starts_with("doc.table") { cell_paragraph(&mut host, &id, "a1") } else { paragraph_id(&mut host, &id, "본문 문단") };
        select(&mut window, &mut host, &body, 0, if matches!(command, "doc.hyperlink" | "doc.bookmark") { 2 } else { 0 });
        let revision = host.artifact(&id).revision;
        window.step(&mut host, command, args).unwrap_or_else(|e| panic!("{command}: {e}"));
        assert!(host.artifact(&id).revision > revision, "{command}: {:?}", window.message());
        assert_eq!(cells(&reopened(&mut host, &id, "hwp")), [["a1", "a2"]]);
    }
}

fn page_text(host: &mut Host, id: &str, page: usize) -> String {
    let revision = host.artifact(id).revision;
    let output = host.call("render.get", json!({ "artifact_id": id, "expected_revision": revision, "page_index": page,
        "profile": { "dpi": 72, "transparent": false } })).unwrap();
    let scene: designllm_contracts::RenderScene = serde_json::from_value(output["scene"].clone()).unwrap();
    scene.pages[0].primitives.iter().filter_map(|p| match p {
        designllm_contracts::Primitive::Text { text, .. } => Some(text.as_str()),
        _ => None,
    }).collect()
}

#[test]
fn first_story_menu_edits_only_the_section_cover_in_hwp_and_hwpx() {
    fn verify(host: &mut Host, id: &str, kind: &str, case: &str) {
        let dir = scratch(case);
        let opened = save_and_reopen_id(host, id, kind, &dir);
        for doc in [id, &opened] {
            for (page, body) in ["ONE", "TWO", "THREE"].iter().enumerate() {
                let text = page_text(host, doc, page).replace(' ', "");
                assert!(text.contains(body), "{kind} {page}: {text}");
                for part in ["머리말", "꼬리말"] {
                    assert_eq!(text.contains(&format!("표지{part}")), page == 0 && case != "hide", "{kind} {page}: {text}");
                    assert_eq!(text.contains(&format!("본문{part}")), page != 0 && case != "empty", "{kind} {page}: {text}");
                }
            }
        }
        if let Some(folder) = std::env::var_os("DLT_SPLIT_DUMP") {
            std::fs::copy(dir.join(format!("hangul.{kind}")), std::path::Path::new(&folder).join(format!("{case}.{kind}"))).unwrap();
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
    for kind in KINDS {
        let mut host = Host::start();
        let (id, mut window) = filled(&mut host, kind, &["ONETWOTHREE"], None);
        window.width = 1600.0;
        open_tab(&mut window, &mut host, "page_layout");
        for text in ["ONETWOTHREE", "TWOTHREE"] {
            let p = paragraph_id(&mut host, &id, text);
            select(&mut window, &mut host, &p, 3, 3);
            click(&mut window, &mut host, "쪽 나누기", &["split_paragraph", "set_paragraph_format"]);
        }
        let p = paragraph_id(&mut host, &id, "ONE");
        select(&mut window, &mut host, &p, 1, 1);
        for (part, text) in [("header", "본문 머리말"), ("footer", "본문 꼬리말")] {
            window.step(&mut host, "doc.header_footer", json!({ "part": part, "text": text })).unwrap();
            window.settled_draw(&mut host, 1.0);
        }
        for (menu, footer) in [("머리말", false), ("꼬리말", true)] {
            click(&mut window, &mut host, menu, &[]);
            window.ctx.enable_accesskit();
            let input = crate::app::test_support::screen(1.0, window.width, 800.0);
            let tree = window.ctx.run(input, |ctx| { window.app.draw_frame(ctx); }).platform_output.accesskit_update.unwrap();
            assert!(tree.nodes.iter().any(|(_, n)| n.label() == Some("첫 쪽만 다르게") && n.supports_action(egui::accesskit::Action::Click)));
            click(&mut window, &mut host, "첫 쪽만 다르게", &[]);
            let mut draft = super::super::docx_tabs::open_docx_dialog(&window.ctx).unwrap();
            assert_eq!(draft, DocxDialog::HeaderFooter { footer, kind: StoryKind::First, text: format!("본문 {menu}") });
            let DocxDialog::HeaderFooter { text, .. } = &mut draft else { unreachable!() };
            *text = format!("표지 {menu}");
            confirm(&mut window, &mut host, draft.clone(), "set_story_text");
            click(&mut window, &mut host, menu, &[]);
            click(&mut window, &mut host, "첫 쪽만 다르게", &[]);
            assert_eq!(super::super::docx_tabs::open_docx_dialog(&window.ctx), Some(draft), "{kind} {menu}");
            window.app.dismiss_office_dialog(&window.ctx);
        }
        window.app.request_story_page(1);
        window.settle(&mut host);
        window.app.page_textures.remove(&2);
        window.app.edit_story(&window.ctx, false, StoryKind::Default, true);
        assert_eq!(super::super::docx_tabs::open_docx_dialog(&window.ctx),
            Some(DocxDialog::HeaderFooter { footer: false, kind: StoryKind::Default, text: "본문 머리말 {PAGE}".into() }));
        window.app.dismiss_office_dialog(&window.ctx);
        verify(&mut host, &id, kind, "distinct");
        for (pages, case) in [("first", "hide"), ("first", "restored"), ("default", "empty")] {
            for (part, label) in [("header", "머리말"), ("footer", "꼬리말")] {
                let text = if case == "restored" { format!("표지 {label}") } else { String::new() };
                window.step(&mut host, "doc.header_footer", json!({ "part": part, "text": text, "pages": pages })).unwrap();
                window.settled_draw(&mut host, 1.0);
            }
            verify(&mut host, &id, kind, case);
        }
        window.app.edit_story(&window.ctx, false, StoryKind::Default, true);
        assert_eq!(super::super::docx_tabs::open_docx_dialog(&window.ctx),
            Some(DocxDialog::HeaderFooter { footer: false, kind: StoryKind::Default, text: "{PAGE}".into() }));
    }
}

#[test]
fn hwp_and_hwpx_first_page_visibility_toggles_independently_and_survives_reopen() {
    fn check(host: &mut Host, id: &str, header: bool, footer: bool) {
        let setup = &flow(host, id).sections[0].setup;
        assert_eq!((setup.hide_first_header, setup.hide_first_footer), (header, footer));
        for page in 0..2 {
            let text = page_text(host, id, page);
            assert!(text.contains(if page == 0 { "ONE" } else { "TWO" }), "{page}: {text}");
            assert_eq!(text.contains("C4HEAD"), page == 1 || !header, "{page}: {text}");
            assert_eq!(text.contains("C4FOOT"), page == 1 || !footer, "{page}: {text}");
        }
    }
    let dir = scratch("first-page");
    for kind in KINDS {
        let mut host = Host::start();
        let (id, mut window) = filled(&mut host, kind, &["ONETWO"], None);
        window.width = 1600.0;
        let p = paragraph_id(&mut host, &id, "ONETWO");
        select(&mut window, &mut host, &p, 3, 3);
        open_tab(&mut window, &mut host, "page_layout");
        click(&mut window, &mut host, "쪽 나누기", &["split_paragraph", "set_paragraph_format"]);
        let p = paragraph_id(&mut host, &id, "ONE");
        select(&mut window, &mut host, &p, 1, 1);
        for (part, text) in [("header", "C4HEAD"), ("footer", "C4FOOT")] {
            window.step(&mut host, "doc.header_footer", json!({ "part": part, "text": text })).unwrap();
            window.settled_draw(&mut host, 1.0);
        }
        check(&mut host, &id, false, false);
        for (menu, header, footer) in [("머리말", true, false), ("꼬리말", true, true), ("머리말", false, true), ("꼬리말", false, false)] {
            click(&mut window, &mut host, menu, &[]);
            click(&mut window, &mut host, "첫 쪽 감추기", &["set_page_setup"]);
            check(&mut host, &id, header, footer);
            if header && footer {
                let opened = save_and_reopen_id(&mut host, &id, kind, &dir);
                check(&mut host, &opened, true, true);
                if let Some(folder) = std::env::var_os("DLT_SPLIT_DUMP") {
                    std::fs::copy(dir.join(format!("hangul.{kind}")), std::path::Path::new(&folder).join(format!("visibility.{kind}"))).unwrap();
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// 쪽 > 머리말/꼬리말 and 단 in HWPX: 양 쪽, 짝수 쪽 and the page number, and two columns, are in the file.
#[test]
fn hwpx_headers_footers_and_columns_are_saved() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, "hwpx", &[&["a1", "a2"]]);
    let body = paragraph_id(&mut host, &id, "본문 문단");
    select(&mut window, &mut host, &body, 1, 1);
    open_tab(&mut window, &mut host, "page_layout");
    click(&mut window, &mut host, "머리말", &[]);
    click(&mut window, &mut host, "양 쪽", &[]);
    confirm(&mut window, &mut host, DocxDialog::HeaderFooter { footer: false, kind: StoryKind::Default, text: "모든 쪽 머리말".into() }, "set_story_text");
    let (section, _) = saved_parts(&mut host, &id);
    assert!(section.contains(r#"applyPageType="BOTH""#) && section.contains("모든 쪽 머리말"), "{section}");
    click(&mut window, &mut host, "꼬리말", &[]);
    click(&mut window, &mut host, "쪽 번호 넣기", &[]);
    assert!(matches!(super::super::docx_tabs::open_docx_dialog(&window.ctx), Some(DocxDialog::HeaderFooter { text, .. }) if text == "{PAGE}"));
    click(&mut window, &mut host, "확인", &["set_story_text"]);
    let (section, _) = saved_parts(&mut host, &id);
    assert!(section.contains("<hp:footer") && section.contains(r#"numType="PAGE""#), "{section}");
    click(&mut window, &mut host, "머리말", &[]);
    click(&mut window, &mut host, "짝수 쪽", &[]);
    let dialog = super::super::docx_tabs::open_docx_dialog(&window.ctx);
    assert_eq!(dialog, Some(DocxDialog::HeaderFooter { footer: false, kind: StoryKind::Even, text: String::new() }));
    confirm(&mut window, &mut host, DocxDialog::HeaderFooter { footer: false, kind: StoryKind::Even, text: "짝수 머리말".into() }, "set_story_text");
    let (section, _) = saved_parts(&mut host, &id);
    assert!(section.contains(r#"applyPageType="EVEN""#) && section.contains("짝수 머리말") && section.contains("모든 쪽 머리말"), "{section}");

    click(&mut window, &mut host, "단", &[]);
    click(&mut window, &mut host, "둘", &["set_page_setup"]);
    let columns = reopened(&mut host, &id, "hwpx").sections[0].setup.columns.clone();
    assert_eq!((columns.count, (mm(columns.spacing) * 10.0).round()), (2, 80.0), "two columns 8 mm apart");
    click(&mut window, &mut host, "단", &[]);
    click(&mut window, &mut host, "하나", &["set_page_setup"]);
    assert_eq!(reopened(&mut host, &id, "hwpx").sections[0].setup.columns.count.max(1), 1);
}

/// 표 레이아웃 > 셀 나누기, 줄 높이 and 맞춤 in HWP and HWPX, and a merged cell, which only 병합 해제 splits.
#[test]
fn hwp_and_hwpx_split_height_and_vertical_alignment_are_saved() {
    for kind in KINDS {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &[&["a1", "a2"], &["b1", "b2"]]);
        caret_in(&mut window, &mut host, &id, "b2");
        click(&mut window, &mut host, "아래쪽 맞춤", &["set_style"]);
        let sent = window.calls.iter().rfind(|(method, _, _)| method == "changes.apply").expect("a change").1["operations"][0]["patch"].clone();
        let set: Vec<&String> = sent.as_object().expect("a patch").iter().filter(|(_, value)| !value.is_null()).map(|(name, _)| name).collect();
        assert_eq!(set, ["vertical_align"], "{kind}: alone in its patch");
        let aligned = |document: &FlowDocument| first_table(document).expect("a table").rows[1][1].vertical_align.clone();
        assert_eq!(aligned(&reopened(&mut host, &id, kind)), Some("bottom".to_owned()), "{kind}");

        click(&mut window, &mut host, "줄 높이", &[]);
        assert!(!control(&mut window, &mut host, "확인").enabled);
        window.frame(&mut host, 1.0, vec![egui::Event::Text("24".into())]);
        click(&mut window, &mut host, "확인", &["edit_office_object"]);

        caret_in(&mut window, &mut host, &id, "a1");
        click(&mut window, &mut host, "셀 나누기", &[]);
        assert_eq!(super::super::docx_tabs::open_docx_dialog(&window.ctx), Some(DocxDialog::SplitCell { rows: 1, columns: 2 }), "{kind}");
        click(&mut window, &mut host, "확인", &["edit_office_object"]);
        let split = [vec!["a1", "", "a2"], vec!["b1", "b2"]];
        assert_eq!(cells(&flow(&mut host, &id)), split, "{kind}");
        assert_eq!(cells(&reopened(&mut host, &id, kind)), split, "{kind}: in the file");

        let (id, mut window) = open(&mut host, kind, &[&["a1", "a2"], &["b1", "b2"]]);
        let (a1, b1) = (cell_paragraph(&mut host, &id, "a1"), cell_paragraph(&mut host, &id, "b1"));
        crate::app::story_range_tests::select(&mut window, &mut host, (&a1, 0), (&b1, 1));
        open_tab(&mut window, &mut host, "word_table");
        assert!(!control(&mut window, &mut host, "셀 나누기").enabled, "{kind}: one cell at a time");
        click(&mut window, &mut host, "셀 합치기", &["edit_office_object"]);
        select(&mut window, &mut host, &a1, 1, 1);
        assert!(!control(&mut window, &mut host, "셀 나누기").enabled, "{kind}: a merged cell is unmerged instead");
        let refused = window.step(&mut host, "doc.table.split_cell", json!({ "rows": 1, "columns": 2 })).expect_err("a merged cell");
        assert_eq!(refused, "병합된 셀은 병합 해제로 나누세요", "{kind}");
    }
}

/// 표 레이아웃 > 테두리/배경 in HWPX: the cell's colour, and its lines taken away and put on, are in the file.
#[test]
fn hwpx_cell_borders_and_shading_are_saved() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, "hwpx", &[&["a1", "a2"], &["b1", "b2"]]);
    caret_in(&mut window, &mut host, &id, "a1");
    assert!(control(&mut window, &mut host, "셀 배경").enabled);
    window.step(&mut host, "doc.table.cell_shading", json!({ "color": "#FFFF00" })).expect("the colour");
    let fills = |document: &FlowDocument| -> Vec<bool> { first_table(document).expect("a table").rows.iter().flatten().map(|cell| cell.fill.is_some()).collect() };
    assert_eq!(fills(&reopened(&mut host, &id, "hwpx")), [true, false, false, false], "only the caret's cell");
    // The lines of the first cell in the file: how many of its four sides are drawn.
    let sides = |host: &mut Host| {
        let (section, header) = saved_parts(host, &id);
        let cell = section.split("<hp:tc ").nth(1).expect("a cell");
        let fill = cell.split(r#"borderFillIDRef=""#).nth(1).and_then(|rest| rest.split('"').next()).expect("its borders").to_owned();
        let shape = header.split(&format!(r#"<hh:borderFill id="{fill}""#)).nth(1).expect("the borders").split("</hh:borderFill>").next().expect("closed").to_owned();
        ["left", "right", "top", "bottom"].iter().filter(|side| !shape.contains(&format!(r#"<hh:{side}Border type="NONE""#))).count()
    };
    click(&mut window, &mut host, "셀 테두리", &[]);
    click(&mut window, &mut host, "테두리 없음", &["set_borders_shading"]);
    assert_eq!(sides(&mut host), 0, "no line");
    click(&mut window, &mut host, "셀 테두리", &[]);
    click(&mut window, &mut host, "아래쪽 테두리", &["set_borders_shading"]);
    assert_eq!(sides(&mut host), 1, "the bottom line");
    click(&mut window, &mut host, "셀 테두리", &[]);
    click(&mut window, &mut host, "바깥쪽 테두리", &["set_borders_shading"; 4]);
    assert_eq!(sides(&mut host), 4, "every side");
    assert_eq!(fills(&reopened(&mut host, &id, "hwpx")), [true, false, false, false], "the colour stays");
}

#[test]
fn hwp_and_hwpx_tabs_show_english_labels_and_no_korean() {
    for kind in KINDS {
        let mut host = Host::start();
        let (id, mut window) = filled(&mut host, kind, &["Body"], Some(table(&[&["a1", "a2"], &["b1", "b2"]])));
        window.width = 1600.0;
        let paragraph = cell_paragraph(&mut host, &id, "a1");
        select(&mut window, &mut host, &paragraph, 1, 1);
        window.app.set_language(crate::i18n::Language::English);
        for (tab, labels) in [
            ("insert", vec!["Insert", "Paragraph", "Table", "Image", "Page Break", "Picture Size", "Symbol"]),
            ("page_layout", vec!["Page", "Page setup", "Page Margins", "Portrait", "Landscape", "Paper size", "Breaks", "Page Break"]),
            ("word_table", vec!["Table Layout", "Rows & Columns", "Add Row Above", "Add Row Below", "Add Column Left", "Add Column Right", "Delete Rows", "Delete Columns", "Delete Table", "Cell", "Merge Cells", "Unmerge cells", "Split Cell", "Row Height", "Align top"]),
        ] {
            let mut labels = labels;
            if tab == "page_layout" && kind == "hwpx" { labels.push("Section Breaks"); }
            {
                labels.extend(match tab {
                    "insert" => vec!["Text Box", "Footnote", "Endnote", "Hyperlink", "Bookmark"],
                    "page_layout" => vec!["Columns", "Header", "Footer"],
                    _ => vec!["Cell Fill", "Cell Borders"],
                });
            }
            open_tab(&mut window, &mut host, tab);
            let ribbon = egui::panel::PanelState::load(&window.ctx, egui::Id::new("editor-ribbon")).expect("the ribbon").rect;
            // The ribbon's own texts: the document's name and the panels are not part of the tab.
            let shapes = window.shapes.iter().filter(|shape| ribbon.contains_rect(shape.shape.visual_bounding_rect())).cloned().collect();
            let texts = drawn_text(&egui::FullOutput { shapes, ..Default::default() });
            for label in labels {
                assert!(texts.iter().any(|text| text == label), "{kind} {tab}: {label} in {texts:?}");
            }
            let korean: Vec<&String> = texts.iter().filter(|text| crate::i18n::has_hangul(text.as_str())).collect();
            assert!(korean.is_empty(), "{kind} {tab}: {korean:?}");
        }
    }
}

/// 쪽 and 표 레이아웃 at three window widths: a group that does not fit folds, so no drawn button is past the window's edge.
#[test]
fn hwp_and_hwpx_tabs_fit_at_1100_1280_and_1600_px() {
    for kind in KINDS {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &[&["a1", "a2"], &["b1", "b2"]]);
        caret_in(&mut window, &mut host, &id, "a1");
        for width in [1100.0_f32, 1280.0, 1600.0] {
            window.width = width;
            for tab in ["insert", "page_layout", "word_table"] {
                open_tab(&mut window, &mut host, tab);
                let ribbon = egui::panel::PanelState::load(&window.ctx, egui::Id::new("editor-ribbon")).expect("the ribbon").rect;
                let drawn: Vec<_> = controls(&mut window, &mut host).into_iter().filter(|c| ribbon.contains(c.rect.center())).collect();
                assert!(!drawn.is_empty(), "{kind} {tab} {width}px");
                for button in drawn {
                    assert!(button.rect.left() >= -0.5 && button.rect.right() <= width + 0.5, "{kind} {tab} {width}px: {} at {:?}", button.label, button.rect);
                }
            }
        }
    }
}

#[test]
fn existing_story_and_rendered_note_preserve_their_prefixes() {
    for kind in ["docx", "hwpx", "hwp"] {
        for cmd in ["doc.footnote", "doc.endnote"] {
            let mut host = Host::start();
            let (id, mut w) = filled(&mut host, kind, &["본문"], None);
            let body = paragraph_id(&mut host, &id, "본문");
            select(&mut w, &mut host, &body, 1, 1);
            w.step(&mut host, "doc.header_footer", json!({"part":"header","text":"기존"})).unwrap();
            w.step(&mut host, cmd, json!({"text":"Old"})).unwrap();
            w.settled_draw(&mut host, 1.0);
            w.app.edit_story(&w.ctx, false, StoryKind::Default, true);
            let story = super::super::docx_tabs::open_docx_dialog(&w.ctx);
            assert!(matches!(&story, Some(DocxDialog::HeaderFooter { text, .. }) if text == "기존 {PAGE}"), "{kind}: {story:?}");
            w.app.dismiss_office_dialog(&w.ctx);
            let (index, node) = w.app.current_pages().into_iter().find_map(|(index, page)| page.page.primitives.iter().find_map(|p| match p {
                designllm_contracts::Primitive::Text { node_id, text, .. } if text.contains("Old") => Some((index, node_id.clone())),
                _ => None,
            })).unwrap();
            assert!(w.app.edit_rendered_note(&w.ctx, index, &node, None), "{kind} {cmd} {node}");
            let Some(DocxDialog::NoteText { id, start, end, text }) = super::super::docx_tabs::open_docx_dialog(&w.ctx) else { panic!() };
            assert!(start == 1 && text.trim() == "Old", "{kind} {cmd} {node} {id} {start}..{end} {text:?}");
            confirm(&mut w, &mut host, DocxDialog::NoteText { id, start, end, text: " New".into() }, "replace_text");
        }
    }
}

#[test]
fn a_continued_hwp_endnote_does_not_overwrite_its_first_page() {
    let mut host = Host::start();
    let (id, mut w) = filled(&mut host, "hwp", &["본문"], None);
    let body = paragraph_id(&mut host, &id, "본문");
    select(&mut w, &mut host, &body, 1, 1);
    // A small page exercises the continuation without laying out thousands of characters.
    w.step(&mut host, "doc.page_setup", json!({"width":100, "height":110})).unwrap();
    w.step(&mut host, "doc.endnote", json!({"text": format!("시작{}", "나".repeat(600))})).unwrap();
    w.settled_draw(&mut host, 1.0);
    w.app.request_story_page(1);
    w.settle(&mut host);
    let node = w.app.page_textures[&1].page.primitives.iter().find_map(|p| match p {
        designllm_contracts::Primitive::Text { node_id, .. } if node_id.starts_with("hwp-note:") => Some(node_id.clone()),
        _ => None,
    }).expect("the endnote continues on the second page");
    assert!(w.app.edit_rendered_note(&w.ctx, 1, &node, None));
    let Some(DocxDialog::NoteText { id: note, start, end, .. }) = super::super::docx_tabs::open_docx_dialog(&w.ctx) else { panic!() };
    assert!(start > 2 && end > start);
    confirm(&mut w, &mut host, DocxDialog::NoteText { id: note, start, end, text: "끝".into() }, "replace_text");
    assert!(page_text(&mut host, &id, 0).contains("시작"));
}

#[test]
fn double_click_existing_hwp_notes_edits_only_the_text_and_survives_reopen() {
    for cmd in ["doc.footnote", "doc.endnote"] {
        let mut host = Host::start();
        let (id, mut w) = filled(&mut host, "hwp", &["본문"], None);
        let body = paragraph_id(&mut host, &id, "본문");
        select(&mut w, &mut host, &body, 1, 1);
        w.step(&mut host, cmd, json!({"text":"Old"})).unwrap();
        for text in ["Old", "New"] {
            let dir = scratch("note");
            let opened = save_and_reopen_id(&mut host, &w.app.active.as_ref().unwrap().id, "hwp", &dir);
            let _ = std::fs::remove_dir_all(&dir);
            w = Window::open_with_previews(&mut host, &opened);
            w.app.screen = crate::app::Screen::Editor;
            w.app.view().zoom = 0.4;
            w.app.view().fitted = true;
            w.settled_draw(&mut host, 1.0);
            let page = &w.app.page_textures[&0].page;
            let bounds = page.primitives.iter().find_map(|p| match p {
                designllm_contracts::Primitive::Text { text: run, bounds, .. } if run.contains(text) => Some(*bounds),
                _ => None,
            }).expect("the saved note is visible");
            let rect = w.app.page_rect.unwrap();
            let pos = crate::app::page_to_screen(bounds, page.size, rect).center();
            w.click(&mut host, 1.0, pos, true);
            w.settled_draw(&mut host, 1.0);
            let dialog = super::super::docx_tabs::open_docx_dialog(&w.ctx);
            let Some(DocxDialog::NoteText { id, start, end, text: draft }) = dialog else { panic!("{cmd} at {pos:?}: {dialog:?}") };
            assert!(id.starts_with("hwp-note:") && start == 1 && draft.trim() == text, "{cmd}: {id} {start}..{end} {draft:?}");
            if text == "Old" {
                confirm(&mut w, &mut host, DocxDialog::NoteText { id, start, end, text: " New".into() }, "replace_text");
            }
        }
    }
}

#[test]
fn hwp_existing_header_is_read_from_the_page_margin() {
    let mut host = Host::start();
    let (id, mut w) = filled(&mut host, "hwp", &["본문"], None);
    let body = paragraph_id(&mut host, &id, "본문");
    select(&mut w, &mut host, &body, 1, 1);
    w.step(&mut host, "doc.header_footer", json!({"part":"header","text":"기존"})).unwrap();
    w.settled_draw(&mut host, 1.0);
    w.app.edit_story(&w.ctx, false, StoryKind::Default, true);
    let dialog = super::super::docx_tabs::open_docx_dialog(&w.ctx);
    let runs: Vec<_> = w.app.current_pages().into_iter().flat_map(|(_, p)| p.page.primitives.iter().filter_map(|prim| match prim {
        designllm_contracts::Primitive::Text { node_id, text, bounds, .. } => Some((node_id, text, bounds.y)),
        _ => None,
    })).collect();
    assert!(matches!(&dialog, Some(DocxDialog::HeaderFooter { text, .. }) if text == "기존 {PAGE}"), "{dialog:?} {runs:?}");
}

#[test]
fn invalid_header_draft_stays_until_escape_and_no_write_is_sent() {
    let mut host = Host::start();
    let (id, mut w) = filled(&mut host, "docx", &["본문"], None);
    let revision = host.artifact(&id).revision;
    let draft = DocxDialog::HeaderFooter { footer: true, kind: StoryKind::Default, text: "one\ntwo".into() };
    open_dialog(&w.ctx, draft.clone());
    w.settled_draw(&mut host, 1.0);
    for key in [egui::Key::Enter, egui::Key::Escape] {
        w.update(&mut host, vec![egui::Event::Key { key, physical_key: None, modifiers: egui::Modifiers::NONE, pressed: true, repeat: false }], egui::Modifiers::NONE);
        assert_eq!(super::super::docx_tabs::open_docx_dialog(&w.ctx), (key == egui::Key::Enter).then_some(draft.clone()));
    }
    assert_eq!(host.artifact(&id).revision, revision);
}
