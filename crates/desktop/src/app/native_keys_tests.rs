//! The Word and Hangul keys (`native_keys.rs`), pressed through the window as `App::update` takes them, with the real engines.

use super::native_keys::*;
use super::story_range_tests::{editor_selection, flow};
use super::test_support::{canvas_with_page, drawn_text, screen, Host, Window};
use super::*;
use designllm_contracts::{
    ArtifactKind, FlowBlock, FlowDocument, Intent, Operation, Paragraph, Style, Table, TableCell, TextBaseline, TextRange, TextRun, EMU_PER_MM, EMU_PER_PT,
};
use eframe::egui::{Event, Key, Modifiers};
use serde_json::json;

const HANGUL: [&str; 2] = ["hwp", "hwpx"];
const FLOW: [&str; 3] = ["docx", "hwp", "hwpx"];
const NONE: Modifiers = Modifiers::NONE;
/// Ctrl as the window gets it on Windows.
const CTRL: Modifiers = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
const CTRL_SHIFT: Modifiers = Modifiers { shift: true, ..CTRL };
const CTRL_ALT: Modifiers = Modifiers { alt: true, ..CTRL };
const ALT: Modifiers = Modifiers::ALT;
const ALT_SHIFT: Modifiers = Modifiers { shift: true, ..Modifiers::ALT };

fn table(rows: &[&[&str]]) -> FlowBlock {
    let cell = |text: &str| TableCell {
        id: new_id(),
        fill: None,
        vertical_align: None,
        padding: Default::default(),
        column_span: 1,
        row_span: 1,
        blocks: vec![FlowBlock::Paragraph(Paragraph { id: new_id(), style_ref: None, format: Default::default(), runs: vec![TextRun::new(new_id(), text)] })],
    };
    FlowBlock::Table(Table {
        id: new_id(),
        column_widths: vec![40 * EMU_PER_MM; rows[0].len()],
        rows: rows.iter().map(|row| row.iter().map(|text| cell(text)).collect()).collect(),
        style: Default::default(),
    })
}

/// A `kind` document of the paragraphs `texts`, with `block` after them, drawn in the editor.
fn open(host: &mut Host, kind: &str, texts: &[&str], block: Option<FlowBlock>) -> (String, Window) {
    let id = host.create(kind, "문서");
    let document = flow(host, &id);
    let section = document.sections[0].id.clone();
    let first = designllm_flow::tree::block_id(&document.sections[0].blocks[0]).to_owned();
    let mut operations = vec![Operation::ReplaceText { range: TextRange { paragraph_id: first, start: 0, end: 0 }, text: texts[0].into() }];
    let blocks = texts[1..].iter().map(|text| link_flow_tests::paragraph(text)).chain(block);
    operations.extend(blocks.enumerate().map(|(index, block)| Operation::InsertFlowBlock { section_id: section.clone(), index: index as u32 + 1, block }));
    host.apply(&id, operations, [Intent::Content].into_iter().collect()).expect("the text is inserted");
    let mut window = Window::open_with_previews(host, &id);
    window.app.screen = Screen::Editor;
    window.settled_draw(host, 1.0);
    (id, window)
}

fn press_event(key: Key, modifiers: Modifiers) -> Event {
    Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers }
}

fn release_event(key: Key, modifiers: Modifiers) -> Event {
    Event::Key { key, physical_key: Some(key), pressed: false, repeat: false, modifiers }
}

/// Presses and releases a key and draws until its changes are in. A letter without Ctrl comes with its text, as egui-winit
/// sends it.
fn press(window: &mut Window, host: &mut Host, modifiers: Modifiers, key: Key) {
    let mut events = vec![press_event(key, modifiers)];
    if !modifiers.ctrl && key.name().len() == 1 {
        events.push(Event::Text(key.name().to_lowercase()));
    }
    window.update(host, events, modifiers);
    window.update(host, vec![release_event(key, modifiers)], modifiers);
    rest(window, host);
}

fn rest(window: &mut Window, host: &mut Host) {
    for _ in 0..12 {
        window.update(host, Vec::new(), NONE);
    }
}

/// Opens the paragraph's edit with the characters `from..to` selected.
fn select(window: &mut Window, host: &mut Host, paragraph_id: &str, from: u32, to: u32) {
    story_enter_tests::edit(window, host, paragraph_id, from);
    let right = (from..to).map(|_| press_event(Key::ArrowRight, Modifiers::SHIFT)).collect();
    window.frame(host, 1.0, right);
    window.settled_draw(host, 1.0);
}

fn id_of(host: &mut Host, id: &str, text: &str) -> String {
    let document = flow(host, id);
    let mut found = None;
    each_paragraph(&document, &mut |p| {
        if doc_tree::paragraph_text(p) == text {
            found.get_or_insert(p.id.clone());
        }
    });
    found.unwrap_or_else(|| panic!("a paragraph {text:?}"))
}

fn each_paragraph(document: &FlowDocument, visit: &mut dyn FnMut(&Paragraph)) {
    fn walk(blocks: &[FlowBlock], visit: &mut dyn FnMut(&Paragraph)) {
        for block in blocks {
            match block {
                FlowBlock::Paragraph(p) => visit(p),
                FlowBlock::Table(table) => table.rows.iter().flatten().for_each(|cell| walk(&cell.blocks, visit)),
                _ => {}
            }
        }
    }
    document.sections.iter().for_each(|section| walk(&section.blocks, visit));
}

fn paragraph(host: &mut Host, id: &str, paragraph_id: &str) -> Paragraph {
    designllm_flow::tree::find_paragraph(&flow(host, id), paragraph_id).expect("the paragraph").clone()
}

/// The style of the character `at`.
fn style(host: &mut Host, id: &str, paragraph_id: &str, at: usize) -> Style {
    let paragraph = paragraph(host, id, paragraph_id);
    let logical = designllm_flow::LogicalParagraph::new(&paragraph);
    paragraph.runs[logical.graphemes[at].pieces[0].run].style.clone()
}

/// The texts of the body's paragraphs, the empty ones left out.
fn texts(host: &mut Host, id: &str) -> Vec<String> {
    story_range_tests::body(host, id).into_iter().map(|(text, _)| text).collect()
}

fn first_table(host: &mut Host, id: &str) -> Table {
    let found = flow(host, id).sections.into_iter().flat_map(|section| section.blocks).find_map(|block| match block {
        FlowBlock::Table(table) => Some(table),
        _ => None,
    });
    found.expect("a table")
}

fn drawn(window: &Window) -> Vec<String> {
    drawn_text(&eframe::egui::FullOutput { shapes: window.shapes.clone(), ..Default::default() })
}

fn save_and_reopen(host: &mut Host, id: &str, kind: &str) -> FlowDocument {
    let dir = std::env::temp_dir().join(format!("designllm-native-keys-{}", new_id()));
    std::fs::create_dir(&dir).expect("a scratch directory");
    let path = dir.join(format!("saved.{kind}"));
    let revision = host.artifact(id).revision;
    host.call("artifact.save", json!({
        "request_id": new_id(), "artifact_id": id, "expected_revision": revision,
        "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
    }))
    .unwrap_or_else(|error| panic!("the {kind} is saved: {error:?}"));
    let opened = host
        .call("artifact.open", json!({ "request_id": new_id(), "actor": "test", "path": path.to_string_lossy(), "kind": kind }))
        .unwrap_or_else(|error| panic!("the {kind} opens again: {error:?}"));
    let document = flow(host, opened["id"].as_str().expect("an id"));
    let _ = std::fs::remove_dir_all(&dir);
    document
}

/// What `take_native_keys` leaves of `event`: the window's own input when it is not a native key.
fn left_of(window: &mut Window, event: Event, modifiers: Modifiers) -> Vec<Event> {
    let mut input = screen(1.0, 1280.0, 800.0);
    input.modifiers = modifiers;
    input.time = Some(1000.0);
    input.events = vec![event];
    let ctx = window.ctx.clone();
    window.app.restore_shifted_clipboard_keys(&ctx, &mut input);
    window.app.take_native_keys(&ctx, &mut input);
    input.events
}

// The tables.

