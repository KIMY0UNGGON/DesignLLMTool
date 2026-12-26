use super::test_support::{Harness, Host, Window, screen};
use crate::{theme, widgets};
use eframe::egui::{self, accesskit::{Action, ActionRequest, Node, NodeId, Role, Toggled, TreeUpdate}};

fn frame(ctx: &egui::Context, click: Option<NodeId>, draw: impl FnMut(&egui::Context)) -> TreeUpdate {
    ctx.enable_accesskit();
    let mut input = screen(1.0, 1280.0, 800.0);
    if let Some(target) = click {
        input.events.push(egui::Event::AccessKitActionRequest(ActionRequest { action: Action::Click, target, data: None }));
    }
    let update = ctx.run(input, draw).platform_output.accesskit_update.expect("AccessKit tree");
    assert!(update.nodes.iter().any(|(id, _)| *id == update.focus), "missing focus {:?}", update.focus);
    update
}

#[test]
fn closing_a_dialog_can_restore_focus_before_the_widget_is_redrawn() {
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let id = egui::Id::new("return-focus");
    let missing = frame(&ctx, None, |ctx| ctx.memory_mut(|m| m.request_focus(id)));
    assert_eq!(missing.focus, missing.tree.unwrap().root);
    let restored = frame(&ctx, None, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let response = ui.interact(ui.max_rect(), id, egui::Sense::click());
            widgets::button_info(&response, "표");
        });
    });
    assert_eq!(restored.focus, find(&restored, Role::Button, "표").0);
}

fn find<'a>(tree: &'a TreeUpdate, role: Role, name: &str) -> &'a (NodeId, Node) {
    tree.nodes.iter().find(|(_, n)| n.role() == role && n.label() == Some(name)).unwrap_or_else(|| {
        panic!("missing {role:?} {name}: {:?}", tree.nodes.iter().filter_map(|(_, n)| n.label().map(|s| (n.role(), s))).collect::<Vec<_>>())
    })
}

fn actionable(node: &Node) {
    assert!(!node.is_disabled() && node.supports_action(Action::Focus) && node.supports_action(Action::Click), "{node:?}");
    assert!(node.bounds().is_some());
}

#[test]
fn home_tiles_and_tabs_accept_accesskit_actions() {
    let mut h = Harness::new();
    theme::install(&h.ctx);
    let mut draw = |click| frame(&h.ctx, click, |ctx| h.app.draw_home(ctx));
    let tree = draw(None);
    for &(_, label, _) in super::home::TILES {
        let tile = &find(&tree, Role::Button, label).1;
        actionable(tile);
        assert_eq!(tile.toggled(), Some((label == "빈 화면").into()));
    }
    actionable(&find(&tree, Role::Button, "만들기").1);
    assert_eq!(find(&tree, Role::Tab, "프로젝트").1.is_selected(), Some(true));
    draw(Some(find(&tree, Role::Button, "문서").0));
    let tree = draw(None);
    assert_eq!(find(&tree, Role::Button, "문서").1.toggled(), Some(Toggled::True));
    actionable(&find(&tree, Role::Button, "한글 (HWPX)").1);
    draw(Some(find(&tree, Role::Tab, "템플릿").0));
    assert_eq!(find(&draw(None), Role::Tab, "템플릿").1.is_selected(), Some(true));
}

#[test]
fn home_theme_items_expose_both_toggle_states() {
    let mut h = Harness::new();
    theme::install(&h.ctx);
    let mut draw = |click| frame(&h.ctx, click, |ctx| h.app.draw_home(ctx));
    let workspace = find(&draw(None), Role::Button, "작업공간").0;
    draw(Some(workspace));
    let menu = draw(None);
    for label in ["시스템", "밝게", "어둡게"] {
        assert_eq!(find(&menu, Role::MenuItem, label).1.toggled(), Some((label == "밝게").into()));
    }
}

#[test]
fn editor_ribbons_expose_only_their_tabs_and_select_view() {
    let mut host = Host::start();
    for kind in ["docx", "hwpx", "hwp", "slides", "canvas", "web_code"] {
        let id = host.create(kind, "AccessKit");
        let mut w = Window::open(&mut host, &id);
        w.draw(&mut host, 1.0);
        let mut draw = |click| frame(&w.ctx, click, |ctx| { w.app.draw_frame(ctx); });
        let tree = draw(None);
        actionable(&find(&tree, Role::Button, "리본").1);
        find(&tree, Role::TabList, "리본");
        assert_eq!(find(&tree, Role::Tab, "홈").1.is_selected(), Some(true));
        let insert = if matches!(kind, "hwp" | "hwpx") { "입력" } else { "삽입" };
        assert_eq!(tree.nodes.iter().any(|(_, n)| n.role() == Role::Tab && n.label() == Some(insert)), kind != "web_code", "{kind}");
        let (view, node) = find(&tree, Role::Tab, "보기");
        actionable(node);
        assert_eq!(node.is_selected(), Some(false));
        if kind == "docx" {
            let cut = &find(&tree, Role::Button, "잘라내기").1;
            assert!(cut.is_disabled() && !cut.supports_action(Action::Click));
            assert!(cut.description().unwrap().contains("선택"));
            actionable(&find(&tree, Role::Button, "붙여넣기 메뉴").1);
        }
        draw(Some(*view));
        let tree = draw(None);
        assert_eq!(find(&tree, Role::Tab, "보기").1.is_selected(), Some(true), "{kind}");
        assert_eq!(find(&tree, Role::Tab, "홈").1.is_selected(), Some(false));
    }
}

