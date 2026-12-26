//! Writes the model back into a copy of the original package.
//!
//! The original bytes are the base. Each modelled shape is compared with its source state, which the same
//! reader produced when the file was opened. Only the differing spans are replaced. Unmodelled content,
//! unchanged paragraphs, and unchanged parts keep their original bytes. New shapes, pages, notes, and
//! pictures are generated from the model. Mapping records supply every shape and page identifier, so the
//! writer allocates only relationship ids.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use designllm_contracts::{
    sha256, AssetRef, AssetStore, Diagnostic, DltError, DltResult, ErrorCode, LineEnd, Node, NodeKind, Page, Rect, Shadow,
    StrokeDash, Style, TextListKind, VerticalAlign,
};
use designllm_package::opc::{self, ContentTypes, Relationship};
use designllm_package::xml::{self as pxml, Splice};
use designllm_package::Package;
use roxmltree::{Document, Node as XNode};

use crate::editable;
use crate::model::{self, BodyMap, Mappings, PageMap, ShapeMap, ORIGIN_ADDED, ORIGIN_COPY, ORIGIN_SOURCE};
use crate::ns::{self, NS_A, NS_P, NS_P14, NS_R};
use crate::reader::{align_attr, read_presentation, ParaSpans, ReadNotes, ReadPage, ReadShape, ShapeSpans, UnitKind, UnitSpans};
use crate::text::{ParaProps, Para, RichText, Unit, BREAK_CHAR, NUMBERING_SCHEMES};
use crate::theme::{normalize_hex, run_style, FALLBACK_FONT};
use crate::xmlx::{self, child, children, elements, malformed, span};

/// Everything the writer needs for one save.
pub struct WriteInput<'a> {
    /// The original package, from the immutable asset.
    pub base: &'a Package,
    /// Current pages in presentation order.
    pub pages: &'a [Page],
    /// Mapping records keyed by page id and node id.
    pub mappings: &'a Mappings,
    /// The layout part each page uses, keyed by page id. A page without an entry keeps the layout its slide has.
    pub layouts: &'a BTreeMap<String, String>,
    /// Canonical store, used to read the bytes of pictures added in this session.
    pub assets: &'a dyn AssetStore,
}

const FILL_NAMES: [&str; 6] = ["noFill", "solidFill", "gradFill", "blipFill", "pattFill", "grpFill"];
/// Schema successors of the fill slot in `CT_ShapeProperties`.
const SPPR_FILL_SUCCESSORS: [&str; 6] = ["ln", "effectLst", "effectDag", "scene3d", "sp3d", "extLst"];
const SPPR_LN_SUCCESSORS: [&str; 5] = ["effectLst", "effectDag", "scene3d", "sp3d", "extLst"];
/// Schema successors of `a:effectLst` in `CT_ShapeProperties` (`effectDag` is refused where a shadow is written).
const SPPR_EFFECT_SUCCESSORS: [&str; 3] = ["scene3d", "sp3d", "extLst"];
/// Children of `a:ln` that follow `a:prstDash` in the schema order (the fill comes before it).
const LN_DASH_SUCCESSORS: [&str; 7] = ["custDash", "round", "bevel", "miter", "headEnd", "tailEnd", "extLst"];
/// Schema successors of the fill slot in `CT_TextCharacterProperties`.
const RPR_FILL_SUCCESSORS: [&str; 15] = [
    "effectLst", "effectDag", "highlight", "uLnTx", "uLn", "uFillTx", "uFill", "latin", "ea", "cs", "sym", "hlinkClick",
    "hlinkMouseOver", "rtl", "extLst",
];
const RPR_LATIN_SUCCESSORS: [&str; 7] = ["ea", "cs", "sym", "hlinkClick", "hlinkMouseOver", "rtl", "extLst"];
const RPR_EA_SUCCESSORS: [&str; 6] = ["cs", "sym", "hlinkClick", "hlinkMouseOver", "rtl", "extLst"];
/// Schema successors of `CT_TextParagraphProperties` children.
const PPR_LNSPC_SUCCESSORS: [&str; 15] = [
    "spcBef", "spcAft", "buClrTx", "buClr", "buSzTx", "buSzPct", "buSzPts", "buFontTx", "buFont", "buNone", "buAutoNum",
    "buChar", "buBlip", "tabLst", "defRPr",
];
const PPR_SPCBEF_SUCCESSORS: [&str; 14] = [
    "spcAft", "buClrTx", "buClr", "buSzTx", "buSzPct", "buSzPts", "buFontTx", "buFont", "buNone", "buAutoNum", "buChar",
    "buBlip", "tabLst", "defRPr",
];
const PPR_SPCAFT_SUCCESSORS: [&str; 13] = [
    "buClrTx", "buClr", "buSzTx", "buSzPct", "buSzPts", "buFontTx", "buFont", "buNone", "buAutoNum", "buChar", "buBlip",
    "tabLst", "defRPr",
];
/// The bullet elements of `CT_TextParagraphProperties`, which form one run of siblings in schema order.
const PPR_BULLET_NAMES: [&str; 11] =
    ["buClrTx", "buClr", "buSzTx", "buSzPct", "buSzPts", "buFontTx", "buFont", "buNone", "buAutoNum", "buChar", "buBlip"];
const PPR_BULLET_SUCCESSORS: [&str; 3] = ["tabLst", "defRPr", "extLst"];
/// Presentation children that follow `p:sldIdLst` in schema order.
const PRES_AFTER_SLDIDLST: [&str; 11] = [
    "sldSz", "notesSz", "smartTags", "embeddedFontLst", "custShowLst", "photoAlbum", "custDataLst", "kinsoku",
    "defaultTextStyle", "modifyVerifier", "extLst",
];

/// A parsed part whose ranges are absolute byte offsets of the original bytes.
struct Parsed<'a> {
    xml: &'a [u8],
    doc: Document<'a>,
    offset: usize,
}

impl<'a> Parsed<'a> {
    fn new(xml: &'a [u8]) -> DltResult<Self> {
        let (doc, offset) = xmlx::parse(xml)?;
        Ok(Self { xml, doc, offset })
    }

    fn span(&self, node: XNode<'_, '_>) -> Range<usize> {
        span(node, self.offset)
    }

    /// The element whose start tag begins at the absolute offset `start`.
    fn at(&self, start: usize) -> DltResult<XNode<'_, 'a>> {
        self.doc
            .descendants()
            .find(|n| n.is_element() && n.range().start + self.offset == start)
            .ok_or_else(|| malformed(format!("no element starts at byte {start}")))
    }

    /// The original bytes. Absolute offsets index into these bytes.
    fn xml(&self) -> &'a [u8] {
        self.xml
    }

    fn root(&self) -> XNode<'_, 'a> {
        self.doc.root_element()
    }
}

/// Writes the model into a new package. The result is ready for `Package::encode`.
pub fn write_pptx(input: &WriteInput<'_>) -> DltResult<(Package, Vec<Diagnostic>)> {
    // Refused before any part is written: a v1.2 value in the model has no PPTX form yet.
    input.pages.iter().try_for_each(|page| crate::guard::check_page(page, "in PPTX output"))?;
    let hash_put = |bytes: &[u8], mime: &str| -> DltResult<AssetRef> {
        Ok(AssetRef { sha256: sha256(bytes), mime: mime.to_string(), bytes: bytes.len() as u64 })
    };
    let (presentation, sources) = read_presentation(input.base, &hash_put)?;
    let base_pres = input.base.part(ns::PRESENTATION_PART)?.to_vec();
    let base_pres_rels = opc::parse_rels(input.base.part(ns::PRESENTATION_RELS_PART)?)?;
    let base_ct = ContentTypes::parse(input.base.part(opc::CONTENT_TYPES_PART)?)?;
    let mut ct = base_ct.clone();
    let mut out = input.base.clone();
    let mut pres_rels = base_pres_rels.clone();
    let mut losses: Vec<Diagnostic> = Vec::new();

    // Plan the pages in their new order.
    let mut planned: Vec<(&Page, PageMap, Option<&ReadPage>)> = Vec::new();
    let mut seen_sld = BTreeSet::new();
    let mut seen_parts = BTreeSet::new();
    for page in input.pages {
        let map: PageMap = mapping(input.mappings, &page.id)?;
        if !seen_sld.insert(map.sld_id) {
            return Err(malformed(format!("sldId {} is used by two pages", map.sld_id)));
        }
        if !seen_parts.insert(map.part.to_ascii_lowercase()) {
            return Err(malformed(format!("slide part {} is used by two pages", map.part)));
        }
        let source = match map.origin.as_str() {
            ORIGIN_SOURCE => {
                let found = sources
                    .iter()
                    .find(|s| s.map.sld_id == map.sld_id)
                    .ok_or_else(|| malformed(format!("source page {} is missing from the original package", page.id)))?;
                Some(found)
            }
            // A copy is written from the slide part of the original package, which is still there when the copy is made.
            ORIGIN_COPY => {
                let original = map.copy_of.as_deref().ok_or_else(|| malformed(format!("copy {} names no original slide", page.id)))?;
                let found = sources
                    .iter()
                    .find(|s| s.map.part == original)
                    .ok_or_else(|| malformed(format!("original slide {original} of copy {} is missing from the original package", page.id)))?;
                Some(found)
            }
            ORIGIN_ADDED => None,
            _ => return Err(malformed(format!("unknown origin for page {}", page.id))),
        };
        planned.push((page, map, source));
    }

    // Remove source slides that the model no longer contains, with their notes.
    let kept: BTreeSet<u32> = planned.iter().filter(|(_, _, s)| s.is_some()).map(|(_, m, _)| m.sld_id).collect();
    let removed: Vec<&ReadPage> = sources.iter().filter(|s| !kept.contains(&s.map.sld_id)).collect();
    for source in &removed {
        remove_slide(&mut out, &mut ct, &mut pres_rels, source)?;
    }

    // The notes master is shared. Create one only when a page needs a notes slide and none exists.
    // A copy always gets its own notes slide, so it needs the master whenever it has notes.
    let needs_notes = planned
        .iter()
        .any(|(_, map, source)| map.notes_part.is_some() && (map.origin != ORIGIN_SOURCE || source.map_or(true, |s| s.notes.is_none())));
    let mut notes_master_part: Option<String> = presentation.notes_master.clone();
    let mut created_notes_master_rid: Option<String> = None;
    if needs_notes && notes_master_part.is_none() {
        let (rid, part) = create_notes_master(&mut out, &mut ct, &mut pres_rels, input.base)?;
        created_notes_master_rid = Some(rid);
        notes_master_part = Some(part);
    }

    let layout = first_layout(input.base)?;
    let mut entries: Vec<(u32, String)> = Vec::with_capacity(planned.len());
    // The sld id of each copy, and the sld id of the original it was copied from. The copy joins that section.
    let mut joins: BTreeMap<u32, u32> = BTreeMap::new();
    for (page, map, source) in &planned {
        // Only an original slide keeps its relationship. A copy and an added page are new parts.
        let fresh = map.origin != ORIGIN_SOURCE;
        let rid = match source {
            Some(source) if !fresh => {
                if map.sld_id != source.map.sld_id || map.part != source.map.part {
                    return Err(malformed(format!("page {} changed its slide identity", page.id)));
                }
                source.map.rel_id.clone()
            }
            _ => {
                let rid = next_rel_id(&pres_rels);
                pres_rels.push(Relationship {
                    id: rid.clone(),
                    rel_type: ns::REL_SLIDE.to_string(),
                    target: relative(ns::PRESENTATION_PART, &map.part),
                    external: false,
                });
                rid
            }
        };
        if map.origin == ORIGIN_COPY {
            if let Some(original) = source {
                joins.insert(map.sld_id, original.map.sld_id);
            }
        }
        entries.push((map.sld_id, rid));
        // A new slide takes the layout the model names, else the deck's first layout. An existing slide moves only when the
        // model names a layout for it.
        let wanted = input.layouts.get(&page.id).map(String::as_str);
        let layout_part = if source.is_none() { wanted.or(layout.as_deref()) } else { wanted };
        write_page(&mut out, &mut ct, input, layout_part, notes_master_part.as_deref(), page, map, *source, fresh, &mut losses)?;
    }
    if !removed.is_empty() {
        check_removed_slide_references(&out, &base_pres, &pres_rels, &removed)?;
    }

    let pres_bytes = presentation_xml(&base_pres, &entries, created_notes_master_rid.as_deref(), &joins)?;
    out.set_part(ns::PRESENTATION_PART, pres_bytes)?;
    if pres_rels != base_pres_rels {
        out.set_part(ns::PRESENTATION_RELS_PART, opc::rels_to_xml(&pres_rels))?;
    }
    if ct != base_ct {
        out.set_part(opc::CONTENT_TYPES_PART, ct.to_xml())?;
    }
    Ok((out, losses))
}

/// Mapping record lookup with a precise error.
pub(crate) fn mapping<T: for<'de> serde::Deserialize<'de>>(mappings: &Mappings, id: &str) -> DltResult<T> {
    let value = mappings
        .get(id)
        .ok_or_else(|| DltError::new(ErrorCode::IntegrityError, format!("no mapping record for {id}")))?;
    model::from_value(id, value)
}

fn remove_slide(out: &mut Package, ct: &mut ContentTypes, pres_rels: &mut Vec<Relationship>, source: &ReadPage) -> DltResult<()> {
    let mut parts = vec![source.map.part.clone()];
    if let Some(notes) = &source.map.notes_part {
        parts.push(notes.clone());
    }
    for part in parts {
        let rels_part = opc::rels_part_for(&part);
        if out.has_part(&rels_part) {
            out.remove_part(&rels_part)?;
        }
        if out.has_part(&part) {
            out.remove_part(&part)?;
        }
        ct.remove_override(&part);
    }
    pres_rels.retain(|r| r.id != source.map.rel_id);
    Ok(())
}

const REL_VIDEO: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/video";
const REL_AUDIO: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/audio";
const REL_MEDIA: &str = "http://schemas.microsoft.com/office/2007/relationships/media";

/// Relationship types whose target a copy of a slide gets its own copy of. Pictures and media stay shared.
pub(crate) fn is_owned_rel_type(rel_type: &str) -> bool {
    !(rel_type == ns::REL_IMAGE
        || ns::is_managed_rel_type(rel_type)
        || rel_type == REL_VIDEO
        || rel_type == REL_AUDIO
        || rel_type == REL_MEDIA)
}

/// Copies `part` under a free name, with its content type and relationships, and recursively the owned parts those
/// relationships point at. `copies` maps each original part to its copy, so two relationships that point at one part
/// get one copy between them.
fn clone_owned_part(
    out: &mut Package,
    ct: &mut ContentTypes,
    base: &Package,
    part: &str,
    copies: &mut BTreeMap<String, String>,
) -> DltResult<String> {
    if let Some(copy) = copies.get(part) {
        return Ok(copy.clone());
    }
    let copy = free_copy_name(out, base, part);
    copies.insert(part.to_string(), copy.clone());
    out.set_part(&copy, base.part(part)?.to_vec())?;
    if let Some(content_type) = ct.content_type_for(part).map(str::to_string) {
        ct.set_override(&copy, &content_type);
    }
    let part_rels = opc::rels_part_for(part);
    if base.has_part(&part_rels) {
        let mut rels = opc::parse_rels(base.part(&part_rels)?)?;
        for rel in rels.iter_mut() {
            if rel.external || !is_owned_rel_type(&rel.rel_type) {
                continue;
            }
            let target = opc::resolve_target(part, &rel.target)?;
            let child = clone_owned_part(out, ct, base, &target, copies)?;
            rel.target = relative(&copy, &child);
        }
        out.set_part(&opc::rels_part_for(&copy), opc::rels_to_xml(&rels))?;
    }
    Ok(copy)
}

/// A new part name beside `part` that neither package has: `ppt/comments/comment1.xml` gives `ppt/comments/comment2.xml`.
fn free_copy_name(out: &Package, base: &Package, part: &str) -> String {
    let (stem, extension) = match part.rfind('.') {
        Some(dot) => (&part[..dot], &part[dot..]),
        None => (part, ""),
    };
    let stem = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    (1..)
        .map(|n| format!("{stem}{n}{extension}"))
        .find(|name| !out.has_part(name) && !base.has_part(name))
        .expect("an unbounded count finds a free name")
}

/// Refuses removing a slide that something kept still points at: a custom show of the presentation (`p:custShowLst`)
/// or a relationship of another part, such as a hyperlink jump from another slide. Both are preserved as they are, so
/// the removal would leave them dangling and the package check would refuse every later save. Run on the written
/// package, with the final presentation relationships `pres_rels` (their part is written last).
fn check_removed_slide_references(out: &Package, presentation: &[u8], pres_rels: &[Relationship], removed: &[&ReadPage]) -> DltResult<()> {
    let refused = |slide: &str, by: String| {
        DltError::unsupported(format!("slide {slide} cannot be removed: {by} still points at it; remove that reference first"))
    };
    let parsed = Parsed::new(presentation)?;
    if let Some(list) = child(parsed.root(), NS_P, "custShowLst") {
        for show in children(list, NS_P, "custShow") {
            for rid in show.descendants().filter(|n| xmlx::is_el(*n, NS_P, "sld")).filter_map(|n| n.attribute((NS_R, "id"))) {
                if let Some(slide) = removed.iter().find(|s| s.map.rel_id == rid) {
                    return Err(refused(&slide.map.part, format!("the custom show {:?}", show.attribute("name").unwrap_or_default())));
                }
            }
        }
    }
    // Each part the removal deleted, with the slide it belonged to.
    let gone: BTreeMap<&str, &str> = removed
        .iter()
        .flat_map(|s| std::iter::once(&s.map.part).chain(s.map.notes_part.as_ref()).map(|part| (part.as_str(), s.map.part.as_str())))
        .filter(|(part, _)| !out.has_part(part))
        .collect();
    for name in out.names() {
        let Some(owner) = opc::owner_for_rels(&name) else { continue };
        let read;
        let rels: &[Relationship] = if name == ns::PRESENTATION_RELS_PART {
            pres_rels
        } else {
            read = opc::parse_rels(out.part(&name)?)?;
            &read
        };
        for rel in rels.iter().filter(|r| !r.external) {
            let Ok(target) = opc::resolve_target(&owner, &rel.target) else { continue };
            if let Some(slide) = gone.get(target.as_str()) {
                return Err(refused(slide, format!("relationship {} of {}", rel.id, if owner.is_empty() { "the package" } else { &owner })));
            }
        }
    }
    Ok(())
}

/// Part of the first slide layout of the first master. New slides attach to it.
fn first_layout(package: &Package) -> DltResult<Option<String>> {
    let pres = Parsed::new(package.part(ns::PRESENTATION_PART)?)?;
    let Some(master_id) = child(pres.root(), NS_P, "sldMasterIdLst")
        .and_then(|l| child(l, NS_P, "sldMasterId"))
        .and_then(|e| e.attribute((NS_R, "id")))
    else {
        return Ok(None);
    };
    let pres_rels = opc::parse_rels(package.part(ns::PRESENTATION_RELS_PART)?)?;
    let Some(master_rel) = pres_rels.iter().find(|r| r.id == master_id) else {
        return Ok(None);
    };
    let master = opc::resolve_target(ns::PRESENTATION_PART, &master_rel.target)?;
    let master_rels = match package.part(&opc::rels_part_for(&master)) {
        Ok(bytes) => opc::parse_rels(bytes)?,
        Err(_) => return Ok(None),
    };
    match master_rels.iter().find(|r| r.rel_type == ns::REL_SLIDE_LAYOUT) {
        Some(rel) => Ok(Some(opc::resolve_target(&master, &rel.target)?)),
        None => Ok(None),
    }
}

