//! BinData access shared by the projection and the picture edits.
//!
//! - Lookup: a picture's `bin_data_id` is the 1-based position of its BIN_DATA record. rhwp renders and saves with that
//!   rule and falls back to the storage id only past the end of the list; [`content_index`] is the same rule.
//! - Bounded load: rhwp's `BinDataBytes::load` inflates a BinData stream without a limit, so a small deflate bomb would
//!   exhaust memory. [`Budget`] loads with `load_limited` under the per-stream cap of the container checks
//!   (`MAX_HWP_STREAM_INFLATED`) and a total for one pass over the document (`MAX_HWP_TOTAL_INFLATED`). An item over
//!   either, or one that cannot be read, is refused (`None`), and the caller keeps the picture without its image.
//! - One pass reads each item once: a [`Budget`] remembers the asset of every item (or that it was refused), so many
//!   pictures of one item cost its size once. A file with 16,384 pictures of one 3.9 MB image showed 136 of them, because
//!   every picture was charged (record 489). Different items still share the total.
//! - Memo: an item read from the original file (`BinDataBytes::Lazy`) cannot change, so an edit session ([`Memo`])
//!   inflates and hashes it once for all its passes. The first picture of a remembered item in a pass still counts against
//!   that pass's budget, so a projection gives the same result with or without the memo.
use crate::inspect::{MAX_HWP_STREAM_INFLATED, MAX_HWP_TOTAL_INFLATED};
use designllm_contracts::{sha256, AssetRef, AssetStore, DltResult};
use rhwp::model::bin_data::{BinDataBytes, BinDataContent, BinDataResolver};
use rhwp::model::document::Document;
use std::cell::RefCell;
use std::collections::HashMap;
use std::marker::PhantomData;
use std::sync::Arc;

/// Index into `bin_data_content` of 1-based BinData position `id` (rhwp's lookup rule).
pub(crate) fn content_index(doc: &Document, id: u16) -> Option<usize> {
    let index = usize::from(id.checked_sub(1)?);
    if index < doc.bin_data_content.len() { Some(index) } else { doc.bin_data_content.iter().position(|c| c.id == id) }
}

/// The BinData item that a picture with `bin_data_id` shows.
pub(crate) fn picture_content(doc: &Document, id: u16) -> Option<&BinDataContent> {
    content_index(doc, id).and_then(|i| doc.bin_data_content.get(i))
}

/// The image bytes of the picture with `bin_data_id`, loaded under a fresh [`Budget`]; `None` when the picture has no
/// item or its item is refused.
pub(crate) fn picture_bytes(doc: &Document, id: u16) -> Option<Vec<u8>> {
    picture_content(doc, id).and_then(|c| Budget::new().load(c))
}

/// Hash and size of an item that an edit session already stored.
#[derive(Clone)]
struct Digest { sha256: String, len: u64 }

type MemoKey = (usize, String);
type MemoEntries = HashMap<MemoKey, (Arc<dyn BinDataResolver>, Digest)>;

/// Items of one edit session that were read from the original file, by resolver and key. The entry keeps its resolver
/// alive, so the address in the key cannot be reused by another resolver while the memo exists.
#[derive(Default)]
pub struct Memo(RefCell<MemoEntries>);

fn memo_key(data: &BinDataBytes) -> Option<(MemoKey, Arc<dyn BinDataResolver>)> {
    match data {
        BinDataBytes::Lazy { resolver, key } => Some(((Arc::as_ptr(resolver) as *const () as usize, key.clone()), Arc::clone(resolver))),
        BinDataBytes::Loaded(_) => None,
    }
}

/// Inflation budget of one pass over a document's BinData: `remaining` bytes in all, at most `stream` for one item.
/// `assets` has the result of every item the pass read, by the address of the item. The document is borrowed for the whole
/// pass (`'a`), so an address names one item.
pub(crate) struct Budget<'a> { remaining: u64, stream: u64, assets: HashMap<*const BinDataContent, Option<AssetRef>>, document: PhantomData<&'a BinDataContent> }

