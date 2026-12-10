//! Shared renderer (designllm-render): font discovery and fallback, single-line shaping into
//! [`ShapedText`], SVG/PNG/PDF encoding from one display list, and pure page queries.
//!
//! - Bundled Pretendard Regular/Bold (SIL OFL 1.1, `assets/fonts`) is preferred; installed
//!   system faces are a fallback. Every shaped run records the faces actually used.
//! - Shape once: encoders draw `Primitive::Text.shaped` glyphs at the explicit baseline origin
//!   and never reshape.
//! - Formats: `png` (one page, Editability::None), `svg` (one page, editable `<text>`,
//!   Editability::Objects), `svg-outline` (one page, glyph paths, `text_outlined`,
//!   Editability::Vector), `pdf` (all pages, embedded subset fonts, Editability::Vector).
//! - Queries take page EMU; core validates snapshot ids and view transforms first.
pub mod content_icons;
mod effects;
mod encode;
mod fonts;
mod icon;
mod paint;
mod pdf;
mod query;
mod raster;
mod region;
mod shape;
mod svg;
mod transform;
pub mod v12;
mod preset;
pub use preset::preset_shape;

use designllm_contracts::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub use encode::scene_font_fingerprint;
#[doc(hidden)]
pub use encode::{line_markers, LineMarker};
pub use fonts::{face_family_names, face_matches_family, BUNDLED_BOLD, BUNDLED_FAMILY, BUNDLED_LICENSE, BUNDLED_REGULAR, SYSTEM_FALLBACKS};
pub use paint::{base64, jpeg_exif_orientation, pixel_size as image_pixel_size, ImageKind};
pub use query::{caret_rect, hit_test, selection_rects};
pub use effects::{corner_radius, dash_pattern, gradient_line, image_fit_rect, opacity, path_transform, shadow_sigma};
pub use shape::text_block_offset;
pub use icon::{rasterize_icon, IconOptions, IconRaster};
pub use region::page_region;

/// The folder of the bundled fonts (`Pretendard-Regular.ttf` and `Pretendard-Bold.ttf`): `DESIGNLLM_FONT_DIR`, then `assets/fonts`
/// next to the executable. Only debug builds also look in the source tree: a release package must carry its own fonts, and a
/// fallback there would let an incomplete package pass on a machine that has the source tree.
pub fn bundled_font_directory() -> DltResult<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(value) = std::env::var_os("DESIGNLLM_FONT_DIR") {
        candidates.push(PathBuf::from(value));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            candidates.push(parent.join("assets/fonts"));
        }
    }
    if cfg!(debug_assertions) {
        candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts"));
    }
    candidates
        .into_iter()
        .find(|path| path.join("Pretendard-Regular.ttf").is_file() && path.join("Pretendard-Bold.ttf").is_file())
        .ok_or_else(|| {
            DltError::new(ErrorCode::NotFound, "Bundled fonts are missing: assets/fonts/Pretendard-Regular.ttf and Pretendard-Bold.ttf")
        })
}
pub use shape::mul_div_round;

/// Formats accepted by [`RenderProvider::encode`].
pub const FORMATS: &[&str] = &["png", "svg", "svg-outline", "pdf"];

#[derive(Debug, Clone)]
pub struct RendererOptions {
    /// Use installed system fonts as fallback (and for explicitly requested families).
    pub system_fonts: bool,
}
impl Default for RendererOptions { fn default() -> Self { Self { system_fonts: true } } }

/// Shaping inputs: text, family, east-asia family, size, weight, italic, letter spacing, line height.
type ShapeKey = (String, String, Option<String>, i64, u16, bool, Option<i64>, Option<u32>);
const SHAPE_CACHE_LIMIT: usize = 50_000;

pub(crate) fn requested_font_weight(style: &Style) -> u16 {
    style.font_weight.unwrap_or(if style.bold { 700 } else { 400 })
}

pub(crate) fn synthetic_bold(style: &Style, face_weight: u16) -> bool {
    requested_font_weight(style) >= 600 && face_weight < 600
}

pub struct Renderer {
    book: fonts::FontBook,
    font_dir: PathBuf,
    cache: Mutex<HashMap<ShapeKey, ShapedText>>,
}

