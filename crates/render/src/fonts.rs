//! Font discovery and resolution. Bundled Pretendard first, then installed system faces.
//!
//! Font programs are loaded once per process into a shared, intentionally leaked cache
//! (`&'static [u8]`) so parsed ttf-parser/rustybuzz faces can be kept without re-parsing.
//! Memory is bounded by the set of distinct font files actually used.
use designllm_contracts::{sha256, DltError, DltResult, ErrorCode, FontFaceRef};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

pub const BUNDLED_FAMILY: &str = "Pretendard";
pub const BUNDLED_REGULAR: &str = "Pretendard-Regular.ttf";
pub const BUNDLED_BOLD: &str = "Pretendard-Bold.ttf";
pub const BUNDLED_LICENSE: &str = "OFL-Pretendard.txt";

/// Windows fallback families tried after the requested family and Pretendard.
pub const SYSTEM_FALLBACKS: &[&str] = &[
    "Malgun Gothic", "Segoe UI", "Segoe UI Symbol", "Segoe UI Emoji", "Microsoft YaHei", "Microsoft JhengHei",
    "Yu Gothic", "SimSun", "Nirmala UI", "Leelawadee UI", "Ebrima", "Gadugi", "Javanese Text", "Myanmar Text",
    "Microsoft Himalaya", "Mongolian Baiti", "Microsoft Yi Baiti", "Segoe UI Historic", "Cambria Math", "Arial",
];

const WGHT: ttf_parser::Tag = ttf_parser::Tag::from_bytes(b"wght");

/// A named instance of a variable font (OpenType `fvar`): its subfamily name, PostScript name and axis coordinates.
struct NamedInstance { subfamily: String, postscript: Option<String>, coords: Vec<(ttf_parser::Tag, f32)> }

/// The named instances of a variable face, read from the raw `fvar` table (ttf-parser reads its axes only).
fn named_instances(ttf: &ttf_parser::Face<'_>) -> Vec<NamedInstance> {
    let Some(fvar) = ttf.raw_face().table(ttf_parser::Tag::from_bytes(b"fvar")) else { return Vec::new() };
    let u16_at = |at: usize| fvar.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let (Some(axes_offset), Some(axis_count), Some(axis_size), Some(count), Some(size)) = (u16_at(4), u16_at(8), u16_at(10), u16_at(12), u16_at(14)) else { return Vec::new() };
    let axes: Vec<ttf_parser::Tag> = ttf.variation_axes().into_iter().map(|axis| axis.tag).collect();
    let (axis_count, size) = (usize::from(axis_count), usize::from(size));
    if axes.len() != axis_count || size < 4 + 4 * axis_count {
        return Vec::new();
    }
    let english = |id: u16| {
        let names = || ttf.names().into_iter().filter(move |n| n.name_id == id && n.is_unicode());
        names().find(|n| n.language() == ttf_parser::Language::English_UnitedStates).or_else(|| names().next()).and_then(|n| n.to_string())
    };
    let start = usize::from(axes_offset) + axis_count * usize::from(axis_size);
    (0..usize::from(count))
        .filter_map(|k| {
            let at = start + k * size;
            let subfamily = english(u16_at(at)?)?;
            let coords = (0..axis_count)
                .map(|a| fvar.get(at + 4 + 4 * a..at + 8 + 4 * a).map(|b| (axes[a], i32::from_be_bytes([b[0], b[1], b[2], b[3]]) as f32 / 65536.0)))
                .collect::<Option<Vec<_>>>()?;
            let postscript = if size >= 6 + 4 * axis_count { u16_at(at + 4 + 4 * axis_count).filter(|id| *id != 0xFFFF).and_then(english) } else { None };
            Some(NamedInstance { subfamily, postscript, coords })
        })
        .collect()
}

/// Windows' font substitutes without a character set (registry `FontSubstitutes`): names a document may give for which Word draws
/// the substitute (`Times`, `Helvetica`: docs/office/word-font-model.md §4.1). Used when no installed font has the name.
const FONT_SUBSTITUTES: &[(&str, &str)] = &[
    ("Times", "Times New Roman"), ("Helvetica", "Arial"), ("Helv", "MS Sans Serif"), ("Tms Rmn", "MS Serif"),
    ("MS Shell Dlg", "Microsoft Sans Serif"), ("MS Shell Dlg 2", "Tahoma"), ("Arabic Transparent", "Arial"), ("Tahoma Armenian", "Tahoma"),
];

