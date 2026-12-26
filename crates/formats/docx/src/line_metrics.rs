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

fn han(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFF)
}

impl WordLines<'_> {
    /// Word 16, word-autospace-model.md (334). The Han advance stays at a line break. Only the gap drops out.
    fn space_characters(&self, text: &str, style: &Style, balanced: bool, spacing: i64, shaped: &mut ShapedText) -> DltResult<()> {
        use unicode_segmentation::UnicodeSegmentation;
        // Korean Word uses the Hangul pitch even when the Han glyph itself is one em.
        // Yu Gothic uses the double-byte pitch for kana too in Korean Word (word-balance-model.md §8).
        let double_kana = balanced && shaped.fonts_used.iter().any(|f| designllm_render::face_matches_family(f, "Yu Gothic"));
        let full = if double_kana || text.chars().any(han) {
            self.0.shape_text("가", &Style { letter_spacing: Some(0), ..style.clone() })?.size.width
        } else {
            0
        };
        let han_width = full + if balanced { 2 * spacing } else { spacing };
        let extra = designllm_render::mul_div_round(spacing, 1, if balanced { 2 } else { 4 });
        let mut shift = vec![0; shaped.caret_x.len()];
        for (i, (rect, g)) in shaped.grapheme_rects.iter_mut().zip(text.graphemes(true)).enumerate() {
            let gap = shaped.east_asian_spacing.get_mut(i).filter(|gap| **gap != 0);
            let delta = if g.starts_with(han) || double_kana && g.starts_with(|c| matches!(c, '\u{3041}'..='\u{30fa}')) {
                let after = gap.map_or(0, |gap| {
                    *gap = designllm_render::mul_div_round(han_width, 1, 4);
                    *gap
                });
                han_width + after - rect.width
            } else if let Some(gap) = gap {
                *gap += extra;
                extra
            } else {
                0
            };
            rect.x += shift[i];
            rect.width += delta;
            shift[i + 1] = shift[i] + delta;
            shaped.caret_x[i + 1] += shift[i + 1];
        }
        for i in 0..shaped.glyphs.len() {
            let glyph = &shaped.glyphs[i];
            let (start, end) = (glyph.grapheme_start as usize, glyph.grapheme_end as usize);
            if shaped.glyphs.get(i + 1).is_none_or(|next| next.grapheme_start != glyph.grapheme_start) {
                shaped.glyphs[i].advance_x += shift[end] - shift[start];
            }
            shaped.glyphs[i].position.x += shift[start];
        }
        shaped.size.width += shift.last().copied().unwrap_or_default();
        Ok(())
    }
}