impl Renderer {
    /// Bundled Pretendard from `font_dir` plus installed system fonts as fallback.
    pub fn new(font_dir: &Path) -> DltResult<Self> { Self::with_options(font_dir, RendererOptions::default()) }

    /// Bundled fonts only: deterministic output independent of installed fonts.
    pub fn bundled_only(font_dir: &Path) -> DltResult<Self> { Self::with_options(font_dir, RendererOptions { system_fonts: false }) }

    pub fn with_options(font_dir: &Path, options: RendererOptions) -> DltResult<Self> {
        Ok(Self { book: fonts::FontBook::new(font_dir, options.system_fonts)?, font_dir: font_dir.to_path_buf(), cache: Mutex::new(HashMap::new()) })
    }

    pub fn font_dir(&self) -> &Path { &self.font_dir }

    /// [`RenderProvider::encode`] of only `region` (page EMU) of a one-page scene (P1_PLAN
    /// `RenderRequest.region`): the output covers `region` at the profile DPI. PNG draws the page
    /// moved by the region origin: with the origin on a whole pixel at that DPI it is the crop of the
    /// whole-page PNG, exact except on edge pixels of paths the region boundary cuts (tiny-skia clips
    /// them; at most 1/16 coverage). Vector formats get the region as a page ([`page_region`]).
    /// The whole scene is checked first, so a region never encodes what the page would refuse.
    /// INVALID_ARGUMENT for a multi-page scene or a region outside the page. `None` is `encode`.
    pub fn encode_region(&self, scene: &RenderScene, format: &str, profile: &RenderProfile, region: Option<Rect>, assets: &dyn AssetStore) -> DltResult<EncodedOutput> {
        self.encode_part(scene, format, profile, region, assets)
    }

    fn encode_part(&self, scene: &RenderScene, format: &str, profile: &RenderProfile, region: Option<Rect>, assets: &dyn AssetStore) -> DltResult<EncodedOutput> {
        if scene.pages.is_empty() { return Err(DltError::invalid("The scene has no pages to encode")); }
        let format = format.trim().to_ascii_lowercase();
        if format == "pdf" && region.is_some() && !scene.links.is_empty() {
            return Err(DltError::unsupported("PDF region export with RenderScene.links is not supported until annotation clipping is implemented"));
        }
        v12::refuse_scene(scene)?;
        let part;
        let scene = match region {
            None => scene,
            Some(r) => {
                if scene.pages.len() != 1 { return Err(DltError::invalid(format!("a render region needs a one-page scene; the scene has {} pages", scene.pages.len()))); }
                region::check(&scene.pages[0], r)?;
                if format == "png" { scene } else {
                    part = RenderScene { pages: vec![region::page_region(&scene.pages[0], r)?], font_fingerprint: scene.font_fingerprint.clone(), diagnostics: scene.diagnostics.clone(), metadata: scene.metadata.clone(), links: vec![] };
                    &part
                }
            }
        };
        let single = |name: &str| -> DltResult<&RenderPage> {
            if scene.pages.len() != 1 {
                return Err(DltError::invalid(format!("{name} output holds exactly one page; the scene has {} pages (select one page or use pdf)", scene.pages.len())));
            }
            Ok(&scene.pages[0])
        };
        let glyphs = encode::GlyphSource::new(&self.book);
        let mut diags = scene_diags(scene);
        let (bytes, mime, editability) = match format.as_str() {
            "png" => (raster::encode_png(&glyphs, single("PNG")?, profile, region, assets, &mut diags)?, "image/png", Editability::None),
            "svg" => (svg::encode_svg(&glyphs, single("SVG")?, assets, false, &mut diags)?.into_bytes(), "image/svg+xml", Editability::Objects),
            "svg-outline" | "svg_outline" | "svg-outlines" => (svg::encode_svg(&glyphs, single("SVG")?, assets, true, &mut diags)?.into_bytes(), "image/svg+xml", Editability::Vector),
            "pdf" => (pdf::encode_pdf(&glyphs, scene, assets, &mut diags)?, "application/pdf", Editability::Vector),
            other => return Err(DltError::unsupported(format!("Render format '{other}' is not supported (supported: {})", FORMATS.join(", ")))),
        };
        Ok(EncodedOutput { bytes, mime: mime.into(), editability, diagnostics: diags.into_vec() })
    }

