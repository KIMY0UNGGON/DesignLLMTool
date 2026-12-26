//! 장평, 상대 크기 and 글자 위치 of HWP files (docs/office/hangul-character-shape-model.md). The layout is that of HWPX, whose tests compare
//! it with Hangul (crates/formats/hwpx/src/character_shape_tests.rs); these are for the reading, the edits and the saves of HWP.
use designllm_contracts::{Artifact, EngineAdapter, FlowBlock, Operation, Primitive, RenderScene, StylePatch, TextRange};
use rhwp::model::document::Document;
use rhwp::model::paragraph::{CharShapeRef, Paragraph};
use rhwp::model::style::CharShape;

use crate::paragraph_keys_tests::Product;

/// Lines of 10 pt text 16 pt apart.
const BASE: &[u8] = include_bytes!("../../hwpx/tests/fixtures/page_stories/para_left.hwpx");
/// 장평, 자간, 상대 크기, 글자 위치 and the size of a character shape.
type Values = ([u8; 7], [i8; 7], [u8; 7], [i8; 7], i32);
type Edit = fn(&mut CharShape);
const OBSOLETE: [&str; 2] = ["hwp_char_ratio_not_rendered", "hwp_char_offset_not_rendered"];

/// The HWP file of one paragraph for each of `texts`, whose character shape `edit` changes: the text after its first two letters.
fn file(texts: &[(&str, Edit)]) -> Vec<u8> {
    let mut document = crate::convert::read_hwpx(BASE).unwrap();
    let first = document.sections[0].paragraphs[0].clone();
    let plain = document.doc_info.char_shapes[first.char_shapes[0].char_shape_id as usize].clone();
    let paragraphs = texts.iter().enumerate().map(|(n, (text, edit))| {
        let mut shape = plain.clone();
        edit(&mut shape);
        document.doc_info.char_shapes.push(shape);
        let id = document.doc_info.char_shapes.len() as u32 - 1;
        let mut p = if n == 0 { first.clone() } else { Paragraph { para_shape_id: first.para_shape_id, ..Paragraph::default() } };
        // Each control takes eight characters of the stored text.
        let before = 8 * p.controls.len() as u32;
        p.text = text.to_string();
        let count = text.chars().count() as u32;
        p.char_offsets = (0..count).map(|k| before + k).collect();
        p.char_count = before + count + 1;
        p.char_shapes = vec![CharShapeRef { start_pos: 0, char_shape_id: first.char_shapes[0].char_shape_id }, CharShapeRef { start_pos: before + 2, char_shape_id: id }];
        p.line_segs.clear();
        p
    }).collect();
    document.sections[0].paragraphs = paragraphs;
    let bytes = rhwp::serializer::serialize_hwp_with_report(&document).unwrap().into_bytes();
    crate::compressed::add_trailers(bytes).unwrap()
}

/// The text of paragraph `n` as drawn: each piece's widths of characters, base line and size (pt).
fn pieces(artifact: &Artifact, scene: &RenderScene, n: usize) -> Vec<(Vec<f64>, f64, f64)> {
    let designllm_contracts::ArtifactBody::Flow(body) = &artifact.body else { panic!("a flow document") };
    let FlowBlock::Paragraph(p) = &body.sections[0].blocks[n] else { panic!("a paragraph") };
    let pt = |emu: i64| emu as f64 / 12_700.0;
    scene.pages.iter().flat_map(|page| &page.primitives).filter_map(|primitive| match primitive {
        Primitive::Text { node_id, origin, style, shaped, .. } if p.runs.iter().any(|run| run.id == *node_id) => {
            Some((shaped.caret_x.windows(2).map(|x| pt(x[1] - x[0])).collect(), pt(origin.y), pt(style.font_size)))
        }
        _ => None,
    }).collect()
}

fn close(ours: &[f64], expected: &[f64]) -> bool {
    ours.len() == expected.len() && ours.iter().zip(expected).all(|(a, b)| (a - b).abs() < 0.02)
}

fn shapes(bytes: &[u8]) -> Vec<Values> {
    let core = crate::edit::open_core(bytes).unwrap();
    let document: &Document = core.document();
    let own = |p: &Paragraph| p.char_shapes.iter().map(|shape| shape.char_shape_id).collect::<Vec<_>>();
    document.sections[0].paragraphs.iter().flat_map(own).map(|id| {
        let shape = &document.doc_info.char_shapes[id as usize];
        (shape.ratios, shape.spacings, shape.relative_sizes, shape.char_offsets, shape.base_size)
    }).collect()
}

