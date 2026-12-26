//! Projection of the native HWP model into the shared FlowDocument, with stable ids.
//!
//! - Section ↔ FlowDocument section ("s{n}").
//! - Paragraph text ↔ Paragraph block; runs follow character-shape changes; inline objects
//!   (equation, footnote/endnote mark, auto number, ruby, character overlap) are protected atoms.
//! - Tables ↔ Table blocks, pictures with stored BinData ↔ Image blocks, drawing objects and
//!   unknown objects ↔ Opaque blocks (preserved, not editable). Objects located before the first
//!   character are emitted before the paragraph text, others after it. A paragraph that starts a
//!   page (explicit page break) is emitted before all its objects, so they stay on its page; such a
//!   paragraph keeps its block even without text, to carry the break.
//! - Headers, footers, page numbers and note bodies are not in the document: the layout draws them (`crate::stories`). Those it cannot
//!   draw whole are reported.
use crate::view::alignment_code;
use designllm_contracts::*;
use designllm_flow::character_spacing;
use designllm_flow::line_spacing::{model_percent, percent_line_pitch};
use designllm_flow::page_stories::NoteKind;
use designllm_flow::{ObjectLine, OBJECT_REPLACEMENT};
use rhwp::model::control::Control;
use rhwp::model::document::Document;
use rhwp::model::paragraph::{ColumnBreakType, Paragraph as RParagraph};
use rhwp::model::style::{BorderLineType, Fill, FillType, LineSpacingType};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocKind { Section, Paragraph, Table, Cell, Image, Opaque, Atom }

/// Native location: [section, paragraph, (control, cell, paragraph)*] with a trailing control
/// (and cell) index for object/cell nodes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeLoc { pub kind: LocKind, pub path: Vec<usize> }

#[derive(Debug, Clone, Default)]
pub struct IdMap { pub by_id: BTreeMap<Id, NodeLoc>, by_path: BTreeMap<(Vec<usize>, u8), Id> }

fn kind_key(k: LocKind) -> u8 { k as u8 }

impl IdMap {
    pub fn insert(&mut self, id: Id, loc: NodeLoc) {
        self.by_path.insert((loc.path.clone(), kind_key(loc.kind)), id.clone());
        self.by_id.insert(id, loc);
    }
    pub fn id_at(&self, kind: LocKind, path: &[usize]) -> Option<&Id> { self.by_path.get(&(path.to_vec(), kind_key(kind))) }
    pub fn loc(&self, id: &str) -> Option<&NodeLoc> { self.by_id.get(id) }
    pub fn to_mappings(&self) -> BTreeMap<Id, serde_json::Value> {
        self.by_id.iter().map(|(k, v)| (k.clone(), serde_json::to_value(v).unwrap_or(serde_json::Value::Null))).collect()
    }
    pub fn from_mappings(m: &BTreeMap<Id, serde_json::Value>) -> DltResult<Self> {
        let mut map = IdMap::default();
        for (id, v) in m {
            let loc: NodeLoc = serde_json::from_value(v.clone()).map_err(|e| DltError::new(ErrorCode::IntegrityError, format!("HWP mapping for {id} is invalid: {e}")))?;
            map.insert(id.clone(), loc);
        }
        Ok(map)
    }
    /// Removes `id` and its place. The path index is kept current entry by entry: a document can have thousands of removed ids
    /// (one for each paragraph that holds only an object), and [`IdMap::rebuild`] reads the whole map (record 489).
    pub fn remove(&mut self, id: &str) {
        if let Some(loc) = self.by_id.remove(id) { self.by_path.remove(&(loc.path, kind_key(loc.kind))); }
    }
    /// Rebuild the path index after locations were edited in place.
    pub fn rebuild(&mut self) {
        self.by_path = self.by_id.iter().map(|(id, loc)| ((loc.path.clone(), kind_key(loc.kind)), id.clone())).collect();
    }
    /// Shift top-level paragraph indices >= `from` in `section` by `delta`, dropping removed ones.
    pub fn shift_paragraphs(&mut self, section: usize, from: usize, delta: isize, remove: Option<usize>) {
        let mut drop = Vec::new();
        for (id, loc) in self.by_id.iter_mut() {
            if loc.path.len() < 2 || loc.path[0] != section { continue; }
            if Some(loc.path[1]) == remove { drop.push(id.clone()); continue; }
            if loc.path[1] >= from { loc.path[1] = (loc.path[1] as isize + delta) as usize; }
        }
        for id in drop { self.by_id.remove(&id); }
        self.rebuild();
    }
    /// Shift the paragraph indices >= `from` of the table cell `cell` (section, host paragraph, control, cell) by `delta`,
    /// with everything under them, dropping the paragraph `remove` (record 452).
    pub fn shift_cell_paragraphs(&mut self, cell: [usize; 4], from: usize, delta: isize, remove: Option<usize>) {
        let mut drop = Vec::new();
        for (id, loc) in self.by_id.iter_mut() {
            if loc.path.len() < 5 || loc.path[..4] != cell { continue; }
            if Some(loc.path[4]) == remove { drop.push(id.clone()); continue; }
            if loc.path[4] >= from { loc.path[4] = (loc.path[4] as isize + delta) as usize; }
        }
        for id in drop { self.by_id.remove(&id); }
        self.rebuild();
    }
}