    /// The pixels `encode_region(.., "png", ..)` draws, with the same checks, before PNG encoding (premultiplied alpha).
    pub fn raster_region(&self, scene: &RenderScene, profile: &RenderProfile, region: Option<Rect>, assets: &dyn AssetStore) -> DltResult<RasterPixels> {
        if scene.pages.is_empty() { return Err(DltError::invalid("The scene has no pages to encode")); }
        v12::refuse_scene(scene)?;
        if scene.pages.len() != 1 {
            return Err(DltError::invalid(format!("PNG output holds exactly one page; the scene has {} pages (select one page or use pdf)", scene.pages.len())));
        }
        if let Some(r) = region { region::check(&scene.pages[0], r)?; }
        let glyphs = encode::GlyphSource::new(&self.book);
        let mut diags = scene_diags(scene);
        let pm = raster::raster_page(&glyphs, &scene.pages[0], profile, region, assets, &mut diags)?;
        Ok(RasterPixels { width: pm.width(), height: pm.height(), rgba_premultiplied: pm.take(), diagnostics: diags.into_vec() })
    }
}

/// The scene's diagnostics, with `missing_glyphs` added when a text has glyphs no font has.
fn scene_diags(scene: &RenderScene) -> encode::Diags {
    let mut diags = encode::Diags::new(&scene.diagnostics);
    let missing: Vec<String> = scene.pages.iter().flat_map(|p| p.primitives.iter()).filter_map(|p| match p { Primitive::Text { shaped, .. } => Some(shaped.missing_glyphs.clone()), _ => None }).flatten().collect();
    if !missing.is_empty() && !diags.has_code("missing_glyphs") {
        diags.add("missing_glyphs", format!("No available font has glyphs for {missing:?}"), None, true);
    }
    diags
}

impl RenderProvider for Renderer {
    fn shape_text(&self, text: &str, style: &Style) -> DltResult<ShapedText> {
        v12::validate_font_weight(style)?;
        let key: ShapeKey = (
            text.to_string(),
            style.font_family.clone(),
            style.east_asia_family.clone(),
            style.font_size,
            requested_font_weight(style),
            style.italic,
            style.letter_spacing,
            style.line_height_milli,
        );
        if let Some(hit) = self.cache.lock().ok().and_then(|c| c.get(&key).cloned()) { return Ok(hit); }
        let shaped = shape::shape(&self.book, text, style)?;
        if let Ok(mut cache) = self.cache.lock() {
            if cache.len() >= SHAPE_CACHE_LIMIT { cache.clear(); }
            cache.insert(key, shaped.clone());
        }
        Ok(shaped)
    }

    fn encode(&self, scene: &RenderScene, format: &str, profile: &RenderProfile, assets: &dyn AssetStore) -> DltResult<EncodedOutput> {
        self.encode_part(scene, format, profile, None, assets)
    }
    /// The inherent [`Renderer::encode_region`] (core's render.get passes `RenderRequest.region`).
    fn encode_region(&self, scene: &RenderScene, format: &str, profile: &RenderProfile, region: Option<Rect>, assets: &dyn AssetStore) -> DltResult<EncodedOutput> {
        Renderer::encode_region(self, scene, format, profile, region, assets)
    }
    fn raster_region(&self, scene: &RenderScene, profile: &RenderProfile, region: Option<Rect>, assets: &dyn AssetStore) -> DltResult<RasterPixels> {
        Renderer::raster_region(self, scene, profile, region, assets)
    }

    fn font_catalog_fingerprint(&self) -> String { self.book.catalog_fingerprint().to_string() }

    fn available_fonts(&self) -> Vec<String> { self.book.families() }

    fn hit_test(&self, page: &RenderPage, point: Point) -> DltResult<Option<HitTestResult>> { query::hit_test(page, point) }

    fn caret_rect(&self, page: &RenderPage, position: &TextPosition) -> DltResult<Rect> { query::caret_rect(page, position) }

