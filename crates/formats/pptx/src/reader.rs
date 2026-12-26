//! Reads a PresentationML package into pages, nodes, mapping records, and byte spans.
//!
//! The reader is the single source of truth for what a slide means. `open`, the writer's diff, and the
//! verifier all call it, so a value the reader produces from the output is the value the writer must have
//! written.
//!
//! Modelled: slide size and order, text boxes and preset shapes with text, straight lines, pictures in PNG,
//! JPEG, GIF, and BMP, notes text, and theme colours and fonts. Everything else is preserved as an opaque
//! element. Its bytes are hashed at part + anchor, and the verifier checks each hash.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use designllm_contracts::{
    AssetRef, Diagnostic, DltResult, LineEnd, Node, NodeExt, NodeKind, OpaqueRegion, Page, ParagraphList, Rect, Size,
    Style, TextListKind,
};
use designllm_package::opc::{self, ContentTypes, Relationship};
use designllm_package::xml as pxml;
use designllm_package::Package;
use roxmltree::Node as XNode;

use crate::editable;
use crate::model::{BodyMap, DisplayItem, PageMap, ShapeMap, KIND_CONNECTOR, KIND_PAGE, KIND_PICTURE, KIND_SHAPE, ORIGIN_SOURCE};
use crate::ns::{self, NS_A, NS_DGM, NS_DSP, NS_P, NS_P14, NS_R};
use crate::text::{ParaProps, Para, RichText, Unit};
use crate::theme::{
    font_from_theme, linear_gradient, parse_color_element, ColorContext, ColorMap, ColorSpec, ColorStop, FillStyle, Theme,
    FALLBACK_FONT,
};
use crate::xmlx::{attr_i64, bool_attr, child, children, direct_text, elements, is_el, malformed, span};

/// Slide size, theme, and default-text information shared by all pages.
#[derive(Clone, Debug)]
pub struct ReadPresentation {
    pub presentation_part: String,
    pub slide_size: Size,
    pub notes_master: Option<String>,
    pub theme: Theme,
    pub color_map: ColorMap,
    pub defaults: StyleDefaults,
    /// Presentation-level elements, except the slide list, that the writer must keep byte-identical.
    pub opaque: Vec<OpaqueRegion>,
    pub diagnostics: Vec<Diagnostic>,
}

/// One slide, in presentation order.
#[derive(Clone, Debug)]
pub struct ReadPage {
    pub page: Page,
    pub map: PageMap,
    /// One entry per node of `page.nodes`, in the same order.
    pub shapes: Vec<ReadShape>,
    pub relationships: Vec<Relationship>,
    pub notes: Option<ReadNotes>,
    /// Opaque regions of the slide part and of its notes part.
    pub opaque: Vec<OpaqueRegion>,
    pub diagnostics: Vec<Diagnostic>,
}

/// A modelled shape with the spans the writer needs.
#[derive(Clone, Debug)]
pub struct ReadShape {
    pub node: Node,
    pub map: ShapeMap,
    pub spans: ShapeSpans,
}

/// A notes slide: part name, plain text, and body placeholder spans.
#[derive(Clone, Debug)]
pub struct ReadNotes {
    pub part: String,
    pub text: String,
    pub rich: RichText,
    pub body: Option<ShapeSpans>,
}

/// Byte ranges of one modelled shape inside its part.
#[derive(Clone, Debug, Default)]
pub struct ShapeSpans {
    pub element: Range<usize>,
    pub xfrm: Option<Range<usize>>,
    pub off: Option<Range<usize>>,
    pub ext: Option<Range<usize>>,
    pub sp_pr: Option<Range<usize>>,
    /// The `p:ph` element of a placeholder.
    pub ph: Option<Range<usize>>,
    /// Direct fill element of `spPr` (`noFill`, `solidFill`, ...).
    pub fill: Option<Range<usize>>,
    /// `a:ln` of `spPr`.
    pub ln: Option<Range<usize>>,
    /// `a:effectLst` of `spPr` when its outer shadow is modelled. The writer replaces or removes this element.
    pub effect_list: Option<Range<usize>>,
    pub tx_body: Option<Range<usize>>,
    pub paragraphs: Vec<ParaSpans>,
}

/// Byte ranges of one paragraph.
#[derive(Clone, Debug)]
pub struct ParaSpans {
    pub element: Range<usize>,
    pub ppr: Option<Range<usize>>,
    pub end_rpr: Option<Range<usize>>,
    /// One entry per unit of the paragraph, in order.
    pub units: Vec<UnitSpans>,
}

/// Source kind of one unit, used when the writer rebuilds a paragraph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitKind {
    /// A character inside `a:r`.
    Char,
    /// A child `a:br`. Its bytes are copied when the paragraph is rebuilt.
    Break,
    /// A raw newline inside `a:t`, read as a break. The writer emits `a:br` for it.
    RawBreak,
    /// `a:fld` or another paragraph child. Its bytes are copied when the paragraph is rebuilt.
    Atom,
}

#[derive(Clone, Debug)]
pub struct UnitSpans {
    pub kind: UnitKind,
    /// `a:r` for characters, the element itself for breaks and atoms.
    pub element: Range<usize>,
    /// `a:rPr` of the run, when present.
    pub rpr: Option<Range<usize>>,
}

/// Inherited text defaults for one level of a style list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LevelDefaults {
    pub size: Option<i64>,
    pub color: Option<ColorSpec>,
    pub latin: Option<String>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub align: Option<String>,
    /// `marL`, `indent`, and `marR` of the level pPr, in EMU.
    pub margin_left: Option<i64>,
    pub indent: Option<i64>,
    pub margin_right: Option<i64>,
    /// The bullet element of the level pPr. `None` = the level does not set one.
    pub bullet: Option<Bullet>,
    /// `a:lnSpc`, `a:spcBef`, and `a:spcAft` of the level pPr. `None` = the level does not set one.
    pub line_spacing: Option<Spacing>,
    pub space_before: Option<Spacing>,
    pub space_after: Option<Spacing>,
    /// `buClr` (resolved to hex later, with the theme), `buFont/@typeface`, `buSzPct` in thousandths of a percent, and
    /// `buAutoNum/@startAt` of the level pPr.
    pub bullet_color: Option<ColorSpec>,
    pub bullet_font: Option<String>,
    pub bullet_size_pct: Option<i64>,
    pub start_at: Option<i64>,
}

/// A spacing value from `a:lnSpc`, `a:spcBef`, or `a:spcAft`: points or a percentage of the line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spacing {
    /// `spcPts` in EMU (the XML holds hundredths of a point).
    Points(i64),
    /// `spcPct` in thousandths of a percent (100000 = 100%).
    Percent(i64),
}

/// The colour inside a colour wrapper such as `a:buClr` or `a:solidFill`: its first child element, parsed.
fn first_color_child(wrapper: XNode<'_, '_>) -> Option<ColorSpec> {
    wrapper.children().find(|c| c.is_element()).and_then(parse_color_element)
}

/// The spacing value of an `a:lnSpc`, `a:spcBef`, or `a:spcAft` element.
fn spacing_of(element: XNode<'_, '_>) -> Option<Spacing> {
    if let Some(hundredths) = child(element, NS_A, "spcPts").and_then(|p| attr_i64(p, "val")) {
        return Some(Spacing::Points(hundredths * 127));
    }
    child(element, NS_A, "spcPct").and_then(|p| attr_i64(p, "val")).map(Spacing::Percent)
}

/// A bullet element of a paragraph property: `buNone`, `buChar` (with its glyph), or `buAutoNum` (with its scheme).
#[derive(Clone, Debug, PartialEq)]
pub enum Bullet {
    None,
    Char(String),
    Auto(String),
}

/// The bullet element of an `a:pPr`. A picture bullet (`buBlip`) and a missing element give `None`.
fn bullet_of(ppr: XNode<'_, '_>) -> Option<Bullet> {
    if child(ppr, NS_A, "buNone").is_some() {
        return Some(Bullet::None);
    }
    if let Some(glyph) = child(ppr, NS_A, "buChar") {
        return Some(Bullet::Char(glyph.attribute("char").unwrap_or("\u{2022}").to_string()));
    }
    child(ppr, NS_A, "buAutoNum").map(|auto| Bullet::Auto(auto.attribute("type").unwrap_or("arabicPeriod").to_string()))
}

/// Default text layers. `title`, `body`, and `other` come from the master's `txStyles`. `presentation`
/// comes from `p:defaultTextStyle`. Each array holds levels 1 to 9.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StyleDefaults {
    pub title: [LevelDefaults; 9],
    pub body: [LevelDefaults; 9],
    pub other: [LevelDefaults; 9],
    pub presentation: [LevelDefaults; 9],
}

/// Shared inputs for reading any part.
pub(crate) struct Env<'a> {
    pub package: &'a Package,
    pub content_types: Option<&'a ContentTypes>,
    pub theme: &'a Theme,
    pub color_map: &'a ColorMap,
    pub defaults: &'a StyleDefaults,
    pub put: &'a dyn Fn(&[u8], &str) -> DltResult<AssetRef>,
}

/// Collects opaque regions and diagnostics for one part.
pub(crate) struct PartCtx<'a> {
    pub part: &'a str,
    pub xml: &'a [u8],
    pub offset: usize,
    pub regions: Vec<OpaqueRegion>,
    pub diagnostics: Vec<Diagnostic>,
}

/// Hash of the bytes at `range`, leaving out `attribute` when it is written as ` name="value"`. The writer may change
/// an attribute that the model carries; every other byte of the element stays under the check.
fn region_hash_without_attribute(xml: &[u8], range: &Range<usize>, attribute: &str) -> String {
    let cut = pxml::attr_value_range(xml, range.start, attribute)
        .ok()
        .flatten()
        .and_then(|value| {
            let space = value.start.checked_sub(attribute.len() + 3)?;
            let shaped = xml.get(value.end) == Some(&b'"')
                && xml[value.start - 1] == b'"'
                && xml[value.start - 2] == b'='
                && &xml[space + 1..space + 1 + attribute.len()] == attribute.as_bytes()
                && xml[space].is_ascii_whitespace();
            shaped.then_some(space..value.end + 1)
        })
        .filter(|cut| cut.start >= range.start && cut.end <= range.end);
    match cut {
        Some(cut) => designllm_contracts::sha256(&[&xml[range.start..cut.start], &xml[cut.end..range.end]].concat()),
        None => pxml::range_sha256(xml, range),
    }
}

/// Hash of the bytes at `range`, leaving out each of `cuts` (ranges inside `range`, in document order). The writer
/// rebuilds the cut parts from the slide order, so a change to them is not a change the check reports.
fn region_hash_without_ranges(xml: &[u8], range: &Range<usize>, cuts: &[Range<usize>]) -> String {
    if cuts.is_empty() {
        return pxml::range_sha256(xml, range);
    }
    let mut kept = Vec::with_capacity(range.len());
    let mut at = range.start;
    for cut in cuts {
        if at < cut.start {
            kept.extend_from_slice(&xml[at..cut.start]);
        }
        at = at.max(cut.end);
    }
    kept.extend_from_slice(&xml[at..range.end]);
    designllm_contracts::sha256(&kept)
}

/// Adjust values of the preset geometry of a shape (`a:prstGeom/a:avLst`): each `a:gd` whose formula is `val N`.
fn preset_adjust(sp_pr: XNode<'_, '_>) -> Vec<(String, i64)> {
    let Some(av) = child(sp_pr, NS_A, "prstGeom").and_then(|g| child(g, NS_A, "avLst")) else { return Vec::new() };
    elements(av).into_iter()
        .filter(|gd| is_el(*gd, NS_A, "gd"))
        .filter_map(|gd| {
            let name = gd.attribute("name")?;
            let value = gd.attribute("fmla")?.strip_prefix("val ")?.trim().parse::<i64>().ok()?;
            Some((name.to_string(), value))
        })
        .collect()
}

/// The byte ranges of the slide lists (`p14:sldIdLst`) inside the section lists of a presentation extension list.
fn section_slide_lists(ext_list: XNode<'_, '_>, offset: usize) -> Vec<Range<usize>> {
    ext_list
        .descendants()
        .filter(|n| is_el(*n, NS_P14, "sldIdLst") && n.parent_element().is_some_and(|p| is_el(p, NS_P14, "section")))
        .map(|n| span(n, offset))
        .collect()
}

impl PartCtx<'_> {
    /// An opaque region whose hash leaves out one modelled attribute (see `region_hash_without_attribute`).
    pub fn push_region_without_attribute(&mut self, anchor: &str, node: XNode<'_, '_>, attribute: &str) {
        let range = span(node, self.offset);
        let sha256 = region_hash_without_attribute(self.xml, &range, attribute);
        self.regions.push(OpaqueRegion { part: self.part.to_string(), anchor: anchor.to_string(), sha256 });
    }

    // Inherited normAutofit may expand a self-closing bodyPr. Keep unknown attributes and child XML
    // under preservation while the model verifies the anchor, mode and both scale attributes.
    fn push_shrink_body(&mut self, anchor: String, body: XNode<'_, '_>) {
        let mut kept = Vec::new();
        let mut keep = |r: Range<usize>| kept.extend_from_slice(&self.xml[r.start + self.offset..r.end + self.offset]);
        for attr in body.attributes().filter(|a| a.namespace().is_some() || a.name() != "anchor") {
            keep(attr.range());
        }
        for item in body.children() {
            if is_el(item, NS_A, "normAutofit") {
                for attr in item.attributes().filter(|a| a.namespace().is_some() || !matches!(a.name(), "fontScale" | "lnSpcReduction")) {
                    keep(attr.range());
                }
                for extra in item.children() {
                    keep(extra.range());
                }
            } else {
                keep(item.range());
            }
        }
        self.regions.push(OpaqueRegion { part: self.part.to_string(), anchor, sha256: designllm_contracts::sha256(&kept) });
    }

    pub fn push_region(&mut self, anchor: &str, node: XNode<'_, '_>) {
        self.regions.push(OpaqueRegion {
            part: self.part.to_string(),
            anchor: anchor.to_string(),
            sha256: pxml::range_sha256(self.xml, &span(node, self.offset)),
        });
    }

    /// An opaque region whose hash leaves out `cuts` (see `region_hash_without_ranges`).
    pub fn push_region_without(&mut self, anchor: &str, node: XNode<'_, '_>, cuts: &[Range<usize>]) {
        let range = span(node, self.offset);
        let sha256 = region_hash_without_ranges(self.xml, &range, cuts);
        self.regions.push(OpaqueRegion { part: self.part.to_string(), anchor: anchor.to_string(), sha256 });
    }

    pub fn diagnose(&mut self, code: &str, message: impl Into<String>, node_id: Option<String>) {
        self.diagnostics.push(Diagnostic { code: code.to_string(), message: message.into(), node_id, blocking: false, params: Default::default() });
    }
}

/// Occurrence counters for anchors. A segment is `key[occurrence]`, where the occurrence counts earlier
/// siblings with the same key under the same parent anchor.
#[derive(Default)]
pub(crate) struct Anchors {
    counts: BTreeMap<String, usize>,
}

impl Anchors {
    pub fn segment(&mut self, parent: &str, key: &str) -> String {
        let slot = self.counts.entry(format!("{parent}\u{1}{key}")).or_insert(0);
        let occurrence = *slot;
        *slot += 1;
        format!("{key}[{occurrence}]")
    }
}

/// Reads the presentation: presentation-level state, then every slide in order.
pub fn read_presentation(
    package: &Package,
    put: &dyn Fn(&[u8], &str) -> DltResult<AssetRef>,
) -> DltResult<(ReadPresentation, Vec<ReadPage>)> {
    let pres_bytes = package
        .part(ns::PRESENTATION_PART)
        .map_err(|_| malformed("package has no ppt/presentation.xml"))?;
    let pres_rels_bytes = package
        .part(ns::PRESENTATION_RELS_PART)
        .map_err(|_| malformed("presentation relationships are missing"))?;
    let pres_rels = opc::parse_rels(pres_rels_bytes)?;
    let content_types = package
        .part(opc::CONTENT_TYPES_PART)
        .ok()
        .and_then(|bytes| ContentTypes::parse(bytes).ok());

    let (doc, offset) = crate::xmlx::parse(pres_bytes)?;
    let root = doc.root_element();
    if !is_el(root, NS_P, "presentation") {
        return Err(malformed("ppt/presentation.xml root is not p:presentation"));
    }
    let mut pres = PartCtx { part: ns::PRESENTATION_PART, xml: pres_bytes, offset, regions: Vec::new(), diagnostics: Vec::new() };
    pres.regions.extend(rel_regions(ns::PRESENTATION_RELS_PART, &pres_rels));
    let mut anchors = Anchors::default();
    let root_anchor = "p:presentation[0]";
    for node in elements(root) {
        if !is_el(node, NS_P, "sldIdLst") {
            let anchor = format!("{root_anchor}/{}", anchors.segment(root_anchor, &pxml::default_key(node)));
            if is_el(node, NS_P, "extLst") {
                // The slide lists of the section lists follow the slide order, so the writer rebuilds them.
                let cuts = section_slide_lists(node, pres.offset);
                pres.push_region_without(&anchor, node, &cuts);
            } else {
                pres.push_region(&anchor, node);
            }
        }
    }

    let slide_size = {
        let size = child(root, NS_P, "sldSz").ok_or_else(|| malformed("presentation has no sldSz"))?;
        let cx = attr_i64(size, "cx").ok_or_else(|| malformed("sldSz without cx"))?;
        let cy = attr_i64(size, "cy").ok_or_else(|| malformed("sldSz without cy"))?;
        if cx <= 0 || cy <= 0 {
            return Err(malformed("sldSz must be positive"));
        }
        Size { width: cx, height: cy }
    };

    let mut defaults = StyleDefaults::default();
    if let Some(default_style) = child(root, NS_P, "defaultTextStyle") {
        defaults.presentation = read_levels(default_style, NS_A, "lvl", "defRPr");
    }

    // The first slide master supplies the colour map, text styles, and theme.
    let mut theme = Theme::default();
    let mut color_map = ColorMap::default();
    let master_rel = child(root, NS_P, "sldMasterIdLst")
        .and_then(|list| child(list, NS_P, "sldMasterId"))
        .and_then(|entry| entry.attribute((NS_R, "id")))
        .and_then(|id| pres_rels.iter().find(|r| r.id == id));
    match master_rel {
        Some(master_rel) => {
            let master_part = opc::resolve_target(ns::PRESENTATION_PART, &master_rel.target)?;
            let master_bytes = package.part(&master_part).map_err(|_| malformed("slide master part is missing"))?;
            let (master_doc, _) = crate::xmlx::parse(master_bytes)?;
            let master_root = master_doc.root_element();
            if let Some(clr) = child(master_root, NS_P, "clrMap") {
                color_map = ColorMap::from_clr_map(clr);
            }
            if let Some(styles) = child(master_root, NS_P, "txStyles") {
                if let Some(title) = child(styles, NS_P, "titleStyle") {
                    defaults.title = read_levels(title, NS_A, "lvl", "defRPr");
                }
                if let Some(body) = child(styles, NS_P, "bodyStyle") {
                    defaults.body = read_levels(body, NS_A, "lvl", "defRPr");
                }
                if let Some(other) = child(styles, NS_P, "otherStyle") {
                    defaults.other = read_levels(other, NS_A, "lvl", "defRPr");
                }
            }
            let master_rels = match package.part(&opc::rels_part_for(&master_part)) {
                Ok(bytes) => opc::parse_rels(bytes)?,
                Err(_) => Vec::new(),
            };
            match master_rels.iter().find(|r| r.rel_type == ns::REL_THEME) {
                Some(theme_rel) => {
                    let theme_part = opc::resolve_target(&master_part, &theme_rel.target)?;
                    theme = Theme::parse(package.part(&theme_part).map_err(|_| malformed("theme part is missing"))?)?;
                }
                None => pres.diagnose("PPTX_THEME_MISSING", "the slide master names no theme; theme colours are unresolved", None),
            }
        }
        None => pres.diagnose("PPTX_MASTER_MISSING", "the presentation names no slide master", None),
    }

    let notes_master = child(root, NS_P, "notesMasterIdLst")
        .and_then(|list| child(list, NS_P, "notesMasterId"))
        .and_then(|entry| entry.attribute((NS_R, "id")))
        .and_then(|id| pres_rels.iter().find(|r| r.id == id))
        .map(|rel| opc::resolve_target(ns::PRESENTATION_PART, &rel.target))
        .transpose()?;

    let env = Env {
        package,
        content_types: content_types.as_ref(),
        theme: &theme,
        color_map: &color_map,
        defaults: &defaults,
        put,
    };

    // Slide list, in presentation order. Ids must be unique and at least 256; relationship ids must be unique.
    let mut seen_ids = BTreeSet::new();
    let mut seen_rids = BTreeSet::new();
    let mut seen_parts = BTreeSet::new();
    let mut entries: Vec<(u32, String, String)> = Vec::new();
    if let Some(list) = child(root, NS_P, "sldIdLst") {
        for entry in children(list, NS_P, "sldId") {
            let raw = attr_i64(entry, "id").ok_or_else(|| malformed("sldId without id"))?;
            let sld_id = u32::try_from(raw).map_err(|_| malformed("sldId out of range"))?;
            if sld_id < 256 {
                return Err(malformed(format!("sldId {sld_id} is below 256")));
            }
            if !seen_ids.insert(sld_id) {
                return Err(malformed(format!("duplicate sldId {sld_id}")));
            }
            let rid = entry.attribute((NS_R, "id")).ok_or_else(|| malformed("sldId without r:id"))?.to_string();
            if !seen_rids.insert(rid.clone()) {
                return Err(malformed(format!("duplicate slide relationship {rid}")));
            }
            let rel = pres_rels
                .iter()
                .find(|r| r.id == rid)
                .ok_or_else(|| malformed(format!("slide relationship {rid} is missing")))?;
            if rel.rel_type != ns::REL_SLIDE {
                return Err(malformed(format!("relationship {rid} is not a slide")));
            }
            let slide_part = opc::resolve_target(ns::PRESENTATION_PART, &rel.target)?;
            if !seen_parts.insert(slide_part.to_ascii_lowercase()) {
                return Err(malformed(format!("slide part {slide_part} is listed twice")));
            }
            entries.push((sld_id, rid, slide_part));
        }
    }

    let mut pages = Vec::with_capacity(entries.len());
    for (sld_id, rid, slide_part) in entries {
        let slide_bytes = package
            .part(&slide_part)
            .map_err(|_| malformed(format!("slide part {slide_part} is missing")))?;
        let rels = match package.part(&opc::rels_part_for(&slide_part)) {
            Ok(bytes) => opc::parse_rels(bytes)?,
            Err(_) => Vec::new(),
        };
        pages.push(read_slide(&env, sld_id, &rid, &slide_part, slide_bytes, &rels, slide_size)?);
    }

    let presentation = ReadPresentation {
        presentation_part: ns::PRESENTATION_PART.to_string(),
        slide_size,
        notes_master,
        theme,
        color_map,
        defaults,
        opaque: pres.regions,
        diagnostics: pres.diagnostics,
    };
    Ok((presentation, pages))
}

