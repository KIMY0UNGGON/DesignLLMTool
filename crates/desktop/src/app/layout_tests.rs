use eframe::egui::{
    CentralPanel, Context, Frame, Margin, Pos2, RawInput, Rect, Sense, SidePanel, Vec2, ViewportId,
};

use super::chrome::{dock_tab_row, DockTab};

fn raw_input(scale: f32) -> RawInput {
    let mut input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(800.0, 560.0))),
        ..Default::default()
    };
    input
        .viewports
        .get_mut(&ViewportId::ROOT)
        .expect("root viewport exists")
        .native_pixels_per_point = Some(scale);
    input
}

#[test]
fn narrow_workbench_keeps_preview_area_at_common_dpi_scales() {
    for scale in [1.0, 1.5, 2.0] {
        let ctx = Context::default();
        crate::theme::install(&ctx);
        let mut left = Rect::NOTHING;
        let mut right = Rect::NOTHING;
        let mut preview = Rect::NOTHING;
        let mut center = Rect::NOTHING;
        let mut tabs_row = Rect::NOTHING;

        let output = ctx.run(raw_input(scale), |ctx| {
            let left_panel = SidePanel::left("test-work-list")
                .resizable(true)
                .default_width(230.0)
                .min_width(180.0)
                .max_width(330.0)
                .frame(Frame::new().inner_margin(Margin::same(14)))
                .show(ctx, |ui| {
                    ui.allocate_space(Vec2::new(150.0, 300.0));
                });
            left = left_panel.response.rect;
            let right_panel = SidePanel::right("test-properties")
                .resizable(true)
                .default_width(310.0)
                .min_width(230.0)
                .max_width(420.0)
                .frame(Frame::new().inner_margin(Margin::same(14)))
                .show(ctx, |ui| {
                    // The dock's tab row, drawn by the product code: it must fit the column at every width and scale.
                    let palette = crate::theme::palette(ui.ctx());
                    let tabs = [
                        DockTab { label: "속성", on: true, dot: None, badge: 0 },
                        DockTab { label: "작업 기록", on: false, dot: None, badge: 3 },
                    ];
                    tabs_row = dock_tab_row(ui, &palette, &tabs).0;
                    ui.allocate_space(Vec2::new(150.0, 300.0));
                });
            right = right_panel.response.rect;
            CentralPanel::default()
                .frame(Frame::new().inner_margin(16.0))
                .show(ctx, |ui| {
                    center = ui.max_rect();
                    preview = ui
                        .allocate_exact_size(Vec2::new(160.0, 120.0), Sense::hover())
                        .0;
                });
        });

        assert!((output.pixels_per_point - scale).abs() < 0.001);
        assert!(left.left() >= 0.0 && left.right() < right.left());
        assert!(right.right() <= 800.0);
        assert!(preview.width() >= 160.0 && preview.height() >= 120.0);
        assert!(preview.left() >= left.right() && preview.right() <= right.left());
        assert!(preview.top() >= 0.0 && preview.bottom() <= 560.0);
        // The dock's tab row is the column's top strip: the sidebar's row height, inside the column.
        assert_eq!(tabs_row.height(), crate::theme::SIDEBAR_TABS_HEIGHT);
        assert!(tabs_row.left() >= right.left() && tabs_row.right() <= right.right());
        assert!(tabs_row.top() >= right.top() && tabs_row.bottom() <= right.bottom());
    }
}

#[test]
fn the_right_dock_holds_the_properties_and_the_activity_feed_as_tabs_of_one_column() {
    use super::board::RightTab;
    use super::test_support::{drawn_text, screen, Harness};
    let mut h = Harness::new();
    crate::theme::install(&h.ctx);
    h.open_document("canvas", 1);
    assert_eq!(h.app.right_dock_tabs(true), vec![RightTab::Properties]);
    h.app.live.enabled = true;
    assert_eq!(h.app.right_dock_tabs(true), vec![RightTab::Properties, RightTab::Activity]);
    let out = h.ctx.run(screen(1.0, 960.0, 600.0), |ctx| {
        h.app.draw_frame(ctx);
    });
    let shown = drawn_text(&out);
    assert!(shown.iter().any(|s| s == "속성") && shown.iter().any(|s| s == "작업 기록"), "{shown:?}");
    // One column: a single right panel, which reports the tab shown.
    let panels: Vec<_> = h.app.ui_state().panels.into_iter().filter(|panel| panel.id == "properties").collect();
    assert_eq!(panels.len(), 1);
    assert_eq!(panels[0].tab.as_deref(), Some("properties"));
    // Without 작업 과정 보기 the feed has no tab: the properties are the column's only tab.
    h.app.live.enabled = false;
    assert_eq!(h.app.right_dock_tabs(true), vec![RightTab::Properties]);
    let out = h.ctx.run(screen(1.0, 960.0, 600.0), |ctx| {
        h.app.draw_frame(ctx);
    });
    let shown = drawn_text(&out);
    assert!(shown.iter().any(|s| s == "속성"), "{shown:?}");
    assert!(!shown.iter().any(|s| s == "작업 기록"), "{shown:?}");
}

