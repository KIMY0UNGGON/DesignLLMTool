use super::super::test_support::{drawn_text, Host, Window};
use super::*;
use egui::epaint::Shape;

#[test]
fn groups_collapse_from_the_right_and_expand_in_reverse() {
    let widths = [200.0, 200.0, 200.0];
    assert_eq!(collapsed_groups(600.0, &widths, 80.0), [false, false, false]);
    assert_eq!(collapsed_groups(500.0, &widths, 80.0), [false, false, true]);
    assert_eq!(collapsed_groups(350.0, &widths, 80.0), [true, true, true]);
    assert_eq!(collapsed_groups(400.0, &widths, 80.0), [false, true, true]);
}

#[test]
fn collapsed_group_opens_its_commands() {
    let ctx = Context::default();
    theme::install(&ctx);
    let palette = theme::palette(&ctx);
    let mut opened = false;
    let draw = |ctx: &Context, opened: &mut bool| {
        egui::CentralPanel::default().show(ctx, |ui| {
            ribbon_group(ui, &palette, "편집", true, |ui| {
                *opened = true;
                ui.label("Command");
            });
        });
    };
    let output = ctx.run(super::super::test_support::screen(1.0, 400.0, 300.0), |ctx| draw(ctx, &mut opened));
    let at = output.shapes.iter().find_map(|shape| match &shape.shape {
        Shape::Text(text) if text.galley.text() == "편집" || text.galley.text() == "Editing" => Some(text.pos + text.galley.size() * 0.5),
        _ => None,
    }).expect("collapsed group button");
    assert!(!opened);
    let mut input = super::super::test_support::screen(1.0, 400.0, 300.0);
    input.events = vec![
        egui::Event::PointerMoved(at),
        egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE },
        egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE },
    ];
    let _ = ctx.run(input, |ctx| draw(ctx, &mut opened));
    assert!(opened, "the menu reveals its commands");
}

fn text_position(window: &Window, names: &[&str], min_y: f32, max_y: f32) -> Pos2 {
    fn find(shape: &Shape, names: &[&str], min_y: f32, max_y: f32) -> Option<Pos2> {
        match shape {
            Shape::Text(t) if names.contains(&t.galley.text()) => {
                let center = t.pos + t.galley.size() * 0.5;
                (min_y..max_y).contains(&center.y).then_some(center)
            }
            Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, names, min_y, max_y)),
            _ => None,
        }
    }
    window
        .shapes
        .iter()
        .find_map(|s| find(&s.shape, names, min_y, max_y))
        .unwrap_or_else(|| panic!("missing control {names:?} in {min_y}..{max_y}"))
}

fn ribbon_click(w: &mut Window, host: &mut Host, names: &[&str]) {
    let at = text_position(w, names, theme::TOP_BAR_HEIGHT, w.app.board_rect.unwrap().top());
    w.click(host, 1.0, at, false);
    w.draw(host, 1.0);
}

