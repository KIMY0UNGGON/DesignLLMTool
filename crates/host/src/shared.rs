//! State shared by the accept loop, connection threads, the job supervisor, and the event pump.
//!
//! Lock rules:
//! - `core` (the workspace) is held only for one core call or one query. Never across pipe I/O, a process
//!   start, or a wait. A PDF read runs between two core calls (`Workspace::dispatch_start`, task 34d).
//! - `pdf_reads` lets one PDF read run at a time host-wide, without `core`. Its own lock is held only to list a read or
//!   to take or give the turn, never across the read. A read is listed under `core` (`PdfReads::list`); `core` is never
//!   taken under it.
//! - `life` decides admission and idle exit under one lock, so a client cannot be admitted after the host
//!   has decided to exit.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use designllm_contracts::{CoreEvent, DltError, DltResult, ErrorCode};
use designllm_core::{PdfCancel, Workspace};

use crate::jobs::JobSupervisor;
use crate::rasters::RasterPermits;
use crate::{HostMode, HostOptions};

/// Events requested from the core per batch.
pub(crate) const EVENT_BATCH: usize = 256;
/// Events queued for one subscriber before the queue is replaced by a resync marker.
const SUBSCRIBER_QUEUE_LIMIT: usize = 4096;

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How often a PDF read waiting for its turn checks its cancel.
const PDF_TURN_POLL: Duration = Duration::from_millis(50);

/// The host's PDF reads (task 34d). One runs at a time, as when each read ran under `core`: each worker may commit up to its
/// memory cap. Every read is listed with its cancel while it waits or runs, so a job's cancel or the host's stop reaches it.
#[derive(Default)]
pub(crate) struct PdfReads {
    state: Mutex<PdfReadState>,
    turn_freed: Condvar,
}

#[derive(Default)]
struct PdfReadState {
    running: bool,
    next_id: u64,
    reads: Vec<ListedRead>,
}

struct ListedRead {
    id: u64,
    job_id: Option<String>,
    cancel: PdfCancel,
}

impl PdfReads {
    /// Lists a read with its cancel: from now on a job's cancel or the host's stop reaches it. Run it with [`Listed::run`].
    pub(crate) fn list<'a>(&'a self, job_id: Option<&str>, cancel: &'a PdfCancel) -> Listed<'a> {
        let mut state = lock(&self.state);
        let id = state.next_id;
        state.next_id += 1;
        state.reads.push(ListedRead { id, job_id: job_id.map(str::to_string), cancel: cancel.clone() });
        Listed { reads: self, id, cancel, holds_turn: false }
    }

    /// Cancels the reads of one job, waiting or running.
    pub(crate) fn cancel_job(&self, job_id: &str) {
        self.cancel_where(|read| read.job_id.as_deref() == Some(job_id));
    }

    /// Cancels every read (the host stops).
    pub(crate) fn cancel_all(&self) {
        self.cancel_where(|_| true);
    }

    /// Cancels the matching reads and wakes the waiting ones, so a canceled read leaves the wait at once.
    fn cancel_where(&self, matches: impl Fn(&ListedRead) -> bool) {
        for read in lock(&self.state).reads.iter().filter(|read| matches(read)) {
            read.cancel.cancel();
        }
        self.turn_freed.notify_all();
    }

    #[cfg(test)]
    fn listed(&self) -> usize {
        lock(&self.state).reads.len()
    }
}

/// One read's place in [`PdfReads`]. Dropping it, also by a panic of the read, unlists the read and gives its turn back.
pub(crate) struct Listed<'a> {
    reads: &'a PdfReads,
    id: u64,
    cancel: &'a PdfCancel,
    holds_turn: bool,
}