/// How the projection treats image payloads: stored, stored once per edit session (an item read from the original
/// file is inflated and hashed only on its first projection), or only hashed.
pub enum Assets<'a> { Store(&'a dyn AssetStore), Session(&'a dyn AssetStore, &'a crate::bin_data::Memo), HashOnly }

pub struct Projection { pub document: FlowDocument, pub ids: IdMap, pub diagnostics: Vec<Diagnostic>, pub asset_count: usize }

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role { Block, Atom, Hidden }

pub(crate) fn role(c: &Control) -> Role {
    match c {
        // An object treated as a character stands in its line; the layout draws it there (`crate::drawings`).
        Control::Shape(shape) if shape.common().treat_as_char => Role::Atom,
        Control::Table(_) | Control::Picture(_) | Control::Shape(_) | Control::Form(_) | Control::Unknown(_) => Role::Block,
        Control::Equation(_) | Control::Footnote(_) | Control::Endnote(_) | Control::AutoNumber(_) | Control::Ruby(_) | Control::CharOverlap(_) => Role::Atom,
        _ => Role::Hidden,
    }
}

/// The line of the object `control` that is alone in the paragraph `p`, `margins` being its outer margins above and below. Only a
/// percent line spacing gives a spacing below (the other kinds are not measured).
pub(crate) fn object_line(doc: &Document, p: &RParagraph, control: usize, margins: (i16, i16)) -> Option<ObjectLine> {
    // A control takes eight positions and a blank one.
    let at = u32::try_from(control * 8 + p.control_text_positions().get(control).copied().unwrap_or(0)).ok()?;
    let shape = p.char_shapes.iter().rev().find(|shape| shape.start_pos <= at).or(p.char_shapes.first())?.char_shape_id;
    let ps = doc.doc_info.para_shapes.get(usize::from(p.para_shape_id))?;
    let format = paragraph_format_of(doc, p.para_shape_id, 0);
    let spacing = match ps.line_spacing_type {
        LineSpacingType::Percent => ObjectLine::percent_spacing(char_style(doc, shape).font_size, i64::from(ps.line_spacing)),
        _ => 0,
    };
    Some(ObjectLine { spacing, before: format.space_before, after: format.space_after, margin_top: hu(i64::from(margins.0)), margin_bottom: hu(i64::from(margins.1)) })
}

/// The inline atoms of a native paragraph in control order, as (native character position, control index). The position is
/// clamped to the text. `Builder::paragraph_blocks` places the atoms with this list, and the link spans read the same one.
pub(crate) fn atoms_of(p: &RParagraph) -> Vec<(usize, usize)> {
    atoms_at(p, &p.control_text_positions(), p.text.chars().count())
}

/// [`atoms_of`] with the paragraph's `control_text_positions` and its character count `n` already read.
fn atoms_at(p: &RParagraph, positions: &[usize], n: usize) -> Vec<(usize, usize)> {
    p.controls
        .iter()
        .enumerate()
        .filter(|(_, c)| role(c) == Role::Atom)
        .map(|(k, _)| (positions.get(k).copied().unwrap_or(0).min(n), k))
        .collect()
}

/// The text of a native paragraph as the flow shows it: its characters, with one U+FFFC before each atom at its position
/// (after the last character for an atom at the end). `atoms` is the list of [`atoms_of`].
pub(crate) fn logical_text_of(p: &RParagraph, atoms: &[(usize, usize)]) -> String {
    let chars: Vec<char> = p.text.chars().collect();
    let mut text = String::new();
    for (index, c) in chars.iter().enumerate() {
        text.extend(std::iter::repeat(OBJECT_REPLACEMENT).take(atoms.iter().filter(|&&(pos, _)| pos == index).count()));
        text.push(*c);
    }
    text.extend(std::iter::repeat(OBJECT_REPLACEMENT).take(atoms.iter().filter(|&&(pos, _)| pos == chars.len()).count()));
    text
}

fn label(c: &Control) -> &'static str {
    match c {
        Control::Shape(_) => "그리기 개체 (drawing object)", Control::Form(_) => "양식 개체 (form object)", Control::Equation(_) => "수식 (equation)",
        Control::Footnote(_) => "각주 (footnote)", Control::Endnote(_) => "미주 (endnote)", Control::AutoNumber(_) => "자동 번호 (auto number)",
        Control::Ruby(_) => "덧말 (ruby)", Control::CharOverlap(_) => "글자 겹침 (character overlap)", Control::Picture(_) => "그림 (picture)",
        _ => "알 수 없는 개체 (unknown object)",
    }
}

pub use designllm_flow::line_spacing::hu_to_emu as hu;

/// Converts EMU to HWPUNIT, rounding to nearest with ties away from zero (the inverse of [`hu`]). HWP and HWPX share it.
/// A value too large to round is truncated.
pub fn emu_to_hu(emu: i64) -> i64 { quantize(emu, EMU_PER_HWPUNIT).map(|v| v / EMU_PER_HWPUNIT).unwrap_or(emu / EMU_PER_HWPUNIT) }

/// Paragraph margin/spacing/indent: stored doubled; odd values are character-unit based.
pub fn para_margin_emu(stored: i32) -> (i64, bool) {
    if stored % 2 == 0 { (hu(i64::from(stored / 2)), true) } else { (hu(i64::from((stored - 1) / 2) * 1000), false) }
}