/// Per-slide reading state.
pub(crate) struct SlideCtx<'a, 'b> {
    pub env: &'b Env<'a>,
    pub part: &'b mut PartCtx<'a>,
    pub rels: &'b [Relationship],
    pub page_id: String,
    pub inherit: Inherit<'b>,
}

/// The slide's layout and master roots, for the placeholders the slide inherits from. None when the part is missing.
#[derive(Clone, Copy, Default)]
pub(crate) struct Inherit<'b> {
    pub layout: Option<XNode<'b, 'b>>,
    pub master: Option<XNode<'b, 'b>>,
}

/// Reads one slide and its notes.
fn read_slide(
    env: &Env<'_>,
    sld_id: u32,
    rid: &str,
    part: &str,
    xml: &[u8],
    rels: &[Relationship],
    slide_size: Size,
) -> DltResult<ReadPage> {
    let (doc, offset) = crate::xmlx::parse(xml)?;
    let root = doc.root_element();
    if !is_el(root, NS_P, "sld") {
        return Err(malformed(format!("{part} root is not p:sld")));
    }
    let page_id = format!("slide-{sld_id}");
    let mut pc = PartCtx { part, xml, offset, regions: Vec::new(), diagnostics: Vec::new() };
    let mut anchors = Anchors::default();
    let root_anchor = "p:sld[0]";
    for node in elements(root) {
        if !(is_el(node, NS_P, "cSld") || is_el(node, NS_P, "clrMapOvr")) {
            let anchor = format!("{root_anchor}/{}", anchors.segment(root_anchor, &pxml::default_key(node)));
            pc.push_region(&anchor, node);
        }
    }
    let c_sld = child(root, NS_P, "cSld").ok_or_else(|| malformed(format!("{part} has no cSld")))?;
    let c_sld_anchor = format!("{root_anchor}/p:cSld[0]");
    for node in elements(c_sld) {
        if !is_el(node, NS_P, "spTree") {
            let anchor = format!("{c_sld_anchor}/{}", anchors.segment(&c_sld_anchor, &pxml::default_key(node)));
            pc.push_region(&anchor, node);
        }
    }
    let sp_tree = child(c_sld, NS_P, "spTree").ok_or_else(|| malformed(format!("{part} has no spTree")))?;
    let tree_anchor = format!("{c_sld_anchor}/p:spTree[0]");
    for node in elements(sp_tree) {
        if is_el(node, NS_P, "nvGrpSpPr") || is_el(node, NS_P, "grpSpPr") {
            let anchor = format!("{tree_anchor}/{}", anchors.segment(&tree_anchor, &pxml::default_key(node)));
            pc.push_region(&anchor, node);
        }
    }

    // Embedded OLE preview pictures are not shapes in the slide tree. PowerPoint repeats id 0 on them.
    let mut all_ids = BTreeSet::new();
    let mut max_shape_id = 0u32;
    for node in sp_tree.descendants().filter(|n| is_el(*n, NS_P, "cNvPr")) {
        let id: u32 = node
            .attribute("id")
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| malformed(format!("{part}: cNvPr without a numeric id")))?;
        if id == 0 && node.ancestors().nth(3).is_some_and(|n| is_el(n, NS_P, "oleObj")) {
            continue;
        }
        if !all_ids.insert(id) {
            return Err(malformed(format!("{part}: duplicate shape id {id}")));
        }
        max_shape_id = max_shape_id.max(id);
    }

    let (layout_part, master_part) = inherited_parts(env.package, part, rels);
    let layout_doc = layout_part
        .as_deref()
        .and_then(|name| env.package.part(name).ok())
        .map(crate::xmlx::parse)
        .transpose()?;
    let master_doc = master_part
        .as_deref()
        .and_then(|name| env.package.part(name).ok())
        .map(crate::xmlx::parse)
        .transpose()?;
    let inherit = Inherit {
        layout: layout_doc.as_ref().map(|(doc, _)| doc.root_element()),
        master: master_doc.as_ref().map(|(doc, _)| doc.root_element()),
    };
    // What the slide shows behind its own shapes: its background, then the master's and the layout's graphic shapes. A
    // slide that hides background graphics (`showMasterSp="0"`) shows neither; a layout that hides them hides the master's.
    let layout_root = inherit.layout;
    let master_root = inherit.master;
    let layout_offset = layout_doc.as_ref().map_or(0, |(_, offset)| *offset);
    let master_offset = master_doc.as_ref().map_or(0, |(_, offset)| *offset);
    let mut graphics_notes: Vec<String> = Vec::new();
    let mut display: Vec<DisplayItem> = Vec::new();
    // The background comes from the first of the slide, its layout and its master that has one. A picture in it is
    // resolved through the relationships of the part that holds it.
    let layout_rels = layout_part.as_deref().map(|name| part_rels(env, name)).unwrap_or_default();
    let master_rels = master_part.as_deref().map(|name| part_rels(env, name)).unwrap_or_default();
    let owners: [(Option<XNode<'_, '_>>, &str, &[Relationship]); 3] = [
        (Some(root), part, rels),
        (layout_root, layout_part.as_deref().unwrap_or(part), &layout_rels),
        (master_root, master_part.as_deref().unwrap_or(part), &master_rels),
    ];
    if let Some((bg, owner, owner_rels)) = owners.iter().find_map(|(owner_root, name, owner_rels)| owner_root.and_then(background_element).map(|bg| (bg, *name, *owner_rels))) {
        if let Some(item) = background_picture(env, owner, owner_rels, bg, &page_id, &slide_size) {
            display.push(item);
        } else {
            match background_fill(env, bg, &mut graphics_notes) {
                Some((fill, gradient)) => display.push(backdrop_rectangle(&page_id, &slide_size, fill, gradient)),
                None => pc.diagnose(
                    "PPTX_BACKGROUND_NOT_DRAWN",
                    format!("the background of {part} is kept in the file and not drawn in this release"),
                    None,
                ),
            }
        }
    }
    if !is_off(root, "showMasterSp") {
        let layout_shows_master = !layout_root.is_some_and(|layout| is_off(layout, "showMasterSp"));
        if let (true, Some(name), Some(master)) = (layout_shows_master, master_part.as_deref(), master_root) {
            if let Ok(bytes) = env.package.part(name) {
                let rels = part_rels(env, name);
                display.extend(part_graphics(env, &page_id, name, bytes, master_offset, &rels, master, "master", &mut graphics_notes));
            }
        }
        if let (Some(name), Some(layout)) = (layout_part.as_deref(), layout_root) {
            if let Ok(bytes) = env.package.part(name) {
                let rels = part_rels(env, name);
                display.extend(part_graphics(env, &page_id, name, bytes, layout_offset, &rels, layout, "layout", &mut graphics_notes));
            }
        }
    }
    let mut sc = SlideCtx { env, part: &mut pc, rels, page_id: page_id.clone(), inherit };
    let mut nodes = Vec::new();
    let mut shapes = Vec::new();
    let mut last_node: Option<String> = None;
    for node in elements(sp_tree) {
        if is_el(node, NS_P, "nvGrpSpPr") || is_el(node, NS_P, "grpSpPr") {
            continue;
        }
        let modelled = if is_el(node, NS_P, "sp") {
            read_sp(&mut sc, node, &tree_anchor, &mut anchors)?
        } else if is_el(node, NS_P, "pic") {
            read_pic(&mut sc, node, &tree_anchor, &mut anchors)?
        } else if is_el(node, NS_P, "cxnSp") {
            read_cxn(&mut sc, node, &tree_anchor, &mut anchors)?
        } else {
            None
        };
        match modelled {
            Some(shape) => {
                last_node = Some(shape.node.id.clone());
                nodes.push(shape.node.clone());
                shapes.push(shape);
            }
            None => {
                let anchor = format!("{tree_anchor}/{}", anchors.segment(&tree_anchor, &shape_key(node)));
                if is_el(node, NS_P, "grpSp") {
                    // Save verification covers every byte. Content-only comparison excludes geometry.
                    sc.part.push_region(&format!("{anchor}/groupGeometry"), node);
                    let cuts: Vec<_> = node.descendants().filter(|n| is_el(*n, NS_A, "xfrm")
                        && n.parent_element().is_some_and(|p| is_el(p, NS_P, "grpSpPr") || is_el(p, NS_P, "spPr")))
                        .map(|n| span(n, offset)).collect();
                    sc.part.push_region_without(&anchor, node, &cuts);
                    if let Some(handle) = group_handle(node, &page_id, last_node.clone(), &anchor) {
                        display.push(handle);
                    }
                    group_items(env, &page_id, part, xml, offset, rels, node, Xf::IDENTITY, last_node.clone(), "group", 0, &mut graphics_notes, &mut display);
                } else {
                    sc.part.push_region(&anchor, node);
                }
                if is_el(node, NS_P, "cxnSp") {
                    display.extend(elbow_connector_item(env, &page_id, "connector", node, Xf::IDENTITY, last_node.clone()));
                }
                if is_el(node, NS_P, "graphicFrame") && node.descendants().any(|n| is_el(n, NS_DGM, "relIds")) {
                    match smartart_items(env, &page_id, part, rels, node, last_node.clone()) {
                        Some(items) => display.extend(items),
                        None => sc.part.diagnose(
                            "PPTX_SMARTART_NOT_DRAWN",
                            format!("the SmartArt graphic in {part} is kept in the file and not drawn in this release"),
                            None,
                        ),
                    }
                }
                let native_frame = is_el(node, NS_P, "graphicFrame") && node.descendants().any(|n|
                    is_el(n, NS_A, "tbl") || is_el(n, "http://schemas.openxmlformats.org/drawingml/2006/chart", "chart"));
                if !native_frame {
                    let message = format!("{} in {part} is preserved and is not editable in this release", pxml::default_key(node));
                    sc.part.diagnose("PPTX_UNMODELLED_OBJECT", message, None);
                }
            }
        }
    }

    if !graphics_notes.is_empty() {
        pc.diagnose(
            "PPTX_LAYOUT_GRAPHICS_NOT_DRAWN",
            format!("some background or graphic shapes of {part}, its layout or its master are drawn approximately or not at all"),
            None,
        );
    }
    let notes = read_notes(env, rels, part, &mut pc.diagnostics)?;
    let notes_text = notes.as_ref().map(|n| n.text.clone()).unwrap_or_default();
    let notes_part = notes.as_ref().map(|n| n.part.clone());
    let mut opaque = pc.regions;
    opaque.extend(rel_regions(&opc::rels_part_for(part), rels));
    if let Some(n) = &notes {
        opaque.extend(n.opaque.iter().cloned());
    }
    Ok(ReadPage {
        page: Page { nodes, notes: notes_text, ..Page::new(page_id, slide_size) },
        map: PageMap {
            kind: KIND_PAGE.to_string(),
            origin: ORIGIN_SOURCE.to_string(),
            part: part.to_string(),
            sld_id,
            rel_id: rid.to_string(),
            notes_part,
            max_shape_id,
            copy_of: None,
            hidden: is_off(root, "show"),
            display,
        },
        shapes,
        relationships: rels.to_vec(),
        notes: notes.map(|n| ReadNotes { part: n.part, text: n.text, rich: n.rich, body: n.body }),
        opaque,
        diagnostics: pc.diagnostics,
    })
}

/// A notes read result, with the opaque regions of the notes part.
struct NotesRead {
    part: String,
    text: String,
    rich: RichText,
    body: Option<ShapeSpans>,
    opaque: Vec<OpaqueRegion>,
}

/// Reads the notes slide that a slide relationship names, if any.
fn read_notes(env: &Env<'_>, rels: &[Relationship], slide_part: &str, diagnostics: &mut Vec<Diagnostic>) -> DltResult<Option<NotesRead>> {
    let Some(rel) = rels.iter().find(|r| r.rel_type == ns::REL_NOTES_SLIDE) else {
        return Ok(None);
    };
    let part = opc::resolve_target(slide_part, &rel.target)?;
    let bytes = match env.package.part(&part) {
        Ok(bytes) => bytes,
        Err(_) => {
            diagnostics.push(Diagnostic {
                code: "PPTX_NOTES_MISSING".into(),
                message: format!("notes part {part} is missing"),
                node_id: None,
                blocking: false,
                params: Default::default(),
            });
            return Ok(None);
        }
    };
    let (doc, offset) = crate::xmlx::parse(bytes)?;
    let root = doc.root_element();
    if !is_el(root, NS_P, "notes") {
        return Err(malformed(format!("{part} root is not p:notes")));
    }
    let mut pc = PartCtx { part: &part, xml: bytes, offset, regions: Vec::new(), diagnostics: Vec::new() };
    let mut anchors = Anchors::default();
    let root_anchor = "p:notes[0]";
    for node in elements(root) {
        if !(is_el(node, NS_P, "cSld") || is_el(node, NS_P, "clrMapOvr")) {
            let anchor = format!("{root_anchor}/{}", anchors.segment(root_anchor, &pxml::default_key(node)));
            pc.push_region(&anchor, node);
        }
    }
    let c_sld = child(root, NS_P, "cSld").ok_or_else(|| malformed(format!("{part} has no cSld")))?;
    let c_anchor = format!("{root_anchor}/p:cSld[0]");
    for node in elements(c_sld) {
        if !is_el(node, NS_P, "spTree") {
            let anchor = format!("{c_anchor}/{}", anchors.segment(&c_anchor, &pxml::default_key(node)));
            pc.push_region(&anchor, node);
        }
    }
    let tree = child(c_sld, NS_P, "spTree").ok_or_else(|| malformed(format!("{part} has no spTree")))?;
    let tree_anchor = format!("{c_anchor}/p:spTree[0]");
    let mut body: Option<ShapeSpans> = None;
    let mut text = String::new();
    let mut rich_notes = RichText::default();
    let plain_levels = TextLevels::default();
    for node in elements(tree) {
        if is_el(node, NS_P, "sp") && body.is_none() && is_body_placeholder(node) {
            let tx = child(node, NS_P, "txBody").ok_or_else(|| malformed("notes body placeholder has no txBody"))?;
            let mut notes = Vec::new();
            let (rich, paragraphs) = read_text_body(tx, &mut pc, &plain_levels, env, &mut notes)?;
            text = rich.plain();
            rich_notes = rich;
            body = Some(ShapeSpans {
                element: span(node, offset),
                sp_pr: child(node, NS_P, "spPr").map(|n| span(n, offset)),
                tx_body: Some(span(tx, offset)),
                paragraphs,
                ..ShapeSpans::default()
            });
        } else if is_el(node, NS_P, "nvGrpSpPr") || is_el(node, NS_P, "grpSpPr") {
            let anchor = format!("{tree_anchor}/{}", anchors.segment(&tree_anchor, &pxml::default_key(node)));
            pc.push_region(&anchor, node);
        } else {
            let anchor = format!("{tree_anchor}/{}", anchors.segment(&tree_anchor, &shape_key(node)));
            pc.push_region(&anchor, node);
        }
    }
    diagnostics.append(&mut pc.diagnostics);
    Ok(Some(NotesRead { part: part.clone(), text, rich: rich_notes, body, opaque: pc.regions }))
}

/// Preservation regions for relationships the writer does not manage. Each region hashes the canonical relationship.
pub(crate) fn rel_regions(rels_part: &str, rels: &[Relationship]) -> Vec<OpaqueRegion> {
    rels.iter()
        .filter(|r| !ns::is_managed_rel_type(&r.rel_type))
        .map(|r| OpaqueRegion {
            part: rels_part.to_string(),
            anchor: format!("Relationships/Relationship#{}", r.id),
            sha256: designllm_contracts::sha256(format!("{}|{}|{}|{}", r.id, r.rel_type, r.target, r.external).as_bytes()),
        })
        .collect()
}

/// Preservation regions for the non-modelled parts of a shape's non-visual properties. Children of `p:nvSpPr`
/// (or its picture and connector counterparts) are recorded whole, except `p:cNvPr`. For `p:cNvPr`, each child
/// (for example `a:extLst`) and each namespaced attribute is recorded separately, so a change is located precisely.
fn record_nv(pc: &mut PartCtx<'_>, shape_anchor: &str, nv: XNode<'_, '_>) {
    let nv_anchor = format!("{shape_anchor}/{}[0]", pxml::default_key(nv));
    let mut local = Anchors::default();
    for node in elements(nv) {
        if is_el(node, NS_P, "cNvPr") {
            let cnv_anchor = format!("{nv_anchor}/p:cNvPr[0]");
            record_attributes(pc, &cnv_anchor, node);
            for inner in elements(node) {
                let anchor = format!("{cnv_anchor}/{}", local.segment(&cnv_anchor, &pxml::default_key(inner)));
                pc.push_region(&anchor, inner);
            }
        } else {
            let anchor = format!("{nv_anchor}/{}", local.segment(&nv_anchor, &pxml::default_key(node)));
            pc.push_region(&anchor, node);
        }
    }
}

/// One preservation region per namespaced attribute of `node`. The hashed text is `prefix:name="value"`, with the
/// prefix the element uses for that namespace, so the bytes match the saved attribute.
fn record_attributes(pc: &mut PartCtx<'_>, anchor: &str, node: XNode<'_, '_>) {
    for attr in node.attributes() {
        let Some(uri) = attr.namespace() else { continue };
        let prefix = node
            .ancestors()
            .filter(|n| n.is_element())
            .flat_map(|n| n.namespaces())
            .find(|ns| ns.uri() == uri)
            .and_then(|ns| ns.name().map(str::to_string));
        let text = match prefix {
            Some(p) => format!("{p}:{}=\"{}\"", attr.name(), attr.value()),
            None => format!("{}=\"{}\"", attr.name(), attr.value()),
        };
        pc.regions.push(OpaqueRegion {
            part: pc.part.to_string(),
            anchor: format!("{anchor}/@{{{uri}}}{}", attr.name()),
            sha256: designllm_contracts::sha256(text.as_bytes()),
        });
    }
}

fn is_body_placeholder(sp: XNode<'_, '_>) -> bool {
    child(sp, NS_P, "nvSpPr")
        .and_then(|nv| child(nv, NS_P, "nvPr"))
        .and_then(|nvpr| child(nvpr, NS_P, "ph"))
        .map(|ph| ph.attribute("type") == Some("body"))
        .unwrap_or(false)
}

/// Key used in anchors. Shape-like elements include their `cNvPr/@id` so that anchors survive sibling changes.
fn shape_key(node: XNode<'_, '_>) -> String {
    let base = pxml::default_key(node);
    let nv = ["nvSpPr", "nvPicPr", "nvCxnSpPr", "nvGrpSpPr", "nvGraphicFramePr"]
        .iter()
        .find_map(|name| child(node, NS_P, name));
    match nv.and_then(|nv| child(nv, NS_P, "cNvPr")).and_then(|c| c.attribute("id")) {
        Some(id) => format!("{base}#{id}"),
        None => base,
    }
}

