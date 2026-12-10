//! `word/document.xml` to the shared flow model, with native records for every node.
//!
//! Classification is conservative. A run is editable only when it holds plain text, tabs, and line
//! breaks. Anything else becomes a protected inline atom whose XML bytes are kept, and a block the
//! engine cannot model becomes an opaque block. Nothing is dropped silently.

use std::collections::{BTreeMap, BTreeSet};

use designllm_contracts::{
    new_id, sha256, AssetRef, CellPadding, Columns, Diagnostic, DltError, DltResult, FlowBlock, FlowDocument, Id, NodeKind, PageSetup, Paragraph,
    ParagraphFormat, ParagraphList, Rect, Section, SectionBreak, Size, Style, Table, TableCell, TextRun,
};
use designllm_contracts::page_losses::{PAGE_BACKGROUND_NOT_RENDERED, PAGE_BORDER_NOT_RENDERED};
use roxmltree::Node;
use serde_json::Value;

use designllm_package::xml::direct_text;

use crate::diag;
use crate::header_footer::field_token;
use crate::model::{self, LevelIndents, ListRef, Rec, Records};
use crate::numbering::{marker_of, Numbering};
use crate::props::{ParaProps, RunProps};
use crate::styles::StyleTable;
use crate::tree::{self, elements, is_ns, is_w, qkey, w_attr, w_text, Tree, NS_A, NS_M, NS_MC, NS_PIC, NS_R, NS_WP};
use crate::units;

/// Object-replacement character: the one-grapheme placeholder for an inline object.
pub const OBJECT_CHAR: &str = "\u{FFFC}";

/// A protected child of a paragraph (or a protected opaque block) with its byte hash in the original part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AtomRec {
    pub qname: String,
    pub occ: u32,
    pub sha: String,
}

/// VML, the legacy drawing markup of `w:pict`.
const NS_V: &str = "urn:schemas-microsoft-com:vml";

/// A section break found in a paragraph's `w:pPr` (or the body-level `w:sectPr`).
pub struct SectBreak {
    pub setup: PageSetup,
    pub path: Vec<usize>,
    pub has_page_borders: bool,
}

/// Result of parsing one document part.
pub struct Parsed {
    pub document: FlowDocument,
    pub records: Records,
    /// Owner block or paragraph id to its protected children.
    pub atoms: BTreeMap<Id, Vec<AtomRec>>,
    /// Deep canonical form of every block at its original path (the writer's change check).
    pub canon_by_path: BTreeMap<Vec<usize>, Value>,
    /// Canonical form of every section setup at its `sectPr` path.
    pub section_by_path: BTreeMap<Vec<usize>, Value>,
    pub diagnostics: Vec<Diagnostic>,
    /// Image payloads referenced by block pictures, keyed by SHA-256 hex, with their MIME type.
    pub image_bytes: BTreeMap<String, (String, Vec<u8>)>,
    /// Block pictures of the original part, keyed by their original path.
    pub pictures: BTreeMap<Vec<usize>, OriginalPicture>,
}

/// A block picture of the original package: its payload, the relationship its `a:blip` uses, and the part.
#[derive(Clone, Debug)]
pub struct OriginalPicture {
    pub sha: String,
    pub rel_id: String,
    pub part: String,
    /// Original block-picture description; absent and empty are equivalent to an empty model alt string.
    pub descr: Option<String>,
    /// Set when giving the picture new bytes would silently keep a setting the model does not represent.
    pub replace_problem: Option<String>,
}

/// Parses `document_bytes`.
///
/// The numbering part among the parts the document part relates (`rels`, ids to part names): the one named
/// `numbering.xml`, in whatever folder; `word/numbering.xml` when there is none.
fn numbering_part(rels: &BTreeMap<String, String>) -> &str {
    rels.values().find(|part| part.rsplit('/').next() == Some("numbering.xml")).map_or("word/numbering.xml", String::as_str)
}