impl Listed<'_> {
    /// Runs `read` in its turn. Returns `None`, without running it, when the read's cancel is set before the turn comes.
    pub(crate) fn run<T>(self, read: impl FnOnce() -> T) -> Option<T> {
        self.run_before(None, read)
    }

    pub(crate) fn run_before<T>(mut self, deadline: Option<Instant>, read: impl FnOnce() -> T) -> Option<T> {
        let reads = self.reads;
        let stopped = || self.cancel.is_canceled() || deadline.is_some_and(|at| Instant::now() >= at);
        {
            let mut state = lock(&reads.state);
            while state.running && !stopped() {
                state = match reads.turn_freed.wait_timeout(state, PDF_TURN_POLL) {
                    Ok((state, _)) => state,
                    Err(poisoned) => poisoned.into_inner().0,
                };
            }
            if stopped() {
                return None;
            }
            state.running = true;
            self.holds_turn = true;
        }
        Some(read())
    }
}

impl Drop for Listed<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.reads.state);
        state.reads.retain(|read| read.id != self.id);
        if self.holds_turn {
            state.running = false;
        }
        drop(state);
        self.reads.turn_freed.notify_all();
    }
}

/// Admission and idle state. Guarded by `Shared::life`.
#[derive(Debug, Default)]
pub(crate) struct Life {
    /// Connections past admission and not yet closed.
    pub clients: usize,
    /// Set when the host has decided to exit. No connection is admitted afterwards.
    pub closing: bool,
    /// At least one client has connected since start (selects startup or idle grace).
    pub ever_connected: bool,
}

/// One pushed-event subscription (a connection that sent `events.subscribe`).
pub(crate) struct Subscriber {
    state: Mutex<SubscriberState>,
}

struct SubscriberState {
    after: u64,
    queue: VecDeque<CoreEvent>,
}

impl Subscriber {
    pub(crate) fn new(after: u64) -> Arc<Self> {
        Arc::new(Subscriber { state: Mutex::new(SubscriberState { after, queue: VecDeque::new() }) })
    }

    pub(crate) fn after(&self) -> u64 {
        lock(&self.state).after
    }

    /// Queues `event` if it is newer than the subscriber's cursor. A full queue becomes one
    /// `resync_required` marker, so the client re-reads state instead of losing events silently.
    pub(crate) fn offer(&self, event: &CoreEvent) {
        let mut state = lock(&self.state);
        if event.event_seq <= state.after {
            return;
        }
        if state.queue.len() >= SUBSCRIBER_QUEUE_LIMIT {
            state.queue.clear();
            state.queue.push_back(designllm_bridge::protocol::event(
                event.event_seq,
                "resync_required",
                None,
                serde_json::json!({ "reason": "subscriber queue overflow" }),
            ));
        } else {
            state.queue.push_back(event.clone());
        }
        state.after = event.event_seq;
    }

    /// Queues a resync marker at `seq` (the core reported the cursor is outside its retained range).
    pub(crate) fn offer_resync(&self, seq: u64, artifacts: serde_json::Value) {
        let mut state = lock(&self.state);
        if state.queue.len() >= SUBSCRIBER_QUEUE_LIMIT {
            state.queue.clear();
        }
        state.queue.push_back(designllm_bridge::protocol::event(
            seq,
            "resync_required",
            None,
            serde_json::json!({ "artifacts": artifacts }),
        ));
        state.after = seq;
    }

    pub(crate) fn drain(&self) -> Vec<CoreEvent> {
        lock(&self.state).queue.drain(..).collect()
    }
}

/// Everything the host threads share.
pub(crate) struct Shared {
    pub core: Mutex<Workspace>,
    pub pdf_reads: PdfReads,
    pub root: PathBuf,
    pub pipe_name: String,
    pub mode: HostMode,
    pub options: HostOptions,
    /// Per-host secret capability token required for `client_role: "gui"` (`SEC-05`).
    pub gui_token: String,
    pub pid: u32,
    pub life: Mutex<Life>,
    pub stopping: AtomicBool,
    pub subscribers: Mutex<Vec<Weak<Subscriber>>>,
    pub jobs: JobSupervisor,
    /// Renders drawn outside `core` at once (68i, `rasters.rs`). Its lock is never held with `core`.
    pub rasters: RasterPermits,
}

