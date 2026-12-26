#[cfg(windows)]
mod surface;
#[cfg(test)]
#[path = "web_preview/lifecycle_tests.rs"]
mod tests;

use super::*;
use designllm_web_preview::{BoardRevision, BOARD_LOAD_ENV};
use std::io::{BufRead, Read, Seek, SeekFrom, Write};
use std::collections::BTreeMap;
use std::process::Stdio;

mod edit;

#[derive(Deserialize)]
struct Materialized {
    artifact_id: String,
    revision: u64,
    root_path: PathBuf,
    entry_path: PathBuf,
    source_hash: String,
}

const PLAY_TEMP_DIR_PREFIX: &str = "designllm-play-";

/// The scratch folder of a playback file (`play_canvas`), when `path` is in one.
fn play_dir_of(path: &Path) -> Option<&Path> {
    path.parent().filter(|dir| dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(PLAY_TEMP_DIR_PREFIX)))
}

/// Removes the scratch folder of a playback file that will not be played (a refused export, a host that did not start).
fn discard_play_files(path: &Path) {
    if let Some(dir) = play_dir_of(path) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Removes the scratch folder of a playback request that ends without playing (it was refused or canceled).
pub(super) fn discard_pending_play_files(action: &PendingAction) {
    match action {
        PendingAction::PlayDryRun { request } => discard_play_files(Path::new(&request.target_path)),
        PendingAction::PlayExport { path } => discard_play_files(path),
        _ => {}
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum SourceView {
    #[default]
    Preview,
    Source,
    Split,
}

#[derive(Default)]
pub(super) struct PreviewState {
    artifact: Option<String>,
    revision: u64,
    due: Option<Instant>,
    ticket: Option<u64>,
    loading: Option<String>,
    deadline: Option<Instant>,
    pub(super) source_view: SourceView,
    /// The revision of the frame being loaded, and the revision of the frame the host acknowledged last.
    loading_revision: u64,
    loaded_revision: u64,
    has_loaded: bool,
    /// The source hash of the frame the board last showed (its `loaded` line), the edit mode, the element picked on that
    /// frame, the panel's typed values not yet sent, and the notice of the last refused edit.
    shown: Option<String>,
    edit_mode: bool,
    selection: Option<edit::WebSelection>,
    drafts: BTreeMap<String, String>,
    edit_notice: Option<String>,
    /// The toolbar pill's width as the last frame drew it: it decides whether the toolbar and the view pill share a row.
    toolbar_width: Option<f32>,
    #[cfg(windows)]
    board: Option<Rect>,
    /// The page's rect as the last frame drew it. `board` is taken by the surface sync every frame, so the focus hand-back
    /// (`return_focus_from_board`) reads this one.
    #[cfg(windows)]
    page_area: Option<Rect>,
    responses: Option<Receiver<String>>,
    failure: Option<&'static str>,
    /// Private per-run scratch directory created by `play_canvas()`, deleted when playback stops.
    play_temp_dir: Option<PathBuf>,
    #[cfg(windows)]
    surface: Option<surface::Surface>,
    /// The host of the web board that was left for another document or the home screen (D2). It stays alive, hidden,
    /// so that returning to the same artifact shows the same page and scroll. At most one is kept.
    #[cfg(windows)]
    parked: Option<Parked>,
}

impl PreviewState {
    pub(super) fn active(&self) -> bool { self.artifact.is_some() }
}

/// A hidden web host. Dropping it stops the host process; its window is destroyed with `surface`.
#[cfg(windows)]
struct Parked {
    artifact: String,
    revision: u64,
    /// The source hash of the frame the parked page shows (`PreviewState::shown`): edit reports name it.
    shown: Option<String>,
    child: Option<Child>,
    responses: Option<Receiver<String>>,
    surface: Option<surface::Surface>,
}

#[cfg(windows)]
impl Drop for Parked {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            if matches!(child.try_wait(), Ok(None)) {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

/// Brings the parked host back when its artifact is shown again, so the page and its scroll are kept. A host whose
/// process has stopped is dropped instead, and the artifact starts a new host.
#[cfg(windows)]
fn restore_parked_web_host(state: &mut PreviewState, child: &mut Option<Child>, artifact: &str) {
    if state.artifact.is_some() || child.is_some() { return; }
    if !state.parked.as_ref().is_some_and(|parked| parked.artifact == artifact) { return; }
    let Some(mut parked) = state.parked.take() else { return; };
    if !parked.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None))) { return; }
    *child = parked.child.take();
    state.responses = parked.responses.take();
    state.surface = parked.surface.take();
    state.artifact = Some(artifact.to_owned());
    state.revision = parked.revision;
    state.loaded_revision = parked.revision;
    state.shown = parked.shown.take();
    state.has_loaded = true;
    state.due = None;
}

impl DesktopApp {
    pub(super) fn read_preview_asset(&mut self, asset: designllm_contracts::AssetRef, snapshot: RenderSnapshot, page_index: u32) {
        let artifact_id = snapshot.artifact_id.clone();
        if let Err(error) = self.send_asset_read(asset, artifact_id, PendingAction::PreviewAsset { snapshot, page_index }) {
            self.set_error(user_error(&error));
        }
    }

    /// `view.play` (canvas, D09): the canvas exported as HTML to a scratch file, shown in the WebView2 preview window.
    /// The export first asks what it would lose and then accepts exactly those losses: playing changes nothing.
    pub(crate) fn play_canvas(&mut self) -> Result<(), String> {
        let active = self.active.as_ref().ok_or("작업물이 열려 있지 않습니다")?;
        if active.kind != ArtifactKind::Canvas {
            return Err("캔버스만 재생할 수 있습니다".into());
        }
        let dir = std::env::temp_dir().join(format!("{}{}{}", PLAY_TEMP_DIR_PREFIX, designllm_web_preview::process_tag(), new_id()));
        std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let path = dir.join("index.html");
        let request = ExportFileRequest {
            request_id: new_id(),
            dry_run: Some(true),
            options: ExportRequest::new(active.id.clone(), active.revision, "html", Editability::Objects),
            target_path: path.to_string_lossy().into_owned(),
            overwrite: true,
            expected_target_hash: None,
        };
        let params = match serde_json::to_value(&request) {
            Ok(params) => params,
            Err(error) => {
                discard_play_files(&path);
                return Err(error.to_string());
            }
        };
        self.call("artifact.export", params, PendingAction::PlayDryRun { request });
        Ok(())
    }

    fn spawn_web_host(&mut self, path: &Path, parent: isize, load: Option<&str>) -> DltResult<Child> {
        let mut command = Command::new(std::env::current_exe()?);
        command.arg("--preview-web").arg(path).arg("--parent-hwnd").arg(parent.to_string());
        #[cfg(test)]
        if let Some(fake) = self.fake_preview_command.take() { command = fake; }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        command.env_remove(BOARD_LOAD_ENV);
        if let Some(load) = load {
            command.env(BOARD_LOAD_ENV, load).stdin(Stdio::piped()).stdout(Stdio::piped());
        }
        let path = preview_stderr_path();
        command.stderr(std::fs::File::create(&path)?);
        command.spawn().map_err(|error| {
            let _ = std::fs::remove_file(path);
            error.into()
        })
    }

    /// Plays the exported file `path`. Its scratch folder is removed with the playback, or at once when the playback does not
    /// start.
    pub(super) fn launch_canvas_playback(&mut self, path: &Path) -> DltResult<()> {
        if self.smoke_output.is_some() || crate::dialogs::preview_refused() {
            discard_play_files(path);
            return Ok(());
        }
        match self.start_playback_host(path) {
            Ok(child) => {
                self.web_preview_child = Some(child);
                self.web_preview_state.play_temp_dir = play_dir_of(path).map(Path::to_path_buf);
                Ok(())
            }
            Err(error) => {
                discard_play_files(path);
                Err(error)
            }
        }
    }

    fn start_playback_host(&mut self, path: &Path) -> DltResult<Child> {
        let parent = self.parent_hwnd.ok_or_else(|| DltError::new(ErrorCode::Unavailable, "no desktop window"))?;
        self.stop_web_preview_child()?;
        self.spawn_web_host(path, parent, None)
    }

    /// Stops every web host, the parked one included (app exit, playback).
    pub(super) fn stop_web_preview_child(&mut self) -> std::io::Result<()> {
        #[cfg(windows)]
        { self.web_preview_state.parked = None; }
        self.stop_current_web_child()
    }

    fn stop_current_web_child(&mut self) -> std::io::Result<()> {
        if let Some(child) = self.web_preview_child.as_mut() {
            if child.try_wait()?.is_none() {
                if let Err(error) = child.kill() {
                    if child.try_wait()?.is_none() { return Err(error); }
                }
                child.wait()?;
            }
            self.web_preview_child = None;
            let _ = std::fs::remove_file(preview_stderr_path());
        }
        if let Some(dir) = self.web_preview_state.play_temp_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
        Ok(())
    }

    /// Leaves the open web board (another document, the home screen). A loaded host is parked: hidden and kept for
    /// its artifact (D2). Any other host is stopped.
    pub(super) fn close_document_preview(&mut self) {
        if let Some(ticket) = self.web_preview_state.ticket.take() { self.pending.remove(&ticket); }
        let canceled: Vec<_> = self.pending.extract_if(|_, p| matches!(p.action,
            PendingAction::PlayDryRun { .. } | PendingAction::PlayExport { .. }))
            .map(|(_, p)| {
                discard_pending_play_files(&p.action);
                p.ui_run
            })
            .flatten()
            .collect();
        for run in canceled {
            self.complete_ui_run(&run.run_id, None, Some(DltError::new(ErrorCode::Canceled, "문서를 떠나 재생 요청이 취소되었습니다")));
        }
        #[cfg(windows)]
        if self.web_host_can_park() {
            self.park_web_host();
            return;
        }
        if let Err(error) = self.stop_current_web_child() { self.set_error(error.to_string()); }
        self.reset_web_state();
    }

    /// Clears the state of the open document. The parked host is kept.
    fn reset_web_state(&mut self) {
        #[cfg(windows)]
        let parked = self.web_preview_state.parked.take();
        self.web_preview_state = PreviewState::default();
        #[cfg(windows)]
        { self.web_preview_state.parked = parked; }
    }

    /// A host can be parked when it shows a loaded revision with no frame or request in flight.
    #[cfg(windows)]
    fn web_host_can_park(&self) -> bool {
        let state = &self.web_preview_state;
        state.artifact.is_some() && state.has_loaded && state.loading.is_none() && state.failure.is_none()
            && self.web_preview_child.is_some()
    }

    /// Hides the host's window and moves the host to `parked`. The host parked before is stopped.
    #[cfg(windows)]
    fn park_web_host(&mut self) {
        // The parked page keeps no edit mode: the next show starts with edit mode off, as the desktop state does.
        self.set_web_edit_mode(false);
        let state = &mut self.web_preview_state;
        let mut surface = state.surface.take();
        if let Some(surface) = surface.as_mut() { surface.hide(); }
        let parked = Parked {
            artifact: state.artifact.take().unwrap_or_default(),
            revision: state.loaded_revision,
            shown: state.shown.take(),
            child: self.web_preview_child.take(),
            responses: state.responses.take(),
            surface,
        };
        self.reset_web_state();
        self.web_preview_state.parked = Some(parked);
    }

    pub(super) fn refresh_web_board(&mut self) -> Result<(), String> {
        if let Some(ticket) = self.web_preview_state.ticket.take() { self.pending.remove(&ticket); }
        if self.web_preview_state.loading.is_some() {
            self.stop_current_web_child().map_err(|e| e.to_string())?;
            self.web_preview_state.has_loaded = false;
            self.web_preview_state.responses = None;
        }
        self.web_preview_state.loading = None;
        self.web_preview_state.deadline = None;
        self.retry_web_board();
        Ok(())
    }

    fn retry_web_board(&mut self) {
        self.web_preview_state.failure = None;
        self.web_preview_state.due = Some(Instant::now());
    }

    pub(super) fn web_load_failed(&mut self, ticket: u64, error: &DltError) {
        if self.web_preview_state.ticket == Some(ticket) {
            self.web_preview_state.ticket = None;
            if self.active.as_ref().is_some_and(|a| a.revision == self.web_preview_state.revision) {
                self.web_preview_state.failure = Some("웹 화면을 불러오지 못했습니다.");
                self.set_error(user_error(error));
            }
        }
    }

    pub(super) fn open_materialized_web_preview(&mut self, ticket: u64, payload: RpcPayload) -> DltResult<()> {
        if self.web_preview_state.ticket != Some(ticket) { return Ok(()); }
        let RpcPayload::Json(value) = payload else { return Err(DltError::invalid("missing web revision")); };
        let data: Materialized = serde_json::from_value(value).map_err(|e| DltError::invalid(e.to_string()))?;
        if !self.screen_is_editor() || !self.active.as_ref().is_some_and(|a| a.id == data.artifact_id && a.revision == data.revision) {
            self.web_preview_state.ticket = None;
            return Ok(());
        }
        let load = BoardRevision { root: data.root_path, entry_path: data.entry_path, source_hash: data.source_hash };
        let frame = load.frame()?;
        if let Some(child) = &mut self.web_preview_child {
            let pipe = child.stdin.as_mut().ok_or_else(|| DltError::invalid("missing web board control pipe"))?;
            writeln!(pipe, "{frame}")?;
        } else {
            // A new host is for another document or a fresh start: the one parked before is stopped (one hidden host at most).
            #[cfg(windows)]
            { self.web_preview_state.parked = None; }
            let parent = self.parent_hwnd.ok_or_else(|| DltError::invalid("missing web board window"))?;
            // Windows: the host's parent is the page's surface, placed over the board.
            #[cfg(windows)]
            let parent = {
                #[cfg(test)] let fake = self.fake_preview_command.is_some();
                #[cfg(not(test))] let fake = false;
                if fake { parent } else {
                    let board = self.board_rect.unwrap_or(Rect::ZERO);
                    let scale = self.exit_ctx.as_ref().map_or(1.0, Context::pixels_per_point);
                    let surface = surface::Surface::new(parent, board, scale).map_err(|e| DltError::new(ErrorCode::Unavailable, e.to_string()))?;
                    let handle = surface.handle();
                    self.web_preview_state.surface = Some(surface);
                    handle
                }
            };
            let mut child = self.spawn_web_host(&load.entry_path, parent, Some(&frame))?;
            let stdout = child.stdout.take().expect("stdout was piped");
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
                    if tx.send(line).is_err() { break; }
                }
            });
            self.web_preview_state.responses = Some(rx);
            self.web_preview_child = Some(child);
        }
        self.send_web_board_frames();
        self.web_preview_state.deadline = Some(Instant::now() + Duration::from_secs(20));
        self.web_preview_state.loading = Some(load.source_hash);
        self.web_preview_state.loading_revision = data.revision;
        self.web_preview_state.ticket = None;
        Ok(())
    }

    pub(super) fn poll_web_preview_child(&mut self) {
        if self.host_lost() {
            // The connection is gone, so nothing is kept: neither the open host nor the parked one.
            if let Err(error) = self.stop_web_preview_child() { self.set_error(error.to_string()); }
            self.close_document_preview();
            return;
        }
        let exit = match self.web_preview_child.as_mut().map(Child::try_wait).transpose() {
            Ok(exit) => exit.flatten(),
            Err(error) => {
                self.web_preview_state.failure = Some("웹 화면을 불러오지 못했습니다.");
                self.set_error(error.to_string());
                return;
            }
        };
        if let Some(exit) = exit {
            self.web_preview_child = None;
            let path = preview_stderr_path();
            let stderr = read_preview_stderr(&path);
            let _ = std::fs::remove_file(path);
            if self.web_preview_state.active() {
                if let Some(ticket) = self.web_preview_state.ticket.take() { self.pending.remove(&ticket); }
                self.web_preview_state.deadline = None;
                self.web_preview_state.failure = Some("웹 화면이 닫혔습니다.");
                self.web_preview_state.loading = None;
                self.web_preview_state.responses = None;
                self.web_preview_state.has_loaded = false;
                #[cfg(windows)]
                { self.web_preview_state.surface = None; }
                if stderr.lines().last().and_then(|l| serde_json::from_str::<DltError>(l).ok())
                    .is_some_and(|e| e.code == ErrorCode::UnsupportedOperation) {
                    self.web_runtime_unavailable = Some(web_runtime::NO_RUNTIME.to_owned());
                }
            } else if let Some(reason) = messages::preview_exit_message(&stderr, exit.success()) {
                self.set_error(reason.into());
            }
        }
        // A parked host whose process has stopped is dropped; the next show of its artifact starts a new host.
        #[cfg(windows)]
        if self.web_preview_state.parked.as_mut().and_then(|parked| parked.child.as_mut())
            .is_some_and(|child| child.try_wait().ok().flatten().is_some()) {
            self.web_preview_state.parked = None;
        }
        let active = self.active.as_ref().filter(|a| a.kind == ArtifactKind::WebCode && self.screen_is_editor());
        let Some(active) = active else {
            if self.web_preview_state.active() { self.close_document_preview(); }
            return;
        };
        if self.web_runtime_unavailable.is_some() || self.parent_hwnd.is_none() || self.smoke_output.is_some()
            || (!cfg!(test) && crate::dialogs::headless()) { return; }
        #[cfg(windows)]
        restore_parked_web_host(&mut self.web_preview_state, &mut self.web_preview_child, &active.id);
        let state = &mut self.web_preview_state;
        if state.artifact.as_deref() != Some(&active.id) {
            state.artifact = Some(active.id.clone());
            state.revision = active.revision;
            state.due = Some(Instant::now());
        } else if active.revision != state.revision {
            if let Some(ticket) = state.ticket.take() { self.pending.remove(&ticket); }
            state.revision = active.revision;
            state.due = Some(Instant::now() + Duration::from_millis(300));
        }
        // The materialize request names the artifact as it is now: the page reports below borrow `self` whole.
        let params = json!({ "artifact_id": active.id, "expected_revision": active.revision });
        let state = &mut self.web_preview_state;
        // Every line the host wrote since the last poll. `loaded` marks the frame shown; an `edit` report is handled after all
        // of them, so a report about the frame that just loaded finds that frame current.
        let mut reports = Vec::new();
        if let Some(pipe) = &state.responses {
            for line in pipe.try_iter() {
                if let Some(hash) = line.strip_prefix("loaded ") {
                    if state.loading.as_deref() == Some(hash) {
                        state.loading = None;
                        state.deadline = None;
                        state.loaded_revision = state.loading_revision;
                        state.has_loaded = true;
                        state.shown = Some(hash.to_owned());
                    }
                } else if let Some(body) = line.strip_prefix("edit\t") {
                    reports.push(body.to_owned());
                }
            }
        }
        for report in reports {
            self.web_page_message(&report);
        }
        let state = &mut self.web_preview_state;
        if state.deadline.is_some_and(|at| Instant::now() >= at) && (state.loading.is_some() || state.ticket.is_some()) {
            if let Some(ticket) = state.ticket.take() { self.pending.remove(&ticket); }
            state.deadline = None;
            state.failure = Some("웹 미리보기 시간이 초과되었습니다");
        }
        if state.failure.is_some() || state.loading.is_some() || state.ticket.is_some()
            || !state.due.is_some_and(|at| Instant::now() >= at) { return; }
        state.due = None;
        let ticket = self.call("web.materialize", params, PendingAction::MaterializeWeb);
        self.web_preview_state.ticket = ticket;
        self.web_preview_state.deadline = ticket.map(|_| Instant::now() + Duration::from_secs(20));
        if ticket.is_none() { self.web_preview_state.failure = Some("웹 화면을 불러오지 못했습니다."); }
    }

    /// A press outside the page hands the keyboard focus back to the window. After a click on the page the focus stays in the
    /// input queue of the page's windows (the host process and WebView2), which is not this thread's queue, so `SetFocus` alone
    /// does not move the keys. The queue that holds the focus inside the surface is joined to this thread's for the calls
    /// (`AttachThreadInput`) and split again after them.
    #[cfg(windows)]
    pub(super) fn return_focus_from_board(&self, ctx: &Context) {
        use windows::Win32::{
            Foundation::HWND,
            System::Threading::{AttachThreadInput, GetCurrentThreadId},
            UI::{
                Input::KeyboardAndMouse::SetFocus,
                WindowsAndMessaging::{GetGUIThreadInfo, GetWindow, GetWindowThreadProcessId, IsChild, SetForegroundWindow, GUITHREADINFO, GW_CHILD, GW_HWNDNEXT},
            },
        };
        let Some(window) = self.parent_hwnd else { return };
        let Some(page) = self.web_preview_state.page_area else { return };
        // A press event, not the held button: a quick click is over before the frame that would see it held.
        let pressed_outside = ctx.input(|input| {
            input.events.iter().any(|event| matches!(event, eframe::egui::Event::PointerButton { pos, pressed: true, .. } if !page.contains(*pos)))
        });
        if !pressed_outside {
            return;
        }
        let window = HWND(window as *mut _);
        let Some(surface) = self.web_preview_state.surface.as_ref().map(|surface| HWND(surface.handle() as *mut _)) else { return };
        // Every window below the surface, at any depth: the host's window and the windows WebView2 creates inside it.
        fn below(parent: HWND, out: &mut Vec<HWND>) {
            let mut next = unsafe { GetWindow(parent, GW_CHILD) }.ok().filter(|hwnd| !hwnd.0.is_null());
            while let Some(hwnd) = next {
                out.push(hwnd);
                below(hwnd, out);
                next = unsafe { GetWindow(hwnd, GW_HWNDNEXT) }.ok().filter(|hwnd| !hwnd.0.is_null());
            }
        }
        let mut inside = Vec::new();
        below(surface, &mut inside);
        // The thread whose input queue holds the keyboard focus inside the surface.
        let mut owner = None;
        let mut seen = Vec::new();
        for &hwnd in &inside {
            let thread = unsafe { GetWindowThreadProcessId(hwnd, None) };
            if thread == 0 || seen.contains(&thread) {
                continue;
            }
            seen.push(thread);
            let mut info: GUITHREADINFO = unsafe { std::mem::zeroed() };
            info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
            let focused = unsafe { GetGUIThreadInfo(thread, &mut info) }.is_ok()
                && !info.hwndFocus.0.is_null()
                && unsafe { IsChild(surface, info.hwndFocus) }.as_bool();
            if focused {
                owner = Some(thread);
                break;
            }
        }
        let this_thread = unsafe { GetCurrentThreadId() };
        let joined = owner.filter(|&thread| thread != this_thread && unsafe { AttachThreadInput(this_thread, thread, true) }.as_bool());
        // SAFETY: `window` is this application's own window. SetFocus and SetForegroundWindow run on the thread that owns it,
        // and the queues stay joined only while they run.
        unsafe {
            let _ = SetFocus(Some(window));
            let _ = SetForegroundWindow(window);
        }
        if let Some(thread) = joined {
            unsafe {
                let _ = AttachThreadInput(this_thread, thread, false);
            }
        }
    }

    #[cfg(not(windows))]
    pub(super) fn return_focus_from_board(&self, _ctx: &Context) {}

    /// The side panels that float over the board instead of docking beside it, from the same geometry `draw_frame`
    /// draws with (`frame::editor_frame` on the open view).
    fn floating_docks(&self, ctx: &Context) -> Vec<Rect> {
        let view = self.view_ref();
        let geometry = crate::frame::editor_frame(ctx.content_rect(), view.left_open, view.left_width, view.right_open, view.right_width);
        geometry.left.filter(|_| !geometry.left_docked).into_iter().collect()
    }

    pub(super) fn draw_web_board(&mut self, ui: &mut Ui, board: Rect) {
        let palette = crate::theme::palette(ui.ctx());
        // The floating side dock cuts the board (`visible_board`); the toolbar and the page both use what it leaves.
        let docks = self.floating_docks(ui.ctx());
        let visible = visible_board(board, &docks);
        let view_width = self.view_group_rect.map_or(0.0, |r| r.width());
        let toolbar_width = self.web_preview_state.toolbar_width.unwrap_or(WEB_TOOLBAR_WIDTH_GUESS);
        let mut layout = web_toolbar_layout(visible, toolbar_width, view_width);
        let compact = visible.width() < 590.0;
        let mode = self.web_preview_state.source_view;
        if mode != SourceView::Preview {
            let mut editor = layout.page;
            if mode == SourceView::Split {
                editor.max.x = editor.center().x;
                layout.page.min.x = editor.right();
            }
            self.draw_source_view(ui, editor, &palette);
        }
        #[cfg(windows)]
        { self.web_preview_state.board = (mode != SourceView::Source).then_some(layout.page); self.web_preview_state.page_area = self.web_preview_state.board; }
        let reason = self.web_runtime_unavailable.clone();
        let runtime = reason.as_deref();
        if let Some(message) = runtime.or(self.web_preview_state.failure).filter(|_| mode != SourceView::Source) {
            let rect = Rect::from_center_size(layout.page.center(), Vec2::new(layout.page.width(), 72.0));
            let mut row = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            row.vertical_centered(|ui| {
                ui.label(crate::i18n::tr(message));
                if runtime.is_some() {
                    for (format, label) in [("html", "HTML 내보내기"), ("zip", "ZIP 내보내기")] {
                        if crate::widgets::labeled_button(ui, &palette, None, label, false).clicked() {
                            self.invoke_ui("file.export", json!({"format": format, "scope":"all"}));
                        }
                    }
                } else if crate::widgets::labeled_button(ui, &palette, None, "다시 시도", false).clicked() {
                    self.invoke_ui("web.refresh", json!({}));
                }
            });
        }
        if let Some(doc) = self.web_document() {
            let path = self.open_web_path(doc).to_owned();
            let editing = self.web_preview_state.edit_mode;
            let toolbar = super::chrome::float_bar(ui.ctx(), &palette, "web-toolbar", layout.toolbar,
                super::chrome::FloatPlace::TopLeft, super::chrome::Bar::View, |ui| {
                    // As high as the view pill, so the two pills match.
                    ui.set_min_height(crate::theme::VIEW_GROUP_HEIGHT - 2.0 * crate::theme::VIEW_GROUP_PADDING);
                    let views = [(SourceView::Preview, "미리보기"), (SourceView::Source, "소스"), (SourceView::Split, "분할 보기")];
                    let mut selected = mode;
                    if compact {
                        let label = crate::i18n::tr(views.iter().find(|v| v.0 == mode).unwrap().1);
                        let combo = egui::ComboBox::from_id_salt("web-view").width(86.0)
                            .selected_text(label.as_ref()).show_ui(ui, |ui| {
                                for (view, label) in views { ui.selectable_value(&mut selected, view, crate::i18n::tr(label)); }
                            });
                        crate::widgets::accessible_name(&combo.response, &label);
                    } else {
                        for (view, label) in views { ui.selectable_value(&mut selected, view, crate::i18n::tr(label)); }
                    }
                    if mode != selected {
                        if selected == SourceView::Source && editing { self.set_web_edit_mode(false); }
                        self.web_preview_state.source_view = selected;
                    }
                    if mode == SourceView::Source { return; }
                    let refresh = ui.add_enabled(runtime.is_none(), egui::Button::new(crate::i18n::tr("새로 고침")));
                    if let Some(reason) = runtime { crate::widgets::disabled_reason(&refresh, &crate::i18n::tr(reason)); }
                    if refresh.clicked() { self.invoke_ui("web.refresh", json!({})); }
                    if self.web_preview_state.deadline.is_some() && self.web_preview_state.failure.is_none() { ui.spinner(); }
                    // Windows only: the page host is, and elsewhere the board only exports.
                    let label = if editing { "편집 끄기" } else { "편집 모드" };
                    if cfg!(windows) && runtime.is_none() {
                        let toggle = crate::widgets::labeled_button(ui, &palette, None, label, editing);
                        crate::widgets::toggle_state(&toggle, editing);
                        if toggle.clicked() {
                            self.invoke_ui("web.edit_mode", json!({ "on": !editing }));
                        }
                    }
                    if crate::widgets::labeled_button(ui, &palette, None, "원본 요소 편집", false).clicked() {
                        self.left_tab_to(board::LeftTab::Layers);
                        self.invoke_ui("web.open_file", json!({ "path": path }));
                    }
                });
            self.web_preview_state.toolbar_width = Some(toolbar.width());
            self.draw_web_edit_notice(ui.ctx(), &palette, layout.page);
        }
    }
}

