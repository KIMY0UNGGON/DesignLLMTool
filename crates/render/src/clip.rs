//! Clipping of nodes (`RenderPage.node_clips`), shared by the PNG, PDF and SVG encoders, region rendering and hit testing.
//!
//! A node's primitives draw only inside its clip rectangle. The rectangle is page EMU in the node's layout frame, before the
//! node's turn (`node_transforms`), so it turns with the node. Several entries for one node intersect; an empty intersection
//! hides the node.
use std::collections::HashMap;

use designllm_contracts::{NodeClip, Point, Primitive, Rect, RenderPage};

/// The clip rectangle of each clipped node of one page: the intersection of the node's entries, or an empty rectangle when
/// they do not overlap.
pub(crate) struct Clips<'a> {
    by_node: HashMap<&'a str, Rect>,
}

impl<'a> Clips<'a> {
    pub(crate) fn new(page: &'a RenderPage) -> Self {
        let mut by_node: HashMap<&'a str, Rect> = HashMap::new();
        for NodeClip { node_id, rect } in &page.node_clips {
            let rect = normal(*rect);
            by_node.entry(node_id.as_str()).and_modify(|r| *r = intersect(*r, rect)).or_insert(rect);
        }
        Self { by_node }
    }

    /// The clip of `primitive`'s node, or `None` when the node is not clipped.
    pub(crate) fn of(&self, primitive: &Primitive) -> Option<Rect> { self.of_node(crate::transform::node_id(primitive)) }

    /// The clip of a node, or `None` when the node is not clipped.
    pub(crate) fn of_node(&self, node_id: &str) -> Option<Rect> { self.by_node.get(node_id).copied() }
}

/// Whether a clip shows nothing: a node clipped to it is not drawn.
pub(crate) fn hides(clip: Rect) -> bool { clip.width <= 0 || clip.height <= 0 }

/// Whether `p` lies inside `clip` (edges included); nothing lies inside an empty clip.
pub(crate) fn shows(clip: Rect, p: Point) -> bool { !hides(clip) && clip.contains(p) }

/// The overlap of two rectangles; an empty rectangle (zero width or height) when they do not overlap.
pub(crate) fn intersect(a: Rect, b: Rect) -> Rect {
    let (x0, y0) = (a.x.max(b.x), a.y.max(b.y));
    let (x1, y1) = (a.x.saturating_add(a.width).min(b.x.saturating_add(b.width)), a.y.saturating_add(a.height).min(b.y.saturating_add(b.height)));
    Rect { x: x0, y: y0, width: (x1 - x0).max(0), height: (y1 - y0).max(0) }
}

/// A rectangle with a negative size taken as empty.
fn normal(r: Rect) -> Rect { Rect { width: r.width.max(0), height: r.height.max(0), ..r } }

#[cfg(test)]
mod tests {
    use super::*;
    use designllm_contracts::Size;

    fn page(clips: &[(&str, Rect)]) -> RenderPage {
        RenderPage {
            id: "p".into(), page_index: 0, size: Size { width: 1000, height: 1000 }, primitives: vec![], source_map: vec![], node_transforms: vec![],
            node_clips: clips.iter().map(|(node_id, rect)| NodeClip { node_id: (*node_id).into(), rect: *rect }).collect(),
        }
    }

    #[test]
    fn entries_of_one_node_intersect_and_disjoint_ones_hide_it() {
        let a = Rect { x: 0, y: 0, width: 100, height: 100 };
        let b = Rect { x: 50, y: 20, width: 100, height: 30 };
        let far = Rect { x: 500, y: 500, width: 10, height: 10 };
        let built = page(&[("n", a), ("n", b), ("m", a), ("m", far), ("k", Rect { x: 0, y: 0, width: -5, height: 10 })]);
        let clips = Clips::new(&built);
        assert_eq!(clips.of_node("n"), Some(Rect { x: 50, y: 20, width: 50, height: 30 }));
        assert!(hides(clips.of_node("m").unwrap()), "disjoint entries leave nothing");
        assert!(hides(clips.of_node("k").unwrap()), "a negative size is empty");
        assert_eq!(clips.of_node("other"), None);
        assert!(!shows(clips.of_node("m").unwrap(), Point { x: 500, y: 500 }));
        assert!(shows(clips.of_node("n").unwrap(), Point { x: 60, y: 30 }));
    }
}