#[test]
fn the_values_of_the_file_are_laid_out() {
    let product = Product::new();
    let artifact = product.open(&file(&[
        ("가가가i", |_| {}),
        ("가가가i", |shape| shape.ratios = [50, 200, 100, 100, 100, 100, 100]),
        ("가가가i", |shape| (shape.ratios, shape.spacings) = ([50; 7], [50; 7])),
        ("가가가i", |shape| shape.relative_sizes = [250; 7]),
        ("가가가i", |shape| shape.char_offsets = [50; 7]),
        ("가가가i", |shape| shape.char_offsets = [-100; 7]),
        ("가가", |_| {}),
    ]));
    let scene = product.engine.layout(&artifact, &product.ctx()).unwrap();
    let plain: Vec<f64> = pieces(&artifact, &scene, 0).iter().flat_map(|piece| piece.0.clone()).collect();
    let top = pieces(&artifact, &scene, 0)[0].1;
    for (n, factors, below, size) in [(1, [0.5, 2.0], 0.0, 10.0), (2, [0.75; 2], 0.0, 10.0), (3, [2.5; 2], 0.0, 25.0), (4, [1.0; 2], 5.0, 10.0), (5, [1.0; 2], -10.0, 10.0)] {
        let drawn = pieces(&artifact, &scene, n);
        let [letters, runs @ ..] = &drawn[..] else { panic!("{n}: {drawn:?}") };
        let widths: Vec<_> = runs.iter().flat_map(|run| run.0.iter().copied()).collect();
        assert!(close(&letters.0, &plain[..2]) && close(&widths, &[plain[2] * factors[0], plain[3] * factors[1]]), "{n}: {drawn:?}");
        assert!(runs.iter().all(|run| close(&[run.1 - letters.1, run.2], &[below, size])), "{n}: {drawn:?}");
        // No setting moves the lines.
        assert!((letters.1 - top - 16.0 * n as f64).abs() < 0.13, "{n}: {drawn:?}");
    }
    assert!((pieces(&artifact, &scene, 6)[0].1 - top - 96.0).abs() < 0.13);
    let codes: Vec<&str> = artifact.diagnostics.iter().chain(&scene.diagnostics).map(|d| d.code.as_str()).collect();
    assert!(OBSOLETE.iter().all(|code| !codes.contains(code)), "{codes:?}");
    assert!(!codes.contains(&"char_ratio_outline_not_scaled"), "{codes:?}");
    let scales: Vec<_> = scene.pages[0].primitives.iter().filter_map(|p| match p {
        Primitive::Text { style, .. } => style.char_scale_x_milli,
        _ => None,
    }).collect();
    assert_eq!(scales, [500, 2000, 500]);
}

#[test]
fn range_metrics_are_interned_and_verified_in_all_seven_slots() {
    let product = Product::new();
    let bytes = file(&[("가가가가가가가가", |shape| shape.char_offsets = [10; 7])]);
    let before = product.open(&bytes);
    let FlowBlock::Paragraph(p) = &crate::paragraph_keys_tests::flow(&before).sections[0].blocks[0] else { panic!() };
    let set = |start, end, spacing, scale| Operation::SetTextStyleRange {
        range: TextRange { paragraph_id: p.id.clone(), start, end },
        patch: StylePatch { letter_spacing: Some(spacing), char_scale_x_milli: Some(scale), ..Default::default() },
    };
    let count = |bytes: &[u8]| crate::edit::open_core(bytes).unwrap().document().doc_info.char_shapes.len();
    let changed = product.apply(&before, vec![set(2, 4, -6350, 800), set(6, 8, -6350, 800)]).unwrap();
    let saved = product.save(&changed);
    assert_eq!(count(&saved), count(&bytes) + 1);
    let values = shapes(&saved);
    assert_eq!(values.len(), 4);
    assert_eq!(values[1], ([80; 7], [-5; 7], [100; 7], [10; 7], 1000));
    assert_eq!(values[3], values[1]);
    assert_eq!(values[2], shapes(&bytes)[1]);
    let reopened = product.open(&saved);
    let scene = product.engine.layout(&reopened, &product.ctx()).unwrap();
    let widths: Vec<_> = pieces(&reopened, &scene, 0).into_iter().flat_map(|piece| piece.0).collect();
    assert!(close(&widths[2..4], &[widths[0] * 0.76; 2]), "{widths:?}");
    let reset = product.apply(&changed, vec![set(2, 8, 0, 1000)]).unwrap();
    let saved = product.save(&reset);
    assert!(shapes(&saved).iter().all(|v| v.0 == [100; 7] && v.1 == [0; 7]));
    assert_eq!(count(&saved), count(&bytes) + 1);
    assert!(product.apply(&before, vec![set(0, 1, 63501, 1000)]).is_err());
}

