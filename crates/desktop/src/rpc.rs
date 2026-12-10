use std::{
    collections::VecDeque,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
        Arc, OnceLock,
    },
    thread,
    time::Instant,
};

use designllm_bridge::{home, home::HomeRequest, Client};
use designllm_contracts::{AssetRef, DltError, DltResult, ErrorCode};
use serde_json::{json, Value};

use crate::pixels::{self, Picture, Previews};

pub struct RpcWorker {
    send: Sender<Work>,
    receive: Receiver<RpcReply>,
    /// Once `enable_timing` is called (a UI-test window's `perf`, 68f), the worker sends when it took and finished each
    /// request, before its reply.
    timed: Arc<AtomicBool>,
    timing: Receiver<WorkTiming>,
    /// The window's context: the worker asks it for a frame after each reply, so a reply is handled at once instead of at the
    /// next frame the window would draw anyway (up to 100 ms later while requests are in flight, 68f).
    waker: Arc<OnceLock<eframe::egui::Context>>,
}

/// When the worker took request `ticket` off its queue and when it finished it.
pub(crate) struct WorkTiming {
    pub(crate) ticket: u64,
    pub(crate) started: Instant,
    pub(crate) finished: Instant,
}

/// What the window and the worker do with a request, by its method (`method_traits`). An unlisted method has none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MethodTraits {
    /// It commits a new revision of the artifact it names: a reply about the artifact waits for it (agent follow), and the
    /// live view follows the agent's.
    pub(crate) writes_revision: bool,
    /// The window keeps its request id until the answer, so a lost answer can be asked again with the same id
    /// (`require_window_commit_capacity`).
    pub(crate) window_commit: bool,
    /// It changes the artifact, so it waits while a video insertion, an image replacement or a crop is applied (busy_guard.rs).
    pub(crate) competing: bool,
    /// An agent's UI run waits for its answer, whatever command sent it (others only for certain commands, `DesktopApp::call`).
    pub(crate) ui_run: bool,
    /// Its answer is about the shown document, or the job of `job_scoped`: it is dropped once another document is shown.
    pub(crate) scoped: bool,
    /// Scoped to the shown document itself, not only to its job: the answer needs the document still shown.
    pub(crate) require_active: bool,
    /// A click or the board's view waits on it: it goes before the reads queued ahead of it (`overtakable`), in the order these
    /// were sent (68f 3-1). None of them changes a revision.
    pub(crate) interactive: bool,
    /// A read an interactive request may go before: a page render, a state read. Any other request (a change, a reservation,
    /// an undo, a save) is a barrier: what was sent after it runs after it, as sent.
    pub(crate) overtakable: bool,
}

impl MethodTraits {
    /// Scoped to the job of the shown document (`job.get`, `job.cancel`, `job.resume`).
    pub(crate) fn job_scoped(self) -> bool {
        self.scoped && !self.require_active
    }
}

const WRITES: u8 = 1;
const COMMIT: u8 = 1 << 1;
const COMPETING: u8 = 1 << 2;
const UI_RUN: u8 = 1 << 3;
/// Scoped to the shown document.
const SHOWN: u8 = 1 << 4;
/// Scoped to the shown document's job.
const JOB: u8 = 1 << 5;
const INTERACTIVE: u8 = 1 << 6;
const OVERTAKABLE: u8 = 1 << 7;
/// A change to the shown document: it writes a revision, the window keeps its id, it waits for a busy artifact, a UI run
/// waits for its answer.
const CHANGE: u8 = WRITES | COMMIT | COMPETING | UI_RUN | SHOWN;