/// The clear gap between a toolbar row and the page below it, and between two toolbar rows (at least 8 points).
const WEB_TOOLBAR_GAP: f32 = 8.0;
/// The toolbar pill's width before a frame has measured it.
const WEB_TOOLBAR_WIDTH_GUESS: f32 = 240.0;

/// `board` without the floating side docks on its edges (D1): a dock at the left edge cuts the board from the left, a
/// dock at the right edge from the right. A dock elsewhere on the board changes nothing here.
fn visible_board(board: Rect, docks: &[Rect]) -> Rect {
    docks.iter().fold(board, |b, dock| {
        if !dock.intersect(b).is_positive() {
            b
        } else if dock.left() <= b.left() + 0.5 {
            Rect::from_min_max(Pos2::new(dock.right().min(b.right()), b.top()), b.max)
        } else if dock.right() >= b.right() - 0.5 {
            Rect::from_min_max(b.min, Pos2::new(dock.left().max(b.left()), b.bottom()))
        } else {
            b
        }
    })
}

/// Where the web board's toolbar and page go on `visible` (the board without the floating side docks). The toolbar pill sits
/// at the top left and the view pill at the top right, on one row when both fit side by side, otherwise the toolbar takes a
/// second row. The page starts `WEB_TOOLBAR_GAP` below the last row, so no control floats over it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct WebToolbarLayout {
    /// The board the toolbar pill is placed on (`float_bar`, `FloatPlace::TopLeft`).
    toolbar: Rect,
    /// The page: the visible board below the rows.
    page: Rect,
}