/// Reads `lvl1pPr..lvl9pPr` of a list-style container and returns the defaults for each level.
fn read_levels(list: XNode<'_, '_>, ns: &str, level_prefix: &str, run_tag: &str) -> [LevelDefaults; 9] {
    let mut out: [LevelDefaults; 9] = Default::default();
    for (index, slot) in out.iter_mut().enumerate() {
        let name = format!("{level_prefix}{}pPr", index + 1);
        if let Some(level) = child(list, ns, &name) {
            *slot = level_defaults(level, run_tag);
        }
    }
    out
}

fn level_defaults(level: XNode<'_, '_>, run_tag: &str) -> LevelDefaults {
    let mut out = LevelDefaults::default();
    if let Some(algn) = level.attribute("algn") {
        out.align = Some(align_name(algn).to_string());
    }
    out.margin_left = attr_i64(level, "marL");
    out.indent = attr_i64(level, "indent");
    out.margin_right = attr_i64(level, "marR");
    out.bullet = bullet_of(level);
    out.line_spacing = child(level, NS_A, "lnSpc").and_then(spacing_of);
    out.space_before = child(level, NS_A, "spcBef").and_then(spacing_of);
    out.space_after = child(level, NS_A, "spcAft").and_then(spacing_of);
    out.bullet_color = child(level, NS_A, "buClr").and_then(first_color_child);
    out.bullet_font = child(level, NS_A, "buFont").and_then(|f| f.attribute("typeface")).map(str::to_string);
    out.bullet_size_pct = child(level, NS_A, "buSzPct").and_then(|p| attr_i64(p, "val"));
    out.start_at = child(level, NS_A, "buAutoNum").and_then(|a| attr_i64(a, "startAt"));
    if let Some(rpr) = child(level, NS_A, run_tag) {
        out.size = attr_i64(rpr, "sz");
        out.bold = bool_attr(rpr, "b");
        out.italic = bool_attr(rpr, "i");
        out.latin = child(rpr, NS_A, "latin").and_then(|l| l.attribute("typeface")).map(str::to_string);
        out.color = child(rpr, NS_A, "solidFill").and_then(|f| f.children().find(|c| c.is_element())).and_then(parse_color_element);
    }
    out
}

/// Maps `a:pPr/@algn` to the model's alignment names.
pub fn align_name(value: &str) -> &'static str {
    match value {
        "ctr" => "center",
        "r" => "right",
        "just" | "justLow" | "thaiDist" => "justify",
        "dist" => "distributed",
        _ => "left",
    }
}

/// Reverse of [`align_name`], for writing `a:pPr/@algn`.
pub fn align_attr(name: &str) -> &'static str {
    match name {
        "center" => "ctr",
        "right" => "r",
        "justify" => "just",
        "distributed" => "dist",
        _ => "l",
    }
}

/// Text inheritance context for one text body: its own list style, the master layer for its placeholder
/// type, and the font colour from its style reference.
#[derive(Clone, Debug, Default)]
pub(crate) struct TextLevels {
    pub shape: [LevelDefaults; 9],
    pub master: [LevelDefaults; 9],
    pub style_font: Option<ColorSpec>,
}

fn master_layer<'a>(defaults: &'a StyleDefaults, placeholder: Option<&str>) -> &'a [LevelDefaults; 9] {
    match placeholder {
        Some("title") | Some("ctrTitle") => &defaults.title,
        Some("body") | Some("subTitle") | Some("obj") => &defaults.body,
        _ => &defaults.other,
    }
}

/// The layout part of a slide and the master part of that layout, by relationship. A missing part gives None.
fn inherited_parts(package: &Package, slide_part: &str, rels: &[Relationship]) -> (Option<String>, Option<String>) {
    let layout = rels
        .iter()
        .find(|r| r.rel_type == ns::REL_SLIDE_LAYOUT)
        .and_then(|r| opc::resolve_target(slide_part, &r.target).ok());
    let master = layout.as_deref().and_then(|layout_part| {
        let layout_rels = opc::parse_rels(package.part(&opc::rels_part_for(layout_part)).ok()?).ok()?;
        layout_rels
            .iter()
            .find(|r| r.rel_type == ns::REL_SLIDE_MASTER)
            .and_then(|r| opc::resolve_target(layout_part, &r.target).ok())
    });
    (layout, master)
}

/// The `p:ph` element of a placeholder shape.
fn placeholder_of<'b>(sp: XNode<'b, 'b>) -> Option<XNode<'b, 'b>> {
    child(child(child(sp, NS_P, "nvSpPr")?, NS_P, "nvPr")?, NS_P, "ph")
}

/// The `a:bodyPr` of a shape's text body.
fn body_pr_of<'b>(sp: XNode<'b, 'b>) -> Option<XNode<'b, 'b>> {
    child(child(sp, NS_P, "txBody")?, NS_A, "bodyPr")
}

/// The `a:lstStyle` of a shape's text body, read as text levels.
fn list_style_of(sp: XNode<'_, '_>) -> Option<[LevelDefaults; 9]> {
    child(child(sp, NS_P, "txBody")?, NS_A, "lstStyle").map(|l| read_levels(l, NS_A, "lvl", "defRPr"))
}

/// The `p:sp` on a layout or master that a slide placeholder inherits from. A slide placeholder with an `idx` matches
/// the shape with that `idx`; one without matches by `type`, where an absent `type` is `obj`.
fn find_placeholder<'b>(root: XNode<'b, 'b>, slide_ph: XNode<'_, '_>) -> Option<XNode<'b, 'b>> {
    let sp_tree = child(child(root, NS_P, "cSld")?, NS_P, "spTree")?;
    let idx = slide_ph.attribute("idx");
    let kind = slide_ph.attribute("type").unwrap_or("obj");
    elements(sp_tree).into_iter().filter(|sp| is_el(*sp, NS_P, "sp")).find(|sp| {
        let Some(ph) = placeholder_of(*sp) else { return false };
        match idx {
            Some(idx) => ph.attribute("idx").unwrap_or("0") == idx,
            None => ph.attribute("type").unwrap_or("obj") == kind,
        }
    })
}

/// The kind of a placeholder for inheritance. An absent `type` is `obj`, and `obj` and `subTitle` take the master's
/// `body`; `ctrTitle` takes its `title`.
fn placeholder_kind(ph: XNode<'_, '_>) -> String {
    match ph.attribute("type").unwrap_or("obj") {
        "obj" | "subTitle" => "body".to_string(),
        "ctrTitle" => "title".to_string(),
        other => other.to_string(),
    }
}

/// The master's placeholder that a layout placeholder inherits from: the same kind, with the same `idx` preferred when
/// the master has more than one of that kind.
fn find_master_placeholder<'b>(root: XNode<'b, 'b>, layout_ph: XNode<'_, '_>) -> Option<XNode<'b, 'b>> {
    let sp_tree = child(child(root, NS_P, "cSld")?, NS_P, "spTree")?;
    let kind = placeholder_kind(layout_ph);
    let idx = layout_ph.attribute("idx");
    let same_kind: Vec<XNode<'b, 'b>> = elements(sp_tree)
        .into_iter()
        .filter(|sp| is_el(*sp, NS_P, "sp"))
        .filter(|sp| placeholder_of(*sp).is_some_and(|ph| placeholder_kind(ph) == kind))
        .collect();
    same_kind
        .iter()
        .copied()
        .find(|sp| idx.is_some() && placeholder_of(*sp).and_then(|ph| ph.attribute("idx")) == idx)
        .or_else(|| same_kind.first().copied())
}

/// True when a boolean attribute is written off (`0` or `false`). A slide, layout, or master without the attribute
/// shows its graphics and is not hidden.
fn is_off(node: XNode<'_, '_>, attribute: &str) -> bool {
    matches!(node.attribute(attribute), Some("0") | Some("false"))
}

/// `upper` fields win over `lower`, one field at a time.
fn over(upper: &LevelDefaults, lower: &LevelDefaults) -> LevelDefaults {
    LevelDefaults {
        size: upper.size.or(lower.size),
        color: upper.color.clone().or_else(|| lower.color.clone()),
        latin: upper.latin.clone().or_else(|| lower.latin.clone()),
        bold: upper.bold.or(lower.bold),
        italic: upper.italic.or(lower.italic),
        align: upper.align.clone().or_else(|| lower.align.clone()),
        margin_left: upper.margin_left.or(lower.margin_left),
        indent: upper.indent.or(lower.indent),
        margin_right: upper.margin_right.or(lower.margin_right),
        bullet: upper.bullet.clone().or_else(|| lower.bullet.clone()),
        line_spacing: upper.line_spacing.or(lower.line_spacing),
        space_before: upper.space_before.or(lower.space_before),
        space_after: upper.space_after.or(lower.space_after),
        bullet_color: upper.bullet_color.clone().or_else(|| lower.bullet_color.clone()),
        bullet_font: upper.bullet_font.clone().or_else(|| lower.bullet_font.clone()),
        bullet_size_pct: upper.bullet_size_pct.or(lower.bullet_size_pct),
        start_at: upper.start_at.or(lower.start_at),
    }
}

/// Text levels a placeholder inherits below its own list style. `layers` are ordered from the highest priority (the
/// layout placeholder) to the lowest (the master placeholder), and `base` is the master's text style for its type.
fn inherited_levels(layers: &[Option<[LevelDefaults; 9]>], base: &[LevelDefaults; 9]) -> [LevelDefaults; 9] {
    std::array::from_fn(|level| {
        layers.iter().rev().fold(base[level].clone(), |below, layer| match layer {
            Some(levels) => over(&levels[level], &below),
            None => below,
        })
    })
}

/// Body properties of a shape, with the layout's and the master's as fallbacks, attribute by attribute.
fn body_map_inherited(candidates: &[Option<XNode<'_, '_>>], notes: &mut Vec<String>) -> BodyMap {
    let bodies: Vec<XNode<'_, '_>> = candidates.iter().flatten().copied().collect();
    if bodies.is_empty() {
        return BodyMap::default();
    }
    let mut map = BodyMap::default();
    for (index, name) in ["lIns", "tIns", "rIns", "bIns"].iter().enumerate() {
        if let Some(v) = bodies.iter().find_map(|b| attr_i64(*b, name)) {
            map.insets[index] = v;
        }
    }
    map.anchor = match bodies.iter().find_map(|b| b.attribute("anchor")) {
        Some("ctr") => "ctr".into(),
        Some("b") => "b".into(),
        _ => "t".into(),
    };
    map.wrap_square = bodies.iter().find_map(|b| b.attribute("wrap")).map_or(true, |wrap| wrap != "none");
    // An explicit mode also overrides any scale inherited from the layout or master.
    for &body in &bodies {
        if let Some(auto) = child(body, NS_A, "normAutofit") {
            map.shrink_fit = true;
            map.font_scale = auto.attribute("fontScale").and_then(|v| v.parse::<u32>().ok()).unwrap_or(100_000).min(100_000);
            map.line_reduction = auto.attribute("lnSpcReduction").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0).min(100_000);
            break;
        }
        map.shape_fit = child(body, NS_A, "spAutoFit").is_some();
        if map.shape_fit || child(body, NS_A, "noAutofit").is_some() {
            break;
        }
    }
    if bodies.iter().find_map(|b| b.attribute("vert")).is_some_and(|v| v != "horz") {
        notes.push("vertical_text_not_rendered".into());
    }
    map
}

fn read_sp(sc: &mut SlideCtx<'_, '_>, sp: XNode<'_, '_>, tree_anchor: &str, anchors: &mut Anchors) -> DltResult<Option<ReadShape>> {
    let env = sc.env;
    let Some(nv) = child(sp, NS_P, "nvSpPr") else { return Ok(None) };
    let Some(c_nv) = child(nv, NS_P, "cNvPr") else { return Ok(None) };
    let Some(id) = c_nv.attribute("id").and_then(|v| v.parse::<u32>().ok()) else { return Ok(None) };
    let Some(sp_pr) = child(sp, NS_P, "spPr") else { return Ok(None) };
    // A placeholder without its own geometry inherits it from the layout placeholder, then from the master's.
    let slide_ph = child(nv, NS_P, "nvPr").and_then(|nvpr| child(nvpr, NS_P, "ph"));
    let layout_sp = slide_ph.and_then(|ph| sc.inherit.layout.and_then(|root| find_placeholder(root, ph)));
    // A layout placeholder inherits from the master by kind, so the master is searched with the layout's placeholder
    // (or the slide's, when the layout has none). Matching by `idx` would miss footer and slide-number placeholders.
    let master_sp = layout_sp
        .and_then(placeholder_of)
        .or(slide_ph)
        .and_then(|ph| sc.inherit.master.and_then(|root| find_master_placeholder(root, ph)));
    let inherited_pr: Vec<XNode<'_, '_>> = [layout_sp, master_sp].into_iter().flatten().filter_map(|s| child(s, NS_P, "spPr")).collect();
    let geometry = |tag: &str| child(sp_pr, NS_A, tag).or_else(|| inherited_pr.iter().find_map(|pr| child(*pr, NS_A, tag)));
    let Some(xfrm) = geometry("xfrm") else { return Ok(None) };
    let (Some(off), Some(ext)) = (child(xfrm, NS_A, "off"), child(xfrm, NS_A, "ext")) else { return Ok(None) };
    // A vector path is read only in its canonical form (see `editable`). Any other custom geometry stays opaque.
    let custom_path = match child(sp_pr, NS_A, "custGeom") {
        Some(geometry) => match editable::read_custom_geometry(geometry) {
            Some(path) => Some(path),
            None => return Ok(None),
        },
        None => None,
    };
    let prst = match custom_path {
        Some(_) => "custGeom",
        None => {
            let Some(prst) = geometry("prstGeom").and_then(|g| g.attribute("prst")) else { return Ok(None) };
            prst
        }
    };
    let (Some(x), Some(y), Some(cx), Some(cy)) = (attr_i64(off, "x"), attr_i64(off, "y"), attr_i64(ext, "cx"), attr_i64(ext, "cy")) else {
        return Ok(None);
    };
    let shape_anchor = format!("{tree_anchor}/{}", anchors.segment(tree_anchor, &format!("p:sp#{id}")));
    let ph_element = child(nv, NS_P, "nvPr").and_then(|nvpr| child(nvpr, NS_P, "ph"));
    let placeholder = ph_element.map(|ph| ph.attribute("type").unwrap_or("obj").to_string());
    let placeholder_idx = ph_element.map(|ph| attr_i64(ph, "idx").and_then(|v| u32::try_from(v).ok()).unwrap_or(0));
    let placeholder_sz = ph_element.and_then(|ph| ph.attribute("sz")).map(str::to_string);
    let text_box = child(nv, NS_P, "cNvSpPr").and_then(|c| bool_attr(c, "txBox")).unwrap_or(false);
    let mut notes: Vec<String> = Vec::new();
    let rotation = attr_i64(xfrm, "rot").unwrap_or(0);
    let flip_h = bool_attr(xfrm, "flipH").unwrap_or(false);
    let flip_v = bool_attr(xfrm, "flipV").unwrap_or(false);

    let style_ref = child(sp, NS_P, "style");
    let style_fill = style_ref.and_then(|s| style_fill_of(env, s));
    let style_line = style_ref.and_then(|s| style_line_of(env, s));
    let style_font = style_ref
        .and_then(|s| child(s, NS_A, "fontRef"))
        .and_then(|f| f.children().find(|c| c.is_element()))
        .and_then(parse_color_element);

    let direct = direct_fill(sp_pr);
    let fill_span = direct.map(|(node, _)| span(node, offset_of(sc)));
    let gradient = match direct {
        Some((node, "gradFill")) => direct_gradient_of(env, node, &mut notes),
        Some(_) => None,
        None => style_ref.and_then(|s| style_gradient_of(env, s, &mut notes)),
    };
    // A gradient node keeps its first stop as the solid fill, so the shape counts as filled; the gradient is drawn over it.
    let fill = match (&gradient, direct) {
        (Some(gradient), _) => gradient.stops[0].color.clone(),
        (None, Some((node, kind))) => fill_string(env, node, kind, &mut notes),
        (None, None) => style_fill.unwrap_or_else(|| "none".to_string()),
    };
    let ln = child(sp_pr, NS_A, "ln");
    let (stroke, stroke_width) = line_of(env, ln, style_line.as_ref(), &mut notes);
    let (read_start, unknown_head_end, has_head_end, custom_head_end_size) = line_end_of(ln, "headEnd", "head", &mut notes);
    let (read_end, unknown_tail_end, has_tail_end, custom_tail_end_size) = line_end_of(ln, "tailEnd", "tail", &mut notes);

    let tx = child(sp, NS_P, "txBody");
    let body_pr = tx.and_then(|t| child(t, NS_A, "bodyPr"));
    let mut body = body_map_inherited(&[body_pr, layout_sp.and_then(body_pr_of), master_sp.and_then(body_pr_of)], &mut notes);
    let levels = TextLevels {
        shape: tx.and_then(|t| child(t, NS_A, "lstStyle")).map(|l| read_levels(l, NS_A, "lvl", "defRPr")).unwrap_or_default(),
        master: inherited_levels(
            &[layout_sp.and_then(list_style_of), master_sp.and_then(list_style_of)],
            master_layer(env.defaults, placeholder.as_deref()),
        ),
        style_font,
    };
    let (rich, paragraph_spans) = match tx {
        Some(t) => read_text_body(t, sc.part, &levels, env, &mut notes)?,
        None => (RichText::default(), Vec::new()),
    };
    let line_geometry = matches!(prst, "line" | "straightConnector1");
    if line_geometry && (text_box || !rich.plain().is_empty()) {
        // A line carrying text cannot be represented by the Line node without dropping its text body; keep the whole
        // shape opaque so its geometry, endpoints, and text survive same-format saves unchanged.
        return Ok(None);
    }
    if custom_path.is_some() && (text_box || !rich.plain().is_empty()) {
        // A vector path carries no text in this release, so a path with text stays opaque.
        return Ok(None);
    }
    let kind = if text_box {
        NodeKind::Text
    } else if custom_path.is_some() {
        NodeKind::Path
    } else if prst == "ellipse" {
        NodeKind::Ellipse
    } else if line_geometry {
        NodeKind::Line
    } else {
        NodeKind::Rectangle
    };
    // A gradient is kept on the kinds the writer and the guard carry it on. On a text box or a line the fill stays
    // unsupported, as before the gradient was read.
    let (gradient, fill) = match gradient {
        Some(_) if !matches!(kind, NodeKind::Rectangle | NodeKind::Ellipse | NodeKind::Path) => (None, "unsupported:gradFill".to_string()),
        other => (other, fill),
    };
    // An outer shadow is modelled on a rectangle or ellipse node, whatever its preset outline (a rounded rectangle or a
    // star too): the renderer draws the outline's shadow. Any other effect list, and a shadow in a form that
    // `read_effect_list` does not accept, stays opaque.
    let effect_list = child(sp_pr, NS_A, "effectLst");
    let modelled_effect = match (kind, effect_list) {
        (NodeKind::Rectangle | NodeKind::Ellipse, Some(list)) => {
            editable::read_effect_list(list).map(|shadows| (list, shadows))
        }
        _ => None,
    };
    let (effect_span, shadows) = match modelled_effect {
        Some((list, shadows)) => (Some(span(list, offset_of(sc))), shadows),
        None => (None, Vec::new()),
    };
    if effect_list.is_some() && effect_span.is_none() {
        // The effect list stays as written, so its shadow cannot be edited. The report says so.
        sc.part.diagnose(
            "PPTX_EFFECT_NOT_EDITABLE",
            format!("the effect list of {}:{id} is kept as written and is not editable in this release", sc.page_id),
            Some(format!("{}:{id}", sc.page_id)),
        );
    }
    let line_markers_mapped = kind == NodeKind::Line;
    if (has_head_end || has_tail_end) && !line_markers_mapped {
        notes.push("line_end_marker_on_non_line_shape_preserved_not_editable".into());
    }
    if custom_head_end_size || custom_tail_end_size {
        notes.push("line_end_marker_size_preview_approximate".into());
    }
    let first_para = tx.and_then(|t| child(t, NS_A, "p"));
    let level = first_para.and_then(|p| child(p, NS_A, "pPr")).and_then(|p| attr_i64(p, "lvl")).unwrap_or(0).clamp(0, 8) as usize;
    let end_run = first_para.and_then(|p| child(p, NS_A, "endParaRPr"));
    let empty_style = run_style_for(end_run, level, &levels, env, &mut Vec::new());
    if body.shape_fit && end_run.is_some() {
        body.end_font_size = Some(empty_style.font_size);
    }
    let first_style = rich
        .paragraphs
        .iter()
        .flat_map(|p| p.units.iter())
        .find_map(|u| u.style().cloned())
        .unwrap_or(empty_style);
    let mut node_style = Style {
        font_family: first_style.font_family,
        font_size: first_style.font_size,
        color: first_style.color,
        fill,
        gradient,
        stroke,
        stroke_width,
        stroke_start: line_markers_mapped.then_some(read_start).flatten(),
        stroke_end: line_markers_mapped.then_some(read_end).flatten(),
        bold: first_style.bold,
        italic: first_style.italic,
        // A text box has no outline in the model, so its dash is not read: a deck with a dashed text box still opens.
        stroke_dash: if kind == NodeKind::Text { None } else { stroke_dash_of(ln) },
        vertical_align: vertical_align_of(body_pr),
        align: rich.paragraphs.first().map(|p| p.props.align.clone()).unwrap_or_else(|| "left".into()),
        shadows,
        ..Style::default()
    };
    if custom_path.is_some() {
        // A vector path has no text, so its text fields take the `Style` defaults, not the deck's text defaults. The guard
        // refuses any other value on a path, and a path read from a deck must be saveable again.
        let base = Style::default();
        node_style.font_family = base.font_family;
        node_style.font_size = base.font_size;
        node_style.color = base.color;
        node_style.bold = base.bold;
        node_style.italic = base.italic;
        node_style.align = base.align;
    }

    // Unmodelled children and attributes of the shape: everything the writer never rewrites is hashed.
    let mut local = Anchors::default();
    record_attributes(sc.part, &shape_anchor, sp);
    for node in elements(sp) {
        if is_el(node, NS_P, "nvSpPr") {
            record_nv(sc.part, &shape_anchor, node);
        } else if is_el(node, NS_P, "spPr") {
            let base = format!("{shape_anchor}/p:spPr[0]");
            record_attributes(sc.part, &base, node);
            for inner in elements(node) {
                let modelled = is_el(inner, NS_A, "xfrm")
                    || is_el(inner, NS_A, "ln")
                    || direct_fill_kind(inner).is_some()
                    || (effect_span.is_some() && is_el(inner, NS_A, "effectLst"));
                if !modelled {
                    let anchor = format!("{base}/{}", local.segment(&base, &pxml::default_key(inner)));
                    sc.part.push_region(&anchor, inner);
                }
            }
        } else if is_el(node, NS_P, "txBody") {
            let base = format!("{shape_anchor}/p:txBody[0]");
            for inner in elements(node) {
                if is_el(inner, NS_A, "bodyPr") || is_el(inner, NS_A, "lstStyle") {
                    let anchor = format!("{base}/{}", local.segment(&base, &pxml::default_key(inner)));
                    if is_el(inner, NS_A, "bodyPr") && body.shrink_fit {
                        sc.part.push_shrink_body(anchor, inner);
                    } else if is_el(inner, NS_A, "bodyPr") {
                        // The anchor is modelled in `BodyMap`, so a vertical alignment change is not an unmodelled change.
                        sc.part.push_region_without_attribute(&anchor, inner, "anchor");
                    } else {
                        sc.part.push_region(&anchor, inner);
                    }
                }
            }
        } else {
            let anchor = format!("{shape_anchor}/{}", local.segment(&shape_anchor, &shape_key(node)));
            sc.part.push_region(&anchor, node);
        }
    }

    // Spans address this part's bytes, so only the slide's own geometry has them. An inherited xfrm lives in the layout.
    let own_xfrm = child(sp_pr, NS_A, "xfrm");
    let own_off = own_xfrm.and_then(|x| child(x, NS_A, "off"));
    let own_ext = own_xfrm.and_then(|x| child(x, NS_A, "ext"));
    let spans = ShapeSpans {
        element: span(sp, offset_of(sc)),
        xfrm: own_xfrm.map(|n| span(n, offset_of(sc))),
        off: own_off.map(|n| span(n, offset_of(sc))),
        ext: own_ext.map(|n| span(n, offset_of(sc))),
        sp_pr: Some(span(sp_pr, offset_of(sc))),
        ph: ph_element.map(|ph| span(ph, offset_of(sc))),
        fill: fill_span,
        ln: ln.map(|n| span(n, offset_of(sc))),
        tx_body: tx.map(|n| span(n, offset_of(sc))),
        paragraphs: paragraph_spans,
        effect_list: effect_span,
    };
    let map = ShapeMap {
        kind: KIND_SHAPE.to_string(),
        origin: ORIGIN_SOURCE.to_string(),
        cnvpr_id: id,
        geometry: prst.to_string(),
        adjust: preset_adjust(sp_pr),
        text_box,
        has_text_body: tx.is_some(),
        paragraphs: rich.to_parts().1,
        body,
        media_part: None,
        rel_id: None,
        flip_h,
        flip_v,
        rotation,
        arrow: has_head_end || has_tail_end,
        unmapped_head_end: unknown_head_end || (!line_markers_mapped && has_head_end),
        unmapped_tail_end: unknown_tail_end || (!line_markers_mapped && has_tail_end),
        custom_head_end_size,
        custom_tail_end_size,
        placeholder,
        placeholder_idx,
        placeholder_sz,
        render_notes: notes,
        anchor: shape_anchor,
    };
    let node = Node {
        id: format!("{}:{id}", sc.page_id),
        kind,
        bounds: Rect { x, y, width: cx, height: cy },
        text: rich.plain(),
        style: node_style,
        asset: None,
        children: vec![],
        layout: None,
        interactions: vec![],
        variants: BTreeMap::new(),
        ext: NodeExt { path: custom_path, rotation_millidegrees: rotation_millidegrees(rotation), flip_h, flip_v, ..NodeExt::default() },
    };
    Ok(Some(ReadShape { node, map, spans }))
}