pub(crate) fn picture_mime(extension: &str) -> &'static str {
    match extension.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "bmp" => "image/bmp",
        "gif" => "image/gif",
        "wmf" => "image/wmf",
        "emf" => "image/emf",
        _ => "application/octet-stream",
    }
}

pub fn color_hex(c: u32) -> String { format!("#{:02X}{:02X}{:02X}", c & 0xFF, (c >> 8) & 0xFF, (c >> 16) & 0xFF) }

/// Paragraph format the projection shows for paragraph shape `id` when its largest run is
/// `max_size` EMU (percent line spacing scales with it).
pub fn paragraph_format_of(doc: &Document, id: u16, max_size: i64) -> ParagraphFormat {
    doc.doc_info.para_shapes.get(id as usize).map(|ps| shape_format(doc, ps, max_size)).unwrap_or_default()
}

pub fn shape_format(doc: &Document, ps: &rhwp::model::style::ParaShape, max_size: i64) -> ParagraphFormat {
    let align = match alignment_code(&ps.alignment) { 1 => "left", 2 => "right", 3 => "center", 4 => "distribute", _ => "justify" }.to_string();
    let (before, _) = para_margin_emu(ps.spacing_before);
    let (after, _) = para_margin_emu(ps.spacing_after);
    let (indent, _) = para_margin_emu(ps.indent);
    let line_spacing = match ps.line_spacing_type {
        // The rule HWPX shares (`designllm_flow::line_spacing`): 100 percent is single spacing (0); other
        // percentages scale the largest font.
        LineSpacingType::Percent => percent_line_pitch(max_size, i64::from(ps.line_spacing)),
        LineSpacingType::Fixed => hu(i64::from(ps.line_spacing) / 2).max(0),
        LineSpacingType::SpaceOnly => (max_size + hu(i64::from(ps.line_spacing) / 2)).max(0),
        LineSpacingType::Minimum => hu(i64::from(ps.line_spacing) / 2).max(max_size),
    };
    let line_spacing_percent = matches!(ps.line_spacing_type, LineSpacingType::Percent).then(|| model_percent(i64::from(ps.line_spacing))).flatten();
    ParagraphFormat { align, left_indent: para_margin_emu(ps.margin_left).0, right_indent: para_margin_emu(ps.margin_right).0,
        space_before: before.max(0), space_after: after.max(0), line_spacing, indent, line_spacing_percent, list: crate::lists::model(doc, ps), ..Default::default() }
}

/// Style the projection gives every HWP table (borders and fills are not modelled).
pub fn table_style() -> Style { Style { stroke: "#000000".into(), stroke_width: 4_320, fill: "none".into(), ..Style::default() } }

/// The name of paragraph style `id`.
pub fn paragraph_style_name(doc: &Document, id: u8) -> Option<&str> {
    doc.doc_info.styles.get(usize::from(id)).filter(|s| s.style_type == 0 && !s.local_name.is_empty()).map(|s| s.local_name.as_str())
}

/// The paragraph styles of the document in STYLE record order, as `flow.styles` lists them. The id and the display name are the
/// name Hangul shows (the Korean name, else the English one), which is also the name a paragraph style change takes. The HWP
/// STYLE record has no quick, hidden or built-in flag, so those are false.
pub fn paragraph_styles(doc: &Document) -> Vec<designllm_contracts::FlowStyleInfo> {
    doc.doc_info
        .styles
        .iter()
        .filter(|s| s.style_type == 0)
        .filter_map(|s| {
            let name = if s.local_name.is_empty() { s.english_name.as_str() } else { s.local_name.as_str() };
            (!name.is_empty()).then(|| designllm_contracts::FlowStyleInfo {
                id: name.to_string(),
                kind: designllm_contracts::FlowStyleKind::Paragraph,
                display_name: Some(name.to_string()),
                quick: false,
                hidden: false,
                builtin: false,
            })
        })
        .collect()
}

pub fn char_style(doc: &Document, id: u32) -> Style {
    let mut style = Style::default();
    if let Some(cs) = doc.doc_info.char_shapes.get(id as usize) {
        let face = doc.doc_info.font_faces.first().and_then(|f| f.get(cs.font_ids[0] as usize)).map(|f| f.name.clone()).unwrap_or_default();
        if !face.trim().is_empty() { style.font_family = face; }
        style.font_size = hu(i64::from(cs.base_size)).max(1);
        style.color = color_hex(cs.text_color);
        style.bold = cs.bold;
        style.italic = cs.italic;
        style.underline = (cs.underline_type != rhwp::model::style::UnderlineType::None).then_some(true);
        style.strikethrough = cs.strikethrough.then_some(true);
        style.baseline = if cs.superscript { Some(TextBaseline::Superscript) } else if cs.subscript { Some(TextBaseline::Subscript) } else { None };
    }
    style.fill = "none".into();
    style
}