#[test]
fn ribbon_toggle_is_reachable_in_both_states_and_leaves_the_side_panels_alone() {
    let mut host = Host::start();
    let id = host.create("slides", "Ribbon");
    let mut w = Window::open(&mut host, &id);
    w.draw(&mut host, 1.0);
    let start = w.app.view_ref();
    let board = w.app.board_rect.unwrap();
    assert!(start.ribbon_open && board.top() > theme::TOP_BAR_HEIGHT);
    let toggle = text_position(&w, &["리본", "Ribbon"], 0., theme::TOP_BAR_HEIGHT);
    let mark = w.calls.len();
    w.click(&mut host, 1.0, toggle, false);
    w.draw(&mut host, 1.0);
    let hidden = w.app.view_ref();
    assert!(!hidden.ribbon_open);
    assert_eq!((hidden.left_open, hidden.right_open), (start.left_open, start.right_open));
    assert!(w.app.board_rect.unwrap().top() < board.top() - 50.0);
    let toggle = text_position(&w, &["리본", "Ribbon"], 0., theme::TOP_BAR_HEIGHT);
    w.click(&mut host, 1.0, toggle, false);
    w.draw(&mut host, 1.0);
    assert!(w.app.view_ref().ribbon_open);
    assert_eq!(w.app.board_rect.unwrap().top(), board.top());
    assert!(w.calls[mark..].iter().all(|(m, _, _)| m != "changes.apply" && !m.starts_with("history.")));
    ribbon_click(&mut w, &mut host, &["삽입", "Insert"]);
    assert_eq!(w.app.view_ref().ribbon_tab, Tab::Insert);
    ribbon_click(&mut w, &mut host, &["슬라이드 추가", "Add slide"]);
    let ArtifactBody::Slides(deck) = host.artifact(&id).body else { unreachable!() };
    assert_eq!(deck.pages.len(), 2);
    let other = host.create("hwp", "Another document");
    let summary = |host: &mut Host, id: &str| {
        let list = host.call("workspace.list", json!({})).unwrap();
        serde_json::from_value(list["artifacts"].as_array().unwrap().iter().find(|a| a["id"] == id).unwrap().clone())
            .unwrap()
    };
    w.app.invoke_ui("nav.toggle_ribbon", json!({}));
    w.app.activate(summary(&mut host, &other));
    w.settle(&mut host);
    assert!(w.app.view_ref().ribbon_open);
    w.app.activate(summary(&mut host, &id));
    w.settle(&mut host);
    assert!(!w.app.view_ref().ribbon_open);
    assert_eq!(w.app.view_ref().ribbon_tab, Tab::Insert);
}

#[test]
fn ribbon_buttons_are_off_without_an_open_work() {
    let mut host = Host::start();
    let id = host.create("slides", "Ribbon");
    let mut w = Window::open(&mut host, &id);
    w.draw(&mut host, 1.0);
    // The editor with no work open: no ribbon to show.
    w.app.active = None;
    w.draw(&mut host, 1.0);
    let before = w.app.view_ref().ribbon_open;
    let toggle = text_position(&w, &["리본", "Ribbon"], 0., theme::TOP_BAR_HEIGHT);
    w.click(&mut host, 1.0, toggle, false);
    w.draw(&mut host, 1.0);
    assert_eq!(w.app.view_ref().ribbon_open, before);
    assert!(w.app.invoke("nav.toggle_ribbon", json!({})).is_err());
    assert!(w.app.invoke("nav.ribbon_tab", json!({"tab": "insert"})).is_err());
    assert_eq!(w.app.view_ref().ribbon_open, before);
    assert!(!w.app.command_enabled_for_current_kind("nav.toggle_ribbon"));
}

#[test]
fn workbook_insert_tab_adds_a_real_sheet_and_ctrl_f1_restores_the_ribbon() {
    let mut host = Host::start();
    let id = host.create("xlsx", "Workbook");
    let mut w = Window::open(&mut host, &id);
    w.draw(&mut host, 1.0);
    ribbon_click(&mut w, &mut host, &["삽입", "Insert"]);
    ribbon_click(&mut w, &mut host, &["시트 추가", "Add sheet"]);
    assert!(matches!(host.artifact(&id).body, ArtifactBody::Workbook(sheets) if sheets.len()==2));
    for expected in [false, true] {
        let mut raw = super::super::test_support::screen(1.0, 800., 600.);
        let modifiers = egui::Modifiers { ctrl: true, command: true, ..Default::default() };
        raw.modifiers = modifiers;
        raw.events.push(egui::Event::Key {
            key: egui::Key::F1,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        });
        raw.events.push(egui::Event::Key {
            key: egui::Key::F1,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers,
        });
        let _ = w.ctx.run(raw, |ctx| {
            w.app.handle_shortcuts(ctx);
            w.app.draw_frame(ctx);
        });
        assert_eq!(w.app.view_ref().ribbon_open, expected);
    }
}

#[test]
fn ribbon_font_size_parsing_and_palette_tints() {
    use super::widgets::{palette_tint, parse_font_size};
    assert_eq!(parse_font_size("10.5"), Some(10.5));
    assert_eq!(parse_font_size("11pt"), Some(11.0));
    for invalid in ["invalid", "0", "-2", "NaN", "inf", "410"] { assert_eq!(parse_font_size(invalid), None); }
    let base = egui::Color32::from_rgb(100, 150, 200);
    assert_eq!(palette_tint(base, 0.0), base);
    assert_eq!(palette_tint(base, 0.5), egui::Color32::from_rgb(178, 203, 228));
    assert_eq!(palette_tint(base, -0.5), egui::Color32::from_rgb(50, 75, 100));
    assert_eq!(palette_tint(base, 1.0), egui::Color32::WHITE);
}