/// Creates a notes master with a copy of the master theme. Returns the presentation relationship id and the part.
fn create_notes_master(out: &mut Package, ct: &mut ContentTypes, pres_rels: &mut Vec<Relationship>, base: &Package) -> DltResult<(String, String)> {
    let theme_bytes = master_theme_bytes(base)?;
    let master_part = free_part("ppt/notesMasters/notesMaster", ".xml", out);
    let theme_part = free_part("ppt/theme/theme", ".xml", out);
    out.set_part(&theme_part, theme_bytes)?;
    ct.set_override(&theme_part, ns::CT_THEME);
    out.set_part(&master_part, notes_master_xml())?;
    ct.set_override(&master_part, ns::CT_NOTES_MASTER);
    out.set_part(
        &opc::rels_part_for(&master_part),
        opc::rels_to_xml(&[Relationship {
            id: "rId1".into(),
            rel_type: ns::REL_THEME.into(),
            target: relative(&master_part, &theme_part),
            external: false,
        }]),
    )?;
    let rid = next_rel_id(pres_rels);
    pres_rels.push(Relationship {
        id: rid.clone(),
        rel_type: ns::REL_NOTES_MASTER.into(),
        target: relative(ns::PRESENTATION_PART, &master_part),
        external: false,
    });
    Ok((rid, master_part))
}

/// First unused `prefix N suffix` name, starting at 1 for notes masters and at 2 for themes.
fn free_part(prefix: &str, suffix: &str, out: &Package) -> String {
    let mut number = if prefix.contains("theme") { 2 } else { 1 };
    loop {
        let candidate = format!("{prefix}{number}{suffix}");
        if !out.has_part(&candidate) {
            return candidate;
        }
        number += 1;
    }
}

fn master_theme_bytes(base: &Package) -> DltResult<Vec<u8>> {
    let pres = Parsed::new(base.part(ns::PRESENTATION_PART)?)?;
    let pres_rels = opc::parse_rels(base.part(ns::PRESENTATION_RELS_PART)?)?;
    let master_rid = child(pres.root(), NS_P, "sldMasterIdLst")
        .and_then(|l| child(l, NS_P, "sldMasterId"))
        .and_then(|e| e.attribute((NS_R, "id")));
    let master = master_rid
        .and_then(|rid| pres_rels.iter().find(|r| r.id == rid))
        .map(|r| opc::resolve_target(ns::PRESENTATION_PART, &r.target))
        .transpose()?
        .ok_or_else(|| malformed("no slide master to take a theme from"))?;
    let master_rels = opc::parse_rels(base.part(&opc::rels_part_for(&master))?)?;
    let theme = master_rels
        .iter()
        .find(|r| r.rel_type == ns::REL_THEME)
        .ok_or_else(|| malformed("slide master has no theme"))?;
    Ok(base.part(&opc::resolve_target(&master, &theme.target)?)?.to_vec())
}

/// Writes one slide: its XML, its relationships, its notes, and its pictures.
#[allow(clippy::too_many_arguments)]
fn write_page(
    out: &mut Package,
    ct: &mut ContentTypes,
    input: &WriteInput<'_>,
    layout: Option<&str>,
    notes_master: Option<&str>,
    page: &Page,
    map: &PageMap,
    source: Option<&ReadPage>,
    fresh: bool,
    losses: &mut Vec<Diagnostic>,
) -> DltResult<()> {
    let base_slide: Vec<u8> = match source {
        Some(s) => input.base.part(&s.map.part)?.to_vec(),
        None => new_slide_skeleton(),
    };
    let mut rels: Vec<Relationship> = match source {
        // A copy has a part of its own: the original's notes relationship is left out, and the notes below add the copy's.
        Some(s) if fresh => s.relationships.iter().filter(|r| r.rel_type != ns::REL_NOTES_SLIDE).cloned().collect(),
        Some(s) => s.relationships.clone(),
        None => Vec::new(),
    };
    // A copy owns the parts its original points at (comments, tags, charts, diagrams, and the rest), and the parts those
    // point at in turn (a chart's embedded workbook and style parts). A part that two parts share makes PowerPoint refuse
    // the file or lets an edit of one copy change the other (bugs/slides-duplicate-shared-comments.md), so each copy gets
    // its own part. Pictures and media stay shared: they are content that several slides may point at.
    if let Some(original) = source.filter(|_| fresh) {
        let mut copies = BTreeMap::new();
        for rel in rels.iter_mut() {
            if rel.external || !is_owned_rel_type(&rel.rel_type) {
                continue;
            }
            let part = opc::resolve_target(&original.map.part, &rel.target)?;
            let copy = clone_owned_part(out, ct, input.base, &part, &mut copies)?;
            rel.target = relative(&map.part, &copy);
        }
    }
    match (source, layout) {
        (None, Some(layout)) => rels.push(Relationship {
            id: "rId1".into(),
            rel_type: ns::REL_SLIDE_LAYOUT.into(),
            target: relative(&map.part, layout),
            external: false,
        }),
        // An existing slide moves to the layout the model names; its other relationships stay as they are.
        (Some(_), Some(layout)) => {
            if let Some(rel) = rels.iter_mut().find(|r| r.rel_type == ns::REL_SLIDE_LAYOUT) {
                if opc::resolve_target(&map.part, &rel.target)? != layout {
                    rel.target = relative(&map.part, layout);
                }
            }
        }
        _ => {}
    }

    // Node identity. The stacking order is the node order; `reorder_shapes` puts the shapes in it after the splices.
    let mut node_maps: Vec<(&Node, ShapeMap)> = Vec::with_capacity(page.nodes.len());
    for node in &page.nodes {
        node_maps.push((node, mapping(input.mappings, &node.id)?));
    }
    let source_position: BTreeMap<u32, usize> = source
        .map(|s| s.shapes.iter().enumerate().map(|(i, sh)| (sh.map.cnvpr_id, i)).collect())
        .unwrap_or_default();
    let mut seen_cnvpr = BTreeSet::new();
    for (node, node_map) in &node_maps {
        if !seen_cnvpr.insert(node_map.cnvpr_id) {
            return Err(malformed(format!("two nodes share shape id {}", node_map.cnvpr_id)));
        }
        match node_map.origin.as_str() {
            ORIGIN_SOURCE => {
                // The shape's place in the source may differ from its node position; `reorder_shapes` restores the order.
                if !source_position.contains_key(&node_map.cnvpr_id) {
                    return Err(malformed(format!("node {} has no source shape", node.id)));
                }
            }
            ORIGIN_ADDED => {}
            other => return Err(malformed(format!("unknown origin {other} for node {}", node.id))),
        }
    }
    let kept_source: BTreeSet<u32> = node_maps.iter().filter(|(_, m)| m.origin == ORIGIN_SOURCE).map(|(_, m)| m.cnvpr_id).collect();

    let parsed = Parsed::new(&base_slide)?;
    let decls = xmlx::in_scope_declarations(parsed.root());
    let c_sld = child(parsed.root(), NS_P, "cSld").ok_or_else(|| malformed("slide has no cSld"))?;
    let sp_tree = child(c_sld, NS_P, "spTree").ok_or_else(|| malformed("slide has no spTree"))?;
    let tree_range = parsed.span(sp_tree);

    let mut splices: Vec<Splice> = Vec::new();
    if let Some(source) = source {
        let node_by_cnvpr: BTreeMap<u32, (&Node, &ShapeMap)> = node_maps
            .iter()
            .filter(|(_, m)| m.origin == ORIGIN_SOURCE)
            .map(|(n, m)| (m.cnvpr_id, (*n, m)))
            .collect();
        for shape in &source.shapes {
            match node_by_cnvpr.get(&shape.map.cnvpr_id) {
                None => splices.push(Splice { range: shape.spans.element.clone(), replacement: Vec::new() }),
                Some((node, node_map)) => {
                    if node.kind == NodeKind::Image && node.asset != shape.node.asset {
                        replace_picture(out, ct, input, &base_slide, &mut rels, &map.part, shape, node, node_map)?;
                    }
                    splices.extend(diff_shape(&base_slide, &decls, shape, node, node_map, losses)?);
                }
            }
        }
        for id in &kept_source {
            if !source.shapes.iter().any(|s| s.map.cnvpr_id == *id) {
                return Err(malformed(format!("kept shape {id} is not in the source slide")));
            }
        }
    }

    // New shapes. A picture takes a new relationship that points at its media part.
    let mut new_xml = String::new();
    for (node, node_map) in node_maps.iter().filter(|(_, m)| m.origin == ORIGIN_ADDED) {
        match node.kind {
            NodeKind::Path => new_xml.push_str(&path_shape_xml(node, node_map, losses)?),
            NodeKind::Video => return Err(DltError::unsupported("NodeKind::Video is not written to PPTX yet")),
            NodeKind::Image => {
                let asset = node.asset.as_ref().ok_or_else(|| malformed("picture node has no asset"))?;
                let media = node_map.media_part.clone().ok_or_else(|| malformed("picture node has no media part"))?;
                let bytes = input.assets.read(asset)?;
                if sha256(&bytes) != asset.sha256 || !ns::magic_matches(&asset.mime, &bytes) {
                    return Err(DltError::invalid("picture bytes do not match their declared type or hash"));
                }
                if !out.has_part(&media) {
                    out.set_part(&media, bytes)?;
                }
                let extension = ns::extension_for_mime(&asset.mime)
                    .ok_or_else(|| DltError::unsupported("this picture format cannot be written"))?;
                if ct.defaults.get(extension).is_none() {
                    ct.set_default(extension, &asset.mime);
                }
                let rid = next_rel_id(&rels);
                rels.push(Relationship { id: rid.clone(), rel_type: ns::REL_IMAGE.into(), target: relative(&map.part, &media), external: false });
                new_xml.push_str(&picture_xml(node, node_map, &rid)?);
            }
            NodeKind::Line => new_xml.push_str(&connector_xml(node, node_map)?),
            NodeKind::Text | NodeKind::Rectangle | NodeKind::Ellipse => new_xml.push_str(&shape_xml(node, node_map, losses)?),
            NodeKind::Group => return Err(DltError::unsupported("group nodes cannot be created in this release")),
        }
    }
    if !new_xml.is_empty() {
        let content = pxml::content_range(&base_slide, &tree_range)?.ok_or_else(|| malformed("spTree has no content"))?;
        splices.push(pxml::insert_at(content.end, &new_xml));
    }
    let slide_xml = pxml::apply_checked(&base_slide, splices)?;
    let order: Vec<u32> = node_maps.iter().map(|(_, m)| m.cnvpr_id).collect();
    let slide_xml = reorder_shapes(&slide_xml, &order)?;

    // Pictures that the slide no longer references lose their relationship.
    let referenced = referenced_ids(&slide_xml)?;
    rels.retain(|r| !(r.rel_type == ns::REL_IMAGE && !referenced.contains(&r.id)));

    // Notes.
    if let Some(notes_part) = map.notes_part.as_deref() {
        // A copy never reuses the notes slide of its original.
        match if fresh { None } else { source.and_then(|s| s.notes.as_ref()) } {
            Some(existing) => {
                if existing.part != notes_part {
                    return Err(malformed("notes part changed identity"));
                }
                if source.is_some_and(|s| s.page.notes != page.notes) {
                    let bytes = input.base.part(&existing.part)?.to_vec();
                    out.set_part(&existing.part, patch_notes(&bytes, existing, &page.notes)?)?;
                }
            }
            None => {
                let master = notes_master.ok_or_else(|| malformed("notes need a notes master"))?;
                if !rels.iter().any(|r| r.rel_type == ns::REL_NOTES_SLIDE) {
                    let rid = next_rel_id(&rels);
                    rels.push(Relationship { id: rid, rel_type: ns::REL_NOTES_SLIDE.into(), target: relative(&map.part, notes_part), external: false });
                }
                out.set_part(notes_part, new_notes_xml(&page.notes)?)?;
                out.set_part(
                    &opc::rels_part_for(notes_part),
                    opc::rels_to_xml(&[
                        Relationship { id: "rId1".into(), rel_type: ns::REL_SLIDE.into(), target: relative(notes_part, &map.part), external: false },
                        Relationship { id: "rId2".into(), rel_type: ns::REL_NOTES_MASTER.into(), target: relative(notes_part, master), external: false },
                    ]),
                )?;
                ct.set_override(notes_part, ns::CT_NOTES_SLIDE);
            }
        }
    }

    out.set_part(&map.part, slide_xml)?;
    let rels_part = opc::rels_part_for(&map.part);
    let original_rels: Vec<Relationship> = if fresh { Vec::new() } else { source.map(|s| s.relationships.clone()).unwrap_or_default() };
    if rels.is_empty() {
        if out.has_part(&rels_part) {
            out.remove_part(&rels_part)?;
        }
    } else if fresh || rels != original_rels {
        out.set_part(&rels_part, opc::rels_to_xml(&rels))?;
    }
    if fresh {
        ct.set_override(&map.part, ns::CT_SLIDE);
    }
    Ok(())
}

/// Points an existing picture at the media part of its new asset. The picture keeps its relationship id, so its
/// XML bytes and their preservation regions do not change. The previous media part stays in the package, as a
/// removed picture's does, because the preservation manifest still lists it.
#[allow(clippy::too_many_arguments)]
fn replace_picture(
    out: &mut Package,
    ct: &mut ContentTypes,
    input: &WriteInput<'_>,
    base_slide: &[u8],
    rels: &mut [Relationship],
    slide_part: &str,
    source: &ReadShape,
    node: &Node,
    node_map: &ShapeMap,
) -> DltResult<()> {
    let asset = node.asset.as_ref().ok_or_else(|| malformed("picture node has no asset"))?;
    let media = node_map.media_part.clone().ok_or_else(|| malformed("picture node has no media part"))?;
    let rid = source.map.rel_id.clone().ok_or_else(|| malformed(format!("picture {} has no relationship", node.id)))?;
    let bytes = input.assets.read(asset)?;
    if sha256(&bytes) != asset.sha256 || !ns::magic_matches(&asset.mime, &bytes) {
        return Err(DltError::invalid("picture bytes do not match their declared type or hash"));
    }
    let extension = ns::extension_for_mime(&asset.mime).ok_or_else(|| DltError::unsupported("this picture format cannot be written"))?;
    // Retargeting changes every object that uses the relationship, so only this picture may use it.
    let parsed = Parsed::new(base_slide)?;
    let users = parsed
        .doc
        .descendants()
        .filter(|n| n.is_element() && n.attributes().any(|a| a.namespace() == Some(NS_R) && a.value() == rid.as_str()))
        .count();
    if users != 1 {
        return Err(DltError::unsupported(format!(
            "picture {} shares its image relationship with another object; replacing it is not supported",
            node.id
        )));
    }
    if out.has_part(&media) {
        if out.part(&media)? != bytes.as_slice() {
            return Err(malformed(format!("media part {media} already holds different content")));
        }
    } else {
        out.set_part(&media, bytes)?;
    }
    if ct.defaults.get(extension).is_none() {
        ct.set_default(extension, &asset.mime);
    }
    let rel = rels
        .iter_mut()
        .find(|r| r.id == rid && r.rel_type == ns::REL_IMAGE)
        .ok_or_else(|| malformed(format!("picture {} has no image relationship {rid}", node.id)))?;
    rel.target = relative(slide_part, &media);
    Ok(())
}