/// [`char_style`] of a run with `text`, with its character spacing (자간) of the run's language class as a letter spacing
/// (`Style::letter_spacing`). The rule is `designllm_flow::character_spacing`, which the HWPX reader shares.
pub fn char_style_for(doc: &Document, id: u32, text: &str) -> Style {
    let mut style = char_style(doc, id);
    if let Some(cs) = doc.doc_info.char_shapes.get(id as usize) {
        style.char_scale_x_milli = character_spacing::uniform_scale(cs.ratios.map(i64::from));
        style.char_rel_size_percent = character_spacing::uniform_rel_size(cs.relative_sizes.map(i64::from));
        style.char_offset_percent = character_spacing::uniform_offset(cs.char_offsets.map(i64::from));
        let spacings = cs.spacings.map(i64::from);
        style.letter_spacing = character_spacing::letter_spacing(style.font_size, &spacings, text);
        // Drawn per grapheme by its own class (`render::shape`); the run value above stays as the stored one.
        style.shaping = character_spacing::drawn_shaping(&spacings).or(style.shaping);
    }
    style
}

struct Builder<'a> {
    doc: &'a Document,
    prev: Option<&'a IdMap>,
    ids: IdMap,
    diags: Vec<Diagnostic>,
    seen: BTreeSet<(String, String)>,
    assets: Assets<'a>,
    /// Bounds the image bytes that the projection inflates (`bin_data`).
    budget: crate::bin_data::Budget<'a>,
    asset_count: usize,
    fresh: bool,
    /// The section being projected has no multi-column definition (see [`project`]).
    single_column: bool,
}

impl<'a> Builder<'a> {
    fn diag(&mut self, code: &str, message: impl Into<String>, node: Option<&str>, blocking: bool) {
        let message = message.into();
        if self.seen.insert((code.to_string(), message.clone())) {
            self.diags.push(Diagnostic { code: code.into(), message, node_id: node.map(str::to_string), blocking, params: Default::default() });
        }
    }

    fn id(&mut self, kind: LocKind, path: &[usize]) -> Id {
        let id = match self.prev.and_then(|p| p.id_at(kind, path)) {
            Some(existing) => existing.clone(),
            None if self.fresh => {
                let prefix = match kind { LocKind::Section => "s", LocKind::Paragraph => "p", LocKind::Table => "t", LocKind::Cell => "c", LocKind::Image => "i", LocKind::Opaque => "o", LocKind::Atom => "a" };
                format!("{prefix}{}", path.iter().map(|v| v.to_string()).collect::<Vec<_>>().join("."))
            }
            None => format!("n{}", new_id()),
        };
        self.ids.insert(id.clone(), NodeLoc { kind, path: path.to_vec() });
        id
    }

    fn page_setup(&mut self, s: usize) -> PageSetup {
        let def = &self.doc.sections[s].section_def;
        let pd = &def.page_def;
        let (w, h) = if pd.landscape { (pd.height, pd.width) } else { (pd.width, pd.height) };
        let mut setup = PageSetup {
            hide_first_header: def.hide_header,
            hide_first_footer: def.hide_footer,
            size: Size { width: hu(i64::from(w)), height: hu(i64::from(h)) },
            margin_left: hu(i64::from(pd.margin_left) + i64::from(pd.margin_gutter)),
            margin_right: hu(i64::from(pd.margin_right)),
            margin_top: hu(i64::from(pd.margin_header) + i64::from(pd.margin_top)),
            margin_bottom: hu(i64::from(pd.margin_footer) + i64::from(pd.margin_bottom)),
            ..Default::default()
        };
        if let Some(def) = self.doc.sections[s].paragraphs.first().and_then(|p| p.controls.iter().rev().find_map(|c| match c { Control::ColumnDef(d) => Some(d), _ => None })) {
            setup.columns = crate::columns::setup(def, setup.size.width - setup.margin_left - setup.margin_right);
        }
        if pd.margin_gutter != 0 { self.diag("hwp_gutter_merged", "The binding gutter is shown as part of the left margin", None, false); }
        setup
    }

    fn paragraph_format(&mut self, p: &RParagraph, max_size: i64, pid: &str) -> ParagraphFormat {
        // A page break the parser synthesized from a natural page edge is not stored in HWP, so it is not a break here.
        // A column break in a one-column section is a page break: Hangul moves the text after it to the next page. In a
        // multi-column section it is not a page break (the flow lays out one column), so it is left out there.
        let column_break = p.column_type == ColumnBreakType::Column && self.single_column;
        let page_break_before = (p.column_type == ColumnBreakType::Page || column_break) && !p.page_break_synthesized;
        let Some(ps) = self.doc.doc_info.para_shapes.get(p.para_shape_id as usize) else { return ParagraphFormat { page_break_before, ..ParagraphFormat::default() } };
        let (b_ok, a_ok, i_ok) = (ps.spacing_before % 2 == 0, ps.spacing_after % 2 == 0, ps.indent % 2 == 0);
        if !(b_ok && a_ok && i_ok && ps.margin_left % 2 == 0 && ps.margin_right % 2 == 0) { self.diag("hwp_char_unit_spacing", "Paragraph spacing given in character units is approximated", Some(pid), false); }
        let page_break_before = page_break_before || ps.attr1 & (1 << 19) != 0;
        if matches!(ps.line_spacing_type, LineSpacingType::SpaceOnly) { self.diag("hwp_line_spacing_approximated", "Line spacing 'space only' is approximated", Some(pid), false); }
        if matches!(ps.line_spacing_type, LineSpacingType::Minimum) { self.diag("hwp_line_spacing_approximated", "Line spacing 'minimum' is approximated", Some(pid), false); }
        ParagraphFormat { page_break_before, ..paragraph_format_of(self.doc, p.para_shape_id, max_size) }
    }