#[test]
fn ribbon_group_width_follows_its_children_and_label() {
    let ctx = Context::default();
    theme::install(&ctx);
    let mut widths = Vec::new();
    let _ = ctx.run(super::super::test_support::screen(1.0, 800.0, 300.0), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            for child_width in [40.0, 140.0] {
                let group = widgets::RibbonGroup { label: "Group" }.show(ui, |ui| {
                    ui.allocate_exact_size(egui::vec2(child_width, 21.0), egui::Sense::hover());
                });
                widths.push(group.response.rect.width());
            }
        });
    });
    assert!(widths[0] >= 40.0 && widths[1] >= 140.0);
    assert!((widths[1] - widths[0] - 100.0).abs() < 1.0);
}

#[test]
fn workbook_home_controls_and_labels_fit_the_ribbon_at_1280_by_800() {
    let mut host = Host::start();
    let id = host.create("xlsx", "Workbook ribbon");
    let mut window = Window::open(&mut host, &id);
    window.draw(&mut host, 1.0);
    crate::ui_record::begin();
    window.frame(&mut host, 1.0, Vec::new());
    let controls = crate::ui_record::finish();
    assert!(controls.iter().any(|control| control.label == crate::i18n::tr("붙여넣기") && !control.enabled));
    let ribbon = egui::panel::PanelState::load(&window.ctx, Id::new("editor-ribbon")).unwrap().rect;
    let groups = window.ctx.data(|data| data.get_temp::<Vec<(Rect, Rect)>>(Id::new("workbook-ribbon-groups-test"))).unwrap();
    assert!((3..=6).contains(&groups.len()), "groups should collapse when needed");
    for (body, label) in &groups {
        assert!(ribbon.contains_rect(*body) && ribbon.contains_rect(*label), "group outside ribbon: {body:?} {label:?} {ribbon:?}");
        assert!(label.top() >= body.bottom() && (label.center().x - body.center().x).abs() < 1.0, "label must be centered below its group: {body:?} {label:?}");
    }
    for name in ["굵게", "기울임", "밑줄", "취소선", "왼쪽 맞춤", "가운데 맞춤", "오른쪽 맞춤"] {
        assert!(controls.iter().any(|control| control.label == crate::i18n::tr(name)), "missing {name}");
    }
    let top = groups[0].0.top();
    let ribbon_controls: Vec<_> = controls.iter().filter(|control| control.rect.center().y >= top && control.rect.center().y < ribbon.bottom()).collect();
    assert!(!ribbon_controls.is_empty());
    for control in ribbon_controls {
        assert!(ribbon.contains_rect(control.rect) && control.visible, "control clipped: {control:?}");
        assert!(groups.iter().any(|(body, _)| body.contains_rect(control.rect)), "control outside group body: {control:?}");
    }
    window.step(&mut host, "workbook.copy", json!({})).unwrap();
    crate::ui_record::begin();
    window.frame(&mut host, 1.0, Vec::new());
    let controls = crate::ui_record::finish();
    assert!(controls.iter().any(|control| control.label == crate::i18n::tr("붙여넣기") && control.enabled));
}