/// Shape-level differences between a source shape and its model node.
fn diff_shape(
    xml: &[u8],
    decls: &str,
    source: &ReadShape,
    node: &Node,
    node_map: &ShapeMap,
    losses: &mut Vec<Diagnostic>,
) -> DltResult<Vec<Splice>> {
    if node.kind != source.node.kind {
        return Err(DltError::unsupported("changing the kind of an existing shape is not supported"));
    }
    // A gradient is read from the source and written back unchanged. Writing a changed one, or a solid fill over a gradient,
    // is not supported, so it is refused rather than dropped.
    if node.style.gradient != source.node.style.gradient {
        return Err(DltError::unsupported("changing the gradient fill of an existing shape is not supported"));
    }
    if source.node.style.gradient.is_some() && node.style.fill != source.node.style.fill {
        return Err(DltError::unsupported("changing the fill of a gradient shape is not supported"));
    }
    if node_map.geometry != source.map.geometry {
        return Err(DltError::unsupported("changing the geometry preset of an existing shape is not supported"));
    }
    // A picture's asset is replaced by `replace_picture` before this function runs.
    if node.kind != NodeKind::Image && node.asset != source.node.asset {
        return Err(DltError::unsupported("an image asset can only belong to a picture"));
    }
    if node.kind == NodeKind::Path && node.ext.path != source.node.ext.path {
        return Err(DltError::unsupported(format!("changing the path of the vector shape {} is not supported", node.id)));
    }
    let parsed = Parsed::new(xml)?;
    let mut splices = Vec::new();
    if node.bounds != source.node.bounds {
        match (source.spans.off.clone(), source.spans.ext.clone()) {
            (Some(off), Some(ext)) => {
                splices.push(pxml::set_attribute(xml, &off, "x", &node.bounds.x.to_string())?);
                splices.push(pxml::set_attribute(xml, &off, "y", &node.bounds.y.to_string())?);
                splices.push(pxml::set_attribute(xml, &ext, "cx", &node.bounds.width.to_string())?);
                splices.push(pxml::set_attribute(xml, &ext, "cy", &node.bounds.height.to_string())?);
            }
            // A placeholder that inherits its position from the layout gets an xfrm of its own.
            _ => {
                let sp_pr = source.spans.sp_pr.clone().ok_or_else(|| malformed("shape has no spPr"))?;
                splices.push(own_xfrm_splice(xml, &sp_pr, &xfrm_xml(&node.bounds, false, false, None))?);
            }
        }
    }
    // A placeholder's kind, index and size follow the layout it is on (`layout_plan`). A mapping without an index
    // predates the element and is left as the source has it.
    let placeholder_changed = node_map.placeholder != source.map.placeholder
        || (node_map.placeholder_idx.is_some()
            && (node_map.placeholder_idx != source.map.placeholder_idx || node_map.placeholder_sz != source.map.placeholder_sz));
    if placeholder_changed {
        let ph = source.spans.ph.clone().ok_or_else(|| malformed("placeholder has no ph element"))?;
        splices.push(pxml::replace_element(&ph, &ph_element_xml(node_map)));
    }
    if node_map.rotation != source.map.rotation || node_map.flip_h != source.map.flip_h || node_map.flip_v != source.map.flip_v {
        let xfrm = source.spans.xfrm.clone().ok_or_else(|| malformed("shape has no xfrm element"))?;
        splices.extend(turn_splices(xml, &xfrm, node_map.rotation, node_map.flip_h, node_map.flip_v)?);
    }
    if node.style.fill != source.node.style.fill {
        let fragment = fill_fragment(&node.style.fill)?;
        match &source.spans.fill {
            Some(existing) => splices.push(pxml::replace_element(existing, &fragment)),
            None => {
                let sp_pr = source.spans.sp_pr.clone().ok_or_else(|| malformed("shape has no spPr"))?;
                splices.push(insert_before_successor(&parsed, &sp_pr, &SPPR_FILL_SUCCESSORS, &fragment)?);
            }
        }
    }
    let outline_changed = node.style.stroke != source.node.style.stroke || node.style.stroke_width != source.node.style.stroke_width;
    let legacy_marker_mapping = node.kind == NodeKind::Line
        && node_map.arrow
        && node.style.stroke_start.is_none()
        && node.style.stroke_end.is_none()
        && !node_map.unmapped_head_end
        && !node_map.unmapped_tail_end
        && !node_map.custom_head_end_size
        && !node_map.custom_tail_end_size;
    let start_changed = !legacy_marker_mapping
        && (node.style.stroke_start != source.node.style.stroke_start
            || node_map.unmapped_head_end != source.map.unmapped_head_end);
    let end_changed = !legacy_marker_mapping
        && (node.style.stroke_end != source.node.style.stroke_end
            || node_map.unmapped_tail_end != source.map.unmapped_tail_end);
    let dash_changed = node.style.stroke_dash != source.node.style.stroke_dash;
    if outline_changed || start_changed || end_changed || dash_changed {
        match &source.spans.ln {
            None => splices.extend(line_splices(&parsed, source, &node.style)?),
            Some(ln) => {
                let mut ln_splices = Vec::new();
                if outline_changed {
                    ln_splices.extend(line_splices(&parsed, source, &node.style)?);
                }
                if dash_changed {
                    ln_splices.extend(dash_splices(&parsed, ln, node.style.stroke_dash)?);
                }
                if start_changed {
                    ln_splices.extend(line_end_splices(&parsed, source, "headEnd", source.node.style.stroke_start, source.map.unmapped_head_end, node.style.stroke_start, node_map.unmapped_head_end)?);
                }
                if end_changed {
                    ln_splices.extend(line_end_splices(&parsed, source, "tailEnd", source.node.style.stroke_end, source.map.unmapped_tail_end, node.style.stroke_end, node_map.unmapped_tail_end)?);
                }
                splices.extend(open_empty_line(parsed.xml(), ln, ln_splices)?);
            }
        }
    }
    let mut anchor_changed = node.style.vertical_align != source.node.style.vertical_align;
    let fit = &node_map.body;
    if fit.shrink_fit && (fit.font_scale, fit.line_reduction) != (source.map.body.font_scale, source.map.body.line_reduction) {
        let tx = source.spans.tx_body.as_ref().ok_or_else(|| malformed("missing text body for autofit"))?;
        let body = child(parsed.at(tx.start)?, NS_A, "bodyPr").ok_or_else(|| malformed("missing bodyPr for autofit"))?;
        let scale = (fit.font_scale != 100_000).then(|| fit.font_scale.to_string());
        let reduction = (fit.line_reduction != 0).then(|| fit.line_reduction.to_string());
        let attrs = [("fontScale", scale), ("lnSpcReduction", reduction)];
        if let Some(auto) = child(body, NS_A, "normAutofit") {
            for (name, value) in attrs {
                splices.extend(flag_attribute_splices(xml, &parsed.span(auto), name, value.as_deref())?);
            }
        } else {
            let mut fragment = String::from("<a:normAutofit");
            for (name, value) in attrs {
                if let Some(value) = value {
                    fragment.push_str(&format!(" {name}=\"{value}\""));
                }
            }
            fragment.push_str("/>");
            let mut insert = child_splice(&parsed, &body, "normAutofit", &fragment, &["scene3d", "sp3d", "flatTx", "extLst"])?;
            // Expanding <bodyPr/> replaces the whole element, including any alignment change.
            if anchor_changed && !insert.range.is_empty() {
                let bytes = &insert.replacement;
                let set = pxml::set_attribute(bytes, &(0..bytes.len()), "anchor", anchor_value(&node.style))?;
                insert.replacement = pxml::apply(bytes, vec![set])?;
                anchor_changed = false;
            }
            splices.push(insert);
        }
    }
    if anchor_changed {
        splices.extend(anchor_splices(&parsed, source, &node.style)?);
    }
    if node.style.shadows != source.node.style.shadows {
        splices.extend(effect_splices(&parsed, source, &node.style.shadows, &node.id, losses)?);
    }
    let source_rich = RichText::from_parts(&source.node.text, &source.map.paragraphs)?;
    let target_rich = RichText::from_parts(&node.text, &node_map.paragraphs)?;
    if source_rich != target_rich {
        splices.extend(shape_text_splices(xml, decls, &parsed, source, &source_rich, &target_rich)?);
    }
    Ok(splices)
}

/// Outline changes: the `a:ln` colour and width, or a new `a:ln` when the shape has none. An existing `a:ln` changes only what
/// the model changed: its fill when the colour changed, and `w` when the width changed. An unchanged width keeps the
/// original attribute bytes, whatever they are (out of range, negative, or absent). A new `a:ln` takes a checked width.
fn line_splices(parsed: &Parsed<'_>, source: &ReadShape, style: &Style) -> DltResult<Vec<Splice>> {
    let stroke = style.stroke.as_str();
    if stroke.starts_with("unsupported:") {
        return Err(DltError::unsupported("this outline cannot be written back exactly"));
    }
    match &source.spans.ln {
        Some(ln) => {
            let mut out = Vec::new();
            if style.stroke != source.node.style.stroke {
                out.extend(outline_fill_splices(parsed, ln, stroke)?);
            }
            if style.stroke_width != source.node.style.stroke_width {
                let width = crate::v12::checked_line_width(style.stroke_width, &source.node.id)?;
                out.push(pxml::set_attribute(parsed.xml(), ln, "w", &width.to_string())?);
            }
            Ok(out)
        }
        None => {
            let sp_pr = source.spans.sp_pr.clone().ok_or_else(|| malformed("shape has no spPr"))?;
            let width = crate::v12::checked_line_width(style.stroke_width, &source.node.id)?;
            let fill = line_fill(stroke)?;
            let markers = crate::v12::line_end_xml(style);
            let dash = style.stroke_dash.map(prst_dash_xml).unwrap_or_default();
            let fragment = format!("<a:ln w=\"{width}\">{fill}{dash}{markers}</a:ln>");
            Ok(vec![insert_before_successor(parsed, &sp_pr, &SPPR_LN_SUCCESSORS, &fragment)?])
        }
    }
}

/// The fill of an existing `a:ln` whose colour changed. A fill child is replaced. Without one, the fill goes before the first
/// child, or at the end of the content when there is none. An empty element (`<a:ln .../>`) has no content: the fill is
/// inserted at the end of its `/>`, and `open_empty_line` opens the element. Only the splices here touch the element, so a
/// width splice in the start tag never overlaps them.
fn outline_fill_splices(parsed: &Parsed<'_>, ln: &Range<usize>, stroke: &str) -> DltResult<Vec<Splice>> {
    let fill = line_fill(stroke)?;
    let xml = parsed.xml();
    let ln_node = parsed.at(ln.start)?;
    let existing = elements(ln_node)
        .into_iter()
        .find(|c| c.tag_name().namespace() == Some(NS_A) && FILL_NAMES.contains(&c.tag_name().name()));
    if let Some(current) = existing {
        return Ok(vec![pxml::replace_element(&parsed.span(current), &fill)]);
    }
    if pxml::is_self_closing(xml, ln)? {
        return Ok(vec![pxml::insert_at(ln.end, &fill)]);
    }
    let first = elements(ln_node).first().map(|n| parsed.span(*n).start);
    Ok(vec![pxml::insert_child(xml, ln, first, &fill)?])
}

/// Opens a self-closing `a:ln` once for all the children added to it. The children are insertions at the end of its `/>`
/// (`outline_fill_splices`, `line_end_splices`). The `/>` becomes `>`, and `</a:ln>` closes the children after them. Two
/// splices over the same `/>` would overlap, so every change to the element goes through here.
fn open_empty_line(xml: &[u8], ln: &Range<usize>, splices: Vec<Splice>) -> DltResult<Vec<Splice>> {
    if !pxml::is_self_closing(xml, ln)? || !splices.iter().any(|s| s.range == (ln.end..ln.end)) {
        return Ok(splices);
    }
    let slash = ln.end.checked_sub(2).ok_or_else(|| malformed("an empty element is shorter than '/>'"))?;
    if xml.get(slash..ln.end) != Some(&b"/>"[..]) {
        return Err(malformed("an empty element does not end with '/>'"));
    }
    let name = pxml::qname(xml, ln.start)?;
    let mut out = vec![pxml::replace_element(&(slash..ln.end), ">")];
    out.extend(splices);
    out.push(pxml::insert_at(ln.end, &format!("</{name}>")));
    Ok(out)
}

/// The `a:prstDash` of a stroke dash. The solid stroke is written as an explicit solid dash.
fn prst_dash_xml(dash: StrokeDash) -> String {
    let value = match dash {
        StrokeDash::Solid => "solid",
        StrokeDash::Dashed => "dash",
        StrokeDash::Dotted => "sysDot",
    };
    format!("<a:prstDash val=\"{value}\"/>")
}

/// The dash of an existing `a:ln` after a dash change. A dash element is replaced. Without one, the element goes before
/// the first successor, so after the fill. An empty `a:ln` is opened by `open_empty_line`, which needs the insertion at
/// the end of its `/>`.
fn dash_splices(parsed: &Parsed<'_>, ln: &Range<usize>, dash: Option<StrokeDash>) -> DltResult<Vec<Splice>> {
    let xml = parsed.xml();
    let ln_node = parsed.at(ln.start)?;
    let existing = child(ln_node, NS_A, "prstDash");
    let Some(dash) = dash else {
        // An unset dash is no `a:prstDash`, which reads back as `None`. An explicit solid dash would read back as `Some(Solid)`.
        return Ok(existing.map(|element| vec![pxml::remove_element(&parsed.span(element))]).unwrap_or_default());
    };
    let fragment = prst_dash_xml(dash);
    if let Some(existing) = existing {
        return Ok(vec![pxml::replace_element(&parsed.span(existing), &fragment)]);
    }
    if pxml::is_self_closing(xml, ln)? {
        return Ok(vec![pxml::insert_at(ln.end, &fragment)]);
    }
    let before = successor_start(parsed, &ln_node, &LN_DASH_SUCCESSORS);
    Ok(vec![pxml::insert_child(xml, ln, before, &fragment)?])
}

/// The `anchor` of the `a:bodyPr` after a vertical alignment change. `None` writes the default, top.
fn anchor_splices(parsed: &Parsed<'_>, source: &ReadShape, style: &Style) -> DltResult<Vec<Splice>> {
    let tx = source
        .spans
        .tx_body
        .clone()
        .ok_or_else(|| DltError::unsupported("this shape has no text body to hold a vertical alignment"))?;
    let tx_node = parsed.at(tx.start)?;
    let body = child(tx_node, NS_A, "bodyPr")
        .ok_or_else(|| DltError::unsupported("this text body has no bodyPr to hold a vertical alignment"))?;
    Ok(vec![pxml::set_attribute(parsed.xml(), &parsed.span(body), "anchor", anchor_value(style))?])
}

fn anchor_value(style: &Style) -> &'static str {
    match style.vertical_align {
        Some(VerticalAlign::Middle) => "ctr",
        Some(VerticalAlign::Bottom) => "b",
        Some(VerticalAlign::Top) | None => "t",
    }
}

/// The fill element of an outline: `noFill` for no stroke, otherwise a solid fill of the colour.
fn line_fill(stroke: &str) -> DltResult<String> {
    if stroke == "none" {
        return Ok("<a:noFill/>".to_string());
    }
    solid_fill(stroke)
}

fn line_end_splices(
    parsed: &Parsed<'_>,
    source: &ReadShape,
    element_name: &str,
    old_value: Option<LineEnd>,
    old_unmapped: bool,
    new_value: Option<LineEnd>,
    new_unmapped: bool,
) -> DltResult<Vec<Splice>> {
    if old_value == new_value && old_unmapped == new_unmapped {
        return Ok(Vec::new());
    }
    // An unmapped marker is preserved unless the user explicitly changes or clears that endpoint.
    if new_unmapped {
        return Ok(Vec::new());
    }
    let Some(line) = source.spans.ln.as_ref() else { return Ok(Vec::new()) };
    let ln = parsed.at(line.start)?;
    let existing = elements(ln)
        .into_iter()
        .find(|child| child.tag_name().namespace() == Some(NS_A) && child.tag_name().name() == element_name);
    match new_value {
        Some(value) => {
            if let Some(marker) = existing {
                Ok(vec![pxml::set_attribute(parsed.xml(), &parsed.span(marker), "type", crate::v12::line_end_type(value))?])
            } else {
                let fragment = format!("<a:{element_name} type=\"{}\"/>", crate::v12::line_end_type(value));
                match pxml::content_range(parsed.xml(), line)? {
                    Some(content) => {
                        let ext = child(ln, NS_A, "extLst").map(|node| parsed.span(node).start);
                        let other_end = (element_name == "headEnd")
                            .then(|| child(ln, NS_A, "tailEnd").map(|node| parsed.span(node).start))
                            .flatten();
                        let at = other_end.or(ext).unwrap_or(content.end);
                        Ok(vec![pxml::insert_at(at, &fragment)])
                    }
                    // An empty `a:ln` (`<a:ln/>`) has no content: the marker goes at the end of its `/>`, see `open_empty_line`.
                    None => Ok(vec![pxml::insert_at(line.end, &fragment)]),
                }
            }
        }
        None => Ok(existing.map(|marker| Splice { range: parsed.span(marker), replacement: Vec::new() }).into_iter().collect()),
    }
}

/// Text differences in a shape. A shape without a text body gets one; otherwise paragraphs are rewritten.
fn shape_text_splices(
    xml: &[u8],
    decls: &str,
    parsed: &Parsed<'_>,
    source: &ReadShape,
    source_rich: &RichText,
    target_rich: &RichText,
) -> DltResult<Vec<Splice>> {
    match &source.spans.tx_body {
        Some(_) => {
            let mut edits = text_body_splices(xml, decls, &source.spans, source_rich, target_rich)?;
            if source.map.body.shape_fit && source.map.body.end_font_size.is_none()
                && target_rich.paragraphs.len() == 1 && target_rich.paragraphs[0].units.is_empty()
            {
                if let Some(edit) = edits.first_mut() {
                    let mark = generated_rpr(&source.node.style)?.replace("a:rPr", "a:endParaRPr");
                    let len = edit.replacement.len();
                    let put = pxml::insert_child(&edit.replacement, &(0..len), None, &mark)?;
                    edit.replacement = pxml::apply(&edit.replacement, vec![put])?;
                }
            }
            Ok(edits)
        }
        None => {
            if target_rich.paragraphs.is_empty() {
                return Ok(vec![]);
            }
            let fragment = tx_body_xml(target_rich, &source.map.body)?;
            let sp = parsed.at(source.spans.element.start)?;
            // The text body goes before the extension list, or at the end of the content. The end tag is not assumed to be
            // `</p:sp>`: its prefix and spacing come from the document.
            let at = match child(sp, NS_P, "extLst") {
                Some(ext) => parsed.span(ext).start,
                None => pxml::content_range(xml, &source.spans.element)?
                    .ok_or_else(|| malformed("the shape has no content to hold a text body"))?
                    .end,
            };
            Ok(vec![pxml::insert_at(at, &fragment)])
        }
    }
}

/// Splices that turn the source text body into the target. Paragraphs keep their bytes when unchanged.
fn text_body_splices(xml: &[u8], decls: &str, spans: &ShapeSpans, source: &RichText, target: &RichText) -> DltResult<Vec<Splice>> {
    if source == target {
        return Ok(vec![]);
    }
    if source.paragraphs.len() == target.paragraphs.len() {
        let mut out = Vec::new();
        for (index, (src_para, tgt_para)) in source.paragraphs.iter().zip(&target.paragraphs).enumerate() {
            if src_para == tgt_para {
                continue;
            }
            let para_spans = spans.paragraphs.get(index).ok_or_else(|| malformed("paragraph span missing"))?;
            let fragment = paragraph_xml(xml, decls, Some((src_para, para_spans)), tgt_para)?;
            out.push(pxml::replace_element(&para_spans.element, &fragment));
        }
        return Ok(out);
    }
    // The paragraph count changed: rewrite the whole paragraph list in one span. A paragraph paired with an equal source
    // paragraph keeps its bytes.
    let first = spans
        .paragraphs
        .first()
        .ok_or_else(|| DltError::unsupported("a text body without paragraphs cannot gain paragraphs in this release"))?;
    let last = spans.paragraphs.last().expect("a first paragraph implies a last one");
    let mut body = String::new();
    let mut previous: Option<usize> = None;
    for (tgt_para, pair) in target.paragraphs.iter().zip(match_paragraphs(&source.paragraphs, &target.paragraphs)) {
        // A paragraph without a source of its own takes the paragraph before it as its template, as PowerPoint's Enter
        // does. A split tail keeps the run formats of the text it came from (bugs/slides-edit-freezes-inherited-format.md).
        let pair = pair.or(previous);
        previous = pair;
        match pair.and_then(|index| source.paragraphs.get(index).zip(spans.paragraphs.get(index))) {
            Some((src_para, para_spans)) if src_para == tgt_para => body.push_str(&slice_str(xml, &para_spans.element)?),
            src => body.push_str(&paragraph_xml(xml, decls, src, tgt_para)?),
        }
    }
    Ok(vec![pxml::replace_element(&(first.element.start..last.element.end), &body)])
}