/// The encoders draw a clipped node only inside its clip (synthetic scenes on a 4 x 4 inch page, 144 dpi: 2 px per point).
#[cfg(test)]
mod render_tests {
    use designllm_contracts::{
        AssetRef, AssetStore, DltError, DltResult, NodeClip, NodeTransform, Point, Primitive, Rect, RenderPage, RenderProfile, RenderProvider,
        RenderScene, Size, Style, EMU_PER_INCH, EMU_PER_PT,
    };

    use crate::{png_from_rgba, Renderer};

    const PT: i64 = EMU_PER_PT;

    /// Serves one 2 x 2 red PNG for every asset.
    struct RedImage(Vec<u8>);
    impl AssetStore for RedImage {
        fn put(&self, _: &[u8], _: &str) -> DltResult<AssetRef> { Err(DltError::invalid("read only")) }
        fn read(&self, _: &AssetRef) -> DltResult<Vec<u8>> { Ok(self.0.clone()) }
        fn lookup(&self, _: &str) -> DltResult<AssetRef> { Err(DltError::invalid("read only")) }
    }

    fn assets() -> RedImage { RedImage(png_from_rgba(2, 2, &[255, 0, 0, 255].repeat(4)).unwrap()) }

    fn renderer() -> Renderer {
        let fonts = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
        Renderer::bundled_only(&fonts).expect("bundled fonts")
    }

    /// The 100 pt square at (72, 72) pt.
    fn square() -> Rect { Rect { x: 72 * PT, y: 72 * PT, width: 100 * PT, height: 100 * PT } }

    /// The top half of `square`.
    fn top_half() -> Rect { Rect { height: 50 * PT, ..square() } }

    fn black_box(node: &str, bounds: Rect) -> Primitive {
        Primitive::Shape { node_id: node.into(), bounds, shape: "rect".into(), style: Style { fill: "#000000".into(), stroke_width: 0, ..Style::default() } }
    }

    fn image(node: &str, bounds: Rect, style: Option<Style>) -> Primitive {
        Primitive::Image { node_id: node.into(), bounds, asset: AssetRef { sha256: "red".into(), mime: "image/png".into(), bytes: 0 }, fit: None, image_crop_pixel_rect: None, style }
    }

    /// One shaped line of `text`, 24 pt black Pretendard, with its baseline at `baseline` (page EMU).
    fn line(renderer: &Renderer, node: &str, text: &str, baseline: Point) -> Primitive {
        let style = Style { font_family: crate::BUNDLED_FAMILY.into(), font_size: 24 * PT, color: "#000000".into(), ..Style::default() };
        let shaped = renderer.shape_text(text, &style).unwrap();
        crate::text_primitive(node, baseline, text, &style, shaped)
    }

    fn scene(primitives: Vec<Primitive>, node_transforms: Vec<NodeTransform>, node_clips: Vec<NodeClip>) -> RenderScene {
        let page = RenderPage {
            id: "p".into(), page_index: 0, size: Size { width: 4 * EMU_PER_INCH, height: 4 * EMU_PER_INCH }, primitives, source_map: vec![],
            node_transforms, node_clips,
        };
        RenderScene { pages: vec![page], font_fingerprint: String::new(), diagnostics: vec![], metadata: Default::default(), links: vec![] }
    }

    fn clip(node: &str, rect: Rect) -> NodeClip { NodeClip { node_id: node.into(), rect } }