/// The one table of request methods and their traits.
const METHOD_TRAITS: &[(&str, u8)] = &[
    ("changes.apply", CHANGE),
    ("design_themes.apply", CHANGE),
    ("history.undo", CHANGE),
    ("history.redo", CHANGE),
    ("history.undo_change", CHANGE),
    ("proposal.apply", CHANGE),
    ("design_system.publish", CHANGE),
    ("design_system.set", CHANGE),
    ("figure.dataset.edit", WRITES | COMMIT | UI_RUN | SHOWN),
    ("artifact.create", COMMIT),
    ("job.start", COMMIT | COMPETING | SHOWN),
    ("job.resume", COMPETING | JOB),
    ("job.get", JOB),
    ("job.cancel", JOB),
    ("design_system.list", UI_RUN),
    ("context.read", SHOWN | OVERTAKABLE),
    ("artifact.inspect", SHOWN | OVERTAKABLE),
    ("render.get", SHOWN | OVERTAKABLE),
    ("render.hit_test", SHOWN | INTERACTIVE),
    ("view.transform.set", SHOWN | INTERACTIVE),
    ("selection.set", SHOWN | INTERACTIVE),
    ("artifact.save", SHOWN),
    ("artifact.export", SHOWN),
    ("targets.reserve", SHOWN),
    ("targets.list", SHOWN),
    ("web.materialize", SHOWN),
    ("asset.import", SHOWN),
    ("asset.lookup", SHOWN | OVERTAKABLE),
    ("source.import_csv", SHOWN),
    ("source.extract_pdf", SHOWN),
    ("artifact.validate", OVERTAKABLE),
    ("workspace.list", OVERTAKABLE),
    ("events.poll", OVERTAKABLE),
    ("ui.state.publish", OVERTAKABLE),
];

/// The traits of requests of `method`.
pub(crate) fn method_traits(method: &str) -> MethodTraits {
    let flags = METHOD_TRAITS.iter().find(|(name, _)| *name == method).map_or(0, |(_, flags)| *flags);
    let has = |flag: u8| flags & flag != 0;
    MethodTraits {
        writes_revision: has(WRITES),
        window_commit: has(COMMIT),
        competing: has(COMPETING),
        ui_run: has(UI_RUN),
        scoped: has(SHOWN | JOB),
        require_active: has(SHOWN),
        interactive: has(INTERACTIVE),
        overtakable: has(OVERTAKABLE),
    }
}

impl Work {
    #[cfg(test)]
    fn ticket(&self) -> u64 {
        match self {
            Work::Call { ticket, .. } | Work::ReadAsset { ticket, .. } | Work::Home { ticket, .. } => *ticket,
        }
    }

    /// See `MethodTraits::interactive`.
    fn interactive(&self) -> bool {
        matches!(self, Work::Call { method, .. } if method_traits(method).interactive)
    }

    /// See `MethodTraits::overtakable`; a picture read is one too.
    fn overtakable(&self) -> bool {
        match self {
            Work::ReadAsset { .. } => true,
            Work::Call { method, .. } => method_traits(method).overtakable,
            Work::Home { .. } => false,
        }
    }
}

/// How many requests in a row may go before the oldest queued one, so that a run of board transforms (one a frame while a
/// zoom settles) cannot hold a page render back for long.
const MAX_OVERTAKES: u32 = 8;

/// The next request to run: the first interactive one with only reads queued ahead of it, else the oldest. `overtakes`
/// counts the requests that went before the oldest one in a row.
fn next_work(queue: &mut VecDeque<Work>, overtakes: &mut u32) -> Option<Work> {
    let mut index = 0;
    if *overtakes < MAX_OVERTAKES {
        for (at, work) in queue.iter().enumerate() {
            if work.interactive() {
                index = at;
                break;
            }
            if !work.overtakable() {
                break;
            }
        }
    }
    *overtakes = if index == 0 { 0 } else { *overtakes + 1 };
    queue.remove(index)
}

pub(crate) enum Work {
    Call {
        ticket: u64,
        method: String,
        params: Value,
        /// For `render.get`: the window reads the snapshot's preview, so the worker asks the page's raw pixels (68i, pixels.rs).
        preview_pixels: bool,
    },
    ReadAsset {
        ticket: u64,
        asset: AssetRef,
    },
    Home {
        ticket: u64,
        request: HomeRequest,
    },
}