impl<'a> Budget<'a> {
    pub(crate) fn new() -> Self { Self::with(MAX_HWP_TOTAL_INFLATED, MAX_HWP_STREAM_INFLATED) }

    fn with(remaining: u64, stream: u64) -> Self { Self { remaining, stream, assets: HashMap::new(), document: PhantomData } }

    /// The largest item the budget accepts now.
    fn cap(&self) -> u64 { self.remaining.min(self.stream) }

    fn charge(&mut self, len: u64) { self.remaining = self.remaining.saturating_sub(len); }

    /// The decoded bytes of `content`, or `None` when they exceed the cap or cannot be read.
    pub(crate) fn load(&mut self, content: &BinDataContent) -> Option<Vec<u8>> {
        let bytes = content.data.load_limited(usize::try_from(self.cap()).unwrap_or(usize::MAX))?;
        self.charge(bytes.len() as u64);
        Some(bytes)
    }

    /// The asset of `content` with `mime`: put into `store`, or only hashed without one. An item is read and charged on its
    /// first picture of the pass. With `memo` (which needs a store, so a remembered asset is always stored), an item read
    /// from the original file is loaded once for all passes of the session.
    pub(crate) fn asset(&mut self, content: &'a BinDataContent, mime: &str, store: Option<&dyn AssetStore>, memo: Option<&Memo>) -> DltResult<Option<AssetRef>> {
        let item: *const BinDataContent = content;
        if let Some(known) = self.assets.get(&item) { return Ok(known.clone()); }
        let asset = self.first_asset(content, mime, store, memo)?;
        self.assets.insert(item, asset.clone());
        Ok(asset)
    }