/// XML for one paragraph. `src` supplies the template run properties and the paragraph properties.
fn paragraph_xml(xml: &[u8], decls: &str, src: Option<(&Para, &ParaSpans)>, target: &Para) -> DltResult<String> {
    let mut out = String::from("<a:p>");
    let ppr = match src.and_then(|(src_para, spans)| spans.ppr.clone().map(|range| (src_para, range))) {
        Some((src_para, range)) => {
            if src_para.props == target.props {
                slice_str(xml, &range)?
            } else {
                patch_ppr(&slice_str(xml, &range)?, decls, &src_para.props, &target.props)?
            }
        }
        // A source paragraph without `a:pPr` with unchanged properties gets none: its formats are inherited, and writing
        // the interpreted values would freeze them on the slide (bugs/slides-edit-freezes-inherited-format.md).
        None if src.is_some_and(|(src_para, _)| src_para.props == target.props) => String::new(),
        None => generated_ppr(&target.props)?,
    };
    out.push_str(&ppr);

    let src_units: &[Unit] = src.map(|(p, _)| p.units.as_slice()).unwrap_or(&[]);
    let src_spans: &[UnitSpans] = src.map(|(_, s)| s.units.as_slice()).unwrap_or(&[]);
    let mapping = match_units(src_units, &target.units);
    // Units share a run only when they have the same style and the same source run properties, so a
    // hyperlink, underline or baseline of one source run is not carried onto a neighbour.
    let mut template_keys: Vec<Option<(Range<usize>, bool)>> = Vec::with_capacity(target.units.len());
    for i in 0..target.units.len() {
        template_keys.push(match template_rpr(src_units, src_spans, &mapping, i) {
            Some(rpr) => Some((rpr, leaves_hyperlink(xml, src_units, src_spans, &mapping, i)?)),
            None => None,
        });
    }

    let mut index = 0usize;
    while index < target.units.len() {
        match &target.units[index] {
            Unit::Char { style, .. } => {
                let mut text = String::new();
                let mut end = index;
                while end < target.units.len() {
                    match &target.units[end] {
                        Unit::Char { ch, style: s, .. } if s == style && template_keys[end] == template_keys[index] => {
                            text.push(*ch);
                            end += 1;
                        }
                        _ => break,
                    }
                }
                let unlinked = template_keys[index].as_ref().is_some_and(|key| key.1);
                let rpr = run_rpr(xml, decls, src_units, src_spans, &mapping, index, style, unlinked)?;
                out.push_str("<a:r>");
                out.push_str(&rpr);
                out.push_str("<a:t>");
                out.push_str(&pxml::escape_text(&text)?);
                out.push_str("</a:t></a:r>");
                index = end;
            }
            Unit::Break => {
                let verbatim = match mapping[index] {
                    Some(si) if src_spans[si].kind == UnitKind::Break => Some(src_spans[si].element.clone()),
                    _ => None,
                };
                match verbatim {
                    Some(range) => out.push_str(&slice_str(xml, &range)?),
                    None => out.push_str("<a:br/>"),
                }
                index += 1;
            }
            Unit::Atom { element, display, .. } => {
                let si = mapping[index].ok_or_else(|| {
                    DltError::unsupported(format!(
                        "inline element {element} with text {display:?} cannot be created or removed by a text edit"
                    ))
                })?;
                if src_spans[si].kind != UnitKind::Atom {
                    return Err(malformed("protected inline element is not an atom in the source"));
                }
                out.push_str(&slice_str(xml, &src_spans[si].element)?);
                index += 1;
            }
        }
    }
    if let Some((_, spans)) = src {
        if let Some(end_rpr) = &spans.end_rpr {
            out.push_str(&slice_str(xml, end_rpr)?);
        }
    }
    out.push_str("</a:p>");
    Ok(out)
}

fn slice_str(xml: &[u8], range: &Range<usize>) -> DltResult<String> {
    let bytes = xml
        .get(range.clone())
        .ok_or_else(|| malformed(format!("span {range:?} is outside the part")))?;
    String::from_utf8(bytes.to_vec()).map_err(|e| malformed(format!("span is not UTF-8: {e}")))
}

/// Source unit index for each target unit. Equal prefixes and suffixes match. The middle is new.
pub(crate) fn match_units(source: &[Unit], target: &[Unit]) -> Vec<Option<usize>> {
    align(source, target, same_unit, false)
}

/// The source paragraph each target paragraph is written from when the paragraph count changes. Paragraphs with the
/// same text at the start and at the end pair with each other, so inserting or removing a paragraph does not shift the
/// paragraph properties, run templates and inline elements of the paragraphs after it onto their neighbours. The
/// changed paragraphs in between pair by position.
fn match_paragraphs(source: &[Para], target: &[Para]) -> Vec<Option<usize>> {
    let same_text = |a: &Para, b: &Para| a.units.len() == b.units.len() && a.units.iter().zip(&b.units).all(|(x, y)| same_unit(x, y));
    align(source, target, same_text, true)
}

/// The source index paired with each target index. The longest common prefix and then the longest common suffix under
/// `same` (they never overlap) pair with each other. The changed items in between pair by position while the source
/// has items there when `pair_middle` is set, and are unpaired otherwise.
fn align<T>(source: &[T], target: &[T], same: impl Fn(&T, &T) -> bool, pair_middle: bool) -> Vec<Option<usize>> {
    let (sl, tl) = (source.len(), target.len());
    let limit = sl.min(tl);
    let prefix = (0..limit).take_while(|&i| same(&source[i], &target[i])).count();
    let suffix = (0..limit - prefix).take_while(|&i| same(&source[sl - 1 - i], &target[tl - 1 - i])).count();
    (0..tl)
        .map(|t| {
            if t < prefix {
                Some(t)
            } else if t >= tl - suffix {
                Some(sl - (tl - t))
            } else {
                (pair_middle && t < sl - suffix).then_some(t)
            }
        })
        .collect()
}

fn same_unit(a: &Unit, b: &Unit) -> bool {
    match (a, b) {
        (Unit::Char { ch: x, .. }, Unit::Char { ch: y, .. }) => x == y,
        (Unit::Break, Unit::Break) => true,
        (Unit::Atom { element: e1, display: d1, .. }, Unit::Atom { element: e2, display: d2, .. }) => e1 == e2 && d1 == d2,
        _ => false,
    }
}

/// `a:rPr` bytes for a run that starts at target unit `index`. The template is the run of the template unit
/// (see `template_unit`), patched to the target style. A generated `a:rPr` is used only without any source run.
fn run_rpr(
    xml: &[u8],
    decls: &str,
    src_units: &[Unit],
    src_spans: &[UnitSpans],
    mapping: &[Option<usize>],
    index: usize,
    style: &Style,
    unlinked: bool,
) -> DltResult<String> {
    if let Some(si) = template_unit(src_units, src_spans, mapping, index) {
        if let Some(rpr) = &src_spans[si].rpr {
            let mut source_style = src_units[si].style().cloned().unwrap_or_default();
            if let (true, Unit::Char { link: Some(link), .. }) = (unlinked, &src_units[si]) {
                link.restore(&mut source_style);
            }
            let text = if &source_style == style {
                slice_str(xml, rpr)?
            } else {
                patch_rpr(&slice_str(xml, rpr)?, decls, &source_style, style)?
            };
            return if unlinked { without_hyperlink(&text, decls) } else { Ok(text) };
        }
        if src_units[si].style() == Some(style) {
            return Ok(String::new());
        }
    }
    generated_rpr(style)
}

/// Whether target unit `index` is written outside the hyperlink of its template run. A unit that is inserted or replaced
/// at the end of a link's kept text is outside it (bugs/slides-hyperlink-extends.md). A unit between two units of one
/// link stays in it, a unit with no kept link text before it stays in it, and a matched unit keeps its own run.
fn leaves_hyperlink(xml: &[u8], src_units: &[Unit], src_spans: &[UnitSpans], mapping: &[Option<usize>], index: usize) -> DltResult<bool> {
    if mapping[index].is_some() {
        return Ok(false);
    }
    let Some(si) = template_unit(src_units, src_spans, mapping, index) else { return Ok(false) };
    let Some(rpr) = src_spans[si].rpr.clone() else { return Ok(false) };
    if !slice_str(xml, &rpr)?.contains("hlinkClick") {
        return Ok(false);
    }
    // A complete replacement at the end of a mixed paragraph also loses the link.
    let before = mapping[..index].iter().rev().flatten().next();
    let after = mapping[index..].iter().flatten().next().and_then(|&next| src_spans[next].rpr.clone());
    Ok(before.is_some_and(|&prev| after.is_none() || (src_spans[prev].rpr.as_ref() == Some(&rpr) && after.as_ref() != Some(&rpr))))
}

/// `a:rPr` bytes without the hyperlink elements (`a:hlinkClick`, `a:hlinkMouseOver`). Everything else stays as it is.
fn without_hyperlink(rpr: &str, decls: &str) -> DltResult<String> {
    let bytes = xmlx::patch_fragment(rpr.as_bytes(), decls, |wrapper, fragment| {
        let parsed = Parsed::new(wrapper)?;
        let element = parsed.at(fragment.start)?;
        let mut splices = Vec::new();
        for name in ["hlinkClick", "hlinkMouseOver"] {
            if let Some(node) = child(element, NS_A, name) {
                splices.push(pxml::replace_element(&parsed.span(node), ""));
            }
        }
        Ok(splices)
    })?;
    String::from_utf8(bytes).map_err(|_| malformed("run properties are not UTF-8 after removing the hyperlink"))
}

/// Source character whose run properties format target unit `index`. A matched unit gives its own run. An
/// inserted or replaced unit takes the run of the nearest matched unit before it (the run it is inserted into),
/// else of the nearest matched unit after it, else the first source character that has run properties.
fn template_unit(src_units: &[Unit], src_spans: &[UnitSpans], mapping: &[Option<usize>], index: usize) -> Option<usize> {
    let is_run = |si: &usize| matches!(src_units.get(*si), Some(Unit::Char { .. })) && src_spans[*si].rpr.is_some();
    // A replaced trailing link supplies its own run properties, not the preceding run's underline.
    if let Some(si) = mapping[index] {
        return Some(si);
    }
    if let Some(&prev) = mapping[..index].iter().rev().flatten().next() {
        if matches!(src_units.get(prev + 1), Some(Unit::Char { link: Some(_), .. })) && mapping[index..].iter().all(Option::is_none) {
            return Some(prev + 1);
        }
    }
    mapping[..index].iter().rev().flatten().copied()
        .chain(mapping[index..].iter().flatten().copied())
        .chain(0..src_units.len())
        .find(is_run)
}

/// Source run-properties span that formats target unit `index`. Units with the same span may share one `a:r`.
fn template_rpr(src_units: &[Unit], src_spans: &[UnitSpans], mapping: &[Option<usize>], index: usize) -> Option<Range<usize>> {
    template_unit(src_units, src_spans, mapping, index).and_then(|si| src_spans[si].rpr.clone())
}

/// Hex digits of a `#RRGGBB` colour, for DrawingML `val` attributes.
pub(crate) fn hex6(color: &str) -> DltResult<String> {
    normalize_hex(color)
        .map(|v| v[1..].to_string())
        .ok_or_else(|| DltError::new(ErrorCode::IntegrityError, format!("colour {color:?} is not #RRGGBB")))
}

/// Font size in hundredths of a point. The model stores EMU in multiples of 127 (prepare quantizes).
pub(crate) fn centipoints(font_size_emu: i64) -> DltResult<String> {
    if font_size_emu <= 0 || font_size_emu % 127 != 0 {
        return Err(DltError::new(ErrorCode::IntegrityError, format!("font size {font_size_emu} EMU is not on the 1/100 pt grid")));
    }
    Ok((font_size_emu / 127).to_string())
}

fn centi_from_emu(value: i64) -> DltResult<String> {
    if value < 0 || value % 127 != 0 {
        return Err(DltError::new(ErrorCode::IntegrityError, format!("spacing {value} EMU is not on the 1/100 pt grid")));
    }
    Ok((value / 127).to_string())
}

/// `a:lnSpc` for `props`: points when a point spacing is set, otherwise the percentage.
fn line_spacing_xml(props: &ParaProps) -> DltResult<String> {
    if props.line_spacing_pts > 0 {
        return Ok(format!("<a:lnSpc><a:spcPts val=\"{}\"/></a:lnSpc>", centi_from_emu(props.line_spacing_pts)?));
    }
    Ok(format!("<a:lnSpc><a:spcPct val=\"{}\"/></a:lnSpc>", props.line_spacing_pct * 1000))
}

/// `a:spcBef` or `a:spcAft`: a percentage of the line when `pct` is set, otherwise points from `emu`.
fn spacing_xml(name: &str, emu: i64, pct: u32) -> DltResult<String> {
    if pct > 0 {
        return Ok(format!("<a:{name}><a:spcPct val=\"{}\"/></a:{name}>", pct * 1000));
    }
    Ok(format!("<a:{name}><a:spcPts val=\"{}\"/></a:{name}>", centi_from_emu(emu)?))
}

/// New `a:rPr` from a style.
pub(crate) fn generated_rpr(style: &Style) -> DltResult<String> {
    let font = pxml::escape_attr(&style.font_family)?;
    let ea = pxml::escape_attr(style.east_asia_family.as_ref().unwrap_or(&style.font_family))?;
    let decoration = format!(
        "{}{}",
        match style.underline {
            Some(true) => " u=\"sng\"",
            Some(false) => " u=\"none\"",
            None => "",
        },
        match style.strikethrough {
            Some(true) => " strike=\"sngStrike\"",
            Some(false) => " strike=\"noStrike\"",
            None => "",
        }
    );
    Ok(format!(
        "<a:rPr lang=\"en-US\" sz=\"{}\" b=\"{}\" i=\"{}\"{decoration} dirty=\"0\"><a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill><a:latin typeface=\"{font}\"/><a:ea typeface=\"{ea}\"/></a:rPr>",
        centipoints(style.font_size)?,
        u8::from(style.bold),
        u8::from(style.italic),
        hex6(&style.color)?
    ))
}

/// Patches `a:rPr` bytes so that the font properties equal `to`. Unrelated children stay as they are.
/// Each group of changes is its own pass over the fragment. An insertion into a self-closing element replaces
/// the whole element (`xml::insert_child`), so it cannot share a pass with an attribute splice on that element.
fn patch_rpr(rpr: &str, decls: &str, from: &Style, to: &Style) -> DltResult<String> {
    let mut bytes = rpr.as_bytes().to_vec();
    if from.font_size != to.font_size || from.bold != to.bold || from.italic != to.italic {
        bytes = xmlx::patch_fragment(&bytes, decls, |wrapper, fragment| {
            let mut splices = Vec::new();
            if from.font_size != to.font_size {
                splices.push(pxml::set_attribute(wrapper, &fragment, "sz", &centipoints(to.font_size)?)?);
            }
            if from.bold != to.bold {
                splices.push(pxml::set_attribute(wrapper, &fragment, "b", if to.bold { "1" } else { "0" })?);
            }
            if from.italic != to.italic {
                splices.push(pxml::set_attribute(wrapper, &fragment, "i", if to.italic { "1" } else { "0" })?);
            }
            Ok(splices)
        })?;
    }
    if from.color != to.color {
        bytes = xmlx::patch_fragment(&bytes, decls, |wrapper, fragment| {
            let parsed = Parsed::new(wrapper)?;
            let element = parsed.at(fragment.start)?;
            let fill = solid_fill(&to.color)?;
            Ok(vec![fill_splice(&parsed, &element, &fill, &RPR_FILL_SUCCESSORS)?])
        })?;
    }
    if from.font_family != to.font_family {
        bytes = xmlx::patch_fragment(&bytes, decls, |wrapper, fragment| {
            let parsed = Parsed::new(wrapper)?;
            let element = parsed.at(fragment.start)?;
            Ok(vec![typeface_splice(wrapper, &element, "latin", &to.font_family, &RPR_LATIN_SUCCESSORS)?])
        })?;
        bytes = xmlx::patch_fragment(&bytes, decls, |wrapper, fragment| {
            let parsed = Parsed::new(wrapper)?;
            let element = parsed.at(fragment.start)?;
            let ea = to.east_asia_family.as_ref().unwrap_or(&to.font_family);
            Ok(vec![typeface_splice(wrapper, &element, "ea", ea, &RPR_EA_SUCCESSORS)?])
        })?;
    }
    // Exact `Option` comparison: an unset flag is an absent attribute, which reads back as `None`.
    if from.underline != to.underline {
        let value = to.underline.map(|on| if on { "sng" } else { "none" });
        bytes = xmlx::patch_fragment(&bytes, decls, |wrapper, fragment| flag_attribute_splices(wrapper, &fragment, "u", value))?;
    }
    if from.strikethrough != to.strikethrough {
        let value = to.strikethrough.map(|on| if on { "sngStrike" } else { "noStrike" });
        bytes = xmlx::patch_fragment(&bytes, decls, |wrapper, fragment| flag_attribute_splices(wrapper, &fragment, "strike", value))?;
    }
    String::from_utf8(bytes).map_err(|e| malformed(format!("patched run properties are not UTF-8: {e}")))
}

/// Writes an optional flag attribute: its value when set, and no attribute when unset.
/// The `a:xfrm` attributes of a shape's rotation and mirroring, from its node map (`rot` in 60000ths of a degree). A zero
/// rotation and an unmirrored axis are left out, as PowerPoint writes them.
fn turn_splices(xml: &[u8], xfrm: &Range<usize>, rotation: i64, flip_h: bool, flip_v: bool) -> DltResult<Vec<Splice>> {
    let rotation = (rotation != 0).then(|| rotation.to_string());
    let mut splices = flag_attribute_splices(xml, xfrm, "rot", rotation.as_deref())?;
    splices.extend(flag_attribute_splices(xml, xfrm, "flipH", flip_h.then_some("1"))?);
    splices.extend(flag_attribute_splices(xml, xfrm, "flipV", flip_v.then_some("1"))?);
    Ok(splices)
}