/// The `p:bg` element of a slide, layout, or master, when it has one.
fn background_element<'b>(root: XNode<'b, 'b>) -> Option<XNode<'b, 'b>> {
    child(child(root, NS_P, "cSld")?, NS_P, "bg")
}

/// A picture background (`a:blipFill` in the `bgPr` of a `p:bg`), stretched over the slide as a display item. A tiled
/// picture is stretched too. `None` when the fill is not a picture or the picture cannot be read.
fn background_picture(env: &Env<'_>, part: &str, rels: &[Relationship], bg: XNode<'_, '_>, page_id: &str, size: &Size) -> Option<DisplayItem> {
    let blip_fill = child(child(bg, NS_P, "bgPr")?, NS_A, "blipFill")?;
    let embed = child(blip_fill, NS_A, "blip")?.attribute((NS_R, "embed"))?;
    let rel = rels.iter().find(|r| r.id == embed && r.rel_type == ns::REL_IMAGE && !r.external)?;
    let media_part = opc::resolve_target(part, &rel.target).ok()?;
    let bytes = env.package.part(&media_part).ok()?;
    let extension = media_part.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let extension_mime = ns::mime_for_extension(&extension)?;
    let declared = env.content_types.and_then(|ct| ct.content_type_for(&media_part)).map(str::to_string);
    let mime = match declared.as_deref() {
        Some(d) if d.starts_with("image/") => d.to_string(),
        _ => extension_mime.to_string(),
    };
    if mime != extension_mime || !ns::magic_matches(&mime, bytes) {
        return None;
    }
    let asset = (env.put)(bytes, &mime).ok()?;
    let bounds = Rect { x: 0, y: 0, width: size.width, height: size.height };
    let mut node = display_node(format!("{page_id}:background"), NodeKind::Image, bounds, String::new(), Style::default(), NodeExt::default());
    node.asset = Some(asset);
    Some(DisplayItem { after: None, node, map: display_map("background", "rect", Vec::new()) })
}

/// The fill of a `p:bg`: a solid `bgPr` fill, a linear gradient (drawn over its first stop colour), or a `bgRef` with its
/// colour. Any other fill is not drawn, and `None` says so.
fn background_fill(env: &Env<'_>, bg: XNode<'_, '_>, notes: &mut Vec<String>) -> Option<(String, Option<designllm_contracts::Gradient>)> {
    if let Some(pr) = child(bg, NS_P, "bgPr") {
        let (fill, kind) = direct_fill(pr)?;
        if kind == "gradFill" {
            let gradient = direct_gradient_of(env, fill, notes)?;
            let first = gradient.stops.first()?.color.clone();
            return Some((first, Some(gradient)));
        }
        let value = fill_string(env, fill, kind, notes);
        return (!value.starts_with("unsupported:")).then_some((value, None));
    }
    let style = child(bg, NS_P, "bgRef")?;
    if style.attribute("idx") != Some("1001") {
        notes.push("background_style_drawn_as_solid".into());
    }
    let spec = style.children().find(|c| c.is_element()).and_then(parse_color_element)?;
    resolve_hex(env, &spec, None, notes).map(|colour| (colour, None))
}

/// A node for a display-only shape. It has no source element, so it is never edited or written back.
fn display_node(id: String, kind: NodeKind, bounds: Rect, text: String, style: Style, ext: NodeExt) -> Node {
    Node { id, kind, bounds, text, style, asset: None, children: vec![], layout: None, interactions: vec![], variants: BTreeMap::new(), ext }
}

/// The mapping of a display-only shape. `anchor` names the part it was read from.
fn display_map(anchor: &str, geometry: &str, adjust: Vec<(String, i64)>) -> ShapeMap {
    ShapeMap {
        kind: KIND_SHAPE.to_string(),
        origin: ORIGIN_SOURCE.to_string(),
        cnvpr_id: 0,
        geometry: geometry.to_string(),
        adjust,
        text_box: false,
        has_text_body: false,
        paragraphs: Vec::new(),
        body: BodyMap::default(),
        media_part: None,
        rel_id: None,
        flip_h: false,
        flip_v: false,
        rotation: 0,
        arrow: false,
        unmapped_head_end: false,
        unmapped_tail_end: false,
        custom_head_end_size: false,
        custom_tail_end_size: false,
        placeholder: None,
        placeholder_idx: None,
        placeholder_sz: None,
        render_notes: Vec::new(),
        anchor: anchor.to_string(),
    }
}

/// The slide's background as a display item: a slide-sized rectangle with no outline, drawn behind every node. A gradient
/// background is drawn over the fill, which is its first stop colour.
fn backdrop_rectangle(page_id: &str, size: &Size, fill: String, gradient: Option<designllm_contracts::Gradient>) -> DisplayItem {
    let style = Style { fill, gradient, stroke: "none".into(), stroke_width: 0, ..Style::default() };
    let bounds = Rect { x: 0, y: 0, width: size.width, height: size.height };
    let node = display_node(format!("{page_id}:background"), NodeKind::Rectangle, bounds, String::new(), style, NodeExt::default());
    DisplayItem { after: None, node, map: display_map("background", "rect", Vec::new()) }
}

/// The relationships of a part. Empty when the part has none.
fn part_rels(env: &Env<'_>, part: &str) -> Vec<Relationship> {
    env.package.part(&opc::rels_part_for(part)).ok().and_then(|bytes| opc::parse_rels(bytes).ok()).unwrap_or_default()
}

/// The part a relationship of `part` points to, by relationship id.
fn rel_target(rels: &[Relationship], id: &str, part: &str) -> Option<String> {
    let rel = rels.iter().find(|r| r.id == id && !r.external)?;
    opc::resolve_target(part, &rel.target).ok()
}

/// The display-only graphic shapes of a layout or master: its shapes that are not placeholders, and the children of its
/// groups. They are read against a scratch part, so their regions and diagnostics are dropped. `notes` records a group
/// transform that is not applied.
#[allow(clippy::too_many_arguments)]
fn part_graphics(
    env: &Env<'_>,
    page_id: &str,
    part: &str,
    xml: &[u8],
    offset: usize,
    rels: &[Relationship],
    root: XNode<'_, '_>,
    origin: &str,
    notes: &mut Vec<String>,
) -> Vec<DisplayItem> {
    let Some(sp_tree) = child(root, NS_P, "cSld").and_then(|c| child(c, NS_P, "spTree")) else { return Vec::new() };
    let mut scratch = PartCtx { part, xml, offset, regions: Vec::new(), diagnostics: Vec::new() };
    let mut sc = SlideCtx { env, part: &mut scratch, rels, page_id: page_id.to_string(), inherit: Inherit::default() };
    let mut anchors = Anchors::default();
    let tree_anchor = format!("{origin}/p:spTree[0]");
    let mut items = Vec::new();
    for node in elements(sp_tree) {
        let read = if is_el(node, NS_P, "sp") {
            let placeholder = child(node, NS_P, "nvSpPr").and_then(|nv| child(nv, NS_P, "nvPr")).and_then(|p| child(p, NS_P, "ph"));
            if placeholder.is_some() {
                None
            } else {
                read_sp(&mut sc, node, &tree_anchor, &mut anchors).ok().flatten()
            }
        } else if is_el(node, NS_P, "pic") {
            read_pic(&mut sc, node, &tree_anchor, &mut anchors).ok().flatten()
        } else if is_el(node, NS_P, "cxnSp") {
            read_cxn(&mut sc, node, &tree_anchor, &mut anchors).ok().flatten()
        } else {
            None
        };
        if is_el(node, NS_P, "grpSp") {
            group_items(env, page_id, part, xml, offset, rels, node, Xf::IDENTITY, None, origin, 0, notes, &mut items);
        }
        if read.is_none() && is_el(node, NS_P, "cxnSp") {
            items.extend(elbow_connector_item(env, page_id, origin, node, Xf::IDENTITY, None));
        }
        if let Some(shape) = read {
            let mut display_node = shape.node;
            display_node.id = format!("{page_id}:{origin}:{}", shape.map.cnvpr_id);
            items.push(DisplayItem { after: None, node: display_node, map: shape.map });
        }
    }
    items
}

/// Group transforms map centres by an affine matrix. PowerPoint reports the unrotated extent
/// and the child's own flip flags separately from its resulting slide angle.
#[derive(Debug, Clone, Copy)]
struct Xf {
    xx: f64, xy: f64, tx: f64,
    yx: f64, yy: f64, ty: f64,
    sx: f64, sy: f64,
    rotation: i64,
    flip_h: bool, flip_v: bool,
}

impl Xf {
    const IDENTITY: Xf = Xf {
        xx: 1.0, xy: 0.0, tx: 0.0, yx: 0.0, yy: 1.0, ty: 0.0,
        sx: 1.0, sy: 1.0, rotation: 0, flip_h: false, flip_v: false,
    };

    fn angle(self, rotation: i64) -> i64 {
        let inner = rotation.rem_euclid(21_600_000);
        (self.rotation + if self.flip_h != self.flip_v { -inner } else { inner }).rem_euclid(21_600_000)
    }

    fn after(self, inner: Xf) -> Xf {
        Xf {
            xx: self.xx * inner.xx + self.xy * inner.yx,
            xy: self.xx * inner.xy + self.xy * inner.yy,
            tx: self.xx * inner.tx + self.xy * inner.ty + self.tx,
            yx: self.yx * inner.xx + self.yy * inner.yx,
            yy: self.yx * inner.xy + self.yy * inner.yy,
            ty: self.yx * inner.tx + self.yy * inner.ty + self.ty,
            sx: self.sx * inner.sx, sy: self.sy * inner.sy,
            rotation: self.angle(inner.rotation),
            flip_h: self.flip_h ^ inner.flip_h, flip_v: self.flip_v ^ inner.flip_v,
        }
    }

    fn rect(self, r: Rect) -> Rect {
        let x = r.x as f64 + r.width as f64 / 2.0;
        let y = r.y as f64 + r.height as f64 / 2.0;
        let width = self.sx * r.width as f64;
        let height = self.sy * r.height as f64;
        Rect {
            x: (self.xx * x + self.xy * y + self.tx - width / 2.0).round() as i64,
            y: (self.yx * x + self.yy * y + self.ty - height / 2.0).round() as i64,
            width: width.round() as i64,
            height: height.round() as i64,
        }
    }

    fn place(self, node: &mut Node, map: &mut ShapeMap) {
        node.bounds = self.rect(node.bounds);
        map.rotation = self.angle(map.rotation);
        node.ext.rotation_millidegrees = rotation_millidegrees(map.rotation);
        map.flip_h ^= self.flip_h;
        map.flip_v ^= self.flip_v;
    }
}

pub(crate) fn frame(xfrm: XNode<'_, '_>, off: &str, ext: &str) -> Option<Rect> {
    let off = child(xfrm, NS_A, off)?;
    let ext = child(xfrm, NS_A, ext)?;
    Some(Rect {
        x: attr_i64(off, "x")?, y: attr_i64(off, "y")?,
        width: attr_i64(ext, "cx")?, height: attr_i64(ext, "cy")?,
    })
}

fn group_handle(group: XNode<'_, '_>, page: &str, after: Option<String>, anchor: &str) -> Option<DisplayItem> {
    let nv = child(child(group, NS_P, "nvGrpSpPr")?, NS_P, "cNvPr")?;
    let xfrm = child(child(group, NS_P, "grpSpPr")?, NS_A, "xfrm")?;
    let mut map = display_map(anchor, "group", vec![]);
    map.cnvpr_id = nv.attribute("id")?.parse().ok()?;
    map.rotation = attr_i64(xfrm, "rot").unwrap_or(0);
    map.flip_h = bool_attr(xfrm, "flipH").unwrap_or(false);
    map.flip_v = bool_attr(xfrm, "flipV").unwrap_or(false);
    let ext = NodeExt { rotation_millidegrees: rotation_millidegrees(map.rotation), flip_h: map.flip_h, flip_v: map.flip_v, ..Default::default() };
    let node = display_node(format!("{page}:group:{}", map.cnvpr_id), NodeKind::Group, frame(xfrm, "off", "ext")?, String::new(), Style::default(), ext);
    Some(DisplayItem { after, node, map })
}

fn group_transform(group: XNode<'_, '_>) -> Option<Xf> {
    let Some(xfrm) = child(group, NS_P, "grpSpPr").and_then(|p| child(p, NS_A, "xfrm")) else { return Some(Xf::IDENTITY) };
    let rotation = attr_i64(xfrm, "rot").unwrap_or(0).rem_euclid(21_600_000);
    let flip_h = bool_attr(xfrm, "flipH").unwrap_or(false);
    let flip_v = bool_attr(xfrm, "flipV").unwrap_or(false);
    let Rect { x, y, width: cx, height: cy } = frame(xfrm, "off", "ext")?;
    let Rect { x: ch_x, y: ch_y, width: ch_cx, height: ch_cy } = frame(xfrm, "chOff", "chExt")?;
    let sx = if ch_cx != 0 { cx as f64 / ch_cx as f64 } else { 1.0 };
    let sy = if ch_cy != 0 { cy as f64 / ch_cy as f64 } else { 1.0 };
    let (sin, cos) = (rotation as f64 / 60_000.0).to_radians().sin_cos();
    let dx = if flip_h { -sx } else { sx };
    let dy = if flip_v { -sy } else { sy };
    let (xx, xy, yx, yy) = (cos * dx, -sin * dy, sin * dx, cos * dy);
    let u = ch_x as f64 + ch_cx as f64 / 2.0;
    let v = ch_y as f64 + ch_cy as f64 / 2.0;
    let tx = x as f64 + cx as f64 / 2.0 - xx * u - xy * v;
    let ty = y as f64 + cy as f64 / 2.0 - yx * u - yy * v;
    Some(Xf { xx, xy, tx, yx, yy, ty, sx, sy, rotation, flip_h, flip_v })
}

/// Group shapes nested deeper than this are not drawn. Real decks nest a handful of levels; the limit keeps a crafted
/// file from exhausting the stack, since each level is one call of `group_items`.
const MAX_GROUP_DEPTH: usize = 64;

/// The display-only drawing of the children of a group shape (`p:grpSp`), placed by the group's transform. `parent` maps
/// the group's own parent space onto the slide. The children are drawn after the node `after`. They are read against a
/// scratch part, so their regions and diagnostics are dropped; the group itself stays opaque in the file, and its
/// display items are never written back. Nested groups are drawn the same way, up to `MAX_GROUP_DEPTH` levels (`depth`
/// counts the groups around this one); deeper ones stay opaque and undrawn, and `notes` records that.
#[allow(clippy::too_many_arguments)]
fn group_items(
    env: &Env<'_>,
    page_id: &str,
    part: &str,
    xml: &[u8],
    offset: usize,
    rels: &[Relationship],
    group: XNode<'_, '_>,
    parent: Xf,
    after: Option<String>,
    origin: &str,
    depth: usize,
    notes: &mut Vec<String>,
    out: &mut Vec<DisplayItem>,
) {
    if depth >= MAX_GROUP_DEPTH {
        notes.push("group_nesting_too_deep".into());
        return;
    }
    let Some(own) = group_transform(group) else { return };
    let inner = parent.after(own);
    let mut scratch = PartCtx { part, xml, offset, regions: Vec::new(), diagnostics: Vec::new() };
    let mut sc = SlideCtx { env, part: &mut scratch, rels, page_id: page_id.to_string(), inherit: Inherit::default() };
    let mut anchors = Anchors::default();
    let tree_anchor = format!("{origin}/p:grpSp[0]");
    for node in elements(group) {
        if is_el(node, NS_P, "grpSp") {
            group_items(env, page_id, part, xml, offset, rels, node, inner, after.clone(), origin, depth + 1, notes, out);
            continue;
        }
        let read = if is_el(node, NS_P, "sp") {
            read_sp(&mut sc, node, &tree_anchor, &mut anchors).ok().flatten()
        } else if is_el(node, NS_P, "pic") {
            read_pic(&mut sc, node, &tree_anchor, &mut anchors).ok().flatten()
        } else if is_el(node, NS_P, "cxnSp") {
            read_cxn(&mut sc, node, &tree_anchor, &mut anchors).ok().flatten()
        } else {
            None
        };
        match read {
            Some(mut shape) => {
                let mut item = shape.node;
                inner.place(&mut item, &mut shape.map);
                item.id = format!("{page_id}:{origin}:{}", shape.map.cnvpr_id);
                out.push(DisplayItem { after: after.clone(), node: item, map: shape.map });
            }
            None => out.extend(elbow_connector_item(env, page_id, origin, node, inner, after.clone())),
        }
    }
}

