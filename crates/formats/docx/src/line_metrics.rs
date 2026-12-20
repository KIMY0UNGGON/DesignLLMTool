//! Word's line height for East Asian fonts (맑은 고딕, 바탕, 함초롬바탕, Noto Sans KR, SimSun …).
//!
//! Word 16 lays out a line of a font that claims a Japanese, Chinese or Korean code page 1.3 times as high as the font's OS/2
//! Windows height (`usWinAscent` + `usWinDescent`), rounded up in font units, with the added space split evenly above and below the
//! glyphs; the line is the larger of that and the other fonts' lines (docs/office/word-ealine-model.md §4.1, measured on 26 fonts at
//! 9 to 20 pt). The renderer reports that line (`ShapedText::east_asian_line`, `east_asian_depth`) when a run's own face or a face
//! drawing its East Asian characters is such a font. Malgun Gothic's 3542/2048 em (bug 188) is this rule. A multiple (1.15, 1.5,
//! double) is Word's percentage of that single line. Only DOCX layout uses this; the other formats keep the font's own metrics.
use designllm_contracts::*;

/// The renderer as Word lays out DOCX text: a run with an East Asian face takes Word's line height, any other run the renderer's own.
pub(crate) struct WordLines<'a>(pub &'a dyn RenderProvider);