    fn first_asset(&mut self, content: &BinDataContent, mime: &str, store: Option<&dyn AssetStore>, memo: Option<&Memo>) -> DltResult<Option<AssetRef>> {
        let key = memo.filter(|_| store.is_some()).zip(memo_key(&content.data));
        if let Some((memo, (k, _))) = &key {
            if let Some((_, d)) = memo.0.borrow().get(k) {
                if d.len > self.cap() { return Ok(None); }
                self.charge(d.len);
                return Ok(Some(AssetRef { sha256: d.sha256.clone(), mime: mime.into(), bytes: d.len }));
            }
        }
        let Some(bytes) = self.load(content) else { return Ok(None) };
        let asset = match store {
            Some(store) => store.put(&bytes, mime)?,
            None => AssetRef { sha256: sha256(&bytes), mime: mime.into(), bytes: bytes.len() as u64 },
        };
        if let Some((memo, (k, resolver))) = key {
            memo.0.borrow_mut().insert(k, (resolver, Digest { sha256: asset.sha256.clone(), len: bytes.len() as u64 }));
        }
        Ok(Some(asset))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A stream that inflates to `len` zero bytes. `resolve` (rhwp's unbounded load) panics, so a test fails if any path
    /// still uses it; the bounded path refuses what is over its limit without materializing it.
    #[derive(Debug)]
    pub(crate) struct Bomb { pub(crate) len: usize, pub(crate) reads: AtomicUsize }

    impl BinDataResolver for Bomb {
        fn resolve(&self, key: &str) -> Vec<u8> { panic!("unbounded BinData load of {key}") }
        fn resolve_limited(&self, _key: &str, max_bytes: usize) -> Option<Vec<u8>> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            (self.len <= max_bytes).then(|| vec![0; self.len])
        }
    }

    pub(crate) fn lazy(id: u16, resolver: &Arc<Bomb>) -> BinDataContent {
        let resolver: Arc<dyn BinDataResolver> = Arc::clone(resolver) as Arc<dyn BinDataResolver>;
        BinDataContent { id, data: BinDataBytes::Lazy { resolver, key: format!("BIN{id:04X}.png") }, extension: "png".into() }
    }

    #[test]
    fn a_bomb_is_refused_without_an_unbounded_load() {
        // About 10 GiB once inflated: over the per-stream cap.
        let bomb = Arc::new(Bomb { len: 10 << 30, reads: AtomicUsize::new(0) });
        assert!(Budget::new().load(&lazy(1, &bomb)).is_none());
        let content = lazy(1, &bomb);
        assert!(Budget::new().asset(&content, "image/png", None, None).unwrap().is_none());
    }

    #[test]
    fn the_total_budget_refuses_what_the_stream_cap_allows() {
        let item = Arc::new(Bomb { len: 100, reads: AtomicUsize::new(0) });
        let mut budget = Budget::with(400, 100);
        let loaded: Vec<bool> = (0..5).map(|_| budget.load(&lazy(1, &item)).is_some()).collect();
        assert_eq!(loaded, [true, true, true, true, false]);
        assert!(Budget::with(400, 99).load(&lazy(1, &item)).is_none());
    }

    #[test]
    fn content_index_counts_positions_and_falls_back_to_storage_ids() {
        let bomb = Arc::new(Bomb { len: 1, reads: AtomicUsize::new(0) });
        let mut doc = Document { bin_data_content: vec![lazy(2, &bomb), lazy(1, &bomb)], ..Document::default() };
        assert_eq!(content_index(&doc, 1), Some(0));
        assert_eq!(content_index(&doc, 2), Some(1));
        assert_eq!(content_index(&doc, 0), None);
        doc.bin_data_content.truncate(1);
        assert_eq!(content_index(&doc, 2), Some(0));
    }

    struct Store;
    impl AssetStore for Store {
        fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef> { Ok(AssetRef { sha256: sha256(bytes), mime: mime.into(), bytes: bytes.len() as u64 }) }
        fn read(&self, _: &AssetRef) -> DltResult<Vec<u8>> { unreachable!() }
        fn lookup(&self, _: &str) -> DltResult<AssetRef> { unreachable!() }
    }

    /// Every picture of a repeated item read and charged it again, so only the first ones up to the total were shown
    /// (record 489).
    #[test]
    fn a_repeated_item_is_read_and_charged_once() {
        let (shown, refused) = (Arc::new(Bomb { len: 100, reads: AtomicUsize::new(0) }), Arc::new(Bomb { len: 101, reads: AtomicUsize::new(0) }));
        let (shown_item, refused_item) = (lazy(1, &shown), lazy(2, &refused));
        for store in [None, Some(&Store as &dyn AssetStore)] {
            let mut budget = Budget::with(150, 100);
            let before = (shown.reads.load(Ordering::SeqCst), refused.reads.load(Ordering::SeqCst));
            for _ in 0..1000 {
                assert_eq!(budget.asset(&shown_item, "image/png", store, None).unwrap().map(|a| a.bytes), Some(100));
                assert!(budget.asset(&refused_item, "image/png", store, None).unwrap().is_none());
            }
            assert_eq!((shown.reads.load(Ordering::SeqCst), refused.reads.load(Ordering::SeqCst)), (before.0 + 1, before.1 + 1));
        }
    }

    #[test]
    fn different_items_share_the_total_with_or_without_the_memo() {
        let item = Arc::new(Bomb { len: 100, reads: AtomicUsize::new(0) });
        let items: Vec<BinDataContent> = (1..=5).map(|id| lazy(id, &item)).collect();
        let memo = Memo::default();
        let pass = |memo: Option<&Memo>| {
            let mut budget = Budget::with(400, 100);
            // Every item twice: the second picture of an item gets the result of the first.
            let mut shown = || items.iter().map(|c| budget.asset(c, "image/png", Some(&Store), memo).unwrap().is_some()).collect::<Vec<_>>();
            (shown(), shown())
        };
        let first = pass(Some(&memo));
        assert_eq!(first, (vec![true, true, true, true, false], vec![true, true, true, true, false]));
        assert_eq!(pass(Some(&memo)), first, "a later pass of the session shows the same pictures");
        // The item over the total is not kept, so each pass reads it.
        assert_eq!(item.reads.load(Ordering::SeqCst), 4 + 2, "the memo reads a shown item once");
        assert_eq!(pass(None), first);
        assert_eq!(item.reads.load(Ordering::SeqCst), 6 + 5);
    }
}