#[test]
fn each_native_key_is_listed_once_and_names_a_command_of_its_kind() {
    use crate::commands::CommandScope;
    for (name, keys, own) in [("Word", WORD_KEYS, CommandScope::Docx), ("Hangul", HANGUL_KEYS, CommandScope::Hangul)] {
        for (index, (modifiers, key, native)) in keys.iter().enumerate() {
            assert!(!keys[..index].iter().any(|(m, k, _)| m == modifiers && k == key), "{name}: {modifiers} {key:?} is listed twice");
            let spec = crate::commands::find(native.command()).unwrap_or_else(|| panic!("{name}: {native:?} names a command"));
            assert!([own, CommandScope::Flow, CommandScope::OfficeText, CommandScope::Editor, CommandScope::Always].contains(&spec.scope), "{name}: {} is {:?}", spec.id, spec.scope);
        }
    }
    for (index, (first, second, native)) in HANGUL_CHORDS.iter().enumerate() {
        assert!(!HANGUL_CHORDS[..index].iter().any(|(a, b, _)| a == first && b == second), "Ctrl+{first:?}, {second:?} is listed twice");
        assert!(crate::commands::find(native.command()).is_some(), "{native:?} names a command");
        assert!(native_key(ArtifactKind::Hwp, CTRL, *first).is_none(), "Ctrl+{first:?} begins a chord, so it does nothing itself");
    }
}

#[test]
fn the_word_keys_are_words() {
    let native = |modifiers, key| native_key(ArtifactKind::Docx, modifiers, key);
    for (modifiers, key, expected) in [
        (CTRL, Key::B, Native::Mark("bold")),
        (CTRL, Key::I, Native::Mark("italic")),
        (CTRL, Key::U, Native::Mark("underline")),
        (CTRL_SHIFT, Key::D, Native::Mark("strikethrough")),
        (ALT_SHIFT, Key::Num5, Native::Mark("strikethrough")),
        (CTRL_SHIFT, Key::Equals, Native::Superscript),
        (CTRL_SHIFT, Key::Plus, Native::Superscript),
        (CTRL, Key::L, Native::Align("left")),
        (CTRL, Key::E, Native::Align("center")),
        (CTRL, Key::R, Native::Align("right")),
        (CTRL, Key::J, Native::Align("justify")),
        (CTRL_SHIFT, Key::J, Native::Align("distribute")),
        (CTRL, Key::CloseBracket, Native::FontStep(true)),
        (CTRL, Key::OpenBracket, Native::FontStep(false)),
        (CTRL, Key::Space, Native::ClearFormatting),
        (CTRL, Key::Enter, Native::Break("add.page_break")),
        (CTRL_SHIFT, Key::C, Native::CopyFormat),
        (CTRL_SHIFT, Key::V, Native::PasteFormat),
        (CTRL_SHIFT, Key::E, Native::TrackChanges),
        (CTRL, Key::Num1, Native::LineSpacing(100)),
        (CTRL, Key::Num2, Native::LineSpacing(200)),
        (CTRL, Key::Num5, Native::LineSpacing(150)),
        (CTRL, Key::Z, Native::Undo),
        (CTRL, Key::Y, Native::Redo),
    ] {
        assert_eq!(native(modifiers, key), Some(expected), "{modifiers:?} {key:?}");
    }
    for (modifiers, key, command) in [(CTRL, Key::K, "doc.hyperlink"), (CTRL_ALT, Key::F, "doc.footnote"), (CTRL_ALT, Key::D, "doc.endnote"), (CTRL_ALT, Key::M, "doc.comment")] {
        assert_eq!(native(modifiers, key).map(Native::command), Some(command), "{modifiers:?} {key:?}");
    }
    // Ctrl+= needs a caret. Ctrl+Shift+8 is the registry's own key for the marks.
    assert_eq!(native(CTRL, Key::Equals), Some(Native::Subscript));
    let marks = crate::commands::find("view.formatting_marks").expect("registered");
    assert_eq!((marks.shortcut, marks.scope), ("Ctrl+Shift+8", crate::commands::CommandScope::Flow));
    // Only the modifiers listed: Ctrl+Alt+B is no bold.
    assert_eq!(native(CTRL_ALT, Key::B), None);
}

#[test]
fn the_hangul_keys_are_hanguls() {
    for kind in [ArtifactKind::Hwp, ArtifactKind::Hwpx] {
        for (modifiers, key, expected) in [
            (CTRL, Key::Z, Native::Undo),
            (CTRL_SHIFT, Key::Z, Native::Redo),
            (CTRL, Key::Y, Native::DeleteParagraphText),
            (ALT, Key::N, Native::Command("nav.new")),
            (ALT, Key::O, Native::Command("nav.open_file")),
            (ALT, Key::S, Native::Command("file.save")),
            (CTRL, Key::B, Native::Mark("bold")),
            (CTRL, Key::I, Native::Mark("italic")),
            (CTRL, Key::U, Native::Mark("underline")),
            (CTRL_SHIFT, Key::L, Native::Align("left")),
            (CTRL_SHIFT, Key::C, Native::Align("center")),
            (CTRL_SHIFT, Key::R, Native::Align("right")),
            (CTRL_SHIFT, Key::M, Native::Align("justify")),
            (CTRL_SHIFT, Key::T, Native::Align("distribute")),
            (ALT_SHIFT, Key::E, Native::FontStep(true)),
            (ALT_SHIFT, Key::R, Native::FontStep(false)),
            (CTRL, Key::F2, Native::Command("edit.replace")),
            (CTRL, Key::F6, Native::FirstLine),
            (CTRL, Key::Enter, Native::Break("doc.page_break")),
            (ALT, Key::C, Native::CopyShape),
            (NONE, Key::F7, Native::RibbonTab(ribbon::Tab::PageLayout)),
            (NONE, Key::F6, Native::Focus(ribbon::RibbonFocus::Style)),
            (CTRL, Key::F10, Native::Focus(ribbon::RibbonFocus::Symbols)),
            (ALT, Key::L, Native::Focus(ribbon::RibbonFocus::Font)),
            (ALT, Key::T, Native::Focus(ribbon::RibbonFocus::Paragraph)),
        ] {
            assert_eq!(native_key(kind, modifiers, key), Some(expected), "{kind:?}: {modifiers:?} {key:?}");
        }
        // Word's keys are not Hangul's.
        for (modifiers, key) in [(CTRL, Key::E), (CTRL, Key::L), (CTRL, Key::R), (CTRL, Key::J), (CTRL, Key::Num1), (CTRL_SHIFT, Key::D)] {
            assert_eq!(native_key(kind, modifiers, key), None, "{kind:?}: {modifiers:?} {key:?}");
        }
    }
}

/// Every key of the two tables and every first key of a chord goes on to the other editors untouched.
#[test]
fn canvas_slides_figure_and_workbook_keep_their_keys() {
    let mut host = Host::start();
    let canvas = canvas_with_page(&mut host, "Board");
    let mut opened = vec![("canvas", canvas)];
    for kind in ["slides", "figure", "xlsx"] {
        opened.push((kind, host.create(kind, "작업물")));
    }
    for (kind, id) in opened {
        let mut window = Window::open(&mut host, &id);
        window.app.screen = Screen::Editor;
        window.settled_draw(&mut host, 1.0);
        let chords = HANGUL_CHORDS.iter().map(|(first, _, _)| (CTRL, *first));
        let listed = WORD_KEYS.iter().chain(HANGUL_KEYS).map(|(bits, key, _)| {
            (Modifiers { ctrl: bits & 1 != 0, command: bits & 1 != 0, shift: bits & 2 != 0, alt: bits & 4 != 0, ..NONE }, *key)
        });
        for (modifiers, key) in listed.chain(chords).chain([(NONE, Key::Tab), (NONE, Key::M), (NONE, Key::S)]) {
            let event = press_event(key, modifiers);
            assert_eq!(left_of(&mut window, event.clone(), modifiers), [event], "{kind}: {modifiers:?} {key:?}");
        }
        for event in [Event::Copy, Event::Paste("글".into())] {
            assert_eq!(left_of(&mut window, event.clone(), CTRL_SHIFT), [event], "{kind}");
        }
        assert_eq!(window.app.pending_chord(), None, "{kind}");
    }
}

// The chords.