    fn selection_rects(&self, page: &RenderPage, range: &TextRange) -> DltResult<Vec<Rect>> { query::selection_rects(page, range) }
}

/// Text primitive for one shaped line at a baseline origin (page EMU).
pub fn text_primitive(node_id: &str, origin: Point, text: &str, style: &Style, shaped: ShapedText) -> Primitive {
    let bounds = Rect { x: origin.x, y: origin.y - shaped.ascent, width: shaped.size.width, height: shaped.ascent + shaped.descent };
    Primitive::Text { node_id: node_id.to_string(), bounds, origin, text: text.to_string(), style: style.clone(), shaped }
}

/// Source region for a shaped line: logical range `[start, start + graphemes)` of
/// `paragraph_id`, absolute grapheme rects. `line` overrides the vertical extent (line box).
pub fn text_region(node_id: &str, paragraph_id: &str, start: u32, origin: Point, shaped: &ShapedText, line: Option<(i64, i64)>) -> SourceRegion {
    let (top, height) = line.unwrap_or((origin.y - shaped.ascent, shaped.ascent + shaped.descent));
    let rects: Vec<Rect> = shaped.grapheme_rects.iter().map(|r| Rect { x: origin.x + r.x, y: top, width: r.width, height }).collect();
    SourceRegion {
        node_id: node_id.to_string(),
        bounds: Rect { x: origin.x, y: top, width: shaped.size.width, height },
        logical_range: Some(TextRange { paragraph_id: paragraph_id.to_string(), start, end: start + rects.len() as u32 }),
        grapheme_rects: rects,
    }
}

/// Decode PNG, JPEG or BMP into straight RGBA8 `(width, height, pixels)`.
pub fn decode_image(bytes: &[u8]) -> DltResult<(u32, u32, Vec<u8>)> {
    let d = paint::decode(bytes)?;
    Ok((d.width, d.height, d.rgba))
}

/// Encode straight RGBA8 pixels as PNG.
pub fn png_from_rgba(width: u32, height: u32, rgba: &[u8]) -> DltResult<Vec<u8>> {
    if rgba.len() as u64 != u64::from(width) * u64::from(height) * 4 { return Err(DltError::invalid("RGBA buffer size does not match the image size")); }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, width, height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().map_err(|e| DltError::new(ErrorCode::Internal, format!("PNG header: {e}")))?;
        w.write_image_data(rgba).map_err(|e| DltError::new(ErrorCode::Internal, format!("PNG data: {e}")))?;
    }
    Ok(out)
}

#[cfg(test)]
mod turn_tests {
    use designllm_contracts::{AssetRef, AssetStore, DltError, DltResult, FillRule, NodeTransform, PathCommand, PathSpec, Primitive, Rect, RenderPage, RenderProfile, RenderScene, Shadow, Size, Style, EMU_PER_INCH};

    use crate::{decode_image, Renderer};

    struct NoAssets;
    impl AssetStore for NoAssets {
        fn put(&self, _: &[u8], _: &str) -> DltResult<AssetRef> { Err(DltError::invalid("no assets in this test")) }
        fn read(&self, _: &AssetRef) -> DltResult<Vec<u8>> { Err(DltError::invalid("no assets in this test")) }
        fn lookup(&self, _: &str) -> DltResult<AssetRef> { Err(DltError::invalid("no assets in this test")) }
    }

    /// A 4 x 4 inch page with one white 1 x 0.5 inch box at (1, 1) inch. The box casts a black shadow 0.25 inch in
    /// the +x direction of its own frame. `turn` is the node's rotation in millidegrees; `None` leaves the node unturned.
    fn scene(turn: Option<i32>) -> RenderScene {
        let inch = EMU_PER_INCH;
        let bounds = Rect { x: inch, y: inch, width: inch, height: inch / 2 };
        let style = Style { stroke_width: 0, shadows: vec![Shadow { x: inch / 4, y: 0, blur: inch / 100, spread: 0, color: "#000000".into(), direction_60000ths: None, distance_emu: None }], ..Style::default() };
        let node_transforms = turn.map(|rotation_millidegrees| NodeTransform { node_id: "n".into(), bounds, rotation_millidegrees, flip_h: false, flip_v: false }).into_iter().collect();
        let page = RenderPage {
            id: "p".into(), page_index: 0, size: Size { width: 4 * inch, height: 4 * inch },
            primitives: vec![Primitive::Shape { node_id: "n".into(), bounds, shape: "rect".into(), style }],
            source_map: vec![], node_transforms,
        };
        RenderScene { pages: vec![page], font_fingerprint: String::new(), diagnostics: vec![], metadata: Default::default(), links: vec![] }
    }