    /// Blocks of one native paragraph at `path` (top level: [s, p]).
    /// Reports the object `id`, which is no table or picture, when it is not drawn as Hangul draws it.
    fn shape_loss(&mut self, control: &Control, id: &Id) {
        if !matches!(control, Control::Shape(shape) if crate::drawings::drawn_whole(self.doc, shape)) {
            // The message names the object: diagnostics with the same code and message are reported once.
            self.diag(page_losses::OBJECT_NOT_RENDERED, format!("{} {id} is preserved and shown only as a placeholder", label(control)), Some(id), true);
        }
    }

    fn paragraph_blocks(&mut self, p: &RParagraph, path: &[usize]) -> DltResult<Vec<FlowBlock>> {
        let pid = self.id(LocKind::Paragraph, path);
        let chars: Vec<char> = p.text.chars().collect();
        let n = chars.len();
        let positions = p.control_text_positions();
        let mut before: Vec<FlowBlock> = Vec::new();
        let mut after: Vec<FlowBlock> = Vec::new();
        let atoms = atoms_at(p, &positions, n);
        for (k, c) in p.controls.iter().enumerate() {
            let pos = positions.get(k).copied().unwrap_or(0).min(n);
            let mut cpath = path.to_vec();
            cpath.push(k);
            match role(c) {
                Role::Atom => {}
                Role::Block => {
                    let block = self.control_block(c, &cpath)?;
                    if pos == 0 && n > 0 { before.push(block); } else {
                        if pos > 0 && pos < n { self.diag("hwp_inline_object_moved", "An object inside a line of text is shown after the paragraph", None, false); }
                        after.push(block);
                    }
                }
                Role::Hidden => match c {
                    Control::Header(_) | Control::Footer(_) => {
                        let paragraphs = match c { Control::Header(header) => &header.paragraphs, Control::Footer(footer) => &footer.paragraphs, _ => continue };
                        if !crate::stories::drawn_whole(paragraphs, None) {
                            self.diag("hwp_header_footer_not_rendered", "A header or footer holds an object that is preserved but not shown", None, true);
                        }
                    }
                    Control::HiddenComment(_) => self.diag("hwp_hidden_comment_preserved", "Hidden comments are preserved but not shown", None, false),
                    _ => {}
                },
            }
            let whole = match c {
                Control::Footnote(note) => crate::stories::drawn_whole(&note.paragraphs, Some(NoteKind::Foot)),
                Control::Endnote(note) => crate::stories::drawn_whole(&note.paragraphs, Some(NoteKind::End)),
                _ => true,
            };
            if !whole {
                self.diag("hwp_note_not_rendered", "A footnote or endnote holds an object or a page number that is preserved but not shown", None, true);
            }
        }
        // Runs: character-shape segments split at atom positions.
        let mut runs: Vec<TextRun> = Vec::new();
        let mut max_size = 0i64;
        let mut start = 0usize;
        let mut run_no = 0usize;
        let mut atom_iter = atoms.iter().peekable();
        let style_at = |i: usize| p.char_shape_id_at(i).unwrap_or(0);
        // The ratio (장평) and the position (글자 위치) are kept in the model but not drawn: the flow has no width scale and no
        // glyph offset. A shape with either one is reported, not dropped silently.
        let shapes: BTreeSet<u32> = (0..n).map(|i| style_at(i)).collect();
        if shapes.iter().any(|&id| self.doc.doc_info.char_shapes.get(id as usize).is_some_and(|cs| cs.ratios.iter().any(|&r| r != 0 && r != 100))) {
            self.diag("hwp_char_ratio_not_rendered", "Character width ratio (장평) is kept but not drawn", None, false);
        }
        if shapes.iter().any(|&id| self.doc.doc_info.char_shapes.get(id as usize).is_some_and(|cs| cs.char_offsets.iter().any(|&o| o != 0))) {
            self.diag("hwp_char_offset_not_rendered", "Character position (글자 위치) is kept but not drawn", None, false);
        }
        let mut i = 0usize;
        loop {
            while let Some(&&(apos, k)) = atom_iter.peek() {
                if apos != i { break; }
                if i > start {
                    let st = char_style_for(self.doc, style_at(start), &chars[start..i].iter().collect::<String>());
                    max_size = max_size.max(st.font_size);
                    runs.push(TextRun { style: st, ..TextRun::new(format!("{pid}.r{run_no}"), chars[start..i].iter().collect::<String>()) });
                    run_no += 1;
                }
                start = i;
                let mut apath = path.to_vec();
                apath.push(k);
                let aid = self.id(LocKind::Atom, &apath);
                if let Some(control @ Control::Shape(_)) = p.controls.get(k) { self.shape_loss(control, &aid); }
                let st = char_style(self.doc, style_at(i.min(n.saturating_sub(1))));
                runs.push(TextRun { style: st, protected: true, ..TextRun::new(aid, String::new()) });
                atom_iter.next();
            }
            if i >= n { break; }
            if i > start && style_at(i) != style_at(i - 1) {
                let st = char_style_for(self.doc, style_at(start), &chars[start..i].iter().collect::<String>());
                max_size = max_size.max(st.font_size);
                runs.push(TextRun { style: st, ..TextRun::new(format!("{pid}.r{run_no}"), chars[start..i].iter().collect::<String>()) });
                run_no += 1;
                start = i;
            }
            i += 1;
        }
        if n > start {
            let st = char_style_for(self.doc, style_at(start), &chars[start..n].iter().collect::<String>());
            max_size = max_size.max(st.font_size);
            runs.push(TextRun { style: st, ..TextRun::new(format!("{pid}.r{run_no}"), chars[start..n].iter().collect::<String>()) });
        }
        if runs.is_empty() {
            let st = char_style(self.doc, style_at(0));
            max_size = st.font_size;
            runs.push(TextRun { style: st, ..TextRun::new(format!("{pid}.r0"), String::new()) });
        }
        if max_size == 0 { max_size = runs.iter().map(|r| r.style.font_size).max().unwrap_or(10 * EMU_PER_PT); }
        let format = self.paragraph_format(p, max_size, &pid);
        let starts_page = format.page_break_before;
        let has_text_or_atoms = n > 0 || !atoms.is_empty();
        // The line of a paragraph that only holds floating shapes stays: the layout places the shapes from it.
        let floating_shapes = p.controls.iter().filter(|c| role(c) == Role::Block).all(|c| matches!(c, Control::Shape(_)));
        let object_only = !has_text_or_atoms && !after.is_empty() && !floating_shapes;
        if object_only {
            // A lone inline (treat-as-character) picture is placed by the paragraph alignment.
            let blocks: Vec<&Control> = p.controls.iter().filter(|c| role(c) == Role::Block).collect();
            if let ([Control::Picture(pic)], [FlowBlock::Image(node)]) = (blocks.as_slice(), after.as_mut_slice()) {
                if pic.common.treat_as_char {
                    let code = self.doc.doc_info.para_shapes.get(p.para_shape_id as usize).map(|ps| alignment_code(&ps.alignment)).unwrap_or(1);
                    node.style.align = match code { 2 => "right", 3 => "center", _ => "left" }.into();
                }
            }
        }
        let mut out = Vec::new();
        if object_only && !starts_page {
            // Object-only paragraph: the anchor paragraph has no visible text. `before` is empty without text.
            self.ids.remove(&pid);
            out.append(&mut before);
        } else {
            let paragraph = FlowBlock::Paragraph(Paragraph { id: pid, runs, style_ref: paragraph_style_name(self.doc, p.style_id).map(str::to_owned), format });
            if starts_page {
                // The break is carried by the paragraph, so the objects in front of its text follow it onto its page.
                out.push(paragraph);
                out.append(&mut before);
            } else {
                out.append(&mut before);
                out.push(paragraph);
            }
        }
        out.extend(after);
        Ok(out)
    }

