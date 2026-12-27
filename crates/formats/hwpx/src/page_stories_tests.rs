//! Replay of the page story matrix (docs/office/hangul-page-stories-model.md): where Hancom Hangul draws headers, footers, page
//! numbers, footnotes and endnotes, measured by `tests/hangul-oracle/page_stories.py` from the PDF Hangul saves.
//!
//! `page_stories_replay` (ignored) needs the inputs (`page_stories.py inputs DIR`) in `DLT_STORY_INPUTS` and Hangul's own fonts
//! (`DLT_HANGUL_SYSTEM_FONTS=1`). It compares every drawn text line (text, left edge, baseline) and rule of every page. The other tests
//! replay the inputs in `tests/fixtures/page_stories` with the repository's fonts, whose widths differ, and compare text and baselines.
use std::path::Path;

use designllm_contracts::{ArtifactKind, EngineAdapter, OpenInput, Primitive, RenderPage, RenderScene};
use serde_json::Value;

use crate::hangul_axes::Product;
use crate::HwpxEngine;

const MATRIX: &str = include_str!("../../../../docs/office/hangul-page-stories-model.jsonl");

/// A drawn text line: left edge, baseline (pt), its text without spaces.
pub(crate) type Line = (f64, f64, String);

pub(crate) fn pt(emu: i64) -> f64 {
    emu as f64 / 12700.0
}

/// The text lines of a page as the oracle reads them: one for each baseline, cut where a gap is wider than two em.
pub(crate) fn drawn_lines(page: &RenderPage) -> Vec<Line> {
    type Piece = (f64, f64, f64, f64, String);
    let mut pieces: Vec<Piece> = page
        .primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::Text { origin, text, style, shaped, .. } if !text.trim().is_empty() => {
                Some((pt(origin.y), pt(origin.x), pt(origin.x + shaped.size.width), pt(style.font_size), text.clone()))
            }
            _ => None,
        })
        .collect();
    pieces.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut rows: Vec<Vec<Piece>> = Vec::new();
    for piece in pieces {
        match rows.last_mut() {
            Some(row) if (row[0].0 - piece.0).abs() < 0.3 => row.push(piece),
            _ => rows.push(vec![piece]),
        }
    }
    let mut lines: Vec<Line> = Vec::new();
    for mut row in rows {
        row.sort_by(|a, b| a.1.total_cmp(&b.1));
        let mut right = f64::NEG_INFINITY;
        for (y, x, end, size, text) in row {
            if x - right > 2.0 * size {
                lines.push((x, y, String::new()));
            }
            lines.last_mut().unwrap().2.push_str(&text);
            right = end;
        }
    }
    lines.iter_mut().for_each(|line| line.2 = short(&line.2));
    // A header of many lines runs off the page; the PDF has no text there.
    lines.retain(|line| line.1 < pt(page.size.height) + 10.0);
    lines
}

/// The oracle keeps the first 16 and the last 8 characters of a long line; spaces are left out (their place at a line end differs).
fn short(text: &str) -> String {
    let text: Vec<char> = text.trim().chars().collect();
    let kept: String = if text.len() > 40 { text[..16].iter().collect() } else { text.iter().collect() };
    kept.split('~').next().unwrap().chars().filter(|c| !c.is_whitespace()).collect()
}

fn drawn_rules(page: &RenderPage) -> Vec<(f64, f64, f64)> {
    page.primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::Line { from, to, .. } if from.y == to.y => Some((pt(from.x.min(to.x)), pt(from.y), pt(from.x.max(to.x)))),
            _ => None,
        })
        .collect()
}