/// Edit the preserved group in place. A member in an untransformed group has slide coordinates.
pub fn edit_group(xml: &[u8], id: u32, operation: &designllm_contracts::Operation) -> DltResult<Vec<u8>> {
    use crate::reader::frame;
    use crate::xmlx::{attr_i64, bool_attr, is_el};
    use designllm_contracts::Operation;

    let parsed = Parsed::new(xml)?;
    let tree = child(parsed.root(), NS_P, "cSld").and_then(|s| child(s, NS_P, "spTree")).ok_or_else(|| malformed("missing spTree"))?;
    let (group, target) = children(tree, NS_P, "grpSp").into_iter().find_map(|g| {
        std::iter::once(g).chain(elements(g)).find(|s| shape_id(*s) == Some(id)).map(|s| (g, s))
    }).ok_or_else(|| DltError::unsupported("select a top-level group or its immediate member"))?;
    let group_xf = child(group, NS_P, "grpSpPr").and_then(|p| child(p, NS_A, "xfrm")).ok_or_else(|| malformed("missing group transform"))?;
    let member = target != group;
    if member && (attr_i64(group_xf, "rot").unwrap_or(0) != 0
        || ["flipH", "flipV"].iter().any(|key| bool_attr(group_xf, key) == Some(true))
        || frame(group_xf, "off", "ext") != frame(group_xf, "chOff", "chExt"))
    {
        return Err(DltError::unsupported("member editing requires an untransformed group"));
    }
    let members: Vec<_> = elements(group).into_iter()
        .filter(|n| !is_el(*n, NS_P, "nvGrpSpPr") && !is_el(*n, NS_P, "grpSpPr")).collect();
    let deleting = matches!(operation, Operation::RemoveNode { .. });
    if deleting {
        if !member || members.len() < 2 || members.iter().any(|n| !is_el(*n, NS_P, "sp")) {
            return Err(DltError::unsupported("only a shape in a plain group can be removed"));
        }
        let dissolving = members.len() == 2;
        let group_id = shape_id(group);
        if parsed.doc.descendants().any(|n| {
            let key = if is_el(n, NS_A, "stCxn") || is_el(n, NS_A, "endCxn") { "id" } else { "spid" };
            n.attribute(key).and_then(|v| v.parse::<u32>().ok())
                .is_some_and(|v| v == id || (dissolving && Some(v) == group_id))
        }) {
            return Err(DltError::unsupported("a connector or animation references the shape or its group"));
        }
        if dissolving {
            let props = group_xf.parent_element().unwrap();
            let nv = child(group, NS_P, "nvGrpSpPr").ok_or_else(|| malformed("missing group metadata"))?;
            let has_metadata = nv.descendants().filter(|n| n.is_element()).any(|n| match n.tag_name().name() {
                "nvGrpSpPr" | "cNvGrpSpPr" | "nvPr" | "extLst" => n.attributes().len() != 0,
                "cNvPr" => n.attributes().any(|a| !matches!(a.name(), "id" | "name")),
                "ext" => n.attribute("uri") != Some("{FF2B5EF4-FFF2-40B4-BE49-F238E27FC236}"),
                "creationId" => n.tag_name().namespace() != Some("http://schemas.microsoft.com/office/drawing/2014/main"),
                _ => true,
            });
            if has_metadata || elements(props).len() != 1 || group.descendants().any(|n| n.attributes().any(|a| a.namespace() == Some(NS_R))) {
                return Err(DltError::unsupported("cannot dissolve a group with extra metadata, effects or relationships"));
            }
            let survivor = members.iter().find(|n| **n != target).unwrap();
            let replacement = xml[parsed.span(*survivor)].to_vec();
            return pxml::apply_checked(xml, vec![Splice { range: parsed.span(group), replacement }]);
        }
    }
    let mut changes = Vec::new();
    let write_frame = |changes: &mut Vec<Splice>, xf, off: &str, ext: &str, b: Rect| -> DltResult<()> {
        let off = parsed.span(child(xf, NS_A, off).ok_or_else(|| malformed("missing offset"))?);
        let ext = parsed.span(child(xf, NS_A, ext).ok_or_else(|| malformed("missing extent"))?);
        for (tag, name, value) in [(&off, "x", b.x), (&off, "y", b.y), (&ext, "cx", b.width), (&ext, "cy", b.height)] {
            changes.push(pxml::set_attribute(xml, tag, name, &value.to_string())?);
        }
        Ok(())
    };
    let mut edges = (i64::MAX, i64::MAX, i64::MIN, i64::MIN);
    for shape in if member { members } else { vec![group] } {
        if shape == target && deleting {
            changes.push(pxml::remove_element(&parsed.span(shape)));
            continue;
        }
        let xf = if member {
            child(shape, NS_P, "spPr").and_then(|p| child(p, NS_A, "xfrm"))
                .ok_or_else(|| DltError::unsupported("group members must have explicit geometry"))?
        } else { group_xf };
        let mut b = frame(xf, "off", "ext").ok_or_else(|| malformed("incomplete group geometry"))?;
        let mut angle = attr_i64(xf, "rot").unwrap_or(0);
        if shape == target {
            match operation {
                Operation::SetGeometry { bounds, .. } => {
                    if bounds.width <= 0 || bounds.height <= 0 {
                        return Err(DltError::invalid("a grouped shape needs a positive width and height"));
                    }
                    b = *bounds;
                    write_frame(&mut changes, xf, "off", "ext", b)?;
                }
                Operation::SetNodeTransform { rotation_millidegrees, flip_h, flip_v, .. } => {
                    angle = i64::from(rotation_millidegrees.unwrap_or(0)) * 60;
                    if !(0..21_600_000).contains(&angle) {
                        return Err(DltError::invalid("rotation must be 0 to 359.999 degrees"));
                    }
                    changes.extend(turn_splices(xml, &parsed.span(xf), angle, *flip_h, *flip_v)?);
                }
                _ => return Err(DltError::unsupported("unsupported group operation")),
            }
        }
        // PowerPoint switches the extents at 45 and 135 degrees, modulo a half-turn.
        if (2_700_000..8_100_000).contains(&angle.rem_euclid(10_800_000)) {
            let delta = b.width.saturating_sub(b.height) / 2;
            b.x = b.x.saturating_add(delta);
            b.y = b.y.saturating_sub(delta);
            std::mem::swap(&mut b.width, &mut b.height);
        }
        edges.0 = edges.0.min(b.x);
        edges.1 = edges.1.min(b.y);
        edges.2 = edges.2.max(b.x.saturating_add(b.width));
        edges.3 = edges.3.max(b.y.saturating_add(b.height));
    }
    if member {
        let (x, y, right, bottom) = edges;
        let bounds = Rect { x, y, width: right.saturating_sub(x), height: bottom.saturating_sub(y) };
        write_frame(&mut changes, group_xf, "off", "ext", bounds)?;
        write_frame(&mut changes, group_xf, "chOff", "chExt", bounds)?;
    }
    pxml::apply_checked(xml, changes)
}

/// The `p:cNvPr/@id` of a shape element of `spTree`. The other children (the tree's own properties) have none.
fn shape_id(element: XNode<'_, '_>) -> Option<u32> {
    if element.tag_name().namespace() != Some(NS_P) || !matches!(element.tag_name().name(), "sp" | "pic" | "cxnSp" | "graphicFrame" | "grpSp") {
        return None;
    }
    let nv = element.children().find(|c| c.is_element() && c.tag_name().name().starts_with("nv"))?;
    let props = nv.children().find(|c| c.is_element() && c.tag_name().name() == "cNvPr")?;
    props.attribute("id")?.parse().ok()
}

/// Puts the page's modelled shapes in the stacking order `order` (their `p:cNvPr/@id`, back-most first). Each shape takes the
/// slot of a modelled shape in `spTree`, so the elements that the page does not model keep their positions.
fn reorder_shapes(xml: &[u8], order: &[u32]) -> DltResult<Vec<u8>> {
    let parsed = Parsed::new(xml)?;
    let c_sld = child(parsed.root(), NS_P, "cSld").ok_or_else(|| malformed("slide has no cSld"))?;
    let sp_tree = child(c_sld, NS_P, "spTree").ok_or_else(|| malformed("slide has no spTree"))?;
    let shapes: Vec<(u32, Range<usize>)> =
        sp_tree.children().filter(|c| c.is_element()).filter_map(|c| shape_id(c).map(|id| (id, parsed.span(c)))).collect();
    let wanted: BTreeSet<u32> = order.iter().copied().collect();
    let slots: Vec<Range<usize>> = shapes.iter().filter(|(id, _)| wanted.contains(id)).map(|(_, range)| range.clone()).collect();
    let current: Vec<u32> = shapes.iter().map(|(id, _)| *id).filter(|id| wanted.contains(id)).collect();
    if current.as_slice() == order {
        return Ok(xml.to_vec());
    }
    if slots.len() != order.len() {
        return Err(malformed("the shapes of a slide do not match its nodes"));
    }
    let mut splices = Vec::with_capacity(order.len());
    for (slot, id) in slots.into_iter().zip(order) {
        let (_, source) = shapes.iter().find(|(shape, _)| shape == id).ok_or_else(|| malformed(format!("shape {id} is not in the slide")))?;
        splices.push(Splice { range: slot, replacement: xml[source.clone()].to_vec() });
    }
    splices.sort_by_key(|splice| splice.range.start);
    pxml::apply_checked(xml, splices)
}

fn flag_attribute_splices(xml: &[u8], element: &Range<usize>, name: &str, value: Option<&str>) -> DltResult<Vec<Splice>> {
    match value {
        Some(value) => Ok(vec![pxml::set_attribute(xml, element, name, value)?]),
        None => remove_attribute_splices(xml, element, name),
    }
}

/// Removes ` name="value"` from the start tag at `element`. A form other than the one PowerPoint writes is refused.
fn remove_attribute_splices(xml: &[u8], element: &Range<usize>, name: &str) -> DltResult<Vec<Splice>> {
    let Some(value) = pxml::attr_value_range(xml, element.start, name)? else {
        return Ok(Vec::new());
    };
    let name_bytes = name.as_bytes();
    let shaped = value.start >= name_bytes.len() + 3
        && xml.get(value.end) == Some(&b'"')
        && xml[value.start - 1] == b'"'
        && xml[value.start - 2] == b'='
        && &xml[value.start - 2 - name_bytes.len()..value.start - 2] == name_bytes
        && xml[value.start - 3 - name_bytes.len()].is_ascii_whitespace();
    if !shaped {
        return Err(DltError::unsupported(format!("run attribute {name} is not written in the form PowerPoint uses; it cannot be removed")));
    }
    Ok(vec![pxml::remove_element(&(value.start - 3 - name_bytes.len()..value.end + 1))])
}

/// Patches `a:pPr` bytes so that alignment, spacing, indents, and bullets equal `to`.
fn patch_ppr(ppr: &str, decls: &str, from: &ParaProps, to: &ParaProps) -> DltResult<String> {
    // One pass per change, for the same reason as in `patch_rpr`.
    let mut bytes = ppr.as_bytes().to_vec();
    if from.align != to.align {
        bytes = xmlx::patch_fragment(&bytes, decls, |wrapper, fragment| {
            Ok(vec![pxml::set_attribute(wrapper, &fragment, "algn", align_attr(&to.align))?])
        })?;
    }
    // Each changed indent is written as an explicit attribute, zero included, so an inherited indent cannot show
    // through a removed one.
    for (name, before, after) in [
        ("marL", from.left_indent, to.left_indent),
        ("indent", from.indent, to.indent),
        ("marR", from.right_indent, to.right_indent),
    ] {
        if before != after {
            check_indent(name, after)?;
            let value = after.to_string();
            bytes = xmlx::patch_fragment(&bytes, decls, |wrapper, fragment| {
                Ok(vec![pxml::set_attribute(wrapper, &fragment, name, &value)?])
            })?;
        }
    }
    if from.line_spacing_pct != to.line_spacing_pct || from.line_spacing_pts != to.line_spacing_pts {
        let fragment_xml = line_spacing_xml(to)?;
        bytes = xmlx::patch_fragment(&bytes, decls, |wrapper, fragment| {
            let parsed = Parsed::new(wrapper)?;
            let element = parsed.at(fragment.start)?;
            Ok(vec![child_splice(&parsed, &element, "lnSpc", &fragment_xml, &PPR_LNSPC_SUCCESSORS)?])
        })?;
    }
    if from.space_before != to.space_before || from.space_before_pct != to.space_before_pct {
        let fragment_xml = spacing_xml("spcBef", to.space_before, to.space_before_pct)?;
        bytes = xmlx::patch_fragment(&bytes, decls, |wrapper, fragment| {
            let parsed = Parsed::new(wrapper)?;
            let element = parsed.at(fragment.start)?;
            Ok(vec![child_splice(&parsed, &element, "spcBef", &fragment_xml, &PPR_SPCBEF_SUCCESSORS)?])
        })?;
    }
    if from.space_after != to.space_after || from.space_after_pct != to.space_after_pct {
        let fragment_xml = spacing_xml("spcAft", to.space_after, to.space_after_pct)?;
        bytes = xmlx::patch_fragment(&bytes, decls, |wrapper, fragment| {
            let parsed = Parsed::new(wrapper)?;
            let element = parsed.at(fragment.start)?;
            Ok(vec![child_splice(&parsed, &element, "spcAft", &fragment_xml, &PPR_SPCAFT_SUCCESSORS)?])
        })?;
    }
    if from.list != to.list
        || from.bullet_color != to.bullet_color
        || from.bullet_font != to.bullet_font
        || from.bullet_size_pct != to.bullet_size_pct
        || from.start_at != to.start_at
    {
        let fragment_xml = bullet_block_xml(to)?;
        bytes = xmlx::patch_fragment(&bytes, decls, |wrapper, fragment| {
            let parsed = Parsed::new(wrapper)?;
            let element = parsed.at(fragment.start)?;
            Ok(vec![bullet_splice(&parsed, &element, &fragment_xml)?])
        })?;
    }
    String::from_utf8(bytes).map_err(|e| malformed(format!("patched paragraph properties are not UTF-8: {e}")))
}

/// Refuses an indent outside the range PresentationML allows: margins 0 to 51206400 EMU, first-line indent
/// -51206400 to 51206400 EMU.
fn check_indent(name: &str, value: i64) -> DltResult<()> {
    const LIMIT: i64 = 51_206_400;
    let low = if name == "indent" { -LIMIT } else { 0 };
    if (low..=LIMIT).contains(&value) {
        return Ok(());
    }
    Err(DltError::new(ErrorCode::InvalidArgument, format!("{name} of {value} EMU is outside the range PowerPoint allows")))
}

/// Generated `a:pPr` for a paragraph without a source property element. The alignment is always explicit,
/// because an inherited alignment would otherwise apply.
fn generated_ppr(props: &ParaProps) -> DltResult<String> {
    let mut inner = String::new();
    if props.line_spacing_pts > 0 {
        inner.push_str(&format!("<a:lnSpc><a:spcPts val=\"{}\"/></a:lnSpc>", props.line_spacing_pts / 127));
    } else if props.line_spacing_pct != 100 {
        inner.push_str(&format!("<a:lnSpc><a:spcPct val=\"{}\"/></a:lnSpc>", props.line_spacing_pct * 1000));
    }
    if props.space_before_pct > 0 {
        inner.push_str(&format!("<a:spcBef><a:spcPct val=\"{}\"/></a:spcBef>", props.space_before_pct * 1000));
    } else if props.space_before != 0 {
        inner.push_str(&format!("<a:spcBef><a:spcPts val=\"{}\"/></a:spcBef>", props.space_before / 127));
    }
    if props.space_after_pct > 0 {
        inner.push_str(&format!("<a:spcAft><a:spcPct val=\"{}\"/></a:spcAft>", props.space_after_pct * 1000));
    } else if props.space_after != 0 {
        inner.push_str(&format!("<a:spcAft><a:spcPts val=\"{}\"/></a:spcAft>", props.space_after / 127));
    }
    inner.push_str(&bullet_block_xml(props)?);
    let mut attrs = format!(" algn=\"{}\"", align_attr(&props.align));
    if props.left_indent != 0 {
        attrs.push_str(&format!(" marL=\"{}\"", props.left_indent));
    }
    if props.indent != 0 {
        attrs.push_str(&format!(" indent=\"{}\"", props.indent));
    }
    if props.right_indent != 0 {
        attrs.push_str(&format!(" marR=\"{}\"", props.right_indent));
    }
    Ok(format!("<a:pPr{attrs}>{inner}</a:pPr>"))
}

/// The bullet elements of `props` in schema order: colour, size, font, then the bullet, the number, or `a:buNone`.
/// An unset colour, size, or font is written as its `Tx` element, which reads back unset even where a list style
/// sets one. The bullet kind uses the defaults of `ParagraphList` when the marker is unset.
fn bullet_block_xml(props: &ParaProps) -> DltResult<String> {
    let mut out = match &props.bullet_color {
        Some(color) => format!("<a:buClr><a:srgbClr val=\"{}\"/></a:buClr>", hex6(color)?),
        None => "<a:buClrTx/>".to_string(),
    };
    out.push_str(&match props.bullet_size_pct {
        Some(pct) if (25..=400).contains(&pct) => format!("<a:buSzPct val=\"{}\"/>", pct * 1000),
        Some(pct) => return Err(DltError::new(ErrorCode::InvalidArgument, format!("bullet size of {pct} percent is outside 25 to 400"))),
        None => "<a:buSzTx/>".to_string(),
    });
    out.push_str(&match &props.bullet_font {
        Some(face) => format!("<a:buFont typeface=\"{}\"/>", pxml::escape_attr(face)?),
        None => "<a:buFontTx/>".to_string(),
    });
    match &props.list {
        None => out.push_str("<a:buNone/>"),
        Some(list) => match list.kind {
            TextListKind::Bullet => {
                let glyph = list.marker.as_deref().unwrap_or("\u{2022}");
                out.push_str(&format!("<a:buChar char=\"{}\"/>", pxml::escape_attr(glyph)?));
            }
            TextListKind::Numbered => {
                let scheme = list.marker.as_deref().unwrap_or("arabicPeriod");
                if !NUMBERING_SCHEMES.contains(&scheme) {
                    return Err(DltError::new(ErrorCode::UnsupportedOperation, format!("numbering scheme {scheme:?} is not one PPTX has")));
                }
                let start = props.start_at.map(|number| format!(" startAt=\"{number}\"")).unwrap_or_default();
                out.push_str(&format!("<a:buAutoNum type=\"{scheme}\"{start}/>"));
            }
        },
    }
    Ok(out)
}

/// Replaces the bullet elements of `element` with `fragment`, or inserts it before `tabLst`, `defRPr`, or `extLst`.
/// The bullet elements are one run of siblings, so one splice covers all of them.
fn bullet_splice(parsed: &Parsed<'_>, element: &XNode<'_, '_>, fragment: &str) -> DltResult<Splice> {
    let bullets: Vec<XNode<'_, '_>> = elements(*element)
        .into_iter()
        .filter(|c| c.tag_name().namespace() == Some(NS_A) && PPR_BULLET_NAMES.contains(&c.tag_name().name()))
        .collect();
    match (bullets.first(), bullets.last()) {
        (Some(first), Some(last)) => {
            Ok(pxml::replace_element(&(parsed.span(*first).start..parsed.span(*last).end), fragment))
        }
        _ => {
            let parent = parsed.span(*element);
            let before = successor_start(parsed, element, &PPR_BULLET_SUCCESSORS);
            pxml::insert_child(parsed.xml(), &parent, before, fragment)
        }
    }
}

/// Replaces an existing child `local` of `element`, or inserts `fragment` before its schema successors.
fn child_splice(parsed: &Parsed<'_>, element: &XNode<'_, '_>, local: &str, fragment: &str, successors: &[&str]) -> DltResult<Splice> {
    match child(*element, NS_A, local) {
        Some(existing) => Ok(pxml::replace_element(&parsed.span(existing), fragment)),
        None => {
            let parent = parsed.span(*element);
            let before = successor_start(parsed, element, successors);
            pxml::insert_child(parsed.xml(), &parent, before, fragment)
        }
    }
}

fn typeface_splice(wrapper: &[u8], element: &XNode<'_, '_>, local: &str, face: &str, successors: &[&str]) -> DltResult<Splice> {
    let parsed = Parsed::new(wrapper)?;
    match child(*element, NS_A, local) {
        Some(existing) => pxml::set_attribute(wrapper, &parsed.span(existing), "typeface", face),
        None => {
            let parent = parsed.span(*element);
            let before = successor_start(&parsed, element, successors);
            let fragment = format!("<a:{local} typeface=\"{}\"/>", pxml::escape_attr(face)?);
            pxml::insert_child(wrapper, &parent, before, &fragment)
        }
    }
}

/// Replaces the fill child of `element`, or inserts the fill before its schema successors.
fn fill_splice(parsed: &Parsed<'_>, element: &XNode<'_, '_>, fragment: &str, successors: &[&str]) -> DltResult<Splice> {
    let existing = elements(*element)
        .into_iter()
        .find(|c| c.tag_name().namespace() == Some(NS_A) && FILL_NAMES.contains(&c.tag_name().name()));
    match existing {
        Some(fill) => Ok(pxml::replace_element(&parsed.span(fill), fragment)),
        None => {
            let parent = parsed.span(*element);
            let before = successor_start(parsed, element, successors);
            pxml::insert_child(parsed.xml(), &parent, before, fragment)
        }
    }
}

fn successor_start(parsed: &Parsed<'_>, element: &XNode<'_, '_>, successors: &[&str]) -> Option<usize> {
    elements(*element)
        .into_iter()
        .find(|c| c.tag_name().namespace() == Some(NS_A) && successors.contains(&c.tag_name().name()))
        .map(|c| parsed.span(c).start)
}