    /// The same box as `scene`, drawn as a path (a rectangle outline) instead of a rectangle shape. A preset shape is drawn
    /// this way, so its shadow must follow the same rules.
    fn path_scene(turn: Option<i32>) -> RenderScene {
        let inch = EMU_PER_INCH;
        let bounds = Rect { x: inch, y: inch, width: inch, height: inch / 2 };
        let style = Style { stroke_width: 0, shadows: vec![Shadow { x: inch / 4, y: 0, blur: inch / 100, spread: 0, color: "#000000".into(), direction_60000ths: None, distance_emu: None }], ..Style::default() };
        let path = PathSpec {
            view_box: Rect { x: 0, y: 0, width: inch, height: inch / 2 },
            fill_rule: FillRule::Nonzero,
            commands: vec![
                PathCommand::MoveTo { x: 0, y: 0 },
                PathCommand::LineTo { x: inch, y: 0 },
                PathCommand::LineTo { x: inch, y: inch / 2 },
                PathCommand::LineTo { x: 0, y: inch / 2 },
                PathCommand::Close,
            ],
        };
        let node_transforms = turn.map(|rotation_millidegrees| NodeTransform { node_id: "n".into(), bounds, rotation_millidegrees, flip_h: false, flip_v: false }).into_iter().collect();
        let page = RenderPage {
            id: "p".into(), page_index: 0, size: Size { width: 4 * inch, height: 4 * inch },
            primitives: vec![Primitive::Path { node_id: "n".into(), bounds, path, style }],
            source_map: vec![], node_transforms,
        };
        RenderScene { pages: vec![page], font_fingerprint: String::new(), diagnostics: vec![], metadata: Default::default(), links: vec![] }
    }

    /// The red channel of the PNG pixel at (x, y) inches, at 144 dpi.
    fn red_at(png: &[u8], x_in: f64, y_in: f64) -> u8 {
        let (width, _, rgba) = decode_image(png).unwrap();
        let (x, y) = ((x_in * 144.0) as u32, (y_in * 144.0) as u32);
        rgba[((y * width + x) * 4) as usize]
    }

    fn renderer() -> Renderer {
        let fonts = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
        Renderer::bundled_only(&fonts).expect("bundled fonts")
    }

    #[test]
    fn a_turned_shape_casts_its_shadow_in_its_own_frame() {
        let renderer = renderer();
        let profile = RenderProfile::default();
        // Turned a quarter turn clockwise, the shadow's +x offset points down the page: the shadow lies under the box.
        let turned = renderer.encode_region(&scene(Some(90_000)), "png", &profile, None, &NoAssets).unwrap().bytes;
        let plain = renderer.encode_region(&scene(None), "png", &profile, None, &NoAssets).unwrap().bytes;
        // Red channel at: under the turned box (the turned box spans y 0.75..1.75 in, its shadow 1.0..2.0 in), right of the
        // turned box, right of the plain box, under the plain box.
        let seen = [red_at(&turned, 1.5, 1.9), red_at(&turned, 2.1, 1.25), red_at(&plain, 2.1, 1.25), red_at(&plain, 1.5, 2.1)];
        assert!(seen[0] < 128 && seen[1] > 240 && seen[2] < 128 && seen[3] > 240, "under turned, right of turned, right of plain, under plain: {seen:?}");
    }

