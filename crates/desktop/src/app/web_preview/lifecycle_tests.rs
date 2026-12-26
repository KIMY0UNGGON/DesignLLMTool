use super::*;
use crate::app::test_support::{Harness, Host, Window};
#[cfg(windows)]
use crate::app::test_support::{screen, summary};

#[test]
fn board_opens_the_existing_web_mapping_editor() {
    for unavailable in [false, true] {
        let mut host = Host::start();
        let web = host.create("web_code", "웹");
        let mut window = Window::open(&mut host, &web);
        let entry = window.app.web_document().unwrap().entry.clone();
        window.app.web_runtime_unavailable = unavailable.then(|| "미리보기 사용 불가".into());
        window.app.view().left_tab = board::LeftTab::Ai;
        window.app.view().left_open = false;
        window.draw(&mut host, 1.0);
        crate::ui_record::begin();
        window.frame(&mut host, 1.0, Vec::new());
        let controls = crate::ui_record::finish();
        let control = controls.iter().find(|control| control.label == "원본 요소 편집" && control.visible && control.enabled)
            .expect("the board shows an enabled mapping editor button");
        window.click(&mut host, 1.0, control.rect.center(), false);
        assert_eq!(window.app.active_web_path.as_deref(), Some(entry.as_str()));
        assert!(window.app.view_ref().left_open);
        assert_eq!(window.app.view_ref().left_tab, board::LeftTab::Layers);
    }
}

#[test]
fn leaving_cancels_a_pending_canvas_play_export() {
    let mut h = Harness::new();
    h.open_document("canvas", 1);
    h.app.play_canvas().unwrap();
    let sent = h.sent();
    let ticket = sent.iter().find(|(_, method, _)| method == "artifact.export").unwrap().0;
    assert!(h.app.pending.contains_key(&ticket));
    h.app.invoke_ui("nav.home", json!({}));
    assert!(!h.app.pending.contains_key(&ticket));
}

#[test]
fn a_refused_or_unstarted_playback_removes_its_scratch_folder() {
    let mut h = Harness::new();
    h.open_document("canvas", 1);
    h.app.play_canvas().unwrap();
    let sent = h.sent();
    let (_, _, params) = sent.iter().find(|(_, method, _)| method == "artifact.export").expect("the dry run is sent");
    let dir = PathBuf::from(params["target_path"].as_str().expect("a target path")).parent().expect("a folder").to_path_buf();
    assert!(dir.exists(), "the scratch folder is made when the playback is asked for");
    h.answer(&sent, "artifact.export", Err(DltError::new(ErrorCode::Unavailable, "refused")));
    assert!(!dir.exists(), "a refused export plays nothing, so its folder goes");

    let dir = std::env::temp_dir().join(format!("{PLAY_TEMP_DIR_PREFIX}{}", new_id()));
    std::fs::create_dir_all(&dir).expect("a scratch folder");
    h.app.parent_hwnd = None;
    let _ = h.app.launch_canvas_playback(&dir.join("index.html"));
    assert!(!dir.exists(), "a host that does not start plays nothing, so its folder goes");
    assert!(h.app.web_preview_state.play_temp_dir.is_none());
}

