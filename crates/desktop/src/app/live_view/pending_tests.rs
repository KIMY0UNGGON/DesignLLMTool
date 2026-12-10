//! The live view's queue of batches waiting to be played stays bounded: one batch per artifact, none older than its listed
//! revision, while a step the user clicked in the feed is kept.

use super::super::test_support::Harness;
use super::*;

/// The agent's commit `request` of artifact `a1` that made `revision`.
fn commit(request: &str, revision: u64) -> Batch {
    let change = ChangeSet::deserialize(json!({"request_id": request, "actor": "agent", "workspace_id": "w", "artifact_id": "a1",
        "base_revision": revision - 1, "allowed_intents": ["content"], "operations": [{"op": "set_text", "node_id": "t", "text": "매출"}]}))
    .unwrap();
    let receipt = json!({"request_id": request, "artifact_id": "a1", "revision": revision});
    Batch::new(&Activity::from_call("changes.apply", "Codex", &json!(change), &receipt), None, None)
}

fn waiting(h: &Harness) -> Vec<(Option<u64>, bool)> {
    h.app.live.pending.iter().map(|(batch, clicked)| (batch.revision, *clicked)).collect()
}

#[test]
fn a_busy_window_keeps_only_the_newest_batch_of_an_artifact() {
    let mut h = Harness::new();
    h.open_document("canvas", 1);
    h.app.live.enabled = true;
    h.app.text_editor_focused = true;
    h.app.live.pending.push_back((Arc::new(commit("clicked", 2)), true));
    for (request, revision) in [("r2", 2), ("r3", 3), ("r4", 4)] {
        h.app.live.ingest(commit(request, revision));
        h.app.tick_live_view(&h.ctx);
    }
    assert_eq!(waiting(&h), [(Some(2), true), (Some(4), false)], "the clicked step and the newest commit wait");
}

#[test]
fn a_batch_below_the_listed_revision_is_not_played() {
    let mut h = Harness::new();
    h.open_document("canvas", 1);
    h.app.live.enabled = true;
    h.app.text_editor_focused = true;
    h.app.live.ingest(commit("r2", 2));
    h.app.tick_live_view(&h.ctx);
    assert_eq!(waiting(&h), [(Some(2), false)]);

    // The work list moved on (another commit of the artifact) while the window was busy.
    h.app.artifacts.iter_mut().find(|listed| listed.id == "a1").expect("a1 is listed").revision = 3;
    h.app.text_editor_focused = false;
    h.app.tick_live_view(&h.ctx);
    assert!(waiting(&h).is_empty(), "the stale batch is dropped");
    assert!(h.app.live.playing.is_none(), "and not played");
}