#[test]
fn a_chord_matches_cancels_refuses_or_passes() {
    let all = |_: &str| true;
    for ctrl in [0, 1] {
        assert_eq!(chord_step(Key::N, Key::T, ctrl, all), ChordStep::Run(Native::Insert("add.table")));
        assert_eq!(chord_step(Key::N, Key::I, ctrl, all), ChordStep::Run(Native::Insert("add.image")));
        assert_eq!(chord_step(Key::G, Key::Q, ctrl, all), ChordStep::Run(Native::Command("view.zoom_100")));
        assert_eq!(chord_step(Key::G, Key::P, ctrl, all), ChordStep::Run(Native::Command("view.zoom_fit")));
        assert_eq!(chord_step(Key::G, Key::T, ctrl, all), ChordStep::Run(Native::Command("view.formatting_marks")));
    }
    assert_eq!(chord_step(Key::N, Key::Escape, 0, all), ChordStep::Cancel);
    assert_eq!(chord_step(Key::N, Key::Q, 0, all), ChordStep::Unknown, "Q belongs to Ctrl+G");
    assert_eq!(chord_step(Key::N, Key::S, 1, all), ChordStep::Pass, "Ctrl+S saves");
    assert_eq!(chord_step(Key::N, Key::T, 4, all), ChordStep::Pass, "Alt+T is another key");
    // HWP has no notes and no hyperlink: with the command off the chord is as good as absent.
    let hangul = |id: &str| !matches!(id, "doc.footnote" | "doc.endnote" | "doc.hyperlink");
    assert_eq!(chord_step(Key::N, Key::N, 0, hangul), ChordStep::Unknown);
    assert_eq!(chord_step(Key::N, Key::N, 0, all).command(), Some("doc.footnote"));
    assert_eq!(chord_step(Key::N, Key::E, 0, all).command(), Some("doc.endnote"));
    assert_eq!(chord_step(Key::K, Key::H, 0, all).command(), Some("doc.hyperlink"));
    assert!(begins_chord(Key::N, hangul) && begins_chord(Key::G, hangul));
    assert!(!begins_chord(Key::K, hangul) && begins_chord(Key::K, all), "Ctrl+K is free where the hyperlink is off");
}

impl ChordStep {
    fn command(self) -> Option<&'static str> {
        match self {
            Self::Run(native) => Some(native.command()),
            _ => None,
        }
    }
}

#[test]
fn ctrl_n_t_shows_a_hint_and_inserts_a_table() {
    for kind in HANGUL {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["첫째 문단"], None);
        let first = id_of(&mut host, &id, "첫째 문단");
        select(&mut window, &mut host, &first, 2, 2);
        let revision = host.artifact(&id).revision;
        press(&mut window, &mut host, CTRL, Key::N);
        assert_eq!(window.app.pending_chord().map(|chord| chord.first), Some(Key::N), "{kind}: the chord waits");
        assert!(drawn(&window).iter().any(|text| text == "Ctrl+N, …"), "{kind}: the hint is drawn");
        assert!(window.app.screen_is_editor() && host.artifact(&id).revision == revision, "{kind}: nothing happens yet");
        press(&mut window, &mut host, NONE, Key::T);
        assert_eq!(window.app.pending_chord(), None, "{kind}");
        assert!(!drawn(&window).iter().any(|text| text == "Ctrl+N, …"), "{kind}: the hint goes");
        assert!(!first_table(&mut host, &id).rows.is_empty(), "{kind}: 표 만들기 ({:?})", window.message());
        assert_eq!(texts(&mut host, &id)[0], "첫째 문단", "{kind}: the second key is not typed");
    }
}

#[test]
fn ctrl_g_chords_zoom_and_show_the_marks_without_ending_the_edit() {
    for kind in HANGUL {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["첫째 문단"], None);
        let first = id_of(&mut host, &id, "첫째 문단");
        select(&mut window, &mut host, &first, 1, 3);
        let revision = host.artifact(&id).revision;
        press(&mut window, &mut host, CTRL, Key::G);
        press(&mut window, &mut host, NONE, Key::T);
        assert!(drawn(&window).iter().any(|text| text == "¶"), "{kind}: Ctrl+G, T shows the marks");
        press(&mut window, &mut host, CTRL, Key::G);
        press(&mut window, &mut host, CTRL, Key::T);
        assert!(!drawn(&window).iter().any(|text| text == "¶"), "{kind}: with Ctrl held too, and off again");
        let mut zooms = Vec::new();
        for second in [Key::P, Key::Q] {
            press(&mut window, &mut host, CTRL, Key::G);
            press(&mut window, &mut host, NONE, second);
            zooms.push(window.app.view_ref().zoom);
        }
        assert!((zooms[1] - 1.0).abs() < 0.01 && (zooms[0] - zooms[1]).abs() > 0.01, "{kind}: the page fits, then 100 %: {zooms:?}");
        assert_eq!(editor_selection(&window), (first.clone(), 1, 3), "{kind}: the edit goes on");
        assert_eq!(host.artifact(&id).revision, revision, "{kind}: the document does not change");
    }
}

#[test]
fn a_chord_times_out_and_ctrl_n_alone_is_then_new() {
    for kind in HANGUL {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["첫째 문단"], None);
        press(&mut window, &mut host, CTRL, Key::G);
        window.wait(CHORD_TIMEOUT);
        rest(&mut window, &mut host);
        assert_eq!(window.app.pending_chord(), None, "{kind}: Ctrl+G alone does nothing");
        assert!(window.app.screen_is_editor(), "{kind}");

        press(&mut window, &mut host, CTRL, Key::N);
        window.wait(CHORD_TIMEOUT / 3.0);
        window.update(&mut host, Vec::new(), NONE);
        assert!(window.app.pending_chord().is_some() && window.app.screen_is_editor(), "{kind}: still in time");
        window.wait(CHORD_TIMEOUT);
        rest(&mut window, &mut host);
        assert_eq!(window.app.pending_chord(), None, "{kind}");
        assert!(!window.app.screen_is_editor(), "{kind}: 새로 만들기");
        assert_eq!(texts(&mut host, &id), ["첫째 문단"], "{kind}");
    }
}

#[test]
fn esc_an_unknown_key_and_a_click_end_a_chord_without_typing() {
    for kind in HANGUL {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["첫째 문단"], None);
        let first = id_of(&mut host, &id, "첫째 문단");
        select(&mut window, &mut host, &first, 1, 1);
        press(&mut window, &mut host, CTRL, Key::N);
        press(&mut window, &mut host, NONE, Key::Escape);
        assert_eq!(window.app.pending_chord(), None, "{kind}: Esc cancels");
        assert_eq!(editor_selection(&window), (first.clone(), 1, 1), "{kind}: and does not end the edit");
        press(&mut window, &mut host, CTRL, Key::N);
        press(&mut window, &mut host, NONE, Key::X);
        assert_eq!(window.app.pending_chord(), None, "{kind}");
        assert_eq!(window.message().as_deref(), Some("이 겹글쇠에는 명령이 없습니다"), "{kind}");
        press(&mut window, &mut host, CTRL, Key::N);
        let corner = eframe::egui::pos2(1270.0, 790.0);
        window.update(&mut host, vec![test_support::primary_button(corner, true), test_support::primary_button(corner, false)], NONE);
        assert_eq!(window.app.pending_chord(), None, "{kind}: a click ends it");
        window.wait(CHORD_TIMEOUT * 2.0);
        rest(&mut window, &mut host);
        assert!(window.app.screen_is_editor(), "{kind}: no 새로 만들기 comes later");
        window.app.finish_inline_text_edit();
        rest(&mut window, &mut host);
        assert_eq!(texts(&mut host, &id), ["첫째 문단"], "{kind}: nothing was typed");
    }
}

/// Ctrl+N,N, Ctrl+N,E and Ctrl+K,H open the dialogs of the note and the link in both Hangul formats.
#[test]
fn the_note_and_link_chords_open_their_dialog_in_hangul() {
    for kind in HANGUL {
        for (first_key, second_key) in [(Key::N, Key::N), (Key::N, Key::E), (Key::K, Key::H)] {
            let mut host = Host::start();
            let (id, mut window) = open(&mut host, kind, &["첫째 문단"], None);
            let first = id_of(&mut host, &id, "첫째 문단");
            select(&mut window, &mut host, &first, 0, 2);
            window.app.view().ribbon_open = false;
            press(&mut window, &mut host, CTRL, first_key);
            assert!(window.app.pending_chord().is_some(), "{kind}: Ctrl+{first_key:?}");
            press(&mut window, &mut host, CTRL, second_key);
            assert!(window.app.key_dialog_open() && window.ctx.wants_keyboard_input());
            assert!(ribbon::dialog_open(&window.ctx), "{kind}: Ctrl+{first_key:?},{second_key:?} ({:?})", window.message());
            assert_eq!(texts(&mut host, &id), ["첫째 문단"], "{kind}: no letter is typed");
        }
    }
}