    fn control_block(&mut self, c: &Control, cpath: &[usize]) -> DltResult<FlowBlock> {
        match c {
            Control::Table(t) => {
                let tid = self.id(LocKind::Table, cpath);
                let cols = t.col_count.max(1) as usize;
                let spans: Vec<(usize, usize, i64)> = t.cells.iter().map(|cell| (usize::from(cell.col), usize::from(cell.col_span), hu(i64::from(cell.width)))).collect();
                // A column whose cells are all merged gets its width from them (docs/office/hangul-table-model.md).
                let widths = crate::table_grid::line_sizes(cols, &spans);
                let irregular = spans.iter().any(|&(col, lines, width)| lines == 1 && widths.get(col).copied().flatten().is_some_and(|w| w != width));
                let column_widths: Vec<i64> = widths.iter().map(|w| w.unwrap_or(10 * EMU_PER_MM).max(1)).collect();
                if irregular { self.diag("hwp_table_irregular_widths", "A table with different cell widths in one column is shown on a regular grid", Some(&tid), false); }
                let mut cells: Vec<(usize, &rhwp::model::table::Cell)> = t.cells.iter().enumerate().collect();
                cells.sort_by_key(|(_, c)| (c.row, c.col));
                let mut rows: Vec<Vec<TableCell>> = vec![Vec::new(); t.row_count.max(1) as usize];
                for (ci, cell) in cells {
                    let mut cell_path = cpath.to_vec();
                    cell_path.push(ci);
                    let cid = self.id(LocKind::Cell, &cell_path);
                    let mut blocks = Vec::new();
                    for (k, cp) in cell.paragraphs.iter().enumerate() {
                        let mut ppath = cell_path.clone();
                        ppath.push(k);
                        blocks.extend(self.paragraph_blocks(cp, &ppath)?);
                    }
                    let row = (cell.row as usize).min(rows.len() - 1);
                    // The contract's cell fields: the background, the vertical alignment and the margins it uses (each side set): its
                    // own when it has them (안 여백 지정), else the table's.
                    let fill = cell_fill(self.doc, cell.border_fill_id);
                    let vertical_align = match cell.vertical_align {
                        rhwp::model::table::VerticalAlign::Top => None,
                        rhwp::model::table::VerticalAlign::Center => Some("center".to_string()),
                        rhwp::model::table::VerticalAlign::Bottom => Some("bottom".to_string()),
                    };
                    let margin = if cell.apply_inner_margin { &cell.padding } else { &t.padding };
                    let padding = CellPadding {
                        top: Some(hu(i64::from(margin.top))), right: Some(hu(i64::from(margin.right))),
                        bottom: Some(hu(i64::from(margin.bottom))), left: Some(hu(i64::from(margin.left))),
                    };
                    rows[row].push(TableCell { fill, vertical_align, padding, id: cid, blocks, column_span: u32::from(cell.col_span.max(1)), row_span: u32::from(cell.row_span.max(1)) });
                }
                let style = table_style();
                self.diag("hwp_table_borders_approximated", "Table borders are shown with a uniform thin line", None, false);
                Ok(FlowBlock::Table(Table { id: tid, column_widths, rows, style }))
            }
            Control::Picture(pic) => {
                let content = crate::bin_data::picture_content(self.doc, pic.image_attr.bin_data_id);
                let asset = match content {
                    Some(b) => {
                        let mime = picture_mime(&b.extension);
                        let (store, memo) = match &self.assets { Assets::Store(store) => (Some(*store), None), Assets::Session(store, memo) => (Some(*store), Some(*memo)), Assets::HashOnly => (None, None) };
                        self.budget.asset(b, mime, store, memo)?
                    }
                    None => None,
                };
                match asset {
                    Some(asset) => {
                        self.asset_count += 1;
                        let iid = self.id(LocKind::Image, cpath);
                        if !pic.common.treat_as_char { self.diag("hwp_object_position_approximated", "Floating pictures are shown in text order", Some(&iid), false); }
                        let node = Node { id: iid, kind: NodeKind::Image, bounds: Rect { x: 0, y: 0, width: hu(i64::from(pic.common.width)).max(1), height: hu(i64::from(pic.common.height)).max(1) }, text: String::new(), style: Style { align: "left".into(), ..Style::default() }, asset: Some(asset), children: vec![], layout: None, interactions: vec![], variants: BTreeMap::new(), ext: Default::default() };
                        Ok(FlowBlock::Image(node))
                    }
                    None => {
                        let oid = self.id(LocKind::Opaque, cpath);
                        if content.is_some() {
                            self.diag("hwp_picture_data_unreadable", "A picture whose image data cannot be read, or is too large once decompressed, is preserved as an object", Some(&oid), false);
                        } else {
                            self.diag("hwp_picture_without_data", "A picture without stored image data is preserved as an object", Some(&oid), false);
                        }
                        Ok(FlowBlock::Opaque { id: oid, label: label(c).into() })
                    }
                }
            }
            other => {
                let oid = self.id(LocKind::Opaque, cpath);
                self.shape_loss(other, &oid);
                Ok(FlowBlock::Opaque { id: oid, label: label(other).into() })
            }
        }
    }