/// The differences between a scene and Hangul's record of the case; `across` and `tolerance` (down) in pt.
fn differences(scene: &RenderScene, record: &Value, across: f64, tolerance: f64) -> Vec<String> {
    let mut out = Vec::new();
    let pages = record["pages"].as_array().unwrap();
    if scene.pages.len() != pages.len() {
        out.push(format!("pages {} (Hangul {})", scene.pages.len(), pages.len()));
    }
    for (index, (page, expected)) in scene.pages.iter().zip(pages).enumerate() {
        let mut drawn = drawn_lines(page);
        let mut texts: Vec<(f64, f64, String)> = expected["texts"].as_array().unwrap().iter().map(|t| (t[0].as_f64().unwrap(), t[1].as_f64().unwrap(), short(t[3].as_str().unwrap()))).collect();
        // The spaces of a justified line can be wide enough to look like a gap between two texts.
        if record["id"].as_str().unwrap().starts_with("wrap/") {
            texts.dedup_by(|next, line| {
                let same = next.1 == line.1;
                if same {
                    line.2.push_str(&next.2);
                }
                same
            });
        }
        for (x, y, text) in texts {
            let near = drawn.iter().position(|d| d.2 == text && (d.0 - x).abs() <= across && (d.1 - y).abs() <= tolerance);
            match near {
                Some(at) => {
                    drawn.remove(at);
                }
                None => {
                    let other = drawn.iter().filter(|d| d.2 == text).min_by(|a, b| (a.1 - y).abs().total_cmp(&(b.1 - y).abs()));
                    out.push(match other {
                        Some(d) => format!("p{} {text:?} at {:.2},{:.2} (Hangul {x:.2},{y:.2})", index + 1, d.0, d.1),
                        None => format!("p{} missing {text:?} (Hangul {x:.2},{y:.2})", index + 1),
                    });
                }
            }
        }
        drawn.retain(|d| !out.iter().any(|o| o.contains(&format!("p{} {:?} at", index + 1, d.2))));
        out.extend(drawn.iter().map(|d| format!("p{} extra {:?} at {:.2},{:.2}", index + 1, d.2, d.0, d.1)));
        // The horizontal rules: a note separator. A dashed one is many short pieces in Hangul's PDF.
        let rules = drawn_rules(page);
        for r in expected["rules"].as_array().unwrap() {
            let v: Vec<f64> = r.as_array().unwrap().iter().map(|n| n.as_f64().unwrap()).collect();
            if v[1] != v[3] || v[2] - v[0] < 20.0 {
                continue;
            }
            if !rules.iter().any(|d| (d.0 - v[0]).abs() <= across && (d.1 - v[1]).abs() <= tolerance && (d.2 - v[2]).abs() <= across) {
                out.push(format!("p{} rule {:.2}..{:.2} at {:.2} missing; drawn {:?}", index + 1, v[0], v[2], v[1], rules.first()));
            }
        }
    }
    out
}

fn records() -> Vec<Value> {
    MATRIX.lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str::<Value>(l).unwrap()).filter(|r| r.get("id").is_some()).collect()
}

/// Lays out `path` with the engine of its format.
fn scene_of(product: &Product, path: &Path) -> Result<RenderScene, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if path.extension().is_some_and(|e| e == "hwp") {
        use designllm_contracts::AssetStore;
        let engine = designllm_hwp::HwpEngine::default();
        let asset = product.assets.put(&bytes, "application/x-hwp").map_err(|e| e.message)?;
        let artifact = engine.open(&OpenInput { kind: ArtifactKind::Hwp, title: "Page stories".into(), asset }, &product.ctx()).map_err(|e| e.message)?;
        return engine.layout(&artifact, &product.ctx()).map_err(|e| e.message);
    }
    let artifact = product.open(&bytes).map_err(|e| e.message)?;
    HwpxEngine.layout(&artifact, &product.ctx()).map_err(|e| e.message)
}

/// The fixtures of `tests/fixtures/page_stories` whose case id starts with `prefix`, compared with Hangul's record of the case.
fn replay_fixtures(prefix: &str, count: usize, tolerance: f64) {
    let product = Product::new();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/page_stories");
    let mut replayed = 0;
    for record in records().iter().filter(|r| r["id"].as_str().unwrap().starts_with(prefix)) {
        let id = record["id"].as_str().unwrap();
        let path = dir.join(id.replace('/', "_") + ".hwpx");
        if path.exists() {
            let found = differences(&scene_of(&product, &path).unwrap(), record, f64::INFINITY, tolerance);
            assert!(found.is_empty(), "{id}: {found:#?}");
            replayed += 1;
        }
    }
    assert_eq!(replayed, count, "fixtures {prefix}");
}

#[test]
fn headers_and_footers_are_drawn_where_hangul_draws_them() {
    replay_fixtures("hf/", 9, 0.5);
}

/// The repository's fonts have another descent than Hangul's, which the number stands on: 1.2 pt.
#[test]
fn page_numbers_are_drawn_where_hangul_draws_them() {
    replay_fixtures("pn/", 7, 1.2);
}

#[test]
fn footnotes_are_drawn_where_hangul_draws_them() {
    replay_fixtures("fn/", 10, 0.5);
    replay_fixtures("x/fn/", 1, 0.5);
}

#[test]
fn endnotes_are_drawn_where_hangul_draws_them() {
    replay_fixtures("en/", 8, 0.5);
    replay_fixtures("x/en/", 1, 0.5);
}

