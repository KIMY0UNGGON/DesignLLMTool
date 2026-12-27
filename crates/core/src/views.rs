//! Host-session state that is not part of the durable document: views (selection, visible
//! page, client transform), target reservations, cached layouts and render snapshots.
use crate::blobs::{StagedAsset, StagingAssets};
use crate::errors::{err, invalid};
use crate::scope::WorkbookRange;
use designllm_contracts::*;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const DEFAULT_RESERVATION_MS: u64 = 30_000;
pub const MAX_RESERVATION_MS: u64 = 300_000;
const SCENE_CACHE: usize = 4;
const SNAPSHOT_CACHE: usize = 96;
/// Standalone previews (such as `render.chart` PNGs) held in memory for follow-up `asset.read`.
const CHART_PREVIEW_CACHE: usize = 64;
/// Raw pixels of `render.pixels` held for the most recently answered snapshots (68i): at most this many bytes in all. A page whose
/// pixels alone are larger is not held.
const PIXEL_CACHE_BYTES: usize = 160 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct ViewState {
    pub artifact_id: String,
    pub revision: Revision,
    pub selection: Selection,
    pub visible_page: u32,
    /// (page_index, client transform) last set by view.transform.set.
    pub transform: Option<(u32, ViewTransform)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Reservation {
    pub reservation_id: String,
    pub artifact_id: String,
    pub view_id: String,
    pub owner: String,
    pub node_ids: BTreeSet<String>,
    /// A job's reservation of its target_ids: held while the job is queued, running or
    /// validating (no ttl), passed only by that job's writes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    /// What the reservation holds in conflict checks: its nodes with what lies inside them (`Workspace::holds_in`), and for a
    /// job also what its commits created. Recomputed after each commit of the artifact (`Workspace::refresh_holds`).
    #[serde(skip)]
    pub held: BTreeSet<String>,
    #[serde(skip)]
    pub expires: Instant,
}

/// The ids of `ids` that a reservation holds, on its current revision or (`extra`, by reservation id) on a candidate. An id
/// is held as it is, and a workbook range that is not listed cell by cell (a whole column or row, or a very large range:
/// `WorkbookRange::listed`) as a rectangle: it holds every cell and range it overlaps, and is held by each held one it overlaps.
fn held_hits(reservation: &Reservation, extra: &BTreeMap<String, BTreeSet<String>>, ids: &BTreeSet<String>) -> Vec<String> {
    let also = extra.get(&reservation.reservation_id);
    let held = || reservation.held.iter().chain(also.into_iter().flatten());
    // Every unlisted range contains ':'; listed cells do not, and need no parsing here.
    let unlisted_held: Vec<WorkbookRange> = held()
        .filter(|id| id.contains(':'))
        .filter_map(|id| WorkbookRange::parse(id))
        .filter(|range| !range.listed())
        .collect();
    let mut all_held: Option<Vec<WorkbookRange>> = None;
    ids.iter().filter(|id| {
        if reservation.held.contains(*id) || also.is_some_and(|set| set.contains(*id)) { return true; }
        if unlisted_held.is_empty() && !id.contains(':') { return false; }
        let Some(range) = WorkbookRange::parse(id) else { return false };
        if unlisted_held.iter().any(|held| held.overlaps(&range)) { return true; }
        if range.listed() { return false; }
        all_held.get_or_insert_with(|| held().filter_map(|id| WorkbookRange::parse(id)).collect()).iter().any(|held| held.overlaps(&range))
    }).cloned().collect()
}

#[derive(Default)]
pub struct Views {
    pub views: HashMap<String, ViewState>,
    /// The view that most recently called selection.set (the user's focused document).
    pub active: Option<String>,
    pub reservations: HashMap<String, Reservation>,
}
impl Views {
    pub fn prune(&mut self) { let now = Instant::now(); self.reservations.retain(|_, r| r.job_id.is_some() || r.expires > now); }
    pub fn busy_any(&mut self, artifact_id: &str, actor: &str, job: Option<&str>) -> Option<(Vec<String>, String)> {
        self.prune();
        self.reservations.values().find(|r| {
            r.artifact_id == artifact_id && match (r.job_id.as_deref(), job) {
                (Some(holder), Some(writer)) => holder != writer,
                (None, None) => r.owner != actor,
                _ => true,
            }
        }).map(|r| (r.node_ids.iter().cloned().collect(), r.owner.clone()))
    }
    /// Reserved ids among `ids` held by someone other than the writer: `actor` for a user write,
    /// `job` (its job id) for a job write. A user passes their own reservation, a job passes only
    /// its own job reservation; users never pass a job's and jobs never pass a user's.
    pub fn busy(&mut self, artifact_id: &str, ids: &BTreeSet<String>, actor: &str, job: Option<&str>) -> Option<(Vec<String>, String)> {
        self.busy_with(artifact_id, ids, actor, job, &BTreeMap::new())
    }
    /// `busy`, also counting `extra` (reservation id -> the ids it would hold on the candidate revision of this change).
    pub fn busy_with(&mut self, artifact_id: &str, ids: &BTreeSet<String>, actor: &str, job: Option<&str>, extra: &BTreeMap<String, BTreeSet<String>>) -> Option<(Vec<String>, String)> {
        self.prune();
        for r in self.reservations.values() {
            if r.artifact_id != artifact_id { continue; }
            let own = match (r.job_id.as_deref(), job) {
                (Some(holder), Some(writer)) => holder == writer,
                (None, None) => r.owner == actor,
                _ => false,
            };
            if own { continue; }
            let hit = held_hits(r, extra, ids);
            if !hit.is_empty() { return Some((hit, r.owner.clone())); }
        }
        None
    }
    /// TARGET_BUSY when another reservation holds one of `ids` (a job checks before it reserves).
    pub fn check_free(&mut self, artifact_id: &str, ids: &BTreeSet<String>, job_id: &str) -> DltResult<()> {
        self.check_free_with(artifact_id, ids, job_id, &BTreeMap::new())
    }
    /// `check_free`, also counting `extra` (see `busy_with`).
    pub fn check_free_with(&mut self, artifact_id: &str, ids: &BTreeSet<String>, job_id: &str, extra: &BTreeMap<String, BTreeSet<String>>) -> DltResult<()> {
        self.prune();
        for r in self.reservations.values() {
            if r.artifact_id != artifact_id || r.job_id.as_deref() == Some(job_id) { continue; }
            let hit = held_hits(r, extra, ids);
            if !hit.is_empty() {
                let mut e = err(ErrorCode::TargetBusy, format!("target_ids are reserved by {:?}", r.owner));
                e.affected_ids = hit;
                return Err(e);
            }
        }
        Ok(())
    }
    /// The job's reservation of its targets (replacing an earlier one of the same job). `held` is what it holds (`holds_in`).
    pub fn reserve_job(&mut self, reservation_id: String, artifact_id: &str, job_id: &str, owner: String, ids: BTreeSet<String>, held: BTreeSet<String>) {
        self.release_job(job_id);
        let reservation = Reservation {
            reservation_id, artifact_id: artifact_id.to_string(), view_id: String::new(), owner, node_ids: ids, held,
            job_id: Some(job_id.to_string()), expires: Instant::now(),
        };
        self.reservations.insert(reservation.reservation_id.clone(), reservation);
    }
    /// The job's reservation: (reservation_id, ids).
    pub fn job_reservation(&self, job_id: &str) -> Option<(String, BTreeSet<String>)> {
        self.reservations.values().find(|r| r.job_id.as_deref() == Some(job_id)).map(|r| (r.reservation_id.clone(), r.node_ids.clone()))
    }
    /// The reservations on an artifact (copies: their holds are read, then set with `set_held`).
    pub fn reservations_on(&self, artifact_id: &str) -> Vec<Reservation> {
        self.reservations.values().filter(|r| r.artifact_id == artifact_id).cloned().collect()
    }
    /// Whether any reservation sits on the artifact.
    pub fn reserved(&self, artifact_id: &str) -> bool {
        self.reservations.values().any(|r| r.artifact_id == artifact_id)
    }
    /// Sets what a reservation holds in conflict checks (recomputed after each commit of its artifact, see `refresh_holds`).
    pub fn set_held(&mut self, reservation_id: &str, held: BTreeSet<String>) {
        if let Some(r) = self.reservations.get_mut(reservation_id) { r.held = held; }
    }
    pub fn release_job(&mut self, job_id: &str) {
        self.reservations.retain(|_, r| r.job_id.as_deref() != Some(job_id));
    }
    /// A user's reservation of `req.node_ids`. `held` is what those nodes hold (`Workspace::reservation_holds`): it is checked
    /// against what the other reservations hold, and kept as this reservation's holds until the next commit.
    pub fn reserve(&mut self, req: &ReservationRequest, ttl_ms: u64, held: BTreeSet<String>) -> DltResult<Reservation> {
        self.prune();
        for r in self.reservations.values() {
            if r.artifact_id == req.artifact_id && (r.job_id.is_some() || r.owner != req.owner) {
                let hit = held_hits(r, &BTreeMap::new(), &held);
                if !hit.is_empty() {
                    let mut e = err(ErrorCode::TargetBusy, format!("targets are reserved by {:?}", r.owner));
                    e.affected_ids = hit;
                    return Err(e);
                }
            }
        }
        // One reservation per (artifact, view, owner): re-reserving renews and replaces it.
        self.reservations.retain(|_, r| !(r.job_id.is_none() && r.artifact_id == req.artifact_id && r.view_id == req.view_id && r.owner == req.owner));
        let reservation = Reservation {
            reservation_id: new_id(), artifact_id: req.artifact_id.clone(), view_id: req.view_id.clone(), owner: req.owner.clone(),
            node_ids: req.node_ids.iter().cloned().collect(), held, job_id: None, expires: Instant::now() + Duration::from_millis(ttl_ms),
        };
        self.reservations.insert(reservation.reservation_id.clone(), reservation.clone());
        Ok(reservation)
    }
}

pub struct SceneEntry { pub scene: Arc<RenderScene>, pub assets: Arc<StagingAssets> }
pub struct SnapshotEntry { pub snapshot: Arc<RenderSnapshot>, pub key: SnapshotKey }
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct SnapshotKey { pub artifact_id: String, pub revision: Revision, pub page_index: u32, pub dpi: u32, pub transparent: bool, pub region: Option<[i64; 4]>, pub node_frames: bool, pub pixels: bool }
impl SnapshotKey {
    pub fn region_key(region: Option<Rect>) -> Option<[i64; 4]> { region.map(|r| [r.x, r.y, r.width, r.height]) }
}

#[derive(Default)]
pub struct RenderCache {
    /// (artifact, revision, node_frames): the scene of `layout` or of `layout_with_node_frames`.
    scenes: VecDeque<((String, Revision, bool), Arc<SceneEntry>)>,
    snapshots: HashMap<String, SnapshotEntry>,
    order: VecDeque<String>,
    by_key: HashMap<SnapshotKey, String>,
    previews: HashMap<String, (String, Arc<Vec<u8>>)>,
    /// Standalone previews (such as `render.chart`), bounded LRU oldest first.
    chart_previews: HashMap<String, (String, Arc<Vec<u8>>)>,
    chart_preview_order: VecDeque<String>,
    /// (snapshot id, its raw pixels), oldest first.
    pixels: VecDeque<(String, Arc<RasterPixels>)>,
}
impl RenderCache {
    pub fn scene(&mut self, artifact_id: &str, revision: Revision, node_frames: bool) -> Option<Arc<SceneEntry>> {
        let pos = self.scenes.iter().position(|((a, r, f), _)| a == artifact_id && *r == revision && *f == node_frames)?;
        let item = self.scenes.remove(pos)?;
        let entry = item.1.clone();
        self.scenes.push_back(item);
        Some(entry)
    }
    pub fn put_scene(&mut self, artifact_id: &str, revision: Revision, node_frames: bool, entry: Arc<SceneEntry>) {
        self.scenes.retain(|((a, r, f), _)| !(a == artifact_id && *r == revision && *f == node_frames));
        self.scenes.push_back(((artifact_id.to_string(), revision, node_frames), entry));
        while self.scenes.len() > SCENE_CACHE { self.scenes.pop_front(); }
    }
    pub fn by_key(&self, key: &SnapshotKey) -> Option<Arc<RenderSnapshot>> { self.by_key.get(key).and_then(|id| self.snapshots.get(id)).map(|e| e.snapshot.clone()) }
    pub fn snapshot(&self, id: &str) -> Option<&SnapshotEntry> { self.snapshots.get(id) }
    pub fn insert(&mut self, snapshot: Arc<RenderSnapshot>, key: SnapshotKey, preview: Option<StagedAsset>) {
        if let Some((r, bytes)) = preview { self.previews.insert(r.sha256.clone(), (r.mime, bytes)); }
        let id = snapshot.id.clone();
        self.by_key.insert(key.clone(), id.clone());
        self.snapshots.insert(id.clone(), SnapshotEntry { snapshot, key });
        self.order.push_back(id);
        while self.order.len() > SNAPSHOT_CACHE {
            if let Some(old) = self.order.pop_front() {
                self.pixels.retain(|(id, _)| *id != old);
                if let Some(e) = self.snapshots.remove(&old) {
                    if self.by_key.get(&e.key) == Some(&old) { self.by_key.remove(&e.key); }
                    if let Some(p) = &e.snapshot.preview { if !self.snapshots.values().any(|s| s.snapshot.preview.as_ref().map(|x| &x.sha256) == Some(&p.sha256)) { self.previews.remove(&p.sha256); } }
                }
            }
        }
    }
    pub fn put_preview(&mut self, asset: &AssetRef, bytes: Arc<Vec<u8>>) {
        self.chart_previews.insert(asset.sha256.clone(), (asset.mime.clone(), bytes));
        self.chart_preview_order.retain(|hash| hash != &asset.sha256);
        self.chart_preview_order.push_back(asset.sha256.clone());
        while self.chart_preview_order.len() > CHART_PREVIEW_CACHE {
            if let Some(oldest) = self.chart_preview_order.pop_front() {
                self.chart_previews.remove(&oldest);
            }
        }
    }
    pub fn preview(&self, hash: &str) -> Option<(String, Arc<Vec<u8>>)> {
        self.previews.get(hash).or_else(|| self.chart_previews.get(hash)).cloned()
    }
    /// The raw pixels held for snapshot `id`.
    pub fn pixels_of(&self, id: &str) -> Option<Arc<RasterPixels>> { self.pixels.iter().find(|(held, _)| held == id).map(|(_, pixels)| Arc::clone(pixels)) }
    /// Holds the raw pixels of snapshot `id` as the most recently used (again, when they were held already), dropping the least
    /// recently used beyond [`PIXEL_CACHE_BYTES`]. The pixels of a snapshot that leaves the cache go with it (`insert`).
    pub fn put_pixels(&mut self, id: &str, pixels: Arc<RasterPixels>) {
        self.pixels.retain(|(held, _)| held != id);
        if pixels.rgba_premultiplied.len() > PIXEL_CACHE_BYTES || !self.snapshots.contains_key(id) {
            return;
        }
        self.pixels.push_back((id.to_string(), pixels));
        while self.pixels.iter().map(|(_, p)| p.rgba_premultiplied.len()).sum::<usize>() > PIXEL_CACHE_BYTES {
            self.pixels.pop_front();
        }
    }
    /// Preview assets rendered from `artifact_id` (job-bound read scope).
    pub fn previews_of(&self, artifact_id: &str) -> Vec<String> {
        self.snapshots.values().filter(|s| s.snapshot.artifact_id == artifact_id).filter_map(|s| s.snapshot.preview.as_ref().map(|p| p.sha256.clone())).collect()
    }
}

pub fn check_transform(t: &ViewTransform) -> DltResult<()> {
    if t.id.trim().is_empty() { return Err(invalid("transform.id is empty")); }
    if t.dpi == 0 || t.dpi > 9_600 { return Err(invalid("transform.dpi must be 1..=9600")); }
    if t.zoom_milli == 0 || t.zoom_milli > 100_000 { return Err(invalid("transform.zoom_milli must be 1..=100000")); }
    if let Some(c) = t.crop { if c.width <= 0 || c.height <= 0 { return Err(invalid("transform.crop must have positive size")); } }
    Ok(())
}
/// Nearest integer, ties away from zero.
fn div_round(n: i128, d: i128) -> i128 { let q = (n.abs() * 2 + d.abs()) / (d.abs() * 2); if (n < 0) != (d < 0) { -q } else { q } }
fn to_i64(v: i128) -> DltResult<i64> { i64::try_from(v).map_err(|_| invalid("coordinate overflow")) }

/// Screen micro-pixels to page EMU: emu = crop + (screen - offset) * 914400 * 1000 / (1e6 * dpi * zoom_milli).
pub fn screen_to_emu(t: &ViewTransform, p: ScreenPoint) -> DltResult<Point> {
    check_transform(t)?;
    let den = 1_000_000i128 * i128::from(t.dpi) * i128::from(t.zoom_milli);
    let num = i128::from(EMU_PER_INCH) * 1000;
    let (cx, cy) = t.crop.map(|c| (c.x, c.y)).unwrap_or((0, 0));
    let x = i128::from(cx) + div_round((i128::from(p.x_micropx) - i128::from(t.offset_x_micropx)) * num, den);
    let y = i128::from(cy) + div_round((i128::from(p.y_micropx) - i128::from(t.offset_y_micropx)) * num, den);
    Ok(Point { x: to_i64(x)?, y: to_i64(y)? })
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct ScreenRect { pub x_micropx: i64, pub y_micropx: i64, pub width_micropx: i64, pub height_micropx: i64 }

/// Page EMU rect to screen micro-pixels (inverse of [`screen_to_emu`]).
pub fn emu_to_screen(t: &ViewTransform, r: Rect) -> DltResult<ScreenRect> {
    check_transform(t)?;
    let num = 1_000_000i128 * i128::from(t.dpi) * i128::from(t.zoom_milli);
    let den = i128::from(EMU_PER_INCH) * 1000;
    let (cx, cy) = t.crop.map(|c| (c.x, c.y)).unwrap_or((0, 0));
    let x0 = i128::from(t.offset_x_micropx) + div_round((i128::from(r.x) - i128::from(cx)) * num, den);
    let y0 = i128::from(t.offset_y_micropx) + div_round((i128::from(r.y) - i128::from(cy)) * num, den);
    let x1 = i128::from(t.offset_x_micropx) + div_round((i128::from(r.x) + i128::from(r.width) - i128::from(cx)) * num, den);
    let y1 = i128::from(t.offset_y_micropx) + div_round((i128::from(r.y) + i128::from(r.height) - i128::from(cy)) * num, den);
    Ok(ScreenRect { x_micropx: to_i64(x0)?, y_micropx: to_i64(y0)?, width_micropx: to_i64(x1 - x0)?, height_micropx: to_i64(y1 - y0)? })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn whole_workbook_change_respects_other_reservations() {
        let mut views = Views::default();
        let ids = BTreeSet::from(["2!A1".to_string()]);
        views.reserve_job("reservation".into(), "book", "job", "owner".into(), ids.clone(), ids);
        assert!(views.busy_any("book", "other", None).is_some());
        assert!(views.busy_any("book", "owner", Some("job")).is_none());
        assert!(views.busy_any("other-book", "other", None).is_none());
    }
    fn ids(values: &[&str]) -> BTreeSet<String> { values.iter().map(|value| value.to_string()).collect() }

    #[test]
    fn a_whole_column_reservation_holds_every_cell_in_it() {
        let mut views = Views::default();
        views.reserve_job("reservation".into(), "book", "job", "job owner".into(), ids(&["1!A:A"]), ids(&["1!A:A"]));
        // A cell of the column, a listed range across it and a larger range across it are held; the next column, another
        // sheet and another workbook are not.
        let (hit, owner) = views.busy("book", &ids(&["1!A5"]), "user", None).expect("a cell of a reserved column is busy");
        assert_eq!((hit, owner.as_str()), (vec!["1!A5".to_string()], "job owner"));
        assert_eq!(views.busy("book", &ids(&["1!B5", "1!A1048576", "1!C:C"]), "user", None).unwrap().0, vec!["1!A1048576".to_string()]);
        assert!(views.busy("book", &ids(&["1!A1:B2"]), "user", None).is_some());
        assert!(views.busy("book", &ids(&["1!1:3"]), "user", None).is_some(), "whole rows cross the reserved column");
        assert!(views.busy("book", &ids(&["1!B5", "1!B:D", "2!A5", "1!AA1"]), "user", None).is_none());
        assert!(views.busy("other-book", &ids(&["1!A5"]), "user", None).is_none());
        // The job itself passes; a user cannot reserve a cell inside the column.
        assert!(views.busy("book", &ids(&["1!A5"]), "user", Some("job")).is_none());
        let request = ReservationRequest { artifact_id: "book".into(), expected_revision: 0, view_id: "view".into(), owner: "user".into(), node_ids: vec!["1!A7".into()] };
        let refused = views.reserve(&request, 1_000, ids(&["1!A7"])).unwrap_err();
        assert_eq!((refused.code, refused.affected_ids), (ErrorCode::TargetBusy, vec!["1!A7".to_string()]));
        assert!(views.check_free("book", &ids(&["1!A2:A3"]), "another job").is_err());
    }

    #[test]
    fn a_cell_reservation_is_hit_by_a_change_of_its_whole_column_or_a_large_range() {
        let mut views = Views::default();
        views.reserve_job("reservation".into(), "book", "job", "job owner".into(), ids(&["1!C10"]), ids(&["1!C10"]));
        assert_eq!(views.busy("book", &ids(&["1!C:C"]), "user", None).unwrap().0, vec!["1!C:C".to_string()]);
        assert!(views.busy("book", &ids(&["1!10:10"]), "user", None).is_some());
        // 200,000 cells: not listed cell by cell, compared as a rectangle.
        assert!(views.busy("book", &ids(&["1!A1:D50000"]), "user", None).is_some());
        assert!(views.busy("book", &ids(&["1!D:F", "1!11:20", "2!C:C", "1!A11:D50000"]), "user", None).is_none());
    }

    fn t(dpi: u32, zoom: u32, ox: i64, oy: i64, crop: Option<Rect>) -> ViewTransform { ViewTransform { id: "t".into(), dpi, zoom_milli: zoom, offset_x_micropx: ox, offset_y_micropx: oy, crop } }
    #[test]
    fn transform_roundtrip_and_rounding() {
        // 144 dpi, 100%: one inch is 144 px = 144_000_000 micropx.
        let tr = t(144, 1000, 0, 0, None);
        assert_eq!(screen_to_emu(&tr, ScreenPoint { x_micropx: 144_000_000, y_micropx: 72_000_000 }).unwrap(), Point { x: EMU_PER_INCH, y: EMU_PER_INCH / 2 });
        let r = emu_to_screen(&tr, Rect { x: EMU_PER_INCH, y: 0, width: EMU_PER_INCH, height: EMU_PER_INCH }).unwrap();
        assert_eq!(r, ScreenRect { x_micropx: 144_000_000, y_micropx: 0, width_micropx: 144_000_000, height_micropx: 144_000_000 });
        // 96 dpi, 150% zoom, offset and crop.
        let tr = t(96, 1500, 10_000_000, -5_000_000, Some(Rect { x: 914_400, y: 0, width: 914_400, height: 914_400 }));
        let p = screen_to_emu(&tr, ScreenPoint { x_micropx: 10_000_000 + 144_000_000, y_micropx: -5_000_000 }).unwrap();
        assert_eq!(p, Point { x: 2 * EMU_PER_INCH, y: 0 });
        // One pixel at 144 dpi is 6350 EMU; one micro-pixel (0.00635 EMU) rounds to 0.
        let tr = t(144, 1000, 0, 0, None);
        assert_eq!(screen_to_emu(&tr, ScreenPoint { x_micropx: 1_000_000, y_micropx: -1_000_000 }).unwrap(), Point { x: 6350, y: -6350 });
        assert_eq!(screen_to_emu(&tr, ScreenPoint { x_micropx: 1, y_micropx: -1 }).unwrap(), Point { x: 0, y: 0 });
        // 100 dpi: one micro-pixel = 0.009144 EMU.
        let tr = t(100, 1000, 0, 0, None);
        assert_eq!(screen_to_emu(&tr, ScreenPoint { x_micropx: 125_000, y_micropx: 0 }).unwrap().x, 1143); // 1143.0 exactly
        assert_eq!(div_round(5, 2), 3);
        assert_eq!(div_round(-5, 2), -3);
        assert!(check_transform(&t(0, 1000, 0, 0, None)).is_err());
        assert!(check_transform(&t(96, 0, 0, 0, None)).is_err());
    }

    #[test]
    fn memory_audit_render_cache_shares_a_snapshot_until_eviction() {
        let mut cache = RenderCache::default();
        let key = SnapshotKey { artifact_id: "doc".into(), revision: 0, page_index: 0, dpi: 96, transparent: false, region: None, node_frames: false, pixels: false };
        let insert = |cache: &mut RenderCache, revision: u64| {
            let scene = RenderScene { pages: vec![], font_fingerprint: "fonts".into(), diagnostics: vec![], metadata: BTreeMap::new(), links: vec![] };
            let snapshot = RenderSnapshot {
                id: revision.to_string(), artifact_id: key.artifact_id.clone(), revision,
                profile: RenderProfile::default(), scene, preview: None, preview_transform: None,
            };
            cache.insert(Arc::new(snapshot), SnapshotKey { revision, ..key.clone() }, None);
        };
        insert(&mut cache, 0);
        let held = cache.by_key(&key).unwrap();
        assert!(Arc::ptr_eq(&held, &cache.by_key(&key).unwrap()));
        assert!(Arc::ptr_eq(&held, &cache.snapshot("0").unwrap().snapshot));
        for i in 1..=SNAPSHOT_CACHE { insert(&mut cache, i as u64); }
        assert!(cache.by_key(&key).is_none() && cache.snapshot("0").is_none());
        assert_eq!(Arc::strong_count(&held), 1);
        assert_eq!(held.scene.font_fingerprint, "fonts");
    }

    #[test]
    fn standalone_chart_previews_are_readable_and_bounded() {
        let mut cache = RenderCache::default();
        let mut hashes = Vec::new();
        for i in 0..(CHART_PREVIEW_CACHE + 5) {
            let bytes = format!("png-{i}").into_bytes();
            let hash = sha256(&bytes);
            let asset = AssetRef { sha256: hash.clone(), mime: "image/png".into(), bytes: bytes.len() as u64 };
            cache.put_preview(&asset, Arc::new(bytes));
            hashes.push(hash);
        }
        assert!(cache.preview(&hashes[0]).is_none(), "oldest standalone preview should be evicted");
        let latest = cache.preview(hashes.last().unwrap()).expect("latest standalone preview must remain readable");
        assert_eq!(latest.0, "image/png");
    }
}