impl RenderProvider for WordLines<'_> {
    fn shape_text(&self, text: &str, style: &Style) -> DltResult<ShapedText> {
        let mut shaped = self.0.shape_text(text, style)?;
        if style.line_height_milli.is_none() && shaped.east_asian_line > 0 {
            // The renderer's own line-height rule (`shape.rs`), with Word's line height instead of a per-mille value.
            let line = shaped.east_asian_line;
            let lead = line - shaped.ascent - shaped.descent;
            if lead < 0 {
                shaped.ascent = line - shaped.descent;
            }
            shaped.size.height = line;
            shaped.baseline = shaped.ascent + lead.max(0).div_euclid(2);
            shaped.line_gap = lead.max(0);
            // With Word's depth under the baseline the line takes the DOCX line rules (exact baseline at 0.8 of the line,
            // at-least extra space above, a multiple's extra space below).
            shaped.win_descent = shaped.east_asian_depth;
        }
        Ok(shaped)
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

    fn math_font(&self, style: &Style) -> Option<MathFont> {
        self.0.math_font(style)
    }

    fn ink_extent(&self, shaped: &ShapedText, style: &Style) -> Option<(i64, i64)> {
        self.0.ink_extent(shaped, style)
    }

    fn math_variant(&self, text: &str, style: &Style, min_height: i64) -> Option<ShapedText> {
        self.0.math_variant(text, style, min_height)
    }

    fn glyph_outlines(&self, shaped: &ShapedText, style: &Style) -> Option<Vec<PathCommand>> {
        self.0.glyph_outlines(shaped, style)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use designllm_contracts::EMU_PER_PT;
    use designllm_render::{mul_div_round, Renderer};
    use std::path::PathBuf;

    fn fonts() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../assets/fonts")
    }

    /// The bundled Pretendard only: it claims the Korean code pages (OS/2 `ulCodePageRange1` bits 19 and 21), 1949 + 494 units of
    /// 2048 high.
    fn renderer() -> Renderer {
        Renderer::bundled_only(&fonts()).unwrap()
    }

    /// The installed fonts and the bundled ones, when Malgun Gothic is installed.
    fn system_with_malgun() -> Option<Renderer> {
        let renderer = Renderer::new(&fonts()).ok()?;
        let style = Style { font_family: "Malgun Gothic".into(), ..Style::default() };
        let shaped = renderer.shape_text("Line", &style).ok()?;
        shaped.fonts_used.iter().any(|f| f.family == "Malgun Gothic").then_some(renderer)
    }

    #[test]
    fn east_asian_fonts_take_word_line_and_other_fonts_keep_their_metrics() {
        let renderer = renderer();
        let size = 10 * EMU_PER_PT;
        let pretendard = Style { font_family: "Pretendard".into(), font_size: size, ..Style::default() };
        let own = renderer.shape_text("Line", &pretendard).unwrap();
        let shaped = WordLines(&renderer).shape_text("Line", &pretendard).unwrap();
        // 1.3 x (1949 + 494) = 3175.9, rounded up; the 733 units added lie half above, half below the 494 under the baseline.
        assert_eq!(shaped.size.height, mul_div_round(size, 3176, 2048), "1.3 times the Windows height, as Word lays out the line");
        assert_eq!(shaped.ascent + shaped.descent + shaped.line_gap, shaped.size.height);
        assert_eq!(shaped.win_descent, mul_div_round(size, 2 * 494 + 733, 2 * 2048), "the font's depth and half the added space");
        assert_eq!(shaped.size.width, own.size.width, "the line height does not move the glyphs");
        assert_eq!(WordLines(&renderer).shape_text("", &pretendard).unwrap().size.height, shaped.size.height, "an empty line too");

        // A Latin font that is not installed falls back to Pretendard: that line keeps the renderer's metrics, unless it holds Hangul.
        let missing = Style { font_family: "Times New Roman".into(), font_size: size, ..Style::default() };
        assert_eq!(WordLines(&renderer).shape_text("Line", &missing).unwrap().size.height, own.size.height, "a fallback for Latin text");
        assert_eq!(WordLines(&renderer).shape_text("Line 가", &missing).unwrap().size.height, shaped.size.height, "a fallback for Hangul");

        // A Latin family with Pretendard as its East Asian face: a line holding Hangul takes Word's height, a Latin-only line not.
        let mixed = Style { east_asia_family: Some("Pretendard".into()), ..missing.clone() };
        assert_eq!(WordLines(&renderer).shape_text("가나 Line", &mixed).unwrap().size.height, shaped.size.height);
        assert_eq!(WordLines(&renderer).shape_text("Line", &mixed).unwrap().size.height, own.size.height);
        // A per-mille line height (not DOCX) keeps its own rule.
        let milli = Style { line_height_milli: Some(1000), ..pretendard };
        assert_eq!(WordLines(&renderer).shape_text("Line", &milli).unwrap().size.height, size);
    }

    #[test]
    fn malgun_gothic_lines_match_the_pitches_word_measured() {
        // Word 16, 40-line paragraphs of Malgun Gothic (tests/word-oracle/line_pitch_cases.py, bug 188). The single pitch
        // in pt at each size, and the pitch of 1.5 lines at 14 pt; the tolerance is 0.002 pt. 1.3 x (2229 + 495) rounds up to 3542.
        let Some(renderer) = system_with_malgun() else { return };
        let measured = [(10 * 2, 17.2944), (21, 18.1593), (22, 19.025), (24, 20.7535), (28, 24.213), (32, 27.6719)];
        for (half_points, pitch_pt) in measured {
            let size = half_points * EMU_PER_PT / 2;
            for family in ["Malgun Gothic", "맑은 고딕"] {
                let style = Style { font_family: family.into(), font_size: size, ..Style::default() };
                let height = WordLines(&renderer).shape_text("Line", &style).unwrap().size.height;
                let word = (pitch_pt * EMU_PER_PT as f64).round() as i64;
                assert!((height - word).abs() <= 2 * EMU_PER_PT / 1000, "{family} {half_points} half points: {height} EMU, Word {word} EMU");
            }
        }
        let style = Style { font_family: "Malgun Gothic".into(), font_size: 14 * EMU_PER_PT, ..Style::default() };
        let single = WordLines(&renderer).shape_text("Line", &style).unwrap().size.height;
        assert!(((single as f64 * 1.5) / EMU_PER_PT as f64 - 36.3194).abs() < 0.002, "1.5 lines at 14 pt is Word's 36.3194 pt");
    }
}