    /// Premultiplied RGBA pixels of the scene (or of `region` of it) and the raster width.
    fn pixels(renderer: &Renderer, scene: &RenderScene, region: Option<Rect>) -> (u32, Vec<u8>) {
        let raster = renderer.raster_region(scene, &RenderProfile::default(), region, &assets()).unwrap();
        (raster.width, raster.rgba_premultiplied)
    }

    fn at(raster: &(u32, Vec<u8>), x: u32, y: u32) -> [u8; 4] {
        let i = ((y * raster.0 + x) * 4) as usize;
        raster.1[i..i + 4].try_into().unwrap()
    }

    const WHITE: [u8; 4] = [255, 255, 255, 255];

    /// The pixels of rows `ys` and columns `xs` that are not white.
    fn painted(raster: &(u32, Vec<u8>), xs: std::ops::Range<u32>, ys: std::ops::Range<u32>) -> usize {
        ys.flat_map(|y| xs.clone().map(move |x| (x, y))).filter(|&(x, y)| at(raster, x, y) != WHITE).count()
    }

    #[test]
    fn a_clipped_box_paints_nothing_below_its_clip() {
        let renderer = renderer();
        let raster = pixels(&renderer, &scene(vec![black_box("n", square())], vec![], vec![clip("n", top_half())]), None);
        // The square spans x 144..344 and y 144..344 px; the clip ends at y = (72 + 50) pt = 244 px.
        assert_eq!(painted(&raster, 140..350, 244..350), 0, "nothing below the clip");
        assert_eq!(painted(&raster, 144..344, 144..244), 200 * 100, "the kept half is painted whole");
    }

    #[test]
    fn clipped_text_keeps_its_line_and_loses_its_descenders() {
        let renderer = renderer();
        let baseline = Point { x: 72 * PT, y: 120 * PT };
        let text = line(&renderer, "t", "gjpqy", baseline);
        let Primitive::Text { bounds, .. } = &text else { unreachable!() };
        let x_px = (bounds.x * 2 / PT) as u32..((bounds.x + bounds.width) * 2 / PT) as u32 + 2;
        // Clipped at the baseline (240 px): the descenders below it go, the letters above it stay.
        let cut = Rect { x: bounds.x - 10 * PT, y: bounds.y - 10 * PT, width: bounds.width + 20 * PT, height: baseline.y - (bounds.y - 10 * PT) };
        let clipped = pixels(&renderer, &scene(vec![text.clone()], vec![], vec![clip("t", cut)]), None);
        let plain = pixels(&renderer, &scene(vec![text], vec![], vec![]), None);
        assert!(painted(&plain, x_px.clone(), 241..260) > 0, "the unclipped descenders reach below the baseline");
        assert_eq!(painted(&clipped, 0..576, 240..576), 0, "nothing of the clipped line below the baseline");
        assert!(painted(&clipped, x_px, 200..240) > 0, "the letters above the baseline are drawn");
    }

    #[test]
    fn a_clipped_image_is_cut_by_its_clip_and_its_corner_radius() {
        let renderer = renderer();
        let red = [255, 0, 0, 255];
        // A plain picture clipped to its top half.
        let plain = pixels(&renderer, &scene(vec![image("i", square(), None)], vec![], vec![clip("i", top_half())]), None);
        assert_eq!(at(&plain, 244, 200), red);
        assert_eq!(painted(&plain, 140..350, 244..350), 0, "nothing below the clip");
        // A picture with 20 pt corners: its own clip and the node's clip intersect.
        let round = Style { corner_radius: Some(20 * PT), ..Style::default() };
        let rounded = pixels(&renderer, &scene(vec![image("i", square(), Some(round))], vec![], vec![clip("i", top_half())]), None);
        assert_eq!(at(&rounded, 145, 145), WHITE, "the rounded top-left corner is cut");
        assert_eq!(at(&rounded, 244, 200), red, "inside both clips");
        assert_eq!(at(&rounded, 146, 240), red, "the clip's lower edge is square: the corner radius only rounds the picture's corners");
        assert_eq!(painted(&rounded, 140..350, 244..350), 0, "nothing below the node's clip");
    }