pub(crate) struct Face {
    pub key: String,
    pub family: String,
    pub postscript_name: String,
    pub file_sha256: String,
    pub index: u32,
    pub data: &'static [u8],
    pub ttf: ttf_parser::Face<'static>,
    pub hb: rustybuzz::Face<'static>,
    pub units_per_em: u16,
    pub ascender: i16,
    pub descender: i16,
    pub line_gap: i16,
    /// OS/2 `usWinDescent` (positive): the descent Word puts under the baseline. The hhea descender when the font has no OS/2 table.
    pub win_descent: i16,
    /// OS/2 `usWinAscent`: with `win_descent`, the height Word gives a line of an East Asian face. The hhea ascender when the font
    /// has no OS/2 table.
    pub win_ascent: i16,
    /// OS/2 `fsSelection` USE_TYPO_METRICS (bit 7): `ascender`, `descender` and `line_gap` are then the typo values, and Word lays
    /// out a Latin line by them alone, not by the Windows height (docs/office/word-ealine-model.md §6.1). Also set for Cambria
    /// Math, whose OS/2 table is version 3: the three are then the hhea values, two units of 2048 more (record 313).
    pub typo_metrics: bool,
    /// Whether the font claims an East Asian code page (OS/2 `ulCodePageRange1` bits 17 to 21: Japanese, simplified and
    /// traditional Chinese, Korean Wansung and Johab). Word lays out a line of such a face 1.3 times as high as the font's own
    /// Windows height, whatever glyphs it has (docs/office/word-ealine-model.md §4.1).
    pub east_asian: bool,
    /// OS/2 `ySuperscriptYSize`, `ySuperscriptYOffset`, `ySubscriptYSize`, `ySubscriptYOffset` (font units); `None` without an OS/2
    /// table. Word sizes and places a `w:vertAlign` run by them (docs/office/word-vertalign-model.md).
    pub scripts: Option<[i16; 4]>,
    pub cap_height: i16,
    /// The average character width in font units as Word takes it for the space between East Asian and Latin text, half of which
    /// follows a character of this face (docs/office/word-autospace-model.md §4.2): half an em for a face with Hangul, Han or kana
    /// glyphs, else the OS/2 `xAvgCharWidth` (half an em without an OS/2 table).
    pub average_width: i32,
    /// A double-byte face as Word's balanced single-byte widths take it: it has Hangul, Han or kana glyphs and its OS/2
    /// `xAvgCharWidth` is half its em (Batang, Gulim, MS Gothic, SimSun; not Malgun Gothic, 함초롬바탕, Noto Sans KR;
    /// docs/office/word-balance-model.md §8).
    pub double_byte: bool,
    pub bbox: [i16; 4],
    pub weight: u16,
    pub italic: bool,
    /// OS/2 fsType allows embedding (installable, editable or preview & print).
    pub embeddable: bool,
    pub is_cff: bool,
    pub color_glyphs: bool,
    /// Bundled OFL face shipped with the application (embeddable in exported SVG).
    pub bundled: bool,
    /// The axis coordinates of an instance of a variable font (`wght` = `400` …), empty for the font's default instance.
    pub variations: BTreeMap<String, String>,
}

impl Face {
    fn parse(data: &'static [u8], file_sha256: String, index: u32, family_hint: Option<String>) -> DltResult<Face> {
        Self::parse_instance(data, file_sha256, index, family_hint, &[], None)
    }

    /// The face at the axis coordinates `coords` of a variable font (its default instance when empty), named `postscript` when given.
    fn parse_instance(data: &'static [u8], file_sha256: String, index: u32, family_hint: Option<String>, coords: &[(ttf_parser::Tag, f32)], postscript: Option<String>) -> DltResult<Face> {
        let mut ttf = ttf_parser::Face::parse(data, index).map_err(|e| DltError::invalid(format!("Font face {index} cannot be parsed: {e}")))?;
        let mut hb = rustybuzz::Face::from_slice(data, index).ok_or_else(|| DltError::invalid("Font face cannot be used for shaping"))?;
        let mut variations = BTreeMap::new();
        for (tag, value) in coords {
            ttf.set_variation(*tag, *value).ok_or_else(|| DltError::invalid(format!("Font face {index} has no axis {tag}")))?;
            variations.insert(tag.to_string(), format!("{value}"));
        }
        if !coords.is_empty() {
            hb.set_variations(&coords.iter().map(|(tag, value)| rustybuzz::Variation { tag: *tag, value: *value }).collect::<Vec<_>>());
        }
        let name = |id: u16| -> Option<String> {
            ttf.names().into_iter().filter(|n| n.name_id == id && n.is_unicode()).find_map(|n| {
                if n.language() == ttf_parser::Language::English_UnitedStates { n.to_string() } else { None }
            }).or_else(|| ttf.names().into_iter().filter(|n| n.name_id == id && n.is_unicode()).find_map(|n| n.to_string()))
        };
        let postscript_name = postscript.or_else(|| name(ttf_parser::name_id::POST_SCRIPT_NAME)).unwrap_or_else(|| "Unknown".into());
        let family = family_hint
            .or_else(|| name(ttf_parser::name_id::TYPOGRAPHIC_FAMILY))
            .or_else(|| name(ttf_parser::name_id::FAMILY))
            .unwrap_or_else(|| postscript_name.clone());
        let mut families = vec![family.clone()];
        for n in name_table_families(&ttf) { if !families.contains(&n) { families.push(n); } }
        register_family_names(&file_sha256, index, families);
        let bb = ttf.global_bounding_box();
        let fs_type = ttf.tables().os2.map(|os2| os2.permissions());
        let tables = ttf.tables();
        // Restricted licenses forbid embedding; CFF2 (variable OpenType) is not subset here, and a subset of a variable font keeps
        // its default instance, so another instance is drawn as outlines.
        let embeddable = !matches!(fs_type, Some(Some(ttf_parser::Permissions::Restricted))) && tables.cff2.is_none() && coords.is_empty();
        let instance: Vec<String> = variations.iter().map(|(tag, value)| format!("{tag}={value}")).collect();
        let weight = coords.iter().find(|(tag, _)| *tag == WGHT).map_or_else(|| ttf.weight().to_number(), |(_, value)| value.round() as u16);
        Ok(Face {
            key: if instance.is_empty() { format!("{}-{}", &file_sha256[..16], index) } else { format!("{}-{}~{}", &file_sha256[..16], index, instance.join(",")) },
            family,
            postscript_name,
            index,
            units_per_em: ttf.units_per_em(),
            ascender: ttf.ascender(),
            descender: ttf.descender(),
            line_gap: ttf.line_gap(),
            win_descent: ttf.tables().os2.map(|os2| -os2.windows_descender()).unwrap_or(-ttf.descender()),
            win_ascent: ttf.tables().os2.map(|os2| os2.windows_ascender()).unwrap_or(ttf.ascender()),
            typo_metrics: typo_metrics_bit(&ttf),
            east_asian: east_asian_code_page(&ttf),
            scripts: ttf.tables().os2.map(|os2| {
                let (sup, sub) = (os2.superscript_metrics(), os2.subscript_metrics());
                [sup.y_size, sup.y_offset, sub.y_size, sub.y_offset]
            }),
            cap_height: ttf.capital_height().unwrap_or(ttf.ascender()),
            average_width: average_width(&ttf),
            double_byte: double_byte(&ttf),
            bbox: [bb.x_min, bb.y_min, bb.x_max, bb.y_max],
            weight,
            italic: ttf.is_italic() || ttf.is_oblique(),
            embeddable,
            is_cff: tables.cff.is_some(),
            color_glyphs: tables.colr.is_some() || tables.sbix.is_some() || tables.cbdt.is_some() || tables.svg.is_some(),
            bundled: false,
            variations,
            file_sha256,
            data,
            ttf,
            hb,
        })
    }

