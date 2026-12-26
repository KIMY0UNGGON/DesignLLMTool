//! Single-line shaping with per-grapheme font fallback (rustybuzz), integer EMU output.
use crate::encode::GlyphSource;
use crate::fonts::{Candidate, FontBook};
use designllm_contracts::*;
use unicode_segmentation::UnicodeSegmentation;

/// a*b/c rounded half away from zero, exact integer arithmetic.
pub fn mul_div_round(a: i64, b: i64, c: i64) -> i64 {
    if c == 0 { return 0; }
    let n = i128::from(a) * i128::from(b);
    let c = i128::from(c);
    let q = n / c;
    let r = n % c;
    let adj = if 2 * r.abs() >= c.abs() { n.signum() * c.signum() } else { 0 };
    (q + adj) as i64
}

/// Scale the already spaced advances about each grapheme's pen. Hangul can use a different scale per language class.
pub fn scale_advances(shaped: &mut ShapedText, milli: impl Fn(usize) -> u32) {
    let count = shaped.caret_x.len().saturating_sub(1);
    if count == 0 { return; }
    let scaled = |x, k| mul_div_round(x, i64::from(milli(k)), 1000);
    let old = shaped.caret_x.clone();
    for k in 0..count {
        shaped.caret_x[k + 1] = shaped.caret_x[k] + scaled(old[k + 1] - old[k], k);
    }
    for glyph in &mut shaped.glyphs {
        let k = (glyph.grapheme_start as usize).min(count - 1);
        glyph.position.x = shaped.caret_x[k] + scaled(glyph.position.x - old[k], k);
        glyph.advance_x = scaled(glyph.advance_x, k);
    }
    for (rect, x) in shaped.grapheme_rects.iter_mut().zip(shaped.caret_x.windows(2)) {
        (rect.x, rect.width) = (x[0], x[1] - x[0]);
    }
    for (k, gap) in shaped.east_asian_spacing.iter_mut().enumerate().take(count) { *gap = scaled(*gap, k); }
    shaped.size.width += shaped.caret_x[count] - old[count];
}