/// Documents that Hangul saved as HWP 5 draw what it draws from the HWPX file.
#[test]
fn hwp_files_draw_the_same_stories() {
    let product = Product::new();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/page_stories");
    let mut replayed = 0;
    for record in records() {
        let id = record["id"].as_str().unwrap();
        let path = dir.join(id.replace('/', "_") + ".hwp");
        if path.exists() && !id.starts_with("para/") {
            let found = differences(&scene_of(&product, &path).unwrap(), &record, f64::INFINITY, 1.2);
            assert!(found.is_empty(), "{id}: {found:#?}");
            replayed += 1;
        }
    }
    assert_eq!(replayed, 9);
}

/// The PDF of a document whose stories are all drawn is exported without a loss to allow. `DLT_STORY_PDF` keeps the files there.
#[test]
fn stories_do_not_block_the_pdf_export() {
    use designllm_contracts::AssetStore;
    let product = Product::new();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/page_stories");
    for name in ["hf_oddeven", "hf_fields", "fn_two", "fn_numbering_page", "en_sections_section", "en_fit_42"] {
        for format in ["hwpx", "hwp"] {
            let Ok(bytes) = std::fs::read(dir.join(format!("{name}.{format}"))) else { continue };
            let hwp = designllm_hwp::HwpEngine::default();
            let (engine, artifact): (&dyn EngineAdapter, _) = if format == "hwp" {
                let asset = product.assets.put(&bytes, "application/x-hwp").unwrap();
                (&hwp, hwp.open(&OpenInput { kind: ArtifactKind::Hwp, title: name.into(), asset }, &product.ctx()).unwrap())
            } else {
                (&HwpxEngine, product.open(&bytes).unwrap())
            };
            let request = serde_json::from_value(serde_json::json!({"artifact_id": artifact.id, "expected_revision": artifact.revision, "format": "pdf", "required_editability": "none"}));
            let request = request.unwrap_or_else(|e| panic!("{e}"));
            let output = engine.export(&artifact, &request, &product.ctx()).unwrap();
            let blocking: Vec<_> = output.diagnostics.iter().filter(|d| d.blocking).collect();
            assert!(blocking.is_empty() && output.bytes.starts_with(b"%PDF"), "{name}.{format}: {blocking:?}");
            if let Some(out) = std::env::var_os("DLT_STORY_PDF") {
                std::fs::write(Path::new(&out).join(format!("{name}_{format}.pdf")), &output.bytes).unwrap();
            }
        }
    }
}

/// The first line of a paragraph starts at its left margin plus the indent; a negative indent moves the other lines in instead.
#[test]
fn body_paragraphs_start_at_their_left_margin() {
    let product = Product::new();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/page_stories");
    for name in ["para_left.hwpx", "para_left.hwp"] {
        let scene = scene_of(&product, &dir.join(name)).unwrap();
        let mut starts: Vec<(i64, f64)> = drawn_lines(&scene.pages[0]).iter().map(|line| ((line.1 * 100.0) as i64, line.0 - 85.04)).collect();
        starts.sort_by_key(|line| line.0);
        // 10, -10; 20, 10; 20, 0 pt between two paragraphs without either.
        let mut found: Vec<i64> = starts.iter().map(|line| line.1.round() as i64).collect();
        found.dedup();
        assert_eq!(found, [0, 10, 20, 30, 20, 0], "{name}");
    }
}

/// The pages the endnotes add count in the scene's metadata, and the pages after them move on.
#[test]
fn endnote_pages_are_in_the_page_counts() {
    let product = Product::new();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/page_stories");
    for (id, counts) in [("en_fit_42", vec![2]), ("x_en_foot-other-section", vec![2, 1])] {
        let scene = scene_of(&product, &dir.join(format!("{id}.hwpx"))).unwrap();
        assert!(scene.pages.iter().enumerate().all(|(index, page)| page.page_index as usize == index), "{id}");
        assert_eq!(scene.metadata["total_pages"], scene.pages.len(), "{id}");
        let sections = scene.metadata["sections"].as_array().unwrap();
        let mut first = 0;
        for (section, count) in sections.iter().zip(&counts) {
            assert_eq!((section["first_page"].as_u64(), section["page_count"].as_u64()), (Some(first), Some(*count)), "{id}");
            first += count;
        }
        assert_eq!(scene.pages.len() as u64, first, "{id}");
    }
}