/// A connector that is not a straight line (`bentConnector2` to `5`, `curvedConnector2` to `5`). Its geometry is the
/// preset's, and its ends come from the line, so it is drawn as a display-only preset shape. The connector stays opaque
/// in the file. `None` for any other shape. `xf` maps its space to the slide.
fn elbow_connector_item(
    env: &Env<'_>,
    page_id: &str,
    origin: &str,
    cxn: XNode<'_, '_>,
    xf: Xf,
    after: Option<String>,
) -> Option<DisplayItem> {
    let id = child(cxn, NS_P, "nvCxnSpPr").and_then(|nv| child(nv, NS_P, "cNvPr")).and_then(|c| c.attribute("id"))?;
    let sp_pr = child(cxn, NS_P, "spPr")?;
    let xfrm = child(sp_pr, NS_A, "xfrm")?;
    let prst = child(sp_pr, NS_A, "prstGeom").and_then(|g| g.attribute("prst"))?;
    if !(prst.starts_with("bentConnector") || prst.starts_with("curvedConnector")) {
        return None;
    }
    let (off, ext) = (child(xfrm, NS_A, "off")?, child(xfrm, NS_A, "ext")?);
    let raw = Rect { x: attr_i64(off, "x")?, y: attr_i64(off, "y")?, width: attr_i64(ext, "cx")?, height: attr_i64(ext, "cy")? };
    let mut notes = Vec::new();
    let ln = child(sp_pr, NS_A, "ln");
    let style_line = child(cxn, NS_P, "style").and_then(|s| style_line_of(env, s));
    let (stroke, stroke_width) = line_of(env, ln, style_line.as_ref(), &mut notes);
    let (stroke_start, _, _, _) = line_end_of(ln, "headEnd", "head", &mut notes);
    let (stroke_end, _, _, _) = line_end_of(ln, "tailEnd", "tail", &mut notes);
    let style = Style {
        fill: "none".into(),
        stroke,
        stroke_width,
        stroke_start,
        stroke_end,
        stroke_dash: stroke_dash_of(ln),
        ..Style::default()
    };
    let rotation = attr_i64(xfrm, "rot").unwrap_or(0);
    let flip_h = bool_attr(xfrm, "flipH").unwrap_or(false);
    let flip_v = bool_attr(xfrm, "flipV").unwrap_or(false);
    let ext_fields = NodeExt { rotation_millidegrees: rotation_millidegrees(rotation), flip_h, flip_v, ..NodeExt::default() };
    let mut node = display_node(format!("{page_id}:{origin}:{id}"), NodeKind::Rectangle, raw, String::new(), style, ext_fields);
    let mut map = display_map(&format!("{origin}/p:cxnSp[{id}]"), prst, preset_adjust(sp_pr));
    map.flip_h = flip_h;
    map.flip_v = flip_v;
    map.rotation = rotation;
    xf.place(&mut node, &mut map);
    map.render_notes = notes;
    Some(DisplayItem { after, node, map })
}

/// The display-only drawing of a SmartArt graphic frame: the shapes of the pre-rendered drawing that its data part names
/// (`dsp:dataModelExt`), placed on the frame. The frame itself stays opaque. The shapes are drawn after the node `after`,
/// the slide's last modelled node before the frame. `None` when the drawing cannot be found or read.
fn smartart_items(
    env: &Env<'_>,
    page_id: &str,
    part: &str,
    rels: &[Relationship],
    frame: XNode<'_, '_>,
    after: Option<String>,
) -> Option<Vec<DisplayItem>> {
    let frame_id = child(frame, NS_P, "nvGraphicFramePr").and_then(|nv| child(nv, NS_P, "cNvPr")).and_then(|c| c.attribute("id")).unwrap_or("0");
    let data_rid = frame.descendants().find(|n| is_el(*n, NS_DGM, "relIds"))?.attribute((NS_R, "dm"))?;
    let data_part = rel_target(rels, data_rid, part)?;
    let (data_doc, _) = crate::xmlx::parse(env.package.part(&data_part).ok()?).ok()?;
    let drawing_rid = data_doc.descendants().find(|n| is_el(*n, NS_DSP, "dataModelExt"))?.attribute("relId")?;
    let drawing_part = rel_target(rels, drawing_rid, part)?;
    let drawing_xml = env.package.part(&drawing_part).ok()?;
    let (drawing_doc, drawing_offset) = crate::xmlx::parse(drawing_xml).ok()?;
    let sp_tree = child(drawing_doc.root_element(), NS_DSP, "spTree")?;
    let frame_off = child(child(frame, NS_P, "xfrm")?, NS_A, "off")?;
    let (frame_x, frame_y) = (attr_i64(frame_off, "x")?, attr_i64(frame_off, "y")?);
    let mut scratch = PartCtx { part: drawing_part.as_str(), xml: drawing_xml, offset: drawing_offset, regions: Vec::new(), diagnostics: Vec::new() };
    let mut items = Vec::new();
    for (index, sp) in elements(sp_tree).into_iter().filter(|n| is_el(*n, NS_DSP, "sp")).enumerate() {
        let Some(sp_pr) = child(sp, NS_DSP, "spPr") else { continue };
        let Some(xfrm) = child(sp_pr, NS_A, "xfrm") else { continue };
        let (Some(off), Some(ext)) = (child(xfrm, NS_A, "off"), child(xfrm, NS_A, "ext")) else { continue };
        let (Some(x), Some(y), Some(cx), Some(cy)) = (attr_i64(off, "x"), attr_i64(off, "y"), attr_i64(ext, "cx"), attr_i64(ext, "cy")) else {
            continue;
        };
        let mut notes: Vec<String> = Vec::new();
        if child(sp_pr, NS_A, "custGeom").is_some() {
            notes.push("smartart_custom_geometry_drawn_as_rectangle".into());
        }
        let prst = child(sp_pr, NS_A, "prstGeom").and_then(|g| g.attribute("prst")).unwrap_or("rect");
        let style_ref = child(sp, NS_DSP, "style");
        let style_fill = style_ref.and_then(|s| style_fill_of(env, s));
        let fill = match direct_fill(sp_pr) {
            Some((node, kind)) => fill_string(env, node, kind, &mut notes),
            None => style_fill.unwrap_or_else(|| "none".to_string()),
        };
        let ln = child(sp_pr, NS_A, "ln");
        let style_line = style_ref.and_then(|s| style_line_of(env, s));
        let (stroke, stroke_width) = line_of(env, ln, style_line.as_ref(), &mut notes);
        let rotation = attr_i64(xfrm, "rot").unwrap_or(0);
        let flip_h = bool_attr(xfrm, "flipH").unwrap_or(false);
        let flip_v = bool_attr(xfrm, "flipV").unwrap_or(false);
        let tx = child(sp, NS_DSP, "txBody");
        let body_pr = tx.and_then(|t| child(t, NS_A, "bodyPr"));
        let body = body_map_inherited(&[body_pr], &mut notes);
        let levels = TextLevels {
            shape: tx.and_then(|t| child(t, NS_A, "lstStyle")).map(|l| read_levels(l, NS_A, "lvl", "defRPr")).unwrap_or_default(),
            master: master_layer(env.defaults, None).clone(),
            // The shape style's font colour (`a:fontRef`) applies to text that sets no colour of its own.
            style_font: style_ref.and_then(|s| child(s, NS_A, "fontRef")).and_then(|f| f.children().find(|c| c.is_element())).and_then(parse_color_element),
        };
        let rich = match tx {
            Some(t) => read_text_body(t, &mut scratch, &levels, env, &mut notes).map(|(rich, _)| rich).unwrap_or_default(),
            None => RichText::default(),
        };
        let default_run = run_style_for(None, 0, &levels, env, &mut Vec::new());
        let first_style = rich.paragraphs.iter().flat_map(|p| p.units.iter()).find_map(|u| u.style().cloned()).unwrap_or(default_run);
        let style = Style {
            font_family: first_style.font_family,
            font_size: first_style.font_size,
            color: first_style.color,
            fill,
            stroke,
            stroke_width,
            bold: first_style.bold,
            italic: first_style.italic,
            vertical_align: vertical_align_of(body_pr),
            align: rich.paragraphs.first().map(|p| p.props.align.clone()).unwrap_or_else(|| "left".into()),
            ..Style::default()
        };
        let kind = if prst == "ellipse" { NodeKind::Ellipse } else { NodeKind::Rectangle };
        let bounds = Rect { x: frame_x + x, y: frame_y + y, width: cx, height: cy };
        let ext = NodeExt { rotation_millidegrees: rotation_millidegrees(rotation), flip_h, flip_v, ..NodeExt::default() };
        let id = format!("{page_id}:smartart:{frame_id}:{index}");
        // The text is set in the text rectangle of the shape (`dsp:txXfrm`), which is not always the shape's box.
        let text_rect = child(sp, NS_DSP, "txXfrm").and_then(|t| {
            let (o, e) = (child(t, NS_A, "off")?, child(t, NS_A, "ext")?);
            Some(Rect { x: frame_x + attr_i64(o, "x")?, y: frame_y + attr_i64(o, "y")?, width: attr_i64(e, "cx")?, height: attr_i64(e, "cy")? })
        });
        match text_rect {
            Some(text_box) if tx.is_some() && text_box != bounds => {
                let shape_node = display_node(id.clone(), kind, bounds, String::new(), style.clone(), ext);
                let mut shape_map = display_map(&drawing_part, prst, preset_adjust(sp_pr));
                shape_map.flip_h = flip_h;
                shape_map.flip_v = flip_v;
                shape_map.rotation = rotation;
                items.push(DisplayItem { after: after.clone(), node: shape_node, map: shape_map });
                let text_style = Style { fill: "none".into(), stroke: "none".into(), stroke_width: 0, ..style };
                let text_node = display_node(format!("{id}:text"), NodeKind::Rectangle, text_box, rich.plain(), text_style, NodeExt::default());
                let mut text_map = display_map(&drawing_part, "rect", Vec::new());
                text_map.has_text_body = true;
                text_map.paragraphs = rich.to_parts().1;
                text_map.body = body;
                text_map.render_notes = notes;
                items.push(DisplayItem { after: after.clone(), node: text_node, map: text_map });
            }
            _ => {
                let node = display_node(id, kind, bounds, rich.plain(), style, ext);
                let mut map = display_map(&drawing_part, prst, preset_adjust(sp_pr));
                map.has_text_body = tx.is_some();
                map.paragraphs = rich.to_parts().1;
                map.body = body;
                map.flip_h = flip_h;
                map.flip_v = flip_v;
                map.rotation = rotation;
                map.render_notes = notes;
                items.push(DisplayItem { after: after.clone(), node, map });
            }
        }
    }
    Some(items)
}

/// `a:xfrm/@rot` (60000ths of a degree) as `NodeExt.rotation_millidegrees`; `None` when there is no rotation.
fn rotation_millidegrees(rot: i64) -> Option<i32> {
    (rot != 0).then(|| (rot / 60) as i32)
}

fn offset_of(sc: &SlideCtx<'_, '_>) -> usize {
    sc.part.offset
}

fn read_pic(sc: &mut SlideCtx<'_, '_>, pic: XNode<'_, '_>, tree_anchor: &str, anchors: &mut Anchors) -> DltResult<Option<ReadShape>> {
    let env = sc.env;
    let Some(nv) = child(pic, NS_P, "nvPicPr") else { return Ok(None) };
    let Some(c_nv) = child(nv, NS_P, "cNvPr") else { return Ok(None) };
    let Some(id) = c_nv.attribute("id").and_then(|v| v.parse::<u32>().ok()) else { return Ok(None) };
    let Some(blip_fill) = child(pic, NS_P, "blipFill") else { return Ok(None) };
    let Some(blip) = child(blip_fill, NS_A, "blip") else { return Ok(None) };
    let Some(embed) = blip.attribute((NS_R, "embed")) else { return Ok(None) };
    let Some(rel) = sc.rels.iter().find(|r| r.id == embed && r.rel_type == ns::REL_IMAGE) else { return Ok(None) };
    if rel.external {
        return Ok(None);
    }
    let media_part = opc::resolve_target(sc.part.part, &rel.target)?;
    let Ok(bytes) = env.package.part(&media_part) else { return Ok(None) };
    let extension = media_part.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    let Some(extension_mime) = ns::mime_for_extension(&extension) else { return Ok(None) };
    let declared = env.content_types.and_then(|ct| ct.content_type_for(&media_part)).map(str::to_string);
    let mime = match declared.as_deref() {
        Some(d) if d.starts_with("image/") => d.to_string(),
        _ => extension_mime.to_string(),
    };
    if mime != extension_mime || !ns::magic_matches(&mime, bytes) {
        return Ok(None);
    }
    let Some(sp_pr) = child(pic, NS_P, "spPr") else { return Ok(None) };
    let Some(xfrm) = child(sp_pr, NS_A, "xfrm") else { return Ok(None) };
    let (Some(off), Some(ext)) = (child(xfrm, NS_A, "off"), child(xfrm, NS_A, "ext")) else { return Ok(None) };
    let (Some(x), Some(y), Some(cx), Some(cy)) = (attr_i64(off, "x"), attr_i64(off, "y"), attr_i64(ext, "cx"), attr_i64(ext, "cy")) else {
        return Ok(None);
    };
    let mut notes = Vec::new();
    let src_rect = child(blip_fill, NS_A, "srcRect");
    let crop = match (src_rect, picture_pixel_size(bytes)) {
        (Some(src), Some(size)) => picture_crop(src, size),
        _ => None,
    };
    if crop.is_none() && src_rect.is_some_and(|src| src.attributes().any(|a| a.value().trim() != "0")) {
        notes.push("crop_not_rendered".into());
    }
    let rotation = attr_i64(xfrm, "rot").unwrap_or(0);
    let asset = (env.put)(bytes, &mime)?;
    let shape_anchor = format!("{tree_anchor}/{}", anchors.segment(tree_anchor, &format!("p:pic#{id}")));
    let mut local = Anchors::default();
    record_nv(sc.part, &shape_anchor, nv);
    sc.part.push_region(&format!("{shape_anchor}/{}", local.segment(&shape_anchor, "p:blipFill")), blip_fill);
    record_attributes(sc.part, &shape_anchor, pic);
    for node in elements(pic) {
        if is_el(node, NS_P, "nvPicPr") || is_el(node, NS_P, "blipFill") {
            continue;
        }
        if is_el(node, NS_P, "spPr") {
            let base = format!("{shape_anchor}/p:spPr[0]");
            record_attributes(sc.part, &base, node);
            for inner in elements(node) {
                if !is_el(inner, NS_A, "xfrm") {
                    let anchor = format!("{base}/{}", local.segment(&base, &pxml::default_key(inner)));
                    sc.part.push_region(&anchor, inner);
                }
            }
        } else {
            sc.part.push_region(&format!("{shape_anchor}/{}", local.segment(&shape_anchor, &pxml::default_key(node))), node);
        }
    }
    let spans = ShapeSpans {
        element: span(pic, offset_of(sc)),
        xfrm: Some(span(xfrm, offset_of(sc))),
        off: Some(span(off, offset_of(sc))),
        ext: Some(span(ext, offset_of(sc))),
        sp_pr: Some(span(sp_pr, offset_of(sc))),
        ..ShapeSpans::default()
    };
    let map = ShapeMap {
        kind: KIND_PICTURE.to_string(),
        origin: ORIGIN_SOURCE.to_string(),
        cnvpr_id: id,
        geometry: child(sp_pr, NS_A, "prstGeom").and_then(|g| g.attribute("prst")).unwrap_or("rect").to_string(),
        adjust: Vec::new(),
        text_box: false,
        has_text_body: false,
        paragraphs: vec![],
        body: BodyMap::default(),
        media_part: Some(media_part),
        rel_id: Some(embed.to_string()),
        flip_h: bool_attr(xfrm, "flipH").unwrap_or(false),
        flip_v: bool_attr(xfrm, "flipV").unwrap_or(false),
        rotation,
        arrow: false,
        unmapped_head_end: false,
        unmapped_tail_end: false,
        custom_head_end_size: false,
        custom_tail_end_size: false,
        placeholder: None,
        placeholder_idx: None,
        placeholder_sz: None,
        render_notes: notes,
        anchor: shape_anchor,
    };
    let node = Node {
        id: format!("{}:{id}", sc.page_id),
        kind: NodeKind::Image,
        bounds: Rect { x, y, width: cx, height: cy },
        text: String::new(),
        style: Style::default(),
        asset: Some(asset),
        children: vec![],
        layout: None,
        interactions: vec![],
        variants: BTreeMap::new(),
        ext: designllm_contracts::NodeExt {
            image_crop_pixel_rect: crop,
            rotation_millidegrees: rotation_millidegrees(rotation),
            flip_h: bool_attr(xfrm, "flipH").unwrap_or(false),
            flip_v: bool_attr(xfrm, "flipV").unwrap_or(false),
            ..Default::default()
        },
    };
    Ok(Some(ReadShape { node, map, spans }))
}

fn read_cxn(sc: &mut SlideCtx<'_, '_>, cxn: XNode<'_, '_>, tree_anchor: &str, anchors: &mut Anchors) -> DltResult<Option<ReadShape>> {
    let env = sc.env;
    let Some(nv) = child(cxn, NS_P, "nvCxnSpPr") else { return Ok(None) };
    let Some(c_nv) = child(nv, NS_P, "cNvPr") else { return Ok(None) };
    let Some(id) = c_nv.attribute("id").and_then(|v| v.parse::<u32>().ok()) else { return Ok(None) };
    let Some(sp_pr) = child(cxn, NS_P, "spPr") else { return Ok(None) };
    let Some(xfrm) = child(sp_pr, NS_A, "xfrm") else { return Ok(None) };
    let (Some(off), Some(ext)) = (child(xfrm, NS_A, "off"), child(xfrm, NS_A, "ext")) else { return Ok(None) };
    let Some(prst) = child(sp_pr, NS_A, "prstGeom").and_then(|g| g.attribute("prst")) else { return Ok(None) };
    if prst != "line" && prst != "straightConnector1" {
        return Ok(None);
    }
    let (Some(x), Some(y), Some(cx), Some(cy)) = (attr_i64(off, "x"), attr_i64(off, "y"), attr_i64(ext, "cx"), attr_i64(ext, "cy")) else {
        return Ok(None);
    };
    let style_ref = child(cxn, NS_P, "style");
    let style_line = style_ref.and_then(|s| style_line_of(env, s));
    let mut notes = Vec::new();
    let rotation = attr_i64(xfrm, "rot").unwrap_or(0);
    let ln = child(sp_pr, NS_A, "ln");
    let (stroke, stroke_width) = line_of(env, ln, style_line.as_ref(), &mut notes);
    let (stroke_start, unmapped_head_end, has_head_end, custom_head_end_size) = line_end_of(ln, "headEnd", "head", &mut notes);
    let (stroke_end, unmapped_tail_end, has_tail_end, custom_tail_end_size) = line_end_of(ln, "tailEnd", "tail", &mut notes);
    let arrow = has_head_end || has_tail_end;
    if custom_head_end_size || custom_tail_end_size {
        notes.push("line_end_marker_size_preview_approximate".into());
    }
    let shape_anchor = format!("{tree_anchor}/{}", anchors.segment(tree_anchor, &format!("p:cxnSp#{id}")));
    let mut local = Anchors::default();
    record_nv(sc.part, &shape_anchor, nv);
    record_attributes(sc.part, &shape_anchor, cxn);
    for node in elements(cxn) {
        if is_el(node, NS_P, "nvCxnSpPr") {
            continue;
        }
        if is_el(node, NS_P, "spPr") {
            let base = format!("{shape_anchor}/p:spPr[0]");
            record_attributes(sc.part, &base, node);
            for inner in elements(node) {
                if !(is_el(inner, NS_A, "xfrm") || is_el(inner, NS_A, "ln")) {
                    let anchor = format!("{base}/{}", local.segment(&base, &pxml::default_key(inner)));
                    sc.part.push_region(&anchor, inner);
                }
            }
        } else {
            sc.part.push_region(&format!("{shape_anchor}/{}", local.segment(&shape_anchor, &shape_key(node))), node);
        }
    }
    let spans = ShapeSpans {
        element: span(cxn, offset_of(sc)),
        xfrm: Some(span(xfrm, offset_of(sc))),
        off: Some(span(off, offset_of(sc))),
        ext: Some(span(ext, offset_of(sc))),
        sp_pr: Some(span(sp_pr, offset_of(sc))),
        ln: ln.map(|n| span(n, offset_of(sc))),
        ..ShapeSpans::default()
    };
    let map = ShapeMap {
        kind: KIND_CONNECTOR.to_string(),
        origin: ORIGIN_SOURCE.to_string(),
        cnvpr_id: id,
        geometry: prst.to_string(),
        adjust: preset_adjust(sp_pr),
        text_box: false,
        has_text_body: false,
        paragraphs: vec![],
        body: BodyMap::default(),
        media_part: None,
        rel_id: None,
        flip_h: bool_attr(xfrm, "flipH").unwrap_or(false),
        flip_v: bool_attr(xfrm, "flipV").unwrap_or(false),
        rotation,
        arrow,
        unmapped_head_end,
        unmapped_tail_end,
        custom_head_end_size,
        custom_tail_end_size,
        placeholder: None,
        placeholder_idx: None,
        placeholder_sz: None,
        render_notes: notes,
        anchor: shape_anchor,
    };
    let node = Node {
        id: format!("{}:{id}", sc.page_id),
        kind: NodeKind::Line,
        bounds: Rect { x, y, width: cx, height: cy },
        text: String::new(),
        style: Style {
            font_family: FALLBACK_FONT.into(),
            font_size: 1800 * 127,
            color: "#000000".into(),
            fill: "none".into(),
            stroke,
            stroke_width,
            stroke_start,
            stroke_end,
            bold: false,
            italic: false,
            align: "left".into(),
            stroke_dash: stroke_dash_of(ln),
            ..Style::default()
        },
        asset: None,
        children: vec![],
        layout: None,
        interactions: vec![],
        variants: BTreeMap::new(),
        ext: NodeExt {
            rotation_millidegrees: rotation_millidegrees(rotation),
            flip_h: bool_attr(xfrm, "flipH").unwrap_or(false),
            flip_v: bool_attr(xfrm, "flipV").unwrap_or(false),
            ..NodeExt::default()
        },
    };
    Ok(Some(ReadShape { node, map, spans }))
}