fn web_toolbar_layout(visible: Rect, toolbar_width: f32, view_width: f32) -> WebToolbarLayout {
    let inset = crate::theme::FLOAT_INSET;
    let pill = crate::theme::VIEW_GROUP_HEIGHT;
    let one_row = 2.0 * inset + toolbar_width + WEB_TOOLBAR_GAP + view_width <= visible.width();
    // The pill's row top: a `TopLeft` float sits `inset` below the board it is placed on.
    let toolbar_top = if one_row { visible.top() } else { visible.top() + pill + WEB_TOOLBAR_GAP };
    let rows_bottom = toolbar_top + inset + pill;
    let page_top = (rows_bottom + WEB_TOOLBAR_GAP).min(visible.bottom());
    WebToolbarLayout {
        toolbar: Rect::from_min_max(egui::Pos2::new(visible.left(), toolbar_top), visible.max),
        page: Rect::from_min_max(egui::Pos2::new(visible.left(), page_top), visible.max),
    }
}

/// One file per desktop process. A launch truncates it after the previous child has stopped.
fn preview_stderr_path() -> PathBuf {
    std::env::temp_dir().join(format!("designllm-preview-{}.err", std::process::id()))
}

/// How much of the end of the stderr file is read for the reason. The child writes its reason as one error line last, a few
/// hundred bytes; 16 KiB leaves room for its diagnostics. Set without a measurement.
const PREVIEW_STDERR_TAIL_BYTES: u64 = 16 * 1024;

