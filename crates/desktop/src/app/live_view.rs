use super::*;
use designllm_bridge::live_view::{self as prefs, Activity};
use designllm_contracts::Rect as Bounds;
use eframe::egui::{Stroke, StrokeKind};
mod replay;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod pending_tests;
use replay::{Action, Step, Target};

#[derive(Clone)]
struct Batch {
    artifact: String,
    agent: String,
    read_only: bool,
    revision: Option<u64>,
    base: Option<u64>,
    request: Option<String>,
    follow: bool,
    forced: bool,
    steps: Vec<Step>,
}

/// UI-channel calls that the catalog marks as changes but that the feed shows as reads, like the other UI reads: a screenshot
/// captures the window and changes no document.
const READ_ONLY_CALLS: &[&str] = &["ui.screenshot"];

impl Batch {
    fn new(event: &Activity, before: Option<&Artifact>, after: Option<&Artifact>) -> Self {
        let follow = !event.failed
            && !event.artifact.is_empty()
            && (event.method.starts_with("render.")
                || crate::rpc::method_traits(&event.method).writes_revision
                || matches!(
                    event.method.as_str(),
                    "artifact.open" | "artifact.create" | "artifact.inspect" | "selection.set" | "context.read" | "figure.render_link"
                ));
        Self {
            artifact: event.artifact.clone(),
            agent: event.agent.clone(),
            read_only: READ_ONLY_CALLS.contains(&event.method.as_str())
                || designllm_bridge::catalog::tools_for(designllm_bridge::catalog::Scope::Workspace)
                    .iter().find(|tool| tool.method == event.method).is_some_and(|tool| tool.hints.read_only),
            revision: event.revision,
            base: event.base,
            request: event.request_id.clone(),
            forced: event.forced,
            follow,
            steps: replay::derive(event, before, after),
        }
    }
    fn interval(&self) -> Duration {
        Duration::from_millis(120).min(Duration::from_secs(3) / self.steps.len().max(1) as u32)
    }
}

struct Playing {
    batch: Arc<Batch>,
    start: Instant,
    index: usize,
    clicked: bool,
}

#[derive(Clone)]
struct Overlay {
    action: Action,
    id: String,
    page: Option<u32>,
    rect: Option<Bounds>,
    old: Option<(u32, Bounds)>,
    label: String,
    started: Instant,
    batch: Arc<Batch>,
}

impl Overlay {
    fn remaining(&self, now: Instant) -> Duration {
        Duration::from_millis(3500).saturating_sub(now.saturating_duration_since(self.started))
    }
    fn alpha(&self, now: Instant) -> f32 {
        (self.remaining(now).as_secs_f32() / 0.5).clamp(0., 1.)
    }
}

#[derive(Default)]
pub(super) struct LiveView {
    pub enabled: bool,
    path: Option<PathBuf>,
    forced: Option<bool>,
    sender_forced: bool,
    refreshed: Option<Instant>,
    input: Option<mpsc::Sender<Activity>>,
    subscription: Option<prefs::Subscription>,
    ready: Option<Receiver<Batch>>,
    pending: VecDeque<(Arc<Batch>, bool)>,
    feed: VecDeque<(Arc<Batch>, usize)>,
    seen: VecDeque<String>,
    show_reads: bool,
    /// Feed rows that came in while the activity tab was not shown (its badge); opening the tab clears them.
    pub(super) unread: usize,
    /// The activity feed is the right dock's shown tab (set by `draw_right_dock` each frame).
    pub(super) activity_shown: bool,
    overlays: Vec<Overlay>,
    marked: Vec<Overlay>,
    pub(super) cell_rects: std::cell::RefCell<HashMap<(usize, ((u32, u32), (u32, u32))), Rect>>,
    playing: Option<Playing>,
    navigating: Option<Instant>,
    lookup: Option<PageLookup>,
    previous: VecDeque<(String, u64, u32, BTreeMap<String, Bounds>)>,
    pub(super) commands: HashMap<u64, Activity>,
}

struct PageLookup {
    batch: Arc<Batch>,
    revision: u64,
    next: u32,
    found: HashMap<(String, Option<(u32, u32)>), Vec<(u32, Bounds)>>,
}

impl LiveView {
    pub(super) fn can_toggle(&self) -> bool {
        self.forced.is_none()
    }
    pub(super) fn remember_page(&mut self, index: u32, page: board::PageTexture) {
        if self.enabled {
            self.previous.push_front((page.artifact_id, page.revision, index, page.frames));
            self.previous.truncate(12);
        }
    }