#[test]
fn the_preview_reason_is_read_from_the_end_of_a_bounded_stderr_file() {
    let folder = std::env::temp_dir().join(format!("designllm-preview-stderr-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a test folder");
    let path = folder.join("stderr.err");
    let line = "x".repeat(1023) + "\n";
    let reason = format!("{{\"message\":\"{}; the preview was closed\"}}\n", designllm_web_preview::PREVIEW_UNRESPONSIVE);
    let known = "미리보기 화면이 응답하지 않아 창을 닫았습니다. 다시 열어 주세요";
    let generic = "미리보기 창이 예기치 않게 닫혔습니다. 다시 열어 주세요";

    // Past the cap the file is not read, so the reason at its end does not count: the generic sentence.
    let oversized = line.repeat(PREVIEW_STDERR_MAX_BYTES as usize / line.len() + 1) + &reason;
    std::fs::write(&path, oversized).expect("the oversized stderr");
    let read = read_preview_stderr(&path);
    assert!(read.is_empty(), "a file past the cap is not read");
    assert_eq!(crate::app::messages::preview_exit_message(&read, false).as_deref(), Some(generic), "past the cap");

    // Under the cap and far larger than the tail: only the tail is read, and the reason at its end is found.
    std::fs::write(&path, line.repeat(256) + &reason).expect("the large stderr");
    let read = read_preview_stderr(&path);
    assert!(read.len() <= PREVIEW_STDERR_TAIL_BYTES as usize, "{} bytes were read", read.len());
    assert_eq!(crate::app::messages::preview_exit_message(&read, false).as_deref(), Some(known), "under the cap");

    let _ = std::fs::remove_dir_all(&folder);
}


#[test]
fn following_a_web_artifact_requests_its_current_revision_and_leaving_cancels_it() {
    use crate::app::test_support::summary;
    let mut h = Harness::new();
    h.open_document("canvas", 1);
    h.app.parent_hwnd = Some(1);
    h.app.web_runtime_unavailable = None;
    h.app.poll_web_preview_child();
    assert!(!h.app.web_preview_state.active());
    h.app.activate_live_artifact(serde_json::from_value(summary("a2", "web_code", 7)).unwrap());
    h.app.poll_web_preview_child();
    let work = h.sent();
    let (ticket, _, params) = work.iter().find(|(_, method, _)| method == "web.materialize").unwrap();
    assert_eq!(params, &json!({"artifact_id":"a2","expected_revision":7}));
    h.app.invoke_ui("nav.home", json!({}));
    assert!(!h.app.web_preview_state.active());
    assert!(!h.app.pending.contains_key(ticket));
    h.answer(&work, "web.materialize", Ok(json!({})));
    assert!(h.app.web_preview_child.is_none());
}

#[cfg(windows)]
#[test]
fn committed_revisions_reuse_the_host_and_a_crash_waits_for_retry() {
    fn fake_host() -> Command {
        let mut command = Command::new("powershell.exe");
        command.args(["-NoProfile", "-NonInteractive", "-Command", r#"
            $line = $env:DESIGNLLM_WEB_BOARD_LOAD
            while ($line) {
                [Console]::WriteLine('loaded ' + $line.Split([char]9)[1])
                $line = [Console]::ReadLine()
            }"#]);
        command
    }
    fn reply(h: &mut Harness, rev: u64) {
        let work = h.sent();
        assert!(work.iter().any(|(_, method, args)| method == "web.materialize" && args["expected_revision"] == rev));
        h.answer(&work, "web.materialize", Ok(json!({"artifact_id":"a1","revision":rev,
            "entry_path":"index.html","root_path":rev.to_string(),"source_hash":format!("{rev:064x}")})));
        let deadline = Instant::now() + Duration::from_secs(10);
        while h.app.web_preview_state.loading.is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            h.app.poll_web_preview_child();
        }
        assert!(h.app.web_preview_state.has_loaded);
        assert!(h.app.web_preview_state.loading.is_none());
    }
    let mut h = Harness::new();
    // The frame draws the tab rows and the messages in the app's fonts, as the app does at start.
    crate::theme::install(&h.ctx);
    h.open_document("web_code", 1);
    h.app.parent_hwnd = Some(1);
    h.app.web_runtime_unavailable = None;
    h.app.fake_preview_command = Some(fake_host());
    h.app.poll_web_preview_child();
    reply(&mut h, 1);
    let pid = h.app.web_preview_child.as_ref().unwrap().id();
    for rev in [2, 3] {
        h.app.active.as_mut().unwrap().revision = rev;
        h.app.poll_web_preview_child();
        assert!(h.app.web_preview_state.ticket.is_none(), "debounce each commit");
    }
    h.app.web_preview_state.due = Some(Instant::now());
    h.app.poll_web_preview_child();
    reply(&mut h, 3);
    assert_eq!(h.app.web_preview_child.as_ref().unwrap().id(), pid);
    let child = h.app.web_preview_child.as_mut().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    h.app.poll_web_preview_child();
    assert_eq!(h.app.web_preview_state.failure, Some("웹 화면이 닫혔습니다."));
    let out = h.ctx.run(crate::app::test_support::screen(1.0, 960.0, 600.0), |ctx| {
        h.app.draw_frame(ctx);
    });
    let shown = crate::app::test_support::drawn_text(&out);
    assert!(shown.iter().any(|s| s == "다시 시도"), "{shown:?}");
    assert!(h.app.web_preview_state.ticket.is_none());
    h.app.retry_web_board();
    h.app.fake_preview_command = Some(fake_host());
    h.app.poll_web_preview_child();
    reply(&mut h, 3);
    h.app.show_artifact(serde_json::from_value(crate::app::test_support::summary("a2", "canvas", 1)).unwrap());
    assert!(h.app.web_preview_child.is_none());
    assert!(!h.app.web_preview_state.active());
}

#[cfg(windows)]
fn fake_web_host() -> Command {
    let mut command = Command::new("powershell.exe");
    command.args(["-NoProfile", "-NonInteractive", "-Command", r#"
        $line = $env:DESIGNLLM_WEB_BOARD_LOAD
        while ($line) {
            [Console]::WriteLine('loaded ' + $line.Split([char]9)[1])
            $line = [Console]::ReadLine()
        }"#]);
    command
}

#[cfg(windows)]
fn materialized(artifact: &str, revision: u64) -> Value {
    json!({"artifact_id": artifact, "revision": revision, "entry_path": "index.html",
        "root_path": revision.to_string(), "source_hash": format!("{revision:064x}")})
}

/// Answers the `web.materialize` request for `revision` and waits until the host has loaded that frame.
#[cfg(windows)]
fn load_web_revision(h: &mut Harness, artifact: &str, revision: u64) {
    let work = h.sent();
    assert!(work.iter().any(|(_, method, args)| method == "web.materialize" && args["expected_revision"] == revision));
    h.answer(&work, "web.materialize", Ok(materialized(artifact, revision)));
    let deadline = Instant::now() + Duration::from_secs(10);
    while h.app.web_preview_state.loading.is_some() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
        h.app.poll_web_preview_child();
    }
    assert!(h.app.web_preview_state.has_loaded);
}

/// The web artifact `a1` at revision 1, loaded in a fake host.
#[cfg(windows)]
fn open_loaded_web_board(h: &mut Harness) {
    let _ = h.open_document("web_code", 1);
    h.app.parent_hwnd = Some(1);
    h.app.web_runtime_unavailable = None;
    h.app.fake_preview_command = Some(fake_web_host());
    h.app.poll_web_preview_child();
    load_web_revision(h, "a1", 1);
}

#[cfg(windows)]
fn show_canvas(h: &mut Harness) {
    h.app.show_artifact(serde_json::from_value(summary("a2", "canvas", 1)).unwrap());
}

#[cfg(windows)]
fn show_web(h: &mut Harness, revision: u64) {
    h.app.show_artifact(serde_json::from_value(summary("a1", "web_code", revision)).unwrap());
}

#[cfg(windows)]
#[test]
fn leaving_a_loaded_web_board_parks_its_host_and_returning_shows_the_same_process() {
    let mut h = Harness::new();
    open_loaded_web_board(&mut h);
    let pid = h.app.web_preview_child.as_ref().unwrap().id();
    let shown = h.app.web_preview_state.shown.clone();
    assert!(shown.is_some(), "the loaded frame is known");
    show_canvas(&mut h);
    assert!(h.app.web_preview_child.is_none());
    assert!(!h.app.web_preview_state.active());
    let parked = h.app.web_preview_state.parked.as_ref().expect("the host is parked");
    assert_eq!(parked.child.as_ref().map(|c| c.id()), Some(pid));
    show_web(&mut h, 1);
    h.app.poll_web_preview_child();
    assert_eq!(h.app.web_preview_child.as_ref().map(|c| c.id()), Some(pid), "the same host shows the page again");
    assert!(h.app.web_preview_state.active() && h.app.web_preview_state.has_loaded);
    assert_eq!(h.app.web_preview_state.shown, shown, "edit reports of the restored page name the frame it shows");
    assert!(h.sent().iter().all(|(_, method, _)| method != "web.materialize"), "an unchanged revision is not requested again");
}

#[cfg(windows)]
#[test]
fn the_parked_window_is_hidden_while_away_and_shown_again_on_return() {
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP};
    let mut h = Harness::new();
    open_loaded_web_board(&mut h);
    // The board is a small rect at the window's corner: a floating sidebar would cover all of it (D1), so it is closed here.
    h.app.view().left_open = false;
    let board = Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 100.0));
    let parent = unsafe {
        CreateWindowExW(Default::default(), windows::core::w!("STATIC"), windows::core::w!(""), WS_POPUP, 0, 0, 300, 160, None, None, None, None)
    }
    .unwrap();
    h.app.web_preview_state.surface = Some(super::surface::Surface::new(parent.0 as isize, board, 1.0).unwrap());
    h.app.web_preview_state.board = Some(board);
    let _ = h.ctx.run(screen(1.0, 960.0, 600.0), |ctx| h.app.sync_web_surface(ctx));
    assert!(h.app.web_preview_state.surface.as_ref().unwrap().is_shown());
    show_canvas(&mut h);
    assert!(!h.app.web_preview_state.parked.as_ref().unwrap().surface.as_ref().unwrap().is_shown());
    show_web(&mut h, 1);
    h.app.poll_web_preview_child();
    h.app.web_preview_state.board = Some(board);
    let _ = h.ctx.run(screen(1.0, 960.0, 600.0), |ctx| h.app.sync_web_surface(ctx));
    assert!(h.app.web_preview_state.surface.as_ref().unwrap().is_shown());
    h.app.web_preview_state.surface = None;
    unsafe { DestroyWindow(parent) }.unwrap();
}