/// The references are drawn in the text and are not in the document: the source regions count the document's graphemes.
#[test]
fn footnote_references_leave_the_source_ranges_of_the_text() {
    let product = Product::new();
    let bytes = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/page_stories/fn_two-in-line.hwpx")).unwrap();
    let artifact = product.open(&bytes).unwrap();
    let scene = HwpxEngine.layout(&artifact, &product.ctx()).unwrap();
    let designllm_contracts::ArtifactBody::Flow(document) = &artifact.body else { panic!() };
    designllm_flow::tree::for_each_paragraph(document, |p| {
        let ranges = scene.pages.iter().flat_map(|page| &page.source_map).filter_map(|r| r.logical_range.as_ref().map(|range| (r, range))).filter(|(_, range)| range.paragraph_id == p.id);
        let mut at = 0;
        for (region, range) in ranges {
            assert!(p.runs.iter().any(|run| run.id == region.node_id), "{}", region.node_id);
            assert_eq!(range.start, at);
            assert_eq!(region.grapheme_rects.len() as u32, range.end - range.start);
            at = range.end;
        }
        assert_eq!(at, designllm_flow::grapheme_count(p));
    });
    let drawn = |text: &str| scene.pages[0].primitives.iter().any(|p| matches!(p, Primitive::Text { text: t, .. } if t == text));
    assert!(drawn("1)") && drawn("2)"));
}

/// A header or a note the layout draws whole is no loss of the PDF; one with a drawing object keeps the loss.
#[test]
fn only_undrawn_stories_are_export_losses() {
    let product = Product::new();
    let bytes = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/page_stories/hf_basic.hwpx")).unwrap();
    let losses = |bytes: &[u8]| {
        let (package, loaded) = crate::doc::load_bytes(bytes, &product.assets).unwrap();
        let read = crate::stories::read(&package, &loaded, &loaded.flow, &crate::ops::NativeLines::new()).unwrap();
        let found = crate::export::unrendered_page_content(&package, &read.drawn).unwrap();
        found.into_iter().map(|d| (d.code, d.message)).collect::<Vec<_>>()
    };
    assert_eq!(losses(&bytes), []);
    for note in ["fn_one", "en_three"] {
        let bytes = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/page_stories/{note}.hwpx"))).unwrap();
        assert_eq!(losses(&bytes), [], "{note}");
    }
    let mut package = crate::package::open(&bytes).unwrap();
    let part = "Contents/section0.xml";
    let source = String::from_utf8(package.part(part).unwrap().to_vec()).unwrap();
    let rect = r#"<hp:t>머리말 글</hp:t><hp:rect id="1"><hp:pos treatAsChar="0"/></hp:rect>"#;
    package.set_part(part, source.replacen("<hp:t>머리말 글</hp:t>", rect, 1).into_bytes()).unwrap();
    let found = losses(&package.encode().unwrap());
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, designllm_contracts::page_losses::HEADER_FOOTER_NOT_RENDERED);
    assert!(found[0].1.starts_with("1 header or footer"), "{found:?}");
}

#[test]
#[ignore = "needs the inputs of page_stories.py (DLT_STORY_INPUTS) and Hangul's fonts (DLT_HANGUL_SYSTEM_FONTS=1)"]
fn page_stories_replay() {
    let dir = std::env::var("DLT_STORY_INPUTS").expect("DLT_STORY_INPUTS");
    let only = std::env::var("DLT_STORY_CASE").unwrap_or_default();
    let hwp = std::env::var_os("DLT_STORY_HWP").is_some();
    let product = Product::new();
    let (mut same, mut different) = (0, 0);
    for record in records() {
        let id = record["id"].as_str().unwrap();
        if !id.starts_with(&only) {
            continue;
        }
        let name = id.replace('/', "_");
        let path = if hwp { Path::new(&dir).join("hwp").join(name + ".hwp") } else { Path::new(&dir).join(name + ".hwpx") };
        // Hangul's font of the page numbers is not installed in Windows: its hyphen and digits are wider than Batang's.
        let across = if id.contains("pn/") || id == "fn/with-footer" { 4.5 } else { 0.5 };
        let found = scene_of(&product, &path).map_or_else(|e| vec![e], |scene| differences(&scene, &record, across, 0.5));
        if found.is_empty() {
            same += 1;
        } else {
            different += 1;
            let shown = if only == id { usize::MAX } else { 4 };
            println!("{id}: {} | {}", found.len(), found.iter().take(shown).cloned().collect::<Vec<_>>().join(" ; "));
        }
    }
    println!("same {same}, different {different}");
}