/// Another shortcut pressed while a chord waits ends the chord and works.
#[test]
fn another_shortcut_ends_a_chord_and_runs() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, "hwpx", &["첫째 문단"], None);
    let first = id_of(&mut host, &id, "첫째 문단");
    select(&mut window, &mut host, &first, 0, 2);
    press(&mut window, &mut host, CTRL, Key::N);
    press(&mut window, &mut host, CTRL, Key::B);
    assert_eq!(window.app.pending_chord(), None);
    assert!(style(&mut host, &id, &first, 0).bold, "Ctrl+B: {:?}", window.message());
}

#[test]
fn a_word_document_has_no_chords() {
    let mut host = Host::start();
    let (_, mut window) = open(&mut host, "docx", &["첫째 문단"], None);
    window.update(&mut host, vec![press_event(Key::N, CTRL)], CTRL);
    assert_eq!(window.app.pending_chord(), None);
    assert!(!window.app.screen_is_editor(), "Ctrl+N is 새로 만들기 at once");
}

// Characters and paragraphs.

/// Each character key puts its mark on the selected characters while the paragraph is typed in, a second press takes it off, and
/// the same characters stay selected in the open edit.
#[test]
fn character_keys_toggle_their_mark_and_keep_the_selection() {
    let script = |style: &Style| style.baseline == Some(TextBaseline::Superscript);
    type Case = (Modifiers, Key, fn(&Style) -> bool);
    let word: Vec<Case> = vec![
        (CTRL, Key::B, |s| s.bold),
        (CTRL, Key::I, |s| s.italic),
        (CTRL, Key::U, |s| s.underline == Some(true)),
        (CTRL_SHIFT, Key::D, |s| s.strikethrough == Some(true)),
        (ALT_SHIFT, Key::Num5, |s| s.strikethrough == Some(true)),
        (CTRL_SHIFT, Key::Equals, script),
    ];
    let hangul: Vec<Case> = word[..3].to_vec();
    for kind in FLOW {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["첫째 문단"], None);
        let first = id_of(&mut host, &id, "첫째 문단");
        select(&mut window, &mut host, &first, 0, 2);
        for (modifiers, key, has) in if kind == "docx" { &word } else { &hangul } {
            press(&mut window, &mut host, *modifiers, *key);
            let marked: Vec<bool> = [0, 1, 3].iter().map(|at| has(&style(&mut host, &id, &first, *at))).collect();
            assert_eq!(marked, [true, true, false], "{kind}: {modifiers:?} {key:?} ({:?})", window.message());
            assert_eq!(editor_selection(&window), (first.clone(), 0, 2), "{kind}: {key:?} keeps the selection");
            press(&mut window, &mut host, *modifiers, *key);
            assert!(!has(&style(&mut host, &id, &first, 0)), "{kind}: {key:?} again takes it off ({:?})", window.message());
        }
        assert_eq!(texts(&mut host, &id), ["첫째 문단"], "{kind}: no key types a letter");
    }
}

/// With no selected character the word at the caret takes the mark, as in Word and the ribbon's button.
#[test]
fn a_character_key_at_a_caret_acts_on_its_word() {
    for kind in FLOW {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["첫째 문단"], None);
        let first = id_of(&mut host, &id, "첫째 문단");
        window.app.set_selection(Selection { node_ids: Vec::new(), text_range: Some(TextRange { paragraph_id: first.clone(), start: 1, end: 1 }) });
        window.settle(&mut host);
        press(&mut window, &mut host, CTRL, Key::B);
        assert!(style(&mut host, &id, &first, 0).bold && !style(&mut host, &id, &first, 3).bold, "{kind}: {:?}", window.message());
    }
}

#[test]
fn word_clears_the_formatting_and_steps_the_size() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, "docx", &["첫째 문단"], None);
    let first = id_of(&mut host, &id, "첫째 문단");
    let size = style(&mut host, &id, &first, 0).font_size;
    select(&mut window, &mut host, &first, 0, 2);
    press(&mut window, &mut host, CTRL, Key::CloseBracket);
    press(&mut window, &mut host, CTRL, Key::CloseBracket);
    press(&mut window, &mut host, CTRL, Key::OpenBracket);
    assert_eq!(style(&mut host, &id, &first, 0).font_size, size + EMU_PER_PT, "{:?}", window.message());
    assert_eq!(style(&mut host, &id, &first, 3).font_size, size);
    press(&mut window, &mut host, CTRL, Key::B);
    press(&mut window, &mut host, CTRL, Key::Space);
    let now = style(&mut host, &id, &first, 0);
    assert!(!now.bold && now.font_size == size, "Ctrl+Space: {now:?} ({:?})", window.message());
    assert_eq!(editor_selection(&window), (first, 0, 2));
}

/// Each run goes a point from its own size, and the whole selection is one change.
#[test]
fn a_size_step_keeps_the_differences_between_runs() {
    for kind in FLOW {
        let (modifiers, up, down) = if kind == "docx" { (CTRL, Key::CloseBracket, Key::OpenBracket) } else { (ALT_SHIFT, Key::E, Key::R) };
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["가나다라"], None);
        let first = id_of(&mut host, &id, "가나다라");
        window.step(&mut host, "text.style_range", json!({ "paragraph_id": first, "start": 0, "end": 2, "font_size": 20 })).expect("20 pt");
        window.settled_draw(&mut host, 1.0);
        let plain = style(&mut host, &id, &first, 3).font_size;
        select(&mut window, &mut host, &first, 0, 4);
        let revision = host.artifact(&id).revision;
        press(&mut window, &mut host, modifiers, up);
        let sizes = |host: &mut Host| [style(host, &id, &first, 0).font_size, style(host, &id, &first, 3).font_size];
        assert_eq!(sizes(&mut host), [21 * EMU_PER_PT, plain + EMU_PER_PT], "{kind}: {:?}", window.message());
        assert_eq!(host.artifact(&id).revision, revision + 1, "{kind}: one change");
        press(&mut window, &mut host, modifiers, down);
        assert_eq!(sizes(&mut host), [20 * EMU_PER_PT, plain], "{kind}: {:?}", window.message());
    }
}

#[test]
fn alignment_keys_align_the_paragraph_of_the_caret() {
    for kind in FLOW {
        let keys: Vec<(Modifiers, Key, &str)> = match kind {
            "docx" => vec![(CTRL, Key::E, "center"), (CTRL, Key::R, "right"), (CTRL, Key::J, "justify"), (CTRL_SHIFT, Key::J, "distribute"), (CTRL, Key::L, "left")],
            _ => vec![(CTRL_SHIFT, Key::R, "right"), (CTRL_SHIFT, Key::M, "justify"), (CTRL_SHIFT, Key::L, "left")],
        };
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["첫째 문단", "둘째 문단"], None);
        let first = id_of(&mut host, &id, "첫째 문단");
        let second = id_of(&mut host, &id, "둘째 문단");
        let untouched = paragraph(&mut host, &id, &second).format.align;
        select(&mut window, &mut host, &first, 2, 2);
        for (modifiers, key, align) in keys {
            press(&mut window, &mut host, modifiers, key);
            assert_eq!(paragraph(&mut host, &id, &first).format.align, align, "{kind}: {key:?} ({:?})", window.message());
            assert_eq!(editor_selection(&window), (first.clone(), 2, 2), "{kind}: the caret stays");
        }
        assert_eq!(paragraph(&mut host, &id, &second).format.align, untouched, "{kind}");
    }
}

/// Ctrl+Shift+C reaches the window as a copy: in Hangul it centres the paragraph.
#[test]
fn hangul_ctrl_shift_c_centres_and_leaves_the_clipboard() {
    for kind in HANGUL {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["첫째 문단"], None);
        let first = id_of(&mut host, &id, "첫째 문단");
        select(&mut window, &mut host, &first, 0, 2);
        window.update(&mut host, vec![Event::Copy], CTRL_SHIFT);
        rest(&mut window, &mut host);
        assert_eq!(paragraph(&mut host, &id, &first).format.align, "center", "{kind}: {:?}", window.message());
        assert_eq!(window.copied, None, "{kind}: nothing is copied");
    }
}