/// `rels` maps relationship ids of the document part to package part names. `read_part` returns the
/// payload of a package part, or `None` when it is missing.
pub fn parse_document(
    document_bytes: &[u8],
    styles: &StyleTable,
    rels: &BTreeMap<String, String>,
    read_part: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> DltResult<Parsed> {
    let tree = Tree::parse(document_bytes)?;
    let root = tree.root();
    if !is_w(root, "document") {
        return Err(tree::malformed("word/document.xml root is not w:document"));
    }
    let (body_index, body) = elements(root)
        .into_iter()
        .enumerate()
        .find(|(_, n)| is_w(*n, "body"))
        .ok_or_else(|| tree::malformed("w:body is missing"))?;
    // A numbering part that cannot be read leaves its lists out (the file keeps them), and the document says so.
    let (numbering, numbering_diagnostic) = match Numbering::parse(read_part(numbering_part(rels)).as_deref()) {
        Ok(numbering) => (numbering, None),
        Err(error) => (
            Numbering::default(),
            Some(diag::info(
                diag::NUMBERING_MALFORMED,
                format!("{} cannot be read, its lists are not shown: {}", numbering_part(rels), error.message),
                None,
            )),
        ),
    };
    let mut parser = Parser {
        styles,
        rels,
        read_part,
        records: Records::new(),
        atoms: BTreeMap::new(),
        footnote_refs: 0,
        endnote_refs: 0,
        current_note: None,
        note_numbers: BTreeMap::new(),
        table_depth: 0,
        canon_by_path: BTreeMap::new(),
        section_by_path: BTreeMap::new(),
        diagnostics: Vec::new(),
        image_bytes: BTreeMap::new(),
        pictures: BTreeMap::new(),
        part_mode: false,
        part_left: BTreeMap::new(),
        numbering: &numbering,
    };
    if let Some(found) = numbering_diagnostic {
        parser.diagnostics.push(found);
    }
    if elements(root).into_iter().any(|n| is_w(n, "background") && paints_background(n)) {
        parser.diagnostics.push(diag::info(
            PAGE_BACKGROUND_NOT_RENDERED,
            "the page background (w:background) is preserved in the package and not drawn in the preview",
            None,
        ));
    }
    let sections = parser.parse_body(&tree, body, vec![body_index])?;
    let style_map: BTreeMap<String, Style> = styles.styles.keys().map(|id| (id.clone(), styles.model_style(id))).collect();
    let mut document = FlowDocument { sections, styles: style_map };
    // Provisional pitch of an automatic multiple (percent of the font size); `pitch` sets it from the natural line height
    // when the document is opened or laid out.
    designllm_flow::tree::for_each_paragraph_mut(&mut document, designllm_flow::line_spacing::refresh_pitch);
    Ok(Parsed {
        document,
        records: parser.records,
        atoms: parser.atoms,
        canon_by_path: parser.canon_by_path,
        section_by_path: parser.section_by_path,
        diagnostics: parser.diagnostics,
        image_bytes: parser.image_bytes,
        pictures: parser.pictures,
    })
}

/// The blocks of a header or footer part (`w:hdr` or `w:ftr`) for the layout in [`crate::header_footer`].
pub struct PartBlocks {
    pub blocks: Vec<FlowBlock>,
    /// Left indent (EMU) of each paragraph that has one, by its id; the flow layout takes it as side data.
    pub left_indents: BTreeMap<Id, i64>,
    /// False when a block or a diagnostic shows content the preview does not draw in full.
    pub drawable: bool,
}

/// Parses a header or footer part. `rels` maps the relationship ids of the document part, as for [`parse_document`].
pub fn parse_part(
    part_bytes: &[u8],
    styles: &StyleTable,
    rels: &BTreeMap<String, String>,
    read_part: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> DltResult<PartBlocks> {
    let tree = Tree::parse(part_bytes)?;
    // A header or footer part has no numbering part of its own: its lists take the document's numbering as it is read
    // with the document (the lists of a header are kept in the file and not drawn with a marker).
    let numbering = Numbering::parse(read_part(numbering_part(rels)).as_deref()).unwrap_or_default();
    let mut parser = Parser {
        styles,
        rels,
        read_part,
        records: Records::new(),
        atoms: BTreeMap::new(),
        footnote_refs: 0,
        endnote_refs: 0,
        current_note: None,
        note_numbers: BTreeMap::new(),
        table_depth: 0,
        canon_by_path: BTreeMap::new(),
        section_by_path: BTreeMap::new(),
        diagnostics: Vec::new(),
        image_bytes: BTreeMap::new(),
        pictures: BTreeMap::new(),
        part_mode: true,
        part_left: BTreeMap::new(),
        numbering: &numbering,
    };
    let mut blocks = Vec::new();
    let mut drawable = true;
    for child in elements(tree.root()) {
        if is_w(child, "p") {
            let (block, _) = parser.parse_paragraph(&tree, child, Vec::new())?;
            blocks.push(block);
        } else if is_w(child, "tbl") {
            blocks.push(parser.parse_table(&tree, child, Vec::new())?);
        } else {
            drawable = false;
            blocks.push(parser.opaque_block(&tree, child, Vec::new()));
        }
    }
    Ok(PartBlocks { blocks, left_indents: parser.part_left, drawable: drawable && parser.diagnostics.is_empty() })
}

/// One note of a footnotes or endnotes part: its key (`f<id>` for a footnote, `e<id>` for an endnote) and its blocks.
pub(crate) struct NoteBody {
    pub(crate) key: String,
    pub(crate) blocks: Vec<FlowBlock>,
}

/// Parses the notes of a footnotes or endnotes part. `numbers` maps a note key to the number its mark shows (the number of its
/// reference in the body). Word's separator notes are left out.
pub(crate) fn parse_note_part(
    part_bytes: &[u8],
    styles: &StyleTable,
    rels: &BTreeMap<String, String>,
    read_part: &dyn Fn(&str) -> Option<Vec<u8>>,
    numbers: &BTreeMap<String, String>,
) -> DltResult<Vec<NoteBody>> {
    let tree = Tree::parse(part_bytes)?;
    let numbering = Numbering::parse(read_part(numbering_part(rels)).as_deref()).unwrap_or_default();
    let mut parser = Parser {
        styles,
        rels,
        read_part,
        records: Records::new(),
        atoms: BTreeMap::new(),
        footnote_refs: 0,
        endnote_refs: 0,
        table_depth: 0,
        canon_by_path: BTreeMap::new(),
        section_by_path: BTreeMap::new(),
        diagnostics: Vec::new(),
        image_bytes: BTreeMap::new(),
        pictures: BTreeMap::new(),
        part_mode: true,
        part_left: BTreeMap::new(),
        numbering: &numbering,
        current_note: None,
        note_numbers: numbers.clone(),
    };
    let mut notes = Vec::new();
    for note in elements(tree.root()) {
        let prefix = if is_w(note, "footnote") {
            "f"
        } else if is_w(note, "endnote") {
            "e"
        } else {
            continue;
        };
        if matches!(w_attr(note, "type"), Some("separator" | "continuationSeparator" | "continuationNotice")) {
            continue;
        }
        let Some(id) = w_attr(note, "id") else { continue };
        let key = format!("{prefix}{id}");
        parser.current_note = Some(key.clone());
        let mut blocks = Vec::new();
        for child in elements(note) {
            if is_w(child, "p") {
                let (block, _) = parser.parse_paragraph(&tree, child, Vec::new())?;
                blocks.push(block);
            } else if is_w(child, "tbl") {
                blocks.push(parser.parse_table(&tree, child, Vec::new())?);
            }
        }
        notes.push(NoteBody { key, blocks });
    }
    Ok(notes)
}

/// What a field result run shows in a header or footer part: the field's placeholder, or nothing for a later run of
/// the same result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FieldMark {
    Show(&'static str),
    Hide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FldChar {
    Begin,
    Separate,
    End,
}

fn fld_char_kind(run: Node<'_, '_>) -> Option<FldChar> {
    let kind = elements(run).into_iter().find(|c| is_w(*c, "fldChar")).and_then(|c| w_attr(c, "fldCharType"))?;
    match kind {
        "begin" => Some(FldChar::Begin),
        "separate" => Some(FldChar::Separate),
        "end" => Some(FldChar::End),
        _ => None,
    }
}

/// The instruction text of a run (its `w:instrText` elements).
fn instr_text(run: Node<'_, '_>) -> String {
    elements(run).into_iter().filter(|c| is_w(*c, "instrText")).map(|c| c.text().unwrap_or_default().to_string()).collect()
}

/// Marks the result runs of complex `PAGE`, `NUMPAGES` and `SECTIONPAGES` fields among a paragraph's children (by child
/// index): the first result run with text shows the placeholder and the later ones are hidden. Other fields keep their
/// cached result.
fn field_marks(kids: &[Node<'_, '_>]) -> BTreeMap<usize, FieldMark> {
    let mut marks = BTreeMap::new();
    let mut instruction: Option<String> = None;
    let mut result: Option<(&'static str, bool)> = None;
    for (index, child) in kids.iter().enumerate() {
        if !is_w(*child, "r") {
            continue;
        }
        match fld_char_kind(*child) {
            Some(FldChar::Begin) => {
                instruction = Some(String::new());
                result = None;
                continue;
            }
            Some(FldChar::Separate) => {
                result = instruction.take().and_then(|text| field_token(&text)).map(|token| (token, false));
                continue;
            }
            Some(FldChar::End) => {
                instruction = None;
                result = None;
                continue;
            }
            None => {}
        }
        if let Some(text) = instruction.as_mut() {
            text.push_str(&instr_text(*child));
        } else if let Some((token, shown)) = result.as_mut() {
            if elements(*child).into_iter().any(|c| is_w(c, "t")) {
                let mark = if *shown { FieldMark::Hide } else { FieldMark::Show(*token) };
                marks.insert(index, mark);
                *shown = true;
            }
        }
    }
    marks
}

struct Parser<'a> {
    styles: &'a StyleTable,
    rels: &'a BTreeMap<String, String>,
    read_part: &'a dyn Fn(&str) -> Option<Vec<u8>>,
    records: Records,
    atoms: BTreeMap<Id, Vec<AtomRec>>,
    canon_by_path: BTreeMap<Vec<usize>, Value>,
    section_by_path: BTreeMap<Vec<usize>, Value>,
    diagnostics: Vec<Diagnostic>,
    image_bytes: BTreeMap<String, (String, Vec<u8>)>,
    pictures: BTreeMap<Vec<usize>, OriginalPicture>,
    /// Set by `parse_part`: field results show their page value, and paragraphs keep their left indent.
    part_mode: bool,
    part_left: BTreeMap<Id, i64>,
    /// The lists of the document (`word/numbering.xml`); none for a header or footer part.
    numbering: &'a Numbering,
    /// Footnote references read so far, in document order: each one shows its number (Word numbers them in order).
    footnote_refs: u32,
    /// Endnote references read so far, in document order: each one shows its lower-case Roman numeral.
    endnote_refs: u32,
    /// The note being read (`f<id>` or `e<id>`, see [`parse_note_part`]): the mark that opens it shows its number.
    current_note: Option<String>,
    /// The number each note shows, by note key: the number of its reference in the body.
    note_numbers: BTreeMap<String, String>,
    /// Current nested table recursion depth (capped to prevent stack overflow on crafted DOCX).
    table_depth: u8,
}

/// Page setup from a `w:sectPr`. Missing values take the contract defaults (A4, 20 mm margins).
fn setup_from(sect: Node<'_, '_>) -> PageSetup {
    let mut setup = PageSetup::default();
    for child in elements(sect) {
        if is_w(child, "pgSz") {
            let w = w_attr(child, "w").and_then(units::parse_int);
            let h = w_attr(child, "h").and_then(units::parse_int);
            if let (Some(w), Some(h)) = (w, h) {
                if let (Ok(w), Ok(h)) = (units::twips_to_emu(w), units::twips_to_emu(h)) {
                    setup.size = Size { width: w, height: h };
                }
            }
        } else if is_w(child, "pgMar") {
            let get = |name: &str| w_attr(child, name).and_then(units::parse_int).and_then(|t| units::twips_to_emu(t).ok());
            if let Some(v) = get("left") {
                setup.margin_left = v;
            }
            if let Some(v) = get("top") {
                setup.margin_top = v;
            }
            if let Some(v) = get("right") {
                setup.margin_right = v;
            }
            if let Some(v) = get("bottom") {
                setup.margin_bottom = v;
            }
        } else if is_w(child, "type") {
            setup.section_break = match w_attr(child, "val") {
                Some("continuous") => SectionBreak::Continuous,
                Some("evenPage") => SectionBreak::EvenPage,
                Some("oddPage") => SectionBreak::OddPage,
                _ => SectionBreak::NextPage,
            };
        } else if is_w(child, "cols") {
            setup.columns = columns_from(child);
        }
    }
    setup
}

/// The text columns of a `w:cols` element. Word's defaults: one column; 720 twips between columns when `w:space` is absent;
/// equal widths unless `w:equalWidth` is off and a `w:col` gives each width.
fn columns_from(cols: Node<'_, '_>) -> Columns {
    let emu = |value: Option<&str>| value.and_then(units::parse_int).and_then(|twips| units::twips_to_emu(twips).ok());
    let count = w_attr(cols, "num").and_then(units::parse_int).unwrap_or(1).clamp(1, 13);
    if count == 1 {
        return Columns::default();
    }
    let count = count as u32;
    let on = |value: Option<&str>| matches!(value, Some("1" | "true" | "on"));
    let explicit_children: Vec<Node<'_, '_>> = elements(cols).into_iter().filter(|c| is_w(*c, "col")).collect();
    let equal_width = w_attr(cols, "equalWidth").map_or(true, |value| on(Some(value)));
    let explicit = !equal_width && explicit_children.len() == count as usize;
    let mut widths = Vec::new();
    let mut spacings = Vec::new();
    if explicit {
        for col in &explicit_children {
            widths.push(emu(w_attr(*col, "w")).unwrap_or(0));
            spacings.push(emu(w_attr(*col, "space")).unwrap_or(0));
        }
        spacings.pop();
    }
    Columns {
        count,
        spacing: emu(w_attr(cols, "space")).unwrap_or(720 * 635),
        equal_width: !explicit,
        widths,
        spacings,
        separator: on(w_attr(cols, "sep")),
    }
}

/// Whether the `w:pgBorders` of a `w:sectPr` draws a line on a side of the page (`w:val` other than `none` and `nil`).
fn has_page_borders(sect: Node<'_, '_>) -> bool {
    elements(sect).into_iter().filter(|c| is_w(*c, "pgBorders")).flat_map(elements).any(|side| {
        matches!(side.tag_name().name(), "top" | "left" | "bottom" | "right") && !matches!(w_attr(side, "val"), None | Some("none") | Some("nil"))
    })
}

/// Whether a `w:background` paints the page: a drawing inside it, or a color that is not white. `w:color` is the color
/// Word shows (a theme color is written with it); a theme color alone counts unless it is the light background
/// (`background1`, `light1`), which is white in the default theme.
fn paints_background(background: Node<'_, '_>) -> bool {
    if background.children().any(|c| c.is_element()) {
        return true;
    }
    match (w_attr(background, "color"), w_attr(background, "themeColor")) {
        (Some(color), _) => !color.eq_ignore_ascii_case("auto") && !color.eq_ignore_ascii_case("FFFFFF"),
        (None, Some(theme)) => !matches!(theme, "background1" | "light1"),
        (None, None) => false,
    }
}

/// Whether an object is placed on the page rather than in the line: a DrawingML anchor (`wp:anchor`), or a VML shape with
/// `position:absolute` or `position:relative` in its style (VML places such a shape from its anchor, not in the line).
fn is_floating(node: Node<'_, '_>) -> bool {
    node.descendants().any(|n| {
        let positioned = || {
            n.attribute("style").is_some_and(|style| {
                style.split(';').filter_map(|d| d.split_once(':')).any(|(key, value)| {
                    key.trim().eq_ignore_ascii_case("position") && matches!(value.trim().to_ascii_lowercase().as_str(), "absolute" | "relative")
                })
            })
        };
        is_ns(n, NS_WP, "anchor") || (n.is_element() && n.tag_name().namespace() == Some(NS_V) && positioned())
    })
}

pub(crate) fn mime_for(part: &str) -> &'static str {
    let ext = part.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "emf" => "image/x-emf",
        "wmf" => "image/x-wmf",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

/// What giving a picture new bytes would silently keep: a crop, a tiled or non-stretched fill, a rotation or a
/// flip, or an effect on the blip. `None` when the picture is a plain stretch of its image.
fn replace_problem(inline: Node<'_, '_>) -> Option<String> {
    let fill = inline.descendants().find(|n| is_ns(*n, NS_PIC, "blipFill"))?;
    for child in elements(fill) {
        if is_ns(child, NS_A, "blip") {
            if elements(child).into_iter().any(|effect| !is_ns(effect, NS_A, "extLst")) {
                return Some("the picture has an effect on its image".to_string());
            }
        } else if is_ns(child, NS_A, "srcRect") {
            if ["l", "t", "r", "b"].iter().any(|edge| child.attribute(*edge).is_some_and(|v| v.trim() != "0")) {
                return Some("the picture is cropped".to_string());
            }
        } else if !(is_ns(child, NS_A, "stretch") || is_ns(child, NS_A, "extLst")) {
            return Some(format!("the picture fill is not a plain stretch ({})", qkey(child)));
        }
    }
    let xfrm = inline.descendants().find(|n| is_ns(*n, NS_A, "xfrm"))?;
    if xfrm.attribute("rot").is_some_and(|v| v.trim() != "0") {
        return Some("the picture is rotated".to_string());
    }
    if ["flipH", "flipV"].iter().any(|flip| matches!(xfrm.attribute(*flip), Some("1") | Some("true"))) {
        return Some("the picture is flipped".to_string());
    }
    None
}

/// Plain run: `w:rPr` (first, optional), `w:t` without markup, `w:tab`, `w:cr`, and text-wrapping `w:br`.
fn is_plain_run(run: Node<'_, '_>) -> bool {
    for (index, child) in elements(run).into_iter().enumerate() {
        if is_w(child, "rPr") {
            if index != 0 {
                return false;
            }
        } else if is_w(child, "t") {
            if child.children().any(|c| c.is_element()) {
                return false;
            }
        } else if is_w(child, "tab") || is_w(child, "cr") {
            continue;
        } else if is_w(child, "br") {
            match w_attr(child, "type") {
                None | Some("textWrapping") | Some("page") => {}
                Some(_) => return false,
            }
        } else {
            return false;
        }
    }
    true
}

fn plain_run_text(run: Node<'_, '_>) -> String {
    let mut out = String::new();
    for child in elements(run) {
        if is_w(child, "t") {
            out.push_str(&direct_text(child));
        } else if is_w(child, "tab") {
            out.push('\t');
        } else if is_w(child, "br") && w_attr(child, "type") == Some("page") {
            // A page break is a form feed: the layout breaks the page there, and the writer writes the break again.
            out.push('\u{000C}');
        } else if is_w(child, "br") || is_w(child, "cr") {
            out.push('\n');
        }
    }
    out
}

fn contains_object(node: Node<'_, '_>) -> bool {
    node.descendants().any(|n| {
        is_w(n, "drawing")
            || is_w(n, "pict")
            || is_w(n, "object")
            || is_w(n, "sym")
            || is_w(n, "footnoteReference")
            || is_w(n, "endnoteReference")
            || is_ns(n, NS_M, "oMath")
            || is_ns(n, NS_M, "oMathPara")
    })
}

const NS_WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";

/// Whether the engine draws the picture or the text box of a run: an inline picture or a floating picture (a `pic`
/// graphic with a blip), or a floating `wps` shape or text box. VML (`w:pict`) alone is not drawn.
fn drawn_object(run: Node<'_, '_>) -> bool {
    run.descendants().filter(|n| is_ns(*n, NS_WP, "inline") || is_ns(*n, NS_WP, "anchor")).any(|object| {
        let floating = is_ns(object, NS_WP, "anchor");
        object.descendants().filter(|g| is_ns(*g, NS_A, "graphicData")).any(|graphic| {
            let picture = graphic.attribute("uri") == Some(NS_PIC) && graphic.descendants().any(|b| is_ns(b, NS_A, "blip"));
            let shape = floating && graphic.attribute("uri") == Some(NS_WPS) && graphic.descendants().any(|s| is_ns(s, NS_WPS, "wsp"));
            picture || shape
        })
    })
}

/// The size (EMU) and the asset of the inline picture of a run (a `wp:inline` with a picture) read from the package, for the
/// flow (`flow::InlinePicture`). `None` when the run has no such picture or its image is missing.
pub(crate) fn inline_picture_of(run: Node<'_, '_>, rels: &BTreeMap<String, String>, read_part: &dyn Fn(&str) -> Option<Vec<u8>>) -> Option<(i64, i64, AssetRef)> {
    let inline = run.descendants().find(|n| is_ns(*n, NS_WP, "inline"))?;
    let extent = elements(inline).into_iter().find(|n| is_ns(*n, NS_WP, "extent"))?;
    let cx = extent.attribute("cx").and_then(units::parse_int)?;
    let cy = extent.attribute("cy").and_then(units::parse_int)?;
    if cx <= 0 || cy <= 0 {
        return None;
    }
    let graphic = inline.descendants().find(|n| is_ns(*n, NS_A, "graphicData"))?;
    if graphic.attribute("uri") == Some(crate::chart::NS_CHART) {
        return match crate::chart::frame(graphic, rels, read_part)? {
            crate::chart::Frame::Supported { asset, .. } => Some((cx, cy, asset)),
            crate::chart::Frame::Unsupported => None,
        };
    }
    if graphic.attribute("uri") != Some(NS_PIC) {
        return None;
    }
    let blip = inline.descendants().find(|n| is_ns(*n, NS_A, "blip"))?;
    let part = rels.get(blip.attribute((NS_R, "embed"))?)?.clone();
    let bytes = read_part(&part)?;
    Some((cx, cy, AssetRef { sha256: sha256(&bytes), mime: mime_for(&part).to_string(), bytes: bytes.len() as u64 }))
}

fn placeholder_if_empty(text: String) -> String {
    if text.is_empty() {
        OBJECT_CHAR.to_string()
    } else {
        text
    }
}

/// Lower-case Roman numeral of `n` (1 is "i"): the number of an endnote reference.
fn roman_lower(mut n: u32) -> String {
    const DIGITS: [(u32, &str); 13] = [
        (1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i"),
    ];
    let mut out = String::new();
    for (value, digits) in DIGITS {
        while n >= value {
            out.push_str(digits);
            n -= value;
        }
    }
    out
}

/// Display text of a protected atom, and the informational diagnostic it carries (code, message).
fn atom_display(child: Node<'_, '_>) -> (String, Option<(&'static str, String)>) {
    let key = qkey(child);
    let text = w_text(child);
    match key.as_str() {
        "w:r" => {
            // A page break run is a protected atom: the model keeps it, and the layout breaks the page where it stands (see `page_break`).
            if crate::page_break::is_break_run(child) {
                return (placeholder_if_empty(text), None);
            }
            if child.descendants().any(|n| is_w(n, "drawing") || is_w(n, "pict") || is_w(n, "object")) {
                let diagnostic = if is_floating(child) {
                    (diag::FLOATING_OBJECT_NOT_RENDERED, "floating picture kept in the package and not drawn".to_string())
                } else {
                    (diag::INLINE_IMAGE_PLACEHOLDER, "inline picture inside a text paragraph is drawn as a placeholder".to_string())
                };
                // The run's own text only: the text of a text box sits under its drawing and is not part of the line.
                let own: String = elements(child).into_iter().filter(|c| is_w(*c, "t")).map(|t| direct_text(t)).collect();
                return (placeholder_if_empty(own), Some(diagnostic));
            }
            if contains_object(child) {
                let diagnostic = (diag::PROTECTED_INLINE, "object kept as protected inline content".to_string());
                return (placeholder_if_empty(text), Some(diagnostic));
            }
            (text, None)
        }
        "w:ins" | "w:moveTo" => (
            text,
            Some((diag::TRACKED_CHANGE, "inserted text is kept as protected inline content".to_string())),
        ),
        "w:del" | "w:moveFrom" => (
            String::new(),
            Some((diag::TRACKED_CHANGE, "deleted text is preserved and hidden in the accepted view".to_string())),
        ),
        "w:bookmarkStart" | "w:bookmarkEnd" | "w:commentRangeStart" | "w:commentRangeEnd" | "w:proofErr" | "w:permStart"
        | "w:permEnd" => (String::new(), None),
        "mc:AlternateContent" => {
            let choice = elements(child)
                .into_iter()
                .filter(|n| is_ns(*n, NS_MC, "Choice"))
                .map(w_text)
                .find(|t| !t.is_empty());
            let fallback = elements(child)
                .into_iter()
                .filter(|n| is_ns(*n, NS_MC, "Fallback"))
                .map(w_text)
                .find(|t| !t.is_empty());
            // A floating object's text is its text box content: the box draws it, the line shows the placeholder only.
            let display = if is_floating(child) { OBJECT_CHAR.to_string() } else { placeholder_if_empty(choice.or(fallback).unwrap_or_default()) };
            if is_floating(child) {
                let message = "floating object in mc:AlternateContent kept in the package and not drawn".to_string();
                return (display, Some((diag::FLOATING_OBJECT_NOT_RENDERED, message)));
            }
            (display, Some((diag::PROTECTED_INLINE, "mc:AlternateContent is kept as protected inline content".to_string())))
        }
        "m:oMath" | "m:oMathPara" => {
            let math: String = child.descendants().filter(|n| is_ns(*n, NS_M, "t")).filter_map(|n| n.text()).collect();
            (
                placeholder_if_empty(math),
                Some((diag::PROTECTED_INLINE, "equation is kept as protected inline content".to_string())),
            )
        }
        _ => (text, Some((diag::PROTECTED_INLINE, format!("{key} is kept as protected inline content")))),
    }
}

/// Vertical-merge state of a cell in the original table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VMerge {
    None,
    Restart,
    Continue,
}

/// Cell layout computed before any content is parsed.
struct CellShape<'n, 'i> {
    node: Node<'n, 'i>,
    /// Child index of the cell inside its row.
    child_index: usize,
    start: usize,
    span: usize,
    vmerge: VMerge,
}

struct TableShape<'n, 'i> {
    grid: Vec<i64>,
    /// Per row: the row child index and its cells.
    rows: Vec<(usize, Vec<CellShape<'n, 'i>>)>,
    style: Style,
    /// The table's default cell margins (`w:tblPr/w:tblCellMar`).
    margins: CellMargins,
}

impl<'a> Parser<'a> {
    fn parse_body(&mut self, t: &Tree<'_>, body: Node<'_, '_>, body_path: Vec<usize>) -> DltResult<Vec<Section>> {
        let children = elements(body);
        let count = children.len();
        let mut sections = Vec::new();
        let mut blocks: Vec<FlowBlock> = Vec::new();
        let mut closed_by_body_sect = false;
        for (index, child) in children.into_iter().enumerate() {
            let mut path = body_path.clone();
            path.push(index);
            if is_w(child, "sectPr") {
                if index + 1 != count {
                    return Err(DltError::unsupported("a body-level w:sectPr must be the last body element"));
                }
                let setup = setup_from(child);
                let has_borders = has_page_borders(child);
                let section = self.make_section(setup, std::mem::take(&mut blocks), Some(path), has_borders);
                sections.push(section);
                closed_by_body_sect = true;
                continue;
            }
            if is_w(child, "p") {
                let (block, section_break) = self.parse_paragraph(t, child, path)?;
                blocks.push(block);
                if let Some(SectBreak { setup, path, has_page_borders }) = section_break {
                    let section = self.make_section(setup, std::mem::take(&mut blocks), Some(path), has_page_borders);
                    sections.push(section);
                }
            } else if is_w(child, "tbl") {
                blocks.push(self.parse_table(t, child, path)?);
            } else {
                let block = self.opaque_block(t, child, path);
                // A body-level mc:AlternateContent with an anchored drawing is a floating object: Word places it from
                // its anchor, not where the opaque block's placeholder is drawn.
                if let (true, FlowBlock::Opaque { id, .. }) = (is_ns(child, NS_MC, "AlternateContent") && is_floating(child), &block) {
                    let message = "floating object in a body-level mc:AlternateContent kept in the package and not drawn";
                    self.diagnostics.push(diag::info(diag::FLOATING_OBJECT_NOT_RENDERED, message, Some(id)));
                }
                blocks.push(block);
            }
        }
        if !closed_by_body_sect {
            let section = self.make_section(PageSetup::default(), blocks, None, false);
            sections.push(section);
        }
        Ok(sections)
    }

    fn make_section(&mut self, setup: PageSetup, blocks: Vec<FlowBlock>, sect_path: Option<Vec<usize>>, has_borders: bool) -> Section {
        let id = new_id();
        let section = Section { id: id.clone(), setup, blocks };
        self.records.insert(id.clone(), Rec::Section { sect: sect_path.clone() });
        if let Some(path) = sect_path {
            self.section_by_path.insert(path, model::canon_section(&section));
        }
        if has_borders {
            self.diagnostics.push(diag::info(
                PAGE_BORDER_NOT_RENDERED,
                "page borders (w:pgBorders) are preserved in the package and not drawn in the preview",
                Some(&id),
            ));
        }
        section
    }

    /// Parses a paragraph. Returns the block and the section break when the paragraph carries a `w:sectPr`.
    fn parse_paragraph(&mut self, t: &Tree<'_>, p: Node<'_, '_>, path: Vec<usize>) -> DltResult<(FlowBlock, Option<SectBreak>)> {
        let kids = elements(p);
        let ppr_index = kids.iter().position(|n| is_w(*n, "pPr"));
        let ppr = ppr_index.map(|i| kids[i]);
        let mut section_break = None;
        if let (Some(ppr_node), Some(ppr_pos)) = (ppr, ppr_index) {
            let sect = elements(ppr_node).into_iter().enumerate().find(|(_, n)| is_w(*n, "sectPr"));
            if let Some((sect_index, sect_node)) = sect {
                let mut sect_path = path.clone();
                sect_path.push(ppr_pos);
                sect_path.push(sect_index);
                section_break = Some(SectBreak {
                    setup: setup_from(sect_node),
                    path: sect_path,
                    has_page_borders: has_page_borders(sect_node),
                });
            }
        }
        let pstyle = ppr
            .and_then(|n| elements(n).into_iter().find(|c| is_w(*c, "pStyle")))
            .and_then(|c| w_attr(c, "val"))
            .map(str::to_string);
        if section_break.is_none() && !self.part_mode {
            if let Some(block) = self.try_image_paragraph(p, &path, ppr) {
                return Ok((block, None));
            }
        }

        let para_id = new_id();
        let direct_pp = ParaProps::parse(ppr);
        let mut format: ParagraphFormat = self.styles.para_format(pstyle.as_deref(), &direct_pp);
        // A list membership is a numbering reference above 0 (0 is no list). The list level gives the indents the
        // paragraph does not set itself, and the style chain gives the rest (`para_indents`).
        let list = direct_pp
            .num
            .filter(|(num_id, _)| *num_id > 0)
            .and_then(|(num_id, ilvl)| self.numbering.level(num_id, ilvl).map(|level| (num_id, ilvl, level)));
        let level_indents = list.as_ref().map(|(_, _, level)| LevelIndents { left: level.left, right: level.right, indent: level.indent });
        let ind = self.styles.para_indents(pstyle.as_deref(), &direct_pp, level_indents.as_ref());
        format.left_indent = ind.left;
        format.right_indent = ind.right;
        format.indent = ind.indent;
        if let Some((_, ilvl, level)) = &list {
            let kind = level.fmt.kind();
            format.list = Some(ParagraphList { marker: marker_of(&kind, *ilvl, &level.text), kind, level: *ilvl });
        }
        if self.part_mode {
            let left = direct_pp
                .left
                .or(level_indents.as_ref().and_then(|l| l.left))
                .or_else(|| self.styles.para_left(pstyle.as_deref(), &ParaProps::default()));
            if let Some(left) = left {
                self.part_left.insert(para_id.clone(), left);
            }
        }
        let mut runs: Vec<TextRun> = Vec::new();
        let mut atoms: Vec<AtomRec> = Vec::new();
        // How many atoms of each element name the paragraph has so far (the occurrence of the next one).
        let mut atom_counts: BTreeMap<String, u32> = BTreeMap::new();
        // Zero-width markers are not model runs (flow counts every protected run as one grapheme).
        // They are written back at their original place, before the next run or after the last one.
        let mut pending_lead: Vec<usize> = Vec::new();
        let marks = if self.part_mode { field_marks(&kids) } else { BTreeMap::new() };
        for (index, child) in kids.iter().enumerate() {
            if is_w(*child, "pPr") {
                continue;
            }
            let mark = marks.get(&index).copied();
            if mark == Some(FieldMark::Hide) {
                continue;
            }
            if self.part_mode && is_w(*child, "fldSimple") {
                if let Some(token) = w_attr(*child, "instr").and_then(field_token) {
                    let run_id = new_id();
                    let rpr = elements(*child).into_iter().find(|n| is_w(*n, "r")).and_then(|r| elements(r).into_iter().find(|c| is_w(*c, "rPr")));
                    let direct = RunProps::parse(rpr, &self.styles.theme);
                    let style = self.styles.run_style(pstyle.as_deref(), None, &direct);
                    runs.push(TextRun { style, ..TextRun::new(run_id, token.to_string()) });
                    continue;
                }
            }
            let key = qkey(*child);
            if is_w(*child, "r") && is_plain_run(*child) {
                let run_id = new_id();
                let rpr = elements(*child).into_iter().find(|n| is_w(*n, "rPr"));
                let direct = RunProps::parse(rpr, &self.styles.theme);
                let rstyle = rpr
                    .and_then(|r| elements(r).into_iter().find(|c| is_w(*c, "rStyle")))
                    .and_then(|c| w_attr(c, "val"))
                    .map(str::to_string);
                let style = self.styles.run_style(pstyle.as_deref(), rstyle.as_deref(), &direct);
                let names: BTreeSet<String> = direct.direct();
                let text = match mark {
                    Some(FieldMark::Show(token)) => token.to_string(),
                    _ => plain_run_text(*child),
                };
                runs.push(TextRun { style, ..TextRun::new(run_id.clone(), text) });
                let lead = std::mem::take(&mut pending_lead);
                self.records.insert(run_id, Rec::Run { origin: Some(index), atom: false, direct: names, rstyle, lead, revision: None });
                continue;
            }
            let count = atom_counts.entry(key.clone()).or_insert(0);
            let occ = *count;
            *count += 1;
            let sha = sha256(t.raw(&t.span(*child)));
            atoms.push(AtomRec { qname: key, occ, sha });
            let (display, diagnostic) = atom_display(*child);
            // A footnote or endnote reference shows its number, as a superscript run (the run keeps its own bytes on save).
            // Word numbers footnotes 1, 2, ... and endnotes i, ii, ... (the defaults when no number format is declared).
            let (display, diagnostic) = if is_w(*child, "r") && child.descendants().any(|n| is_w(n, "footnoteReference")) {
                self.footnote_refs += 1;
                (self.footnote_refs.to_string(), None)
            } else if is_w(*child, "r") && child.descendants().any(|n| is_w(n, "endnoteReference")) {
                self.endnote_refs += 1;
                (roman_lower(self.endnote_refs), None)
            } else if is_w(*child, "r") && child.descendants().any(|n| is_w(n, "footnoteRef") || is_w(n, "endnoteRef")) {
                // The mark that opens a note shows the number of its reference in the body.
                (self.current_note.as_ref().and_then(|key| self.note_numbers.get(key)).cloned().unwrap_or_default(), None)
            } else {
                (display, diagnostic)
            };
            if display.is_empty() {
                pending_lead.push(index);
                if let Some((code, message)) = diagnostic {
                    self.diagnostics.push(diag::info(code, message, Some(&para_id)));
                }
                continue;
            }
            let run_id = new_id();
            // A picture or text box the engine draws is not reported as a placeholder (see `drawn_object`).
            let drawn = is_w(*child, "r") && (drawn_object(*child) || crate::chart::supported_in_run(*child, self.rels, self.read_part));
            if drawn {
                self.store_blips(*child);
            }
            if let Some((code, message)) = diagnostic.filter(|_| !drawn) {
                self.diagnostics.push(diag::info(code, message, Some(&run_id)));
            }
            // The atom shows with the run style of its own `w:r` (a picture's run keeps its size and colour), not the
            // contract default.
            let atom_rpr = if is_w(*child, "r") { elements(*child).into_iter().find(|n| is_w(*n, "rPr")) } else { None };
            let atom_direct = RunProps::parse(atom_rpr, &self.styles.theme);
            let atom_rstyle = atom_rpr
                .and_then(|r| elements(r).into_iter().find(|c| is_w(*c, "rStyle")))
                .and_then(|c| w_attr(c, "val"));
            let style = self.styles.run_style(pstyle.as_deref(), atom_rstyle, &atom_direct);
            runs.push(TextRun { protected: true, style, ..TextRun::new(run_id.clone(), display) });
            let lead = std::mem::take(&mut pending_lead);
            self.records.insert(
                run_id,
                Rec::Run {
                    origin: Some(index),
                    atom: true,
                    direct: atom_direct.direct(),
                    rstyle: atom_rstyle.map(str::to_string),
                    lead,
                    revision: None,
                },
            );
        }

        let paragraph = Paragraph { id: para_id.clone(), runs, style_ref: pstyle, format };
        self.records.insert(
            para_id.clone(),
            Rec::Paragraph {
                path: Some(path.clone()),
                direct: direct_pp.direct(),
                tail: pending_lead,
                revision: None,
                list: list.as_ref().map(|(num_id, _, _)| ListRef {
                    num_id: *num_id,
                    created: None,
                    indents: level_indents.clone().unwrap_or_default(),
                }),
            },
        );
        if !atoms.is_empty() {
            self.atoms.insert(para_id, atoms);
        }
        let block = FlowBlock::Paragraph(paragraph);
        self.canon_by_path.insert(path, model::canon_block(&block, true));
        Ok((block, section_break))
    }

    /// A paragraph whose only content is one inline picture (no text, no other children) becomes a picture block.
    /// Keeps the bytes of the pictures a drawn run shows, so the asset store has them (see [`drawn_object`]).
    fn store_blips(&mut self, run: Node<'_, '_>) {
        for blip in run.descendants().filter(|n| is_ns(*n, NS_A, "blip")) {
            let Some(rel_id) = blip.attribute((NS_R, "embed")) else { continue };
            let Some(part) = self.rels.get(rel_id).cloned() else { continue };
            let Some(bytes) = (self.read_part)(&part) else { continue };
            let sha = sha256(&bytes);
            let mime = mime_for(&part).to_string();
            self.image_bytes.entry(sha).or_insert((mime, bytes));
        }
    }

    fn try_image_paragraph(&mut self, p: Node<'_, '_>, path: &[usize], ppr: Option<Node<'_, '_>>) -> Option<FlowBlock> {
        let content: Vec<Node<'_, '_>> = elements(p).into_iter().filter(|n| !is_w(*n, "pPr")).collect();
        if content.len() != 1 || !is_w(content[0], "r") {
            return None;
        }
        let run_children = elements(content[0]);
        if run_children.iter().enumerate().any(|(i, n)| is_w(*n, "rPr") && i != 0) {
            return None;
        }
        let drawings: Vec<Node<'_, '_>> = run_children.iter().copied().filter(|n| !is_w(*n, "rPr")).collect();
        if drawings.len() != 1 || !is_w(drawings[0], "drawing") {
            return None;
        }
        let drawing = drawings[0];
        let inline = elements(drawing).into_iter().find(|n| is_ns(*n, NS_WP, "inline"))?;
        let extent = elements(inline).into_iter().find(|n| is_ns(*n, NS_WP, "extent"))?;
        let cx = extent.attribute("cx").and_then(units::parse_int)?;
        let cy = extent.attribute("cy").and_then(units::parse_int)?;
        if cx <= 0 || cy <= 0 {
            return None;
        }
        let graphic = inline.descendants().find(|n| is_ns(*n, NS_A, "graphicData"))?;
        if graphic.attribute("uri") != Some(NS_PIC) {
            return None;
        }
        let blip = inline.descendants().find(|n| is_ns(*n, NS_A, "blip"))?;
        let rel_id = blip.attribute((NS_R, "embed"))?;
        let part = self.rels.get(rel_id)?.clone();
        let bytes = (self.read_part)(&part)?;
        let sha = sha256(&bytes);
        let mime = mime_for(&part).to_string();
        let asset = AssetRef { sha256: sha.clone(), mime: mime.clone(), bytes: bytes.len() as u64 };
        let descr = inline
            .descendants()
            .find(|n| is_ns(*n, NS_WP, "docPr"))
            .and_then(|n| n.attribute("descr"))
            .map(str::to_string);
        let original = OriginalPicture {
            sha: sha.clone(), rel_id: rel_id.to_string(), part: part.clone(), descr: descr.clone(), replace_problem: replace_problem(inline),
        };
        self.pictures.insert(path.to_vec(), original);
        self.image_bytes.entry(sha).or_insert((mime, bytes));
        let align = ppr
            .and_then(|n| elements(n).into_iter().find(|c| is_w(*c, "jc")))
            .and_then(|c| w_attr(c, "val"))
            .unwrap_or("left")
            .to_string();
        let id = new_id();
        let node = designllm_contracts::Node {
            id: id.clone(),
            kind: NodeKind::Image,
            bounds: Rect { x: 0, y: 0, width: cx, height: cy },
            text: descr.unwrap_or_default(),
            style: Style { align, ..Style::default() },
            asset: Some(asset),
            children: Vec::new(),
            layout: None,
            interactions: Vec::new(),
            variants: BTreeMap::new(),
            ext: Default::default(),
        };
        let block = FlowBlock::Image(node);
        self.records.insert(id, Rec::Image { path: Some(path.to_vec()) });
        self.canon_by_path.insert(path.to_vec(), model::canon_block(&block, true));
        Some(block)
    }

    fn opaque_block(&mut self, t: &Tree<'_>, node: Node<'_, '_>, path: Vec<usize>) -> FlowBlock {
        let id = new_id();
        let label = qkey(node);
        let sha = sha256(t.raw(&t.span(node)));
        self.atoms.insert(id.clone(), vec![AtomRec { qname: label.clone(), occ: 1, sha }]);
        self.records.insert(id.clone(), Rec::Opaque { path: path.clone() });
        self.diagnostics.push(diag::info(diag::PROTECTED_BLOCK, format!("{label} is kept as an opaque block"), Some(&id)));
        let block = FlowBlock::Opaque { id, label };
        self.canon_by_path.insert(path, model::canon_block(&block, true));
        block
    }

    fn parse_table(&mut self, t: &Tree<'_>, tbl: Node<'_, '_>, path: Vec<usize>) -> DltResult<FlowBlock> {
        const MAX_TABLE_NESTING: u8 = 32;
        if self.table_depth >= MAX_TABLE_NESTING {
            return Ok(self.opaque_block(t, tbl, path));
        }
        match table_shape(tbl) {
            Ok(shape) => {
                self.table_depth += 1;
                let res = self.build_table(t, path, shape);
                self.table_depth -= 1;
                res
            }
            Err(reason) => {
                let id = new_id();
                let sha = sha256(t.raw(&t.span(tbl)));
                self.atoms.insert(id.clone(), vec![AtomRec { qname: "w:tbl".into(), occ: 1, sha }]);
                self.records.insert(id.clone(), Rec::Opaque { path: path.clone() });
                self.diagnostics.push(diag::info(
                    diag::IRREGULAR_TABLE,
                    format!("table kept as an opaque block: {reason}"),
                    Some(&id),
                ));
                let block = FlowBlock::Opaque { id, label: "w:tbl".into() };
                self.canon_by_path.insert(path, model::canon_block(&block, true));
                Ok(block)
            }
        }
    }

    fn build_table(&mut self, t: &Tree<'_>, path: Vec<usize>, shape: TableShape<'_, '_>) -> DltResult<FlowBlock> {
        let mut rows: Vec<Vec<TableCell>> = Vec::new();
        let row_spans = row_span_table(&shape);
        for (row_index, (tr_child_index, cells)) in shape.rows.iter().enumerate() {
            let mut tr_path = path.clone();
            tr_path.push(*tr_child_index);
            let mut row = Vec::new();
            for (cell_index, cell) in cells.iter().enumerate() {
                if cell.vmerge == VMerge::Continue {
                    // Covered by the cell above: no model cell (flow uses HTML-style spans). The XML is kept
                    // by the writer through the original row.
                    continue;
                }
                let mut cell_path = tr_path.clone();
                cell_path.push(cell.child_index);
                let mut blocks = Vec::new();
                for (child_index, child) in elements(cell.node).into_iter().enumerate() {
                    if is_w(child, "tcPr") {
                        continue;
                    }
                    let mut child_path = cell_path.clone();
                    child_path.push(child_index);
                    if is_w(child, "p") {
                        // A section break inside a table cell has no model; its w:sectPr stays in the XML.
                        let (block, _) = self.parse_paragraph(t, child, child_path)?;
                        blocks.push(block);
                    } else if is_w(child, "tbl") {
                        blocks.push(self.parse_table(t, child, child_path)?);
                    } else {
                        blocks.push(self.opaque_block(t, child, child_path));
                    }
                }
                let tcpr = elements(cell.node).into_iter().find(|n| is_w(*n, "tcPr"));
                let child = |name: &str| tcpr.and_then(|pr| elements(pr).into_iter().find(|n| is_w(*n, name)));
                let fill = child("shd").and_then(shading_fill);
                let vertical_align = child("vAlign")
                    .and_then(|n| w_attr(n, "val"))
                    .and_then(|val| match val {
                        "center" => Some("center"),
                        "bottom" => Some("bottom"),
                        _ => None,
                    })
                    .map(str::to_string);
                let padding = CellMargins::padding_of(CellMargins::read(child("tcMar")), shape.margins);
                row.push(TableCell {
                    fill,
                    vertical_align,
                    padding,
                    id: new_id(),
                    blocks,
                    column_span: cell.span as u32,
                    row_span: row_spans[row_index][cell_index],
                });
            }
            rows.push(row);
        }
        let table = Table { id: new_id(), column_widths: shape.grid.clone(), rows, style: shape.style.clone() };
        let hidden = shape.rows.iter().any(|(_, cells)| cells.iter().any(|c| c.vmerge == VMerge::Continue));
        self.records.insert(table.id.clone(), Rec::Table { path: Some(path.clone()), hidden });
        let block = FlowBlock::Table(table);
        self.canon_by_path.insert(path, model::canon_block(&block, true));
        Ok(block)
    }
}

/// Validates the grid, cell spans, and vertical merges without parsing content. Returns the grid widths
/// (EMU) and the cells of every row, or the reason the table cannot be modelled.
fn table_shape<'n, 'i>(tbl: Node<'n, 'i>) -> Result<TableShape<'n, 'i>, String> {
    let grid_node = elements(tbl).into_iter().find(|n| is_w(*n, "tblGrid")).ok_or("no w:tblGrid")?;
    let mut grid = Vec::new();
    for col in elements(grid_node) {
        if !is_w(col, "gridCol") {
            return Err("unexpected child of w:tblGrid".into());
        }
        let twips = w_attr(col, "w").and_then(units::parse_int).ok_or("gridCol without a width")?;
        grid.push(units::twips_to_emu(twips).map_err(|_| "grid width overflows".to_string())?);
    }
    const MAX_DOCX_TABLE_COLS: usize = 1_024;
    if grid.is_empty() {
        return Err("empty grid".into());
    }
    if grid.len() > MAX_DOCX_TABLE_COLS {
        return Err(format!("table exceeds maximum column count ({MAX_DOCX_TABLE_COLS})"));
    }
    let mut rows = Vec::new();
    for (row_child_index, tr) in elements(tbl).into_iter().enumerate() {
        if !is_w(tr, "tr") {
            if is_w(tr, "tblPr") || is_w(tr, "tblGrid") {
                continue;
            }
            return Err("unexpected child of w:tbl".into());
        }
        let mut cells = Vec::new();
        let mut column = 0usize;
        for (child_index, tc) in elements(tr).into_iter().enumerate() {
            if is_w(tc, "trPr") || is_w(tc, "tblPrEx") {
                continue;
            }
            if !is_w(tc, "tc") {
                return Err("unexpected child of w:tr".into());
            }
            let tcpr = elements(tc).into_iter().find(|n| is_w(*n, "tcPr"));
            let span = tcpr
                .and_then(|p| elements(p).into_iter().find(|n| is_w(*n, "gridSpan")))
                .and_then(|n| w_attr(n, "val").and_then(units::parse_int))
                .unwrap_or(1);
            if span < 1 || span as usize > MAX_DOCX_TABLE_COLS {
                return Err("gridSpan out of supported range".into());
            }
            let vmerge = match tcpr.and_then(|p| elements(p).into_iter().find(|n| is_w(*n, "vMerge"))) {
                None => VMerge::None,
                Some(node) => match w_attr(node, "val") {
                    Some("restart") => VMerge::Restart,
                    _ => VMerge::Continue,
                },
            };
            if !elements(tc).into_iter().any(|n| !is_w(n, "tcPr")) {
                return Err("cell without block content".into());
            }
            let next_column = column.checked_add(span as usize).ok_or_else(|| "column span overflow".to_string())?;
            if next_column > grid.len() {
                return Err(format!("row exceeds grid columns ({next_column} > {})", grid.len()));
            }
            cells.push(CellShape { node: tc, child_index, start: column, span: span as usize, vmerge });
            column = next_column;
        }
        if column != grid.len() {
            return Err(format!("row covers {column} grid columns, the grid has {}", grid.len()));
        }
        rows.push((row_child_index, cells));
    }
    if rows.is_empty() {
        return Err("no rows".into());
    }
    let mut active = vec![false; grid.len()];
    for (_, cells) in &rows {
        for cell in cells {
            match cell.vmerge {
                VMerge::Continue => {
                    if !active[cell.start] {
                        return Err("vertical merge continues a cell that does not exist".into());
                    }
                }
                VMerge::Restart | VMerge::None => {
                    let value = cell.vmerge == VMerge::Restart;
                    for flag in active.iter_mut().skip(cell.start).take(cell.span) {
                        *flag = value;
                    }
                }
            }
        }
    }
    let tbl_pr = elements(tbl).into_iter().find(|n| is_w(*n, "tblPr"));
    let margins = CellMargins::read(tbl_pr.and_then(|pr| elements(pr).into_iter().find(|n| is_w(*n, "tblCellMar"))));
    Ok(TableShape { grid, rows, style: table_style(tbl), margins })
}

/// Cell margins per side in EMU, from `w:tblCellMar` (the table) or `w:tcMar` (a cell). A side the element does not give is None.
#[derive(Clone, Copy, Default)]
struct CellMargins { top: Option<i64>, left: Option<i64>, bottom: Option<i64>, right: Option<i64> }

/// Word's default cell margin on the left and right when no table or cell gives one: 108 twips. Top and bottom default to 0.
const WORD_SIDE_CELL_MARGIN: i64 = 108 * 635;

impl CellMargins {
    /// Reads the sides of a margin element; `start` and `end` are the names of the left and right sides in strict OOXML.
    fn read(node: Option<Node<'_, '_>>) -> CellMargins {
        let Some(node) = node else { return CellMargins::default() };
        let side = |names: &[&str]| {
            elements(node)
                .into_iter()
                .find(|n| names.iter().any(|name| is_w(*n, name)) && matches!(w_attr(*n, "type"), None | Some("dxa")))
                .and_then(|n| w_attr(n, "w").and_then(units::parse_int))
                .and_then(|twips| units::twips_to_emu(twips).ok())
        };
        CellMargins { top: side(&["top"]), left: side(&["left", "start"]), bottom: side(&["bottom"]), right: side(&["right", "end"]) }
    }

    /// The padding of a cell: its own margins over the table's, with Word's defaults for a side neither gives.
    fn padding_of(cell: CellMargins, table: CellMargins) -> CellPadding {
        CellPadding {
            top: Some(cell.top.or(table.top).unwrap_or(0)),
            right: Some(cell.right.or(table.right).unwrap_or(WORD_SIDE_CELL_MARGIN)),
            bottom: Some(cell.bottom.or(table.bottom).unwrap_or(0)),
            left: Some(cell.left.or(table.left).unwrap_or(WORD_SIDE_CELL_MARGIN)),
        }
    }
}

/// The background of a cell from `w:shd`: its `w:fill` colour, or its `w:color` for a solid pattern. None when the colour is automatic.
fn shading_fill(shd: Node<'_, '_>) -> Option<String> {
    let attr = if w_attr(shd, "val") == Some("solid") { "color" } else { "fill" };
    let hex = w_attr(shd, attr)?;
    (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("#{}", hex.to_ascii_uppercase()))
}

/// Row span per cell: an origin spans its own row plus the continuation rows below it; a continuation
/// is stored as 0 (covered by the cell above). Other cells span one row.
fn row_span_table(shape: &TableShape<'_, '_>) -> Vec<Vec<u32>> {
    let mut out = Vec::with_capacity(shape.rows.len());
    for (row_index, (_, cells)) in shape.rows.iter().enumerate() {
        let mut row = Vec::with_capacity(cells.len());
        for cell in cells {
            let span = match cell.vmerge {
                VMerge::Continue => 0,
                VMerge::None => 1,
                VMerge::Restart => {
                    let mut count = 1u32;
                    for (_, below) in shape.rows.iter().skip(row_index + 1) {
                        match below.iter().find(|c| c.start == cell.start) {
                            Some(c) if c.vmerge == VMerge::Continue => count += 1,
                            _ => break,
                        }
                    }
                    count
                }
            };
            row.push(span);
        }
        out.push(row);
    }
    out
}

/// Border stroke from `w:tblBorders` of the table, taken from the first border with a usable color.
fn table_style(tbl: Node<'_, '_>) -> Style {
    let mut style = Style::default();
    let Some(pr) = elements(tbl).into_iter().find(|n| is_w(*n, "tblPr")) else { return style };
    let Some(borders) = elements(pr).into_iter().find(|n| is_w(*n, "tblBorders")) else { return style };
    for edge in elements(borders) {
        let color = w_attr(edge, "color").and_then(units::color_model);
        if let (Some(color), Some(size)) = (color, w_attr(edge, "sz").and_then(units::parse_int)) {
            style.stroke = color;
            style.stroke_width = ((size * 12_700) + 4) / 8;
            break;
        }
    }
    style
}

#[cfg(test)]
mod atom_style_tests {
    use super::*;
    use designllm_contracts::EMU_PER_PT;

    #[test]
    fn a_protected_run_takes_the_style_of_its_own_run() {
        let styles = StyleTable::parse(None).unwrap();
        let xml = br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Before</w:t></w:r><w:r><w:rPr><w:sz w:val="20"/><w:color w:val="112233"/></w:rPr><w:drawing/></w:r></w:p></w:body></w:document>"#;
        let parsed = parse_document(xml, &styles, &BTreeMap::new(), &|_| None).unwrap();
        let FlowBlock::Paragraph(p) = &parsed.document.sections[0].blocks[0] else { panic!("paragraph expected") };
        let atom = p.runs.iter().find(|r| r.protected).expect("the picture run is a protected atom");
        // The picture's run sets 10 pt and #112233; the contract default (12 pt, #20252D) must not show.
        assert_eq!(atom.style.font_size, 10 * EMU_PER_PT);
        assert_eq!(atom.style.color, "#112233");
    }

    #[test]
    fn a_drawn_object_is_not_reported_as_a_placeholder_but_vml_alone_is() {
        let styles = StyleTable::parse(None).unwrap();
        let ns = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:v="urn:schemas-microsoft-com:vml""#;
        let picture = r#"<w:r><w:drawing><wp:inline><wp:extent cx="100" cy="100"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rIdX"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#.to_string();
        let vml = r#"<w:r><w:pict><v:shape style="position:absolute"/></w:pict></w:r>"#;
        let xml = format!("<w:document {ns}><w:body><w:p><w:r><w:t>Before</w:t></w:r>{picture}</w:p><w:p><w:r><w:t>After</w:t></w:r>{vml}</w:p></w:body></w:document>");
        let read = |_: &str| Some(vec![7u8; 3]);
        let mut rels = BTreeMap::new();
        rels.insert("rIdX".to_string(), "word/media/pic.png".to_string());
        let parsed = parse_document(xml.as_bytes(), &styles, &rels, &read).unwrap();
        let codes: Vec<&str> = parsed.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(!codes.contains(&diag::INLINE_IMAGE_PLACEHOLDER), "an inline picture the flow draws is not a placeholder: {codes:?}");
        assert!(parsed.image_bytes.values().any(|(mime, bytes)| mime == "image/png" && bytes.len() == 3), "the picture's bytes are kept for the asset store");
        let vml_placeholders = codes.iter().filter(|c| **c == diag::FLOATING_OBJECT_NOT_RENDERED).count();
        assert_eq!(vml_placeholders, 1, "a VML object alone is still reported: {codes:?}");
    }

    #[test]
    fn a_text_box_text_is_not_part_of_the_line() {
        let styles = StyleTable::parse(None).unwrap();
        let ns = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006""#;
        let text_box = r#"<w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor><wp:extent cx="100" cy="100"/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:t>Inside</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice></mc:AlternateContent></w:r>"#;
        let xml = format!("<w:document {ns}><w:body><w:p><w:r><w:t>Before</w:t></w:r>{text_box}</w:p></w:body></w:document>");
        let parsed = parse_document(xml.as_bytes(), &styles, &BTreeMap::new(), &|_| None).unwrap();
        let FlowBlock::Paragraph(p) = &parsed.document.sections[0].blocks[0] else { panic!("paragraph expected") };
        assert!(p.runs.iter().all(|r| !r.text.contains("Inside")), "the text box text is drawn in the box, not in the line");
        let object = p.runs.iter().find(|r| r.protected).expect("the text box is a protected atom");
        assert_eq!(object.text, OBJECT_CHAR.to_string());
    }
}

#[cfg(test)]
mod page_break_run_tests {
    use super::{is_plain_run, plain_run_text};

    #[test]
    fn a_page_break_run_is_plain_text_with_a_form_feed() {
        let xml = r#"<w:r xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:t>가</w:t><w:br w:type="page"/></w:r>"#;
        let document = roxmltree::Document::parse(xml).expect("xml");
        let run = document.root_element();
        assert!(is_plain_run(run), "a page break is plain text, not a protected atom");
        assert_eq!(plain_run_text(run), "가\u{000C}");
    }
}