pub enum RpcPayload {
    Json(Value),
    /// A picture the worker decoded and converted to egui's pixels, so the window's frame only hands it to a texture (68f
    /// 6-2: converting a large page in the frame took 20-30 ms).
    Image { mime: String, image: eframe::egui::ColorImage },
}

impl RpcPayload {
    /// The picture of an `Image` answer (a PNG, or a page's raw pixels, `pixels::PIXELS_MIME`); None for another answer, another
    /// type or an empty picture.
    pub(crate) fn png_image(self) -> Option<eframe::egui::ColorImage> {
        match self {
            RpcPayload::Image { mime, image } if (mime == "image/png" || mime == pixels::PIXELS_MIME) && image.width() > 0 && image.height() > 0 => Some(image),
            _ => None,
        }
    }
}

pub struct RpcReply {
    pub ticket: u64,
    pub result: Result<RpcPayload, DltError>,
}

/// Where the worker threads hand a finished request: its reply, its timing (once `enable_timing` was called), and a frame
/// request to the window.
#[derive(Clone)]
struct Outbox {
    reply: Sender<RpcReply>,
    timing: Sender<WorkTiming>,
    timed: Arc<AtomicBool>,
    waker: Arc<OnceLock<eframe::egui::Context>>,
}

impl Outbox {
    /// False once the window is gone.
    fn deliver(&self, ticket: u64, started: Instant, result: Result<RpcPayload, DltError>) -> bool {
        if self.timed.load(Ordering::Relaxed) {
            let _ = self.timing.send(WorkTiming { ticket, started, finished: Instant::now() });
        }
        if self.reply.send(RpcReply { ticket, result }).is_err() {
            return false;
        }
        if let Some(ctx) = self.waker.get() {
            ctx.request_repaint();
        }
        true
    }
}

impl RpcWorker {
    pub fn spawn(workspace: &Path) -> DltResult<Self> {
        let client = Client::gui(workspace);
        let (send, work) = mpsc::channel::<Work>();
        let (reply, receive) = mpsc::channel();
        let (timing_send, timing) = mpsc::channel();
        let timed = Arc::new(AtomicBool::new(false));
        let waker = Arc::new(OnceLock::<eframe::egui::Context>::new());
        let outbox = Outbox { reply, timing: timing_send, timed: Arc::clone(&timed), waker: Arc::clone(&waker) };
        // A preview is decoded on its own thread, so the requests queued behind its read (a click's) do not wait for the
        // decode as well (68f 3-1). Previews keep their order; one waits while another decodes, so at most three pictures
        // (read, waiting, decoding) are held at once.
        let (decode, decode_work) = mpsc::sync_channel::<(u64, Instant, Picture)>(1);
        let decoder = outbox.clone();
        thread::Builder::new()
            .name("designllm-decode".into())
            .spawn(move || {
                for (ticket, started, picture) in decode_work {
                    if !decoder.deliver(ticket, started, pixels::decode(picture)) {
                        break;
                    }
                }
            })
            .map_err(|error| DltError::new(ErrorCode::Internal, error.to_string()))?;
        thread::Builder::new()
            .name("designllm-rpc".into())
            .spawn(move || {
                let mut queue = VecDeque::new();
                let mut overtakes = 0;
                let mut previews = Previews::default();
                loop {
                    if queue.is_empty() {
                        match work.recv() {
                            Ok(task) => queue.push_back(task),
                            Err(_) => break,
                        }
                    }
                    queue.extend(work.try_iter());
                    let Some(task) = next_work(&mut queue, &mut overtakes) else { continue };
                    let started = Instant::now();
                    let (ticket, result) = match task {
                        Work::Call { ticket, method, params, preview_pixels: true } if method == "render.get" => {
                            (ticket, previews.render(&client, ticket, params).map(RpcPayload::Json))
                        }
                        Work::Call { ticket, method, params, .. } => (ticket, client.call(&method, params).map(RpcPayload::Json)),
                        Work::Home { ticket, request } => (
                            ticket,
                            home::create_from_home(&client, &request).map(|outcome| {
                                RpcPayload::Json(json!({ "artifact": outcome.artifact, "job": outcome.job, "sources": outcome.sources }))
                            }),
                        ),
                        Work::ReadAsset { ticket, asset } => {
                            match previews.picture(&client, &asset) {
                                Ok(picture) => {
                                    if decode.send((ticket, started, picture)).is_err() {
                                        break;
                                    }
                                    continue;
                                }
                                Err(error) => (ticket, Err(error)),
                            }
                        }
                    };
                    if !outbox.deliver(ticket, started, result) {
                        break;
                    }
                }
            })
            .map_err(|error| DltError::new(ErrorCode::Internal, error.to_string()))?;
        Ok(Self { send, receive, timed, timing, waker })
    }