    #[test]
    fn a_region_render_of_a_clipped_page_equals_the_crop_of_the_page() {
        let renderer = renderer();
        let text = line(&renderer, "t", "gjpqy", Point { x: 80 * PT, y: 124 * PT });
        let built = scene(vec![black_box("n", square()), text], vec![], vec![clip("n", top_half()), clip("t", Rect { x: 0, y: 0, width: 200 * PT, height: 124 * PT })]);
        let page = pixels(&renderer, &built, None);
        // A region across both clips' lower edges, its origin on whole pixels (100 pt = 200 px).
        let region = Rect { x: 100 * PT, y: 100 * PT, width: 100 * PT, height: 100 * PT };
        let part = pixels(&renderer, &built, Some(region));
        assert_eq!(part.0, 200);
        let mut worst = 0u8;
        for y in 0..200u32 {
            for x in 0..200u32 {
                let (a, b) = (at(&part, x, y), at(&page, x + 200, y + 200));
                worst = worst.max(a.iter().zip(b).map(|(p, q)| p.abs_diff(q)).max().unwrap());
            }
        }
        // Equal except on edge pixels the region boundary cuts (tiny-skia clips paths there; at most 1/16 coverage).
        assert!(worst <= 16, "largest channel difference {worst}");
        // The clips end at y 244 px (the box) and 248 px (the text's baseline), that is 44 and 48 px into the region.
        assert_eq!(painted(&part, 0..200, 48..200), 0, "below both clips the region is blank");
    }

    #[test]
    fn a_clip_turns_with_its_node() {
        let renderer = renderer();
        // Turned a half turn about the square's centre, the kept top half is drawn as the bottom half.
        let turn = NodeTransform { node_id: "n".into(), bounds: square(), rotation_millidegrees: 180_000, flip_h: false, flip_v: false };
        let built = scene(vec![black_box("n", square())], vec![turn], vec![clip("n", top_half())]);
        let raster = pixels(&renderer, &built, None);
        assert_eq!(painted(&raster, 144..344, 144..243), 0, "the top half is clipped away");
        assert_eq!(painted(&raster, 144..344, 245..344), 200 * 99, "the bottom half is drawn");
        let svg = String::from_utf8(renderer.encode(&built, "svg", &RenderProfile::default(), &assets()).unwrap().bytes).unwrap();
        // The clip group sits inside the turn group: the clip is in the node's layout frame.
        assert!(svg.contains("<g transform=\"matrix(") && svg.contains("\">\n<g clip-path=\"url(#dlt-clip0)\">\n<rect data-node-id=\"n\""), "{svg}");
    }

    #[test]
    fn a_pdf_clip_is_a_rectangle_path_inside_a_balanced_save_and_restore() {
        let renderer = renderer();
        let text = line(&renderer, "t", "gjpqy", Point { x: 80 * PT, y: 124 * PT });
        let turn = NodeTransform { node_id: "n".into(), bounds: square(), rotation_millidegrees: 90_000, flip_h: false, flip_v: false };
        let built = scene(vec![black_box("n", square()), text, black_box("free", Rect { x: 0, y: 0, width: PT, height: PT })], vec![turn], vec![clip("n", top_half()), clip("t", top_half())]);
        let pdf = renderer.encode(&built, "pdf", &RenderProfile::default(), &assets()).unwrap().bytes;
        let doc = lopdf::Document::load_mem(&pdf).expect("the PDF parses");
        let page = *doc.get_pages().values().next().unwrap();
        let content = String::from_utf8_lossy(&doc.get_page_content(page)).into_owned();
        let ops: Vec<&str> = content.lines().collect();
        assert_eq!(ops.iter().filter(|l| **l == "q").count(), ops.iter().filter(|l| **l == "Q").count(), "{content}");
        // `x y w h re W n` in page points: the top half of the square is x 72, y 288 - 122 = 166, 100 x 50.
        let clips: Vec<usize> = (0..ops.len().saturating_sub(2)).filter(|&i| ops[i].ends_with(" re") && ops[i + 1] == "W" && ops[i + 2] == "n").collect();
        assert_eq!(clips.len(), 2, "one clip per clipped primitive: {content}");
        assert!(clips.iter().all(|&i| ops[i] == "72 166 100 50 re" && ops[i - 1] == "q"), "{content}");
        // The turned node's clip comes after its turn.
        assert!(ops[clips[0] - 2].ends_with(" cm") && ops[clips[0] - 3] == "q", "{content}");
    }