    /// Page content of section `s` that visual output does not draw: the line or the fill of a
    /// page border fill, and master pages. One blocking loss for each, on section `sid`; the message names the section,
    /// because diagnostics with the same code and message are reported once. The export keeps them for every page
    /// selection (`page_losses::WHOLE_DOCUMENT_LOSSES`).
    fn page_losses(&mut self, s: usize, sid: &str) {
        let doc = self.doc;
        let section = &doc.sections[s];
        let def = &section.section_def;
        let (mut line, mut paint) = (false, false);
        let page_fills = std::iter::once(&def.page_border_fill).chain(def.extra_page_border_fills.iter());
        // `border_fill_id` counts from 1; 0 is no border fill.
        for fill in page_fills.filter_map(|p| usize::from(p.border_fill_id).checked_sub(1).and_then(|i| doc.doc_info.border_fills.get(i))) {
            line |= fill.borders.iter().any(|b| b.line_type != BorderLineType::None);
            paint |= paints(&fill.fill);
        }
        let losses = [
            (line && !def.hide_border, page_losses::PAGE_BORDER_NOT_RENDERED, "a page border"),
            (paint && !def.hide_fill, page_losses::PAGE_BACKGROUND_NOT_RENDERED, "a page background"),
            (!def.master_pages.is_empty() && !def.hide_master_page, page_losses::MASTER_PAGE_NOT_RENDERED, "master pages"),
        ];
        for (present, code, what) in losses {
            if present { self.diag(code, format!("Section {} has {what}, preserved but not shown", s + 1), Some(sid), true); }
        }
    }
}

/// Whether a fill paints the page: an image or gradient fill, a pattern (`pattern_type` > 0), or a solid color that is
/// neither transparent (a non-zero high byte, as rhwp reads it) nor white.
fn paints(fill: &Fill) -> bool {
    match fill.fill_type {
        FillType::None => false,
        FillType::Solid => fill.solid.is_some_and(|s| s.pattern_type > 0 || (s.background_color >> 24 == 0 && s.background_color != 0xFF_FFFF)),
        FillType::Image | FillType::Gradient => true,
    }
}

/// The solid background of a border fill (1-based id, 0 for none) as `#RRGGBB`; None when it paints nothing or is not a solid colour.
fn cell_fill(doc: &Document, border_fill_id: u16) -> Option<String> {
    let fill = &usize::from(border_fill_id).checked_sub(1).and_then(|i| doc.doc_info.border_fills.get(i))?.fill;
    if !paints(fill) || !matches!(fill.fill_type, FillType::Solid) { return None; }
    fill.solid.map(|s| color_hex(s.background_color))
}