/// Graphemes drawn without glyphs and with zero advance (layout handles tabs and breaks).
pub fn is_control_grapheme(g: &str) -> bool {
    g.chars().all(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

/// Hangul, kana, CJK ideographs and CJK or fullwidth punctuation: the glyphs Word draws from the East Asian font.
fn is_east_asian(g: &str) -> bool {
    g.chars().next().is_some_and(|c| {
        matches!(c as u32, 0x1100..=0x11FF | 0x3000..=0x30FF | 0x3130..=0x318F | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF)
    })
}

/// Whether a space next to grapheme `g` is balanced (`TextShaping::balanced_spaces`, docs/office/word-balance-model.md §3.1): `g` is
/// Hangul, kana (halfwidth too), Han, CJK punctuation or a fullwidth form.
pub fn balance_neighbor(g: &str) -> bool {
    is_east_asian(g)
}

/// The families Word 16 draws a grapheme in when the run's font is not installed or lacks it (`TextShaping::word_fonts`;
/// docs/office/word-font-model.md §4.2, §4.3): Batang for East Asian text, Cambria for Latin, Greek and Cyrillic text and their
/// punctuation, Leelawadee UI for Thai, Nirmala UI for Devanagari, Segoe UI Symbol then Segoe UI Emoji for the rest, Segoe UI Emoji
/// first for an emoji character (Unicode `Emoji=Yes`: Word drew ☎ in Segoe UI Emoji, ★ and ✓ in Segoe UI Symbol). Enclosed numbers
/// and letters are drawn in Cambria Math or MS Gothic (record 313, measured in runs of Times New Roman and Arial).
pub(crate) fn word_fallbacks(g: &str) -> &'static [&'static str] {
    use unicode_properties::UnicodeEmoji;
    let Some(c) = g.chars().next() else { return &[] };
    // Halfwidth katakana, which Batang lacks: MS Gothic (word-balance-model.md §6 U1).
    if matches!(c as u32, 0xFF61..=0xFF9F) {
        return &["Batang", "MS Gothic"];
    }
    if is_east_asian(g) || spacing_class(g) == SpacingClass::EastAsian {
        return &["Batang"];
    }
    if ms_gothic_enclosed(g) {
        return &["MS Gothic"];
    }
    match c as u32 {
        // ①-⑳, ⓪, ⓫-⓴, ⓿ and ❶-❿ (record 313).
        0x2460..=0x2473 | 0x24EA..=0x24F4 | 0x24FF | 0x2776..=0x277F => &["Cambria Math"],
        0x0E00..=0x0E7F => &["Leelawadee UI"],
        0x0900..=0x097F => &["Nirmala UI"],
        0x0000..=0x052F | 0x1E00..=0x1FFF | 0x2000..=0x206F | 0x20A0..=0x20CF => &["Cambria"],
        _ if c.is_emoji_char() => &["Segoe UI Emoji", "Segoe UI Symbol"],
        _ => &["Segoe UI Symbol", "Segoe UI Emoji"],
    }
}

/// ⑴-⒇, ⒈-⒛, ⒜-⒵ and ⓐ-ⓩ, which Word draws in MS Gothic, on its East Asian line, when the run's font lacks them (record 313).
fn ms_gothic_enclosed(g: &str) -> bool {
    g.chars().next().is_some_and(|c| matches!(c as u32, 0x2474..=0x24B5 | 0x24D0..=0x24E9))
}

/// Whether a font name has Hangul: Word draws all text of such a font that is not installed in Batang (word-font-model.md §4.2).
fn has_hangul(name: &str) -> bool {
    name.chars().any(|c| matches!(c as u32, 0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7A3))
}

/// A grapheme's side of the space Word puts between East Asian and Latin text (docs/office/word-autospace-model.md §4.1).
#[derive(Clone, Copy, PartialEq, Eq)]
enum SpacingClass { EastAsian, Letter, Digit, Other }

/// Hangul syllables and jamo, Han ideographs and kana are East Asian; letters of other scripts (Latin, Greek, Cyrillic …) are
/// letters and ASCII digits digits. CJK punctuation, fullwidth forms, spacing modifier letters, other punctuation and symbols take
/// no space.
/// The HWP/HWPX language class of a grapheme, the index of its percent in `TextShaping::char_spacing_percent`: 0 Hangul, 1 Latin
/// (ASCII, blanks, Latin letters, `“`), 2 Hanja, 3 Japanese (kana), 4 other, 5 symbol (CJK punctuation, general punctuation,
/// fullwidth forms, Greek, Cyrillic), 6 user. Measured in docs/office/hangul-character-shape-model.md §자간; the ranges
/// without a measured character are assumptions (4 for scripts without one).
pub fn hwp_character_class(g: &str) -> usize {
    let Some(c) = g.chars().next() else { return 1 };
    match c as u32 {
        0xFF61..=0xFF9F | 0x3040..=0x30FF | 0x31F0..=0x31FF => 3,
        0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7FF => 0,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFF => 2,
        0x20..=0x7E | 0xA0..=0x024F | 0x2018..=0x201F => 1,
        0x2000..=0x2BFF | 0x3000..=0x303F | 0xFF00..=0xFFEF | 0x0370..=0x04FF => 5,
        _ => 4,
    }
}

fn spacing_class(g: &str) -> SpacingClass {
    let Some(c) = g.chars().next() else { return SpacingClass::Other };
    match c as u32 {
        0x1100..=0x11FF | 0x3040..=0x30FF | 0x3130..=0x318F | 0x31F0..=0x31FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xA960..=0xA97F | 0xAC00..=0xD7FF
        | 0xF900..=0xFAFF | 0x20000..=0x3FFFF => SpacingClass::EastAsian,
        // Spacing modifier letters (ˇ ˉ, word-kinsoku-model.md §4.7: no space after them) are not letters to Word.
        0x3000..=0x303F | 0xFF00..=0xFFEF | 0x02B0..=0x02FF => SpacingClass::Other,
        _ if c.is_ascii_digit() => SpacingClass::Digit,
        _ if c.is_alphabetic() => SpacingClass::Letter,
        _ => SpacingClass::Other,
    }
}

/// Whether Word puts the East Asian-Latin space between graphemes of classes `left` and `right` under `shaping`.
fn spaced_pair(shaping: &TextShaping, left: SpacingClass, right: SpacingClass) -> bool {
    use SpacingClass::*;
    match (left, right) {
        (EastAsian, Letter) | (Letter, EastAsian) => shaping.east_asian_letter_spacing,
        (EastAsian, Digit) | (Digit, EastAsian) => shaping.east_asian_digit_spacing,
        _ => false,
    }
}

/// The face of chain entry `k`, loaded once (`loaded[k]` keeps it).
fn face_of(book: &FontBook, chain: &[Candidate], loaded: &mut [Option<Option<usize>>], k: usize) -> Option<usize> {
    if loaded[k].is_none() { loaded[k] = Some(book.load(chain[k])); }
    loaded[k].unwrap()
}

struct Seg { start: usize, end: usize, face: Option<usize>, graphemes: std::ops::Range<usize> }

pub(crate) fn shape(book: &FontBook, text: &str, style: &Style) -> DltResult<ShapedText> {
    let size = style.font_size;
    if size <= 0 || size > 10_000 * EMU_PER_PT {
        return Err(DltError::invalid(format!("Font size {size} EMU is outside 1..=10000 pt")));
    }
    let weight = crate::requested_font_weight(style);
    let word_fonts = style.shaping.is_some_and(|shaping| shaping.word_fonts);
    let requested = book.resolve(&style.font_family, weight, style.italic);
    // Word draws all text of a font with a Hangul name that is not installed in Batang.
    let substitute = if word_fonts && requested.is_none() && has_hangul(&style.font_family) { book.resolve("Batang", weight, style.italic) } else { None };
    let requested_or_substitute = requested.or(substitute);
    let mut chain: Vec<Candidate> = Vec::new();
    if let Some(c) = requested_or_substitute { chain.push(c); }
    for c in book.fallbacks(weight, style.italic) { if !chain.contains(&c) { chain.push(c); } }
    // Hangul and CJK glyphs of a run that names an East Asian face (DOCX `w:eastAsia`) try that face first.
    let mut east_chain: Vec<Candidate> = Vec::new();
    let east_requested = style.east_asia_family.as_deref().and_then(|f| book.resolve(f, weight, style.italic));
    if let Some(c) = east_requested { east_chain.push(c); }
    if !east_chain.is_empty() { for c in &chain { if !east_chain.contains(c) { east_chain.push(*c); } } }
    let mut loaded: Vec<Option<Option<usize>>> = vec![None; chain.len()];
    let mut loaded_east: Vec<Option<Option<usize>>> = vec![None; east_chain.len()];
    // Word's substitutes of each family list (`word_fallbacks`), loaded once.
    let mut word_faces: Vec<(&'static [&'static str], Vec<usize>)> = Vec::new();
    let mut word_faces_of = |names: &'static [&'static str]| -> Vec<usize> {
        if let Some((_, ids)) = word_faces.iter().find(|(n, _)| std::ptr::eq(*n, names)) { return ids.clone(); }
        let ids: Vec<usize> = names.iter().filter_map(|name| book.resolve(name, weight, style.italic).and_then(|c| book.load(c))).collect();
        word_faces.push((names, ids.clone()));
        ids
    };
    let primary = if word_fonts && requested_or_substitute.is_none() {
        // A font that is not installed: its Latin substitute's line (Cambria).
        word_faces_of(word_fallbacks("A")).first().copied()
    } else {
        None
    };
    let primary = primary.or_else(|| (0..chain.len()).find_map(|k| face_of(book, &chain, &mut loaded, k))).unwrap_or(book.regular);
    // The face the run names (found by its family), as against fallbacks.
    // A Word substitute for a font with a Hangul name (Batang) stands for the run's font.
    let named = if requested_or_substitute.is_some() { face_of(book, &chain, &mut loaded, 0) } else { None };

    let graphemes: Vec<(usize, &str)> = text.grapheme_indices(true).collect();
    let mut missing: Vec<String> = Vec::new();
    let mut assigned: Vec<Option<usize>> = Vec::with_capacity(graphemes.len());
    for (_, g) in &graphemes {
        if is_control_grapheme(g) { assigned.push(None); continue; }
        let east = is_east_asian(g);
        if word_fonts {
            // The run's font for the grapheme (the East Asian font for East Asian text when the run names one, even one that is not
            // installed), then Word's substitutes, then the renderer's fallbacks.
            let head = if east && style.east_asia_family.is_some() { east_requested } else { requested_or_substitute };
            let head = head.and_then(|c| book.load(c)).filter(|id| book.face(*id).covers(g));
            let found = head.or_else(|| word_faces_of(word_fallbacks(g)).into_iter().find(|id| book.face(*id).covers(g)));
            if let Some(id) = found {
                assigned.push(Some(id));
                continue;
            }
        }
        let (cands, cache) = if !east_chain.is_empty() && east { (&east_chain, &mut loaded_east) } else { (&chain, &mut loaded) };
        let mut found = None;
        for k in 0..cands.len() {
            if let Some(id) = face_of(book, cands, cache, k) {
                if book.face(id).covers(g) { found = Some(id); break; }
            }
        }
        let face = match found {
            Some(id) => id,
            None => {
                missing.push(g.to_string());
                let base = g.chars().next().unwrap_or(' ');
                (0..cands.len()).filter_map(|k| face_of(book, cands, cache, k)).find(|id| book.face(*id).has_char(base)).unwrap_or(primary)
            }
        };
        assigned.push(Some(face));
    }
    // Segments of consecutive graphemes with the same face (controls are their own segments).
    let mut segs: Vec<Seg> = Vec::new();
    for (i, (start, g)) in graphemes.iter().enumerate() {
        let end = start + g.len();
        match segs.last_mut() {
            Some(last) if last.face.is_some() && last.face == assigned[i] && last.end == *start => { last.end = end; last.graphemes.end = i + 1; }
            _ => segs.push(Seg { start: *start, end, face: assigned[i], graphemes: i..i + 1 }),
        }
    }
    let n = graphemes.len();
    let starts: Vec<usize> = graphemes.iter().map(|(s, _)| *s).collect();
    let grapheme_of = |byte: usize| -> usize { match starts.binary_search(&byte) { Ok(k) => k, Err(k) => k.saturating_sub(1) } };
    // A format's character spacing (`TextShaping::spacing`) stands in for an unset `letter_spacing`.
    let letter_spacing = style.letter_spacing.or_else(|| style.shaping.map(|shaping| shaping.spacing)).filter(|v| *v != 0);
    let spaced = letter_spacing.is_some();
    // HWP/HWPX 자간 by class (`TextShaping::char_spacing_percent`): replaces the run's `letter_spacing` in the loop below.
    let char_percents = style.shaping.and_then(|shaping| shaping.char_spacing_percent);
    const NO_LIGATURES: [rustybuzz::Feature; 2] = [
        rustybuzz::Feature { tag: rustybuzz::ttf_parser::Tag::from_bytes(b"liga"), value: 0, start: 0, end: u32::MAX },
        rustybuzz::Feature { tag: rustybuzz::ttf_parser::Tag::from_bytes(b"clig"), value: 0, start: 0, end: u32::MAX },
    ];
    // A format's own shaping (DOCX, `Style::shaping`): its ligature features on or off, OpenType kerning off; pairs of the legacy
    // `kern` table are added below when the size is kerned.
    let features: Vec<rustybuzz::Feature> = match &style.shaping {
        Some(shaping) => {
            let feature = |tag: &[u8; 4], on: bool| rustybuzz::Feature { tag: rustybuzz::ttf_parser::Tag::from_bytes(tag), value: u32::from(on), start: 0, end: u32::MAX };
            vec![
                feature(b"kern", false),
                feature(b"liga", shaping.standard_ligatures),
                feature(b"clig", shaping.standard_ligatures),
                feature(b"calt", shaping.contextual_alternates),
                feature(b"hlig", shaping.historical_ligatures),
                feature(b"dlig", shaping.discretional_ligatures),
            ]
        }
        None if spaced => NO_LIGATURES.to_vec(),
        None => Vec::new(),
    };
    let legacy_kerning = style.shaping.is_some_and(|shaping| shaping.kerns(size));
    let mut glyphs: Vec<GlyphMetric> = Vec::new();
    let mut caret = vec![0i64; n + 1];
    let mut used: Vec<usize> = Vec::new();
    let mut pen = 0i64;
    let primary_face = book.face(primary);
    let scale = |v: i64, upem: u16| mul_div_round(v, size, i64::from(upem));
    let mut ascent = scale(i64::from(primary_face.ascender), primary_face.units_per_em);
    let mut descent = scale(-i64::from(primary_face.descender), primary_face.units_per_em);
    let mut line_gap = scale(i64::from(primary_face.line_gap), primary_face.units_per_em);
    let mut win_descent = scale(i64::from(primary_face.win_descent), primary_face.units_per_em);
    let cap_height = scale(i64::from(primary_face.cap_height), primary_face.units_per_em);
    // Word's line of the faces: the part above the baseline and the depth under it of each face, the larger of each
    // (docs/office/word-ealine-model.md §4.1). Kept only when an East Asian face is among them: a face claiming an East Asian code
    // page that the run names by its family, or that draws East Asian characters (the run's East Asian face or a fallback). A
    // fallback face drawing other characters (the bundled Pretendard for a missing Latin font) keeps its own line.
    let word_sides = |face: &crate::fonts::Face, east_asian: bool| -> (i64, i64) {
        let upem = i64::from(face.units_per_em);
        if east_asian {
            // 1.3 times the Windows height, rounded up in font units; the added space split evenly above and below.
            let win = i64::from(face.win_ascent) + i64::from(face.win_descent);
            let line = (13 * win + 9) / 10;
            let height = mul_div_round(line, size, upem);
            let below = mul_div_round(2 * i64::from(face.win_descent) + line - win, size, 2 * upem);
            (height - below, below)
        } else if face.typo_metrics {
            // USE_TYPO_METRICS: the typo line and the typo depth (docs/office/word-ealine-model.md §6.1: Sitka Text, Gabriola).
            let below = scale(-i64::from(face.descender), face.units_per_em);
            (scale(i64::from(face.ascender), face.units_per_em) + scale(i64::from(face.line_gap), face.units_per_em), below)
        } else {
            // The larger of the Windows height and the font's own line, `usWinDescent` under the baseline (GDI's tmHeight +
            // tmExternalLeading; §6.1: Book Antiqua, Footlight MT Light ...).
            let own = scale(i64::from(face.ascender), face.units_per_em) + scale(-i64::from(face.descender), face.units_per_em)
                + scale(i64::from(face.line_gap), face.units_per_em);
            let below = scale(i64::from(face.win_descent), face.units_per_em);
            (own.max(scale(i64::from(face.win_ascent), face.units_per_em) + below) - below, below)
        }
    };
    let mut east_asian = primary_face.east_asian && named == Some(primary);
    let (mut word_above, mut word_below) = word_sides(&primary_face, east_asian);
    for seg in &segs {
        let Some(face_id) = seg.face else {
            for k in seg.graphemes.clone() { caret[k] = pen; }
            continue;
        };
        let face = book.face(face_id);
        if !used.contains(&face_id) { used.push(face_id); }
        let upem = face.units_per_em;
        ascent = ascent.max(scale(i64::from(face.ascender), upem));
        descent = descent.max(scale(-i64::from(face.descender), upem));
        line_gap = line_gap.max(scale(i64::from(face.line_gap), upem));
        win_descent = win_descent.max(scale(i64::from(face.win_descent), upem));
        let draws_east_asian = |k: usize| is_east_asian(graphemes[k].1) || (word_fonts && ms_gothic_enclosed(graphemes[k].1));
        let face_east_asian = face.east_asian && (named == Some(face_id) || seg.graphemes.clone().any(draws_east_asian));
        east_asian |= face_east_asian;
        let (above, below) = word_sides(&face, face_east_asian);
        word_above = word_above.max(above);
        word_below = word_below.max(below);
        let mut buffer = rustybuzz::UnicodeBuffer::new();
        buffer.push_str(&text[seg.start..seg.end]);
        buffer.set_direction(rustybuzz::Direction::LeftToRight);
        buffer.guess_segment_properties();
        // Disable optional ligatures when letter spacing is not zero.
        let out = rustybuzz::shape(&face.hb, &features, buffer);
        let mut pen_units = 0i64;
        let first = glyphs.len();
        let mut pen_xs: Vec<i64> = Vec::new();
        let infos = out.glyph_infos();
        for (index, (info, pos)) in infos.iter().zip(out.glyph_positions()).enumerate() {
            let pen_x = pen + scale(pen_units, upem);
            let cluster = seg.start + info.cluster as usize;
            let gs = grapheme_of(cluster) as u32;
            glyphs.push(GlyphMetric {
                glyph_id: info.glyph_id,
                font_key: face.key.clone(),
                position: Point { x: pen + scale(pen_units + i64::from(pos.x_offset), upem), y: -scale(i64::from(pos.y_offset), upem) },
                advance_x: 0,
                grapheme_start: gs,
                grapheme_end: gs + 1,
            });
            pen_xs.push(pen_x);
            pen_units += i64::from(pos.x_advance);
            if legacy_kerning {
                if let Some(next) = infos.get(index + 1) {
                    pen_units += legacy_kern(&face.ttf, info.glyph_id, next.glyph_id);
                }
            }
        }
        let seg_end = pen + scale(pen_units, upem);
        for k in first..glyphs.len() {
            let next = if k + 1 < glyphs.len() { pen_xs[k + 1 - first] } else { seg_end };
            glyphs[k].advance_x = next - pen_xs[k - first];
        }
        // Clusters: [cluster start grapheme, next cluster start grapheme or segment end).
        let mut cluster_starts: Vec<u32> = glyphs[first..].iter().map(|g| g.grapheme_start).collect();
        cluster_starts.sort_unstable();
        cluster_starts.dedup();
        for (ci, &gs) in cluster_starts.iter().enumerate() {
            let ge = cluster_starts.get(ci + 1).copied().unwrap_or(seg.graphemes.end as u32);
            let members: Vec<usize> = (first..glyphs.len()).filter(|&k| glyphs[k].grapheme_start == gs).collect();
            let x0 = members.iter().map(|&k| pen_xs[k - first]).min().unwrap_or(pen);
            let adv: i64 = members.iter().map(|&k| glyphs[k].advance_x).sum();
            for &k in &members { glyphs[k].grapheme_end = ge; }
            let span = i64::from(ge - gs).max(1);
            for g in gs..ge { caret[g as usize] = x0 + mul_div_round(adv, i64::from(g - gs), span); }
        }
        // Graphemes of the segment without any glyph keep the running pen.
        let covered: std::collections::BTreeSet<u32> = cluster_starts.iter().copied().collect();
        if cluster_starts.is_empty() || cluster_starts[0] as usize > seg.graphemes.start {
            let limit = cluster_starts.first().copied().unwrap_or(seg.graphemes.end as u32);
            for g in seg.graphemes.start as u32..limit { if !covered.contains(&g) { caret[g as usize] = pen; } }
        }
        pen = seg_end;
    }
    caret[n] = pen;
    // East Asian-Latin space (`TextShaping::east_asian_letter_spacing` and `east_asian_digit_spacing`): after the left grapheme of
    // each pair, half the average width of its face at the run's size; after a Latin grapheme a quarter of the size with balanced
    // single-byte widths (`TextShaping::balanced_spaces`, docs/office/word-balance-model.md §3.3).
    let balanced = style.shaping.is_some_and(|s| s.balanced_spaces);
    let mut extra = vec![0i64; n];
    if let Some(shaping) = style.shaping.filter(|s| s.east_asian_letter_spacing || s.east_asian_digit_spacing) {
        let classes: Vec<SpacingClass> = graphemes.iter().map(|(_, g)| spacing_class(g)).collect();
        for g in 0..n.saturating_sub(1) {
            if let (Some(face), true) = (assigned[g], spaced_pair(&shaping, classes[g], classes[g + 1])) {
                let face = book.face(face);
                extra[g] = if balanced && !is_east_asian(graphemes[g].1) { mul_div_round(size, 1, 4) } else { mul_div_round(i64::from(face.average_width), size, 2 * i64::from(face.units_per_em)) };
            }
        }
    }
    // v1.2 letter spacing: after every grapheme (CSS), not after tabs and line breaks. With balanced single-byte widths an East
    // Asian grapheme drawn in a double-byte face (average width half its em: Batang, Gulim, Gungsuh, MS Gothic, SimSun; not Malgun
    // Gothic, 함초롬바탕, Noto Sans KR) takes the spacing twice (docs/office/word-balance-model.md §8).
    if letter_spacing.is_some() || char_percents.is_some() || extra.iter().any(|e| *e != 0) {
        let ls = letter_spacing.unwrap_or(0);
        let double_byte = |g: usize| {
            balanced && is_east_asian(graphemes[g].1) && assigned[g].is_some_and(|face| book.face(face).double_byte)
        };
        // Each grapheme's own advance (all its glyphs, before the shift below moves them), for the class percents.
        let mut own = vec![0i64; n];
        if char_percents.is_some() {
            for glyph in glyphs.iter() { if let Some(w) = own.get_mut(glyph.grapheme_start as usize) { *w += glyph.advance_x; } }
        }
        let mut shift = vec![0i64; n + 1];
        for g in 0..n {
            let spacing = if is_control_grapheme(graphemes[g].1) { 0 }
                else if let Some(percents) = char_percents { mul_div_round(own[g], percents[hwp_character_class(graphemes[g].1)], 100) }
                else if ls != 0 && double_byte(g) { 2 * ls } else { ls };
            shift[g + 1] = shift[g] + extra[g] + spacing;
        }
        for (k, g) in caret.iter_mut().enumerate() { *g += shift[k]; }
        let count = glyphs.len();
        for i in 0..count {
            let (gs, ge) = (glyphs[i].grapheme_start as usize, glyphs[i].grapheme_end as usize);
            glyphs[i].position.x += shift[gs.min(n)];
            let last_of_cluster = i + 1 == count || glyphs[i + 1].grapheme_start != glyphs[i].grapheme_start;
            if last_of_cluster { glyphs[i].advance_x += shift[ge.min(n)] - shift[gs.min(n)]; }
        }
        pen = caret[n];
    }
    let east_asian_spacing = if extra.iter().any(|e| *e != 0) { extra } else { Vec::new() };
    let grapheme_rects: Vec<Rect> = caret.windows(2).map(|w| Rect { x: w[0], y: -ascent, width: w[1] - w[0], height: ascent + descent }).collect();
    let fonts_used: Vec<FontFaceRef> = used.iter().map(|id| book.face(*id).face_ref()).collect();
    // v1.2 line height: the line box is font size x line_height_milli / 1000, half the leading above.
    let (height, baseline, line_gap) = match style.line_height_milli {
        Some(m) => { let line = mul_div_round(style.font_size, i64::from(m), 1000); let lead = line - ascent - descent; (line, ascent + lead.div_euclid(2), lead.max(0)) }
        None => (ascent + descent + line_gap, line_gap / 2 + ascent, line_gap),
    };
    // Word's line of the faces is reported for an East Asian face; for a Word run (`TextShaping::word_fonts`) drawn in more than
    // one face, as Word takes the line of the highest face (Leelawadee UI's for Thai in Times New Roman), not the largest ascent,
    // descent and gap of different faces (docs/office/word-font-model.md §4.3); and for a Word run whose line is not its faces' own
    // (a Latin face whose Windows height is the larger, or one with USE_TYPO_METRICS whose typo depth is not its usWinDescent;
    // word-ealine-model.md §6.1).
    let word_line = east_asian || (word_fonts && (used.len() > 1 || word_above + word_below != ascent + descent + line_gap || word_below != win_descent));
    Ok(ShapedText {
        size: Size { width: pen, height },
        baseline,
        ascent,
        descent,
        line_gap,
        cap_height,
        glyphs,
        caret_x: caret,
        grapheme_rects,
        fonts_used,
        missing_glyphs: missing,
        win_descent,
        east_asian_line: if word_line { word_above + word_below } else { 0 },
        east_asian_depth: if word_line { word_below } else { 0 },
        scripts: primary_face.scripts.map(|[sup_size, sup_offset, sub_size, sub_offset]| {
            let at = |v: i16| scale(i64::from(v), primary_face.units_per_em);
            designllm_contracts::ScriptMetrics {
                superscript_size: at(sup_size),
                superscript_offset: at(sup_offset),
                subscript_size: at(sub_size),
                subscript_offset: at(sub_offset),
                win_ascent: at(primary_face.win_ascent),
                // 1/600 in is 1524 EMU; the pixels per em of the size, half up. None for an East Asian face, whose Word line is 1.3
                // times its Windows height (word-vertalign-model.md §8).
                device: if primary_face.east_asian { [0; 3] } else {
                    primary_face.gdi_metrics(u32::try_from((style.font_size * 2 + 1524).div_euclid(2 * 1524)).unwrap_or(0)).map(|px| px * 1524)
                },
            }
        }),
        east_asian_spacing,
    })
}