    #[test]
    fn a_turned_path_casts_its_shadow_in_its_own_frame() {
        let renderer = renderer();
        let profile = RenderProfile::default();
        let turned = renderer.encode_region(&path_scene(Some(90_000)), "png", &profile, None, &NoAssets).unwrap().bytes;
        let plain = renderer.encode_region(&path_scene(None), "png", &profile, None, &NoAssets).unwrap().bytes;
        let seen = [red_at(&turned, 1.5, 1.9), red_at(&turned, 2.1, 1.25), red_at(&plain, 2.1, 1.25), red_at(&plain, 1.5, 2.1)];
        assert!(seen[0] < 128 && seen[1] > 240 && seen[2] < 128 && seen[3] > 240, "under turned, right of turned, right of plain, under plain: {seen:?}");
    }

    /// The box of `scene`, its shadow moved right and down: a diagonal offset.
    fn diagonal_scene() -> RenderScene {
        let mut built = scene(None);
        let inch = EMU_PER_INCH;
        if let Primitive::Shape { style, .. } = &mut built.pages[0].primitives[0] {
            style.shadows[0].y = inch / 4;
        }
        built
    }

    #[test]
    fn a_diagonal_shadow_moves_in_both_axes() {
        let renderer = renderer();
        let profile = RenderProfile::default();
        let diagonal = renderer.encode_region(&diagonal_scene(), "png", &profile, None, &NoAssets).unwrap().bytes;
        // The box spans x 1..2 and y 1..1.5 in. Its shadow, moved 0.25 in right and down, spans x 1.25..2.25 and y 1.25..1.75 in.
        // (2.1, 1.6) is inside the shadow and outside the box; a shadow moved only to the right would be white there.
        assert!(red_at(&diagonal, 2.1, 1.6) < 128, "the shadow reaches down as well as right");
        assert!(red_at(&diagonal, 2.4, 1.6) > 240, "the shadow ends at x 2.25 in");
    }

    #[test]
    fn a_path_shadow_is_drawn_in_svg_and_pdf_not_refused() {
        let renderer = renderer();
        let profile = RenderProfile::default();
        let svg = renderer.encode_region(&path_scene(None), "svg", &profile, None, &NoAssets).expect("svg draws a path shadow").bytes;
        let text = String::from_utf8(svg).expect("svg is text");
        assert!(text.contains("translate(") && text.contains("feGaussianBlur"), "the shadow is a blurred path moved by its offset: {text}");
        let pdf = renderer.encode_region(&path_scene(None), "pdf", &profile, None, &NoAssets).expect("pdf draws a path shadow").bytes;
        assert!(pdf.starts_with(b"%PDF"), "a PDF is written");
    }

    #[test]
    fn a_pdf_shadow_is_one_colour_pixel_under_its_soft_mask() {
        let pdf = renderer().encode_region(&scene(None), "pdf", &RenderProfile::default(), None, &NoAssets).unwrap().bytes;
        let doc = lopdf::Document::load_mem(&pdf).expect("the PDF parses");
        let images: Vec<&lopdf::Dictionary> =
            doc.objects.values().filter_map(|object| object.as_stream().ok()).map(|stream| &stream.dict).filter(|dict| dict.get(b"SMask").is_ok()).collect();
        assert_eq!(images.len(), 1, "one shadow image");
        let size = |dict: &lopdf::Dictionary| (dict.get(b"Width").unwrap().as_i64().unwrap(), dict.get(b"Height").unwrap().as_i64().unwrap());
        assert_eq!(size(images[0]), (1, 1), "the colour is a single pixel");
        let mask = doc.get_object(images[0].get(b"SMask").unwrap().as_reference().unwrap()).unwrap().as_stream().unwrap();
        let (width, height) = size(&mask.dict);
        assert!(width > 100 && height > 50, "the mask keeps the shadow's raster: {width} x {height}");
    }

    #[test]
    fn a_turned_svg_node_is_drawn_in_a_transform_group() {
        let renderer = renderer();
        let profile = RenderProfile::default();
        let turned = renderer.encode_region(&scene(Some(90_000)), "svg", &profile, None, &NoAssets).unwrap().bytes;
        let turned = String::from_utf8(turned).unwrap();
        assert!(turned.contains("<g transform=\"matrix("), "{turned}");
        let plain = renderer.encode_region(&scene(None), "svg", &profile, None, &NoAssets).unwrap().bytes;
        assert!(!String::from_utf8(plain).unwrap().contains("<g transform"));
    }
}