#[test]
fn ribbon_split_button_reports_main_and_menu_clicks() {
    use widgets::SplitAction;
    let ctx = Context::default();
    let action = std::cell::Cell::new(None);
    let origin = std::cell::Cell::new(Pos2::ZERO);
    let main_width = std::cell::Cell::new(0.0);
    let mut draw = |ctx: &Context| {
        egui::CentralPanel::default().show(ctx, |ui| {
            origin.set(ui.cursor().min);
            main_width.set(ui.fonts_mut(|f| f.layout_no_wrap("Main".to_owned(), theme::font(theme::Type::Body), egui::Color32::WHITE).size().x) + 27.0);
            action.set(widgets::split_button(ui, "open", "Main", false, &["First choice", "Second choice"]));
        });
    };
    let screen = || super::super::test_support::screen(1.0, 500.0, 300.0);
    let click = |pos| {
        let mut input = screen();
        input.events = vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE }, egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE }];
        input
    };
    theme::install(&ctx);
    let _ = ctx.run(screen(), &mut draw);
    let main_at = origin.get() + egui::vec2(5.0, 10.0);
    let arrow_at = origin.get() + egui::vec2(main_width.get() + 7.0, 10.0);
    let _ = ctx.run(click(main_at), &mut draw);
    assert_eq!(action.get(), Some(SplitAction::Main));
    let _ = ctx.run(click(arrow_at), &mut draw);
    assert_eq!(action.get(), None);
    // The popup opened by the arrow is laid out on the next frame.
    let output = ctx.run(screen(), &mut draw);
    fn find_text(shapes: &[egui::epaint::ClippedShape], text: &str) -> Option<Pos2> {
        fn find(shape: &Shape, text: &str) -> Option<Pos2> {
            match shape {
                Shape::Text(t) if t.galley.text() == text => Some(t.pos + t.galley.size() * 0.5),
                Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, text)),
                _ => None,
            }
        }
        shapes.iter().find_map(|s| find(&s.shape, text))
    }
    let at = find_text(&output.shapes, "Second choice").expect("menu item");
    let _ = ctx.run(click(at), &mut draw);
    assert_eq!(action.get(), Some(SplitAction::Menu(1)));
}

#[test]
fn the_font_box_shows_the_package_body_font_until_a_theme_edit_sets_one() {
    let deck = designllm_contracts::SlideDocument {
        pages: Vec::new(),
        styles: Default::default(),
        theme: None,
        base_fonts: Some(designllm_contracts::ThemeFonts { minor_latin: "맑은 고딕".into(), ..Default::default() }),
        base_layouts: Vec::new(),
        page_layouts: Default::default(),
    };
    let mut artifact = designllm_contracts::Artifact::new(
        designllm_contracts::ArtifactKind::Slides,
        "덱",
        "engine",
        designllm_contracts::ArtifactBody::Slides(deck),
    );
    assert_eq!(super::slides::theme_body_font(Some(&artifact)), "맑은 고딕");
    if let designllm_contracts::ArtifactBody::Slides(document) = &mut artifact.body {
        document.theme = Some(designllm_contracts::ThemePatch { minor_latin: Some("Noto Sans".into()), ..Default::default() });
    }
    assert_eq!(super::slides::theme_body_font(Some(&artifact)), "Noto Sans");
}