    fn previous_rect(&self, batch: &Batch, t: &Target) -> Option<(u32, Bounds)> {
        if !t.first {
            return None;
        }
        self.previous
            .iter()
            .filter(|(id, rev, i, _)| id == &batch.artifact && Some(*rev) == batch.base && t.page.is_none_or(|p| *i == p))
            .find_map(|(_, _, i, frames)| frames.get(&t.id).map(|b| (*i, *b)))
    }
    fn connect(&mut self, workspace: &Path, wake: Context) {
        self.path = prefs::settings_path();
        self.forced = prefs::env_override();
        self.enabled = prefs::enabled_at(self.path.as_deref(), self.forced);
        self.refreshed = Some(Instant::now());
        let (tx, rx) = mpsc::channel::<Activity>();
        let (prepared, ready) = mpsc::sync_channel(32);
        let input = tx.clone();
        let client = designllm_bridge::Client::with_role(workspace, designllm_bridge::ClientRole::Cli);
        match prefs::listen(workspace, move |activity| input.send(activity).is_ok()) {
            Ok(subscription) => self.subscription = Some(subscription),
            Err(e) => {
                eprintln!("designllm: live view: {e}");
                return;
            }
        }
        if std::thread::Builder::new()
            .name("live-view-prepare".into())
            .spawn(move || {
                let mut cached = VecDeque::<Artifact>::new();
                for mut event in rx {
                    if !event.forced && !prefs::enabled() {
                        continue;
                    }
                    if !event.failed && event.method == "proposal.apply" {
                        if let Some(details) = event
                            .proposal
                            .as_ref()
                            .and_then(|id| client.call("proposal.get", json!({"proposal_id":id})).ok())
                        {
                            let cs = &details["proposal"]["change_set"];
                            event.operations = cs["operations"].as_array().cloned().unwrap_or_default();
                            event.base = cs["base_revision"].as_u64();
                        }
                    }
                    let mut snapshot = |rev: Option<u64>| -> Option<Artifact> {
                        if let Some(pos) = cached.iter().position(|a| a.id == event.artifact && Some(a.revision) == rev) {
                            return cached.remove(pos);
                        }
                        let value =
                            client.call("artifact.inspect", json!({"artifact_id":event.artifact,"revision":rev})).ok()?;
                        Artifact::deserialize(value).ok()
                    };
                    let objects = !event.operations.is_empty() || !event.ids.is_empty() || event.range.is_some();
                    let before = if objects { event.base.and_then(|r| snapshot(Some(r))) } else { None };
                    let after = if objects { snapshot(event.revision) } else { None };
                    let batch = Batch::new(&event, before.as_ref(), after.as_ref());
                    for artifact in [before, after].into_iter().flatten() {
                        cached.push_back(artifact);
                    }
                    while cached.len() > 2 {
                        cached.pop_front();
                    }
                    if prepared.send(batch).is_err() {
                        break;
                    }
                    wake.request_repaint();
                }
            })
            .is_ok()
        {
            self.input = Some(tx);
            self.ready = Some(ready);
        }
    }

    fn reset(&mut self) {
        self.playing = None;
        self.overlays.clear();
        self.marked.clear();
        self.cell_rects.borrow_mut().clear();
        self.pending.clear();
        self.feed.clear();
        self.seen.clear();
        self.commands.clear();
        self.navigating = None;
        self.lookup = None;
        self.previous.clear();
    }

    pub(super) fn toggle(&mut self) -> Result<(), String> {
        if self.forced.is_some() {
            return Err(crate::i18n::tr("DESIGNLLM_LIVE_VIEW 환경 변수로 설정되어 있습니다").into_owned());
        }
        let next = !self.enabled;
        if let Some(path) = &self.path {
            save(path, next).map_err(|e| format!("{} · {e}", crate::i18n::tr(settings::SETTINGS_SAVE_FAILED)))?;
        } else if self.refreshed.is_some() {
            return Err(crate::i18n::tr(settings::SETTINGS_SAVE_FAILED).into_owned());
        }
        self.enabled = next;
        self.sender_forced = false;
        if !next {
            self.reset();
        }
        Ok(())
    }

    pub(super) fn completed(&mut self, ticket: u64, reply: &DltResult<RpcPayload>) {
        let Some(mut call) = self.commands.remove(&ticket) else { return };
        if let (Some(input), Ok(RpcPayload::Json(value))) = (&self.input, reply) {
            call.revision = value["revision"].as_u64().or(call.revision);
            call.request_id = value["request_id"].as_str().map(str::to_owned);
            let _ = input.send(call);
        }
    }

    fn ingest(&mut self, batch: Batch) {
        if let Some(key) = &batch.request {
            if self.seen.contains(key) {
                return;
            }
            self.seen.push_back(key.clone());
            if self.seen.len() > 256 {
                self.seen.pop_front();
            }
        }
        let batch = Arc::new(batch);
        // A read the feed hides (`show_reads` off) is no new row, so it adds no unread count either.
        let shown = !batch.read_only || self.show_reads;
        for index in 0..batch.steps.len() {
            if index > 0 && batch.steps[index - 1].action == batch.steps[index].action { continue; }
            self.feed.push_front((batch.clone(), index));
            self.feed.truncate(96);
            // New activity never switches the tab; it only counts on the tab while the user is elsewhere.
            if shown && !self.activity_shown {
                self.unread += 1;
            }
        }
        if batch.follow {
            // Only the newest batch of an artifact waits: while the window is busy the queue would otherwise grow and then
            // replay a stale backlog. A step the user clicked in the feed stays.
            self.pending.retain(|(queued, clicked)| *clicked || queued.artifact != batch.artifact);
            self.pending.push_back((batch, false));
        }
    }