/// Inserts `fragment` before the first schema successor among the children of `parent`, or at the content end.
fn insert_before_successor(parsed: &Parsed<'_>, parent: &Range<usize>, successors: &[&str], fragment: &str) -> DltResult<Splice> {
    let element = parsed.at(parent.start)?;
    let before = elements(element)
        .into_iter()
        .find(|c| successors.contains(&c.tag_name().name()) && c.tag_name().namespace() == Some(NS_A))
        .map(|c| parsed.span(c).start);
    match before {
        Some(position) => Ok(pxml::insert_at(position, fragment)),
        None => {
            let content = pxml::content_range(parsed.xml(), parent)?.ok_or_else(|| malformed("parent has no content"))?;
            Ok(pxml::insert_at(content.end, fragment))
        }
    }
}

/// Solid fill element for a `#RRGGBB` colour.
pub(crate) fn solid_fill(color: &str) -> DltResult<String> {
    Ok(format!("<a:solidFill><a:srgbClr val=\"{}\"/></a:solidFill>", hex6(color)?))
}

pub(crate) fn fill_fragment(fill: &str) -> DltResult<String> {
    if fill == "none" {
        return Ok("<a:noFill/>".into());
    }
    if fill.starts_with("unsupported:") {
        return Err(DltError::unsupported("this fill cannot be written back exactly"));
    }
    solid_fill(fill)
}

/// Relationship ids a part references: the values of its attributes in the relationships namespace (`r:embed`,
/// `r:link`, `r:id`, `r:pict`, ...), whatever prefix and quote style the part writes them with.
fn referenced_ids(xml: &[u8]) -> DltResult<BTreeSet<String>> {
    let parsed = Parsed::new(xml)?;
    Ok(parsed
        .doc
        .descendants()
        .flat_map(|node| node.attributes())
        .filter(|attribute| attribute.namespace() == Some(NS_R))
        .map(|attribute| attribute.value().to_string())
        .collect())
}

pub(crate) use designllm_package::opc::{next_rel_id, relative_target as relative};

/// Grid edges are rounded cumulatively so the last edge ends exactly at the requested width.
pub fn table_widths(total: i64, weights: &[u32]) -> DltResult<Vec<i64>> {
    let sum: i128 = weights.iter().map(|w| i128::from(*w)).sum();
    if sum == 0 || total <= 0 {
        return Err(DltError::invalid("empty table width"));
    }
    let (mut weight, mut prev) = (0_i128, 0);
    weights.iter().map(|w| {
        weight += i128::from(*w);
        let edge = ((i128::from(total) * weight + sum / 2) / sum) as i64;
        let width = edge - prev;
        prev = edge;
        if width <= 0 { return Err(DltError::invalid("each table column needs a positive width")); }
        Ok(width)
    }).collect()
}