#[test]
fn hangul_ctrl_shift_t_distributes_and_saves_in_hwp_and_hwpx() {
    for kind in HANGUL {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["첫째 문단"], None);
        let first = id_of(&mut host, &id, "첫째 문단");
        let revision = host.artifact(&id).revision;
        select(&mut window, &mut host, &first, 1, 1);
        press(&mut window, &mut host, CTRL_SHIFT, Key::T);
        assert_eq!(host.artifact(&id).revision, revision + 1, "{kind}: {:?}", window.message());
        assert_eq!(paragraph(&mut host, &id, &first).format.align, "distribute", "{kind}");
        let mut aligned = Vec::new();
        each_paragraph(&save_and_reopen(&mut host, &id, kind), &mut |p| aligned.push(p.format.align.clone()));
        assert_eq!(aligned[0], "distribute", "{kind}: the file keeps it");
    }
}

#[test]
fn word_line_spacing_and_track_changes_keys() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, "docx", &["첫째 문단"], None);
    let first = id_of(&mut host, &id, "첫째 문단");
    select(&mut window, &mut host, &first, 1, 1);
    for (key, percent) in [(Key::Num2, 200), (Key::Num5, 150), (Key::Num1, 100)] {
        press(&mut window, &mut host, CTRL, key);
        let format = paragraph(&mut host, &id, &first).format;
        // Single spacing is no percentage and no pitch.
        let shown = format.line_spacing_percent.or((format.line_spacing == 0).then_some(100));
        assert_eq!(shown, Some(percent), "{key:?} ({:?})", window.message());
    }
    for on in [true, false] {
        press(&mut window, &mut host, CTRL_SHIFT, Key::E);
        assert_eq!(window.app.tracks_changes(), on, "{:?}", window.message());
        assert_eq!(editor_selection(&window), (first.clone(), 1, 1), "the edit goes on");
    }
}

#[test]
fn hangul_ctrl_f6_turns_the_first_line_indent_on_and_off() {
    for kind in HANGUL {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["첫째 문단"], None);
        let first = id_of(&mut host, &id, "첫째 문단");
        select(&mut window, &mut host, &first, 1, 1);
        for points in [10, 0] {
            press(&mut window, &mut host, CTRL, Key::F6);
            let indent = paragraph(&mut host, &id, &first).format.indent as f64 / EMU_PER_PT as f64;
            assert!((indent - f64::from(points)).abs() < 0.1, "{kind}: {indent} pt, not {points} ({:?})", window.message());
        }
    }
}

/// With several paragraphs selected the keys reach every one of them.
#[test]
fn keys_reach_every_selected_paragraph() {
    for kind in FLOW {
        let (align, up) = if kind == "docx" { ((CTRL, Key::R), (CTRL, Key::CloseBracket)) } else { ((CTRL_SHIFT, Key::R), (ALT_SHIFT, Key::E)) };
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["첫째 문단", "둘째 문단"], None);
        let ids = [id_of(&mut host, &id, "첫째 문단"), id_of(&mut host, &id, "둘째 문단")];
        let sizes = ids.clone().map(|p| style(&mut host, &id, &p, 0).font_size);
        story_range_tests::select(&mut window, &mut host, (&ids[0], 0), (&ids[1], 5));
        press(&mut window, &mut host, CTRL, Key::B);
        press(&mut window, &mut host, align.0, align.1);
        press(&mut window, &mut host, up.0, up.1);
        for (p, size) in ids.iter().zip(sizes) {
            let shown = style(&mut host, &id, p, 0);
            assert!(shown.bold && shown.font_size == size + EMU_PER_PT, "{kind}: {shown:?} ({:?})", window.message());
            assert_eq!(paragraph(&mut host, &id, p).format.align, "right", "{kind}");
        }
        assert!(window.app.story_range().is_some(), "{kind}: the selection stays");
    }
}

// Editing.

#[test]
fn undo_and_redo_keys_work_while_typing() {
    for kind in FLOW {
        let redo: &[(Modifiers, Key)] = if kind == "docx" { &[(CTRL, Key::Y)] } else { &[(CTRL_SHIFT, Key::Z)] };
        for (modifiers, key) in redo {
            let mut host = Host::start();
            let (id, mut window) = open(&mut host, kind, &["첫째 문단"], None);
            let first = id_of(&mut host, &id, "첫째 문단");
            select(&mut window, &mut host, &first, 0, 2);
            press(&mut window, &mut host, CTRL, Key::B);
            press(&mut window, &mut host, CTRL, Key::Z);
            assert!(!style(&mut host, &id, &first, 0).bold, "{kind}: Ctrl+Z ({:?})", window.message());
            press(&mut window, &mut host, *modifiers, *key);
            assert!(style(&mut host, &id, &first, 0).bold, "{kind}: {key:?} ({:?})", window.message());
            assert!(window.app.inline_text_edit.is_some(), "{kind}: the edit goes on");
        }
    }
}

/// Ctrl+Enter in the text breaks the page at the caret, and what is typed next goes after the break.
#[test]
fn ctrl_enter_breaks_the_page_and_typing_goes_on_after_it() {
    for kind in FLOW {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["첫째 문단", "둘째 문단"], None);
        let first = id_of(&mut host, &id, "첫째 문단");
        select(&mut window, &mut host, &first, 2, 2);
        press(&mut window, &mut host, CTRL, Key::Enter);
        window.update(&mut host, vec![Event::Text("새".into())], NONE);
        rest(&mut window, &mut host);
        window.app.finish_inline_text_edit();
        rest(&mut window, &mut host);
        let now = texts(&mut host, &id);
        if kind == "docx" {
            assert_eq!(now, ["첫째 문단", "\u{000C}", "새둘째 문단"], "the ribbon's 쪽 나누기 ({:?})", window.message());
        } else {
            assert_eq!(now, ["첫째", "새 문단", "둘째 문단"], "{kind}: {:?}", window.message());
            let after = id_of(&mut host, &id, "새 문단");
            assert!(paragraph(&mut host, &id, &after).format.page_break_before, "{kind}");
        }
    }
}

/// In the AI prompt the same keys are the prompt's: Ctrl+Enter sends the request, Ctrl+B is no bold of the document.
#[test]
fn the_ai_prompt_keeps_its_keys() {
    for kind in FLOW {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["첫째 문단"], None);
        let first = id_of(&mut host, &id, "첫째 문단");
        window.app.set_selection(Selection { node_ids: Vec::new(), text_range: Some(TextRange { paragraph_id: first, start: 1, end: 1 }) });
        window.step(&mut host, "nav.focus_request", json!({})).expect("the prompt has the keyboard");
        window.settled_draw(&mut host, 1.0);
        assert!(window.ctx.wants_keyboard_input(), "{kind}: the prompt is focused");
        for (modifiers, key) in [(CTRL, Key::Enter), (CTRL, Key::B), (CTRL, Key::N), (ALT, Key::C), (NONE, Key::Tab)] {
            let event = press_event(key, modifiers);
            assert_eq!(left_of(&mut window, event.clone(), modifiers), [event], "{kind}: {key:?}");
        }
    }
}

/// Ctrl+E with no caret in the text is the window's export menu, and Ctrl+= stays the zoom.
#[test]
fn word_leaves_ctrl_e_without_a_caret_and_ctrl_equals_to_the_window() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, "docx", &["첫째 문단"], None);
    let event = press_event(Key::E, CTRL);
    assert_eq!(left_of(&mut window, event.clone(), CTRL), [event]);
    let first = id_of(&mut host, &id, "첫째 문단");
    let (zoom, revision) = (window.app.view_ref().zoom, host.artifact(&id).revision);
    press(&mut window, &mut host, CTRL, Key::Equals);
    assert!(window.app.view_ref().zoom > zoom, "Ctrl+= zooms in");
    assert_eq!(host.artifact(&id).revision, revision);
    select(&mut window, &mut host, &first, 0, 2);
    for baseline in [Some(TextBaseline::Subscript), None] {
        press(&mut window, &mut host, CTRL, Key::Equals);
        assert_eq!(style(&mut host, &id, &first, 0).baseline, baseline);
    }
    let before = window.app.view_ref().zoom;
    press(&mut window, &mut host, CTRL, Key::Plus);
    assert!(window.app.view_ref().zoom > before);
}

#[test]
fn hangul_ctrl_y_clears_only_the_current_paragraph() {
    for kind in HANGUL {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["첫째", "둘째"], None);
        let first = id_of(&mut host, &id, "첫째");
        let second = id_of(&mut host, &id, "둘째");
        select(&mut window, &mut host, &first, 1, 1);
        press(&mut window, &mut host, CTRL, Key::Y);
        assert_eq!(doc_tree::paragraph_text(&paragraph(&mut host, &id, &first)), "", "{kind}: {:?}", window.message());
        assert_eq!(doc_tree::paragraph_text(&paragraph(&mut host, &id, &second)), "둘째");
    }
}

