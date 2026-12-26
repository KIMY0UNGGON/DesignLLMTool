//! Documents with thousands of pictures, such as `big_file.hwp` (record 489): 16,384 pictures of one image, each alone in its
//! paragraph.
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use designllm_contracts::FlowBlock;
use rhwp::model::control::Control;
use rhwp::model::document::{Document, Section};
use rhwp::model::paragraph::Paragraph as RParagraph;

use crate::bin_data::tests::{lazy, Bomb};
use crate::project::{project, Assets, LocKind};

fn picture(bin_data_id: u16) -> Control {
    let mut picture = rhwp::model::image::Picture::default();
    picture.image_attr.bin_data_id = bin_data_id;
    Control::Picture(Box::new(picture))
}

/// A document with `count` paragraphs that hold only a picture of the first image.
fn pictures(count: usize) -> Document {
    let paragraphs = (0..count).map(|_| RParagraph { controls: vec![picture(1)], ..Default::default() }).collect();
    Document { sections: vec![Section { paragraphs, ..Default::default() }], ..Default::default() }
}

/// Every such paragraph read the whole id map again, so `big_file.hwp` took ten minutes to open. In a debug build this
/// document takes under a second, and took minutes.
#[test]
fn thousands_of_paragraphs_with_only_an_object_open_at_once() {
    const COUNT: usize = 20_000;
    let doc = pictures(COUNT);
    let started = Instant::now();
    let projection = project(&doc, None, true, Assets::HashOnly).unwrap();
    let took = started.elapsed();
    assert_eq!(projection.document.sections[0].blocks.len(), COUNT);
    assert!(took < Duration::from_secs(20), "{took:?}");
    // The paragraph has no block, so it has no id either; the object has one.
    for path in [vec![0, 0], vec![0, COUNT - 1]] {
        assert_eq!(projection.ids.id_at(LocKind::Paragraph, &path), None);
        assert!(projection.ids.id_at(LocKind::Opaque, &[path.as_slice(), &[0]].concat()).is_some());
    }
}

/// 60 pictures of one image of 10 MB are over the 512 MB limit of a document if each one counts.
#[test]
fn every_picture_of_one_image_is_shown() {
    let image = Arc::new(Bomb { len: 10 << 20, reads: AtomicUsize::new(0) });
    let mut doc = pictures(60);
    doc.bin_data_content = vec![lazy(1, &image)];
    let projection = project(&doc, None, true, Assets::HashOnly).unwrap();
    assert!(projection.document.sections[0].blocks.iter().all(|b| matches!(b, FlowBlock::Image(_))));
    assert_eq!((projection.asset_count, image.reads.load(Ordering::SeqCst)), (60, 1));
}

/// The warmed save and a replay in a fresh engine must agree. Verification still reads the
/// supplied file and detects a changed image even when the edit log has a cache hit.
#[test]
fn cached_save_checks_every_picture_against_the_reopened_file() {
    use crate::kept_records_tests::{append, first_paragraph};
    use crate::paragraph_keys_tests::{flow, Product};
    use designllm_contracts::{ArtifactBody, EngineAdapter};

    let product = Product::new();
    let original = product.open(include_bytes!("../../../../fixtures/hwp/test-image.hwp"));
    let changed = product.apply(&original, vec![append(first_paragraph(&original), " checked")]).unwrap();
    let bytes = product.save(&changed);
    let fresh = crate::HwpEngine::default().encode_native(&changed, &product.ctx()).unwrap();
    assert_eq!(bytes, fresh.bytes);
    let reopened = product.open(&bytes);
    let expected = crate::image_hashes(flow(&original));
    assert_eq!(expected.len(), 5);
    assert!(expected.iter().all(Option::is_some));
    assert_eq!(crate::image_hashes(flow(&reopened)), expected);
    let mut altered = changed;
    let ArtifactBody::Flow(body) = &mut altered.body else { unreachable!() };
    let image = body.sections[0].blocks.iter_mut().rev().find_map(|b| match b {
        FlowBlock::Image(node) => Some(node),
        _ => None,
    }).unwrap();
    image.asset = None;
    let report = product.engine.verify_saved(&altered, &bytes, &product.ctx()).unwrap();
    assert!(report.diagnostics.iter().any(|d| d.blocking && d.code == "hwp_saved_images_mismatch"));
}

#[test]
fn a_long_picture_document_keeps_the_same_first_page_thumbnail() {
    use crate::paragraph_keys_tests::{flow, Product};

    let product = Product::new();
    let input = include_bytes!("../../../../fixtures/hwp/test-image.hwp");
    let file = crate::inspect::open(input).unwrap();
    let mut doc = flow(&product.open(input)).clone();
    let render = |body: &designllm_contracts::FlowDocument| product.engine.preview_image(body, &file, &product.ctx(), &mut vec![]).unwrap().unwrap();
    let expected = render(&doc);
    let blocks = &mut doc.sections[0].blocks;
    assert!(!blocks.is_empty());
    while blocks.len() < 128 { blocks.extend_from_within(..); }
    assert!(render(&doc) == expected);
}