impl Shared {
    pub(crate) fn new(workspace: Workspace, pipe_name: String, mode: HostMode, options: HostOptions, gui_token: String) -> Self {
        let root = workspace.root().to_path_buf();
        Shared {
            core: Mutex::new(workspace),
            pdf_reads: PdfReads::default(),
            root,
            pipe_name,
            mode,
            options,
            gui_token,
            pid: std::process::id(),
            life: Mutex::new(Life::default()),
            stopping: AtomicBool::new(false),
            subscribers: Mutex::new(Vec::new()),
            jobs: JobSupervisor::new(),
            rasters: RasterPermits::default(),
        }
    }

    /// Runs one core operation under the workspace lock, failing closed if the workspace mutex is
    /// poisoned (`SEC-04`). A panic inside `f` immediately initiates host shutdown so subsequent
    /// requests never observe partially mutated workspace invariants (e.g. `PathCaller`).
    pub(crate) fn try_core_call<T>(&self, f: impl FnOnce(&mut Workspace) -> T) -> DltResult<T> {
        struct PanicShutdown<'a>(&'a Shared);
        impl Drop for PanicShutdown<'_> {
            fn drop(&mut self) {
                if std::thread::panicking() {
                    self.0.begin_shutdown();
                }
            }
        }
        let mut ws = match self.core.lock() {
            Ok(guard) => guard,
            Err(_) => {
                self.begin_shutdown();
                return Err(DltError::new(
                    ErrorCode::Internal,
                    "workspace state was poisoned by an earlier panic; host is shutting down",
                ));
            }
        };
        let _watch = PanicShutdown(self);
        Ok(f(&mut ws))
    }

    /// Admits one connection. Returns false once the host is closing.
    pub(crate) fn admit(&self) -> bool {
        let mut life = lock(&self.life);
        if life.closing {
            return false;
        }
        life.clients += 1;
        life.ever_connected = true;
        true
    }

    pub(crate) fn release(&self) {
        let mut life = lock(&self.life);
        life.clients = life.clients.saturating_sub(1);
    }

    pub(crate) fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// Stops admission and the accept loop. Existing connections finish their current frame and close.
    pub(crate) fn begin_shutdown(&self) {
        lock(&self.life).closing = true;
        self.stopping.store(true, Ordering::SeqCst);
    }

    pub(crate) fn clients(&self) -> usize {
        lock(&self.life).clients
    }

    pub(crate) fn register_subscriber(&self, sub: &Arc<Subscriber>) -> DltResult<()> {
        // Finish the initial replay before a live tick can advance this subscriber's cursor.
        self.deliver(std::slice::from_ref(sub))?;
        let mut subs = lock(&self.subscribers);
        subs.retain(|w| w.strong_count() > 0);
        subs.push(Arc::downgrade(sub));
        Ok(())
    }

    /// Keep the same audience throughout a tick. A connection joining mid-tick catches up from its own cursor next time.
    pub(crate) fn pump_events(&self) {
        let subs: Vec<_> = lock(&self.subscribers).iter().filter_map(Weak::upgrade).collect();
        let _ = self.deliver(&subs);
    }

    fn deliver(&self, subs: &[Arc<Subscriber>]) -> DltResult<()> {
        let Some(mut after) = subs.iter().map(|sub| sub.after()).min() else { return Ok(()) };
        let mut head = u64::MAX;
        loop {
            let batch = self.try_core_call(|ws| ws.events_after(after, EVENT_BATCH))??;
            if batch.resync_required {
                for sub in subs {
                    if sub.after() != batch.last_seq {
                        sub.offer_resync(batch.last_seq, serde_json::json!(batch.artifacts));
                    }
                }
                return Ok(());
            }
            // Stop at the initial database head so concurrent writes cannot keep this tick running indefinitely.
            head = head.min(batch.last_seq);
            for event in batch.events.iter().take_while(|event| event.event_seq <= head) {
                for sub in subs {
                    sub.offer(event);
                }
                after = event.event_seq;
            }
            if batch.events.len() < EVENT_BATCH || after >= head {
                return Ok(());
            }
        }
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::Instant;

    /// Starts a read of job `job` on its own thread. It holds the turn until `release` is set; `None` if it never got the turn.
    fn read_until(reads: &Arc<PdfReads>, job: &str, cancel: &PdfCancel, release: &PdfCancel) -> thread::JoinHandle<Option<()>> {
        let (reads, job, cancel, release) = (Arc::clone(reads), job.to_string(), cancel.clone(), release.clone());
        thread::spawn(move || {
            reads.list(Some(&job), &cancel).run(|| {
                while !release.is_canceled() {
                    thread::sleep(Duration::from_millis(5));
                }
            })
        })
    }

    fn wait_until(what: &str, condition: impl Fn() -> bool) {
        let started = Instant::now();
        while !condition() {
            assert!(started.elapsed() < Duration::from_secs(5), "{what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_canceled_job_leaves_the_wait_and_its_running_read_is_told_to_stop() {
        let reads = Arc::new(PdfReads::default());
        let (first_cancel, release) = (PdfCancel::new(), PdfCancel::new());
        let first = read_until(&reads, "job-a", &first_cancel, &release);
        wait_until("the first read runs", || lock(&reads.state).running);
        let waiting_cancel = PdfCancel::new();
        let waiting = read_until(&reads, "job-b", &waiting_cancel, &PdfCancel::new());
        wait_until("the second read is listed", || reads.listed() == 2);

        reads.cancel_job("job-b");
        assert_eq!(waiting.join().expect("waiting read"), None, "the canceled read never ran");
        assert!(!first_cancel.is_canceled(), "another job's read is not canceled");
        reads.cancel_job("job-a");
        assert!(first_cancel.is_canceled(), "the running read is told to stop");
        release.cancel();
        assert_eq!(first.join().expect("first read"), Some(()));
        assert_eq!(reads.listed(), 0);
        assert!(!lock(&reads.state).running);
    }

    #[test]
    fn a_read_that_panics_gives_its_turn_back() {
        let reads = Arc::new(PdfReads::default());
        let panicking = Arc::clone(&reads);
        let outcome = thread::spawn(move || panicking.list(None, &PdfCancel::new()).run(|| panic!("reader panics"))).join();
        assert!(outcome.is_err());
        assert_eq!(reads.listed(), 0);
        assert_eq!(reads.list(None, &PdfCancel::new()).run(|| 7), Some(7), "the next read gets the turn");
    }

    #[test]
    fn an_expired_import_does_not_run_when_the_pdf_turn_becomes_available() {
        let reads = Arc::new(PdfReads::default());
        let (cancel, release) = (PdfCancel::new(), PdfCancel::new());
        let first = read_until(&reads, "pdf-reader", &cancel, &release);
        wait_until("the reader holds the turn", || lock(&reads.state).running);
        let expired = reads.list(None, &cancel).run_before(Some(Instant::now()), || panic!("expired import ran"));
        assert_eq!(expired, None::<()>);
        assert_eq!(reads.listed(), 1);
        release.cancel();
        assert_eq!(first.join().unwrap(), Some(()));
        assert_eq!(reads.list(None, &cancel).run(|| 7), Some(7));
    }

    fn test_host() -> Arc<Shared> {
        struct DummyRenderer;
        impl designllm_contracts::RenderProvider for DummyRenderer {
            fn shape_text(&self, _: &str, _: &designllm_contracts::Style) -> DltResult<designllm_contracts::ShapedText> {
                Err(DltError::invalid("unused"))
            }
            fn encode(&self, _: &designllm_contracts::RenderScene, _: &str, _: &designllm_contracts::RenderProfile, _: &dyn designllm_contracts::AssetStore) -> DltResult<designllm_contracts::EncodedOutput> {
                Err(DltError::invalid("unused"))
            }
            fn font_catalog_fingerprint(&self) -> String { "dummy".into() }
            fn available_fonts(&self) -> Vec<String> { Vec::new() }
            fn hit_test(&self, _: &designllm_contracts::RenderPage, _: designllm_contracts::Point) -> DltResult<Option<designllm_contracts::HitTestResult>> { Ok(None) }
            fn caret_rect(&self, _: &designllm_contracts::RenderPage, _: &designllm_contracts::TextPosition) -> DltResult<designllm_contracts::Rect> {
                Ok(designllm_contracts::Rect { x: 0, y: 0, width: 1, height: 1 })
            }
            fn selection_rects(&self, _: &designllm_contracts::RenderPage, _: &designllm_contracts::TextRange) -> DltResult<Vec<designllm_contracts::Rect>> { Ok(Vec::new()) }
        }
        let dir = std::env::temp_dir().join(format!("dlt-host-{}", designllm_contracts::new_id()));
        let ws = Workspace::open(&dir, Vec::new(), Arc::new(DummyRenderer)).expect("workspace");
        Arc::new(Shared::new(ws, "test-pipe".into(), HostMode::Headless, HostOptions::default(), "tok".into()))
    }

    fn import(shared: &Shared, n: usize) {
        let path = shared.root.join("test.txt");
        std::fs::write(&path, n.to_string()).unwrap();
        let req = designllm_bridge::protocol::request("asset.import", serde_json::json!({ "path": path }));
        let result = shared.try_core_call(|ws| ws.dispatch(req)).unwrap();
        assert!(result.error.is_none(), "{:?}", result.error);
    }

    #[test]
    fn scale_audit_event_burst_delivers_every_page_once() {
        let shared = test_host();
        let sub = Subscriber::new(0);
        shared.register_subscriber(&sub).unwrap();
        for n in 0..=EVENT_BATCH {
            import(&shared, n);
        }
        shared.pump_events();
        shared.pump_events();
        let events = sub.drain();
        let dir = shared.root.clone();
        drop(shared);
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(events.len(), EVENT_BATCH + 1);
        assert!(events.iter().enumerate().all(|(i, e)| e.event_seq == i as u64 + 1));
    }

    #[test]
    fn scale_audit_subscribe_during_pump_keeps_history() {
        let shared = test_host();
        let active = Subscriber::new(0);
        shared.register_subscriber(&active).unwrap();
        import(&shared, 1);
        shared.pump_events();
        import(&shared, 2);
        let joining = Subscriber::new(0);
        shared.register_subscriber(&joining).unwrap();
        // A tick immediately after registration must not overtake the initial replay.
        shared.pump_events();
        let dir = shared.root.clone();
        drop(shared);
        std::fs::remove_dir_all(dir).unwrap();
        for sub in [active, joining] {
            assert_eq!(sub.drain().iter().map(|e| e.event_seq).collect::<Vec<_>>(), [1, 2]);
        }
    }

    #[test]
    fn scale_audit_resync_replaces_an_ahead_cursor() {
        let sub = Subscriber::new(100);
        sub.offer_resync(3, serde_json::json!([]));
        sub.offer(&designllm_bridge::protocol::event(4, "asset.imported", None, serde_json::json!({})));
        assert_eq!(sub.drain().iter().map(|e| e.event_seq).collect::<Vec<_>>(), [3, 4]);
    }

    #[test]
    fn workspace_mutex_poison_fails_closed_and_initiates_shutdown() {
        let shared = test_host();
        let dir = shared.root.clone();
        assert!(!shared.is_stopping());
        let shared_panic = Arc::clone(&shared);
        let panicked = thread::spawn(move || {
            let _ = shared_panic.try_core_call(|_ws| -> () { panic!("simulated core panic") });
        })
        .join();
        assert!(panicked.is_err());
        assert!(shared.is_stopping(), "panic inside core lock must initiate fail-closed shutdown");
        let err = shared.try_core_call(|ws| ws.id().to_string()).expect_err("poisoned workspace must refuse further calls");
        assert_eq!(err.code, ErrorCode::Internal);
        drop(shared);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