/// A held key does its work once: the marks would flicker on and off otherwise.
#[test]
fn a_held_key_toggles_once() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, "docx", &["첫째 문단"], None);
    let first = id_of(&mut host, &id, "첫째 문단");
    select(&mut window, &mut host, &first, 0, 2);
    for _ in 0..8 {
        window.update(&mut host, vec![press_event(Key::B, CTRL)], CTRL);
    }
    window.update(&mut host, vec![release_event(Key::B, CTRL)], CTRL);
    rest(&mut window, &mut host);
    assert!(style(&mut host, &id, &first, 0).bold);
}

#[test]
fn word_dialog_keys_open_their_dialog_and_the_hyperlink_goes_on_the_selection() {
    for (modifiers, key) in [(CTRL, Key::K), (CTRL_ALT, Key::F), (CTRL_ALT, Key::D), (CTRL_ALT, Key::M)] {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, "docx", &["첫째 문단"], None);
        let first = id_of(&mut host, &id, "첫째 문단");
        select(&mut window, &mut host, &first, 0, 2);
        let revision = host.artifact(&id).revision;
        press(&mut window, &mut host, modifiers, key);
        assert!(ribbon::dialog_open(&window.ctx), "{key:?} ({:?})", window.message());
        assert_eq!(host.artifact(&id).revision, revision, "{key:?}: only the dialog");
        // The field has the keyboard: what is typed is the dialog's.
        window.update(&mut host, vec![Event::Text("https://example.com/".into())], NONE);
        rest(&mut window, &mut host);
        assert!(drawn(&window).iter().any(|text| text == "https://example.com/"), "{key:?}: the first field takes the text");
        assert_eq!(texts(&mut host, &id), ["첫째 문단"], "{key:?}");
        let selected = window.app.local_selection.as_ref().and_then(|selection| selection.text_range.clone());
        assert_eq!(selected.map(|range| (range.start, range.end)), Some((0, 2)), "{key:?}: the characters stay selected for it");
    }
}

// The format painter's keys.

#[test]
fn word_ctrl_shift_c_and_v_copy_and_apply_the_format() {
    for paste in ["paste event", "release only"] {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, "docx", &["첫째 문단", "둘째 문단"], None);
        let (first, second) = (id_of(&mut host, &id, "첫째 문단"), id_of(&mut host, &id, "둘째 문단"));
        window.step(&mut host, "text.style_range", json!({ "paragraph_id": first, "start": 0, "end": 2, "bold": true, "color": "#FF0000" })).expect("red");
        window.settled_draw(&mut host, 1.0);
        select(&mut window, &mut host, &first, 0, 2);
        window.update(&mut host, vec![Event::Copy], CTRL_SHIFT);
        window.update(&mut host, vec![release_event(Key::C, CTRL_SHIFT)], CTRL_SHIFT);
        rest(&mut window, &mut host);
        assert_eq!(window.copied, None, "the text is not copied");
        window.app.finish_inline_text_edit();
        rest(&mut window, &mut host);
        select(&mut window, &mut host, &second, 0, 2);
        // With no text on the clipboard egui-winit sends no paste: only V's release comes.
        if paste == "paste event" {
            window.update(&mut host, vec![Event::Paste("붙일 글".into())], CTRL_SHIFT);
        }
        window.update(&mut host, vec![release_event(Key::V, CTRL_SHIFT)], CTRL_SHIFT);
        rest(&mut window, &mut host);
        let (painted, rest_of) = (style(&mut host, &id, &second, 0), style(&mut host, &id, &second, 3));
        assert!(painted.bold && painted.color.eq_ignore_ascii_case("#FF0000") && !rest_of.bold, "{paste}: {painted:?} ({:?})", window.message());
        assert_eq!(texts(&mut host, &id), ["첫째 문단", "둘째 문단"], "{paste}: nothing is pasted");
    }
}

/// Alt+C at a caret copies the shape; on selected characters it puts it on them. The saved file keeps it.
#[test]
fn hangul_alt_c_copies_and_applies_the_shape() {
    for kind in HANGUL {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["첫째 문단", "둘째 문단"], None);
        let (first, second) = (id_of(&mut host, &id, "첫째 문단"), id_of(&mut host, &id, "둘째 문단"));
        let marks = json!({ "paragraph_id": first, "start": 0, "end": 5, "bold": true, "italic": true, "color": "#FF0000", "font_size": 20 });
        window.step(&mut host, "text.style_range", marks).expect("the source's characters");
        window.step(&mut host, "doc.paragraph_format", json!({ "paragraph_id": first, "align": "center" })).expect("the source's paragraph");
        window.settled_draw(&mut host, 1.0);
        select(&mut window, &mut host, &first, 1, 1);
        let revision = host.artifact(&id).revision;
        press(&mut window, &mut host, ALT, Key::C);
        assert_eq!(host.artifact(&id).revision, revision, "{kind}: copying changes nothing ({:?})", window.message());
        window.app.finish_inline_text_edit();
        rest(&mut window, &mut host);
        select(&mut window, &mut host, &second, 0, 5);
        press(&mut window, &mut host, ALT, Key::C);
        assert_eq!(texts(&mut host, &id), ["첫째 문단", "둘째 문단"], "{kind}: no letter is typed");
        let painted = |document: &FlowDocument| {
            let mut found = None;
            each_paragraph(document, &mut |p| {
                if doc_tree::paragraph_text(p) == "둘째 문단" {
                    let style = &p.runs[0].style;
                    found = Some((style.bold, style.italic, style.color.to_uppercase(), style.font_size, p.format.align.clone()));
                }
            });
            found.expect("the painted paragraph")
        };
        let expected = (true, true, "#FF0000".to_owned(), 20 * EMU_PER_PT, "center".to_owned());
        assert_eq!(painted(&flow(&mut host, &id)), expected, "{kind}: {:?}", window.message());
        assert_eq!(painted(&save_and_reopen(&mut host, &id, kind)), expected, "{kind}: in the file");
    }
}

// The ribbon's keys.

#[test]
fn hangul_f7_f6_alt_l_and_alt_t_go_to_the_ribbon() {
    for kind in HANGUL {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["첫째 문단"], None);
        window.width = 2000.0;
        window.settled_draw(&mut host, 1.0);
        let first = id_of(&mut host, &id, "첫째 문단");
        select(&mut window, &mut host, &first, 0, 2);
        press(&mut window, &mut host, NONE, Key::F7);
        assert_eq!(window.app.view_ref().ribbon_tab, ribbon::Tab::PageLayout, "{kind}: F7");
        assert!(window.app.inline_text_edit.is_some(), "{kind}: the caret stays in the text");
        for (modifiers, key, popup) in [(NONE, Key::F6, true), (ALT, Key::L, false), (ALT, Key::T, true)] {
            if window.app.inline_text_edit.is_none() {
                select(&mut window, &mut host, &first, 0, 2);
            }
            press(&mut window, &mut host, modifiers, key);
            assert_eq!(window.app.view_ref().ribbon_tab, ribbon::Tab::Home, "{kind}: {key:?}");
            assert!(window.app.inline_text_edit.is_none() && window.ctx.memory(|memory| memory.focused().is_some()), "{kind}: {key:?} has the keyboard");
            assert_eq!(eframe::egui::Popup::is_any_open(&window.ctx), popup, "{kind}: {key:?}");
            assert!(window.app.ribbon_focus.is_none(), "{kind}: {key:?} is done");
            // Esc closes the menu, or leaves the field.
            press(&mut window, &mut host, NONE, Key::Escape);
            press(&mut window, &mut host, NONE, Key::Escape);
        }
        assert_eq!(texts(&mut host, &id), ["첫째 문단"], "{kind}");
    }
}

#[test]
fn hangul_ctrl_f10_focuses_the_first_symbol_and_enter_inserts_it() {
    for kind in HANGUL {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["가나"], None);
        window.width = 800.0;
        let first = id_of(&mut host, &id, "가나");
        select(&mut window, &mut host, &first, 1, 1);
        press(&mut window, &mut host, CTRL, Key::F10);
        assert_eq!(window.app.view_ref().ribbon_tab, ribbon::Tab::Insert);
        assert!(eframe::egui::Popup::is_any_open(&window.ctx) && window.ctx.memory(|m| m.focused().is_some()));
        assert!(window.app.ribbon_focus.is_none());
        press(&mut window, &mut host, NONE, Key::Enter);
        assert_eq!(texts(&mut host, &id), ["가※나"], "{kind}");
        assert!(!eframe::egui::Popup::is_any_open(&window.ctx));
    }
}