    /// Whether a newer batch of the agent's activity for `artifact` waits, so an older one of it need not be played.
    fn newer_batch_waits(&self, artifact: &str) -> bool {
        self.pending.iter().any(|(queued, clicked)| !clicked && queued.artifact == artifact)
    }

    /// What the viewer draws over the board of `artifact`: the timed overlays still running (kind by action, `cell` for a
    /// workbook cell, `resize` for a size change), then the last batch's thin outline as kind `recent`. The timed ones are
    /// gone at their end, and `recent` has no `remaining_ms`: it stays until the next change.
    pub(super) fn overlay_state(&self, now: Instant, artifact: Option<&str>) -> Vec<Value> {
        let timed = self.overlays.iter().filter(|o| Some(o.batch.artifact.as_str()) == artifact && !o.remaining(now).is_zero()).map(|o| {
            let kind = if o.id.contains('!') { "cell" } else { match o.action {
                Action::Create => "create", Action::Move => "move", Action::Resize => "resize", Action::Delete => "delete",
                Action::Text => "text", Action::Select | Action::Visit => "select",
            }};
            let mut state = self.overlay_json(o, kind);
            state["remaining_ms"] = json!(o.remaining(now).as_millis() as u64);
            state
        });
        let recent = self.marked.iter().filter(|mark| {
            Some(mark.batch.artifact.as_str()) == artifact && !self.overlays.iter().any(|o| o.id == mark.id && Arc::ptr_eq(&o.batch, &mark.batch) && !o.remaining(now).is_zero())
        }).map(|mark| self.overlay_json(mark, "recent"));
        timed.chain(recent).collect()
    }

    fn overlay_json(&self, o: &Overlay, kind: &str) -> Value {
        let cell_rect = o.id.split_once('!').and_then(|(sheet, addr)| {
            let key = (sheet.parse::<usize>().ok()?.checked_sub(1)?, workbook::merge_range(addr)?);
            self.cell_rects.borrow().get(&key).map(|r| json!({"x":r.min.x,"y":r.min.y,"width":r.width(),"height":r.height()}))
        });
        json!({"kind":kind, "ids":[o.id], "rect":cell_rect.unwrap_or_else(|| json!(o.rect)), "rect_space":if o.id.contains('!') { "screen_px" } else { "page_emu" }, "page_index":o.page, "label":o.label})
    }

    pub(super) fn cell_flashes(&self, artifact: &str) -> Vec<(usize, ((u32, u32), (u32, u32)), f32, &str)> {
        let now = Instant::now();
        self.overlays.iter().filter(|o| o.batch.artifact == artifact && !o.remaining(now).is_zero()).chain(self.marked.iter().filter(|mark| {
            mark.batch.artifact == artifact && !self.overlays.iter().any(|o| o.id == mark.id && Arc::ptr_eq(&o.batch, &mark.batch) && !o.remaining(now).is_zero())
        })).filter_map(|o| {
            let (s, addr) = o.id.split_once('!')?;
            let age = now.saturating_duration_since(o.started).as_secs_f32();
            let progress = if o.remaining(now).is_zero() { 0.8 } else { 1. - o.alpha(now) * if age < 0.25 { 1. } else { 0.55 } };
            Some((s.parse::<usize>().ok()?.checked_sub(1)?, workbook::merge_range(addr)?, progress, o.label.as_str()))
        }).collect()
    }
}

fn save(path: &Path, enabled: bool) -> std::io::Result<()> {
    let _guard = settings::SettingsLock::acquire(path)?;
    let mut settings: serde_json::Map<String, Value> = match std::fs::read(path) {
        Ok(b) => serde_json::from_slice(&b)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
        Err(e) => return Err(e),
    };
    settings.insert("live_view".into(), enabled.into());
    settings::write_atomic(path, &serde_json::to_string_pretty(&settings)?)
}

fn range_bounds(page: &RenderPage, target: &Target) -> Vec<(u32, Bounds)> {
    let Some((start, end)) = target.range else { return Vec::new() };
    let mut lines = Vec::new();
    for region in &page.source_map {
        let Some(r) = region.logical_range.as_ref().filter(|r| r.paragraph_id == target.id) else { continue };
        let (lo, hi) = (start.max(r.start), end.min(r.end));
        if lo > hi || (lo == hi && start != end) {
            continue;
        }
        let (lo, hi) = ((lo - r.start) as usize, (hi - r.start) as usize);
        let n = (r.end - r.start) as usize;
        let edge = |at: usize| {
            if let Some(g) = region.grapheme_rects.get(at) {
                return g.x;
            }
            if at == n {
                return region.bounds.x + region.bounds.width;
            }
            // Some imported runs carry their advances only on the shaped primitive.
            for primitive in &page.primitives {
                if let designllm_contracts::Primitive::Text { node_id, bounds, origin, shaped, .. } = primitive {
                    if node_id == &region.node_id && bounds == &region.bounds && shaped.grapheme_rects.len() == n {
                        return origin.x + shaped.grapheme_rects[at].x;
                    }
                }
            }
            region.bounds.x + (i128::from(region.bounds.width) * at as i128 / n.max(1) as i128) as i64
        };
        let rect = region.grapheme_rects.get(lo..hi).and_then(multi::union_of).unwrap_or_else(|| {
            let (x, right) = (edge(lo), edge(hi));
            Bounds { x: x.min(right), width: (right - x).abs().max(EMU_PER_PT), ..region.bounds }
        });
        lines.push((page.page_index, rect));
    }
    lines
}