#[cfg(windows)]
#[test]
fn a_changed_revision_is_loaded_into_the_parked_host() {
    let mut h = Harness::new();
    open_loaded_web_board(&mut h);
    let pid = h.app.web_preview_child.as_ref().unwrap().id();
    show_canvas(&mut h);
    show_web(&mut h, 2);
    h.app.poll_web_preview_child();
    h.app.web_preview_state.due = Some(Instant::now());
    h.app.poll_web_preview_child();
    load_web_revision(&mut h, "a1", 2);
    assert_eq!(h.app.web_preview_child.as_ref().map(|c| c.id()), Some(pid));
}

#[cfg(windows)]
#[test]
fn a_parked_host_that_exited_is_dropped_and_returning_starts_a_new_host() {
    let mut h = Harness::new();
    open_loaded_web_board(&mut h);
    let pid = h.app.web_preview_child.as_ref().unwrap().id();
    show_canvas(&mut h);
    let child = h.app.web_preview_state.parked.as_mut().unwrap().child.as_mut().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    h.app.poll_web_preview_child();
    assert!(h.app.web_preview_state.parked.is_none());
    h.app.fake_preview_command = Some(fake_web_host());
    show_web(&mut h, 1);
    h.app.poll_web_preview_child();
    load_web_revision(&mut h, "a1", 1);
    assert_ne!(h.app.web_preview_child.as_ref().map(|c| c.id()), Some(pid));
}