/// Reads a text body (`p:txBody` or a notes body): paragraphs, units, and their spans.
pub(crate) fn read_text_body(
    tx: XNode<'_, '_>,
    part: &mut PartCtx<'_>,
    levels: &TextLevels,
    env: &Env<'_>,
    notes: &mut Vec<String>,
) -> DltResult<(RichText, Vec<ParaSpans>)> {
    let mut paragraphs = Vec::new();
    let mut spans = Vec::new();
    for p in children(tx, NS_A, "p") {
        let (para, para_spans) = read_paragraph(p, part, levels, env, notes);
        paragraphs.push(para);
        spans.push(para_spans);
    }
    Ok((RichText { paragraphs }, spans))
}

fn read_paragraph(p: XNode<'_, '_>, part: &PartCtx<'_>, levels: &TextLevels, env: &Env<'_>, notes: &mut Vec<String>) -> (Para, ParaSpans) {
    let offset = part.offset;
    let ppr = child(p, NS_A, "pPr");
    let level = ppr.and_then(|n| attr_i64(n, "lvl")).unwrap_or(0).clamp(0, 8) as usize;
    let mut props = para_props(ppr, level, levels, &env.defaults.presentation, notes);
    set_bullet_details(&mut props, ppr, level, levels, env, notes);
    let mut units = Vec::new();
    let mut unit_spans = Vec::new();
    let mut end_rpr = None;
    let atom_default = run_style_for(None, level, levels, env, notes);
    for node in elements(p) {
        if is_el(node, NS_A, "pPr") {
            continue;
        }
        if is_el(node, NS_A, "endParaRPr") {
            end_rpr = Some(span(node, offset));
            continue;
        }
        if is_el(node, NS_A, "r") {
            let rpr = child(node, NS_A, "rPr");
            let (style, link) = run_style_and_link(rpr, level, levels, env, notes);
            let text = child(node, NS_A, "t").map(direct_text).unwrap_or_default();
            let rpr_span = rpr.map(|r| span(r, offset));
            for ch in text.chars() {
                if ch == '\n' || ch == '\r' {
                    // A raw newline in a:t is read as a line break. Only the first of "\r\n" is a break.
                    if ch == '\r' {
                        continue;
                    }
                    notes.push("raw_newline_read_as_break".into());
                    units.push(Unit::Break);
                    unit_spans.push(UnitSpans { kind: UnitKind::RawBreak, element: span(node, offset), rpr: rpr_span.clone() });
                } else {
                    units.push(Unit::Char { ch, style: style.clone(), link: link.clone() });
                    unit_spans.push(UnitSpans { kind: UnitKind::Char, element: span(node, offset), rpr: rpr_span.clone() });
                }
            }
            continue;
        }
        if is_el(node, NS_A, "br") {
            units.push(Unit::Break);
            unit_spans.push(UnitSpans { kind: UnitKind::Break, element: span(node, offset), rpr: None });
            continue;
        }
        if is_el(node, NS_A, "fld") {
            let rpr = child(node, NS_A, "rPr");
            let style = run_style_for(rpr, level, levels, env, notes);
            let display = child(node, NS_A, "t").map(direct_text).unwrap_or_default();
            units.push(Unit::Atom { element: "a:fld".into(), display, style });
            unit_spans.push(UnitSpans { kind: UnitKind::Atom, element: span(node, offset), rpr: rpr.map(|r| span(r, offset)) });
            continue;
        }
        // Any other child is kept as a protected atom and copied byte for byte.
        notes.push("paragraph_child_kept_as_atom".into());
        units.push(Unit::Atom { element: pxml::default_key(node), display: String::new(), style: atom_default.clone() });
        unit_spans.push(UnitSpans { kind: UnitKind::Atom, element: span(node, offset), rpr: None });
    }
    let para = Para { props, units };
    let para_spans = ParaSpans { element: span(p, offset), ppr: ppr.map(|n| span(n, offset)), end_rpr, units: unit_spans };
    (para, para_spans)
}

/// Paragraph properties from `a:pPr`. Alignment falls back to the list levels. Spacing is explicit only.
fn para_props(ppr: Option<XNode<'_, '_>>, level: usize, levels: &TextLevels, presentation: &[LevelDefaults; 9], notes: &mut Vec<String>) -> ParaProps {
    let mut props = ParaProps::default();
    let inherited = levels.shape[level].align.clone().or_else(|| levels.master[level].align.clone());
    props.align = match ppr.and_then(|n| n.attribute("algn")) {
        Some(value) => align_name(value).to_string(),
        None => inherited.unwrap_or_else(|| "left".into()),
    };
    // Indents and the bullet: the paragraph's own pPr, then the shape's list style, the master layer, and the
    // presentation's default text style.
    let layers = [&levels.shape[level], &levels.master[level], &presentation[level]];
    let margin_left = layers.iter().find_map(|layer| layer.margin_left);
    let indent = layers.iter().find_map(|layer| layer.indent);
    let margin_right = layers.iter().find_map(|layer| layer.margin_right);
    props.left_indent = ppr.and_then(|n| attr_i64(n, "marL")).or(margin_left).unwrap_or(0);
    props.indent = ppr.and_then(|n| attr_i64(n, "indent")).or(indent).unwrap_or(0);
    props.right_indent = ppr.and_then(|n| attr_i64(n, "marR")).or(margin_right).unwrap_or(0);
    let bullet = ppr.and_then(bullet_of).or_else(|| layers.iter().find_map(|layer| layer.bullet.clone()));
    let depth = level as u8;
    props.list = match bullet {
        Some(Bullet::Char(glyph)) => Some(ParagraphList { kind: TextListKind::Bullet, level: depth, marker: Some(glyph) }),
        Some(Bullet::Auto(scheme)) => Some(ParagraphList { kind: TextListKind::Numbered, level: depth, marker: Some(scheme) }),
        Some(Bullet::None) | None => None,
    };
    // Spacing is resolved like the indents: the paragraph's own pPr element wins per element (lnSpc, spcBef,
    // spcAft), then the layers. Inherited spacing applies even when the paragraph has no pPr of its own.
    let own = |name: &str| ppr.and_then(|n| child(n, NS_A, name)).and_then(spacing_of);
    let line = own("lnSpc").or_else(|| layers.iter().find_map(|layer| layer.line_spacing));
    let before = own("spcBef").or_else(|| layers.iter().find_map(|layer| layer.space_before));
    let after = own("spcAft").or_else(|| layers.iter().find_map(|layer| layer.space_after));
    match line {
        Some(Spacing::Points(emu)) if emu > 0 => props.line_spacing_pts = emu,
        Some(Spacing::Percent(thousandths)) => props.line_spacing_pct = (thousandths / 1000).clamp(1, 1000) as u32,
        _ => {}
    }
    match before {
        Some(Spacing::Points(emu)) => props.space_before = emu,
        Some(Spacing::Percent(thousandths)) => props.space_before_pct = (thousandths / 1000).clamp(0, 10_000) as u32,
        None => {}
    }
    match after {
        Some(Spacing::Points(emu)) => props.space_after = emu,
        Some(Spacing::Percent(thousandths)) => props.space_after_pct = (thousandths / 1000).clamp(0, 10_000) as u32,
        None => {}
    }
    if ppr.is_some_and(|n| child(n, NS_A, "buBlip").is_some()) {
        notes.push("bullets_not_rendered".into());
    }
    props
}

/// Sets the bullet colour, font, size, and start number of `props`. Each value comes from the paragraph's own bullet
/// element, then the shape's list style, the master layer, and the presentation default. An own `buClrTx`,
/// `buFontTx`, or `buSzTx` element means the text's value and stops the search. `None` means the text's value.
fn set_bullet_details(props: &mut ParaProps, ppr: Option<XNode<'_, '_>>, level: usize, levels: &TextLevels, env: &Env<'_>, notes: &mut Vec<String>) {
    let layers = [&levels.shape[level], &levels.master[level], &env.defaults.presentation[level]];
    let own = |name: &str| ppr.and_then(|n| child(n, NS_A, name));
    props.bullet_color = if own("buClrTx").is_some() {
        None
    } else if let Some(wrapper) = own("buClr") {
        first_color_child(wrapper).and_then(|spec| resolve_hex(env, &spec, None, notes))
    } else {
        layers.iter().find_map(|layer| layer.bullet_color.clone()).and_then(|spec| resolve_hex(env, &spec, None, notes))
    };
    let face = if own("buFontTx").is_some() {
        None
    } else if let Some(font) = own("buFont") {
        font.attribute("typeface").map(str::to_string)
    } else {
        layers.iter().find_map(|layer| layer.bullet_font.clone())
    };
    props.bullet_font = face.map(|name| font_from_theme(&name, env.theme));
    props.bullet_size_pct = if own("buSzTx").is_some() {
        None
    } else if let Some(size) = own("buSzPct") {
        attr_i64(size, "val").map(|thousandths| (thousandths / 1000).clamp(25, 400) as u32)
    } else {
        if own("buSzPts").is_some() {
            notes.push("bullet_size_points_not_rendered".into());
        }
        layers.iter().find_map(|layer| layer.bullet_size_pct).map(|thousandths| (thousandths / 1000).clamp(25, 400) as u32)
    };
    props.start_at = match own("buAutoNum") {
        Some(auto) => attr_i64(auto, "startAt"),
        None => layers.iter().find_map(|layer| layer.start_at),
    }
    .map(|number| number.clamp(1, 32_767) as u32);
}

/// Run style for a run with `rpr`. Missing values come from the shape list level, the master layer, the
/// presentation defaults, and then the built-in defaults (18 pt, theme minor font, black).
fn run_style_for(rpr: Option<XNode<'_, '_>>, level: usize, levels: &TextLevels, env: &Env<'_>, notes: &mut Vec<String>) -> Style {
    run_style_and_link(rpr, level, levels, env, notes).0
}

fn run_style_and_link(rpr: Option<XNode<'_, '_>>, level: usize, levels: &TextLevels, env: &Env<'_>, notes: &mut Vec<String>) -> (Style, Option<Box<crate::model::LinkStyle>>) {
    let size = rpr
        .and_then(|r| attr_i64(r, "sz"))
        .or(levels.shape[level].size)
        .or(levels.master[level].size)
        .or(env.defaults.presentation[level].size)
        .unwrap_or(1800);
    // A hyperlink is drawn in the theme's hyperlink colour, and underlined, unless its link asks for the text colour
    // (`hlinkClr val="tx"`, PowerPoint 2019 and later).
    let link = rpr.and_then(|r| child(r, NS_A, "hlinkClick"));
    let link_colour = link.is_some() && !link.is_some_and(|l| l.descendants().any(|n| n.tag_name().name() == "hlinkClr" && n.attribute("val") == Some("tx")));
    let explicit = rpr
        .and_then(|r| child(r, NS_A, "solidFill"))
        .and_then(|f| f.children().find(|c| c.is_element()))
        .and_then(parse_color_element);
    let color_spec = explicit
        .or_else(|| levels.shape[level].color.clone())
        .or_else(|| levels.style_font.clone())
        .or_else(|| levels.master[level].color.clone())
        .or_else(|| env.defaults.presentation[level].color.clone());
    let color = match color_spec {
        Some(spec) => resolve_hex(env, &spec, None, notes).unwrap_or_else(|| "#000000".into()),
        None => "#000000".into(),
    };
    let typeface = rpr
        .and_then(|r| child(r, NS_A, "latin"))
        .and_then(|l| l.attribute("typeface"))
        .map(str::to_string)
        .or_else(|| levels.shape[level].latin.clone())
        .or_else(|| levels.master[level].latin.clone())
        .or_else(|| env.defaults.presentation[level].latin.clone())
        .unwrap_or_default();
    let bold = rpr
        .and_then(|r| bool_attr(r, "b"))
        .or(levels.shape[level].bold)
        .or(levels.master[level].bold)
        .or(env.defaults.presentation[level].bold)
        .unwrap_or(false);
    let italic = rpr
        .and_then(|r| bool_attr(r, "i"))
        .or(levels.shape[level].italic)
        .or(levels.master[level].italic)
        .or(env.defaults.presentation[level].italic)
        .unwrap_or(false);
    let mut style = crate::theme::run_style(font_from_theme(&typeface, env.theme), size * 127, color, bold, italic, "left");
    let ea = rpr.and_then(|r| child(r, NS_A, "ea")).and_then(|e| e.attribute("typeface"));
    // The writer emits both faces for a single-font run. None already uses the Latin face.
    style.east_asia_family = crate::theme::east_asia_face(ea, env.theme).filter(|f| *f != style.font_family);
    // A decoration is read only when the run states it, so a run without `u` or `strike` keeps `None`.
    style.underline = rpr.and_then(|r| r.attribute("u")).map(|u| u != "none");
    style.strikethrough = rpr.and_then(|r| r.attribute("strike")).map(|s| s != "noStrike");
    let base = link.map(|element| {
        let plain = crate::model::LinkStyle {
            id: element.attribute((NS_R, "id")).unwrap_or_default().into(),
            color: style.color.clone(), underline: style.underline,
        };
        if link_colour {
            let spec = ColorSpec { base: crate::theme::ColorBase::Scheme("hlink".into()), modifiers: Vec::new() };
            style.color = resolve_hex(env, &spec, None, notes).unwrap_or_else(|| "#000000".into());
        }
        style.underline.get_or_insert(true);
        Box::new(plain)
    });
    (style, base)
}

/// Dash of an `a:ln`. The model has three dash kinds: the dot kinds read as dotted, every other dash kind as dashed.
fn stroke_dash_of(ln: Option<XNode<'_, '_>>) -> Option<designllm_contracts::StrokeDash> {
    use designllm_contracts::StrokeDash;
    match child(ln?, NS_A, "prstDash")?.attribute("val")? {
        "solid" => Some(StrokeDash::Solid),
        "dot" | "sysDot" => Some(StrokeDash::Dotted),
        _ => Some(StrokeDash::Dashed),
    }
}

/// Vertical anchor of a `bodyPr`. The values `just` and `dist` have no model value and read as absent.
fn vertical_align_of(body_pr: Option<XNode<'_, '_>>) -> Option<designllm_contracts::VerticalAlign> {
    use designllm_contracts::VerticalAlign;
    match body_pr?.attribute("anchor")? {
        "t" => Some(VerticalAlign::Top),
        "ctr" => Some(VerticalAlign::Middle),
        "b" => Some(VerticalAlign::Bottom),
        _ => None,
    }
}

fn resolve_hex(env: &Env<'_>, spec: &ColorSpec, placeholder: Option<String>, notes: &mut Vec<String>) -> Option<String> {
    let context = ColorContext { theme: env.theme, map: env.color_map, placeholder };
    let resolved = env.theme.resolve(spec, &context);
    notes.extend(resolved.notes);
    resolved.hex
}

/// Direct fill element of `spPr`, with its kind name.
fn direct_fill<'a, 'i>(sp_pr: XNode<'a, 'i>) -> Option<(XNode<'a, 'i>, &'static str)> {
    elements(sp_pr).into_iter().find_map(|c| direct_fill_kind(c).map(|kind| (c, kind)))
}

fn direct_fill_kind(node: XNode<'_, '_>) -> Option<&'static str> {
    if node.tag_name().namespace() != Some(NS_A) {
        return None;
    }
    ["noFill", "solidFill", "gradFill", "blipFill", "pattFill", "grpFill"]
        .into_iter()
        .find(|k| *k == node.tag_name().name())
}

/// Converts a direct fill element to the model's fill string: `none`, `#RRGGBB`, or `unsupported:<kind>`.
fn fill_string(env: &Env<'_>, node: XNode<'_, '_>, kind: &str, notes: &mut Vec<String>) -> String {
    match kind {
        "noFill" => "none".into(),
        "solidFill" => {
            let spec = node.children().find(|c| c.is_element()).and_then(parse_color_element);
            match spec {
                Some(spec) => resolve_hex(env, &spec, None, notes).unwrap_or_else(|| "unsupported:solidFill".into()),
                None => "unsupported:solidFill".into(),
            }
        }
        other => {
            notes.push(format!("fill_{other}_not_rendered"));
            format!("unsupported:{other}")
        }
    }
}

/// Fill from `p:style/a:fillRef` through the theme fill list. Index 0 means no fill.
fn style_fill_of(env: &Env<'_>, style: XNode<'_, '_>) -> Option<String> {
    let fill_ref = child(style, NS_A, "fillRef")?;
    let index: usize = fill_ref.attribute("idx")?.parse().ok()?;
    if index == 0 {
        return Some("none".into());
    }
    let placeholder = fill_ref
        .children()
        .find(|c| c.is_element())
        .and_then(parse_color_element)
        .and_then(|spec| resolve_hex(env, &spec, None, &mut Vec::new()));
    match env.theme.fill_styles.get(index - 1)? {
        FillStyle::Solid(spec) => Some(
            resolve_hex(env, spec, placeholder, &mut Vec::new()).unwrap_or_else(|| "unsupported:style_fill".into()),
        ),
        FillStyle::Linear { stops, .. } => Some(
            stops
                .first()
                .and_then(|stop| resolve_hex(env, &stop.color, placeholder, &mut Vec::new()))
                .unwrap_or_else(|| "unsupported:gradFill".into()),
        ),
        FillStyle::Other(kind) => Some(format!("unsupported:{kind}")),
    }
}

/// Gradient from `p:style/a:fillRef` when the theme fill at that index is a linear gradient.
fn style_gradient_of(env: &Env<'_>, style: XNode<'_, '_>, notes: &mut Vec<String>) -> Option<designllm_contracts::Gradient> {
    let fill_ref = child(style, NS_A, "fillRef")?;
    let index: usize = fill_ref.attribute("idx")?.parse().ok()?;
    if index == 0 {
        return None;
    }
    let placeholder = fill_ref
        .children()
        .find(|c| c.is_element())
        .and_then(parse_color_element)
        .and_then(|spec| resolve_hex(env, &spec, None, &mut Vec::new()));
    match env.theme.fill_styles.get(index - 1)? {
        FillStyle::Linear { angle, stops } => gradient_model(env, *angle, stops, placeholder, notes),
        _ => None,
    }
}

/// Gradient of a direct `a:gradFill` in `spPr`.
fn direct_gradient_of(env: &Env<'_>, node: XNode<'_, '_>, notes: &mut Vec<String>) -> Option<designllm_contracts::Gradient> {
    let (angle, stops) = linear_gradient(node)?;
    gradient_model(env, angle, &stops, None, notes)
}