impl RenderProvider for WordLines<'_> {
    fn shape_text(&self, text: &str, style: &Style) -> DltResult<ShapedText> {
        // An unused ASCII face must not enlarge a Korean label. Hangul's private-use symbols use eastAsia too.
        let east = style.east_asia_family.as_ref().filter(|f| {
            **f != style.font_family && !text.is_empty() && text.chars().all(|c| matches!(c, '가'..='힣' | '\u{f0000}'..='\u{ffffd}' | '\u{100000}'..='\u{10fffd}'))
        });
        // Word applies w:w to the face advance before adding w:spacing. The renderer scales both.
        let scale = style.char_scale_x_milli.filter(|&s| s != 1000 && s > 0);
        let adjusted;
        let style = if east.is_some() || scale.is_some() {
            let mut s = style.clone();
            if let Some(face) = east { s.font_family.clone_from(face); }
            if let Some(scale) = scale {
                let spacing = style.letter_spacing.or_else(|| style.shaping.map(|s| s.spacing)).unwrap_or(0);
                s.letter_spacing = Some(designllm_render::mul_div_round(spacing, 1000, i64::from(scale)));
            }
            adjusted = s;
            &adjusted
        } else { style };
        let mut shaped = self.0.shape_text(text, style)?;
        // Word uses the substitute's metrics when only leaders use hAnsi. Hangul in the same run keeps its own slot (335).
        if text.contains('․')
            && (style.font_family == "맑은 고딕" || style.font_family.eq_ignore_ascii_case("Malgun Gothic"))
            && text.chars().all(|c| c == '․' || style.east_asia_family.is_some() && crate::styles::east_asian_char(c))
            && !shaped.fonts_used.iter().any(|f| designllm_render::face_matches_family(f, "Malgun Gothic"))
        {
            let substitute = self.0.shape_text(text, &Style { font_family: "MS Gothic".into(), ..style.clone() })?;
            if substitute.fonts_used.iter().any(|f| designllm_render::face_matches_family(f, "MS Gothic")) {
                shaped = substitute;
            }
        }
        if let Some(shaping) = style.shaping {
            let spacing = style.letter_spacing.unwrap_or(shaping.spacing);
            if (spacing != 0 && !shaped.east_asian_spacing.is_empty())
                || text.chars().any(|c| han(c) || spacing != 0 && shaping.balanced_spaces && matches!(c, '\u{3041}'..='\u{30fa}'))
            {
                self.space_characters(text, style, shaping.balanced_spaces, spacing, &mut shaped)?;
            }
            // shortcut: measured bold Korean advances at 8–18 pt, extend with per-face data for other families.
            if style.bold && shaping.balanced_spaces && !shaped.fonts_used.is_empty()
                && shaped.fonts_used.iter().all(|f| matches!(f.postscript_name.as_str(), "HCRBatang-Bold" | "Batang"))
            {
                designllm_render::scale_advances(&mut shaped, |_| 982);
            }
        }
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

    #[test]
    fn word_16_auto_space_with_character_spacing() {
        let renderer = Renderer::new(&fonts()).unwrap();
        let word = WordLines(&renderer);
        for (font, on, off) in [
            ("Malgun Gothic", [10.08, 11.28, 12.48, 13.68, 15.00], [11.28, 11.88, 12.48, 13.08, 13.68]),
            ("Batang", [10.08, 11.28, 12.48, 13.68, 15.00], [11.28, 11.88, 12.48, 13.08, 13.68]),
            ("HCR Batang", [9.72, 10.92, 12.12, 13.32, 14.64], [10.92, 11.52, 12.12, 12.72, 13.32]),
            ("Noto Sans KR", [9.00, 10.32, 11.40, 12.60, 13.92], [10.20, 10.80, 11.40, 12.00, 12.72]),
        ] {
            for (balanced_spaces, expected) in [(true, on), (false, off)] {
                for (twips, x) in [-20, -9, 0, 9, 20].into_iter().zip(expected) {
                    let shaping = TextShaping { balanced_spaces, ..crate::props::text_shaping(None, None, Some(twips * 635)) };
                    let style = Style { font_family: font.into(), font_size: 10 * EMU_PER_PT, shaping: Some(shaping), ..Style::default() };
                    let shaped = word.shape_text("漢ab漢字", &style).unwrap();
                    if !shaped.fonts_used.iter().any(|f| designllm_render::face_matches_family(f, font)) { continue; }
                    let pt = |x: i64| x as f64 / EMU_PER_PT as f64;
                    assert!((pt(shaped.caret_x[1]) - x).abs() < 0.2, "{font} {twips} {balanced_spaces}: {} vs {x}", pt(shaped.caret_x[1]));
                    if font == "Malgun Gothic" && twips % 20 == 0 {
                        let reverse = if balanced_spaces { [7.08, 8.52, 10.08] } else { [7.32, 8.52, 9.84] };
                        assert!((pt(shaped.grapheme_rects[2].width) - reverse[(twips / 20 + 1) as usize]).abs() < 0.2);
                    }
                    assert_eq!(shaped.caret_x.last(), Some(&shaped.size.width));
                    assert_eq!(shaped.glyphs[1].position.x, shaped.caret_x[1]);
                    assert_eq!(shaped.grapheme_rects[1].x, shaped.caret_x[1]);
                }
            }
        }
    }
}