#[cfg(windows)]
#[test]
fn opening_another_web_board_stops_the_parked_host_and_an_unloaded_host_is_stopped_on_leave() {
    let mut h = Harness::new();
    open_loaded_web_board(&mut h);
    show_canvas(&mut h);
    assert!(h.app.web_preview_state.parked.is_some());
    h.app.fake_preview_command = Some(fake_web_host());
    h.app.show_artifact(serde_json::from_value(summary("a3", "web_code", 1)).unwrap());
    h.app.poll_web_preview_child();
    let work = h.sent();
    h.answer(&work, "web.materialize", Ok(materialized("a3", 1)));
    assert!(h.app.web_preview_state.parked.is_none(), "the host parked before is stopped");
    assert!(h.app.web_preview_child.is_some());
    show_canvas(&mut h);
    assert!(h.app.web_preview_child.is_none() && h.app.web_preview_state.parked.is_none(), "a host that has not loaded is stopped, not parked");
}

#[cfg(windows)]
#[test]
fn a_floating_sidebar_of_the_open_view_keeps_the_web_view_right_of_it() {
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP};
    let mut h = Harness::new();
    open_loaded_web_board(&mut h);
    let view = h.app.view();
    view.left_open = true;
    view.left_width = crate::theme::SIDEBAR_WIDTH;
    view.right_open = true;
    view.right_width = crate::theme::PANEL_WIDTH;
    // A 1150 point window: the sidebar floats over the board, which keeps its full width from the left edge.
    let window = Rect::from_min_size(Pos2::ZERO, Vec2::new(1150.0, 760.0));
    let editor = crate::frame::editor_frame(window, true, crate::theme::SIDEBAR_WIDTH, true, crate::theme::PANEL_WIDTH);
    let sidebar = editor.left.filter(|_| !editor.left_docked).expect("the sidebar floats at 1150 points");
    let parent = unsafe {
        CreateWindowExW(Default::default(), windows::core::w!("STATIC"), windows::core::w!(""), WS_POPUP, 0, 0, 1150, 760, None, None, None, None)
    }
    .unwrap();
    h.app.web_preview_state.surface = Some(super::surface::Surface::new(parent.0 as isize, editor.board, 1.0).unwrap());
    h.app.web_preview_state.board = Some(editor.board);
    let _ = h.ctx.run(screen(1.0, 1150.0, 760.0), |ctx| h.app.sync_web_surface(ctx));
    let expected = [sidebar.right() as i32, editor.board.top() as i32, editor.board.right() as i32, editor.board.bottom() as i32];
    assert_eq!(h.app.web_preview_state.surface.as_ref().unwrap().bounds(), Some(expected));
    h.app.web_preview_state.surface = None;
    unsafe { DestroyWindow(parent) }.unwrap();
}