    /// The context whose window handles the replies (set once, at the first frame).
    pub(crate) fn set_waker(&self, ctx: &eframe::egui::Context) {
        let _ = self.waker.set(ctx.clone());
    }

    /// From now on the worker reports when it took and finished each request (`timings`).
    pub(crate) fn enable_timing(&self) {
        self.timed.store(true, Ordering::Relaxed);
    }

    pub(crate) fn timings(&self) -> impl Iterator<Item = WorkTiming> + '_ {
        self.timing.try_iter()
    }

    /// A worker with no thread behind it. A test reads the requests the window sends from the
    /// returned receiver and answers them by hand through the returned sender.
    #[cfg(test)]
    pub(crate) fn detached() -> (Self, Sender<RpcReply>, Receiver<Work>) {
        let (send, work) = mpsc::channel();
        let (reply, receive) = mpsc::channel();
        let (_, timing) = mpsc::channel();
        (Self { send, receive, timed: Arc::new(AtomicBool::new(false)), timing, waker: Arc::new(OnceLock::new()) }, reply, work)
    }

    pub fn call(&self, ticket: u64, method: &str, params: Value) -> DltResult<()> {
        self.call_with(ticket, method, params, true)
    }

    /// `call`; `preview_pixels` false for a `render.get` whose preview the window does not read (pixels.rs).
    pub(crate) fn call_with(&self, ticket: u64, method: &str, params: Value, preview_pixels: bool) -> DltResult<()> {
        self.send
            .send(Work::Call { ticket, method: method.into(), params, preview_pixels })
            .map_err(|error| DltError::new(ErrorCode::Internal, error.to_string()))
    }

    pub(crate) fn create_from_home(&self, ticket: u64, request: HomeRequest) -> DltResult<()> {
        self.send
            .send(Work::Home { ticket, request })
            .map_err(|error| DltError::new(ErrorCode::Internal, error.to_string()))
    }

    pub fn read_asset(&self, ticket: u64, asset: AssetRef) -> DltResult<()> {
        self.send
            .send(Work::ReadAsset { ticket, asset })
            .map_err(|error| DltError::new(ErrorCode::Internal, error.to_string()))
    }

    pub fn poll(&self) -> impl Iterator<Item = RpcReply> + '_ {
        self.receive.try_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(ticket: u64, method: &str) -> Work {
        Work::Call { ticket, method: method.into(), params: Value::Null, preview_pixels: true }
    }

    #[test]
    fn a_click_s_requests_go_before_queued_renders_in_the_order_they_were_sent() {
        let queue: VecDeque<Work> = [
            call(1, "render.get"),
            Work::ReadAsset { ticket: 2, asset: AssetRef { sha256: "0".into(), mime: "image/png".into(), bytes: 1 } },
            call(3, "view.transform.set"),
            call(4, "render.hit_test"),
            call(5, "context.read"),
            call(6, "selection.set"),
        ]
        .into_iter()
        .collect();
        assert_eq!(order_of(queue), [3, 4, 6, 1, 2, 5]);
    }

    fn order_of(mut queue: VecDeque<Work>) -> Vec<u64> {
        let mut overtakes = 0;
        std::iter::from_fn(|| next_work(&mut queue, &mut overtakes)).map(|work| work.ticket()).collect()
    }

    #[test]
    fn a_change_queued_before_a_click_s_requests_runs_first() {
        let queue: VecDeque<Work> = [
            call(1, "render.get"),
            call(2, "changes.apply"),
            call(3, "selection.set"),
            call(4, "render.hit_test"),
            call(5, "targets.reserve"),
            call(6, "render.get"),
            call(7, "view.transform.set"),
        ]
        .into_iter()
        .collect();
        assert_eq!(order_of(queue), [1, 2, 3, 4, 5, 7, 6], "no request goes before a change or a reservation sent ahead of it");
    }

    /// The table holds exactly the method lists that `DesktopApp::call`, agent follow and this worker each kept before.
    #[test]
    fn the_method_table_covers_the_lists_it_replaced() {
        let with = |trait_of: fn(MethodTraits) -> bool| -> std::collections::BTreeSet<&str> {
            METHOD_TRAITS.iter().map(|(method, _)| *method).filter(|method| trait_of(method_traits(method))).collect()
        };
        let set = |methods: &[&'static str]| methods.iter().copied().collect::<std::collections::BTreeSet<_>>();
        assert_eq!(with(|t| t.window_commit), set(&["artifact.create", "changes.apply", "design_themes.apply", "design_system.publish",
            "design_system.set", "figure.dataset.edit", "proposal.apply", "history.undo", "history.redo", "history.undo_change", "job.start"]));
        assert_eq!(with(|t| t.competing), set(&["changes.apply", "design_themes.apply", "history.undo", "history.redo",
            "history.undo_change", "job.start", "job.resume", "design_system.publish", "design_system.set", "proposal.apply"]));
        assert_eq!(with(|t| t.ui_run), set(&["changes.apply", "design_themes.apply", "history.undo", "history.redo",
            "history.undo_change", "proposal.apply", "figure.dataset.edit", "design_system.list", "design_system.publish", "design_system.set"]));
        assert_eq!(with(|t| t.scoped), set(&["context.read", "artifact.inspect", "render.get", "render.hit_test", "view.transform.set",
            "selection.set", "changes.apply", "design_themes.apply", "proposal.apply", "history.undo", "history.redo", "history.undo_change",
            "design_system.publish", "design_system.set", "artifact.save", "artifact.export", "job.start", "job.get", "job.cancel",
            "job.resume", "targets.reserve", "targets.list", "web.materialize", "figure.dataset.edit", "asset.import", "asset.lookup",
            "source.import_csv", "source.extract_pdf"]));
        assert_eq!(with(MethodTraits::job_scoped), set(&["job.get", "job.cancel", "job.resume"]));
        // Agent follow's list of user writes, and the theme apply it lacked: that writes a revision like the others.
        assert_eq!(with(|t| t.writes_revision), set(&["changes.apply", "history.undo", "history.redo", "history.undo_change",
            "figure.dataset.edit", "proposal.apply", "design_system.publish", "design_system.set", "design_themes.apply"]));
        assert_eq!(with(|t| t.interactive), set(&["render.hit_test", "view.transform.set", "selection.set"]));
        assert_eq!(with(|t| t.overtakable), set(&["render.get", "context.read", "artifact.inspect", "artifact.validate",
            "workspace.list", "events.poll", "ui.state.publish", "asset.lookup"]));
        assert_eq!(method_traits("system.hello"), MethodTraits::default(), "an unlisted method has no trait");
        let mut names: Vec<_> = METHOD_TRAITS.iter().map(|(method, _)| *method).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), METHOD_TRAITS.len(), "each method is listed once");
    }

    #[test]
    fn a_run_of_board_transforms_lets_the_oldest_render_through() {
        let queue: VecDeque<Work> = std::iter::once(call(0, "render.get")).chain((1..=12).map(|ticket| call(ticket, "view.transform.set"))).collect();
        let order = order_of(queue);
        let render_at = order.iter().position(|ticket| *ticket == 0).expect("the render runs");
        assert_eq!(render_at, MAX_OVERTAKES as usize, "the render waits for at most {MAX_OVERTAKES} transforms: {order:?}");
    }
}