#[test]
fn a_save_keeps_the_values_and_an_edit_takes_them() {
    let product = Product::new();
    let bytes = file(&[("가가가가가가", |shape| {
        (shape.ratios, shape.relative_sizes, shape.char_offsets) = ([50, 60, 70, 80, 90, 110, 120], [150, 140, 130, 120, 110, 100, 90], [-20, 10, 20, 30, 40, 50, 60]);
    })]);
    let artifact = product.open(&bytes);
    assert_eq!(product.save(&artifact), bytes, "an unedited document keeps its bytes");

    let designllm_contracts::ArtifactBody::Flow(body) = &artifact.body else { panic!("a flow document") };
    let FlowBlock::Paragraph(p) = &body.sections[0].blocks[0] else { panic!("a paragraph") };
    let range = |start, end| TextRange { paragraph_id: p.id.clone(), start, end };
    let changed = product.apply(&artifact, vec![
        Operation::ReplaceText { range: range(6, 6), text: "가".into() },
        Operation::SetTextStyleRange { range: range(3, 5), patch: StylePatch { underline: Some(true), ..StylePatch::default() } },
    ]).unwrap();
    let saved = product.save(&changed);
    let set = shapes(&bytes)[1];
    let after = shapes(&saved);
    assert!(after[0] == shapes(&bytes)[0] && after.len() > 2 && after[1..].iter().all(|shape| *shape == set), "{after:?}");

    for artifact in [&changed, &product.open(&saved)] {
        let scene = product.engine.layout(artifact, &product.ctx()).unwrap();
        let drawn = pieces(artifact, &scene, 0);
        let (letters, run) = (&drawn[0], &drawn[1..]);
        let width = letters.0[0] * 0.75;
        let widths: Vec<f64> = run.iter().flat_map(|piece| piece.0.clone()).collect();
        assert!(close(&widths, &[width; 5]), "{drawn:?}");
        assert!(run.iter().all(|piece| close(&[piece.1 - letters.1, piece.2], &[-2.0, 15.0])), "{drawn:?}");
    }
}

#[test]
fn relative_size_and_offset_use_the_base_size_once_across_edits() {
    let product = Product::new();
    let bytes = file(&[("가가나나다다라라", |shape| {
        shape.ratios = [90, 100, 110, 120, 130, 140, 150];
        shape.spacings = [-5, 1, 2, 3, 4, 5, 6];
    })]);
    let original = product.open(&bytes);
    let set = |a: &Artifact, start, patch| {
        let p = &crate::paragraph_keys_tests::flow(a).sections[0].blocks[0];
        Operation::SetTextStyleRange {
            range: TextRange { paragraph_id: designllm_flow::tree::block_id(p).into(), start, end: start + 2 }, patch,
        }
    };
    let patch = |size, offset| StylePatch { char_rel_size_percent: Some(size), char_offset_percent: Some(offset), ..Default::default() };
    let changed = product.apply(&original, vec![set(&original, 2, patch(50, -20)), set(&original, 6, patch(50, -20))]).unwrap();
    let saved = product.save(&changed);
    let count = |bytes: &[u8]| crate::edit::open_core(bytes).unwrap().document().doc_info.char_shapes.len();
    assert_eq!(count(&saved), count(&bytes) + 1);
    let values = shapes(&saved);
    assert_eq!(values[1], (shapes(&bytes)[1].0, shapes(&bytes)[1].1, [50; 7], [-20; 7], 1000));
    assert_eq!(values[3], values[1]);
    let check = |a: &Artifact, size, lower| {
        let ctx = product.ctx();
        let scene = product.engine.layout(a, &ctx).unwrap();
        let drawn = pieces(a, &scene, 0);
        assert!(close(&[drawn[1].2, drawn[1].1 - drawn[0].1], &[size, lower]), "{drawn:?}");
        ctx.renderer.encode(&scene, "png", &Default::default(), ctx.assets).unwrap().bytes
    };
    let mut current = product.open(&saved);
    let png = check(&current, 5.0, -2.0);
    assert!(check(&changed, 5.0, -2.0) == png);
    let mut legacy = current.clone();
    let designllm_contracts::ArtifactBody::Flow(body) = &mut legacy.body else { panic!() };
    let FlowBlock::Paragraph(p) = &mut body.sections[0].blocks[0] else { panic!() };
    for run in &mut p.runs {
        if run.style.char_rel_size_percent.take() == Some(50) { run.style.font_size /= 2; }
        run.style.char_offset_percent = None;
    }
    assert!(check(&legacy, 5.0, -2.0) == png);
    for (edit, base, size, lower) in [
        (patch(150, 30), 1000, 15.0, 3.0),
        (StylePatch { font_size: Some(152400), ..Default::default() }, 1200, 18.0, 3.6),
        (patch(100, 0), 1200, 12.0, 0.0),
    ] {
        let next = product.apply(&current, vec![set(&current, 2, edit)]).unwrap();
        let saved = product.save(&next);
        assert_eq!(shapes(&saved)[1].4, base);
        current = product.open(&saved);
        assert!(check(&next, size, lower) == check(&current, size, lower));
    }
    let reset = shapes(&product.save(&current))[1];
    assert_eq!((reset.2, reset.3), ([100; 7], [0; 7]));
    for edit in [patch(9, 0), patch(251, 0), patch(100, -101), patch(100, 101)] {
        assert!(product.apply(&original, vec![set(&original, 2, edit)]).is_err());
    }
}