#[test]
fn retired_command_is_unlisted_and_explains_where_to_view_the_page() {
    let mut h = Harness::new();
    assert!(crate::commands::find("web.preview").is_none());
    assert!(h.app.invoke("web.preview", json!({})).unwrap_err().contains("본창"));
}

/// The toolbar and the page on every width. A floating side dock cuts the board from the left, so the toolbar and the page start
/// at the dock's edge. The pills share a row when they fit, the toolbar takes a second row when they do not, and the page starts
/// a clear gap below the last row either way.
#[test]
fn the_toolbar_leaves_the_page_below_it_on_every_width() {
    use crate::theme::{FLOAT_INSET, VIEW_GROUP_HEIGHT};
    let gap = super::WEB_TOOLBAR_GAP;
    let board = |left: f32, width: f32| Rect::from_min_size(Pos2::new(left, 40.0), Vec2::new(width, 600.0));
    // The toolbar (200) and the view pill (180) fit side by side on 900 points: one row.
    let one_row = super::web_toolbar_layout(board(0.0, 900.0), 200.0, 180.0);
    assert_eq!(one_row.toolbar.top(), 40.0, "the toolbar is on the top row");
    assert_eq!(one_row.page.top(), 40.0 + FLOAT_INSET + VIEW_GROUP_HEIGHT + gap, "the page starts a gap below the row");
    // 340 points, cut from the left by a dock at 260: they do not fit, so the toolbar takes a second row.
    let two_rows = super::web_toolbar_layout(board(260.0, 340.0), 200.0, 180.0);
    assert_eq!(two_rows.toolbar.top(), 40.0 + VIEW_GROUP_HEIGHT + gap, "the toolbar is on the second row");
    assert_eq!(two_rows.page.top(), 40.0 + 2.0 * VIEW_GROUP_HEIGHT + 2.0 * gap + FLOAT_INSET, "the page starts below the second row");
    assert_eq!((two_rows.page.left(), two_rows.page.right()), (260.0, 600.0), "the page keeps the board's visible width");
    // The exact fit is one row; one point less stacks the rows.
    let fit = 2.0 * FLOAT_INSET + 200.0 + gap + 180.0;
    assert_eq!(super::web_toolbar_layout(board(0.0, fit), 200.0, 180.0).page.top(), 40.0 + FLOAT_INSET + VIEW_GROUP_HEIGHT + gap, "one row fits exactly");
    assert_eq!(super::web_toolbar_layout(board(0.0, fit - 1.0), 200.0, 180.0).page.top(), 40.0 + 2.0 * VIEW_GROUP_HEIGHT + 2.0 * gap + FLOAT_INSET, "one point less stacks the rows");
}

#[test]
fn web_source_view_stays_available_without_a_runtime_and_refresh_resets_pending_work() {
    let mut host = Host::start();
    let id = host.create("web_code", "Source");
    let mut w = Window::open(&mut host, &id);
    w.app.web_runtime_unavailable = Some(super::web_runtime::NO_RUNTIME.into());
    w.app.web_preview_state.source_view = SourceView::Source;
    w.draw(&mut host, 1.0);
    assert!(w.app.command_enabled_for_current_kind("web.replace_source"));
    assert!(!w.app.command_enabled_for_current_kind("view.zoom_in"));
    let source = w.app.web_document().unwrap().files["index.html"].clone();
    w.step(&mut host, "web.replace_source", json!({"path":"index.html", "expected_hash":source.sha256, "content":"<p>New</p>"})).unwrap();
    assert_eq!(w.app.web_document().unwrap().files["index.html"].content, "<p>New</p>");
    assert!(!w.app.command_enabled_for_current_kind("web.refresh"));
    w.app.web_runtime_unavailable = None;
    w.app.web_preview_state.loading = Some("old".into());
    w.app.invoke("web.refresh", json!({})).unwrap();
    assert!(w.app.web_preview_state.loading.is_none() && w.app.web_preview_state.due.is_some());
}

#[test]
fn missing_loaded_reply_times_out() {
    let mut h = Harness::new();
    h.open_document("web_code", 1);
    h.app.parent_hwnd = Some(1);
    h.app.web_runtime_unavailable = None;
    h.app.poll_web_preview_child();
    h.app.web_preview_state.loading = Some("awaiting".into());
    h.app.web_preview_state.deadline = Some(Instant::now());
    h.app.poll_web_preview_child();
    assert!(h.app.web_preview_state.failure.is_some());
}