    pub fn face_ref(&self) -> FontFaceRef {
        FontFaceRef { key: self.key.clone(), file_sha256: self.file_sha256.clone(), face_index: self.index, postscript_name: self.postscript_name.clone(), family: self.family.clone(), variations: self.variations.clone() }
    }

    /// Every non-ignorable scalar of the grapheme has a glyph in this face.
    pub fn covers(&self, grapheme: &str) -> bool {
        grapheme.chars().filter(|c| !is_default_ignorable(*c)).all(|c| self.ttf.glyph_index(c).is_some())
    }

    pub fn has_char(&self, c: char) -> bool { self.ttf.glyph_index(c).is_some() }

    /// The ascent, descent and external leading in pixels that Windows GDI gives this face at `ppem` pixels per em
    /// (`tmAscent`, `tmDescent`, `tmExternalLeading`): the VDMX `yMax` and `-yMin` of a 1:1 ratio record for the Windows ANSI
    /// subset below 255 ppem, else `usWinAscent` and `usWinDescent` scaled and rounded; the leading is the hhea line height past
    /// the Windows height, scaled and rounded. Word 16 raises a superscript and lowers a subscript by these at 600 dpi
    /// (docs/office/word-vertalign-model.md §8).
    pub fn gdi_metrics(&self, ppem: u32) -> [i64; 3] {
        let upm = i64::from(self.units_per_em.max(1));
        let scaled = |v: i64| (v * i64::from(ppem) * 2 + upm).div_euclid(2 * upm);
        let (win_ascent, win_descent) = (i64::from(self.win_ascent), i64::from(self.win_descent));
        let hhea = self.ttf.tables().hhea;
        let hhea_height = i64::from(hhea.ascender) - i64::from(hhea.descender) + i64::from(hhea.line_gap);
        let leading = scaled((hhea_height - win_ascent - win_descent).max(0));
        let (ascent, descent) = vdmx_entry(&self.ttf, ppem).unwrap_or_else(|| (scaled(win_ascent), scaled(win_descent)));
        [ascent, descent, leading]
    }
}

/// The VDMX `yMax` and `-yMin` (pixels) GDI takes for `ppem` (below 255): the group of the first ratio record of the Windows ANSI
/// subset (`bCharSet` 1) that covers a 1:1 aspect ratio. GDI passes over the other records (Tahoma's only record is of subset 0).
fn vdmx_entry(ttf: &ttf_parser::Face<'_>, ppem: u32) -> Option<(i64, i64)> {
    if ppem >= 255 {
        return None;
    }
    let data = ttf.raw_face().table(ttf_parser::Tag::from_bytes(b"VDMX"))?;
    let u16_at = |at: usize| data.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let ratios = usize::from(u16_at(4)?);
    let record = (0..ratios).find(|&k| {
        let r = data.get(6 + 4 * k..10 + 4 * k).unwrap_or(&[0; 4]);
        let (charset, x, y_start, y_end) = (r[0], r[1], r[2], r[3]);
        charset == 1 && (x == 0 && y_start == 0 && y_end == 0 || x != 0 && y_start <= x && x <= y_end)
    })?;
    let group = usize::from(u16_at(6 + 4 * ratios + 2 * record)?);
    let recs = usize::from(u16_at(group)?);
    (0..recs).find_map(|k| {
        let at = group + 4 + 6 * k;
        (u32::from(u16_at(at)?) == ppem).then(|| Some((i64::from(u16_at(at + 2)? as i16), -i64::from(u16_at(at + 4)? as i16))))?
    })
}