/// Ignore excessively large logs. The child's final diagnostic usually fits in the bounded tail.
const PREVIEW_STDERR_MAX_BYTES: u64 = 1024 * 1024;

/// The end of the preview's stderr file, at most `PREVIEW_STDERR_TAIL_BYTES`. Empty when the file is missing, unreadable or larger
/// than `PREVIEW_STDERR_MAX_BYTES`.
fn read_preview_stderr(path: &Path) -> String {
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let Ok(length) = file.metadata().map(|meta| meta.len()) else {
        return String::new();
    };
    if length > PREVIEW_STDERR_MAX_BYTES {
        return String::new();
    }
    let mut tail = Vec::new();
    let read = file
        .seek(SeekFrom::Start(length.saturating_sub(PREVIEW_STDERR_TAIL_BYTES)))
        .and_then(|_| file.take(PREVIEW_STDERR_TAIL_BYTES).read_to_end(&mut tail));
    match read {
        Ok(_) => String::from_utf8_lossy(&tail).into_owned(),
        Err(_) => String::new(),
    }
}

#[derive(Clone)]
pub(super) struct SourceDraft {
    pub hash: String,
    pub text: String,
    pub revision: u64,
}

impl DesktopApp {
    fn draw_source_view(&mut self, ui: &mut Ui, bounds: Rect, palette: &crate::theme::Palette) {
        let (Some(doc), Some(active)) = (self.web_document(), &self.active) else { return };
        let path = self.open_web_path(doc).to_owned();
        let Some(file) = doc.files.get(&path) else { return };
        let mut panel = ui.new_child(egui::UiBuilder::new().max_rect(bounds.shrink(8.0)).layout(egui::Layout::top_down(egui::Align::Min)));
        panel.set_clip_rect(bounds);
        let id = egui::Id::new(("web-source", &active.id, &path));
        let key = (active.id.clone(), path.clone());
        let mut draft = self.web_sources.get(&key).cloned().unwrap_or_else(|| SourceDraft {
            hash: file.sha256.clone(), text: file.content.clone(), revision: active.revision,
        });
        let dirty = draft.text != file.content;
        let stale = dirty && draft.hash != file.sha256;
        let mut picked = None;
        let mut apply = false;
        let mut revert = false;
        panel.horizontal_wrapped(|ui| {
            for name in doc.files.keys() {
                let changed = if name == &path { dirty } else { self.web_sources.contains_key(&(active.id.clone(), name.clone())) };
                let issues = self.lint_warnings.iter().filter(|d| d.node_id.as_ref() == Some(name)).count();
                let mut title = name.clone();
                if changed { title.push_str(" *"); }
                if issues > 0 { title.push_str(&format!(" ({issues})")); }
                if ui.selectable_label(name == &path, title).clicked() { picked = Some(name.clone()); }
            }
        });
        panel.horizontal(|ui| {
            let save = ui.add_enabled(dirty && !stale, egui::Button::new(crate::i18n::tr("적용")));
            let reset = ui.add_enabled(dirty, egui::Button::new(crate::i18n::tr("되돌리기")));
            let unchanged = crate::i18n::tr("변경 사항이 없습니다");
            let reason = if stale { crate::i18n::tr("원본 파일이 바뀌었습니다. 초안을 복사한 뒤 되돌리세요") } else { unchanged.clone() };
            crate::widgets::disabled_reason(&save, &reason);
            crate::widgets::disabled_reason(&reset, &unchanged);
            apply = save.clicked();
            revert = reset.clicked();
        });
        if stale { panel.colored_label(palette.danger, crate::i18n::tr("원본 파일이 바뀌었습니다. 초안을 복사한 뒤 되돌리세요")); }
        egui::ScrollArea::vertical().id_salt(id.with("issues")).max_height(90.0).show(&mut panel, |ui| {
            for issue in self.lint_warnings.iter().filter(|d| d.node_id.as_ref() == Some(&path)) {
                let (label, color) = super::lint::appearance(issue, palette);
                let message = super::selection::warning_text(issue, ArtifactKind::WebCode, self.artifact.as_ref());
                ui.colored_label(color, format!("{label} · {}", crate::i18n::tr(&message)));
            }
        });
        if !dirty || revert {
            draft.hash.clone_from(&file.sha256);
            draft.text.clone_from(&file.content);
            draft.revision = active.revision;
        }
        egui::ScrollArea::both().id_salt(id.with("scroll")).show(&mut panel, |ui| {
            let source = ui.add(egui::TextEdit::multiline(&mut draft.text).id(id.with("field")).code_editor().desired_width(f32::INFINITY).desired_rows(24));
            crate::widgets::accessible_name(&source, &path);
        });
        let args = apply.then(|| json!({"path":path, "expected_hash":draft.hash, "content":draft.text}));
        if draft.text != file.content { self.web_sources.insert(key, draft); } else { self.web_sources.remove(&key); }
        if let Some(args) = args {
            self.invoke_ui("web.replace_source", args);
        } else if let Some(name) = picked {
            self.invoke_ui("web.open_file", json!({"path":name}));
        }
    }
}