impl DesktopApp {
    pub(super) fn live_view_menu_item(&mut self, ui: &mut Ui, p: &crate::theme::Palette) {
        let response = ui
            .add_enabled_ui(self.live.forced.is_none(), |ui| {
                crate::widgets::menu_item(ui, p, Some(""), "작업 과정 보기", "", self.live.enabled)
            })
            .inner
            .on_disabled_hover_text(crate::i18n::tr("DESIGNLLM_LIVE_VIEW 환경 변수로 설정되어 있습니다"));
        if response.clicked() {
            self.invoke_ui("view.live_view", json!({}));
        }
    }
    pub(crate) fn with_live_view(mut self, workspace: &Path, ctx: &Context) -> Self {
        self.live.connect(workspace, ctx.clone());
        self
    }
    pub(super) fn tick_live_view(&mut self, ctx: &Context) {
        let now = Instant::now();
        if self.live.path.is_some() && self.live.refreshed.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(1)) {
            self.live.refreshed = Some(now);
            let enabled = self.live.sender_forced || prefs::enabled_at(self.live.path.as_deref(), self.live.forced);
            if !enabled && self.live.enabled {
                self.live.reset();
            }
            self.live.enabled = enabled;
        }
        let mut received = false;
        while let Some(batch) = self.live.ready.as_ref().and_then(|rx| rx.try_recv().ok()) {
            if batch.forced && self.live.forced != Some(false) {
                self.live.sender_forced = true;
                self.live.enabled = true;
            }
            if self.live.enabled {
                self.live.ingest(batch);
                received = true;
            }
        }
        if !self.live.enabled {
            return;
        }
        if received && ctx.input(|i| i.viewport().minimized == Some(true)) {
            #[cfg(windows)]
            if let Some(hwnd) = self.parent_hwnd {
                use windows::Win32::{
                    Foundation::HWND,
                    UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE},
                };
                // This is our own eframe window. Restore its previous size without activating it.
                unsafe {
                    let _ = ShowWindow(HWND(hwnd as *mut _), SW_SHOWNOACTIVATE);
                }
            }
            #[cfg(not(windows))]
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        }
        self.live.overlays.retain(|o| !o.remaining(now).is_zero());
        if !self.live.overlays.is_empty() { ctx.request_repaint_after(Duration::from_millis(100)); }
        let busy = self.protect_editor_input() || self.workbook_live_busy();
        if busy {
            if let Some(p) = self.live.playing.take() {
                // The rest of the interrupted batch waits, unless a newer batch of its artifact already does.
                if p.clicked || !self.live.newer_batch_waits(&p.batch.artifact) {
                    let remaining = Batch { steps: p.batch.steps[p.index..].to_vec(), ..(*p.batch).clone() };
                    self.live.pending.push_front((Arc::new(remaining), p.clicked));
                }
            }
            return;
        }
        if self.live.playing.is_none() {
            // A batch below the revision the work list shows for its artifact is stale: later changes are already in it.
            let artifacts = &self.artifacts;
            self.live.pending.retain(|(batch, clicked)| {
                *clicked || batch.revision.is_none_or(|revision| {
                    artifacts.iter().find(|listed| listed.id == batch.artifact).is_none_or(|listed| revision >= listed.revision)
                })
            });
            let Some((batch, clicked)) = self.live.pending.front().cloned() else { return };
            if self.active.as_ref().is_none_or(|a| a.id != batch.artifact) || self.screen != Screen::Editor {
                if !self.can_follow_agent() {
                    return;
                }
                if let Some(a) = self.artifacts.iter().find(|a| a.id == batch.artifact).cloned() {
                    self.activate_live_artifact(a);
                } else if self.live.navigating.is_none() {
                    self.call("workspace.list", json!({}), PendingAction::WorkspaceList);
                }
                let start = *self.live.navigating.get_or_insert(now);
                if start.elapsed() > Duration::from_secs(4) {
                    self.live.pending.pop_front();
                    self.live.navigating = None;
                }
                return;
            }
            if self
                .artifact
                .as_ref()
                .is_none_or(|a| a.id != batch.artifact || batch.revision.is_some_and(|r| a.revision < r))
            {
                if let Some(revision) = batch.revision.filter(|r| self.active.as_ref().is_some_and(|a| a.revision < *r)) {
                    if self.advance_event_revision(&json!({"event":"artifact.changed","revision":revision})) {
                        self.refresh_active_contents();
                    }
                }
                ctx.request_repaint_after(Duration::from_millis(50));
                let start = *self.live.navigating.get_or_insert(now);
                if start.elapsed() < Duration::from_secs(4) {
                    return;
                }
            }
            if self.prepare_live_pages(&batch, ctx) {
                return;
            }
            self.live.pending.pop_front();
            self.live.navigating = None;
            if batch.steps.iter().any(|s| !matches!(s.action, Action::Visit | Action::Select)) {
                self.live.marked.clear();
            }
            let targets = batch.steps.iter().flat_map(|s| &s.targets).flat_map(|target| {
                let old = target.old.map(|(page, bounds)| Target { page: Some(page), bounds: Some(bounds), intermediate: true, range: None, ..target.clone() });
                std::iter::once(target.clone()).chain(old)
            }).collect();
            let combined = Step { action: Action::Visit, label: String::new(), targets };
            self.reveal_live_step(&combined, clicked);
            self.live.playing =
                Some(Playing { batch, start: now, index: usize::MAX, clicked });
        }
        let p = self.live.playing.as_ref().unwrap();
        let elapsed_index = (now.saturating_duration_since(p.start).as_secs_f64() / p.batch.interval().as_secs_f64()) as usize;
        if elapsed_index >= p.batch.steps.len() && p.index == p.batch.steps.len() - 1 {
            self.live.playing = None;
            ctx.request_repaint();
            return;
        }
        let index = elapsed_index.min(p.batch.steps.len() - 1);
        if p.index != index {
            let first = p.index.wrapping_add(1);
            let batch = p.batch.clone();
            let clicked = p.clicked;
            for step in &batch.steps[first..=index] {
                let started = now;
                for target in &step.targets {
                    let rects = self.live_target_rects(step, target, clicked);
                    let old = target.old.map(|old| self.live.previous_rect(&batch, target).unwrap_or(old));
                    let rects: Vec<_> = if rects.is_empty() { vec![(target.page, target.bounds)] }
                        else { rects.into_iter().map(|(page, rect)| (Some(page), Some(rect))).collect() };
                    for (page, rect) in rects {
                        let overlay = Overlay { action: step.action, id: target.id.clone(), page,
                            rect: if target.id.contains('!') { None } else { rect }, old, label: step.label.clone(), started, batch: batch.clone() };
                        if !matches!(step.action, Action::Visit | Action::Select) {
                            self.live.marked.retain(|mark| mark.id != overlay.id || mark.page != overlay.page);
                        }
                        if !matches!(step.action, Action::Visit | Action::Select | Action::Delete) { self.live.marked.push(overlay.clone()); }
                        self.live.overlays.push(overlay);
                    }
                }
            }
            let p = self.live.playing.as_mut().unwrap();
            p.index = index;
            if self.active.as_ref().is_some_and(|a| a.kind.is_workbook()) { self.reveal_live_step(&batch.steps[index], clicked); }
        }
        ctx.request_repaint_after(Duration::from_millis(8));
    }

    fn prepare_live_pages(&mut self, batch: &Arc<Batch>, ctx: &Context) -> bool {
        let Some(a) = self.active.as_ref() else { return false };
        if a.kind.is_workbook() || a.kind == ArtifactKind::WebCode {
            return false;
        }
        let missing = |i: &u32| self.page_textures.get(i).is_none_or(|p| p.revision != a.revision);
        let targets = || batch.steps.iter().flat_map(|s| &s.targets);
        if matches!(a.kind, ArtifactKind::Docx | ArtifactKind::Hwp | ArtifactKind::Hwpx) {
            let revision = a.revision;
            if self.live.lookup.as_ref().is_none_or(|l| !Arc::ptr_eq(&l.batch, batch) || l.revision != revision) {
                self.live.lookup = Some(PageLookup { batch: batch.clone(), revision, next: 0, found: HashMap::new() });
            }
            if self.pending.values().any(|p| matches!(p.action, PendingAction::LivePage)) {
                return true;
            }
            if !targets().any(|t| !t.id.is_empty() && self.live_geometry(t).is_empty()) {
                return false;
            }
            let lookup = self.live.lookup.as_mut().unwrap();
            if let Some(i) = (lookup.next..self.total_pages.max(1)).find(missing) {
                lookup.next = i + 1;
                // Read the normal layout's source map. The one-pixel crop avoids loading offscreen page textures.
                let params = json!({"artifact_id":a.id,"expected_revision":revision,"page_index":i,"include_node_frames":true,
                    "region":{"x":0,"y":0,"width":1,"height":1},"profile":{"dpi":72,"transparent":false}});
                return self.call("render.get", params, PendingAction::LivePage).is_some();
            }
            return false;
        }
        let next = targets().filter_map(|t| t.page).find(missing);
        // Navigation fills the normal board cache once, before the replay clock starts.
        if let Some(i) = next {
            let start = *self.live.navigating.get_or_insert_with(Instant::now);
            if start.elapsed() < Duration::from_secs(5) {
                self.request_page(i, self.board_dpi.max(72));
                ctx.request_repaint_after(Duration::from_millis(30));
                return true;
            }
        }
        false
    }

    pub(super) fn live_page_read(&mut self, value: Value) {
        let Some(lookup) = &mut self.live.lookup else { return };
        if value["artifact_id"].as_str() != Some(&lookup.batch.artifact)
            || value["revision"].as_u64() != Some(lookup.revision)
        {
            return;
        }
        let Some(page) = value.pointer("/scene/pages/0").and_then(|p| RenderPage::deserialize(p).ok()) else { return };
        if let Some(total) = value.pointer("/scene/metadata/total_pages").and_then(Value::as_u64) {
            self.total_pages = total as u32;
        }
        self.known_sizes.insert(page.page_index, page.size);
        let frames = multi::laid_out_frames(&page);
        for t in lookup.batch.steps.iter().flat_map(|s| &s.targets) {
            let mut rects = range_bounds(&page, t);
            if rects.is_empty()
                && (t.range.is_none()
                    || !page.source_map.iter().any(|r| r.logical_range.as_ref().is_some_and(|s| s.paragraph_id == t.id)))
            {
                rects.extend(frames.get(&t.id).map(|b| (page.page_index, *b)));
            }
            if !rects.is_empty() {
                lookup.found.insert((t.id.clone(), t.range), rects);
            }
        }
    }

    fn live_geometry(&self, t: &Target) -> Vec<(u32, Bounds)> {
        if let Some(found) = self
            .live
            .lookup
            .as_ref()
            .filter(|l| self.active.as_ref().is_some_and(|a| a.id == l.batch.artifact && a.revision == l.revision))
            .and_then(|l| l.found.get(&(t.id.clone(), t.range)))
        {
            return found.clone();
        }
        for (index, page) in &self.page_textures {
            if self.active.as_ref().is_none_or(|a| a.id != page.artifact_id || a.revision != page.revision) {
                continue;
            }
            let lines = range_bounds(&page.page, t);
            if !lines.is_empty() {
                return lines;
            }
            if t.page.is_none_or(|i| i == *index) {
                if let Some(b) = page.frames.get(&t.id) {
                    if t.range.is_none()
                        || !page
                            .page
                            .source_map
                            .iter()
                            .any(|r| r.logical_range.as_ref().is_some_and(|s| s.paragraph_id == t.id))
                    {
                        return vec![(*index, *b)];
                    }
                }
            }
        }
        t.page.zip(t.bounds).into_iter().collect()
    }

    fn reveal_live_step(&mut self, step: &Step, clicked: bool) {
        if self.active.as_ref().is_none_or(|a| a.kind == ArtifactKind::WebCode) {
            return;
        }
        if let Some(cell) = step.targets.first().filter(|_| self.active.as_ref().is_some_and(|a| a.kind.is_workbook())) {
            if cell.id.is_empty() {
                if let Some(sheet) = cell.page {
                    self.reveal_live_cells(&format!("{}!A1", u64::from(sheet) + 1));
                }
            } else if let Some((sheet, _)) = cell.id.split_once('!') {
                let range = step
                    .targets
                    .iter()
                    .filter_map(|t| {
                        let (s, addr) = t.id.split_once('!')?;
                        (s == sheet).then(|| workbook::merge_range(addr)).flatten()
                    })
                    .reduce(|(a, b), (c, d)| ((a.0.min(c.0), a.1.min(c.1)), (b.0.max(d.0), b.1.max(d.1))));
                if let Some((a, b)) = range {
                    self.reveal_live_cells(&format!(
                        "{sheet}!{}{}:{}{}",
                        workbook::column_name(a.1),
                        a.0,
                        workbook::column_name(b.1),
                        b.0
                    ));
                }
            }
            return;
        }
        let Some(room) = self.board_rect else { return };
        let targets: Vec<_> = step.targets.iter().flat_map(|t| self.live_target_rects(step, t, clicked)).collect();
        let page = targets.first().map(|p| p.0).or_else(|| step.targets.first()?.page).unwrap_or(self.page_index);
        if !targets.is_empty() {
            let kind = self.active.as_ref().unwrap().kind;
            let sizes = self.page_sizes();
            let world = |zoom| {
                let slots = crate::board::arrange(kind, &sizes, zoom);
                targets
                    .iter()
                    .filter_map(|(i, b)| {
                        let slot = slots.get(*i as usize)?;
                        Some(selection::frame_on_screen(*b, slot.world, 1.))
                    })
                    .reduce(Rect::union)
            };
            let max_zoom = if clicked { 2. } else { self.view_ref().zoom };
            if let Some((zoom, _)) =
                board::settle_zoom(&world, |rect| crate::board::fit_zoom(rect, room.shrink(16.), max_zoom), 4)
            {
                let Some(world) = world(zoom) else { return };
                let local = crate::board::to_screen(world, Pos2::ZERO, zoom);
                let view = self.view();
                let screen = local.translate(room.min.to_vec2() + view.pan);
                if clicked || zoom != view.zoom || !room.shrink(16.).contains_rect(screen) {
                    view.zoom = zoom;
                    view.pan = room.center() - local.center() - room.min.to_vec2();
                    view.fitted = true;
                }
                view.page_index = page;
                self.page_index = page;
            }
        } else {
            self.fit_page(room, page);
        }
        if clicked && step.action != Action::Delete {
            let exists = |t: &Target| {
                self.artifact.as_ref().is_some_and(|a| {
                    doc_tree::find_node(a, &t.id).is_some()
                        || doc_tree::find_paragraph(a, &t.id).is_some()
                        || self
                            .page_textures
                            .values()
                            .any(|p| p.artifact_id == a.id && p.revision == a.revision && p.frames.contains_key(&t.id))
                        || self.live.lookup.as_ref().is_some_and(|l| {
                            l.batch.artifact == a.id
                                && l.revision == a.revision
                                && l.found.contains_key(&(t.id.clone(), t.range))
                        })
                })
            };
            let ids: Vec<_> = step.targets.iter().filter(|t| exists(t)).map(|t| t.id.clone()).collect();
            if !ids.is_empty() {
                let range = step.targets.iter().find_map(|t| {
                    let (start, end) = t.range?;
                    (ids.contains(&t.id)
                        && !self.live.playing.as_ref().is_some_and(|p| {
                            p.batch.revision.is_some_and(|r| self.active.as_ref().is_some_and(|a| a.revision != r))
                        }))
                    .then(|| TextRange { paragraph_id: t.id.clone(), start, end })
                });
                self.set_selected_ids(ids.clone());
                self.set_selection(Selection { node_ids: ids, text_range: range });
            }
        }
    }

    fn live_target_rects(&self, step: &Step, t: &Target, clicked: bool) -> Vec<(u32, Bounds)> {
        if step.action == Action::Delete {
            if let Some(rect) = self.live.playing.as_ref().and_then(|p| self.live.previous_rect(&p.batch, t)) {
                return vec![rect];
            }
        }
        if !clicked && (t.intermediate && t.range.is_none() || step.action == Action::Delete) {
            if let Some(rect) = t.page.zip(t.bounds) {
                return vec![rect];
            }
        }
        self.live_geometry(t)
    }

    pub(super) fn paint_live(&self, ui: &Ui, slots: &[crate::board::PageSlot], origin: Pos2, zoom: f32) {
        let now = Instant::now();
        let p = crate::theme::palette(ui.ctx());
        let paint = ui.painter().with_clip_rect(ui.clip_rect().intersect(self.board_rect.unwrap_or(ui.clip_rect())));
        let screen = |i, b| {
            slots
                .iter()
                .find(|s| s.page_index == i)
                .map(|s| selection::frame_on_screen(b, crate::board::to_screen(s.world, origin, zoom), zoom))
        };
        let visible = |o: &&Overlay| self.active.as_ref().is_some_and(|a| a.id == o.batch.artifact);
        for o in self.live.marked.iter().filter(visible) {
            if let Some(rect) = o.page.zip(o.rect).and_then(|(i,b)| screen(i,b)) {
                paint.rect_stroke(rect, 0, Stroke::new(1., p.accent), StrokeKind::Outside);
            }
        }
        let mut labels: Vec<Rect> = Vec::new();
        for o in self.live.overlays.iter().filter(visible) {
            let alpha = o.alpha(now);
            if alpha <= 0. { continue; }
            let Some(rect) = o.page.zip(o.rect).and_then(|(i,b)| screen(i,b)) else { continue };
            let ink = p.accent.gamma_multiply(alpha);
            paint.rect_filled(rect, 0, ink.gamma_multiply(0.18));
            paint.rect_stroke(rect, 0, Stroke::new(2., ink), StrokeKind::Outside);
            if let Some(old) = o.old.and_then(|(i,b)| screen(i,b)) {
                for (a,b) in [(old.left_top(),old.right_top()), (old.right_top(),old.right_bottom()), (old.right_bottom(),old.left_bottom()), (old.left_bottom(),old.left_top())] {
                    let n = (a.distance(b) / 9.).ceil().max(1.) as usize;
                    for i in 0..n { let t = i as f32 / n as f32; let u = (t + 0.55 / n as f32).min(1.); paint.line_segment([a.lerp(b,t), a.lerp(b,u)], Stroke::new(1.5, ink)); }
                }
                let (a,b) = (old.center(),rect.center());
                if a.distance(b) > 2. { paint.arrow(a, b-a, Stroke::new(1.5, ink)); }
            }
            let galley = paint.layout_no_wrap(o.label.clone(), crate::theme::font(crate::theme::Type::Caption), p.ink);
            let size = galley.size() + Vec2::new(6., 2.);
            let clip = paint.clip_rect();
            let x = rect.left().clamp(clip.left(), (clip.right()-size.x).max(clip.left()));
            let mut y = (rect.top()-size.y-3.).clamp(clip.top(), (clip.bottom()-size.y).max(clip.top()));
            for _ in 0..labels.len()+1 {
                let candidate = Rect::from_min_size(Pos2::new(x,y),size);
                if let Some(hit) = labels.iter().find(|r| r.intersects(candidate)) { y = hit.bottom()+2.; } else { break; }
            }
            y = y.min((clip.bottom()-size.y).max(clip.top()));
            let label_rect = Rect::from_min_size(Pos2::new(x,y),size);
            labels.push(label_rect);
            paint.rect_filled(label_rect, 2, p.surface.gamma_multiply(alpha));
            paint.galley(label_rect.min + Vec2::new(3.,1.), galley, p.ink.gamma_multiply(alpha));
        }
    }

    /// The activity feed: the body of the right dock's activity tab (`draw_right_dock`). Rows are the agent's calls, newest
    /// first; a click plays its step on the board. Showing the feed reads it, so the unread count goes.
    pub(super) fn draw_live_activity(&mut self, ui: &mut Ui) {
        self.live.unread = 0;
        let p = crate::theme::palette(ui.ctx());
        let mut replay_step: Option<Batch> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            // Same insets as the properties tab, so both tabs of the dock start on one left edge.
            egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 4, bottom: 12 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.checkbox(&mut self.live.show_reads, "읽기 표시");
                ui.add_space(6.0);
                let mut agent = "";
                for (batch, i) in &self.live.feed {
                    if batch.read_only && !self.live.show_reads { continue; }
                    if agent != batch.agent {
                        agent = &batch.agent;
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new(agent).small().color(p.ink_3));
                        ui.add_space(2.0);
                    }
                    let entry = &batch.steps[*i];
                    let end = (*i + 1..batch.steps.len()).find(|n| batch.steps[*n].action != entry.action).unwrap_or(batch.steps.len());
                    let entries = &batch.steps[*i..end];
                    let enabled = !batch.artifact.is_empty();
                    let weak = batch.read_only;
                    if entries.len() > 1 {
                        let verb = match entry.action { Action::Create => "생성", Action::Move => "이동", Action::Resize => "크기 변경", Action::Delete => "삭제", Action::Text => "수정", Action::Select => "선택", Action::Visit => "변경" };
                        let kinds: Vec<_> = entries.iter().filter_map(|s| s.label.split('·').nth(1)).map(|s| s.trim().split_whitespace().next().unwrap_or("")).collect();
                        let title = format!("{verb} {}개 · {}", entries.len(), kinds.join(", "));
                        let id = ui.make_persistent_id(("live-group", Arc::as_ptr(batch) as usize, *i));
                        let open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
                        if feed_row(ui, &p, Some(open), 0, &title, true, weak).clicked() {
                            ui.data_mut(|d| d.insert_temp(id, !open));
                        }
                        if open {
                            for item in entries {
                                if feed_row(ui, &p, None, 1, &item.label, enabled, weak).clicked() {
                                    replay_step = Some(Batch { steps: vec![item.clone()], ..(**batch).clone() });
                                }
                            }
                        }
                    } else if feed_row(ui, &p, None, 0, &entry.label, enabled, weak).clicked() {
                        replay_step = Some(Batch { steps: vec![entry.clone()], ..(**batch).clone() });
                    }
                }
            });
        });
        if let Some(replay) = replay_step {
            self.live.playing = None;
            self.live.pending.push_front((Arc::new(replay), true));
            self.live.navigating = None;
        }
    }
}

