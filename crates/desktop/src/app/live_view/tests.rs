use super::super::board::RightTab;
use super::super::test_support::{drawn_text, screen, summary, Harness};
use super::*;
use designllm_contracts::{CanvasDocument, SlideDocument, EMU_PER_CSS_PX};

fn receipt(ops: Vec<Value>) -> Activity {
    let cs = ChangeSet::deserialize(json!({"request_id":"r1","actor":"agent","workspace_id":"w",
        "artifact_id":"a1","base_revision":1,"allowed_intents":["content","design"],"operations":ops}))
    .unwrap();
    Activity::from_call("changes.apply", "Codex", &json!(cs), &json!({"request_id":"r1", "artifact_id":"a1","revision":2}))
}

#[test]
fn global_preference_round_trips_and_environment_has_last_word() {
    let root = std::env::temp_dir().join(new_id());
    let file = root.join("DesignLLMTool/settings.json");
    assert!(!prefs::enabled_at(Some(&file), None));
    save(&file, true).unwrap();
    assert!(prefs::enabled_at(Some(&file), None));
    assert!(!prefs::enabled_at(Some(&file), Some(false)));
    std::fs::write(&file, r#"{"other":12,"live_view":true}"#).unwrap();
    save(&file, false).unwrap();
    assert!(prefs::enabled_at(Some(&file), Some(true)));
    assert!(!prefs::enabled_at(Some(&file), None));
    assert_eq!(serde_json::from_slice::<Value>(&std::fs::read(&file).unwrap()).unwrap()["other"], 12);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn canvas_and_slides_replay_intermediate_frames_even_when_final_node_is_gone() {
    // The labels use the inspector's unit for the kind (px for canvas and slides). Slide bounds are pt-based EMU here,
    // so 48 pt reads as 64 px.
    for (kind, unit, create, moved_label) in [
        (ArtifactKind::Canvas, EMU_PER_CSS_PX, "생성 · 사각형 120×40 · (48, 96) px", "이동 사각형 → (480, 96) px"),
        (ArtifactKind::Slides, EMU_PER_PT, "생성 · 사각형 160×53 · (64, 128) px", "이동 사각형 → (640, 128) px"),
    ] {
        let page = Page::new("p", Size::slide());
        let body = if kind == ArtifactKind::Canvas {
            ArtifactBody::Canvas(CanvasDocument { pages: vec![page], ..Default::default() })
        } else {
            ArtifactBody::Slides(SlideDocument { pages: vec![page], ..Default::default() })
        };
        let doc = Artifact::new(kind, "문서", "engine", body);
        let b = Bounds { x: 48 * unit, y: 96 * unit, width: 120 * unit, height: 40 * unit };
        let moved = Bounds { x: 480 * unit, ..b };
        let event = receipt(vec![
            json!({"op":"add_node","page_id":"p","parent_id":null,"node":{"kind":"rectangle","id":"box","bounds":b,"text":"첫 매출"}}),
            json!({"op":"set_geometry","node_id":"box","bounds":moved}),
            json!({"op":"set_text","node_id":"box","text":"분기 매출"}),
            json!({"op":"remove_node","node_id":"box"}),
        ]);
        let batch = Batch::new(&event, Some(&doc), Some(&doc));
        let steps = &batch.steps;
        assert_eq!(
            steps.iter().map(|s| s.action).collect::<Vec<_>>(),
            [Action::Create, Action::Move, Action::Text, Action::Delete]
        );
        assert_eq!(steps[0].label, create);
        assert_eq!(steps[0].targets[0].bounds, Some(b));
        assert_eq!(steps[1].targets[0].old, Some((0, b)));
        assert_eq!(steps[1].label, moved_label);
        assert_eq!(steps[2].targets[0].range, Some((0, 2)));
        assert_eq!(steps[3].targets[0].bounds, Some(moved));
    }
}

#[test]
fn workbook_receipts_replay_edits_moves_and_clears_in_order() {
    let doc = Artifact::new(ArtifactKind::Xlsx, "통합문서", "xlsx", ArtifactBody::Workbook(vec![]));
    let event = receipt(vec![
        json!({"op":"set_text","node_id":"2!B4","text":"10"}),
        json!({"op":"set_text","node_id":"2!B4","text":"11"}),
        json!({"op":"edit_office_object","object_id":"2","edit":{"action":"move_range","from":"B4:B6","to":"F8"}}),
        json!({"op":"edit_office_object","object_id":"2","edit":{"action":"clear_cells","range":"F8:F10","what":"contents"}}),
    ]);
    let batch = Batch::new(&event, Some(&doc), Some(&doc));
    assert_eq!(
        batch.steps.iter().map(|s| s.action).collect::<Vec<_>>(),
        [Action::Create, Action::Text, Action::Move, Action::Delete]
    );
    assert_eq!(batch.steps[2].targets[1].id, "2!B4:B6");
    assert_eq!(batch.steps[2].targets[0].id, "2!F8:F10");
    assert_eq!(batch.steps[3].targets[0].id, "2!F8:F10");
}

#[test]
fn inspecting_waits_for_the_draft_and_then_switches() {
    let mut h = Harness::new();
    h.open_document("canvas", 1);
    h.app.artifacts.push(ArtifactSummary::deserialize(summary("a2", "slides", 1)).unwrap());
    let event = Activity::from_call(
        "artifact.inspect",
        "Codex",
        &json!({"artifact_id":"a2","node_ids":["n","q","r"]}),
        &Value::Null,
    );
    h.app.live.enabled = true;
    h.app.live.ingest(Batch::new(&event, None, None));
    assert_eq!(h.app.live.feed[0].0.steps[0].label, "선택 3개");
    h.app.text_editor_focused = true;
    h.app.tick_live_view(&h.ctx);
    assert_eq!(h.app.active.as_ref().unwrap().id, "a1");
    assert_eq!(h.app.live.pending.len(), 1);
    h.app.text_editor_focused = false;
    h.app.tick_live_view(&h.ctx);
    assert_eq!(h.app.active.as_ref().unwrap().id, "a2");
}

#[test]
fn inspecting_web_code_switches_the_board_and_keeps_the_activity_in_the_feed() {
    let mut h = Harness::new();
    h.open_document("canvas", 1);
    h.app.artifacts.push(ArtifactSummary::deserialize(summary("web", "web_code", 4)).unwrap());
    let event = Activity::from_call("artifact.inspect", "Codex", &json!({"artifact_id":"web"}), &Value::Null);
    h.app.live.enabled = true;
    h.app.live.ingest(Batch::new(&event, None, None));
    h.app.tick_live_view(&h.ctx);
    assert_eq!(h.app.active.as_ref().unwrap().id, "web");
    assert_eq!(h.app.live.feed.front().unwrap().0.artifact, "web");
    h.app.web_runtime_unavailable = None;
    h.app.parent_hwnd = Some(1);
    h.app.poll_web_preview_child();
    assert!(h.sent().iter().any(|(_, method, args)| method == "web.materialize" && args["expected_revision"] == 4));
}

#[test]
fn one_commit_only_plays_once_and_two_hundred_steps_fit_three_seconds() {
    let op = json!({"op":"set_text","node_id":"t","text":"분기 매출"});
    let e = receipt(vec![op; 200]);
    let batch = Batch::new(&e, None, None);
    assert_eq!(batch.steps.len(), 200);
    assert_eq!(batch.interval() * 200, Duration::from_secs(3));
    let mut live = LiveView::default();
    let validation = Activity::from_call(
        "changes.validate",
        "Codex",
        &json!({"artifact_id":"a1"}),
        &json!({"request_id":"r1","revision":1,"changed_ids":["t"]}),
    );
    live.ingest(Batch::new(&validation, None, None));
    assert!(live.seen.is_empty() && live.pending.is_empty());
    live.ingest(batch.clone());
    live.ingest(batch);
    assert_eq!(live.pending.len(), 1);
    assert_eq!(live.feed.len(), 2);
    let open = Activity::from_call("artifact.open", "Codex", &json!({"path":"report.pptx"}), &json!({"id":"deck"}));
    assert_eq!(Batch::new(&open, None, None).steps[0].label, "열기 report.pptx");
}

fn state_with_overlay(action: Action, id: &str) -> (Harness, Instant) {
    let mut h = Harness::new();
    h.open_document("canvas", 1);
    let now = Instant::now();
    let event = receipt(vec![json!({"op":"set_text","node_id":"t","text":"new"})]);
    let batch = Arc::new(Batch::new(&event, None, None));
    h.app.live.overlays.push(Overlay {
        action, id: id.into(), page: Some(0),
        rect: Some(Bounds { x: 1, y: 2, width: 3, height: 4 }),
        old: None, label: "작업".into(), started: now, batch,
    });
    (h, now)
}

macro_rules! overlay_kind_test {
    ($name:ident, $action:expr, $id:expr, $kind:expr) => {
        #[test]
        fn $name() {
            let (h, _) = state_with_overlay($action, $id);
            let state = h.app.ui_state();
            let overlay = &state.detail["live_overlays"][0];
            assert_eq!(overlay["kind"], $kind);
            assert_eq!(overlay["ids"][0], $id);
            assert!(overlay["remaining_ms"].as_u64().unwrap() > 0);
        }
    };
}
overlay_kind_test!(published_create_overlay, Action::Create, "shape", "create");
overlay_kind_test!(published_move_overlay, Action::Move, "shape", "move");
overlay_kind_test!(published_delete_overlay, Action::Delete, "shape", "delete");
overlay_kind_test!(published_text_overlay, Action::Text, "shape", "text");
overlay_kind_test!(published_select_overlay, Action::Select, "shape", "select");
overlay_kind_test!(published_cell_overlay, Action::Text, "1!A1", "cell");
overlay_kind_test!(published_resize_overlay, Action::Resize, "shape", "resize");

#[test]
fn labels_hold_for_one_and_a_half_seconds_then_fade() {
    let (h, start) = state_with_overlay(Action::Create, "shape");
    let overlay = &h.app.live.overlays[0];
    assert_eq!(overlay.alpha(start + Duration::from_millis(1500)), 1.);
    assert!(overlay.alpha(start + Duration::from_millis(3250)) > 0.);
    assert!(h.app.live.overlay_state(start + Duration::from_millis(3500), Some("a1")).is_empty());
}

#[test]
fn a_flow_text_change_highlights_only_the_changed_glyphs_on_its_page() {
    let glyph = |x| Bounds { x, y: 42, width: 8, height: 11 };
    let page = RenderPage {
        id: "page-4".into(),
        page_index: 3,
        size: Size::a4(),
        primitives: vec![],
        node_transforms: vec![],
        node_clips: vec![],
        source_map: vec![designllm_contracts::SourceRegion {
            node_id: "run".into(),
            bounds: Bounds { width: 24, ..glyph(0) },
            logical_range: Some(TextRange { paragraph_id: "para".into(), start: 7, end: 10 }),
            grapheme_rects: vec![glyph(0), glyph(8), glyph(16)],
        }],
    };
    let target = Target { id: "para".into(), range: Some((8, 9)), ..Default::default() };
    assert_eq!(range_bounds(&page, &target), vec![(3, glyph(8))]);
    let event = receipt(vec![json!({"op":"replace_text","range":{"paragraph_id":"para","start":8,"end":9},"text":"원"})]);
    let step = replay::derive(&event, None, None).remove(0);
    assert_eq!(step.targets[0].range, target.range);
}

#[test]
fn a_figure_panel_keeps_its_real_frames_even_if_the_batch_removes_it() {
    use designllm_contracts::{Diagram, FigurePanel, PanelBody};
    let bounds = Bounds { x: 1000, y: 2000, width: 5000, height: 8000 };
    let moved = Bounds { x: 4000, ..bounds };
    let panel = FigurePanel {
        id: "p".into(),
        bounds,
        label: "매출".into(),
        style: Default::default(),
        body: PanelBody::Diagram(Diagram {
            nodes: vec![],
            edges: vec![],
            evidence_ids: Default::default(),
            node_origins: Default::default(),
        }),
    };
    let event = receipt(vec![
        json!({"op":"add_panel","index":0,"panel":panel}),
        json!({"op":"arrange_panels","bounds":{"p":moved}}),
        json!({"op":"remove_panel","panel_id":"p"}),
    ]);
    let steps = replay::derive(&event, None, None);
    assert_eq!(steps[0].targets[0].bounds, Some(bounds));
    assert_eq!(steps[1].targets[0].old, Some((0, bounds)));
    assert_eq!(steps[2].targets[0].bounds, Some(moved));
}

#[test]
fn a_size_change_is_a_resize_step_and_a_position_change_stays_a_move() {
    let doc = Artifact::new(
        ArtifactKind::Canvas,
        "문서",
        "engine",
        ArtifactBody::Canvas(CanvasDocument { pages: vec![Page::new("p", Size::slide())], ..Default::default() }),
    );
    let unit = EMU_PER_CSS_PX;
    let b = Bounds { x: 48 * unit, y: 96 * unit, width: 120 * unit, height: 40 * unit };
    let bigger = Bounds { width: 200 * unit, height: 60 * unit, ..b };
    let moved = Bounds { x: 480 * unit, ..bigger };
    let event = receipt(vec![
        json!({"op":"add_node","page_id":"p","parent_id":null,"node":{"kind":"rectangle","id":"box","bounds":b,"text":"첫 매출"}}),
        json!({"op":"set_geometry","node_id":"box","bounds":bigger}),
        json!({"op":"set_geometry","node_id":"box","bounds":moved}),
    ]);
    let batch = Batch::new(&event, Some(&doc), Some(&doc));
    assert_eq!(
        batch.steps.iter().map(|s| s.action).collect::<Vec<_>>(),
        [Action::Create, Action::Resize, Action::Move]
    );
    assert_eq!(batch.steps[1].label, "크기 변경 · 사각형 120×40 → 200×60 px");
    assert_eq!(batch.steps[1].targets[0].old, Some((0, b)));
    assert_eq!(batch.steps[2].label, "이동 사각형 → (480, 96) px");
}

#[test]
fn a_timed_overlay_is_dropped_at_its_end_and_the_last_batch_outline_stays_as_recent() {
    let (mut h, start) = state_with_overlay(Action::Create, "shape");
    let timed = h.app.live.overlays[0].clone();
    h.app.live.marked.push(timed);
    // While the label runs, its outline waits behind it: one entry, with the time left.
    let running = h.app.live.overlay_state(start + Duration::from_millis(1000), Some("a1"));
    assert_eq!(running.len(), 1);
    assert_eq!(running[0]["kind"], "create");
    assert!(running[0]["remaining_ms"].as_u64().unwrap() > 0);
    // At its end the timed label is gone; the thin outline stays as kind recent, with no remaining time.
    let after = h.app.live.overlay_state(start + Duration::from_millis(3500), Some("a1"));
    assert_eq!(after.len(), 1);
    assert_eq!(after[0]["kind"], "recent");
    assert_eq!(after[0]["label"], "작업");
    assert!(after[0].get("remaining_ms").is_none());
}

#[test]
fn a_screenshot_is_a_read_that_the_feed_hides_and_it_adds_no_unread_row() {
    let mut live = LiveView::default();
    let shot = Activity::from_call("ui.screenshot", "Codex", &json!({}), &Value::Null);
    let shot_batch = Batch::new(&shot, None, None);
    assert!(shot_batch.read_only);
    assert_eq!(shot_batch.steps.len(), 1, "the call has a row that the feed hides");
    live.ingest(shot_batch);
    assert_eq!(live.unread, 0);
    let change = receipt(vec![json!({"op":"set_text","node_id":"t","text":"분기 매출"})]);
    live.ingest(Batch::new(&change, None, None));
    assert_eq!(live.unread, 1);
}

#[test]
fn the_activity_tab_counts_the_rows_it_does_not_show_and_opening_it_clears_them() {
    let mut h = Harness::new();
    crate::theme::install(&h.ctx);
    h.open_document("canvas", 1);
    h.app.live.enabled = true;
    let b = Bounds { x: 48 * EMU_PER_CSS_PX, y: 96 * EMU_PER_CSS_PX, width: 120 * EMU_PER_CSS_PX, height: 40 * EMU_PER_CSS_PX };
    let mut event = receipt(vec![
        json!({"op":"add_node","page_id":"p","parent_id":null,"node":{"kind":"rectangle","id":"box","bounds":b,"text":"첫 매출"}}),
        json!({"op":"set_text","node_id":"box","text":"분기 매출"}),
        json!({"op":"remove_node","node_id":"box"}),
    ]);
    h.app.live.ingest(Batch::new(&event, None, None));
    // The properties are shown: the three new rows wait on the activity tab, which is not switched to.
    assert_eq!(h.app.live.unread, 3);
    assert_eq!(h.app.view_ref().right_tab, RightTab::Properties);
    let out = h.ctx.run(screen(1.0, 960.0, 600.0), |ctx| {
        h.app.draw_frame(ctx);
    });
    assert!(drawn_text(&out).iter().any(|s| s == "3"), "the badge shows the count");
    // Opening the tab reads them.
    h.app.invoke("view.right_tab", json!({"tab":"activity"})).unwrap();
    assert_eq!(h.app.live.unread, 0);
    let _ = h.ctx.run(screen(1.0, 960.0, 600.0), |ctx| {
        h.app.draw_frame(ctx);
    });
    // With the tab shown, a new row adds no count and does not switch the tab.
    event.request_id = Some("r2".into());
    h.app.live.ingest(Batch::new(&event, None, None));
    assert_eq!(h.app.live.unread, 0);
    assert_eq!(h.app.view_ref().right_tab, RightTab::Activity);
}