/// Top offset of text `content_height` high in a box `box_height` high for v1.2 `vertical_align`
/// (None and top: 0, middle: half the free space rounded down, bottom: all of it; negative when the
/// text overflows). One rule for every layout, so engines and HTML place text boxes alike.
/// Font metrics make decoration strokes identical in PNG, SVG and PDF.
pub(crate) fn text_decorations(
    glyphs: &GlyphSource<'_>,
    origin: Point,
    style: &Style,
    shaped: &ShapedText,
) -> DltResult<Vec<(Point, Point, i64)>> {
    if shaped.size.width <= 0 {
        return Ok(Vec::new());
    }
    let face = shaped.fonts_used.first().map(|font| glyphs.face(shaped, &font.key)).transpose()?;
    let scale = |metric: i16| {
        face.as_ref()
            .map(|face| mul_div_round(i64::from(metric), style.font_size, i64::from(face.units_per_em)))
    };
    let thickness = (style.font_size / 20).max(1);
    let end_x = origin.x.saturating_add(shaped.size.width);
    let mut lines = Vec::with_capacity(2);
    if style.underline == Some(true) {
        let metrics = face.as_ref().and_then(|face| face.ttf.underline_metrics());
        let (offset, width) = metrics
            .and_then(|metrics| Some((scale(metrics.position)?, scale(metrics.thickness)?.abs().max(1))))
            .unwrap_or((shaped.descent / 2, thickness));
        let y = origin.y.saturating_sub(offset);
        lines.push((Point { x: origin.x, y }, Point { x: end_x, y }, width));
    }
    if style.strikethrough == Some(true) {
        let metrics = face.as_ref().and_then(|face| face.ttf.strikeout_metrics());
        let (offset, width) = metrics
            .and_then(|metrics| Some((scale(metrics.position)?, scale(metrics.thickness)?.abs().max(1))))
            .unwrap_or((-shaped.cap_height / 2, thickness));
        let y = origin.y.saturating_sub(offset);
        lines.push((Point { x: origin.x, y }, Point { x: end_x, y }, width));
    }
    Ok(lines)
}

pub fn text_block_offset(box_height: i64, content_height: i64, align: Option<VerticalAlign>) -> i64 {
    let free = box_height - content_height;
    match align { Some(VerticalAlign::Middle) => free.div_euclid(2), Some(VerticalAlign::Bottom) => free, Some(VerticalAlign::Top) | None => 0 }
}

/// The kerning of the glyph pair (`left`, `right`) in font units from the face's legacy `kern` table (Word's kerning,
/// docs/office/word-kern-model.md §4.2): the sum over its horizontal subtables that are neither variable nor cross-stream; 0 without
/// the table.
fn legacy_kern(face: &ttf_parser::Face<'_>, left: u32, right: u32) -> i64 {
    let (Ok(left), Ok(right)) = (u16::try_from(left), u16::try_from(right)) else { return 0 };
    let Some(kern) = face.tables().kern else { return 0 };
    kern.subtables
        .into_iter()
        .filter(|table| table.horizontal && !table.variable && !table.has_cross_stream)
        .filter_map(|table| table.glyphs_kerning(ttf_parser::GlyphId(left), ttf_parser::GlyphId(right)))
        .map(i64::from)
        .sum()
}