/// One feed row: a fixed gutter for the expand arrow, so every row's text starts on the same edge; `depth` indents the
/// steps of an expanded group by one gutter. Long labels end in an ellipsis instead of pushing past the panel.
fn feed_row(ui: &mut Ui, p: &crate::theme::Palette, open: Option<bool>, depth: u8, text: &str, enabled: bool, weak: bool) -> egui::Response {
    const GUTTER: f32 = 14.0;
    const HEIGHT: f32 = 26.0;
    let width = ui.available_width();
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, HEIGHT), sense);
    if !ui.is_rect_visible(rect) { return response; }
    let painter = ui.painter_at(rect);
    if enabled && response.hovered() {
        painter.rect_filled(rect, 4, p.surface_2);
    }
    let left = rect.left() + GUTTER * (1.0 + depth as f32);
    if let Some(open) = open {
        let c = Pos2::new(rect.left() + GUTTER * (0.5 + depth as f32), rect.center().y);
        let s = 3.5;
        let points = if open { vec![c + Vec2::new(-s, -s * 0.6), c + Vec2::new(s, -s * 0.6), c + Vec2::new(0.0, s * 0.8)] } else { vec![c + Vec2::new(-s * 0.6, -s), c + Vec2::new(s * 0.8, 0.0), c + Vec2::new(-s * 0.6, s)] };
        painter.add(egui::Shape::convex_polygon(points, p.ink_2, Stroke::NONE));
    }
    let color = if !enabled || weak { p.ink_3 } else { p.ink };
    let mut job = egui::text::LayoutJob::single_section(text.to_owned(), egui::TextFormat { font_id: egui::TextStyle::Body.resolve(ui.style()), color, ..Default::default() });
    job.wrap = egui::text::TextWrapping::truncate_at_width((rect.right() - left - 4.0).max(0.0));
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    painter.galley(Pos2::new(left, rect.center().y - galley.size().y / 2.0), galley, color);
    response.on_hover_text(text)
}