fn table_cell(cell: &Node, header: bool) -> DltResult<String> {
    if cell.kind != NodeKind::Rectangle || !cell.children.is_empty() || cell.asset.is_some()
        || !cell.interactions.is_empty() || !cell.variants.is_empty() || !cell.ext.set_fields().is_empty()
    {
        return Err(DltError::invalid("table cells must be plain rectangle children"));
    }
    crate::guard::check_style(&cell.style, "in a slide table", Some(&cell.id))?;
    if cell.style.stroke_dash.is_some() || !matches!(cell.style.align.as_str(), "left" | "center" | "right")
        || !(100 * 127..=400_000 * 127).contains(&cell.style.font_size)
    {
        return Err(DltError::unsupported("unsupported table cell border, alignment or font size"));
    }
    let mut style = cell.style.clone();
    let default = Style::default();
    let mut props = String::new();
    if style.stroke != default.stroke || style.stroke_width != default.stroke_width {
        let width = crate::v12::checked_line_width(style.stroke_width, &cell.id)?;
        let fill = fill_fragment(&style.stroke)?;
        for edge in ["lnL", "lnR", "lnT", "lnB"] {
            props.push_str(&format!(r#"<a:{edge} w="{width}">{fill}</a:{edge}>"#));
        }
    }
    if style.fill != default.fill {
        props.push_str(&fill_fragment(&style.fill)?);
    }
    if header && style.color == default.color {
        style.color = "#FFFFFF".into();
        style.bold = true;
    }
    let anchor = match style.vertical_align {
        Some(VerticalAlign::Bottom) => "b",
        Some(VerticalAlign::Top) => "t",
        _ => "ctr",
    };
    let align = align_attr(&style.align);
    let run = generated_rpr(&style)?;
    let mut body = String::new();
    for line in cell.text.split('\n') {
        let text = pxml::escape_text(line)?;
        body.push_str(&format!(r#"<a:p><a:pPr algn="{align}"/><a:r>{run}<a:t>{text}</a:t></a:r></a:p>"#));
    }
    Ok(format!(r#"<a:tc><a:txBody><a:bodyPr/><a:lstStyle/>{body}</a:txBody><a:tcPr anchor="{anchor}">{props}</a:tcPr></a:tc>"#))
}

/// Adds a native table to the slide part. The built-in Medium Style 2 supplies banding and the 1 pt grid and 3 pt header rule.
/// The caller applies initial spans through the same edit path as subsequent merges.
pub fn insert_table(slide: &[u8], id: u32, node: &Node) -> DltResult<Vec<u8>> {
    let table = node.ext.table.as_ref().ok_or_else(|| DltError::invalid("missing table grid"))?;
    if node.kind != NodeKind::Group || node.ext.set_fields() != ["table"] || !node.text.is_empty()
        || !node.interactions.is_empty() || !node.variants.is_empty() || node.asset.is_some() || node.style != Style::default()
    {
        return Err(DltError::invalid("a slide table needs a plain group with cell formatting on its rectangles"));
    }
    let rows = table.rows.len();
    let cols = table.rows.first().map_or(0, |row| row.cell_ids.len());
    let Rect { x, y, width, height } = node.bounds;
    if node.layout.as_ref().is_some_and(|l| l.mode != "grid" || l.grid_columns != Some(cols as u32)
        || l.gap != 0 || l.row_gap.unwrap_or(0) != 0 || !l.breakpoints.is_empty())
    {
        return Err(DltError::unsupported("a table needs a fixed grid without gaps"));
    }
    if rows == 0 || cols == 0 || !node.bounds.size().valid() || height < rows as i64
        || x.unsigned_abs() > editable::MAX_COORDINATE as u64 || y.unsigned_abs() > editable::MAX_COORDINATE as u64
        || rows.checked_mul(cols) != Some(node.children.len())
        || table.header_row_id.as_ref().is_some_and(|h| h != &table.rows[0].id)
        || table.column_widths.as_ref().is_some_and(|w| w.len() != cols)
    {
        return Err(DltError::invalid("invalid table bounds, header or grid"));
    }
    let mut ids = BTreeSet::new();
    let mut row_ids = BTreeSet::new();
    let weights = table.column_widths.clone().unwrap_or_else(|| vec![1; cols]);
    let mut grid = String::new();
    for width in table_widths(width, &weights)? {
        grid.push_str(&format!(r#"<a:gridCol w="{width}"/>"#));
    }
    let mut body = String::new();
    let first = table.header_row_id.is_some();
    for (i, row) in table.rows.iter().enumerate() {
        if row.cell_ids.len() != cols || row.id.is_empty() || !row_ids.insert(&row.id) {
            return Err(DltError::invalid("each table row needs a unique ID and one cell per column"));
        }
        let h = height / rows as i64 + i64::from((i as i64) < height % rows as i64);
        body.push_str(&format!(r#"<a:tr h="{h}">"#));
        for (j, key) in row.cell_ids.iter().enumerate() {
            let cell = &node.children[i * cols + j];
            if key.is_empty() || key != &cell.id || !ids.insert(key) {
                return Err(DltError::invalid("table cell IDs must be unique and match the children in row order"));
            }
            body.push_str(&table_cell(cell, first && i == 0)?);
        }
        body.push_str("</a:tr>");
    }
    if table.cell_spans.keys().any(|key| !ids.contains(key)) {
        return Err(DltError::invalid("unknown table span anchor"));
    }
    let name = pxml::escape_attr(&node.id)?;
    let first = u8::from(first);
    let frame = format!(r#"<p:graphicFrame xmlns:p="{NS_P}" xmlns:a="{NS_A}"><p:nvGraphicFramePr><p:cNvPr id="{id}" name="{name}"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp="1"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{width}" cy="{height}"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr firstRow="{first}" bandRow="1"><a:tableStyleId>{{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}}</a:tableStyleId></a:tblPr><a:tblGrid>{grid}</a:tblGrid>{body}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#);
    let parsed = Parsed::new(slide)?;
    let tree = child(parsed.root(), NS_P, "cSld").and_then(|n| child(n, NS_P, "spTree")).ok_or_else(|| malformed("missing slide tree"))?;
    let before = child(tree, NS_P, "extLst").map(|n| parsed.span(n).start);
    pxml::apply_checked(slide, vec![pxml::insert_child(slide, &parsed.span(tree), before, &frame)?])
}

/// A new slide with an empty shape tree. Shapes are appended to it.
fn new_slide_skeleton() -> Vec<u8> {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<p:sld xmlns:a=\"{NS_A}\" xmlns:r=\"{NS_R}\" xmlns:p=\"{NS_P}\"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr></p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"
    )
    .into_bytes()
}

/// The slide number of a notes page (`idx` 5, as PowerPoint writes it). The field shows the number of the slide when PowerPoint
/// draws the page; its cached text is the field's placeholder glyph.
const SLIDE_NUMBER_PLACEHOLDER: &str = r#"<p:sp><p:nvSpPr><p:cNvPr id="4" name="Slide Number Placeholder 3"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph type="sldNum" sz="quarter" idx="5"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:fld id="{B2C4D6E8-0A1B-4C2D-8E3F-5A6B7C8D9E0F}" type="slidenum"><a:rPr lang="en-US"/><a:t>‹#›</a:t></a:fld><a:endParaRPr lang="en-US"/></a:p></p:txBody></p:sp>"#;

/// The same placeholder on the notes master, with the position of the default notes page.
const SLIDE_NUMBER_MASTER: &str = r#"<p:sp><p:nvSpPr><p:cNvPr id="4" name="Slide Number Placeholder 3"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph type="sldNum" sz="quarter" idx="5"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x="3884613" y="8685213"/><a:ext cx="2971800" cy="458787"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr vert="horz" lIns="91440" tIns="45720" rIns="91440" bIns="45720" rtlCol="0" anchor="b"/><a:lstStyle><a:lvl1pPr algn="r"><a:defRPr sz="1200"/></a:lvl1pPr></a:lstStyle><a:p><a:fld id="{C3D5E7F9-1B2C-4D3E-9F40-6A7B8C9D0E1F}" type="slidenum"><a:rPr lang="en-US"/><a:t>‹#›</a:t></a:fld><a:endParaRPr lang="en-US"/></a:p></p:txBody></p:sp>"#;

/// Notes slide with a slide-image placeholder, a body placeholder that holds `text`, and a slide number placeholder.
fn new_notes_xml(text: &str) -> DltResult<Vec<u8>> {
    let rich = notes_rich(text, None, &[]);
    let body = paragraphs_xml(&rich)?;
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<p:notes xmlns:a=\"{NS_A}\" xmlns:r=\"{NS_R}\" xmlns:p=\"{NS_P}\"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr><p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Slide Image Placeholder 1\"/><p:cNvSpPr><a:spLocks noGrp=\"1\" noRot=\"1\" noChangeAspect=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"sldImg\"/></p:nvPr></p:nvSpPr><p:spPr/></p:sp><p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Notes Placeholder 2\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"body\" idx=\"1\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/>{body}</p:txBody></p:sp>{SLIDE_NUMBER_PLACEHOLDER}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:notes>"
    )
    .into_bytes())
}

/// Replaces the body placeholder paragraphs of an existing notes slide with `text`.
fn patch_notes(base: &[u8], notes: &ReadNotes, text: &str) -> DltResult<Vec<u8>> {
    let body = notes
        .body
        .as_ref()
        .ok_or_else(|| DltError::unsupported("the notes slide has no body placeholder to edit"))?;
    let parsed = Parsed::new(base)?;
    let decls = xmlx::in_scope_declarations(parsed.root());
    let template = notes.rich.paragraphs.iter().flat_map(|p| p.units.iter()).find_map(|u| u.style().cloned());
    let target = notes_rich(text, template, &notes.rich.paragraphs);
    let splices = text_body_splices(base, &decls, body, &notes.rich, &target)?;
    pxml::apply_checked(base, splices)
}

/// Rich text for notes text: one paragraph per line. Alignment and spacing follow the paragraph at the same
/// index in `source_paragraphs`. Vertical tab marks a line break.
fn notes_rich(text: &str, template: Option<Style>, source_paragraphs: &[Para]) -> RichText {
    let style = template.unwrap_or_else(|| run_style(FALLBACK_FONT.into(), 1200 * 127, "#000000".into(), false, false, "left"));
    let lines: Vec<&str> = if text.is_empty() { vec![""] } else { text.split('\n').collect() };
    let paragraphs = lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let props = source_paragraphs.get(index).map(|p| p.props.clone()).unwrap_or_default();
            let units = line
                .chars()
                .map(|ch| if ch == BREAK_CHAR { Unit::Break } else { Unit::Char { ch, style: style.clone(), link: None } })
                .collect();
            Para { props, units }
        })
        .collect();
    RichText { paragraphs }
}

/// Paragraph XML for generated text. Rich text is always rebuilt from the model here, never from a template.
fn paragraphs_xml(rich: &RichText) -> DltResult<String> {
    let mut out = String::new();
    for para in &rich.paragraphs {
        out.push_str(&paragraph_xml(&[], "", None, para)?);
    }
    Ok(out)
}

fn notes_master_xml() -> Vec<u8> {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<p:notesMaster xmlns:a=\"{NS_A}\" xmlns:r=\"{NS_R}\" xmlns:p=\"{NS_P}\"><p:cSld><p:bg><p:bgRef idx=\"1001\"><a:schemeClr val=\"bg1\"/></p:bgRef></p:bg><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr><p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Slide Image Placeholder 1\"/><p:cNvSpPr><a:spLocks noGrp=\"1\" noRot=\"1\" noChangeAspect=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"sldImg\" idx=\"2\"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"685800\" y=\"1143000\"/><a:ext cx=\"5486400\" cy=\"3086100\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:noFill/><a:ln w=\"12700\"><a:solidFill><a:prstClr val=\"black\"/></a:solidFill></a:ln></p:spPr></p:sp><p:sp><p:nvSpPr><p:cNvPr id=\"3\" name=\"Notes Placeholder 2\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"body\" sz=\"quarter\" idx=\"3\"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x=\"685800\" y=\"4400550\"/><a:ext cx=\"5486400\" cy=\"3600450\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr vert=\"horz\" lIns=\"91440\" tIns=\"45720\" rIns=\"91440\" bIns=\"45720\" rtlCol=\"0\"/><a:lstStyle/><a:p><a:pPr lvl=\"0\"/><a:r><a:rPr lang=\"en-US\"/><a:t>Click to edit Master text styles</a:t></a:r></a:p></p:txBody></p:sp>{SLIDE_NUMBER_MASTER}</p:spTree></p:cSld><p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/><p:notesStyle><a:lvl1pPr marL=\"0\" algn=\"l\" defTabSz=\"914400\" rtl=\"0\" eaLnBrk=\"1\" latinLnBrk=\"0\" hangingPunct=\"1\"><a:defRPr sz=\"1200\" kern=\"1200\"><a:solidFill><a:schemeClr val=\"tx1\"/></a:solidFill><a:latin typeface=\"+mn-lt\"/><a:ea typeface=\"+mn-ea\"/><a:cs typeface=\"+mn-cs\"/></a:defRPr></a:lvl1pPr></p:notesStyle></p:notesMaster>"
    )
    .into_bytes()
}

/// The fill of a new shape: its gradient when it has one, otherwise its solid fill.
fn new_shape_fill(node: &Node, losses: &mut Vec<Diagnostic>) -> DltResult<String> {
    if node.style.gradient.is_some() {
        return crate::v12::fill_xml(&node.style, &node.id, losses);
    }
    fill_fragment(&node.style.fill)
}

/// `p:ph` as PowerPoint writes it: `type` is left out for `obj`; `sz` and a nonzero `idx` are written when set.
fn ph_element_xml(map: &ShapeMap) -> String {
    let ty = map.placeholder.as_deref().unwrap_or("obj");
    let mut out = String::from("<p:ph");
    if ty != "obj" {
        out.push_str(&format!(" type=\"{ty}\""));
    }
    if let Some(sz) = &map.placeholder_sz {
        out.push_str(&format!(" sz=\"{sz}\""));
    }
    if let Some(idx) = map.placeholder_idx.filter(|idx| *idx != 0) {
        out.push_str(&format!(" idx=\"{idx}\""));
    }
    out.push_str("/>");
    out
}

/// Puts `xfrm` first in a shape's `p:spPr`, which has none of its own.
fn own_xfrm_splice(xml: &[u8], sp_pr: &Range<usize>, xfrm: &str) -> DltResult<Splice> {
    let text = std::str::from_utf8(&xml[sp_pr.clone()]).map_err(|_| malformed("spPr is not UTF-8"))?;
    if let Some(open) = text.strip_suffix("/>") {
        let name = text.trim_start_matches('<').split(|c: char| c.is_whitespace() || c == '/' || c == '>').next().unwrap_or("p:spPr");
        return Ok(Splice { range: sp_pr.clone(), replacement: format!("{open}>{xfrm}</{name}>").into_bytes() });
    }
    let end = text.find('>').ok_or_else(|| malformed("spPr has no end of its start tag"))?;
    let at = sp_pr.start + end + 1;
    Ok(Splice { range: at..at, replacement: xfrm.as_bytes().to_vec() })
}

/// Shape XML for a new text box, rectangle, or ellipse.
fn shape_xml(node: &Node, node_map: &ShapeMap, losses: &mut Vec<Diagnostic>) -> DltResult<String> {
    let cnvpr = node_map.cnvpr_id;
    let rich = RichText::from_parts(&node.text, &node_map.paragraphs)?;
    let label = if node_map.text_box { "TextBox" } else { "Shape" };
    let name = pxml::escape_attr(&format!("{label} {cnvpr}"))?;
    let cnv_sp = if node_map.text_box { "<p:cNvSpPr txBox=\"1\"/>" } else { "<p:cNvSpPr/>" };
    let (cnv_sp, nv_pr) = if node_map.placeholder.is_some() {
        ("<p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr>", format!("<p:nvPr>{}</p:nvPr>", ph_element_xml(node_map)))
    } else {
        (cnv_sp, "<p:nvPr/>".to_string())
    };
    let fill = new_shape_fill(node, losses)?;
    let width = crate::v12::checked_line_width(node.style.stroke_width, &node.id)?;
    let ln = line_fragment(&node.style.stroke, width, node.style.stroke_dash)?;
    let effects =editable::effect_list_xml(&node.style.shadows, &node.id, losses)?;
    let body = if node_map.has_text_body || !rich.paragraphs.is_empty() { tx_body_xml(&rich, &node_map.body)? } else { String::new() };
    Ok(format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"{cnvpr}\" name=\"{name}\"/>{cnv_sp}{nv_pr}</p:nvSpPr><p:spPr>{}<a:prstGeom prst=\"{}\"><a:avLst/></a:prstGeom>{fill}{ln}{effects}</p:spPr>{body}</p:sp>",
        xfrm_xml(&node.bounds, node.ext.flip_h, node.ext.flip_v, node.ext.rotation_millidegrees),
        pxml::escape_attr(&node_map.geometry)?
    ))
}

/// A new vector path: custom geometry in its canonical form, with the fill and the outline of the node and no text body.
/// Losses of the geometry, such as overlapping subpaths, are added to `losses`.
fn path_shape_xml(node: &Node, node_map: &ShapeMap, losses: &mut Vec<Diagnostic>) -> DltResult<String> {
    let cnvpr = node_map.cnvpr_id;
    let path = node.ext.path.as_ref().ok_or_else(|| malformed(format!("path {} has no geometry", node.id)))?;
    let geometry = crate::v12::cust_geom_xml(path, &node.id, losses)?;
    let fill = new_shape_fill(node, losses)?;
    let width = crate::v12::checked_line_width(node.style.stroke_width, &node.id)?;
    let ln = line_fragment(&node.style.stroke, width, node.style.stroke_dash)?;
    let name = pxml::escape_attr(&format!("Freeform {cnvpr}"))?;
    Ok(format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"{cnvpr}\" name=\"{name}\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr>{}{geometry}{fill}{ln}</p:spPr></p:sp>",
        xfrm_xml(&node.bounds, node.ext.flip_h, node.ext.flip_v, node.ext.rotation_millidegrees)
    ))
}

/// The outer shadow of a preset shape changes. A modelled `a:effectLst` is replaced, or removed when no shadow is left. A
/// shape without one gets a new `a:effectLst` before its schema successors. An `a:effectLst` that the reader kept as an
/// opaque region is not rewritten, so a change to its shadow is refused.
fn effect_splices(
    parsed: &Parsed<'_>,
    source: &ReadShape,
    shadows: &[Shadow],
    node_id: &str,
    losses: &mut Vec<Diagnostic>,
) -> DltResult<Vec<Splice>> {
    match &source.spans.effect_list {
        Some(range) if shadows.is_empty() => Ok(vec![Splice { range: range.clone(), replacement: Vec::new() }]),
        Some(range) => {
            let fragment = editable::effect_list_xml(shadows, node_id, losses)?;
            Ok(vec![pxml::replace_element(range, &fragment)])
        }
        None => {
            let sp_pr = source.spans.sp_pr.as_ref().ok_or_else(|| malformed("shape has no spPr"))?;
            if has_unmodelled_effects(parsed, sp_pr)? {
                return Err(DltError::unsupported(format!(
                    "the shadow of {node_id} is kept in the file as written and cannot be changed exactly"
                )));
            }
            let fragment = editable::effect_list_xml(shadows, node_id, losses)?;
            Ok(vec![insert_before_successor(parsed, sp_pr, &SPPR_EFFECT_SUCCESSORS, &fragment)?])
        }
    }
}

/// Whether the `spPr` at `sp_pr` holds an `a:effectLst` or `a:effectDag` element.
fn has_unmodelled_effects(parsed: &Parsed<'_>, sp_pr: &Range<usize>) -> DltResult<bool> {
    let element = parsed.at(sp_pr.start)?;
    Ok(elements(element)
        .iter()
        .any(|c| c.tag_name().namespace() == Some(NS_A) && matches!(c.tag_name().name(), "effectLst" | "effectDag")))
}

/// `a:ln` for a new shape. `width` must already be checked by `v12::checked_line_width`.
pub(crate) fn line_fragment(stroke: &str, width: i64, dash: Option<StrokeDash>) -> DltResult<String> {
    let dash = dash.map(prst_dash_xml).unwrap_or_default();
    if stroke == "none" {
        return Ok(format!("<a:ln w=\"{width}\"><a:noFill/>{dash}</a:ln>"));
    }
    Ok(format!("<a:ln w=\"{width}\">{}{dash}</a:ln>", solid_fill(stroke)?))
}

/// The `a:xfrm` of a shape: its box, the mirror, and the clockwise rotation (`NodeExt.rotation_millidegrees`, written in
/// 60000ths of a degree). A zero rotation is left out, as the source of a shape without one.
pub(crate) fn xfrm_xml(bounds: &Rect, flip_h: bool, flip_v: bool, rotation_millidegrees: Option<i32>) -> String {
    let mut attrs = String::new();
    if let Some(degrees) = rotation_millidegrees.filter(|degrees| *degrees != 0) {
        attrs.push_str(&format!(" rot=\"{}\"", i64::from(degrees) * 60));
    }
    if flip_h {
        attrs.push_str(" flipH=\"1\"");
    }
    if flip_v {
        attrs.push_str(" flipV=\"1\"");
    }
    format!(
        "<a:xfrm{attrs}><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm>",
        bounds.x, bounds.y, bounds.width, bounds.height
    )
}

fn picture_xml(node: &Node, node_map: &ShapeMap, rid: &str) -> DltResult<String> {
    let cnvpr = node_map.cnvpr_id;
    Ok(format!(
        "<p:pic><p:nvPicPr><p:cNvPr id=\"{cnvpr}\" name=\"Picture {cnvpr}\"/><p:cNvPicPr><a:picLocks noChangeAspect=\"1\"/></p:cNvPicPr><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr></p:pic>",
        xfrm_xml(&node.bounds, node.ext.flip_h, node.ext.flip_v, node.ext.rotation_millidegrees)
    ))
}

fn connector_xml(node: &Node, node_map: &ShapeMap) -> DltResult<String> {
    let cnvpr = node_map.cnvpr_id;
    let width = crate::v12::checked_line_width(node.style.stroke_width, &node.id)?;
    let markers = crate::v12::line_end_xml(&node.style);
    let legacy_tail = if markers.is_empty() && node_map.arrow { "<a:tailEnd type=\"triangle\"/>" } else { "" };
    let ln = if node.style.stroke == "none" {
        format!("<a:ln w=\"{width}\"><a:noFill/>{markers}{legacy_tail}</a:ln>")
    } else {
        format!("<a:ln w=\"{width}\">{}{markers}{legacy_tail}</a:ln>", solid_fill(&node.style.stroke)?)
    };
    Ok(format!(
        "<p:cxnSp><p:nvCxnSpPr><p:cNvPr id=\"{cnvpr}\" name=\"Line {cnvpr}\"/><p:cNvCxnSpPr/><p:nvPr/></p:nvCxnSpPr><p:spPr>{}<a:prstGeom prst=\"{}\"><a:avLst/></a:prstGeom>{ln}</p:spPr></p:cxnSp>",
        xfrm_xml(&node.bounds, node.ext.flip_h, node.ext.flip_v, node.ext.rotation_millidegrees),
        pxml::escape_attr(&node_map.geometry)?
    ))
}

/// A complete `p:txBody` for generated text.
fn tx_body_xml(rich: &RichText, body: &BodyMap) -> DltResult<String> {
    let wrap = if body.wrap_square { "square" } else { "none" };
    let rich = if rich.paragraphs.is_empty() {
        RichText { paragraphs: vec![Para { props: ParaProps::default(), units: vec![] }] }
    } else {
        rich.clone()
    };
    let paragraphs = paragraphs_xml(&rich)?;
    Ok(format!(
        "<p:txBody><a:bodyPr wrap=\"{wrap}\" lIns=\"{}\" tIns=\"{}\" rIns=\"{}\" bIns=\"{}\" anchor=\"{}\" rtlCol=\"0\"/><a:lstStyle/>{paragraphs}</p:txBody>",
        body.insets[0], body.insets[1], body.insets[2], body.insets[3], body.anchor
    ))
}

/// Presentation part with the new slide list. Adds the notes master id list when the notes master is new.
fn presentation_xml(base: &[u8], entries: &[(u32, String)], created_notes_master_rid: Option<&str>, joins: &BTreeMap<u32, u32>) -> DltResult<Vec<u8>> {
    let parsed = Parsed::new(base)?;
    let root = parsed.root();
    let mut list = String::from("<p:sldIdLst>");
    for (sld_id, rid) in entries {
        list.push_str(&format!("<p:sldId id=\"{sld_id}\" r:id=\"{}\"/>", pxml::escape_attr(rid)?));
    }
    list.push_str("</p:sldIdLst>");
    let mut splices = Vec::new();
    match child(root, NS_P, "sldIdLst") {
        Some(existing) => splices.push(pxml::replace_element(&parsed.span(existing), &list)),
        None => {
            let at = match first_child_matching(&parsed, &PRES_AFTER_SLDIDLST) {
                Some(at) => at,
                None => root_content_end(&parsed)?,
            };
            splices.push(pxml::insert_at(at, &list));
        }
    }
    splices.extend(section_splices(&parsed, entries, joins)?);
    if let Some(rid) = created_notes_master_rid {
        if child(root, NS_P, "notesMasterIdLst").is_none() {
            let fragment = format!("<p:notesMasterIdLst><p:notesMasterId r:id=\"{}\"/></p:notesMasterIdLst>", pxml::escape_attr(rid)?);
            let mut before: Vec<&str> = vec!["sldIdLst"];
            before.extend_from_slice(&PRES_AFTER_SLDIDLST);
            let at = match first_child_matching(&parsed, &before) {
                Some(at) => at,
                None => root_content_end(&parsed)?,
            };
            splices.push(pxml::insert_at(at, &fragment));
        }
    }
    pxml::apply_checked(base, splices)
}

/// Rebuilds p14:sldIdLst. Only a change in relative order of existing slides is a reorder.
fn section_splices(parsed: &Parsed<'_>, entries: &[(u32, String)], joins: &BTreeMap<u32, u32>) -> DltResult<Vec<Splice>> {
    let Some(ext_list) = child(parsed.root(), NS_P, "extLst") else {
        return Ok(Vec::new());
    };
    // One record per section element, in document order.
    struct Section {
        span: Range<usize>,
        list: Range<usize>,
        prefix: String,
        slides: Vec<u32>,
    }
    let mut sections: Vec<Section> = Vec::new();
    for ext in elements(ext_list) {
        let Some(section_list) = child(ext, NS_P14, "sectionLst") else {
            continue;
        };
        for section in children(section_list, NS_P14, "section") {
            let Some(ids_list) = child(section, NS_P14, "sldIdLst") else {
                continue;
            };
            let slides: Vec<u32> = children(ids_list, NS_P14, "sldId")
                .iter()
                .filter_map(|id| id.attribute("id").and_then(|value| value.parse().ok()))
                .collect();
            sections.push(Section {
                span: parsed.span(section),
                list: parsed.span(ids_list),
                prefix: prefix_of(parsed, section),
                slides,
            });
        }
    }
    if sections.is_empty() {
        return Ok(Vec::new());
    }
    let positions: BTreeMap<_, _> = entries.iter().enumerate().map(|(i, (id, _))| (*id, i)).collect();
    let reordered = child(parsed.root(), NS_P, "sldIdLst").is_some_and(|list| {
        !children(list, NS_P, "sldId").iter()
            .filter_map(|s| positions.get(&s.attribute("id")?.parse::<u32>().ok()?))
            .is_sorted()
    });
    // PowerPoint's left-to-right MoveTo sequence assigns each slide to its predecessor's section,
    // even at an unchanged index. The first move uses the first occupied section (#171).
    let destination = sections.iter().position(|s| !s.slides.is_empty()).filter(|_| reordered);
    let mut owner: BTreeMap<u32, usize> = BTreeMap::new();
    for (index, section) in sections.iter().enumerate() {
        for id in &section.slides {
            owner.entry(*id).or_insert(index);
        }
    }
    // Each slide takes its own section when that section is still open, and otherwise the section of the slide before it.
    // A section that the order has left is never entered again, so every section is one run of the slide order.
    let mut lists: Vec<Vec<u32>> = vec![Vec::new(); sections.len()];
    let mut order: Vec<usize> = Vec::new();
    let mut current: Option<usize> = None;
    for (sld_id, _) in entries {
        let own = destination
            .or_else(|| owner.get(sld_id).copied())
            .or_else(|| joins.get(sld_id).and_then(|original| owner.get(original).copied()));
        let section = match (own, current) {
            (Some(own), Some(open)) if own == open => open,
            (Some(own), _) if !order.contains(&own) => own,
            _ => current.unwrap_or(0),
        };
        if !order.contains(&section) {
            order.push(section);
        }
        current = Some(section);
        lists[section].push(*sld_id);
    }
    // Empty sections have no slide to order them by. Keep their original slots and move only occupied sections.
    let mut occupied = order.into_iter();
    let mut splices = Vec::with_capacity(sections.len());
    for (slot, section) in sections.iter().enumerate() {
        if lists[slot].is_empty() && section.slides.is_empty() { continue; }
        let source = if lists[slot].is_empty() { slot } else { occupied.next().ok_or_else(|| malformed("missing section"))? };
        let original = &sections[source];
        if slot == source && lists[source] == original.slides { continue; }
        let qualify = |local: &str| if original.prefix.is_empty() { local.to_string() } else { format!("{}:{local}", original.prefix) };
        let items: String = lists[source].iter().map(|id| format!("<{} id=\"{id}\"/>", qualify("sldId"))).collect();
        let list = if items.is_empty() {
            format!("<{}/>", qualify("sldIdLst"))
        } else {
            format!("<{0}>{items}</{0}>", qualify("sldIdLst"))
        };
        let mut replacement = parsed.xml()[original.span.start..original.list.start].to_vec();
        replacement.extend_from_slice(list.as_bytes());
        replacement.extend_from_slice(&parsed.xml()[original.list.end..original.span.end]);
        splices.push(Splice { range: section.span.clone(), replacement });
    }
    Ok(splices)
}

/// The namespace prefix the start tag of `node` is written with (`p14`), or empty when it has none.
fn prefix_of(parsed: &Parsed<'_>, node: XNode<'_, '_>) -> String {
    let start = parsed.span(node).start;
    let name: String = parsed.xml()[start + 1..]
        .iter()
        .take_while(|&&b| !b.is_ascii_whitespace() && b != b'>' && b != b'/')
        .map(|&b| b as char)
        .collect();
    name.split_once(':').map_or_else(String::new, |(prefix, _)| prefix.to_string())
}

/// Start offset of the first presentation child whose name is in `names`.
fn first_child_matching(parsed: &Parsed<'_>, names: &[&str]) -> Option<usize> {
    parsed
        .root()
        .children()
        .find(|c| c.is_element() && c.tag_name().namespace() == Some(NS_P) && names.contains(&c.tag_name().name()))
        .map(|c| parsed.span(c).start)
}

/// Offset just before the presentation end tag. The end tag is found from the document, not assumed to be `</p:presentation>`.
/// A presentation with no content has nowhere to take a new child, so it is refused.
fn root_content_end(parsed: &Parsed<'_>) -> DltResult<usize> {
    let root = parsed.span(parsed.root());
    let content = pxml::content_range(parsed.xml(), &root)?.ok_or_else(|| malformed("the presentation has no content"))?;
    Ok(content.end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::UnitKind;

    const DECLS: &str = " xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";
    const PLAIN_RPR: &str = "<a:rPr lang=\"en-US\" sz=\"1800\"/>";
    const LINK_RPR: &str = "<a:rPr lang=\"en-US\" sz=\"1800\" u=\"sng\"><a:hlinkClick r:id=\"rId7\"/></a:rPr>";

    fn style(font: &str) -> Style {
        Style { font_family: font.into(), font_size: 18 * 12700, color: "#000000".into(), ..Default::default() }
    }

    /// Source paragraph with one run per `(text, rPr)` pair, and the spans that `read_paragraph` would record.
    fn source(runs: &[(&str, &str)], style: &Style) -> (String, Para, ParaSpans) {
        let mut xml = String::from("<a:p>");
        let mut units = Vec::new();
        let mut spans = Vec::new();
        for (text, rpr) in runs {
            let run_start = xml.len();
            xml.push_str("<a:r>");
            let rpr_start = xml.len();
            xml.push_str(rpr);
            let rpr_end = xml.len();
            xml.push_str(&format!("<a:t>{text}</a:t></a:r>"));
            let run_end = xml.len();
            for ch in text.chars() {
                units.push(Unit::Char { ch, style: style.clone(), link: None });
                spans.push(UnitSpans { kind: UnitKind::Char, element: run_start..run_end, rpr: Some(rpr_start..rpr_end) });
            }
        }
        xml.push_str("</a:p>");
        let para = Para { props: ParaProps::default(), units };
        let para_spans = ParaSpans { element: 0..xml.len(), ppr: None, end_rpr: None, units: spans };
        (xml, para, para_spans)
    }

    fn target(text: &str, style: &Style) -> Para {
        Para { props: ParaProps::default(), units: text.chars().map(|ch| Unit::Char { ch, style: style.clone(), link: None }).collect() }
    }

    #[test]
    fn patch_rpr_applies_colour_size_bold_and_font_in_one_change() {
        let from = style("Arial");
        let to = Style { font_size: 24 * 12700, bold: true, color: "#FF0000".into(), font_family: "Malgun Gothic".into(), ..from.clone() };
        let patched = patch_rpr(PLAIN_RPR, DECLS, &from, &to).unwrap();
        assert!(patched.contains("sz=\"2400\"") && patched.contains("b=\"1\""), "{patched}");
        assert!(patched.to_ascii_uppercase().contains("FF0000"), "{patched}");
        assert!(patched.contains("<a:latin typeface=\"Malgun Gothic\"/>") && patched.contains("<a:ea typeface=\"Malgun Gothic\"/>"), "{patched}");
        let wrapped = format!("<root{DECLS}>{patched}</root>");
        roxmltree::Document::parse(&wrapped).expect("patched run properties stay well formed");
    }

    #[test]
    fn patch_ppr_applies_line_spacing_and_space_before_to_an_empty_paragraph_properties() {
        let from = ParaProps::default();
        let to = ParaProps { line_spacing_pct: 150, space_before: 12700, ..ParaProps::default() };
        let patched = patch_ppr("<a:pPr/>", DECLS, &from, &to).unwrap();
        assert!(patched.contains("<a:spcPct val=\"150000\"/>"), "{patched}");
        assert!(patched.contains("<a:spcPts val=\"100\"/>"), "{patched}");
    }

    #[test]
    fn patch_ppr_writes_each_spacing_in_the_mode_of_the_target() {
        let from = ParaProps::default();
        let to = ParaProps { line_spacing_pts: 304_800, space_before_pct: 20, space_after_pct: 10, ..ParaProps::default() };
        let patched = patch_ppr("<a:pPr/>", DECLS, &from, &to).unwrap();
        assert!(patched.contains("<a:lnSpc><a:spcPts val=\"2400\"/></a:lnSpc>"), "{patched}");
        assert!(patched.contains("<a:spcBef><a:spcPct val=\"20000\"/></a:spcBef>"), "{patched}");
        assert!(patched.contains("<a:spcAft><a:spcPct val=\"10000\"/></a:spcAft>"), "{patched}");
    }

    #[test]
    fn patch_ppr_replaces_a_percentage_with_points_when_the_spacing_mode_changes() {
        let from = ParaProps { space_before_pct: 20, ..ParaProps::default() };
        let to = ParaProps { space_before: 12_700, ..ParaProps::default() };
        let patched = patch_ppr("<a:pPr><a:spcBef><a:spcPct val=\"20000\"/></a:spcBef></a:pPr>", DECLS, &from, &to).unwrap();
        assert!(patched.contains("<a:spcBef><a:spcPts val=\"100\"/></a:spcBef>"), "{patched}");
        assert!(!patched.contains("spcPct"), "{patched}");
    }

    #[test]
    fn generated_ppr_writes_line_and_paragraph_spacing_in_schema_order() {
        let props = ParaProps { line_spacing_pts: 304_800, space_before_pct: 20, space_after: 12_700, ..ParaProps::default() };
        let xml = generated_ppr(&props).unwrap();
        assert!(
            xml.contains("<a:lnSpc><a:spcPts val=\"2400\"/></a:lnSpc><a:spcBef><a:spcPct val=\"20000\"/></a:spcBef><a:spcAft><a:spcPts val=\"100\"/></a:spcAft>"),
            "{xml}"
        );
    }

    #[test]
    fn patch_ppr_writes_indents_as_explicit_attributes_and_zero_when_one_is_removed() {
        let from = ParaProps { left_indent: 457_200, ..ParaProps::default() };
        let to = ParaProps { left_indent: 0, indent: -342_900, right_indent: 91_440, ..ParaProps::default() };
        let patched = patch_ppr("<a:pPr marL=\"457200\"/>", DECLS, &from, &to).unwrap();
        assert!(patched.contains("marL=\"0\"") && !patched.contains("457200"), "{patched}");
        assert!(patched.contains("indent=\"-342900\"") && patched.contains("marR=\"91440\""), "{patched}");
        let wrapped = format!("<root{DECLS}>{patched}</root>");
        roxmltree::Document::parse(&wrapped).expect("patched paragraph properties stay well formed");
    }

    #[test]
    fn patch_ppr_refuses_an_indent_outside_the_range_presentationml_allows() {
        let to = ParaProps { left_indent: -1, ..ParaProps::default() };
        let error = patch_ppr("<a:pPr/>", DECLS, &ParaProps::default(), &to).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn patch_ppr_replaces_the_bullet_elements_in_schema_order() {
        let to = ParaProps {
            list: Some(designllm_contracts::ParagraphList { kind: TextListKind::Bullet, level: 0, marker: Some("\u{F06C}".into()) }),
            bullet_color: Some("#FF0000".into()),
            bullet_font: Some("Wingdings".into()),
            bullet_size_pct: Some(80),
            ..ParaProps::default()
        };
        let before = "<a:pPr><a:spcBef><a:spcPts val=\"600\"/></a:spcBef><a:buNone/><a:defRPr/></a:pPr>";
        let patched = patch_ppr(before, DECLS, &ParaProps::default(), &to).unwrap();
        assert!(
            patched.contains(
                "<a:spcBef><a:spcPts val=\"600\"/></a:spcBef><a:buClr><a:srgbClr val=\"FF0000\"/></a:buClr><a:buSzPct val=\"80000\"/><a:buFont typeface=\"Wingdings\"/><a:buChar char=\"\u{F06C}\"/><a:defRPr/>"
            ),
            "{patched}"
        );
        assert!(!patched.contains("buNone"), "{patched}");
    }

    #[test]
    fn bullet_block_writes_the_start_number_and_the_text_values_for_unset_colour_size_and_font() {
        let props = ParaProps {
            list: Some(designllm_contracts::ParagraphList { kind: TextListKind::Numbered, level: 0, marker: Some("arabicPeriod".into()) }),
            start_at: Some(3),
            ..ParaProps::default()
        };
        assert_eq!(bullet_block_xml(&props).unwrap(), "<a:buClrTx/><a:buSzTx/><a:buFontTx/><a:buAutoNum type=\"arabicPeriod\" startAt=\"3\"/>");
        let none = generated_ppr(&ParaProps::default()).unwrap();
        assert!(none.contains("<a:buClrTx/><a:buSzTx/><a:buFontTx/><a:buNone/>"), "{none}");
    }

    #[test]
    fn replaced_text_keeps_the_hyperlink_and_underline_of_the_run_it_replaces() {
        let style = style("Arial");
        let (xml, src, spans) = source(&[("Hello", LINK_RPR)], &style);
        // Partial edit: the matched prefix keeps its run, and the inserted character takes the same run.
        let out = paragraph_xml(xml.as_bytes(), DECLS, Some((&src, &spans)), &target("Hi", &style)).unwrap();
        // The `i` follows the end of the link, so it is written without the hyperlink (bugs/slides-hyperlink-extends.md).
        assert!(out.contains("<a:t>H</a:t>") && out.contains("<a:t>i</a:t>") && out.contains("r:id=\"rId7\""), "{out}");
        assert_eq!(out.matches("hlinkClick").count(), 1, "{out}");
        assert!(out.find("<a:t>i</a:t>").unwrap() > out.find("hlinkClick").unwrap(), "{out}");
        // Full replacement: no character matches, so the new text takes the run of the first replaced character.
        let out = paragraph_xml(xml.as_bytes(), DECLS, Some((&src, &spans)), &target("Xy", &style)).unwrap();
        assert!(out.contains("<a:t>Xy</a:t>") && out.contains("u=\"sng\"") && out.contains("r:id=\"rId7\""), "{out}");
        assert_eq!(out.matches("<a:r>").count(), 1, "{out}");
    }

    #[test]
    fn replacing_a_trailing_link_after_unformatted_text_clears_the_link() {
        let style = style("Arial");
        let (xml, mut src, mut spans) = source(&[("A", ""), ("Link", LINK_RPR)], &style);
        spans.units[0].rpr = None;
        for unit in &mut src.units[1..] {
            if let Unit::Char { link, .. } = unit {
                *link = Some(Box::new(model::LinkStyle { id: "rId7".into(), color: style.color.clone(), underline: style.underline }));
            }
        }
        let out = paragraph_xml(xml.as_bytes(), DECLS, Some((&src, &spans)), &target("AX", &style)).unwrap();
        assert!(!out.contains("hlinkClick"), "{out}");
    }

    #[test]
    fn text_typed_at_the_end_of_a_link_is_not_linked_and_text_inside_it_is() {
        let style = style("Arial");
        let (xml, src, spans) = source(&[("Hello", LINK_RPR)], &style);
        let run_of = |out: &str, text: &str| -> String {
            let at = out.find(&format!("<a:t>{text}</a:t>")).unwrap_or_else(|| panic!("{text} in {out}"));
            let start = out[..at].rfind("<a:r>").unwrap();
            out[start..at].to_string()
        };
        // Typed after the last letter: a new run without the hyperlink.
        let out = paragraph_xml(xml.as_bytes(), DECLS, Some((&src, &spans)), &target("Hello!", &style)).unwrap();
        assert!(run_of(&out, "Hello").contains("hlinkClick") && !run_of(&out, "!").contains("hlinkClick"), "{out}");
        // Typed inside the link: the new character stays linked.
        let out = paragraph_xml(xml.as_bytes(), DECLS, Some((&src, &spans)), &target("Helxlo", &style)).unwrap();
        assert!(out.matches("hlinkClick").count() == out.matches("<a:r>").count(), "{out}");
    }

    #[test]
    fn neighbouring_runs_with_different_hyperlinks_stay_in_separate_runs() {
        let style = style("Arial");
        let (xml, src, spans) = source(&[("A", LINK_RPR), ("B", PLAIN_RPR)], &style);
        let out = paragraph_xml(xml.as_bytes(), DECLS, Some((&src, &spans)), &target("AB", &style)).unwrap();
        assert_eq!(out.matches("<a:r>").count(), 2, "{out}");
        assert_eq!(out.matches("hlinkClick").count(), 1, "hyperlink must stay on A only: {out}");
        // The run properties of A come before its text, so the hyperlink must precede `<a:t>A</a:t>`.
        assert!(out.find("hlinkClick").unwrap() < out.find("<a:t>A</a:t>").unwrap(), "{out}");
    }

    #[test]
    fn underline_and_strikethrough_are_written_on_a_run_and_on_a_new_run() {
        let plain = style("Arial");
        let decorated = Style { underline: Some(true), strikethrough: Some(true), ..plain.clone() };
        let on = patch_rpr(PLAIN_RPR, DECLS, &plain, &decorated).unwrap();
        assert!(on.contains("u=\"sng\"") && on.contains("strike=\"sngStrike\""), "{on}");
        // An unset flag is no attribute: `none` would read back as an explicit `Some(false)`.
        let off = patch_rpr(&on, DECLS, &decorated, &plain).unwrap();
        assert!(!off.contains(" u=") && !off.contains("strike="), "{off}");
        let explicit_off = Style { underline: Some(false), strikethrough: Some(false), ..plain.clone() };
        let explicit = patch_rpr(&on, DECLS, &decorated, &explicit_off).unwrap();
        assert!(explicit.contains("u=\"none\"") && explicit.contains("strike=\"noStrike\""), "{explicit}");
        let generated = generated_rpr(&decorated).unwrap();
        assert!(generated.contains("u=\"sng\"") && generated.contains("strike=\"sngStrike\""), "{generated}");
        let generated_off = generated_rpr(&explicit_off).unwrap();
        assert!(generated_off.contains("u=\"none\"") && generated_off.contains("strike=\"noStrike\""), "{generated_off}");
    }

    #[test]
    fn paragraphs_pair_by_their_text_at_both_ends_and_by_position_in_between() {
        let style = style("Arial");
        let paras = |texts: &[&str]| -> Vec<Para> { texts.iter().map(|t| target(t, &style)).collect() };
        // Inserted at the top: the old paragraphs pair with themselves, the new one with none.
        assert_eq!(match_paragraphs(&paras(&["A", "B"]), &paras(&["N", "A", "B"])), vec![None, Some(0), Some(1)]);
        // The first removed.
        assert_eq!(match_paragraphs(&paras(&["A", "B", "C"]), &paras(&["B", "C"])), vec![Some(1), Some(2)]);
        // Inserted in the middle.
        assert_eq!(match_paragraphs(&paras(&["A", "B"]), &paras(&["A", "N", "B"])), vec![Some(0), None, Some(1)]);
        // Split: the changed paragraphs in between pair by position.
        assert_eq!(match_paragraphs(&paras(&["AB", "C"]), &paras(&["A", "B", "C"])), vec![Some(0), None, Some(1)]);
        // Units keep their prefix and suffix pairing, with the middle unpaired.
        let units = |text: &str| target(text, &style).units;
        assert_eq!(match_units(&units("abc"), &units("aXc")), vec![Some(0), None, Some(2)]);
    }

    #[test]
    fn a_paragraph_without_paragraph_properties_gets_none_when_they_do_not_change() {
        let style = style("Arial");
        let (xml, src, spans) = source(&[("Hello", PLAIN_RPR)], &style);
        let out = paragraph_xml(xml.as_bytes(), DECLS, Some((&src, &spans)), &target("Hello!", &style)).unwrap();
        assert!(!out.contains("<a:pPr"), "an inherited paragraph format must not be written: {out}");
    }

    #[test]
    fn a_split_tail_keeps_the_run_properties_of_its_original_runs() {
        let style = style("Arial");
        let (xml, para, para_spans) = source(&[("Big ", PLAIN_RPR), ("red", LINK_RPR)], &style);
        let spans = ShapeSpans {
            ph: None,
            element: 0..xml.len(),
            xfrm: None,
            off: None,
            ext: None,
            sp_pr: None,
            fill: None,
            ln: None,
            effect_list: None,
            tx_body: Some(0..xml.len()),
            paragraphs: vec![para_spans],
        };
        let source_rich = RichText { paragraphs: vec![para] };
        let target_rich = RichText { paragraphs: vec![target("Big ", &style), target("red", &style)] };
        let splices = text_body_splices(xml.as_bytes(), DECLS, &spans, &source_rich, &target_rich).unwrap();
        let out = String::from_utf8(pxml::apply(xml.as_bytes(), splices).unwrap()).unwrap();
        // The tail is the original run with its hyperlink, and nothing the model interprets is added to it.
        assert!(out.contains(&format!("{LINK_RPR}<a:t>red</a:t>")), "{out}");
        assert!(out.contains(&format!("{PLAIN_RPR}<a:t>Big </a:t>")), "{out}");
        assert!(!out.contains("srgbClr"), "{out}");
    }

    #[test]
    fn a_new_notes_page_has_a_slide_number_placeholder_as_powerpoint_writes_it() {
        let notes = String::from_utf8(new_notes_xml("Speaker note").unwrap()).unwrap();
        assert!(notes.contains(r#"<p:ph type="sldNum" sz="quarter" idx="5"/>"#), "{notes}");
        assert!(notes.contains(r#"type="slidenum""#), "{notes}");
        // The notes master carries the same placeholder, so the page inherits its position.
        let master = String::from_utf8(notes_master_xml()).unwrap();
        assert!(master.contains(r#"<p:ph type="sldNum" sz="quarter" idx="5"/>"#), "{master}");
        assert!(notes.find(r#"type="body""#).unwrap() < notes.find(r#"type="sldNum""#).unwrap(), "{notes}");
    }

    #[test]
    fn a_paragraph_inserted_at_the_top_leaves_the_source_paragraphs_with_their_own_bytes() {
        let style = style("Arial");
        let (first_xml, first, first_spans) = source(&[("One", LINK_RPR)], &style);
        let (second_xml, second, mut second_spans) = source(&[("Two", PLAIN_RPR)], &style);
        // The second paragraph follows the first in the text body.
        let shift = |range: &mut Range<usize>| *range = range.start + first_xml.len()..range.end + first_xml.len();
        shift(&mut second_spans.element);
        for unit in &mut second_spans.units {
            shift(&mut unit.element);
            if let Some(rpr) = unit.rpr.as_mut() {
                shift(rpr);
            }
        }
        let xml = format!("{first_xml}{second_xml}");
        let spans = ShapeSpans {
            ph: None,
            element: 0..xml.len(),
            xfrm: None,
            off: None,
            ext: None,
            sp_pr: None,
            fill: None,
            ln: None,
            effect_list: None,
            tx_body: Some(0..xml.len()),
            paragraphs: vec![first_spans, second_spans],
        };
        let source_rich = RichText { paragraphs: vec![first.clone(), second.clone()] };
        let target_rich = RichText { paragraphs: vec![target("New", &style), first, second] };
        let splices = text_body_splices(xml.as_bytes(), DECLS, &spans, &source_rich, &target_rich).unwrap();
        let out = String::from_utf8(pxml::apply(xml.as_bytes(), splices).unwrap()).unwrap();
        assert!(out.ends_with(&xml), "the source paragraphs keep their bytes: {out}");
        assert_eq!(out.matches("hlinkClick").count(), 1, "the hyperlink of \"One\" is not carried onto the new paragraph: {out}");
    }

    #[test]
    fn relationship_ids_are_read_from_attributes_in_the_relationships_namespace_whatever_the_prefix_or_quotes() {
        let xml = format!(
            "<p:sld xmlns:p=\"{NS_P}\" xmlns:a=\"{NS_A}\" xmlns:rel=\"{NS_R}\" xmlns:x=\"urn:other\"><a:blip rel:embed='rId2'/><a:hlinkClick rel:id=\"rId3\"/><a:video x:id=\"rId9\" link=\"rId8\"/></p:sld>"
        );
        let found = referenced_ids(xml.as_bytes()).unwrap();
        assert_eq!(found, ["rId2", "rId3"].into_iter().map(String::from).collect::<BTreeSet<_>>());
    }

    #[test]
    fn a_dash_is_inserted_into_an_empty_outline_as_an_explicit_element() {
        let xml = format!("<root{DECLS}><a:ln w=\"9525\"/></root>");
        let ln = xml.find("<a:ln").unwrap()..xml.find("/>").unwrap() + 2;
        let parsed = Parsed::new(xml.as_bytes()).unwrap();
        let splices = dash_splices(&parsed, &ln, Some(StrokeDash::Dashed)).unwrap();
        let splices = open_empty_line(xml.as_bytes(), &ln, splices).unwrap();
        let out = String::from_utf8(pxml::apply(xml.as_bytes(), splices).unwrap()).unwrap();
        assert!(out.contains("<a:ln w=\"9525\"><a:prstDash val=\"dash\"/></a:ln>"), "{out}");
    }

    #[test]
    fn an_unset_dash_removes_the_dash_element_so_the_outline_reads_back_without_one() {
        let xml = format!("<root{DECLS}><a:ln w=\"9525\"><a:prstDash val=\"dash\"/></a:ln></root>");
        let ln = xml.find("<a:ln").unwrap()..xml.find("</a:ln>").unwrap() + "</a:ln>".len();
        let parsed = Parsed::new(xml.as_bytes()).unwrap();
        let splices = dash_splices(&parsed, &ln, None).unwrap();
        let out = String::from_utf8(pxml::apply(xml.as_bytes(), splices).unwrap()).unwrap();
        assert!(out.contains("<a:ln w=\"9525\"></a:ln>") && !out.contains("prstDash"), "{out}");
    }
}

#[cfg(test)]
mod stacking_tests {
    use super::*;

    fn slide(shapes: &str) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<p:sld xmlns:a=\"{NS_A}\" xmlns:r=\"{NS_R}\" xmlns:p=\"{NS_P}\"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{shapes}</p:spTree></p:cSld></p:sld>"
        )
    }

    fn box_xml(id: u32) -> String {
        format!("<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"s{id}\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/></p:sp>")
    }

    /// The shape ids of `spTree`, in document order.
    fn ids(xml: &[u8]) -> Vec<u32> {
        let doc = Document::parse(std::str::from_utf8(xml).unwrap()).unwrap();
        let tree = doc.descendants().find(|n| n.has_tag_name((NS_P, "spTree"))).unwrap();
        tree.children().filter_map(shape_id).collect()
    }

    #[test]
    fn shapes_take_the_node_order_and_unmodelled_elements_keep_their_slots() {
        let graphic = "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"9\" name=\"g\"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr><p:xfrm/></p:graphicFrame>";
        let xml = slide(&[box_xml(2), graphic.to_owned(), box_xml(3), box_xml(4)].concat());
        assert_eq!(ids(&reorder_shapes(xml.as_bytes(), &[2, 3, 4]).unwrap()), [2, 9, 3, 4]);
        assert_eq!(ids(&reorder_shapes(xml.as_bytes(), &[4, 2, 3]).unwrap()), [4, 9, 2, 3]);
        assert_eq!(ids(&reorder_shapes(xml.as_bytes(), &[3, 4, 2]).unwrap()), [3, 9, 4, 2]);
    }

    #[test]
    fn turn_attributes_are_written_on_the_xfrm_and_removed_at_zero() {
        let xml = "<a:xfrm xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><a:off x=\"1\" y=\"2\"/></a:xfrm>";
        let written = pxml::apply_checked(xml.as_bytes(), turn_splices(xml.as_bytes(), &(0..xml.len()), 5_400_000, true, false).unwrap()).unwrap();
        let text = String::from_utf8(written).unwrap();
        assert!(text.contains(" rot=\"5400000\"") && text.contains(" flipH=\"1\""), "{text}");
        assert!(!text.contains("flipV"), "{text}");
        let back = pxml::apply_checked(text.as_bytes(), turn_splices(text.as_bytes(), &(0..text.len()), 0, false, false).unwrap()).unwrap();
        assert_eq!(String::from_utf8(back).unwrap(), xml);
    }
}