/// [`Face::average_width`] of `ttf`.
fn average_width(ttf: &ttf_parser::Face<'_>) -> i32 {
    let half = i32::from(ttf.units_per_em()) / 2;
    if ['\u{AC00}', '\u{4E00}', '\u{3042}'].iter().any(|c| ttf.glyph_index(*c).is_some()) {
        return half;
    }
    // OS/2 xAvgCharWidth: the int16 after the version.
    ttf.raw_face()
        .table(ttf_parser::Tag::from_bytes(b"OS/2"))
        .and_then(|os2| os2.get(2..4))
        .map(|b| i32::from(i16::from_be_bytes([b[0], b[1]])))
        .filter(|avg| *avg > 0)
        .unwrap_or(half)
}

/// [`Face::double_byte`] of `ttf`.
fn double_byte(ttf: &ttf_parser::Face<'_>) -> bool {
    let cjk = ['\u{AC00}', '\u{4E00}', '\u{3042}'].iter().any(|c| ttf.glyph_index(*c).is_some());
    let average = ttf.raw_face().table(ttf_parser::Tag::from_bytes(b"OS/2")).and_then(|os2| os2.get(2..4)).map(|b| i32::from(i16::from_be_bytes([b[0], b[1]])));
    cjk && average.is_some_and(|avg| 2 * avg == i32::from(ttf.units_per_em()))
}

/// Whether the OS/2 `ulCodePageRange1` (OS/2 version 1 and later, at byte 78) claims code page 932, 936, 949, 950 or 1361
/// (bits 17 to 21).
fn east_asian_code_page(ttf: &ttf_parser::Face<'_>) -> bool {
    ttf.raw_face()
        .table(ttf_parser::Tag::from_bytes(b"OS/2"))
        .filter(|os2| os2.get(0..2).is_some_and(|v| u16::from_be_bytes([v[0], v[1]]) >= 1))
        .and_then(|os2| os2.get(78..82))
        .is_some_and(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) & (0x1F << 17) != 0)
}

/// Whether the OS/2 `fsSelection` (at byte 62) has bit 7, in a table of any version: Word honours it in Cambria Math's version 3
/// table, where `ttf_parser` ignores it (record 313: text and ① in Cambria Math 10 pt on a line of 11.78 pt, not the 55.80 pt of
/// its Windows height).
fn typo_metrics_bit(ttf: &ttf_parser::Face<'_>) -> bool {
    ttf.raw_face()
        .table(ttf_parser::Tag::from_bytes(b"OS/2"))
        .and_then(|os2| os2.get(62..64))
        .is_some_and(|b| u16::from_be_bytes([b[0], b[1]]) & (1 << 7) != 0)
}

/// Family names of every face parsed in this process, by (file sha256, face index). Content-derived,
/// so one registry serves every renderer.
type FamilyRegistry = RwLock<HashMap<(String, u32), Vec<String>>>;

fn family_registry() -> &'static FamilyRegistry {
    static REGISTRY: OnceLock<FamilyRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Typographic (16) and font family (1) names of all Unicode name records, every language.
fn name_table_families(ttf: &ttf_parser::Face<'_>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in ttf.names() {
        if (n.name_id == ttf_parser::name_id::TYPOGRAPHIC_FAMILY || n.name_id == ttf_parser::name_id::FAMILY) && n.is_unicode() {
            if let Some(s) = n.to_string() {
                let s = s.trim().to_string();
                if !s.is_empty() && !out.contains(&s) { out.push(s); }
            }
        }
    }
    out
}

fn register_family_names(file_sha256: &str, index: u32, names: Vec<String>) {
    if let Ok(mut r) = family_registry().write() {
        let entry = r.entry((file_sha256.to_string(), index)).or_default();
        for n in names { if !entry.contains(&n) { entry.push(n); } }
    }
}

/// Every family name of a shaped face: its recorded `family` plus, for faces loaded by a
/// [`crate::Renderer`] in this process, all localized family names of its name table (e.g.
/// "Malgun Gothic" and "맑은 고딕", "HCR Batang" and "함초롬바탕") and the names the bundled
/// resolver accepts ("Pretendard Regular"/"Pretendard Bold").
pub fn face_family_names(face: &FontFaceRef) -> Vec<String> {
    let mut names = vec![face.family.clone()];
    if let Some(known) = family_registry().read().ok().and_then(|r| r.get(&(face.file_sha256.clone(), face.face_index)).cloned()) {
        for n in known { if !names.contains(&n) { names.push(n); } }
    }
    names
}

/// Whether a requested family (or comma-separated CSS font stack) names this face under any of its
/// family names (case-insensitive). A run whose `fonts_used` has no such face was drawn with a
/// substitute; the substitute to report is the face's `family`.
pub fn face_matches_family(face: &FontFaceRef, requested: &str) -> bool {
    let names = face_family_names(face);
    requested.split(',').any(|part| {
        let want = part.trim().trim_matches(|c| c == '"' || c == '\'').to_lowercase();
        !want.is_empty() && names.iter().any(|n| n.trim().to_lowercase() == want)
    })
}

pub(crate) fn is_default_ignorable(c: char) -> bool {
    matches!(c as u32, 0x00AD | 0x034F | 0x061C | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180F | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF)
}