#[test]
fn a_workbook_has_no_properties_tab_and_no_column_without_the_feed() {
    use super::board::RightTab;
    use super::test_support::Harness;
    let mut h = Harness::new();
    h.open_document("xlsx", 1);
    assert!(h.app.right_dock_tabs(true).is_empty());
    h.app.live.enabled = true;
    assert_eq!(h.app.right_dock_tabs(true), vec![RightTab::Activity]);
    assert_eq!(h.app.shown_right_tab(true), Some(RightTab::Activity));
}

#[test]
fn the_dock_tab_picked_for_a_kind_comes_back_when_a_document_of_that_kind_opens() {
    use super::board::RightTab;
    use super::test_support::{screen, Harness};
    let root = std::env::temp_dir().join(designllm_contracts::new_id());
    let path = super::settings::settings_path(&root);
    let mut h = Harness::new();
    crate::theme::install(&h.ctx);
    h.app.settings_path = Some(path.clone());
    h.open_document("canvas", 1);
    h.app.live.enabled = true;
    h.app.invoke("view.right_tab", serde_json::json!({"tab":"activity"})).unwrap();
    assert_eq!(h.app.dock_tabs.get("right.canvas").map(String::as_str), Some("activity"));
    assert_eq!(super::settings::load(&path).dock_tabs.get("right.canvas").map(String::as_str), Some("activity"));
    // The document reopens: its view starts over and its artifact is loaded again, so its first frame takes the kind's
    // remembered tab.
    h.app.editor_views.clear();
    let active_id = h.app.active.as_ref().expect("the document is open").id.clone();
    let mut artifact = designllm_contracts::Artifact::new(
        designllm_contracts::ArtifactKind::Canvas,
        "문서",
        "engine",
        designllm_contracts::ArtifactBody::Canvas(designllm_contracts::CanvasDocument {
            pages: vec![designllm_contracts::Page::new("p", designllm_contracts::Size::slide())],
            ..Default::default()
        }),
    );
    artifact.id = active_id;
    h.app.artifact = Some(artifact);
    let _ = h.ctx.run(screen(1.0, 960.0, 600.0), |ctx| {
        h.app.draw_frame(ctx);
    });
    assert_eq!(h.app.view_ref().right_tab, RightTab::Activity);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn the_dock_tab_commands_pick_what_the_clicks_pick_and_refuse_what_the_dock_lacks() {
    use super::board::{LeftTab, RightTab};
    use super::test_support::Harness;
    let mut h = Harness::new();
    h.open_document("canvas", 1);
    // The activity tab exists only while 작업 과정 보기 is on.
    assert!(h.app.invoke("view.right_tab", serde_json::json!({"tab":"activity"})).is_err());
    h.app.live.enabled = true;
    h.app.invoke("view.right_tab", serde_json::json!({"tab":"activity"})).unwrap();
    assert_eq!(h.app.view_ref().right_tab, RightTab::Activity);
    h.app.invoke("view.right_tab", serde_json::json!({"tab":"properties"})).unwrap();
    assert_eq!(h.app.view_ref().right_tab, RightTab::Properties);
    h.app.invoke("view.left_tab", serde_json::json!({"tab":"ai"})).unwrap();
    assert_eq!(h.app.view_ref().left_tab, LeftTab::Ai);
    assert!(h.app.invoke("view.left_tab", serde_json::json!({"tab":"outline"})).is_err(), "not a left tab");
    // A pick is kept for the kind, as a click keeps it.
    assert_eq!(h.app.dock_tabs.get("left.canvas").map(String::as_str), Some("ai"));
}