/// Project a native document. `prev` keeps ids of existing nodes; `fresh` assigns path-based
/// ids for an initial open, otherwise unknown nodes get new ids.
pub fn project(doc: &Document, prev: Option<&IdMap>, fresh: bool, assets: Assets<'_>) -> DltResult<Projection> {
    let mut b = Builder { doc, prev, ids: IdMap::default(), diags: Vec::new(), seen: BTreeSet::new(), assets, budget: crate::bin_data::Budget::new(), asset_count: 0, fresh, single_column: false };
    let mut sections = Vec::new();
    for (s, section) in doc.sections.iter().enumerate() {
        let sid = b.id(LocKind::Section, &[s]);
        let setup = b.page_setup(s);
        b.single_column = section.paragraphs.iter().all(|p| p.controls.iter().all(|c| !matches!(c, Control::ColumnDef(d) if d.column_count > 1)));
        b.page_losses(s, &sid);
        let mut blocks = Vec::new();
        for (pi, p) in section.paragraphs.iter().enumerate() { blocks.extend(b.paragraph_blocks(p, &[s, pi])?); }
        sections.push(Section { id: sid, setup, blocks });
    }
    b.diag("hwp_language_fonts_approximated", "Each run uses its Hangul font for all scripts", None, false);
    Ok(Projection { document: FlowDocument { sections, styles: BTreeMap::new() }, ids: b.ids, diagnostics: b.diags, asset_count: b.asset_count })
}

/// The blocks of the text `paragraphs` of a header, a footer or a note, whose control is at `path`, and their ids. The path of a
/// paragraph is the control's path and its index. What the layout does not draw of it is reported by [`project`].
pub(crate) fn project_story(doc: &Document, paragraphs: &[RParagraph], path: &[usize], note: Option<&str>, assets: Assets<'_>) -> DltResult<(Vec<FlowBlock>, IdMap)> {
    // A note follows its atom when earlier controls or paragraphs are inserted.
    let mut names = IdMap::default();
    if let Some(atom) = note {
        for index in 0..paragraphs.len() {
            names.insert(format!("hwp-note:{atom}:{index}"), NodeLoc { kind: LocKind::Paragraph, path: [path, &[index]].concat() });
        }
    }
    let mut b = Builder { doc, prev: Some(&names), ids: IdMap::default(), diags: Vec::new(), seen: BTreeSet::new(), assets, budget: crate::bin_data::Budget::new(), asset_count: 0, fresh: true, single_column: true };
    let mut blocks = Vec::new();
    for (index, paragraph) in paragraphs.iter().enumerate() {
        blocks.extend(b.paragraph_blocks(paragraph, &[path, &[index]].concat())?);
    }
    Ok((blocks, b.ids))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rhwp::model::style::{CharShape, UnderlineType};

    #[test]
    fn char_style_reads_underline_and_strikethrough() {
        let mut doc = rhwp::model::document::Document::default();
        doc.doc_info.char_shapes.push(CharShape { underline_type: UnderlineType::Bottom, strikethrough: true, ..Default::default() });
        doc.doc_info.char_shapes.push(CharShape::default());
        let decorated = char_style(&doc, 0);
        assert_eq!((decorated.underline, decorated.strikethrough), (Some(true), Some(true)));
        let plain = char_style(&doc, 1);
        assert_eq!((plain.underline, plain.strikethrough), (None, None));
    }

    /// Pictures look up their BinData by 1-based position, as rhwp does, and a deflate bomb is shown as an object
    /// without being inflated.
    #[test]
    fn pictures_use_the_bin_data_position_and_refuse_a_bomb() {
        use crate::bin_data::tests::{lazy, Bomb};
        use std::sync::{atomic::AtomicUsize, Arc};
        let [small, large, bomb] = [3, 5, 10 << 30].map(|len| Arc::new(Bomb { len, reads: AtomicUsize::new(0) }));
        let mut doc = Document::default();
        // Storage ids out of position order: picture 1 shows the first item (storage id 2).
        doc.bin_data_content = vec![lazy(2, &small), lazy(1, &large), lazy(3, &bomb)];
        let mut section = rhwp::model::document::Section::default();
        let mut paragraph = RParagraph::default();
        for id in [1, 2, 3] {
            let mut pic = rhwp::model::image::Picture::default();
            pic.image_attr.bin_data_id = id;
            paragraph.controls.push(Control::Picture(Box::new(pic)));
        }
        section.paragraphs.push(paragraph);
        doc.sections.push(section);
        let p = project(&doc, None, true, Assets::HashOnly).unwrap();
        let objects: Vec<Option<u64>> = p.document.sections[0].blocks.iter().filter_map(|b| match b {
            FlowBlock::Image(n) => Some(n.asset.as_ref().map(|a| a.bytes)),
            FlowBlock::Opaque { .. } => Some(None),
            _ => None,
        }).collect();
        assert_eq!(objects, [Some(3), Some(5), None]);
        assert!(p.diagnostics.iter().any(|d| d.code == "hwp_picture_data_unreadable"));
    }
}