/// The model's gradient for a DrawingML linear gradient: its first and last stop, with the angle in the model's form.
fn gradient_model(
    env: &Env<'_>,
    angle: i64,
    stops: &[ColorStop],
    placeholder: Option<String>,
    notes: &mut Vec<String>,
) -> Option<designllm_contracts::Gradient> {
    let colours: Vec<(i64, String)> = stops
        .iter()
        .map(|stop| resolve_hex(env, &stop.color, placeholder.clone(), notes).map(|hex| (stop.pos, hex)))
        .collect::<Option<_>>()?;
    let (first, last) = (colours.first()?.clone(), colours.last()?.clone());
    if colours.len() > 2 {
        notes.push("gradient_stops_approximated".into());
    }
    let stop = |(pos, color): (i64, String)| designllm_contracts::GradientStop {
        pos_milli: (pos / 100).clamp(0, 1000) as u32,
        color,
    };
    Some(designllm_contracts::Gradient {
        // DrawingML `ang` runs clockwise from the x axis, in 60000ths of a degree. The model's angle runs clockwise
        // from "to top", in millidegrees, so the two differ by 90 degrees.
        angle_millideg: css_angle_millideg(angle),
        stops: vec![stop(first), stop(last)],
    })
}

/// The model's CSS angle (millidegrees, 0 = to top, clockwise) for a DrawingML `ang` (60000ths of a degree, clockwise
/// from the x axis): `ang` 0 runs left to right, which is 90 degrees in the model.
fn css_angle_millideg(ang: i64) -> i32 {
    (ang / 60 + 90_000).rem_euclid(360_000) as i32
}

#[cfg(test)]
mod gradient_angle_tests {
    use super::css_angle_millideg;

    #[test]
    fn a_drawingml_gradient_angle_becomes_the_model_css_angle() {
        assert_eq!(css_angle_millideg(0), 90_000);
        assert_eq!(css_angle_millideg(5_400_000), 180_000);
        assert_eq!(css_angle_millideg(16_200_000), 0);
    }
}

/// Stroke colour and width from `p:style/a:lnRef`. Index 0 means no line.
fn style_line_of(env: &Env<'_>, style: XNode<'_, '_>) -> Option<(String, i64)> {
    let line_ref = child(style, NS_A, "lnRef")?;
    let index: usize = line_ref.attribute("idx")?.parse().ok()?;
    if index == 0 {
        return None;
    }
    let placeholder = line_ref
        .children()
        .find(|c| c.is_element())
        .and_then(parse_color_element)
        .and_then(|spec| resolve_hex(env, &spec, None, &mut Vec::new()));
    let line = env.theme.line_styles.get(index - 1)?;
    let width = line.width.unwrap_or(9525);
    let color = match &line.color {
        Some(spec) => resolve_hex(env, spec, placeholder, &mut Vec::new()).unwrap_or_else(|| "none".into()),
        None => "none".into(),
    };
    Some((color, width))
}

/// Pixel size of a PNG, JPEG, GIF, or BMP, read from its header. Other bytes have no size here.
fn picture_pixel_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if let Some(size) = designllm_contracts::media_header::png_size(bytes) {
        return Some(size);
    }
    if bytes.starts_with(b"GIF8") && bytes.len() >= 10 {
        let width = u16::from_le_bytes([bytes[6], bytes[7]]);
        let height = u16::from_le_bytes([bytes[8], bytes[9]]);
        return (width > 0 && height > 0).then_some((u32::from(width), u32::from(height)));
    }
    if bytes.starts_with(b"BM") && bytes.len() >= 26 {
        // The height is negative for a top-down bitmap.
        let width = i32::from_le_bytes(bytes[18..22].try_into().ok()?).unsigned_abs();
        let height = i32::from_le_bytes(bytes[22..26].try_into().ok()?).unsigned_abs();
        return (width > 0 && height > 0).then_some((width, height));
    }
    if bytes.starts_with(&[0xFF, 0xD8]) {
        return jpeg_size(bytes);
    }
    None
}

/// Size from the first start-of-frame marker of a JPEG (`SOF0` to `SOF15`, except `DHT`, `JPG`, and `DAC`).
fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2;
    while i + 4 <= bytes.len() {
        if bytes[i] != 0xFF {
            return None;
        }
        let marker = bytes[i + 1];
        if marker == 0xFF {
            i += 1;
            continue;
        }
        if marker == 0x01 || (0xD0..=0xD9).contains(&marker) {
            i += 2;
            continue;
        }
        if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            // Segment: marker, length (2), precision (1), height (2), width (2).
            if i + 9 > bytes.len() {
                return None;
            }
            let height = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]);
            let width = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]);
            return (width > 0 && height > 0).then_some((u32::from(width), u32::from(height)));
        }
        let length = usize::from(u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]));
        if length < 2 {
            return None;
        }
        i += 2 + length;
    }
    None
}

/// Source-pixel window of an `a:srcRect`. Its values are in 1/1000 of a percent from each edge. None when the window
/// is the whole picture, is empty, or reaches outside it (a negative edge pads the picture, which is not drawn here).
fn picture_crop(src: XNode<'_, '_>, (width, height): (u32, u32)) -> Option<designllm_contracts::PixelRect> {
    let edge = |name: &str| attr_i64(src, name).unwrap_or(0);
    let (left, top, right, bottom) = (edge("l"), edge("t"), edge("r"), edge("b"));
    if [left, top, right, bottom].iter().any(|v| *v < 0) {
        return None;
    }
    let (w, h) = (i64::from(width), i64::from(height));
    let x = w * left / 100_000;
    let y = h * top / 100_000;
    let crop_width = (w - w * right / 100_000) - x;
    let crop_height = (h - h * bottom / 100_000) - y;
    if crop_width <= 0 || crop_height <= 0 || (x == 0 && y == 0 && crop_width == w && crop_height == h) {
        return None;
    }
    Some(designllm_contracts::PixelRect {
        x: x as u32,
        y: y as u32,
        width: crop_width as u32,
        height: crop_height as u32,
    })
}

/// Stroke colour and width from `a:ln`. When the element is absent, the style reference supplies them.
fn line_of(env: &Env<'_>, ln: Option<XNode<'_, '_>>, style_line: Option<&(String, i64)>, notes: &mut Vec<String>) -> (String, i64) {
    match ln {
        Some(ln) => {
            let width = attr_i64(ln, "w").unwrap_or_else(|| style_line.map(|s| s.1).unwrap_or(9525));
            let fill = elements(ln).into_iter().find(|c| {
                c.tag_name().namespace() == Some(NS_A) && matches!(c.tag_name().name(), "noFill" | "solidFill" | "gradFill" | "pattFill")
            });
            let stroke = match fill {
                Some(f) if f.tag_name().name() == "noFill" => "none".to_string(),
                Some(f) if f.tag_name().name() == "solidFill" => {
                    match f.children().find(|c| c.is_element()).and_then(parse_color_element) {
                        Some(spec) => resolve_hex(env, &spec, None, notes).unwrap_or_else(|| "unsupported:line_color".into()),
                        None => "unsupported:line_color".into(),
                    }
                }
                Some(f) => {
                    notes.push(format!("line_{}_not_rendered", f.tag_name().name()));
                    format!("unsupported:{}", f.tag_name().name())
                }
                None => style_line.map(|s| s.0.clone()).unwrap_or_else(|| "none".into()),
            };
            (stroke, width)
        }
        None => match style_line {
            Some((color, width)) => (color.clone(), *width),
            None => ("none".into(), 0),
        },
    }
}

/// Maps the two endpoint types represented by the contract. Unknown OOXML types remain in the source XML and are
/// marked in ShapeMap so edits cannot silently replace them with a triangle.
fn line_end_of(ln: Option<XNode<'_, '_>>, element: &str, endpoint: &str, notes: &mut Vec<String>) -> (Option<LineEnd>, bool, bool, bool) {
    let Some(marker) = ln.and_then(|line| child(line, NS_A, element)) else { return (None, false, false, false) };
    let custom_size = ["w", "len"].into_iter().any(|name| marker.attribute(name).is_some_and(|value| value != "med"));
    match marker.attribute("type").unwrap_or("none") {
        "none" => (None, false, false, false),
        // `open` is not an ST_LineEndType value. Files the product wrote with it are read as the open arrowhead.
        "arrow" | "open" => (Some(LineEnd::Open), false, true, custom_size),
        "triangle" => (Some(LineEnd::Filled), false, true, custom_size),
        _ => {
            notes.push(format!("line_end_marker_{endpoint}_type_not_mapped_preserved_preview_approximate"));
            (None, true, true, custom_size)
        }
    }
}