#[test]
fn editor_fields_have_names_and_disabled_controls_offer_no_focus() {
    let mut host = Host::start();
    for kind in ["docx", "hwpx", "hwp", "slides", "canvas", "web_code"] {
        let id = host.create(kind, "AccessKit");
        let mut w = Window::open(&mut host, &id);
        w.ctx.enable_accesskit();
        for (width, height) in [(1280.0, 800.0), (800.0, 560.0)] {
            w.width = width;
            w.draw(&mut host, 1.0);
            let tree = w.ctx.run(screen(1.0, width, height), |ctx| { w.app.draw_frame(ctx); }).platform_output.accesskit_update.unwrap();
            for (_, node) in &tree.nodes {
                if matches!(node.role(), Role::TextInput | Role::MultilineTextInput | Role::ComboBox) {
                    assert!(node.label().is_some_and(|s| !s.trim().is_empty()), "{kind} {width}: {node:?}");
                }
                if node.is_disabled() {
                    assert!(!node.supports_action(Action::Focus), "{kind} {width}: {node:?}");
                }
            }
            if kind == "web_code" && width == 800.0 {
                find(&tree, Role::ComboBox, "미리보기");
            }
        }
    }
}

#[test]
fn escape_from_find_closes_search_without_clearing_the_selection() {
    let mut host = Host::start();
    let id = super::link_flow_tests::canvas_with_three_boxes(&mut host, [0, 1_000_000, 3_000_000]);
    let mut w = Window::open(&mut host, &id);
    w.ctx.enable_accesskit();
    w.step(&mut host, "layer.find", serde_json::json!({"text":"가"})).unwrap();
    w.step(&mut host, "layer.find.next", serde_json::json!({})).unwrap();
    w.draw(&mut host, 1.0);
    let selected = w.app.selected_nodes.clone();
    assert_eq!(selected.len(), 1);
    w.update(&mut host, vec![egui::Event::Key {
        key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE,
    }], egui::Modifiers::NONE);
    assert!(!w.app.layer_find_open && w.app.layer_find_query.is_empty());
    assert_eq!(w.app.selected_nodes, selected);
}

#[test]
fn dialog_exposes_choices_and_distinct_segment_ids() {
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let mut checked = true;
    let mut draw = |click| frame(&ctx, click, |ctx| {
        let p = theme::palette(ctx);
        widgets::dialog(ctx, &p, egui::Id::new("modal"), "설정", widgets::DialogPlace::Modal, |ui| {
            widgets::checkbox(ui, &p, &mut checked, "자동 저장");
            widgets::segmented(ui, &p, &["가", "나"], 0);
            widgets::segmented(ui, &p, &["다", "라"], 1);
            widgets::dialog_button(ui, &p, "적용", widgets::DialogButton::Primary, false);
            widgets::dialog_button(ui, &p, "취소", widgets::DialogButton::Plain, true);
        });
    });
    draw(None);
    let tree = draw(None);
    assert!(find(&tree, Role::Dialog, "설정").1.is_modal());
    actionable(&find(&tree, Role::Button, "취소").1);
    let apply = &find(&tree, Role::Button, "적용").1;
    assert!(apply.is_disabled() && apply.description().is_some() && !apply.supports_action(Action::Focus));
    for (name, selected) in [("가", true), ("나", false), ("다", false), ("라", true)] {
        let radio = &find(&tree, Role::RadioButton, name).1;
        actionable(radio);
        assert_eq!(radio.toggled(), Some(selected.into()));
    }
    let (id, toggle) = find(&tree, Role::CheckBox, "자동 저장");
    assert_eq!(toggle.toggled(), Some(Toggled::True));
    assert_eq!(find(&draw(Some(*id)), Role::CheckBox, "자동 저장").1.toggled(), Some(Toggled::False));
}

#[test]
fn inspector_names_diagnostics_and_explains_disabled_waiver() {
    let mut host = Host::start();
    let id = host.create("canvas", "AccessKit");
    let mut w = Window::open(&mut host, &id);
    w.app.lint_warnings = vec![designllm_contracts::Diagnostic {
        code: "PAGE_EMPTY".into(), node_id: Some("page-1".into()), message: "빈 페이지".into(), blocking: false, params: Default::default(),
    }];
    w.ctx.style_mut(|s| s.animation_time = 0.0);
    let mut draw = |click| frame(&w.ctx, click, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| w.app.design_theme_section(ui, &theme::palette(ctx), &mut true));
    });
    let tree = draw(None);
    actionable(&find(&tree, Role::Button, "찾기").1);
    find(&tree, Role::TextInput, "검색");
    draw(Some(find(&tree, Role::Button, "디자인 도우미").0));
    let tree = draw(None);
    actionable(&find(&tree, Role::CheckBox, "어두운 배경").1);
    let (id, row) = tree.nodes.iter().find(|(_, n)| n.role() == Role::Button && n.label().is_some_and(|s| s.contains(" · "))).expect("target and warning");
    actionable(row);
    draw(Some(*id));
    let tree = draw(None);
    let apply = &find(&tree, Role::Button, "품질 예외 등록").1;
    assert!(apply.is_disabled() && !apply.supports_action(Action::Click));
    assert_eq!(apply.description(), Some("예외 사유를 입력하세요"));
}