#[test]
fn the_layout_command_sends_one_set_page_layout_and_refuses_a_layout_the_deck_lacks() {
    let mut host = Host::start();
    let deck = host.create("slides", "레이아웃");
    let part = match &host.artifact(&deck).body {
        designllm_contracts::ArtifactBody::Slides(document) => document.base_layouts.first().expect("the deck lists its layout").part.clone(),
        _ => panic!("a slides deck"),
    };
    let mut window = Window::open(&mut host, &deck);
    window.step(&mut host, "slide.set_layout", json!({ "layout": part })).expect("the layout is sent");
    let ops: Vec<String> = window
        .calls
        .iter()
        .filter(|(method, _, _)| method == "changes.apply")
        .flat_map(|(_, params, _)| {
            params["operations"].as_array().expect("operations").iter().map(|op| op["op"].as_str().unwrap_or_default().to_owned()).collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(ops, ["set_page_layout"], "one change with one SetPageLayout");
    let after_set = host.artifact(&deck).revision;
    assert!(window.step(&mut host, "slide.set_layout", json!({ "layout": "ppt/slideLayouts/slideLayout999.xml" })).is_err(), "a layout the deck lacks is refused");
    drop(window);
    assert_eq!(host.artifact(&deck).revision, after_set, "the refused layout changed nothing");
}

#[test]
fn slides_home_controls_are_registered_and_enabled_on_a_deck() {
    let mut host = Host::start();
    let deck = host.create("slides", "Ribbon controls");
    let mut window = Window::open(&mut host, &deck);
    window.app.screen = crate::app::Screen::Editor;
    window.draw(&mut host, 1.0);
    for id in slides::SLIDES_HOME_COMMANDS {
        assert!(crate::commands::find(id).is_some(), "{id} is in the command registry");
        assert!(window.app.command_enabled_for_current_kind(id), "{id} is enabled on a deck, so its control is not a dead button");
    }
}

#[test]
fn slides_home_tab_shows_english_labels_and_no_korean() {
    let mut host = Host::start();
    let deck = host.create("slides", "English ribbon");
    let mut window = Window::open(&mut host, &deck);
    window.app.screen = crate::app::Screen::Editor;
    window.app.set_language(crate::i18n::Language::English);
    for _ in 0..3 {
        window.draw(&mut host, 1.0);
    }
    let output = egui::FullOutput { shapes: window.shapes.clone(), ..Default::default() };
    let texts = drawn_text(&output);
    for label in ["Clipboard", "Slide", "Font", "Paragraph", "Drawing", "Editing"] {
        assert!(texts.iter().any(|text| text == label), "missing {label} in {texts:?}");
    }
    let korean: Vec<&String> = texts.iter().filter(|text| crate::i18n::has_hangul(text.as_str())).collect();
    assert!(korean.is_empty(), "Korean in the English Home tab: {korean:?}");
}

#[test]
fn slides_home_controls_stay_inside_the_ribbon_in_english() {
    let mut host = Host::start();
    let deck = host.create("slides", "English ribbon fit");
    let mut window = Window::open(&mut host, &deck);
    window.app.screen = crate::app::Screen::Editor;
    window.app.set_language(crate::i18n::Language::English);
    for _ in 0..3 {
        window.draw(&mut host, 1.0);
    }
    crate::ui_record::begin();
    window.frame(&mut host, 1.0, Vec::new());
    let controls = crate::ui_record::finish();
    let ribbon = egui::panel::PanelState::load(&window.ctx, Id::new("editor-ribbon")).unwrap().rect;
    assert!(!controls.is_empty(), "the Home tab records its controls");
    for control in controls.iter().filter(|control| control.rect.center().y >= ribbon.top() && control.rect.center().y < ribbon.bottom()) {
        assert!(ribbon.contains_rect(control.rect) && control.visible, "control clipped: {control:?}");
    }
}

#[test]
fn the_cell_commands_are_enabled_in_the_first_frame_after_a_sheet_rename() {
    // Controls that need the cells on each tab the rule changed: the Home clipboard, font and alignment groups, then one
    // control on each other tab. Each tab starts from its own rename, because the grid clears its confirmation on the first frame.
    for (tab, names) in [
        (Tab::Home, vec!["잘라내기", "굵게", "왼쪽 맞춤"]),
        (Tab::Data, vec!["데이터 유효성 검사…"]),
        (Tab::Formulas, vec!["함수 삽입..."]),
        (Tab::Review, vec!["시트 보호…"]),
    ] {
        let mut host = Host::start();
        let id = host.create("xlsx", "시트");
        let mut window = Window::open(&mut host, &id);
        window.draw(&mut host, 1.0);
        window.app.workbook_grids.get_mut(&id).expect("the workbook has a grid").destination_for_test((2, 2), (2, 2));
        window.step(&mut host, "workbook.rename_sheet", json!({"name": "이름"})).expect("the sheet is renamed");
        // Through the nav command, as a click does: the schema must accept every tab id, the review tab included.
        window.step(&mut host, "nav.ribbon_tab", json!({"tab": tab.id()})).expect("the tab opens");
        // The first frame after the rename: the ribbon is drawn before the grid, and the grid has not drawn the renamed sheet yet.
        crate::ui_record::begin();
        window.frame(&mut host, 1.0, Vec::new());
        let controls = crate::ui_record::finish();
        for name in names {
            let control = controls.iter().find(|control| control.label == crate::i18n::tr(name)).unwrap_or_else(|| panic!("{name} is drawn on {tab:?}"));
            assert!(control.enabled, "{name} on {tab:?} is enabled right after the rename, before the grid draws it");
        }
    }
}

/// Every ribbon tab. `Tab::id` matches each variant, so a new variant is listed here by hand when it is added.
const EVERY_TAB: [Tab; 13] = [Tab::Home, Tab::Insert, Tab::Design, Tab::PageLayout, Tab::References, Tab::Formulas, Tab::Data, Tab::Review, Tab::View, Tab::WordTable, Tab::TableDesign, Tab::PivotAnalyze, Tab::PivotDesign];

#[test]
fn every_ribbon_tab_id_is_in_the_nav_ribbon_tab_schema() {
    let spec = crate::commands::find("nav.ribbon_tab").expect("nav.ribbon_tab is registered");
    let schema: serde_json::Value = serde_json::from_str(spec.args).expect("the schema is JSON");
    let listed: Vec<&str> = schema["properties"]["tab"]["enum"].as_array().expect("the tab enum").iter().filter_map(|id| id.as_str()).collect();
    for tab in EVERY_TAB {
        assert!(listed.contains(&tab.id()), "the schema refuses the ribbon tab {}: it lists {listed:?}", tab.id());
    }
    assert_eq!(listed.len(), EVERY_TAB.len(), "the schema lists something that is not a ribbon tab: {listed:?}");
}

#[test]
fn the_pivot_tabs_are_on_only_while_the_active_cell_is_in_a_pivot_table() {
    let mut host = Host::start();
    let id = host.create("xlsx", "Pivot tabs");
    let ops = [("A1", "지역"), ("B1", "매출"), ("A2", "서울"), ("B2", "10")]
        .into_iter()
        .map(|(cell, text)| designllm_contracts::Operation::SetText { node_id: format!("1!{cell}"), text: text.into() })
        .collect();
    host.apply(&id, ops, [designllm_contracts::Intent::Content].into()).unwrap();
    let values = vec![designllm_contracts::WorkbookPivotValue {
        field: "매출".into(),
        function: designllm_contracts::WorkbookPivotFunction::Sum,
        name: None,
        number_format: None,
        show_as: designllm_contracts::WorkbookPivotShowAs::None,
    }];
    let spec = designllm_contracts::WorkbookPivotSpec { rows: vec!["지역".into()], values, ..Default::default() };
    let edit = designllm_contracts::OfficeEdit::PivotCreate {
        source: designllm_contracts::WorkbookPivotSource { sheet: 0, range: "A1:B2".into() },
        cell: "D2".into(),
        name: Some("Sales".into()),
        spec,
        new_sheet: false,
    };
    let op = designllm_contracts::Operation::EditOfficeObject { object_id: "1".into(), edit };
    let intents = op.intents();
    host.apply(&id, vec![op], intents).unwrap();
    let mut window = Window::open(&mut host, &id);
    window.draw(&mut host, 1.0);
    // Cells are one-based (row, column): D2 is inside the table, A1 is not.
    window.app.workbook_grids.get_mut(&id).expect("the workbook has a grid").destination_for_test((2, 4), (2, 4));
    window.draw(&mut host, 1.0);
    assert!(window.app.in_pivot_table(), "D2 is in the table");
    window.step(&mut host, "nav.ribbon_tab", json!({"tab": "pivot_design"})).expect("the nav command accepts the pivot design tab");
    assert_eq!(window.app.view_ref().ribbon_tab, Tab::PivotDesign);
    window.app.workbook_grids.get_mut(&id).expect("the workbook has a grid").destination_for_test((1, 1), (1, 1));
    window.draw(&mut host, 1.0);
    assert!(!window.app.in_pivot_table(), "A1 is outside the table");
}

#[test]
fn the_review_tab_opens_from_the_nav_command_and_from_its_ribbon_button() {
    let mut host = Host::start();
    let id = host.create("xlsx", "Review tab");
    let mut window = Window::open(&mut host, &id);
    window.draw(&mut host, 1.0);
    window.step(&mut host, "nav.ribbon_tab", json!({"tab": "review"})).expect("the nav command accepts the review tab");
    assert_eq!(window.app.view_ref().ribbon_tab, Tab::Review, "nav.ribbon_tab opens the review tab");
    window.step(&mut host, "nav.ribbon_tab", json!({"tab": "home"})).expect("the home tab opens");
    ribbon_click(&mut window, &mut host, &["검토", "Review"]);
    assert_eq!(window.app.view_ref().ribbon_tab, Tab::Review, "the 검토 button opens the review tab");
}
