//! BinData access shared by the projection and the picture edits.
//!
//! - Lookup: a picture's `bin_data_id` is the 1-based position of its BIN_DATA record. rhwp renders and saves with that
//!   rule and falls back to the storage id only past the end of the list; [`content_index`] is the same rule.
//! - Bounded load: rhwp's `BinDataBytes::load` inflates a BinData stream without a limit, so a small deflate bomb would
//!   exhaust memory. [`Budget`] loads with `load_limited` under the per-stream cap of the container checks
//!   (`MAX_HWP_STREAM_INFLATED`) and a total for one pass over the document (`MAX_HWP_TOTAL_INFLATED`). An item over
//!   either, or one that cannot be read, is refused (`None`), and the caller keeps the picture without its image.
//! - Memo: an item read from the original file (`BinDataBytes::Lazy`) cannot change, so an edit session ([`Memo`])
//!   inflates and hashes it once. A remembered item still counts against the budget, so a projection gives the same
//!   result with or without the memo.
use crate::inspect::{MAX_HWP_STREAM_INFLATED, MAX_HWP_TOTAL_INFLATED};
use designllm_contracts::{sha256, AssetRef, AssetStore, DltResult};
use rhwp::model::bin_data::{BinDataBytes, BinDataContent, BinDataResolver};
use rhwp::model::document::Document;
use std::cell::RefCell;
use std::collections::HashMap;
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

/// Items of one edit session that were read from the original file, by resolver and key. The entry keeps its resolver
/// alive, so the address in the key cannot be reused by another resolver while the memo exists.
#[derive(Default)]
pub struct Memo(RefCell<HashMap<(usize, String), (Arc<dyn BinDataResolver>, Digest)>>);

fn memo_key(data: &BinDataBytes) -> Option<((usize, String), Arc<dyn BinDataResolver>)> {
    match data {
        BinDataBytes::Lazy { resolver, key } => Some(((Arc::as_ptr(resolver) as *const () as usize, key.clone()), Arc::clone(resolver))),
        BinDataBytes::Loaded(_) => None,
    }
}

/// Inflation budget of one pass over a document's BinData: `remaining` bytes in all, at most `stream` for one item.
pub(crate) struct Budget { remaining: u64, stream: u64 }

impl Budget {
    pub(crate) fn new() -> Self { Self { remaining: MAX_HWP_TOTAL_INFLATED, stream: MAX_HWP_STREAM_INFLATED } }

    /// The largest item the budget accepts now.
    fn cap(&self) -> u64 { self.remaining.min(self.stream) }

    fn charge(&mut self, len: u64) { self.remaining = self.remaining.saturating_sub(len); }

    /// The decoded bytes of `content`, or `None` when they exceed the cap or cannot be read.
    pub(crate) fn load(&mut self, content: &BinDataContent) -> Option<Vec<u8>> {
        let bytes = content.data.load_limited(usize::try_from(self.cap()).unwrap_or(usize::MAX))?;
        self.charge(bytes.len() as u64);
        Some(bytes)
    }

    /// The asset of `content` with `mime`: put into `store`, or only hashed without one. With `memo` (which needs a
    /// store, so a remembered asset is always stored), an item read from the original file is loaded once.
    pub(crate) fn asset(&mut self, content: &BinDataContent, mime: &str, store: Option<&dyn AssetStore>, memo: Option<&Memo>) -> DltResult<Option<AssetRef>> {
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
        assert!(Budget::new().asset(&lazy(1, &bomb), "image/png", None, None).unwrap().is_none());
    }

    #[test]
    fn the_total_budget_refuses_what_the_stream_cap_allows() {
        let item = Arc::new(Bomb { len: 100, reads: AtomicUsize::new(0) });
        let mut budget = Budget { remaining: 400, stream: 100 };
        let loaded: Vec<bool> = (0..5).map(|_| budget.load(&lazy(1, &item)).is_some()).collect();
        assert_eq!(loaded, [true, true, true, true, false]);
        assert!(Budget { remaining: 400, stream: 99 }.load(&lazy(1, &item)).is_none());
    }

    #[test]
    fn content_index_counts_positions_and_falls_back_to_storage_ids() {
        let bomb = Arc::new(Bomb { len: 1, reads: AtomicUsize::new(0) });
        let mut doc = Document::default();
        doc.bin_data_content = vec![lazy(2, &bomb), lazy(1, &bomb)];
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

    #[test]
    fn the_memo_loads_an_original_item_once_and_still_counts_it() {
        let item = Arc::new(Bomb { len: 100, reads: AtomicUsize::new(0) });
        let memo = Memo::default();
        let pass = |memo: Option<&Memo>| {
            let mut budget = Budget { remaining: 400, stream: 100 };
            (0..5).map(|_| budget.asset(&lazy(1, &item), "image/png", Some(&Store), memo).unwrap().is_some()).collect::<Vec<_>>()
        };
        let first = pass(Some(&memo));
        assert_eq!(first, [true, true, true, true, false]);
        assert_eq!(pass(Some(&memo)), first);
        assert_eq!(item.reads.load(Ordering::SeqCst), 1, "the memo reads the item once");
        assert_eq!(pass(None), first);
        assert_eq!(item.reads.load(Ordering::SeqCst), 6);
    }
}