    #[test]
    fn an_svg_clip_is_one_clip_path_per_rectangle() {
        let renderer = renderer();
        let built = scene(vec![black_box("n", square()), black_box("m", square())], vec![], vec![clip("n", top_half()), clip("m", top_half())]);
        let svg = String::from_utf8(renderer.encode(&built, "svg", &RenderProfile::default(), &assets()).unwrap().bytes).unwrap();
        let def = format!("<clipPath id=\"dlt-clip0\" clipPathUnits=\"userSpaceOnUse\"><rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"/></clipPath>", 72 * PT, 72 * PT, 100 * PT, 50 * PT);
        assert!(svg.contains(&def), "{svg}");
        assert_eq!(svg.matches("<clipPath").count(), 1, "{svg}");
        assert_eq!(svg.matches("<g clip-path=\"url(#dlt-clip0)\">").count(), 2, "{svg}");
        assert!(usvg::Tree::from_str(&svg, &usvg::Options::default()).is_ok(), "the SVG parses");
    }

    #[test]
    fn an_empty_clip_hides_its_node() {
        let renderer = renderer();
        let built = scene(vec![black_box("n", square())], vec![], vec![clip("n", top_half()), clip("n", Rect { y: 200 * PT, ..top_half() })]);
        assert_eq!(painted(&pixels(&renderer, &built, None), 0..576, 0..576), 0);
        let svg = String::from_utf8(renderer.encode(&built, "svg", &RenderProfile::default(), &assets()).unwrap().bytes).unwrap();
        assert!(!svg.contains("data-node-id=\"n\""), "{svg}");
    }

    #[test]
    fn a_page_without_clips_on_its_nodes_renders_the_same_bytes() {
        let renderer = renderer();
        let text = line(&renderer, "t", "gjpqy", Point { x: 80 * PT, y: 124 * PT });
        let round = Style { corner_radius: Some(20 * PT), ..Style::default() };
        let turn = NodeTransform { node_id: "n".into(), bounds: square(), rotation_millidegrees: 30_000, flip_h: false, flip_v: false };
        let primitives = vec![black_box("n", square()), text, image("i", Rect { x: 200 * PT, ..square() }, Some(round))];
        let plain = scene(primitives.clone(), vec![turn.clone()], vec![]);
        // Entries for a node the page does not draw clip nothing.
        let ghost = scene(primitives, vec![turn], vec![clip("ghost", top_half())]);
        // JSON without the key reads as a page without clips.
        let json = serde_json::to_value(&plain.pages[0]).unwrap();
        assert!(json.get("node_clips").is_none());
        let read = RenderScene { pages: vec![serde_json::from_value(json).unwrap()], ..plain.clone() };
        for format in ["png", "pdf", "svg", "svg-outline"] {
            let want = renderer.encode(&plain, format, &RenderProfile::default(), &assets()).unwrap().bytes;
            assert_eq!(renderer.encode(&ghost, format, &RenderProfile::default(), &assets()).unwrap().bytes, want, "{format}");
            assert_eq!(renderer.encode(&read, format, &RenderProfile::default(), &assets()).unwrap().bytes, want, "{format}");
        }
    }
}