/// Body properties: insets, anchor, and wrap. Defaults follow PresentationML.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alignment_names_round_trip() {
        for name in ["left", "center", "right", "justify", "distributed"] {
            assert_eq!(align_name(align_attr(name)), name);
        }
    }

    #[test]
    fn master_layer_selects_title_body_or_other() {
        let mut defaults = StyleDefaults::default();
        defaults.title[0].size = Some(4400);
        defaults.body[0].size = Some(2800);
        defaults.other[0].size = Some(1800);
        assert_eq!(master_layer(&defaults, Some("title"))[0].size, Some(4400));
        assert_eq!(master_layer(&defaults, Some("body"))[0].size, Some(2800));
        assert_eq!(master_layer(&defaults, None)[0].size, Some(1800));
    }

    #[test]
    fn picture_sizes_are_read_from_the_headers_of_the_supported_formats() {
        let gif = [b"GIF89a".as_slice(), &[0x40, 0x00, 0x20, 0x00]].concat();
        assert_eq!(picture_pixel_size(&gif), Some((64, 32)));
        let mut bmp = vec![0u8; 26];
        bmp[..2].copy_from_slice(b"BM");
        bmp[18..22].copy_from_slice(&64i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&(-32i32).to_le_bytes());
        assert_eq!(picture_pixel_size(&bmp), Some((64, 32)));
        // APP0 segment, then a baseline SOF0 segment with height 32 and width 64.
        let jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x02, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x20, 0x00, 0x40, 0x03, 0x01, 0x00, 0x00];
        assert_eq!(picture_pixel_size(&jpeg), Some((64, 32)));
        assert_eq!(picture_pixel_size(b"not a picture"), None);
    }

    #[test]
    fn a_source_rectangle_becomes_the_pixel_window_it_selects() {
        let xml = r#"<a:srcRect xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" l="25000" r="25000"/>"#;
        let doc = roxmltree::Document::parse(xml).unwrap();
        let crop = picture_crop(doc.root_element(), (200, 100)).expect("a crop");
        assert_eq!((crop.x, crop.y, crop.width, crop.height), (50, 0, 100, 100));
        let whole = roxmltree::Document::parse(r#"<a:srcRect xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"/>"#).unwrap();
        assert!(picture_crop(whole.root_element(), (200, 100)).is_none());
        let padded = roxmltree::Document::parse(r#"<a:srcRect xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" t="-10000"/>"#).unwrap();
        assert!(picture_crop(padded.root_element(), (200, 100)).is_none());
    }

    #[test]
    fn a_region_hash_ignores_only_the_anchor_attribute() {
        let hash = |xml: &str| region_hash_without_attribute(xml.as_bytes(), &(0..xml.len()), "anchor");
        let top = r#"<a:bodyPr vert="horz" anchor="t"><a:spAutoFit/></a:bodyPr>"#;
        let middle = r#"<a:bodyPr vert="horz" anchor="ctr"><a:spAutoFit/></a:bodyPr>"#;
        let unset = r#"<a:bodyPr vert="horz"><a:spAutoFit/></a:bodyPr>"#;
        let other = r#"<a:bodyPr vert="vert" anchor="t"><a:spAutoFit/></a:bodyPr>"#;
        assert_eq!(hash(top), hash(middle));
        assert_eq!(hash(unset), hash(middle));
        assert_ne!(hash(top), hash(other));
    }
}

#[cfg(test)]
mod placeholder_inheritance_tests {
    use super::*;

    const NS_DECL: &str = r#"xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#;

    fn layout_xml() -> String {
        format!(
            r#"<p:sldLayout {NS_DECL}><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/><p:sp><p:nvSpPr><p:cNvPr id="2" name="Title"/><p:cNvSpPr/><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:spPr/></p:sp><p:sp><p:nvSpPr><p:cNvPr id="3" name="Content"/><p:cNvSpPr/><p:nvPr><p:ph idx="1"/></p:nvPr></p:nvSpPr><p:spPr/></p:sp></p:spTree></p:cSld></p:sldLayout>"#
        )
    }

    fn name_of<'a>(sp: XNode<'a, 'a>) -> &'a str {
        sp.descendants().find(|n| n.has_tag_name((NS_P, "cNvPr"))).and_then(|c| c.attribute("name")).unwrap_or("")
    }

    fn level(size: Option<i64>, align: Option<&str>) -> LevelDefaults {
        LevelDefaults { size, align: align.map(str::to_owned), ..Default::default() }
    }

    #[test]
    fn a_slide_placeholder_matches_the_layout_shape_by_idx_when_it_has_one_and_by_type_otherwise() {
        let layout_text = layout_xml();
        let layout = roxmltree::Document::parse(&layout_text).unwrap();
        let root = layout.root_element();
        let find = |ph: &str| {
            let xml = format!(r#"<p:ph {NS_DECL} {ph}/>"#);
            let doc = roxmltree::Document::parse(&xml).unwrap();
            find_placeholder(root, doc.root_element()).map(name_of)
        };
        assert_eq!(find(r#"type="title""#), Some("Title"));
        assert_eq!(find(r#"idx="1""#), Some("Content"));
        assert_eq!(find(r#"type="body" idx="1""#), Some("Content"));
        assert_eq!(find(r#"type="subTitle""#), None);
    }

    #[test]
    fn inherited_levels_take_the_layout_then_the_master_then_the_master_text_style() {
        let base: [LevelDefaults; 9] = std::array::from_fn(|_| level(Some(4400), Some("left")));
        let master: [LevelDefaults; 9] = std::array::from_fn(|_| level(Some(3200), Some("center")));
        let unset: [LevelDefaults; 9] = std::array::from_fn(|_| LevelDefaults::default());
        let merged = inherited_levels(&[Some(unset), Some(master.clone())], &base);
        assert_eq!(merged[0].size, Some(3200));
        assert_eq!(merged[0].align.as_deref(), Some("center"));
        let layout_sets: [LevelDefaults; 9] = std::array::from_fn(|_| level(Some(2000), None));
        let merged = inherited_levels(&[Some(layout_sets), Some(master)], &base);
        assert_eq!(merged[0].size, Some(2000));
        assert_eq!(merged[0].align.as_deref(), Some("center"));
        let merged = inherited_levels(&[None, None], &base);
        assert_eq!(merged[0].size, Some(4400));
    }

    #[test]
    fn spacing_elements_read_points_in_emu_and_percentages_in_thousandths() {
        let points_xml = format!(r#"<a:spcBef {NS_DECL}><a:spcPts val="1000"/></a:spcBef>"#);
        let points = roxmltree::Document::parse(&points_xml).unwrap();
        assert_eq!(spacing_of(points.root_element()), Some(Spacing::Points(127_000)));
        let percent_xml = format!(r#"<a:lnSpc {NS_DECL}><a:spcPct val="90000"/></a:lnSpc>"#);
        let percent = roxmltree::Document::parse(&percent_xml).unwrap();
        assert_eq!(spacing_of(percent.root_element()), Some(Spacing::Percent(90_000)));
        let empty_xml = format!(r#"<a:spcAft {NS_DECL}/>"#);
        let empty = roxmltree::Document::parse(&empty_xml).unwrap();
        assert_eq!(spacing_of(empty.root_element()), None);
    }

    #[test]
    fn spacing_fields_merge_from_the_upper_layer_first() {
        let upper = LevelDefaults { space_after: Some(Spacing::Percent(50_000)), ..Default::default() };
        let lower = LevelDefaults {
            line_spacing: Some(Spacing::Percent(90_000)),
            space_after: Some(Spacing::Points(254_000)),
            ..Default::default()
        };
        let merged = over(&upper, &lower);
        assert_eq!(merged.line_spacing, Some(Spacing::Percent(90_000)));
        assert_eq!(merged.space_after, Some(Spacing::Percent(50_000)));
        assert_eq!(merged.space_before, None);
    }

    #[test]
    fn paragraph_spacing_comes_from_each_element_of_the_paragraph_then_the_layers_even_without_a_ppr() {
        let mut levels = TextLevels::default();
        levels.master[0] = LevelDefaults {
            line_spacing: Some(Spacing::Percent(90_000)),
            space_before: Some(Spacing::Points(127_000)),
            ..Default::default()
        };
        let presentation: [LevelDefaults; 9] = std::array::from_fn(|_| LevelDefaults::default());
        let mut notes = Vec::new();
        let inherited = para_props(None, 0, &levels, &presentation, &mut notes);
        assert_eq!(inherited.line_spacing_pct, 90);
        assert_eq!(inherited.line_spacing_pts, 0);
        assert_eq!(inherited.space_before, 127_000);
        assert_eq!(inherited.space_before_pct, 0);
        assert_eq!(inherited.space_after, 0);

        let own_xml = format!(
            r#"<a:pPr {NS_DECL}><a:lnSpc><a:spcPts val="2400"/></a:lnSpc><a:spcBef><a:spcPct val="20000"/></a:spcBef></a:pPr>"#
        );
        let own = roxmltree::Document::parse(&own_xml).unwrap();
        let props = para_props(Some(own.root_element()), 0, &levels, &presentation, &mut notes);
        assert_eq!(props.line_spacing_pts, 304_800);
        assert_eq!(props.line_spacing_pct, 100);
        assert_eq!(props.space_before, 0);
        assert_eq!(props.space_before_pct, 20);
        assert_eq!(props.space_after, 0);
        assert!(notes.is_empty());
    }

    #[test]
    fn bullet_colour_font_size_and_start_number_come_from_the_paragraph_then_the_master() {
        let package = Package::new();
        let theme = Theme::default();
        let color_map = ColorMap { map: BTreeMap::new() };
        let defaults = StyleDefaults::default();
        let put = |_: &[u8], _: &str| -> DltResult<AssetRef> { Err(designllm_contracts::DltError::unsupported("no assets here")) };
        let env = Env { package: &package, content_types: None, theme: &theme, color_map: &color_map, defaults: &defaults, put: &put };
        let master_xml = format!(
            r#"<a:lvl1pPr {NS_DECL}><a:buClr><a:srgbClr val="ff0000"/></a:buClr><a:buSzPct val="80000"/><a:buFont typeface="Wingdings"/><a:buAutoNum type="arabicPeriod" startAt="4"/></a:lvl1pPr>"#
        );
        let master = roxmltree::Document::parse(&master_xml).unwrap();
        let mut levels = TextLevels::default();
        levels.master[0] = level_defaults(master.root_element(), "defRPr");
        let mut notes = Vec::new();

        let mut inherited = ParaProps::default();
        set_bullet_details(&mut inherited, None, 0, &levels, &env, &mut notes);
        assert_eq!(inherited.bullet_color.as_deref().map(str::to_uppercase), Some("#FF0000".to_string()));
        assert_eq!(inherited.bullet_font.as_deref(), Some("Wingdings"));
        assert_eq!(inherited.bullet_size_pct, Some(80));
        assert_eq!(inherited.start_at, Some(4));

        // An own `buClrTx` means the text colour and stops the search. An own `buAutoNum` without `startAt` reads as
        // unset, and an own bullet size replaces the master's.
        let own_xml = format!(
            r#"<a:pPr {NS_DECL}><a:buClrTx/><a:buSzPct val="150000"/><a:buAutoNum type="romanUcPeriod"/></a:pPr>"#
        );
        let own = roxmltree::Document::parse(&own_xml).unwrap();
        let mut overridden = ParaProps::default();
        set_bullet_details(&mut overridden, Some(own.root_element()), 0, &levels, &env, &mut notes);
        assert_eq!(overridden.bullet_color, None);
        assert_eq!(overridden.bullet_font.as_deref(), Some("Wingdings"));
        assert_eq!(overridden.bullet_size_pct, Some(150));
        assert_eq!(overridden.start_at, None);
        assert!(notes.is_empty(), "{notes:?}");
    }

    #[test]
    fn a_local_fit_mode_replaces_the_inherited_scale() {
        use roxmltree::Document;
        let master = format!(r#"<a:bodyPr {NS_DECL}><a:normAutofit fontScale="62500" lnSpcReduction="20000"/></a:bodyPr>"#);
        let master = Document::parse(&master).unwrap();
        for (tag, shrink, grow, scale) in [
            ("", true, false, 62500), ("<a:normAutofit/>", true, false, 100000),
            ("<a:noAutofit/>", false, false, 100000), ("<a:spAutoFit/>", false, true, 100000),
        ] {
            let own = format!(r#"<a:bodyPr {NS_DECL}>{tag}</a:bodyPr>"#);
            let own = Document::parse(&own).unwrap();
            let map = body_map_inherited(&[Some(own.root_element()), Some(master.root_element())], &mut vec![]);
            assert_eq!((map.shrink_fit, map.shape_fit, map.font_scale), (shrink, grow, scale));
            assert_eq!(map.line_reduction, if tag.is_empty() { 20000 } else { 0 });
        }
    }

    #[test]
    fn body_properties_fall_back_to_the_master_attribute_by_attribute() {
        let own_xml = format!(r#"<a:bodyPr {NS_DECL} lIns="0"/>"#);
        let master_xml = format!(r#"<a:bodyPr {NS_DECL} anchor="ctr" lIns="91440" wrap="square"/>"#);
        let own = roxmltree::Document::parse(&own_xml).unwrap();
        let master = roxmltree::Document::parse(&master_xml).unwrap();
        let mut notes = Vec::new();
        let map = body_map_inherited(&[Some(own.root_element()), Some(master.root_element())], &mut notes);
        assert_eq!(map.anchor, "ctr");
        assert_eq!(map.insets[0], 0);
        assert!(map.wrap_square);
        assert!(notes.is_empty());
    }
}

#[cfg(test)]
mod preset_adjust_tests {
    use super::*;

    #[test]
    fn the_av_list_gives_its_guide_values_and_a_geometry_without_one_gives_none() {
        let with_guides = format!(
            r#"<p:spPr xmlns:p="{NS_P}" xmlns:a="{NS_A}"><a:prstGeom prst="roundRect"><a:avLst><a:gd name="adj" fmla="val 30000"/><a:gd name="hf" fmla="pin 0 adj 50000"/></a:avLst></a:prstGeom></p:spPr>"#
        );
        let with_guides = roxmltree::Document::parse(&with_guides).unwrap();
        // Only `val` formulas are values; the `pin` guide is a formula and is not read.
        assert_eq!(preset_adjust(with_guides.root_element()), vec![("adj".to_string(), 30000)]);
        let bare = format!(r#"<p:spPr xmlns:p="{NS_P}" xmlns:a="{NS_A}"><a:prstGeom prst="rect"/></p:spPr>"#);
        let bare = roxmltree::Document::parse(&bare).unwrap();
        assert!(preset_adjust(bare.root_element()).is_empty());
    }
}

#[cfg(test)]
mod display_tests {
    use super::*;

    const MASTER: &str = r#"<p:sldMaster xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:cSld><p:spTree>
<p:sp><p:nvSpPr><p:cNvPr id="2" name="Body"/><p:cNvSpPr/><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr><p:spPr/></p:sp>
<p:sp><p:nvSpPr><p:cNvPr id="3" name="Footer"/><p:cNvSpPr/><p:nvPr><p:ph type="ftr" sz="quarter" idx="3"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x="4038600" y="6356350"/><a:ext cx="4114800" cy="365125"/></a:xfrm></p:spPr></p:sp>
<p:sp><p:nvSpPr><p:cNvPr id="4" name="Second body"/><p:cNvSpPr/><p:nvPr><p:ph type="body" idx="2"/></p:nvPr></p:nvSpPr><p:spPr/></p:sp>
</p:spTree></p:cSld></p:sldMaster>"#;

    /// Parses an XML string that the test owns. The leaked string lives as long as the test process, which is fine here.
    fn doc(xml: String) -> roxmltree::Document<'static> {
        let text: &'static str = Box::leak(xml.into_boxed_str());
        roxmltree::Document::parse(text).unwrap()
    }

    fn placeholder(attributes: &str) -> roxmltree::Document<'static> {
        doc(format!(r#"<p:ph xmlns:p="{NS_P}" {attributes}/>"#))
    }

    #[test]
    fn a_footer_on_a_layout_finds_the_master_footer_by_kind_though_the_idx_differs() {
        let master = doc(MASTER.to_string());
        let layout_ph = placeholder(r#"type="ftr" sz="quarter" idx="11""#);
        let found = find_master_placeholder(master.root_element(), layout_ph.root_element()).expect("the master footer");
        assert_eq!(placeholder_of(found).and_then(|ph| ph.attribute("type")), Some("ftr"));
        assert_eq!(found.descendants().find_map(|n| attr_i64(n, "x")), Some(4_038_600));
    }

    #[test]
    fn a_content_placeholder_takes_the_master_body_with_the_same_idx() {
        let master = doc(MASTER.to_string());
        let layout_ph = placeholder(r#"idx="2""#);
        let found = find_master_placeholder(master.root_element(), layout_ph.root_element()).expect("the master body");
        assert_eq!(placeholder_of(found).and_then(|ph| ph.attribute("idx")), Some("2"));
    }

    #[test]
    fn placeholder_kinds_name_obj_and_subtitle_as_body_and_ctr_title_as_title() {
        let kind = |attributes: &str| {
            let parsed = placeholder(attributes);
            placeholder_kind(parsed.root_element())
        };
        assert_eq!(kind(""), "body");
        assert_eq!(kind(r#"type="subTitle""#), "body");
        assert_eq!(kind(r#"type="ctrTitle""#), "title");
        assert_eq!(kind(r#"type="dt""#), "dt");
    }

    #[test]
    fn show_and_show_master_sp_are_off_only_when_written_as_zero_or_false() {
        let hidden = doc(format!(r#"<p:sld xmlns:p="{NS_P}" show="0" showMasterSp="false"/>"#));
        assert!(is_off(hidden.root_element(), "show"));
        assert!(is_off(hidden.root_element(), "showMasterSp"));
        let shown = doc(format!(r#"<p:sld xmlns:p="{NS_P}" show="1"/>"#));
        assert!(!is_off(shown.root_element(), "show"));
        assert!(!is_off(shown.root_element(), "showMasterSp"));
    }

    #[test]
    fn a_background_is_read_from_the_part_that_has_one() {
        let with_background = doc(format!(r#"<p:sld xmlns:p="{NS_P}"><p:cSld><p:bg><p:bgRef idx="1001"/></p:bg></p:cSld></p:sld>"#));
        assert!(background_element(with_background.root_element()).is_some());
        let without = doc(format!(r#"<p:sld xmlns:p="{NS_P}"><p:cSld/></p:sld>"#));
        assert!(background_element(without.root_element()).is_none());
    }

    #[test]
    fn a_smartart_relationship_resolves_against_the_slide_and_an_external_one_does_not() {
        let rels = vec![
            Relationship { id: "rId2".into(), rel_type: "t".into(), target: "../diagrams/data1.xml".into(), external: false },
            Relationship { id: "rId3".into(), rel_type: "t".into(), target: "https://example.com/x".into(), external: true },
        ];
        assert_eq!(rel_target(&rels, "rId2", "ppt/slides/slide1.xml").as_deref(), Some("ppt/diagrams/data1.xml"));
        assert_eq!(rel_target(&rels, "rId3", "ppt/slides/slide1.xml"), None);
    }
}

#[cfg(test)]
mod group_tests {
    use super::*;

    /// Parses an XML string that the test owns. The leaked string lives as long as the test process, which is fine here.
    fn parsed(xml: String) -> roxmltree::Document<'static> {
        let text: &'static str = Box::leak(xml.into_boxed_str());
        roxmltree::Document::parse(text).unwrap()
    }

    /// A group whose `a:xfrm` has the given offset and extent, and the given child offset and child extent.
    fn group(off: (i64, i64), ext: (i64, i64), ch_off: (i64, i64), ch_ext: (i64, i64)) -> String {
        format!(
            r#"<p:grpSp xmlns:p="{NS_P}" xmlns:a="{NS_A}"><p:nvGrpSpPr><p:cNvPr id="8" name="G"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/><a:chOff x="{}" y="{}"/><a:chExt cx="{}" cy="{}"/></a:xfrm></p:grpSpPr></p:grpSp>"#,
            off.0, off.1, ext.0, ext.1, ch_off.0, ch_off.1, ch_ext.0, ch_ext.1
        )
    }

    #[test]
    fn a_group_maps_its_children_from_the_child_extent_to_the_extent() {
        let d = parsed(group((1000, 2000), (2000, 1000), (0, 0), (1000, 500)));
        let xf = group_transform(d.root_element()).expect("the transform");
        assert_eq!(xf.rect(Rect { x: 100, y: 50, width: 200, height: 100 }), Rect { x: 1200, y: 2100, width: 400, height: 200 });
    }

    #[test]
    fn nested_groups_compose_their_transforms_with_the_outer_one_applied_last() {
        let outer = parsed(group((0, 0), (2000, 2000), (0, 0), (1000, 1000)));
        let inner = parsed(group((100, 100), (500, 500), (0, 0), (500, 500)));
        let o = group_transform(outer.root_element()).expect("the outer transform");
        let i = group_transform(inner.root_element()).expect("the inner transform");
        // The inner group maps 10 to 110, then the outer group doubles it to 220.
        assert_eq!(o.after(i).rect(Rect { x: 10, y: 10, width: 20, height: 20 }), Rect { x: 220, y: 220, width: 40, height: 40 });
    }

    #[test]
    fn a_group_reflects_centres_before_rotation_and_reverses_inner_turns() {
        let d = parsed(format!(
            r#"<p:grpSp xmlns:p="{NS_P}" xmlns:a="{NS_A}"><p:grpSpPr><a:xfrm rot="5400000" flipH="1"><a:off x="0" y="0"/><a:ext cx="100" cy="100"/><a:chOff x="0" y="0"/><a:chExt cx="100" cy="100"/></a:xfrm></p:grpSpPr></p:grpSp>"#
        ));
        let xf = group_transform(d.root_element()).unwrap();
        assert_eq!(xf.rect(Rect { x: 0, y: 10, width: 20, height: 10 }), Rect { x: 75, y: 85, width: 20, height: 10 });
        assert_eq!(xf.angle(30 * 60_000), 60 * 60_000);
    }
}

#[cfg(test)]
mod background_and_style_tests {
    use super::*;

    /// Parses an XML string the test owns. The leaked string lives as long as the test process.
    fn parsed(xml: String) -> roxmltree::Document<'static> {
        let text: &'static str = Box::leak(xml.into_boxed_str());
        roxmltree::Document::parse(text).unwrap()
    }

    fn asset_put(_: &[u8], mime: &str) -> DltResult<AssetRef> {
        Ok(AssetRef { sha256: "0".repeat(64), mime: mime.to_string(), bytes: 0 })
    }

    const LAYOUT: (&str, &str, &str) = ("rId1", ns::REL_SLIDE_LAYOUT, "../slideLayouts/slideLayout1.xml");

    /// A deck from the blank builder whose first slide has the given background, shapes and relationships.
    fn deck_with_slide(bg: &str, shapes: &str, rels: &[(&str, &str, &str)], media: Option<Vec<u8>>) -> Package {
        let bytes = crate::create::blank_deck("Test", Size { width: 9_144_000, height: 6_858_000 }).unwrap();
        let mut package = Package::open(&bytes).unwrap();
        let slide = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><p:sld xmlns:a="{NS_A}" xmlns:r="{NS_R}" xmlns:p="{NS_P}"><p:cSld>{bg}<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{shapes}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"#
        );
        package.set_part("ppt/slides/slide1.xml", slide.into_bytes()).unwrap();
        let mut rel_xml = String::from(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
        );
        for (id, rel_type, target) in rels {
            rel_xml.push_str(&format!(r#"<Relationship Id="{id}" Type="{rel_type}" Target="{target}"/>"#));
        }
        rel_xml.push_str("</Relationships>");
        package.set_part("ppt/slides/_rels/slide1.xml.rels", rel_xml.into_bytes()).unwrap();
        if let Some(png) = media {
            package.set_part("ppt/media/image1.png", png).unwrap();
        }
        package
    }

    fn first_page(package: &Package) -> ReadPage {
        let (_, mut pages) = read_presentation(package, &asset_put).expect("the deck reads");
        pages.remove(0)
    }

    fn background_item(page: &ReadPage) -> &DisplayItem {
        page.map.display.iter().find(|item| item.node.id.ends_with(":background")).expect("a background item")
    }

    #[test]
    fn a_picture_background_is_drawn_as_an_image_over_the_whole_slide() {
        let mut png = designllm_contracts::media_header::PNG_SIGNATURE.to_vec();
        png.extend_from_slice(&[0; 32]);
        let bg = r#"<p:bg><p:bgPr><a:blipFill dpi="0" rotWithShape="1"><a:blip r:embed="rId2"/><a:srcRect/><a:stretch><a:fillRect/></a:stretch></a:blipFill><a:effectLst/></p:bgPr></p:bg>"#;
        let package = deck_with_slide(bg, "", &[LAYOUT, ("rId2", ns::REL_IMAGE, "../media/image1.png")], Some(png));
        let page = first_page(&package);
        let background = background_item(&page);
        assert_eq!(background.node.kind, NodeKind::Image);
        assert!(background.node.asset.is_some(), "the picture is stored as an asset");
        assert_eq!(background.node.bounds, Rect { x: 0, y: 0, width: 9_144_000, height: 6_858_000 });
        assert!(!page.diagnostics.iter().any(|d| d.code == "PPTX_BACKGROUND_NOT_DRAWN"));
    }

    #[test]
    fn a_gradient_background_is_drawn_as_a_gradient_over_the_whole_slide() {
        let bg = r#"<p:bg><p:bgPr><a:gradFill rotWithShape="1"><a:gsLst><a:gs pos="0"><a:srgbClr val="FF0000"/></a:gs><a:gs pos="100000"><a:srgbClr val="0000FF"/></a:gs></a:gsLst><a:lin ang="5400000" scaled="0"/></a:gradFill><a:effectLst/></p:bgPr></p:bg>"#;
        let package = deck_with_slide(bg, "", &[LAYOUT], None);
        let page = first_page(&package);
        let background = background_item(&page);
        assert_eq!(background.node.kind, NodeKind::Rectangle);
        assert_eq!(background.node.style.fill.to_uppercase(), "#FF0000", "the first stop is the flat fill under the gradient");
        let gradient = background.node.style.gradient.as_ref().expect("the gradient is kept");
        assert_eq!(gradient.stops.len(), 2);
        assert_eq!(gradient.stops[0].color.to_uppercase(), "#FF0000");
        assert_eq!(gradient.stops[1].color.to_uppercase(), "#0000FF");
        // The model holds a CSS angle: DrawingML 90 degrees (top to bottom) is 180 (0 = bottom to top, clockwise).
        assert_eq!(gradient.angle_millideg, 180_000);
    }

    /// The style of one run whose `a:rPr` is `rpr`, read against a theme whose hyperlink colour is `#0563C1`.
    fn run_style_of(rpr: String) -> Style {
        let mut theme = Theme { minor_hang: "맑은 고딕".into(), ..Theme::default() };
        theme.colors.insert("hlink".to_string(), "0563C1".to_string());
        let package = Package::new();
        let color_map = ColorMap::default();
        let defaults = StyleDefaults::default();
        let env = Env {
            package: &package,
            content_types: None,
            theme: &theme,
            color_map: &color_map,
            defaults: &defaults,
            put: &asset_put,
        };
        let doc = parsed(rpr);
        let mut notes = Vec::new();
        run_style_for(Some(doc.root_element()), 0, &TextLevels::default(), &env, &mut notes)
    }

    #[test]
    fn an_arrow_end_reads_as_the_open_arrowhead_and_the_legacy_open_value_too() {
        for (value, expected) in [
            ("arrow", Some(designllm_contracts::LineEnd::Open)),
            ("open", Some(designllm_contracts::LineEnd::Open)),
            ("triangle", Some(designllm_contracts::LineEnd::Filled)),
        ] {
            let xml = format!(r#"<a:ln xmlns:a="{NS_A}"><a:tailEnd type="{value}"/></a:ln>"#);
            let doc = roxmltree::Document::parse(&xml).unwrap();
            let (end, unmapped, has_end, _) = super::line_end_of(Some(doc.root_element()), "tailEnd", "tail", &mut Vec::new());
            assert_eq!(end, expected, "{value}");
            assert!(!unmapped && has_end, "{value}");
        }
    }

    #[test]
    fn direct_east_asian_face_overrides_the_theme_and_equal_faces_round_trip() {
        for lang in [r#" lang="ko-KR""#, r#" lang="en-US""#, ""] {
            for (face, expected) in [("Batang", Some("Batang")), ("Pretendard", None)] {
                let style = run_style_of(format!(
                    r#"<a:rPr xmlns:a="{NS_A}"{lang}><a:latin typeface="Pretendard"/><a:ea typeface="{face}"/></a:rPr>"#
                ));
                assert_eq!(style.east_asia_family.as_deref(), expected);
            }
        }
    }

    #[test]
    fn a_hyperlink_run_takes_the_theme_hyperlink_colour_and_is_underlined() {
        let style = run_style_of(format!(
            r#"<a:rPr xmlns:a="{NS_A}" xmlns:r="{NS_R}" sz="1800"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill><a:hlinkClick r:id="rId9"/></a:rPr>"#
        ));
        assert_eq!(style.color.to_uppercase(), "#0563C1");
        assert_eq!(style.underline, Some(true));
    }

    #[test]
    fn a_hyperlink_that_asks_for_the_text_colour_keeps_the_run_colour() {
        let style = run_style_of(format!(
            r#"<a:rPr xmlns:a="{NS_A}" xmlns:r="{NS_R}" sz="1800"><a:solidFill><a:srgbClr val="FF0000"/></a:solidFill><a:hlinkClick r:id="rId9"><a:extLst><a:ext uri="{{A12FA001-AC4F-418D-AE19-62706E023703}}"><ahyp:hlinkClr xmlns:ahyp="http://schemas.microsoft.com/office/drawing/2018/hyperlinkcolor" val="tx"/></a:ext></a:extLst></a:hlinkClick></a:rPr>"#
        ));
        assert_eq!(style.color.to_uppercase(), "#FF0000");
        assert_eq!(style.underline, Some(true));
    }

    #[test]
    fn a_round_rectangle_and_a_star_keep_their_outer_shadow_on_import() {
        let shadow = r#"<a:effectLst><a:outerShdw blurRad="50800" dist="38100" dir="5400000" algn="tl" rotWithShape="0"><a:srgbClr val="000000"><a:alpha val="40000"/></a:srgbClr></a:outerShdw></a:effectLst>"#;
        let shape = |id: u32, name: &str, prst: &str, x: i64| {
            format!(
                r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{name}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="500000"/><a:ext cx="1500000" cy="1500000"/></a:xfrm><a:prstGeom prst="{prst}"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="FFFFFF"/></a:solidFill>{shadow}</p:spPr></p:sp>"#
            )
        };
        let shapes = format!("{}{}", shape(2, "Rounded", "roundRect", 500_000), shape(3, "Star", "star5", 3_000_000));
        let package = deck_with_slide("", &shapes, &[LAYOUT], None);
        let page = first_page(&package);
        let shadowed: Vec<&designllm_contracts::Node> = page.page.nodes.iter().filter(|node| !node.style.shadows.is_empty()).collect();
        assert_eq!(shadowed.len(), 2, "both presets keep their shadow");
        for node in shadowed {
            assert_eq!(node.style.shadows.len(), 1);
            assert_eq!(node.kind, NodeKind::Rectangle);
        }
    }

    #[test]
    fn only_embedded_ole_previews_can_reuse_zero() {
        let preview = r#"<p:oleObj><p:pic><p:nvPicPr><p:cNvPr id="0"/></p:nvPicPr></p:pic></p:oleObj>"#;
        let package = deck_with_slide("", &preview.repeat(2), &[LAYOUT], None);
        first_page(&package);
        let picture = r#"<p:pic><p:nvPicPr><p:cNvPr id="0"/></p:nvPicPr></p:pic>"#;
        let package = deck_with_slide("", &picture.repeat(2), &[LAYOUT], None);
        assert!(read_presentation(&package, &asset_put).err().unwrap().message.contains("duplicate shape id"));
    }

    #[test]
    fn deeply_nested_groups_are_drawn_to_the_depth_limit_without_exhausting_the_stack() {
        let shape = |id: usize| {
            format!(
                r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="S{id}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="100" cy="100"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:sp>"#
            )
        };
        let levels = 20_000;
        let mut shapes = String::new();
        for level in 0..levels {
            shapes.push_str(&format!(r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="{}" name="G"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>"#, 100_000 + level));
            if level == 1 {
                shapes.push_str(&shape(3));
            }
        }
        shapes.push_str(&shape(2));
        shapes.push_str(&"</p:grpSp>".repeat(levels));
        let package = deck_with_slide("", &shapes, &[LAYOUT], None);
        let page = first_page(&package);
        let drawn = |id: &str| page.map.display.iter().any(|item| item.node.id.ends_with(&format!(":{id}")));
        assert!(drawn("3"), "a shape in a shallow group is drawn");
        assert!(!drawn("2"), "the shape below the depth limit is not drawn");
        assert!(page.diagnostics.iter().any(|d| d.code == "PPTX_LAYOUT_GRAPHICS_NOT_DRAWN"));
    }
}