/// Process-wide font program cache: path -> (leaked bytes, sha256).
type FontFileCache = Mutex<HashMap<PathBuf, (&'static [u8], String)>>;

fn file_cache() -> &'static FontFileCache {
    static CACHE: OnceLock<FontFileCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn load_file(path: &Path) -> DltResult<(&'static [u8], String)> {
    let mut cache = file_cache().lock().map_err(|_| DltError::new(ErrorCode::Internal, "font cache lock poisoned"))?;
    if let Some(hit) = cache.get(path) { return Ok(hit.clone()); }
    let bytes = std::fs::read(path).map_err(|e| DltError::new(ErrorCode::Io, format!("Cannot read font {}: {e}", path.display())))?;
    let sha = sha256(&bytes);
    let data: &'static [u8] = Box::leak(bytes.into_boxed_slice());
    cache.insert(path.to_path_buf(), (data, sha.clone()));
    Ok((data, sha))
}

/// Requested family resolution result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Candidate { Loaded(usize), System(fontdb::ID) }

/// Most (family, weight, italic) requests whose resolution `FontBook::resolve` keeps.
const RESOLVE_CACHE_LIMIT: usize = 1024;

pub(crate) struct FontBook {
    db: Option<fontdb::Database>,
    faces: RwLock<Vec<Arc<Face>>>,
    by_key: RwLock<HashMap<String, usize>>,
    system_loaded: Mutex<HashMap<fontdb::ID, Option<usize>>>,
    resolve_cache: Mutex<HashMap<(String, u16, bool), Option<Candidate>>>,
    fallback_cache: Mutex<HashMap<(u16, bool), Vec<Candidate>>>,
    pub regular: usize,
    pub bold: usize,
    catalog_fingerprint: String,
    families: Vec<String>,
}

impl FontBook {
    pub fn new(font_dir: &Path, system: bool) -> DltResult<Self> {
        let mut faces = Vec::new();
        let mut by_key = HashMap::new();
        let mut bundled_ids = Vec::new();
        verify_bundled_manifest(font_dir)?;
        for file in [BUNDLED_REGULAR, BUNDLED_BOLD] {
            let path = font_dir.join(file);
            if !path.is_file() {
                return Err(DltError::new(ErrorCode::NotFound, format!("Bundled font {} is missing", path.display())));
            }
            let (data, sha) = load_file(&path)?;
            let mut face = Face::parse(data, sha, 0, Some(BUNDLED_FAMILY.to_string()))?;
            face.bundled = true;
            // Names `resolve` accepts for this face.
            let alias = if file == BUNDLED_BOLD { "Pretendard Bold" } else { "Pretendard Regular" };
            register_family_names(&face.file_sha256, 0, vec![alias.to_string()]);
            bundled_ids.push(format!("{}#{}", face.file_sha256, face.postscript_name));
            by_key.insert(face.key.clone(), faces.len());
            faces.push(Arc::new(face));
        }
        let db = if system {
            let mut db = fontdb::Database::new();
            db.load_system_fonts();
            Some(db)
        } else { None };
        let mut families: BTreeSet<String> = BTreeSet::new();
        families.insert(BUNDLED_FAMILY.to_string());
        let mut catalog: Vec<String> = bundled_ids;
        if let Some(db) = &db {
            for info in db.faces() {
                if let Some((name, _)) = info.families.first() { families.insert(name.clone()); }
                let source = match &info.source { fontdb::Source::File(p) | fontdb::Source::SharedFile(p, _) => p.display().to_string(), fontdb::Source::Binary(_) => "memory".into() };
                catalog.push(format!("{}|{}|{}|{:?}", source, info.index, info.post_script_name, info.families.iter().map(|f| &f.0).collect::<Vec<_>>()));
            }
        }
        catalog.sort();
        let catalog_fingerprint = sha256(catalog.join("\n").as_bytes());
        Ok(Self {
            db,
            faces: RwLock::new(faces),
            by_key: RwLock::new(by_key),
            system_loaded: Mutex::new(HashMap::new()),
            resolve_cache: Mutex::new(HashMap::new()),
            fallback_cache: Mutex::new(HashMap::new()),
            regular: 0,
            bold: 1,
            catalog_fingerprint,
            families: families.into_iter().collect(),
        })
    }

    pub fn catalog_fingerprint(&self) -> &str { &self.catalog_fingerprint }
    pub fn families(&self) -> Vec<String> { self.families.clone() }

    pub fn face(&self, id: usize) -> Arc<Face> { self.faces.read().expect("font lock")[id].clone() }

    pub fn face_by_key(&self, key: &str) -> Option<Arc<Face>> {
        let id = *self.by_key.read().ok()?.get(key)?;
        Some(self.face(id))
    }

    /// Face referenced by a scene. Loaded faces are found by key; otherwise installed faces with
    /// the same PostScript name are loaded and accepted only if the file hash matches.
    pub fn face_for_ref(&self, face: &FontFaceRef) -> DltResult<Arc<Face>> {
        if let Some(found) = self.face_by_key(&face.key) {
            if found.file_sha256 == face.file_sha256 { return Ok(found); }
        }
        if let Some(db) = &self.db {
            if !face.variations.is_empty() {
                // An instance of a variable font: the installed face of the same file, at the scene's coordinates.
                let coords: Vec<(ttf_parser::Tag, f32)> = face.variations.iter().filter_map(|(tag, value)| Some((ttf_parser::Tag::from_bytes_lossy(tag.as_bytes()), value.parse().ok()?))).collect();
                let ids: Vec<fontdb::ID> = db.faces().filter(|info| info.index == face.face_index && info.families.iter().any(|(name, _)| *name == face.family)).map(|info| info.id).collect();
                for id in ids {
                    let Some(loaded) = self.load_system(id) else { continue };
                    let base = self.face(loaded);
                    if base.file_sha256 == face.file_sha256 {
                        if let Some(instance) = self.instance(&base, coords.clone(), Some(face.postscript_name.clone())) {
                            return Ok(self.face(instance));
                        }
                    }
                }
            }
            let ids: Vec<fontdb::ID> = db.faces().filter(|info| info.post_script_name == face.postscript_name && info.index == face.face_index).map(|info| info.id).collect();
            for id in ids {
                if let Some(loaded) = self.load_system(id) {
                    let f = self.face(loaded);
                    if f.file_sha256 == face.file_sha256 { return Ok(f); }
                }
            }
        }
        Err(DltError::new(ErrorCode::NotFound, format!("Font '{}' ({}) used by the scene is not available to this renderer", face.postscript_name, face.key)))
    }

    fn register(&self, face: Face) -> usize {
        let mut by_key = self.by_key.write().expect("font lock");
        if let Some(id) = by_key.get(&face.key) { return *id; }
        let mut faces = self.faces.write().expect("font lock");
        let id = faces.len();
        by_key.insert(face.key.clone(), id);
        faces.push(Arc::new(face));
        id
    }

    pub fn load_system(&self, id: fontdb::ID) -> Option<usize> {
        if let Some(hit) = self.system_loaded.lock().ok()?.get(&id) { return *hit; }
        let loaded = (|| {
            let db = self.db.as_ref()?;
            let info = db.face(id)?;
            let path = match &info.source { fontdb::Source::File(p) | fontdb::Source::SharedFile(p, _) => p.clone(), fontdb::Source::Binary(_) => return None };
            let (data, sha) = load_file(&path).ok()?;
            let hint = info.families.iter().find(|f| f.1 == fontdb::Language::English_UnitedStates).or(info.families.first()).map(|f| f.0.clone());
            let face = Face::parse(data, sha, info.index, hint).ok()?;
            Some(self.register(face))
        })();
        if let Ok(mut map) = self.system_loaded.lock() { map.insert(id, loaded); }
        loaded
    }

    fn query_family(&self, family: fontdb::Family<'_>, weight: u16, italic: bool) -> Option<fontdb::ID> {
        let db = self.db.as_ref()?;
        let families = [family];
        let query = fontdb::Query {
            families: &families,
            weight: fontdb::Weight(weight),
            stretch: fontdb::Stretch::Normal,
            style: if italic { fontdb::Style::Italic } else { fontdb::Style::Normal },
        };
        db.query(&query)
    }

    fn query(&self, family: &str, weight: u16, italic: bool) -> Option<fontdb::ID> {
        // CSS generic keywords resolve to nothing here so the bundled Pretendard chain applies. Mapping them to
        // fontdb's generics would pick host faces (Arial, Times New Roman), change output per host, and block SVG
        // export of those runs as unembedded fonts.
        if matches!(family.to_ascii_lowercase().as_str(), "serif" | "sans-serif" | "monospace" | "cursive" | "fantasy" | "system-ui") {
            return None;
        }
        self.query_family(fontdb::Family::Name(family), weight, italic)
            .or_else(|| self.query_legacy_family(family, weight, italic))
            .or_else(|| {
                let substitute = FONT_SUBSTITUTES.iter().find(|(name, _)| name.eq_ignore_ascii_case(family.trim()))?.1;
                self.query_family(fontdb::Family::Name(substitute), weight, italic)
            })
    }

    /// The installed face one of whose font family names (name ID 1, any language) is `family`, where `fontdb` knows the face only
    /// by its typographic family (name ID 16): `Arial Black`, `Segoe UI Semibold` and `Malgun Gothic Semilight` are faces of the
    /// typographic families Arial, Segoe UI and Malgun Gothic. Word finds a font by these names (docs/office/word-font-model.md §4.1).
    /// Only faces whose `fontdb` family begins the requested name are read. Of several, the face nearest the requested style.
    fn query_legacy_family(&self, family: &str, weight: u16, italic: bool) -> Option<fontdb::ID> {
        let db = self.db.as_ref()?;
        let want = family.trim().to_lowercase();
        let mut best: Option<(u32, fontdb::ID)> = None;
        for info in db.faces() {
            if !info.families.iter().any(|(name, _)| { let name = name.to_lowercase(); want.len() > name.len() && want.starts_with(&name) }) {
                continue;
            }
            let found = db.with_face_data(info.id, |data, index| {
                ttf_parser::Face::parse(data, index).ok().is_some_and(|ttf| {
                    ttf.names().into_iter().any(|n| n.name_id == ttf_parser::name_id::FAMILY && n.is_unicode() && n.to_string().is_some_and(|s| s.trim().to_lowercase() == want))
                })
            });
            if found != Some(true) {
                continue;
            }
            let slanted = info.style != fontdb::Style::Normal;
            let score = u32::from(slanted != italic) * 10_000 + u32::from(info.weight.0.abs_diff(weight));
            if best.is_none_or(|(b, _)| score < b) {
                best = Some((score, info.id));
            }
        }
        best.map(|(_, id)| id)
    }

    /// Requested family (or comma-separated CSS stack) as a candidate (bundled first, then installed), or None (`MCP-04`).
    pub fn resolve(&self, family: &str, weight: u16, italic: bool) -> Option<Candidate> {
        let key = (family.to_lowercase(), weight, italic);
        if let Some(hit) = self.resolve_cache.lock().ok()?.get(&key) { return *hit; }
        let mut result = None;
        for part in family.split(',') {
            let trimmed = part.trim().trim_matches(|c| c == '"' || c == '\'');
            if trimmed.is_empty() {
                continue;
            }
            let candidate = if trimmed.eq_ignore_ascii_case(BUNDLED_FAMILY) || trimmed.eq_ignore_ascii_case("Pretendard Regular") {
                Some(Candidate::Loaded(if weight > 500 { self.bold } else { self.regular }))
            } else if trimmed.eq_ignore_ascii_case("Pretendard Bold") {
                Some(Candidate::Loaded(self.bold))
            } else {
                self.query(trimmed, weight, italic).map(|id| self.at_weight(id, weight)).or_else(|| self.query_named_instance(trimmed).map(Candidate::Loaded))
            };
            if candidate.is_some() {
                result = candidate;
                break;
            }
        }
        if let Ok(mut cache) = self.resolve_cache.lock() {
            // Family names come from documents, so the cache is emptied when full instead of growing with each new name.
            if cache.len() >= RESOLVE_CACHE_LIMIT { cache.clear(); }
            cache.insert(key, result);
        }
        result
    }

    /// The installed face `id`, or for a variable font with a weight axis whose default is not `weight`, its instance at `weight`
    /// (clamped to the axis): Word draws `Noto Sans KR` (default instance Thin) at Regular (docs/office/word-font-model.md §4.1).
    fn at_weight(&self, id: fontdb::ID, weight: u16) -> Candidate {
        let Some(base) = self.load_system(id) else { return Candidate::System(id) };
        let face = self.face(base);
        let Some(axis) = face.ttf.variation_axes().into_iter().find(|axis| axis.tag == WGHT) else { return Candidate::System(id) };
        let value = f32::from(weight).clamp(axis.min_value, axis.max_value);
        if (value - axis.def_value).abs() < 0.5 {
            return Candidate::System(id);
        }
        let coords = vec![(WGHT, value)];
        let named = named_instances(&face.ttf).into_iter().find(|instance| instance.coords.iter().all(|(tag, v)| if *tag == WGHT { (v - value).abs() < 0.5 } else { face.ttf.variation_axes().into_iter().any(|axis| axis.tag == *tag && (axis.def_value - v).abs() < 0.5) }));
        let postscript = named.map(|instance| instance.postscript.unwrap_or_else(|| format!("{}-{}", face.family.replace(' ', ""), instance.subfamily.replace(' ', ""))));
        self.instance(&face, coords, postscript).map_or(Candidate::System(id), Candidate::Loaded)
    }

    /// The named instance of an installed variable font whose family and subfamily names make `family` (`Bahnschrift Light`,
    /// `Noto Sans KR Medium`). Only faces whose `fontdb` family begins the requested name are read.
    fn query_named_instance(&self, family: &str) -> Option<usize> {
        let db = self.db.as_ref()?;
        let want = family.trim().to_lowercase();
        let ids: Vec<fontdb::ID> = db.faces().filter(|info| info.families.iter().any(|(name, _)| { let name = name.to_lowercase(); want.len() > name.len() && want.starts_with(&name) })).map(|info| info.id).collect();
        for id in ids {
            let Some(base) = self.load_system(id) else { continue };
            let face = self.face(base);
            if !face.ttf.is_variable() {
                continue;
            }
            let families = face_family_names(&face.face_ref());
            for instance in named_instances(&face.ttf) {
                if families.iter().any(|name| format!("{} {}", name.trim(), instance.subfamily.trim()).to_lowercase() == want) {
                    let postscript = instance.postscript.clone().unwrap_or_else(|| format!("{}-{}", face.family.replace(' ', ""), instance.subfamily.replace(' ', "")));
                    return self.instance(&face, instance.coords, Some(postscript));
                }
            }
        }
        None
    }

    /// The instance of the variable face `base` at `coords`, loaded once.
    fn instance(&self, base: &Face, coords: Vec<(ttf_parser::Tag, f32)>, postscript: Option<String>) -> Option<usize> {
        let face = Face::parse_instance(base.data, base.file_sha256.clone(), base.index, Some(base.family.clone()), &coords, postscript).ok()?;
        Some(self.register(face))
    }

    /// Fallback candidates after the requested family: bundled Pretendard, then system list.
    pub fn fallbacks(&self, weight: u16, italic: bool) -> Vec<Candidate> {
        if let Some(hit) = self.fallback_cache.lock().ok().and_then(|c| c.get(&(weight, italic)).cloned()) { return hit; }
        let mut out = vec![Candidate::Loaded(if weight > 500 { self.bold } else { self.regular })];
        for name in SYSTEM_FALLBACKS {
            if let Some(id) = self.query(name, weight, italic) {
                let c = Candidate::System(id);
                if !out.contains(&c) { out.push(c); }
            }
        }
        if let Ok(mut cache) = self.fallback_cache.lock() { cache.insert((weight, italic), out.clone()); }
        out
    }

    pub fn load(&self, candidate: Candidate) -> Option<usize> {
        match candidate { Candidate::Loaded(id) => Some(id), Candidate::System(id) => self.load_system(id) }
    }
}

/// Check bundled fonts against assets/fonts/manifest.json when the manifest is present.
fn verify_bundled_manifest(font_dir: &Path) -> DltResult<()> {
    let manifest = font_dir.join("manifest.json");
    let Ok(text) = std::fs::read_to_string(&manifest) else { return Ok(()) };
    let entries: Vec<serde_json::Value> = serde_json::from_str(&text).map_err(|e| DltError::new(ErrorCode::IntegrityError, format!("Font manifest is not valid JSON: {e}")))?;
    for entry in entries {
        let (Some(file), Some(expected)) = (entry["file"].as_str(), entry["sha256"].as_str()) else { continue };
        if file != BUNDLED_REGULAR && file != BUNDLED_BOLD { continue; }
        let path = font_dir.join(file);
        let (_, actual) = load_file(&path)?;
        if actual != expected {
            return Err(DltError::new(ErrorCode::IntegrityError, format!("Bundled font {file} hash {actual} does not match manifest {expected}")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_resolve_cache_stays_bounded_however_many_families_are_asked_for() {
        let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
        let book = FontBook::new(&fonts, false).expect("bundled fonts");
        for n in 0..RESOLVE_CACHE_LIMIT + 10 {
            assert_eq!(book.resolve(&format!("Missing Family {n}"), 400, false), None);
        }
        assert!(book.resolve_cache.lock().unwrap().len() <= RESOLVE_CACHE_LIMIT);
        assert_eq!(book.resolve("Pretendard", 400, false), Some(Candidate::Loaded(book.regular)), "resolution is unchanged");
    }

    /// A face is found by its font family name (name ID 1) where `fontdb` lists its typographic family (name ID 16), and a Windows
    /// font substitute name by its substitute (docs/office/word-font-model.md §4.1). Checks the installed fonts that exist.
    #[test]
    fn faces_are_found_by_their_family_names_and_substitutes() {
        let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
        let book = FontBook::new(&fonts, true).expect("fonts");
        let postscript = |family: &str, weight: u16| book.resolve(family, weight, false).and_then(|c| book.load(c)).map(|id| book.face(id).postscript_name.clone());
        for (family, base, expected) in [
            ("Arial Black", "Arial", "Arial-Black"),
            ("Segoe UI Semibold", "Segoe UI", "SegoeUI-Semibold"),
            ("Malgun Gothic Semilight", "Malgun Gothic", "MalgunGothic-Semilight"),
            ("맑은 고딕 Semilight", "Malgun Gothic", "MalgunGothic-Semilight"),
            ("Times", "Times New Roman", "TimesNewRomanPSMT"),
            ("Helvetica", "Arial", "ArialMT"),
        ] {
            if postscript(base, 400).is_none() || (family != "Times" && family != "Helvetica" && !book.db.as_ref().unwrap().faces().any(|f| f.post_script_name == expected)) {
                continue;
            }
            if book.db.as_ref().unwrap().faces().any(|f| f.families.iter().any(|(n, _)| n == family)) {
                continue; // A host whose fontdb lists the name itself (Times on macOS).
            }
            assert_eq!(postscript(family, 400).as_deref(), Some(expected), "{family}");
        }
        assert_eq!(book.resolve("Arial Blackish", 400, false), None, "a longer name is not a family name");
    }

    /// A variable font is drawn at the run's weight (`Noto Sans KR`, default instance Thin, at 400) or at the named instance its
    /// name gives (`Noto Sans KR Light`), and a scene's instance is found again by a renderer that has not loaded it
    /// (docs/office/word-font-model.md §4.1, F2). Needs Noto Sans KR installed as a variable font.
    #[test]
    fn variable_fonts_are_drawn_at_the_requested_instance() {
        let fonts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
        let book = FontBook::new(&fonts, true).expect("fonts");
        let Some(Candidate::System(base)) = book.resolve("Noto Sans KR", 100, false) else { return };
        let base = book.face(book.load_system(base).unwrap());
        if !base.ttf.is_variable() {
            return;
        }
        let at = |family: &str, weight: u16| book.face(book.load(book.resolve(family, weight, false).unwrap()).unwrap());
        let regular = at("Noto Sans KR", 400);
        assert_eq!((regular.weight, regular.postscript_name.as_str(), regular.embeddable), (400, "NotoSansKR-Regular", false));
        assert_eq!(regular.variations.get("wght").map(String::as_str), Some("400"));
        let a = |face: &Face| face.ttf.glyph_hor_advance(face.ttf.glyph_index('A').unwrap()).unwrap();
        assert_eq!((a(&base), a(&regular)), (574, 608), "the advance of A at Thin and at Regular");
        let light = at("Noto Sans KR Light", 400);
        assert_eq!((light.weight, light.postscript_name.as_str()), (300, "NotoSansKR-Light"));
        assert_eq!(at("noto sans kr medium", 700).weight, 500, "a named instance keeps its weight");
        let fresh = FontBook::new(&fonts, true).expect("fonts");
        let again = fresh.face_for_ref(&light.face_ref()).expect("the instance is found again");
        assert_eq!((again.key.as_str(), again.weight), (light.key.as_str(), 300));
    }
}
