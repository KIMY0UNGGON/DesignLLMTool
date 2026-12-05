//! Word's line height for Malgun Gothic (맑은 고딕), the body font of the default Office theme in Korean.
//!
//! The font's own vertical metrics give a single line of 1.33 em. Word sets a single line of Malgun Gothic at 1.728 em.
//! Measured on Word 16 from PDF exports of plain single-spaced paragraphs: the line steps are 15.6, 17.3, 20.76 and
//! 27.6 pt at 9, 10, 12 and 16 pt, and the first baseline sits 1.29 em below the top of the line. So the extra 0.40 em
//! is split evenly above and below the glyphs, which is the line height the renderer draws with
//! (`Style::line_height_milli`). Only DOCX layout uses this; the other formats keep the font's own metrics.
use designllm_contracts::*;

/// Line height of Word's single line for Malgun Gothic, in thousandths of the font size.
const MALGUN_LINE_MILLI: u32 = 1728;

/// Whether `family` names Malgun Gothic, by its Latin or Korean name.
fn is_malgun(family: &str) -> bool {
    let family = family.trim();
    family.eq_ignore_ascii_case("Malgun Gothic") || family == "맑은 고딕"
}

/// The renderer as Word lays out DOCX text: a run in Malgun Gothic takes Word's line height, any other run the renderer's own.
pub(crate) struct WordLines<'a>(pub &'a dyn RenderProvider);

/// Whether `text` holds Hangul, which a Malgun Gothic eastAsia face draws (Word then takes that face's line height).
fn has_hangul(text: &str) -> bool {
    text.chars().any(|c| matches!(c as u32, 0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7FF))
}

impl RenderProvider for WordLines<'_> {
    fn shape_text(&self, text: &str, style: &Style) -> DltResult<ShapedText> {
        // A line is Malgun-high when its own face is Malgun, or when it holds Hangul in a Malgun East Asian face.
        let malgun_line = is_malgun(&style.font_family) || (style.east_asia_family.as_deref().is_some_and(is_malgun) && has_hangul(text));
        if style.line_height_milli.is_none() && malgun_line {
            let mut word = style.clone();
            word.line_height_milli = Some(MALGUN_LINE_MILLI);
            return self.0.shape_text(text, &word);
        }
        self.0.shape_text(text, style)
    }

    fn encode(&self, scene: &RenderScene, format: &str, profile: &RenderProfile, assets: &dyn AssetStore) -> DltResult<EncodedOutput> {
        self.0.encode(scene, format, profile, assets)
    }

    fn encode_region(&self, scene: &RenderScene, format: &str, profile: &RenderProfile, region: Option<Rect>, assets: &dyn AssetStore) -> DltResult<EncodedOutput> {
        self.0.encode_region(scene, format, profile, region, assets)
    }

    fn raster_region(&self, scene: &RenderScene, profile: &RenderProfile, region: Option<Rect>, assets: &dyn AssetStore) -> DltResult<RasterPixels> {
        self.0.raster_region(scene, profile, region, assets)
    }

    fn font_catalog_fingerprint(&self) -> String {
        self.0.font_catalog_fingerprint()
    }

    fn available_fonts(&self) -> Vec<String> {
        self.0.available_fonts()
    }

    fn hit_test(&self, page: &RenderPage, point: Point) -> DltResult<Option<HitTestResult>> {
        self.0.hit_test(page, point)
    }

    fn caret_rect(&self, page: &RenderPage, position: &TextPosition) -> DltResult<Rect> {
        self.0.caret_rect(page, position)
    }

    fn selection_rects(&self, page: &RenderPage, range: &TextRange) -> DltResult<Vec<Rect>> {
        self.0.selection_rects(page, range)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use designllm_contracts::EMU_PER_PT;
    use designllm_render::{mul_div_round, Renderer};
    use std::path::PathBuf;

    fn renderer() -> Renderer {
        Renderer::bundled_only(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts")).unwrap()
    }

    #[test]
    fn malgun_gothic_lines_take_word_height_and_other_fonts_keep_their_metrics() {
        let renderer = renderer();
        let size = 10 * EMU_PER_PT;
        let malgun = Style { font_family: "맑은 고딕".into(), font_size: size, ..Style::default() };
        let shaped = WordLines(&renderer).shape_text("Line", &malgun).unwrap();
        assert_eq!(shaped.size.height, mul_div_round(size, 1728, 1000), "1.728 em, as Word lays out the line");
        assert_eq!(shaped.ascent + shaped.descent + shaped.line_gap, shaped.size.height);
        let latin = Style { font_family: "Malgun Gothic".into(), font_size: size, ..Style::default() };
        assert_eq!(WordLines(&renderer).shape_text("Line", &latin).unwrap().size.height, shaped.size.height);

        let calibri = Style { font_family: "Calibri".into(), font_size: size, ..Style::default() };
        assert_eq!(
            WordLines(&renderer).shape_text("Line", &calibri).unwrap().size.height,
            renderer.shape_text("Line", &calibri).unwrap().size.height,
            "a font other than Malgun Gothic keeps the renderer's line"
        );

        // Calibri with a Malgun East Asian face: a line holding Hangul takes Word's height, a Latin-only line keeps Calibri's.
        let mixed = Style { font_family: "Calibri".into(), east_asia_family: Some("Malgun Gothic".into()), font_size: size, ..Style::default() };
        assert_eq!(WordLines(&renderer).shape_text("가나 Line", &mixed).unwrap().size.height, shaped.size.height);
        assert_eq!(
            WordLines(&renderer).shape_text("Line", &mixed).unwrap().size.height,
            renderer.shape_text("Line", &calibri).unwrap().size.height,
            "a Latin-only line keeps the renderer's line"
        );
    }
}