#[test]
fn hangul_alt_n_and_ctrl_f2() {
    for kind in HANGUL {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["첫째 문단"], None);
        press(&mut window, &mut host, CTRL, Key::F2);
        window.update(&mut host, vec![Event::Text("찾을 말".into())], NONE);
        rest(&mut window, &mut host);
        assert!(drawn(&window).iter().any(|text| text == "찾을 말"), "{kind}: Ctrl+F2 opens 찾아 바꾸기 and its field has the keyboard");
        let mut window = Window::open_with_previews(&mut host, &id);
        window.app.screen = Screen::Editor;
        window.settled_draw(&mut host, 1.0);
        let first = id_of(&mut host, &id, "첫째 문단");
        select(&mut window, &mut host, &first, 1, 1);
        press(&mut window, &mut host, ALT, Key::N);
        assert!(!window.app.screen_is_editor(), "{kind}: Alt+N");
        assert_eq!(texts(&mut host, &id), ["첫째 문단"], "{kind}: no letter is typed");
    }
}

// Tables.

#[test]
fn m_merges_the_selected_cells_and_s_splits_them() {
    for kind in FLOW {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["본문 문단"], Some(table(&[&["a1", "a2"], &["b1", "b2"], &["c1", "c2"]])));
        let (a1, b1) = (id_of(&mut host, &id, "a1"), id_of(&mut host, &id, "b1"));
        story_range_tests::select(&mut window, &mut host, (&a1, 0), (&b1, 2));
        press(&mut window, &mut host, NONE, Key::M);
        let first = |host: &mut Host| {
            let cell = first_table(host, &id).rows[0][0].clone();
            (cell.row_span, cell.column_span)
        };
        assert_eq!(first(&mut host), (2, 1), "{kind}: M ({:?})", window.message());
        let text = |host: &mut Host| {
            let mut all = String::new();
            each_paragraph(&flow(host, &id), &mut |p| all += &doc_tree::paragraph_text(p));
            all
        };
        let merged = text(&mut host);
        assert!(merged.contains("a1") && merged.contains("b1") && !merged.contains('m'), "{kind}: {merged}");
        story_range_tests::select(&mut window, &mut host, (&a1, 0), (&b1, 2));
        press(&mut window, &mut host, NONE, Key::S);
        assert_eq!(first(&mut host), (1, 1), "{kind}: S ({:?})", window.message());
        assert_eq!(first_table(&mut host, &id).rows.iter().map(Vec::len).collect::<Vec<_>>(), [2, 2, 2], "{kind}: the cells are back");
        assert!(!text(&mut host).contains('s'), "{kind}: no letter is typed");
    }
}

/// S over the text of one cell that is not merged is Hangul's 셀 나누기, which asks for the lines and the columns.
#[test]
fn hangul_s_on_a_selected_cell_opens_the_split_dialog() {
    for kind in HANGUL {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["본문 문단"], Some(table(&[&["a1", "a2"]])));
        let a1 = id_of(&mut host, &id, "a1");
        let revision = host.artifact(&id).revision;
        window.app.set_selection(designllm_contracts::Selection { node_ids: Vec::new(), text_range: Some(TextRange { paragraph_id: a1.clone(), start: 0, end: 2 }) });
        rest(&mut window, &mut host);
        press(&mut window, &mut host, NONE, Key::S);
        assert!(ribbon::dialog_open(&window.ctx), "{kind}: {:?}", window.message());
        assert_eq!(host.artifact(&id).revision, revision, "{kind}: only the dialog");
        assert_eq!(doc_tree::paragraph_text(&paragraph(&mut host, &id, &a1)), "a1", "{kind}");
    }
}

/// In one cell M and S are letters, and so is M over a selection outside a table.
#[test]
fn m_and_s_are_text_in_a_cell_and_outside_a_table() {
    for kind in FLOW {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["본문 문단"], Some(table(&[&["a1", "a2"]])));
        let a1 = id_of(&mut host, &id, "a1");
        select(&mut window, &mut host, &a1, 2, 2);
        press(&mut window, &mut host, NONE, Key::M);
        press(&mut window, &mut host, NONE, Key::S);
        window.app.finish_inline_text_edit();
        rest(&mut window, &mut host);
        assert_eq!(doc_tree::paragraph_text(&paragraph(&mut host, &id, &a1)), "a1ms", "{kind}: {:?}", window.message());
        assert_eq!(first_table(&mut host, &id).rows[0].len(), 2, "{kind}");
    }
}

#[test]
fn tab_and_shift_tab_go_from_cell_to_cell() {
    for kind in FLOW {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["본문 문단"], Some(table(&[&["a1", "a2"], &["b1", "b2"]])));
        let cells = ["a1", "a2", "b1", "b2"].map(|text| id_of(&mut host, &id, text));
        // Word selects the cell's text; Hangul puts the caret at its start.
        let there = |cell: &str| (cell.to_owned(), 0, if kind == "docx" { 2 } else { 0 });
        select(&mut window, &mut host, &cells[0], 2, 2);
        window.update(&mut host, vec![Event::Text("!".into())], NONE);
        for cell in &cells[1..] {
            press(&mut window, &mut host, NONE, Key::Tab);
            assert_eq!(editor_selection(&window), there(cell), "{kind}: Tab ({:?})", window.message());
        }
        assert_eq!(doc_tree::paragraph_text(&paragraph(&mut host, &id, &cells[0])), "a1!", "{kind}: the typed text is kept");
        press(&mut window, &mut host, NONE, Key::Tab);
        let table = first_table(&mut host, &id);
        assert_eq!(table.rows.len(), 3, "{kind}: {:?}", window.message());
        let new_cell = designllm_flow::tree::block_id(&table.rows[2][0].blocks[0]).to_owned();
        assert_eq!(editor_selection(&window), (new_cell, 0, 0), "{kind}: Tab enters the added row");
        for cell in cells.iter().rev().take(3) {
            press(&mut window, &mut host, Modifiers::SHIFT, Key::Tab);
            assert_eq!(editor_selection(&window), there(cell), "{kind}: Shift+Tab ({:?})", window.message());
        }
        assert_eq!(first_table(&mut host, &id).rows.len(), 3, "{kind}: Shift+Tab adds no rows");
    }
}

#[test]
fn the_cell_beside_skips_nothing_and_stops_at_the_ends() {
    let mut host = Host::start();
    let (id, _) = open(&mut host, "docx", &["본문 문단"], Some(table(&[&["a1", "a2"], &["b1", "b2"]])));
    let document = flow(&mut host, &id);
    let [a1, a2, b1, b2] = ["a1", "a2", "b1", "b2"].map(|text| id_of(&mut host, &id, text));
    let beside = |from: &str, next| cell_beside(&document, from, next).map(|(first, _)| first);
    assert_eq!(beside(&a2, true), Some(b1.clone()), "the next row follows");
    assert_eq!(beside(&b1, false), Some(a2));
    assert_eq!((beside(&a1, false), beside(&b2, true)), (None, None));
    assert_eq!(beside(&id_of(&mut host, &id, "본문 문단"), true), None, "outside a table");
}

/// Alignment and bold in a table cell.
#[test]
fn keys_work_in_a_table_cell() {
    for kind in FLOW {
        let (modifiers, key) = if kind == "docx" { (CTRL, Key::R) } else { (CTRL_SHIFT, Key::R) };
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["본문 문단"], Some(table(&[&["a1", "a2"]])));
        let a1 = id_of(&mut host, &id, "a1");
        select(&mut window, &mut host, &a1, 0, 2);
        press(&mut window, &mut host, CTRL, Key::B);
        press(&mut window, &mut host, modifiers, key);
        assert!(style(&mut host, &id, &a1, 0).bold, "{kind}: {:?}", window.message());
        assert_eq!(paragraph(&mut host, &id, &a1).format.align, "right", "{kind}: {:?}", window.message());
    }
}

// The view.

/// Ctrl+Shift+8 and 눈금자 on a Hangul page: a ¶ where the page's layout ends each paragraph, and the ruler's strips.
#[test]
fn hangul_pages_show_the_marks_and_the_ruler() {
    for kind in HANGUL {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["가 나", "둘째 문단"], None);
        let revision = host.artifact(&id).revision;
        press(&mut window, &mut host, CTRL_SHIFT, Key::Num8);
        let mut pilcrows: Vec<eframe::egui::Rect> = window.shapes.iter().filter(|clipped| matches!(&clipped.shape, eframe::egui::Shape::Text(text) if text.galley.text() == "¶")).map(|clipped| clipped.shape.visual_bounding_rect()).collect();
        pilcrows.sort_by(|a, b| a.top().total_cmp(&b.top()));
        assert!(pilcrows.len() >= 2, "{kind}: {:?}", drawn(&window));
        let board = window.app.board_rect.expect("the board");
        assert!(pilcrows.iter().all(|rect| board.intersects(*rect)), "{kind}: on the board");
        assert!(pilcrows[1].center().y > pilcrows[0].center().y + 3.0, "{kind}: one under the other");
        window.step(&mut host, "view.ruler", json!({})).expect("눈금자");
        window.settled_draw(&mut host, 1.0);
        let ruled = window.app.board_rect.expect("the board");
        let strip = ruler::RULER;
        assert_eq!((ruled.left() - board.left(), ruled.top() - board.top()), (strip, strip), "{kind}: the two strips");
        assert_eq!(host.artifact(&id).revision, revision, "{kind}: both are views");
    }
}

/// 모양 복사 carries the paragraph's style and its list too, and a plain source takes the characters' marks off again.
#[test]
fn the_hangul_painter_carries_the_style_and_the_list() {
    for kind in HANGUL {
        let mut host = Host::start();
        let (id, mut window) = open(&mut host, kind, &["첫째 문단", "둘째 문단", "셋째 문단"], None);
        let [first, second, third] = ["첫째 문단", "둘째 문단", "셋째 문단"].map(|text| id_of(&mut host, &id, text));
        let plain = paragraph(&mut host, &id, &second);
        let styles = host.call("flow.styles", json!({ "artifact_id": id })).expect("the styles");
        let style_id = styles["styles"].as_array().expect("a list").iter()
            .filter(|style| style["kind"] == "paragraph" && style["hidden"] != true)
            .filter_map(|style| style["id"].as_str())
            .find(|style| plain.style_ref.as_deref() != Some(*style))
            .expect("another paragraph style")
            .to_owned();
        for (command, args) in [
            ("doc.paragraph_style", json!({ "paragraph_id": first, "style": style_id })),
            ("doc.paragraph_format", json!({ "paragraph_id": first, "list": "numbered", "align": "right" })),
            ("text.style_range", json!({ "paragraph_id": first, "start": 0, "end": 5, "underline": true, "strikethrough": true })),
        ] {
            window.step(&mut host, command, args).unwrap_or_else(|error| panic!("{kind}: {command}: {error}"));
            window.settled_draw(&mut host, 1.0);
        }
        let source = paragraph(&mut host, &id, &first);
        let paint = |window: &mut Window, host: &mut Host, from: &str, to: &str| {
            window.app.set_selection(Selection { node_ids: Vec::new(), text_range: Some(TextRange { paragraph_id: from.to_owned(), start: 1, end: 1 }) });
            window.settle(host);
            window.step(host, "doc.format_painter", json!({})).expect("모양 복사");
            window.app.doc_paint(&TextRange { paragraph_id: to.to_owned(), start: 0, end: 5 }).expect("painted");
            window.settle(host);
            window.settled_draw(host, 1.0);
        };
        paint(&mut window, &mut host, &first, &second);
        let look = |p: &Paragraph| (p.style_ref.clone(), p.format.align.clone(), p.format.list.as_ref().map(|list| (list.kind, list.level)), p.runs[0].style.underline == Some(true), p.runs[0].style.strikethrough == Some(true));
        let painted = paragraph(&mut host, &id, &second);
        assert_eq!(look(&painted), look(&source), "{kind}: {:?}", window.message());
        let mut saved = Vec::new();
        each_paragraph(&save_and_reopen(&mut host, &id, kind), &mut |p| saved.push((doc_tree::paragraph_text(p), look(p))));
        let of = |text: &str| saved.iter().find(|(name, _)| name == text).expect("saved").1.clone();
        assert_eq!(of("둘째 문단"), of("첫째 문단"), "{kind}: in the file");
        paint(&mut window, &mut host, &third, &second);
        // A source without a style of its own leaves the target its style.
        let mut expected = look(&paragraph(&mut host, &id, &third));
        if expected.0.is_none() {
            expected.0 = painted.style_ref.clone();
        }
        assert_eq!(look(&paragraph(&mut host, &id, &second)), expected, "{kind}: plain again ({:?})", window.message());
        let notice = window.app.notices.current(std::time::Instant::now());
        assert!(notice.is_none_or(|notice| notice.severity != crate::notice::Severity::Error), "{kind}: {:?}", window.message());
    }
}

/// Holding Ctrl+N past `REPEAT_WITHIN` (1.1 s) but before `CHORD_TIMEOUT` (1.5 s) sends `repeat: true` and must not fire `Ctrl+N, N`.
#[test]
fn holding_a_chord_key_past_repeat_window_does_not_fire_double_key_chord() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, "hwpx", &["본문 문단"], None);
    let p = id_of(&mut host, &id, "본문 문단");
    story_enter_tests::edit(&mut window, &mut host, &p, 2);
    window.frame(&mut host, 10.0, vec![press_event(Key::N, CTRL)]);
    assert_eq!(window.app.pending_chord().map(|chord| chord.first), Some(Key::N));
    let repeated = Event::Key { key: Key::N, physical_key: Some(Key::N), pressed: true, repeat: true, modifiers: CTRL };
    window.frame(&mut host, 11.2, vec![repeated]);
    assert_eq!(window.app.pending_chord().map(|chord| chord.first), Some(Key::N), "key auto-repeat must keep chord pending");
    assert!(!ribbon::dialog_open(&window.ctx), "key auto-repeat must not open the Ctrl+N,N footnote dialog");
}

#[test]
fn escape_disarms_painter_without_clearing_selection() {
    let mut host = Host::start();
    let (id, mut w) = open(&mut host, "docx", &["본문"], None);
    let first = id_of(&mut host, &id, "본문");
    select(&mut w, &mut host, &first, 0, 1);
    for sticky in [false, true] {
        w.app.doc_painter_arm(&json!({"sticky":sticky})).unwrap();
        let mut input = screen(1.0, 1280.0, 800.0);
        input.events.push(press_event(Key::Escape, NONE));
        let _ = w.ctx.clone().run(input, |ctx| w.app.handle_shortcuts(ctx));
        assert!(w.app.doc_painter.is_none());
    }
}

#[test]
fn unrelated_field_keeps_history_selection_and_submit_keys() {
    let mut host = Host::start();
    let (_, mut w) = open(&mut host, "docx", &["본문"], None);
    w.app.ai_prompt = "작성".into();
    let mut input = screen(1.0, 1280.0, 800.0);
    input.events = [Key::Z, Key::Y, Key::A, Key::Enter].map(|key| press_event(key, CTRL)).into();
    let _ = w.ctx.clone().run(input, |ctx| {
        ctx.memory_mut(|m| m.request_focus(egui::Id::new("other")));
        w.app.handle_shortcuts(ctx);
        assert_eq!(ctx.input(|i| i.events.len()), 4);
    });
}

#[test]
fn down_at_document_end_keeps_the_caret() {
    let mut host = Host::start();
    let (id, mut window) = open(&mut host, "docx", &["마지막"], None);
    let last = id_of(&mut host, &id, "마지막");
    select(&mut window, &mut host, &last, 1, 1);
    press(&mut window, &mut host, NONE, Key::ArrowDown);
    assert_eq!(editor_selection(&window), (last, 3, 3));
}

#[test]
fn office_dialog_is_owned_by_the_original_document_even_with_ribbon_closed() {
    let mut host = Host::start();
    let (id, mut w) = open(&mut host, "docx", &["본문"], None);
    let first = id_of(&mut host, &id, "본문");
    select(&mut w, &mut host, &first, 0, 1);
    w.app.view().ribbon_open = false;
    press(&mut w, &mut host, CTRL, Key::K);
    assert!(w.app.key_dialog_open() && w.ctx.wants_keyboard_input());
    let mut other = w.app.active.clone().unwrap();
    other.id = designllm_contracts::new_id();
    w.app.show_artifact(other);
    let _ = w.ctx.clone().run(screen(1.0, 1280.0, 800.0), |ctx| w.app.docx_dialogs(ctx));
    assert!(!ribbon::dialog_open(&w.ctx));
}
