//! Same-format save. The writer reads the original bytes, compares the target model with the model
//! those bytes produce, and renders only the elements whose model changed. All other bytes are
//! copied from the source, including unknown subtrees, comments, and untouched paragraphs.
use std::collections::{BTreeMap, HashMap, HashSet};

use designllm_contracts::{
    sha256, AssetRef, AssetStore, Diagnostic, DltResult, FlowBlock, FlowDocument, Node, Paragraph, PageSetup,
    ParagraphFormat, Section, Style, Table, TableCell, TextRun, EMU_PER_HWPUNIT,
};
use designllm_flow::TableInsets;
use designllm_hwp::table_grid::line_sizes;
use designllm_package::Package;

use crate::diag;
use crate::doc::{self, Loaded};
use crate::hidden::Placed;
use designllm_flow::character_spacing::{self, Spacings};

use crate::header::{child_el, paragraph_font_size, same_shape, HeaderPlan, NativeLine, PCharPr, PHeader, PParaPr, Restyle};
use crate::ops::{new_host_line, paragraph_line, NativeLines};
use crate::package::{self, CONTENT_HPF, HEADER, PREVIEW_IMAGE, PREVIEW_TEXT};
use crate::section::{cache_keys, leading_section_head, AtomKind, PAtom, PBlock, PCell, PHidden, PImage, PPara, PSection, PTable};
use crate::text::{LINE_BREAK_CHAR, OBJECT_CHAR, TAB_CHAR};
use crate::xmlx::{esc_attr, esc_text, render_key, render_part, InlineRun, Item, Overrides, Xml, NS_HP};

/// Row height used for generated tables, in HWPUNIT.
const GENERATED_ROW_HU: i64 = 2000;
/// Cell margins and outer margins used for generated tables, in HWPUNIT.
const CELL_MARGIN_HU: i64 = 141;
const TABLE_MARGIN_HU: i64 = 283;

/// Output of a save: the package bytes and the diagnostics of the plan.
pub struct Written {
    pub bytes: Vec<u8>,
    pub diagnostics: Vec<Diagnostic>,
}

enum Edit {
    Set(String, Vec<u8>),
    Remove(String),
}

/// Sequential numeric ids for generated elements. Starts above every id already in the part.
struct Ids(u64);

impl Ids {
    fn take(&mut self) -> u64 {
        let v = self.0;
        self.0 += 1;
        v
    }
}

fn max_numeric_id(xml: &Xml<'_>) -> u64 {
    let mut max = 0u64;
    for node in xml.doc.descendants() {
        for name in ["id", "instid"] {
            if let Some(v) = node.attribute(name).and_then(|v| v.parse::<u64>().ok()) {
                max = max.max(v);
            }
        }
    }
    max
}

/// Exact conversion to HWPUNIT. Values off the native grid are rejected here; the operation layer
/// rounds them first and records a `NATIVE_UNIT_ROUNDING` diagnostic.
fn to_hu(emu: i64) -> DltResult<i64> {
    if emu % EMU_PER_HWPUNIT != 0 {
        return Err(diag::unsupported(format!("{emu} EMU is not on the HWPX native grid")));
    }
    Ok(emu / EMU_PER_HWPUNIT)
}

fn block_id(block: &FlowBlock) -> &str {
    match block {
        FlowBlock::Paragraph(p) => &p.id,
        FlowBlock::Table(t) => &t.id,
        FlowBlock::Image(n) => &n.id,
        FlowBlock::Opaque { id, .. } => id,
    }
}

/// Whether an artifact table differs from the file's table in its grid: rows or columns added or removed, or a kept
/// cell at another row or column. Such a table goes through `plan_structure`.
fn grid_changed(orig: &PTable, art: &Table, grid: &[Vec<(usize, usize, usize)>]) -> bool {
    if orig.rows.len() != art.rows.len() || orig.widths_hu.len() != art.column_widths.len() {
        return true;
    }
    let at: HashMap<&str, (usize, usize)> = grid
        .iter()
        .enumerate()
        .flat_map(|(r, cells)| cells.iter().enumerate().map(move |(i, &(c, _, _))| (art.rows[r][i].id.as_str(), (r, c))))
        .collect();
    orig.rows.iter().enumerate().any(|(r, cells)| {
        cells.iter().any(|cell| at.get(cell.id.as_str()).is_some_and(|&(ar, ac)| ar != r || ac != cell.col as usize))
    })
}

/// Heights of the file's rows: a cell on one row gives its height, and merged cells give those of the other rows
/// (`table_grid::line_sizes`). The generated height when no cell tells.
fn orig_row_heights(orig: &PTable) -> Vec<i64> {
    let cells: Vec<(usize, usize, i64)> =
        orig.rows.iter().enumerate().flat_map(|(r, cells)| cells.iter().map(move |cell| (r, cell.row_span as usize, cell.height_hu))).collect();
    line_sizes(orig.rows.len(), &cells).into_iter().map(|height| height.unwrap_or(GENERATED_ROW_HU)).collect()
}

/// The file rows that went because no cell starts on them any more (`table_grid`: the row before takes their height), as
/// opposed to deleted rows. The model holds no row heights, so this is read from what became of the cells that lay on
/// the row: they went into a merged cell that lies over them now, or with a deleted column. When neither shows (empty
/// cells merged upwards at the same width), the row counts as deleted and its height goes.
fn collapsed_rows(orig: &PTable, art: &Table, grid: &[Vec<(usize, usize, usize)>], matched: &[Option<usize>], art_widths: &[i64]) -> Vec<bool> {
    let edges = |widths: &[i64]| -> Vec<i64> {
        std::iter::once(0).chain(widths.iter().scan(0, |x, w| { *x += w; Some(*x) })).collect()
    };
    let (orig_x, art_x) = (edges(&orig.widths_hu), edges(art_widths));
    let orig_edge = |column: u32| orig_x[(column as usize).min(orig_x.len() - 1)];
    let orig_range = |cell: &PCell| orig_edge(cell.col)..orig_edge(cell.col + cell.col_span);
    let within = |inner: &std::ops::Range<i64>, outer: &std::ops::Range<i64>| outer.start <= inner.start && inner.end <= outer.end;
    let kept: HashSet<&str> = art.rows.iter().flatten().map(|cell| cell.id.as_str()).collect();
    let is_kept = |cell: &PCell| kept.contains(cell.id.as_str());
    let kept_columns: HashSet<u32> = orig.rows.iter().flatten().filter(|cell| is_kept(cell)).map(|cell| cell.col).collect();
    let orig_cell: HashMap<&str, &PCell> = orig.rows.iter().flatten().map(|cell| (cell.id.as_str(), cell)).collect();
    let narrower = art_x.last() < orig_x.last();
    (0..orig.rows.len())
        .map(|r| {
            let cells = &orig.rows[r];
            if matched.contains(&Some(r)) || cells.iter().any(is_kept) {
                return false;
            }
            if narrower && cells.iter().all(|cell| !kept_columns.contains(&cell.col)) {
                return true;
            }
            let Some(before) = matched.iter().rposition(|m| m.is_some_and(|p| p < r)) else { return false };
            let over = || {
                grid.iter().enumerate().take(before + 1).flat_map(|(a, places)| places.iter().zip(&art.rows[a]).map(move |(&(c, cs, rs), cell)| (a, c, cs, rs, cell))).filter(|&(a, _, _, rs, _)| a + rs > before)
            };
            // The cells that lay on the row: those that started on it, and merged cells from above.
            let from_above = orig.rows[..r].iter().enumerate().flat_map(|(p, cells)| cells.iter().filter(move |cell| p + cell.row_span as usize > r));
            cells.iter().chain(from_above).filter(|cell| !is_kept(cell)).any(|gone| {
                let range = orig_range(gone);
                over().any(|(_, c, cs, _, cell)| {
                    within(&range, &(art_x[c]..art_x[c + cs]))
                        && orig_cell.get(cell.id.as_str()).is_some_and(|before| {
                            !within(&range, &orig_range(before)) || gone.blocks.iter().any(|block| cell.blocks.iter().any(|b| block_id(b) == block.id()))
                        })
                })
            })
        })
        .collect()
}

/// The file row an artifact row copies, among the rows `matched` pairs (`match_rows`): its own; for a new row the one after it,
/// or the one before it at the end of the table (`table_grid`).
fn copied_row(matched: &[Option<usize>], a: usize) -> Option<usize> {
    (a..matched.len()).find(|&q| matched[q].is_some()).or_else(|| (0..a).rfind(|&p| matched[p].is_some()))
}

/// The row heights of a table whose grid changed (`plan_structure`): a paired row keeps its height and takes those of the rows
/// that collapsed into it, and a new row has the height of the row it copies.
fn structure_row_heights(orig: &PTable, art: &Table, grid: &[Vec<(usize, usize, usize)>], matched: &[Option<usize>], widths_hu: &[i64]) -> Vec<i64> {
    let orig_h = orig_row_heights(orig);
    let mut row_h: Vec<i64> = matched.iter().map(|m| m.map_or(0, |r| orig_h[r])).collect();
    for (r, _) in collapsed_rows(orig, art, grid, matched, widths_hu).iter().enumerate().filter(|(_, &collapsed)| collapsed) {
        if let Some(a) = matched.iter().rposition(|m| m.is_some_and(|p| p < r)) {
            row_h[a] += orig_h[r];
        }
    }
    for a in 0..row_h.len() {
        row_h[a] = row_h[copied_row(matched, a).unwrap_or(a)];
    }
    row_h
}

/// The file row of each cell of the file's table by cell id.
fn orig_rows_by_cell(orig: &PTable) -> HashMap<&str, usize> {
    orig.rows.iter().enumerate().flat_map(|(r, cells)| cells.iter().map(move |c| (c.id.as_str(), r))).collect()
}

/// What the layout draws the table `art` with: its frame and its row heights (`HangulLayout::row_heights`), as the save writes
/// them. `orig` is the file's table, `None` for one that the save generates.
pub(crate) fn drawn_table(orig: Option<&PTable>, art: &Table) -> (TableInsets, Vec<i64>) {
    let Some(orig) = orig else {
        let hu = |v: i64| v * EMU_PER_HWPUNIT;
        let frame = TableInsets { cell_padding: [hu(CELL_MARGIN_HU); 4], outside_left: hu(TABLE_MARGIN_HU), outside_top: hu(TABLE_MARGIN_HU), outside_bottom: hu(TABLE_MARGIN_HU) };
        return (frame, vec![hu(GENERATED_ROW_HU); art.rows.len()]);
    };
    let spans: Vec<Vec<(u32, u32)>> = art.rows.iter().map(|row| row.iter().map(|c| (c.column_span, c.row_span)).collect()).collect();
    let heights = match crate::table_edit::place(&spans, art.column_widths.len()) {
        Ok(grid) if grid_changed(orig, art, &grid) => {
            let widths_hu: Vec<i64> = art.column_widths.iter().map(|w| w / EMU_PER_HWPUNIT).collect();
            let matched = match_rows(orig, art, &orig_rows_by_cell(orig));
            structure_row_heights(orig, art, &grid, &matched, &widths_hu)
        }
        _ => orig_row_heights(orig),
    };
    (orig.frame, heights.into_iter().map(|height| height * EMU_PER_HWPUNIT).collect())
}

/// Pairs artifact rows with file rows, in order, so that the number of cells they share is largest. An empty artifact
/// row pairs only with an empty file row. Returns, for each artifact row, the file row it pairs with.
fn match_rows(orig: &PTable, art: &Table, orig_row: &HashMap<&str, usize>) -> Vec<Option<usize>> {
    let (n, m) = (orig.rows.len(), art.rows.len());
    let mut shared = vec![vec![0usize; n]; m];
    for (a, row) in art.rows.iter().enumerate() {
        for cell in row {
            if let Some(&r) = orig_row.get(cell.id.as_str()) {
                shared[a][r] += 1;
            }
        }
    }
    let weight = |a: usize, r: usize| -> usize {
        if shared[a][r] > 0 {
            shared[a][r]
        } else if art.rows[a].is_empty() && orig.rows[r].is_empty() {
            1
        } else {
            0
        }
    };
    let mut best = vec![vec![0usize; n + 1]; m + 1];
    for i in 1..=m {
        for j in 1..=n {
            let mut value = best[i - 1][j].max(best[i][j - 1]);
            let w = weight(i - 1, j - 1);
            if w > 0 {
                value = value.max(best[i - 1][j - 1] + w);
            }
            best[i][j] = value;
        }
    }
    let mut matched = vec![None; m];
    let (mut i, mut j) = (m, n);
    while i > 0 && j > 0 {
        let w = weight(i - 1, j - 1);
        if w > 0 && best[i][j] == best[i - 1][j - 1] + w {
            matched[i - 1] = Some(j - 1);
            i -= 1;
            j -= 1;
        } else if best[i][j] == best[i - 1][j] {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    matched
}

/// `text` with the value of attribute `name` replaced. `text` is the source of one element, so the attribute is its own.
fn replace_attr(text: &str, name: &str, value: &str) -> Option<String> {
    let key = format!(" {name}=\"");
    let start = text.find(&key)? + key.len();
    let end = start + text[start..].find('"')?;
    Some(format!("{}{}{}", &text[..start], value, &text[end..]))
}

/// The source of a kept cell written again at grid position `(row, col)` with spans `(cs, rs)` and the given size.
/// Only its own `hp:cellAddr`, `hp:cellSpan` and `hp:cellSz` change; its content is copied as the file has it.
fn moved_cell(cell: &PCell, (row, col): (usize, usize), (cs, rs): (usize, usize), (w, h): (i64, i64)) -> DltResult<String> {
    let unsupported = || diag::unsupported("a table cell moved by a row or column edit needs hp:cellAddr and hp:cellSpan in HWPX");
    let (addr_s, addr_e) = cell.addr_at.ok_or_else(|| unsupported())?;
    let (span_s, span_e) = cell.span_at.ok_or_else(|| unsupported())?;
    let (size_s, size_e) = cell.size_at;
    let rewrite = |start: usize, end: usize, pairs: [(&str, String); 2]| -> DltResult<(usize, usize, String)> {
        let mut text = cell.raw[start..end].to_string();
        for (name, value) in pairs {
            text = replace_attr(&text, name, &value).ok_or_else(|| unsupported())?;
        }
        Ok((start, end, text))
    };
    let mut edits = vec![
        rewrite(addr_s, addr_e, [("colAddr", col.to_string()), ("rowAddr", row.to_string())])?,
        rewrite(span_s, span_e, [("colSpan", cs.to_string()), ("rowSpan", rs.to_string())])?,
        rewrite(size_s, size_e, [("width", w.to_string()), ("height", h.to_string())])?,
    ];
    edits.sort_by_key(|edit| edit.0);
    let mut out = String::new();
    let mut at = 0;
    for (start, end, text) in edits {
        out.push_str(&cell.raw[at..start]);
        out.push_str(&text);
        at = end;
    }
    out.push_str(&cell.raw[at..]);
    Ok(out)
}

fn atom_display(kind: AtomKind) -> &'static str {
    match kind {
        AtomKind::Tab => TAB_CHAR,
        AtomKind::LineBreak => LINE_BREAK_CHAR,
        AtomKind::Object => OBJECT_CHAR,
    }
}

/// Equal in everything the paragraph shape carries, except the page break. A proportional line spacing is compared
/// by its percentage: its pitch is derived from the glyph sizes.
fn shape_eq(a: &ParagraphFormat, b: &ParagraphFormat) -> bool {
    a.align == b.align
        && a.space_before == b.space_before
        && a.space_after == b.space_after
        && designllm_flow::line_spacing::same_line_spacing(a, b)
        && a.indent == b.indent
        && a.left_indent == b.left_indent
        && a.right_indent == b.right_indent
}

pub(crate) fn format_eq(a: &ParagraphFormat, b: &ParagraphFormat) -> bool {
    shape_eq(a, b) && a.page_break_before == b.page_break_before
}

/// Value of `hp:p/@pageBreak` for a flag, in the spelling the original attribute uses: `true`/`false`, else `1`/`0`.
fn page_break_value(original: Option<&str>, on: bool) -> &'static str {
    match (original, on) {
        (Some("true" | "false"), true) => "true",
        (Some("true" | "false"), false) => "false",
        (_, true) => "1",
        (_, false) => "0",
    }
}

/// The format that paragraph `orig` reads back with after a new style, when nothing else changes: the format of its new
/// shape `base`, the line pitch for the glyphs of `runs`, and its own page break.
pub(crate) fn restyled_format(orig: &PPara, base: &PParaPr, restyle: Restyle<'_>, runs: &[TextRun]) -> DltResult<ParagraphFormat> {
    let size = paragraph_font_size(runs, restyled_base_size(orig, restyle)?);
    Ok(ParagraphFormat {
        line_spacing: base.line.pitch(size).0,
        page_break_before: crate::section::flag_on(orig.page_break_attr.as_deref()) || base.format.page_break_before,
        ..base.format.clone()
    })
}

/// Font size of a paragraph's first character shape after a new style, which an empty paragraph takes its pitch from.
pub(crate) fn restyled_base_size(orig: &PPara, restyle: Restyle<'_>) -> DltResult<Option<i64>> {
    let own = orig.orig_cps.first().and_then(|cp| restyle.header.char_pr(*cp));
    own.map(|own| restyle.char(own).map(|(_, _, style)| style.font_size)).transpose().map_err(diag::malformed)
}

fn setup_eq(a: &PageSetup, b: &PageSetup) -> bool {
    a.size == b.size
        && a.margin_left == b.margin_left
        && a.margin_top == b.margin_top
        && a.margin_right == b.margin_right
        && a.margin_bottom == b.margin_bottom
}

/// Runs compared without ids: adjacent unprotected runs with equal style are one run, and empty runs
/// are dropped. Protected runs stay separate. The save planner and `ops::check_locked_runs` share it; `verify.rs`
/// `visible_runs` keeps its own copy on purpose, so the verifier rereads a saved file independently of the writer.
pub(crate) fn normalized_runs(runs: &[TextRun]) -> Vec<(String, Style, bool)> {
    let mut out: Vec<(String, Style, bool)> = Vec::new();
    for run in runs {
        if run.text.is_empty() {
            continue;
        }
        match out.last_mut() {
            Some(last) if !last.2 && !run.protected && last.1 == run.style => last.0.push_str(&run.text),
            _ => out.push((run.text.clone(), run.style.clone(), run.protected)),
        }
    }
    out
}

/// Whether a character shape with `spacings` gives a run of `font_size` the letter spacing `letter`: some language class
/// of the shape has that value. No letter spacing is always there.
fn spacing_has(spacings: &Spacings, font_size: i64, letter: Option<i64>) -> bool {
    letter.is_none_or(|v| v == 0 || spacings.iter().any(|p| *p != 0 && font_size > 0 && font_size * p / 100 == v))
}

fn group_items(items: Vec<(u32, Item)>) -> Vec<InlineRun> {
    let mut runs: Vec<InlineRun> = Vec::new();
    for (char_pr, item) in items {
        match runs.last_mut() {
            Some(run) if run.char_pr == char_pr => run.items.push(item),
            _ => runs.push(InlineRun { char_pr, items: vec![item] }),
        }
    }
    runs
}

/// A piece of a paragraph being written: shown content with its character shape, or a hidden item.
enum Slot<'a> {
    Shown(u32, Item),
    Hidden(Placed<'a>),
}

/// The slots of one text run: its text around the hidden items that `cuts` puts in it. Takes those items from `hidden`.
fn cut_text<'a>(slots: &mut Vec<Slot<'a>>, hidden: &mut std::iter::Peekable<impl Iterator<Item = ((usize, usize), Placed<'a>)>>, run: usize, text: &str, char_pr: u32) {
    let mut from = 0;
    while let Some(((_, byte), placed)) = hidden.next_if(|((r, _), _)| *r <= run) {
        if byte > from {
            slots.push(Slot::Shown(char_pr, Item::Text(text[from..byte].to_owned())));
            from = byte;
        }
        slots.push(Slot::Hidden(placed));
    }
    if from < text.len() {
        slots.push(Slot::Shown(char_pr, Item::Text(text[from..].to_owned())));
    }
}

/// The items of `slots` with their character shapes. A hidden item keeps the shape it has in the file while the text beside it
/// has that shape; when that text got another shape, the item gets it too if it had the text's shape in the file. In a paragraph
/// without text it gets `empty`.
fn settle_slots(slots: Vec<Slot<'_>>, empty: u32, item: impl Fn(&PHidden) -> DltResult<Item>) -> DltResult<Vec<(u32, Item)>> {
    let shown: Vec<Option<u32>> = slots.iter().map(|slot| if let Slot::Shown(cp, _) = slot { Some(*cp) } else { None }).collect();
    let mut items = Vec::with_capacity(slots.len());
    for (index, slot) in slots.into_iter().enumerate() {
        items.push(match slot {
            Slot::Shown(cp, item) => (cp, item),
            Slot::Hidden(placed) => {
                let own = placed.item.char_pr;
                let before = shown[..index].iter().rev().find_map(|cp| *cp);
                let after = shown[index + 1..].iter().find_map(|cp| *cp);
                let cp = match before.or(after) {
                    None => empty,
                    Some(beside) if before != Some(own) && after != Some(own) && crate::hidden::shares_shape(placed.owner, placed.item) => beside,
                    Some(_) => own,
                };
                (cp, item(placed.item)?)
            }
        });
    }
    Ok(items)
}

fn atom_item(a: &PAtom) -> Item {
    if a.in_t {
        Item::TAtom(a.key.clone())
    } else {
        Item::RAtom(a.key.clone())
    }
}

fn ext_for_mime(mime: &str) -> DltResult<&'static str> {
    match mime {
        "image/png" => Ok("png"),
        "image/bmp" => Ok("bmp"),
        "image/jpeg" | "image/jpg" => Ok("jpg"),
        "image/gif" => Ok("gif"),
        other => Err(diag::unsupported(format!("image type {other} cannot be embedded in HWPX"))),
    }
}

/// Planning state shared by the header, sections, and new binary items.
struct Planner<'a> {
    assets: &'a dyn AssetStore,
    loaded: &'a Loaded,
    header: &'a PHeader,
    lines: &'a NativeLines,
    /// The section part being planned.
    part: String,
    hxml: &'a Xml<'a>,
    hplan: HeaderPlan,
    header_changed: bool,
    manifest_adds: Vec<Vec<u8>>,
    new_bins: Vec<(String, Vec<u8>)>,
    planned_assets: Vec<(String, String)>,
    /// Pictures that a figure link may update: block id to the render hash the link names.
    figure_targets: &'a BTreeMap<String, String>,
    /// The tabs, line breaks and inline objects of the section being planned that moved to another paragraph (Enter before
    /// them, record 412): run id to the object.
    moved_atoms: HashMap<String, MovedPiece>,
    /// The hidden items of the section being planned by the paragraph that holds them (`crate::hidden`).
    hidden: HashMap<String, Vec<Placed<'a>>>,
    /// The bytes of those items by their anchor, for a paragraph the file does not have.
    hidden_bytes: HashMap<String, Vec<u8>>,
}

impl<'a> Planner<'a> {
    fn base_char(&self) -> DltResult<&'a PCharPr> {
        self.header.char_prs.first().ok_or_else(|| diag::malformed("header has no character shape"))
    }

    fn base_para(&self) -> DltResult<&'a PParaPr> {
        self.header.para_prs.first().ok_or_else(|| diag::malformed("header has no paragraph shape"))
    }

    fn plan_styles(&mut self, target: &FlowDocument) -> DltResult<()> {
        for name in self.loaded.flow.styles.keys() {
            if !target.styles.contains_key(name) {
                return Err(diag::unsupported(format!("removing named style {name} is not supported in HWPX")));
            }
        }
        for (name, style) in &target.styles {
            if self.loaded.flow.styles.get(name) == Some(style) {
                continue;
            }
            let st = self
                .header
                .style_by_name(name)
                .ok_or_else(|| diag::unsupported(format!("creating named style {name} is not supported in HWPX")))?;
            let base = self.header.char_pr(st.char_pr).ok_or_else(|| diag::malformed("style without charPr"))?;
            let id = self.hplan.char_pr_for(self.hxml, self.header, base, style).map_err(diag::malformed)?;
            self.hplan.set_style_char_pr(st, id);
            self.header_changed = true;
        }
        Ok(())
    }

    /// Native id of a picture's binary item for `asset`, adding a BinData part when none matches.
    fn asset_bin(&mut self, asset: &AssetRef) -> DltResult<String> {
        if let Some((id, _)) = self.loaded.bins.iter().find(|(_, b)| b.asset.sha256 == asset.sha256) {
            return Ok(id.clone());
        }
        if let Some((_, id)) = self.planned_assets.iter().find(|(sha, _)| sha == &asset.sha256) {
            return Ok(id.clone());
        }
        let bytes = self.assets.read(asset)?;
        if sha256(&bytes) != asset.sha256 || bytes.len() as u64 != asset.bytes {
            return Err(diag::invalid(diag::UNSUPPORTED_OPERATION, "image bytes do not match their asset reference"));
        }
        let ext = ext_for_mime(&asset.mime)?;
        let mut max = 0u32;
        for item in &self.loaded.manifest.items {
            if let Some(n) = item.id.strip_prefix("image").and_then(|d| d.parse::<u32>().ok()) {
                max = max.max(n);
            }
        }
        for (name, _) in &self.new_bins {
            if let Some(n) = name.strip_prefix("BinData/image").and_then(|d| d.split('.').next()).and_then(|d| d.parse::<u32>().ok()) {
                max = max.max(n);
            }
        }
        let n = max + 1;
        let id = format!("image{n}");
        let href = format!("BinData/image{n}.{ext}");
        self.manifest_adds.push(
            format!("<opf:item id=\"{id}\" href=\"{href}\" media-type=\"{}\" isEmbeded=\"1\"/>", esc_attr(&asset.mime).map_err(designllm_contracts::DltError::invalid)?)
                .into_bytes(),
        );
        self.new_bins.push((href, bytes));
        self.planned_assets.push((asset.sha256.clone(), id.clone()));
        Ok(id)
    }

    /// Character shape id for a run style. Reuses an original shape when one has the same style.
    fn char_for(&mut self, orig: &PPara, style: &Style, prefer: Option<u32>, restyle: Option<Restyle<'_>>, text: &str) -> DltResult<u32> {
        if restyle.is_some() {
            return self.char_from(prefer.unwrap_or(orig.base_char_pr), Some(style), restyle);
        }
        if let Some(p) = prefer {
            if self.header.char_pr(p).is_some_and(|c| same_shape(&c.style, style)) {
                return Ok(p);
            }
        }
        let base = self.header.char_pr(orig.base_char_pr).ok_or_else(|| diag::malformed("missing base charPr"))?;
        let mut shapes: Vec<&PCharPr> = orig.orig_cps.iter().filter_map(|cp| self.header.char_pr(*cp)).collect();
        shapes.extend(self.header.char_prs.iter());
        self.spaced_char(base, &shapes, style, text)
    }

    /// Character shape id for a run whose style is not the shape of a run the file had: a shape of `shapes` with the
    /// style (its letter spacing aside), whose spacing gives the run its letter spacing, else a shape derived from `base`.
    /// A letter spacing that no shape of the style has is refused: the save would drop it.
    fn spaced_char(&mut self, base: &PCharPr, shapes: &[&PCharPr], style: &Style, text: &str) -> DltResult<u32> {
        let Some(letter) = style.letter_spacing else {
            return self.hplan.char_pr_for(self.hxml, self.header, base, style).map_err(diag::malformed);
        };
        // The shape the new run takes its spacing from: one with the style, whose class of the text gives the value; else one
        // with the style that has the value in some class; else any shape of the document that has it (a run copied from
        // another style); else the base. Each shape's percent is taken at its own font size.
        let same = |c: &PCharPr| same_shape(&c.style, style);
        let has = |c: &PCharPr| spacing_has(&c.spacings, c.style.font_size, Some(letter));
        let exact = shapes.iter().copied().find(|c| same(c) && character_spacing::letter_spacing(c.style.font_size, &c.spacings, text) == Some(letter));
        let source = exact
            .or_else(|| shapes.iter().copied().find(|c| same(c) && has(c)))
            .or_else(|| shapes.iter().copied().find(|c| has(c)))
            .or_else(|| has(base).then_some(base));
        match source {
            Some(source) => self.hplan.char_pr_for(self.hxml, self.header, source, style).map_err(diag::malformed),
            None => Err(diag::unsupported("character spacing (자간) of a new text cannot be set in HWPX: no character shape of the document has it")),
        }
    }

    /// Character shape id for a run the file had with shape `own`: `own` while its style still matches, else a shape
    /// derived from it, so the fields the model does not carry stay with the run. With a new paragraph style, the shape the
    /// style's rule gives `own` is the base; without `style`, the run takes that shape as it is.
    fn char_from(&mut self, own: u32, style: Option<&Style>, restyle: Option<Restyle<'_>>) -> DltResult<u32> {
        let base = self.header.char_pr(own).ok_or_else(|| diag::malformed("missing charPr"))?;
        if let Some(restyle) = restyle {
            let (base, ov, inherited) = restyle.char(base).map_err(diag::malformed)?;
            return self.hplan.char_pr_from(self.hxml, self.header, &base, ov, style.unwrap_or(&inherited)).map_err(diag::malformed);
        }
        let Some(style) = style else { return Ok(own) };
        // The letter spacing of a run the file had is a value of its shape (it follows the text's class, which may have
        // changed); a derived shape keeps the spacings of its base, so a value the base does not have would be dropped.
        if !spacing_has(&base.spacings, base.style.font_size, style.letter_spacing) {
            return Err(diag::unsupported("character spacing (자간) cannot be set in HWPX"));
        }
        if same_shape(&base.style, style) {
            return Ok(own);
        }
        self.hplan.char_pr_for(self.hxml, self.header, base, style).map_err(diag::malformed)
    }

    fn edited_char(&mut self, edit: crate::ops::CharEdit, fallback: u32, run: &TextRun, restyle: Option<Restyle<'_>>) -> DltResult<u32> {
        let own = self.header.char_pr(edit.source.unwrap_or(fallback)).ok_or_else(|| diag::malformed("missing range charPr"))?;
        let restyled = restyle.map(|r| r.char(own)).transpose().map_err(diag::malformed)?;
        let (base, mut ov) = match restyled {
            Some((ref base, ov, _)) => (base, ov),
            None => (own, Overrides::default()),
        };
        HeaderPlan::set_metrics(self.hxml, base, &mut ov, edit.metrics).map_err(diag::malformed)?;
        self.hplan.char_pr_from(self.hxml, self.header, base, ov, &run.style).map_err(diag::malformed)
    }

    fn inline_runs(&mut self, orig: &PPara, art: &Paragraph, restyle: Option<Restyle<'_>>) -> DltResult<Vec<InlineRun>> {
        let base_char = self.char_from(orig.base_char_pr, None, restyle)?;
        // The paragraph's objects by run id, in the file's order. The paragraph keeps them in that order; one that Enter moved
        // to the next paragraph (`moved_atoms`) leaves it, and the ones of the next paragraph that a join brought
        // (`moved_atoms` too) come after them.
        let own: HashMap<String, usize> = orig
            .runs
            .iter()
            .enumerate()
            .filter(|(_, run)| run.protected)
            .enumerate()
            .map(|(atom, (index, _))| (crate::section::flow_run_id(&orig.id, index), atom))
            .collect();
        let mut kept = Vec::new();
        let mut joined = false;
        for run in art.runs.iter().filter(|r| r.protected) {
            let Some(&atom) = own.get(&run.id) else {
                if self.moved_atoms.contains_key(&run.id) {
                    joined = true;
                    continue;
                }
                return Err(diag::unsupported("inline objects cannot be added or removed inside an existing paragraph"));
            };
            if joined || kept.last().is_some_and(|last| *last >= atom) {
                return Err(diag::unsupported("inline objects cannot be reordered inside an existing paragraph in HWPX"));
            }
            if run.text != atom_display(orig.atoms[atom].kind) {
                return Err(diag::unsupported("inline objects cannot be changed inside a text paragraph"));
            }
            kept.push(atom);
        }
        if own.iter().any(|(id, atom)| !kept.contains(atom) && !self.moved_atoms.contains_key(id)) {
            return Err(diag::unsupported("inline objects cannot be added or removed inside an existing paragraph"));
        }
        let placed = self.hidden.get(&art.id).cloned().unwrap_or_default();
        let mut hidden = crate::hidden::cuts(art, &placed).into_iter().zip(placed).peekable();
        let mut slots: Vec<Slot<'_>> = Vec::new();
        let mut kept = kept.into_iter();
        for (index, run) in art.runs.iter().enumerate() {
            if run.protected {
                cut_text(&mut slots, &mut hidden, index, "", base_char);
            }
            if run.protected && !own.contains_key(&run.id) {
                // An object a join brought from the next paragraph (record 412), written from the file by its anchor.
                let cp = self.char_for(orig, &run.style, None, restyle, &run.text)?;
                let piece = self.moved_atoms.get(&run.id).expect("checked above");
                slots.push(Slot::Shown(cp, if piece.in_t { Item::TAtom(piece.key.clone()) } else { Item::RAtom(piece.key.clone()) }));
            } else if run.protected {
                let atom = &orig.atoms[kept.next().expect("counted above")];
                let cp = self.char_for(orig, &run.style, Some(atom.char_pr), restyle, &run.text)?;
                slots.push(Slot::Shown(cp, atom_item(atom)));
            } else if !run.text.is_empty() {
                if run.text.contains(TAB_CHAR) || run.text.contains(LINE_BREAK_CHAR) {
                    return Err(diag::unsupported("tab and line-break characters cannot be inserted as text in HWPX"));
                }
                // A run the file had keeps its own shape, so runs of one style stay apart when the file kept them apart.
                let cp = match (self.lines.chars.get(&run.id), orig.run_shape(&run.id)) {
                    (Some(edit), _) => self.edited_char(*edit, orig.base_char_pr, run, restyle)?,
                    (None, Some(own)) => self.char_from(own, Some(&run.style), restyle)?,
                    (None, None) => self.char_for(orig, &run.style, None, restyle, &run.text)?,
                };
                cut_text(&mut slots, &mut hidden, index, &run.text, cp);
            }
        }
        slots.extend(hidden.map(|(_, placed)| Slot::Hidden(placed)));
        let items = settle_slots(slots, base_char, |h| Ok(if h.in_t { Item::TAtom(h.key.clone()) } else { Item::RAtom(h.key.clone()) }))?;
        let runs = group_items(items);
        if runs.is_empty() {
            // Every character is gone. One empty run keeps the shape of the model's empty run, which the reader takes the size from.
            let char_pr = match art.runs.iter().rev().find(|run| !run.protected) {
                Some(run) if self.lines.chars.contains_key(&run.id) => self.edited_char(self.lines.chars[&run.id], orig.base_char_pr, run, restyle)?,
                Some(run) => self.char_for(orig, &run.style, None, restyle, &run.text)?,
                None => base_char,
            };
            return Ok(vec![InlineRun { char_pr, items: Vec::new() }]);
        }
        Ok(runs)
    }

    fn plan_paragraph(&mut self, orig: &PPara, art: &Paragraph, ov: &mut Overrides) -> DltResult<bool> {
        let placed = self.hidden.get(&orig.id).map_or(&[][..], Vec::as_slice);
        // A floating object that the change removed goes on its own; the runs around it stay as written.
        let gone: Vec<&str> = crate::hidden::items(orig).map(|h| h.key.as_str()).filter(|key| self.is_gone(&self.part, key)).collect();
        let hidden_moved = !crate::hidden::items(orig).filter(|h| !gone.contains(&h.key.as_str())).map(|h| (&h.key, h.at)).eq(placed.iter().map(|p| (&p.item.key, p.at)));
        ov.drop.extend(gone.iter().map(|key| key.to_string()));
        let mut runs_changed = hidden_moved || art.runs.iter().any(|r| self.lines.chars.contains_key(&r.id)) || normalized_runs(&orig.runs) != normalized_runs(&art.runs);
        let style_changed = orig.style_ref != art.style_ref;
        let own = self.header.para_pr(orig.para_pr).ok_or_else(|| diag::malformed("missing paraPr"))?;
        // With a new style, the shape the style's rule gives the paragraph is what the model's format is compared with.
        let restyle = self.header.restyle(orig.style_ref.as_deref(), art.style_ref.as_deref(), self.lines.resets.contains(&art.id));
        let restyled = restyle.map(|r| r.para(own)).transpose().map_err(diag::malformed)?;
        let (base, base_ov) = restyled.as_ref().map_or_else(|| (own, Overrides::default()), |(shape, ov)| (shape, ov.clone()));
        let base_format = match restyle {
            Some(restyle) => restyled_format(orig, base, restyle, &art.runs)?,
            None => orig.format.clone(),
        };
        for cp in restyle.iter().flat_map(|_| std::iter::once(&orig.base_char_pr).chain(&orig.orig_cps)) {
            runs_changed |= self.char_from(*cp, None, restyle)? != *cp;
        }
        let line = paragraph_line(art, Some((&base_format, &base.line)), self.lines).map_err(diag::unsupported)?;
        let line_edit = (line != base.line || self.lines.get(&art.id).is_some_and(|l| !l.approximated())).then_some(&line);
        let head = self.lines.lists.heads.get(&art.id);
        let format_changed = !format_eq(&base_format, &art.format) || line_edit.is_some() || restyle.is_some() || head.is_some();
        if !runs_changed && !format_changed && !style_changed {
            return Ok(!gone.is_empty());
        }
        if runs_changed && orig.regen_locked {
            return Err(diag::locked_runs(&orig.id));
        }
        // A carrier's shape is the host `hp:p`'s shape, which the picture or table after it shares. Editing it
        // would change that object's paragraph too, so only the carrier's content is left to the rules above.
        if orig.page_break_carrier && (!shape_eq(&orig.format, &art.format) || line_edit.is_some() || style_changed || head.is_some()) {
            return Err(diag::unsupported(
                "the format and style of a paragraph that carries a picture's or table's page break cannot be edited in HWPX: its shape is shared with that picture or table",
            ));
        }
        if runs_changed {
            let runs = self.inline_runs(orig, art, restyle)?;
            ov.regen.insert(orig.key.clone(), runs);
        }
        // Only an edited format writes the shape. The file's pitch is the base, so an unchanged line
        // spacing keeps its `hh:lineSpacing`, and a glyph edit never rewrites a PERCENT or approximated one.
        if format_changed {
            let mut base_ov = base_ov;
            if let Some(head) = head {
                head.write(base, &mut base_ov).map_err(diag::unsupported)?;
            }
            let id = self.hplan.para_pr_from(self.hxml, base, base_ov, &art.format, line_edit).map_err(diag::malformed)?;
            ov.set_attr(&orig.key, "paraPrIDRef", id.to_string());
        }
        // The page break is an attribute of the host `hp:p`. A picture or table paragraph's break is carried by
        // its carrier paragraph, which cannot go away, so that break cannot be cleared.
        if art.format.page_break_before != orig.format.page_break_before {
            if orig.page_break_carrier && !art.format.page_break_before {
                return Err(diag::unsupported("the page break of a picture-only or table-only paragraph cannot be removed in HWPX"));
            }
            ov.set_attr(&orig.key, "pageBreak", page_break_value(orig.page_break_attr.as_deref(), art.format.page_break_before));
        }
        if style_changed {
            let name = art.style_ref.as_ref().ok_or_else(|| diag::unsupported("removing a paragraph style is not supported"))?;
            let style = self.header.style_by_name(name).ok_or_else(|| diag::unsupported(format!("unknown style {name}")))?;
            ov.set_attr(&orig.key, "styleIDRef", style.id.to_string());
        }
        Ok(true)
    }

    /// A new displayed size changes `hp:sz` and the corners of `hp:imgRect`. A picture whose image a
    /// figure link replaces also gets the new image: `hc:img` names the new binary item, and `hp:orgSz`,
    /// `hp:imgClip`, and `hp:imgDim` describe the whole new image at the displayed size, as an inserted
    /// picture does. Any other image change is refused.
    fn plan_image(&mut self, orig: &PImage, art: &Node, ov: &mut Overrides) -> DltResult<bool> {
        let replaced = art.asset.as_ref() != Some(&orig.asset);
        let width = to_hu(art.bounds.width)?;
        let height = to_hu(art.bounds.height)?;
        let resized = width != orig.width_hu || height != orig.height_hu;
        if !replaced && !resized {
            return Ok(false);
        }
        let sz = orig.sz_key.clone().ok_or_else(|| diag::unsupported("picture without hp:sz cannot be resized"))?;
        let [pt1, pt2, pt3] = orig.rect_keys.clone().ok_or_else(|| diag::unsupported("picture without hp:imgRect cannot be resized"))?;
        if replaced {
            let new_asset = art.asset.clone().ok_or_else(|| diag::unsupported("a picture cannot lose its image"))?;
            let render = self
                .figure_targets
                .get(&art.id)
                .cloned()
                .ok_or_else(|| diag::unsupported("replacing the image of an existing picture is not supported in HWPX; only a figure link update changes it"))?;
            if new_asset.sha256 != render {
                return Err(diag::unsupported("the picture image does not match the render of its figure link"));
            }
            let [img, org, clip, dim] = orig
                .figure_keys
                .clone()
                .ok_or_else(|| diag::unsupported("picture without a replaceable image record cannot take a figure update"))?;
            let bin = self.asset_bin(&new_asset)?;
            ov.set_attr(&img, "binaryItemIDRef", bin);
            ov.set_attr(&org, "width", width.to_string());
            ov.set_attr(&org, "height", height.to_string());
            ov.set_attr(&clip, "left", "0");
            ov.set_attr(&clip, "top", "0");
            ov.set_attr(&clip, "right", width.to_string());
            ov.set_attr(&clip, "bottom", height.to_string());
            ov.set_attr(&dim, "dimwidth", width.to_string());
            ov.set_attr(&dim, "dimheight", height.to_string());
        }
        ov.set_attr(&sz, "width", width.to_string());
        ov.set_attr(&sz, "height", height.to_string());
        ov.set_attr(&pt1, "x", width.to_string());
        ov.set_attr(&pt2, "x", width.to_string());
        ov.set_attr(&pt2, "y", height.to_string());
        ov.set_attr(&pt3, "y", height.to_string());
        Ok(true)
    }

    fn plan_table(&mut self, orig: &PTable, art: &Table, ov: &mut Overrides, ids: &mut Ids) -> DltResult<bool> {
        let spans: Vec<Vec<(u32, u32)>> = art.rows.iter().map(|row| row.iter().map(|c| (c.column_span, c.row_span)).collect()).collect();
        let grid = crate::table_edit::place(&spans, art.column_widths.len())?;
        if grid_changed(orig, art, &grid) {
            return self.plan_structure(orig, art, &grid, ov, ids);
        }
        let orig_widths: Vec<i64> = orig.widths_hu.iter().map(|w| w * EMU_PER_HWPUNIT).collect();
        let widths_changed = art.column_widths != orig_widths;
        let widths_hu: Vec<i64> = art.column_widths.iter().map(|w| to_hu(*w)).collect::<DltResult<_>>()?;
        let spans: Vec<Vec<(u32, u32)>> = art.rows.iter().map(|row| row.iter().map(|c| (c.column_span, c.row_span)).collect()).collect();
        let placed = crate::table_edit::place(&spans, widths_hu.len())?;
        // Cells of the file by id, and where the table has them now. A file cell that the table no longer has was
        // covered by a merge and goes with its element. A generated cell comes from a split.
        let art_at: HashMap<&str, (usize, usize)> = art
            .rows
            .iter()
            .enumerate()
            .flat_map(|(r, row)| row.iter().enumerate().map(move |(i, cell)| (cell.id.as_str(), (r, i))))
            .collect();
        let orig_cells: HashMap<&str, &PCell> = orig.rows.iter().flatten().map(|cell| (cell.id.as_str(), cell)).collect();
        let row_heights = orig_row_heights(orig);
        let row_height = |r: usize| -> i64 { row_heights[r] };
        // The widths read back from the cells: in a table whose cells do not agree on a column's width, a merge can take the
        // cell that told it. Every cell is written with the model's widths then.
        let read_back: Vec<(usize, usize, i64)> = placed
            .iter()
            .zip(&art.rows)
            .flat_map(|(places, cells)| places.iter().zip(cells))
            .map(|(&(c, cs, rs), cell)| {
                let same = orig_cells.get(cell.id.as_str()).filter(|o| o.col_span as usize == cs && o.row_span as usize == rs);
                (c, cs, same.map_or_else(|| widths_hu[c..c + cs].iter().sum(), |o| o.width_hu))
            })
            .collect();
        let widths_differ = line_sizes(widths_hu.len(), &read_back).iter().zip(&widths_hu).any(|(read, width)| *read != Some(*width));
        let mut changed = false;
        if widths_changed {
            let sz_key = orig.sz_key.clone().ok_or_else(|| diag::malformed("table without hp:sz"))?;
            ov.set_attr(&sz_key, "width", widths_hu.iter().sum::<i64>().to_string());
            changed = true;
        }
        for (r, orow) in orig.rows.iter().enumerate() {
            for ocell in orow {
                let Some(&(ar, ai)) = art_at.get(ocell.id.as_str()) else {
                    ov.drop.insert(ocell.key.clone());
                    changed = true;
                    continue;
                };
                let (col, cs, rs) = placed[ar][ai];
                if ar != r || col != ocell.col as usize {
                    return Err(diag::unsupported("a table cell moved outside a row or column edit is not supported in HWPX"));
                }
                let spans_changed = cs != ocell.col_span as usize || rs != ocell.row_span as usize;
                if spans_changed {
                    let span_key = ocell
                        .span_key
                        .clone()
                        .ok_or_else(|| diag::unsupported("a table cell without hp:cellSpan cannot be merged or split in HWPX"))?;
                    ov.set_attr(&span_key, "colSpan", cs.to_string());
                    ov.set_attr(&span_key, "rowSpan", rs.to_string());
                    changed = true;
                }
                if widths_changed || widths_differ || spans_changed {
                    let width: i64 = widths_hu[col..col + cs].iter().sum();
                    let height: i64 = if spans_changed { (r..r + rs).map(|rr| row_height(rr)).sum() } else { ocell.height_hu };
                    if width != ocell.width_hu {
                        ov.set_attr(&ocell.width_key, "width", width.to_string());
                    }
                    if height != ocell.height_hu {
                        ov.set_attr(&ocell.width_key, "height", height.to_string());
                    }
                }
            }
        }
        for (r, arow) in art.rows.iter().enumerate() {
            for (i, acell) in arow.iter().enumerate() {
                if orig_cells.contains_key(acell.id.as_str()) {
                    continue;
                }
                let (col, cs, rs) = placed[r][i];
                let width: i64 = widths_hu[col..col + cs].iter().sum();
                let height: i64 = (r..r + rs).map(|rr| row_height(rr)).sum();
                let xml = self.generated_cell(acell, &art.id, None, (col, r, cs, rs), (width, height), None, ids)?.into_bytes();
                // A new cell follows the nearest file cell of its row, or precedes the nearest one after it.
                let file_cell = |cell: &TableCell| orig_cells.get(cell.id.as_str()).copied();
                if let Some(prev) = arow[..i].iter().rev().find_map(file_cell) {
                    ov.after.entry(prev.key.clone()).or_default().push(xml);
                } else if let Some(next) = arow[i + 1..].iter().find_map(file_cell) {
                    ov.before.entry(next.key.clone()).or_default().push(xml);
                } else {
                    return Err(diag::unsupported("a table row without a cell from the file cannot take a new cell in HWPX"));
                }
                changed = true;
            }
        }
        for orow in &orig.rows {
            for ocell in orow {
                if let Some(&(ar, ai)) = art_at.get(ocell.id.as_str()) {
                    changed |= self.plan_cell(ocell, &art.rows[ar][ai], ov, ids)?;
                }
            }
        }
        Ok(changed)
    }

    /// A kept cell. Its blocks keep their ids and order. A merge adds the paragraphs of the covered cells after the last
    /// paragraph of the cell; they are written again, because the covered cells leave the file.
    /// A table whose rows or columns were added or removed, or whose kept cells moved. A cell keeps its id. Each artifact
    /// row pairs with the file row it shares the most cells with (`match_rows`). A paired row keeps its `hp:tr`; an
    /// unpaired artifact row gets a new one, and an unpaired file row is removed. A kept cell that stays in its row is
    /// patched in place; one that moves to another row is written again from its source bytes, placed by column.
    fn plan_structure(&mut self, orig: &PTable, art: &Table, grid: &[Vec<(usize, usize, usize)>], ov: &mut Overrides, ids: &mut Ids) -> DltResult<bool> {
        let (rows_n, cols_n) = (art.rows.len(), art.column_widths.len());
        let widths_hu: Vec<i64> = art.column_widths.iter().map(|w| to_hu(*w)).collect::<DltResult<_>>()?;
        let orig_row = orig_rows_by_cell(orig);
        let orig_cell: HashMap<&str, &PCell> = orig.rows.iter().flatten().map(|c| (c.id.as_str(), c)).collect();
        let at: HashMap<&str, (usize, usize)> = art.rows.iter().enumerate().flat_map(|(a, row)| row.iter().enumerate().map(move |(i, c)| (c.id.as_str(), (a, i)))).collect();
        let matched = match_rows(orig, art, &orig_row);
        let Some(first) = matched.iter().position(Option::is_some) else {
            return Err(diag::unsupported("a table without a kept row cannot take a row or column edit in HWPX"));
        };
        let orig_h = orig_row_heights(orig);
        let row_h = structure_row_heights(orig, art, grid, &matched, &widths_hu);
        // A new row copies the file row after it; a row at the end of the table, the one before it (`table_grid`).
        let copied_row = |a: usize| copied_row(&matched, a).unwrap_or(first);
        let orig_total: i64 = orig_h.iter().sum();
        let art_total: i64 = row_h.iter().sum();
        let width_of = |c: usize, cs: usize| -> i64 { widths_hu[c..c + cs].iter().sum() };
        let height_of = |a: usize, rs: usize| -> i64 { row_h[a..a + rs].iter().sum() };

        // Border fill of each grid position. A kept cell keeps its own. A new cell in a paired row copies the next kept cell
        // in that row (the one before it at the end of the row); a new cell in an unpaired row copies the cell of the copied
        // row, as Hangul does for an inserted row or column.
        let mut border: Vec<Vec<Option<u32>>> = vec![vec![None; cols_n]; rows_n];
        let mut fresh: Vec<Vec<bool>> = vec![vec![false; cols_n]; rows_n];
        for (a, row) in art.rows.iter().enumerate() {
            for (i, cell) in row.iter().enumerate() {
                let (c, cs, rs) = grid[a][i];
                let kept = orig_cell.get(cell.id.as_str()).copied();
                for rr in a..a + rs {
                    for cc in c..c + cs {
                        match kept {
                            Some(oc) => border[rr][cc] = oc.border_fill,
                            None => fresh[rr][cc] = true,
                        }
                    }
                }
            }
        }
        for paired in [true, false] {
            for a in 0..rows_n {
                if matched[a].is_some() != paired {
                    continue;
                }
                for (i, cell) in art.rows[a].iter().enumerate() {
                    if orig_cell.contains_key(cell.id.as_str()) {
                        continue;
                    }
                    let (c, cs, rs) = grid[a][i];
                    let value = if paired {
                        let left = (0..c).rev().find(|&cc| !fresh[a][cc]).and_then(|cc| border[a][cc]);
                        let right = (c + cs..cols_n).find(|&cc| !fresh[a][cc]).and_then(|cc| border[a][cc]);
                        right.or(left)
                    } else {
                        border[copied_row(a)][c]
                    };
                    for rr in a..a + rs {
                        for cc in c..c + cs {
                            border[rr][cc] = value;
                            fresh[rr][cc] = false;
                        }
                    }
                }
            }
        }

        // Cells the file has: in place, or moved; and the cells the file no longer has.
        let mut anchors: Vec<Vec<(usize, String)>> = vec![Vec::new(); orig.rows.len()];
        let mut items: Vec<Vec<(usize, String)>> = vec![Vec::new(); rows_n];
        for (r, cells) in orig.rows.iter().enumerate() {
            for ocell in cells {
                let Some(&(a, i)) = at.get(ocell.id.as_str()) else {
                    ov.drop.insert(ocell.key.clone());
                    continue;
                };
                let art_cell = &art.rows[a][i];
                let (c, cs, rs) = grid[a][i];
                let content = self.plan_cell(ocell, art_cell, ov, ids)?;
                if matched[a] != Some(r) {
                    if content {
                        return Err(diag::unsupported("a table cell that moves to another row cannot change its content in HWPX"));
                    }
                    ov.drop.insert(ocell.key.clone());
                    items[a].push((c, moved_cell(ocell, (a, c), (cs, rs), (width_of(c, cs), height_of(a, rs)))?));
                    continue;
                }
                if c != ocell.col as usize || a != r {
                    let key = ocell.addr_key.as_deref().ok_or_else(|| diag::unsupported("a table cell without hp:cellAddr cannot move in HWPX"))?;
                    ov.set_attr(key, "colAddr", c.to_string());
                    ov.set_attr(key, "rowAddr", a.to_string());
                }
                if cs != ocell.col_span as usize || rs != ocell.row_span as usize {
                    let key = ocell.span_key.as_deref().ok_or_else(|| diag::unsupported("a table cell without hp:cellSpan cannot be merged, split or resized in HWPX"))?;
                    ov.set_attr(key, "colSpan", cs.to_string());
                    ov.set_attr(key, "rowSpan", rs.to_string());
                }
                let w = width_of(c, cs);
                let same_rows = rs == ocell.row_span as usize && row_h[a] == orig_h[r];
                let h = if same_rows { ocell.height_hu } else { height_of(a, rs) };
                if w != ocell.width_hu {
                    ov.set_attr(&ocell.width_key, "width", w.to_string());
                }
                if h != ocell.height_hu {
                    ov.set_attr(&ocell.width_key, "height", h.to_string());
                }
                anchors[r].push((c, ocell.key.clone()));
            }
        }
        for kept in anchors.iter_mut() {
            kept.sort_by_key(|(c, _)| *c);
        }

        // New cells, written from the artifact cell with the border fill of their reference.
        for (a, row) in art.rows.iter().enumerate() {
            for (i, cell) in row.iter().enumerate() {
                if orig_cell.contains_key(cell.id.as_str()) {
                    continue;
                }
                let (c, cs, rs) = grid[a][i];
                let xml = self.generated_cell(cell, &art.id, None, (c, a, cs, rs), (width_of(c, cs), height_of(a, rs)), border[a][c], ids)?;
                items[a].push((c, xml));
            }
        }

        // Placement: a cell goes beside the kept cells of its paired row, by column; a new row goes beside the nearest
        // paired row, so the file's rows keep their order.
        for (a, placed_items) in items.iter_mut().enumerate() {
            let mut its = std::mem::take(placed_items);
            its.sort_by_key(|(c, _)| *c);
            match matched[a] {
                Some(r) => {
                    let kept = &anchors[r];
                    for (c, xml) in its {
                        let prev = kept.iter().rev().find(|(kc, _)| *kc < c);
                        let next = kept.iter().find(|(kc, _)| *kc > c);
                        match (prev, next) {
                            (Some((_, key)), _) => ov.after.entry(key.clone()).or_default().push(xml.into_bytes()),
                            (None, Some((_, key))) => ov.before.entry(key.clone()).or_default().push(xml.into_bytes()),
                            (None, None) => ov.append.entry(orig.row_keys[r].clone()).or_default().push(xml.into_bytes()),
                        }
                    }
                }
                None => {
                    let content: String = its.into_iter().map(|(_, xml)| xml).collect();
                    let row_xml = format!("<hp:tr>{content}</hp:tr>").into_bytes();
                    match ((0..a).rev().find_map(|p| matched[p]), (a + 1..rows_n).find_map(|q| matched[q])) {
                        (Some(r), _) => ov.after.entry(orig.row_keys[r].clone()).or_default().push(row_xml),
                        (None, Some(r)) => ov.before.entry(orig.row_keys[r].clone()).or_default().push(row_xml),
                        (None, None) => return Err(diag::unsupported("a table without a kept row cannot take a new row in HWPX")),
                    }
                }
            }
        }
        for r in 0..orig.rows.len() {
            if !matched.contains(&Some(r)) {
                ov.drop.insert(orig.row_keys[r].clone());
            }
        }

        ov.set_attr(&orig.tbl_key, "rowCnt", rows_n.to_string());
        ov.set_attr(&orig.tbl_key, "colCnt", cols_n.to_string());
        if widths_hu != orig.widths_hu {
            let sz_key = orig.sz_key.clone().ok_or_else(|| diag::malformed("table without hp:sz"))?;
            ov.set_attr(&sz_key, "width", widths_hu.iter().sum::<i64>().to_string());
        }
        if orig.height_hu > 0 && art_total != orig_total {
            let sz_key = orig.sz_key.clone().ok_or_else(|| diag::malformed("table without hp:sz"))?;
            ov.set_attr(&sz_key, "height", (orig.height_hu + art_total - orig_total).to_string());
        }
        Ok(true)
    }

    /// Whether paragraph `p` of the file can be left out: it holds nothing the model does not carry (`PPara::removable`), or
    /// its tabs, line breaks, inline objects and hidden items all went to the paragraph a join brought them to (`PPara::joinable`,
    /// `moved_atoms`, `hidden`; record 412), but for the floating objects that the change removed (record 488).
    fn leaves_nothing(&self, part: &str, p: &PPara) -> bool {
        let settled = |item: &PHidden| item.head || self.is_gone(part, &item.key) || self.hidden.values().flatten().any(|placed| placed.item.key == item.key);
        p.removable
            || (p.joinable
                && crate::hidden::items(p).all(settled)
                && p.runs.iter().enumerate().filter(|(_, run)| run.protected).all(|(index, _)| self.moved_atoms.contains_key(&crate::section::flow_run_id(&p.id, index))))
    }

    /// Whether the change removed the floating object at `key` of the section part `part`.
    fn is_gone(&self, part: &str, key: &str) -> bool {
        crate::hidden::gone(&self.lines.hidden, &crate::section::node_id(part, key))
    }

    fn plan_cell(&mut self, orig: &PCell, art: &TableCell, ov: &mut Overrides, ids: &mut Ids) -> DltResult<bool> {
        let orig_pos: HashMap<&str, usize> = orig.blocks.iter().enumerate().map(|(i, b)| (b.id(), i)).collect();
        let art_ids: HashSet<&str> = art.blocks.iter().map(block_id).collect();
        let mut changed = false;
        // A paragraph that a join removed (record 412) goes; the cell keeps at least the paragraph it joined.
        for block in orig.blocks.iter().filter(|block| !art_ids.contains(block.id())) {
            match block {
                // Its paragraph leaves it out (`plan_paragraph`).
                block if block.float().is_some() && crate::hidden::gone(&self.lines.hidden, block.id()) => changed = true,
                PBlock::Para(p) if !art.blocks.is_empty() && self.leaves_nothing(&self.part, p) => {
                    ov.drop.insert(p.key.clone());
                    changed = true;
                }
                _ => return Err(diag::unsupported("removing content inside a table cell is not supported in HWPX")),
            }
        }
        let mut last: Option<usize> = None;
        for block in &art.blocks {
            match orig_pos.get(block_id(block)) {
                Some(&oi) => {
                    // A floating object is written inside its paragraph.
                    if orig.blocks[oi].float().is_none() {
                        if last.is_some_and(|l| oi <= l) {
                            return Err(diag::unsupported("reordering content inside a table cell is not supported in HWPX"));
                        }
                        last = Some(oi);
                    }
                    changed |= self.plan_block(&orig.blocks[oi], block, ov, ids)?;
                }
                // A paragraph that Enter made (record 412), or one of a covered cell that a merge moved here: written after
                // the file's paragraph before it.
                None => {
                    let FlowBlock::Paragraph(_) = block else {
                        return Err(diag::unsupported("adding or moving a table or picture into a table cell is not supported in HWPX"));
                    };
                    let slot = match last.map(|l| &orig.blocks[l]) {
                        Some(PBlock::Para(p)) if !p.page_break_carrier => ov.after.entry(p.key.clone()),
                        // Enter at cell start followed by Backspace replaces the first paragraph. Dropped anchors emit nothing.
                        None => {
                            let list = orig.blocks.first().filter(|b| matches!(b, PBlock::Para(p) if ov.drop.contains(&p.key)))
                                .and_then(|b| b.host_key().rsplit_once('/'))
                                .ok_or_else(|| diag::unsupported("adding content before the first paragraph in a table cell is not supported in HWPX"))?;
                            ov.prepend.entry(list.0.to_string())
                        }
                        _ => return Err(diag::unsupported("adding content after a table or picture in a table cell is not supported in HWPX")),
                    };
                    slot.or_default().push(self.new_block(block, None, ids)?);
                    changed = true;
                }
            }
        }
        Ok(changed)
    }

    fn plan_block(&mut self, orig: &PBlock, art: &FlowBlock, ov: &mut Overrides, ids: &mut Ids) -> DltResult<bool> {
        match (orig, art) {
            (PBlock::Para(op), FlowBlock::Paragraph(ap)) => self.plan_paragraph(op, ap, ov),
            (PBlock::Table(ot), FlowBlock::Table(at)) => self.plan_table(ot, at, ov, ids),
            (PBlock::Image(oi), FlowBlock::Image(an)) => self.plan_image(oi, an, ov),
            (PBlock::Opaque(oo), FlowBlock::Opaque { label, .. }) if &oo.label == label => Ok(false),
            _ => Err(diag::unsupported("changing the kind of an existing block is not supported in HWPX")),
        }
    }

    /// The bytes of the floating objects that Enter moved to a paragraph the file does not have, with their own changes: that paragraph
    /// is written from them (`hidden_bytes`), not from the file. An object inside another is planned before it.
    fn plan_moved_floats(&mut self, xml: &Xml<'_>, orig: &PSection, art: &Section, ids: &mut Ids) -> DltResult<()> {
        let mut file: HashMap<&str, &PBlock> = HashMap::new();
        crate::export::walk_blocks(&orig.blocks, &mut |block| { file.insert(block.id(), block); });
        let mut target: HashMap<&str, &FlowBlock> = HashMap::new();
        crate::ops::visit_blocks(&art.blocks, &mut |block| { target.insert(block_id(block), block); });
        let mut moved: Vec<String> = self.hidden.iter().filter(|(host, _)| !file.contains_key(host.as_str())).flat_map(|(_, items)| items).map(|placed| placed.item.key.clone()).collect();
        moved.sort_by_key(|key| std::cmp::Reverse(key.len()));
        for key in moved {
            let id = crate::section::node_id(&orig.part, &key);
            let (Some(block), Some(wanted)) = (file.get(id.as_str()), target.get(id.as_str())) else { continue };
            let mut own = Overrides::default();
            self.plan_block(block, wanted, &mut own, ids)?;
            own.drop.extend(cache_keys(block));
            self.hidden_bytes.insert(key.clone(), render_key(xml, &key, &own).map_err(diag::malformed)?);
        }
        Ok(())
    }

    /// Plans one section. Returns whether anything changed and the first changed block index.
    fn plan_section(
        &mut self,
        orig: &PSection,
        art: &Section,
        ov: &mut Overrides,
        ids: &mut Ids,
    ) -> DltResult<(bool, Option<usize>)> {
        let orig_pos: HashMap<&str, usize> = orig.blocks.iter().enumerate().map(|(i, b)| (b.id(), i)).collect();
        let art_ids: HashSet<&str> = art.blocks.iter().map(block_id).collect();
        // A picture or a table that is the sole content of its paragraph goes with that paragraph, as a paragraph that a
        // join removed does (record 451; the anchors after it shift, `verify::removal_shifts`). A paragraph can be removed
        // when it holds nothing the model does not carry (`PPara::removable`).
        let mut first: Option<usize> = None;
        for (oi, block) in orig.blocks.iter().enumerate() {
            if art_ids.contains(block.id()) {
                continue;
            }
            match block {
                // The element goes from its paragraph (`plan_paragraph`).
                block if block.float().is_some() && crate::hidden::gone(&self.lines.hidden, block.id()) => {
                    let oi = orig.changed_from(oi);
                    first = Some(first.map_or(oi, |f| f.min(oi)));
                }
                PBlock::Image(PImage { sole_content: true, host_key, .. }) | PBlock::Table(PTable { sole_content: true, host_key, .. }) => {
                    ov.drop.insert(host_key.clone());
                    first = Some(first.map_or(oi, |f| f.min(oi)));
                }
                PBlock::Image(_) | PBlock::Table(_) => {
                    return Err(diag::unsupported(format!(
                        "removing {} is not supported in HWPX: only a top-level picture or table that is the sole content of its paragraph, with no page break, can be removed",
                        block.id()
                    )));
                }
                // A paragraph that a join removed (record 412). The paragraphs after it with the same `hp:p` id renumber
                // (`verify::removal_shifts`).
                PBlock::Para(paragraph) if self.leaves_nothing(&orig.part, paragraph) => {
                    ov.drop.insert(paragraph.key.clone());
                    first = Some(first.map_or(oi, |f| f.min(oi)));
                }
                other => return Err(diag::unsupported(format!("removing block {} is not supported in HWPX", other.id()))),
            }
        }
        let mut changed = first.is_some();
        let mut last_orig: Option<usize> = None;
        // A new carrier folded into the host of the new object that follows it.
        let mut carried: Option<&Paragraph> = None;
        for (ai, ab) in art.blocks.iter().enumerate() {
            let id = block_id(ab);
            let carrier = carried.take();
            match orig_pos.get(id) {
                Some(&oi) => {
                    // A floating object is written inside its paragraph.
                    if orig.blocks[oi].float().is_none() {
                        if last_orig.map(|prev| oi <= prev).unwrap_or(false) {
                            return Err(diag::unsupported("reordering blocks is not supported in HWPX"));
                        }
                        last_orig = Some(oi);
                    }
                    if self.plan_block(&orig.blocks[oi], ab, ov, ids)? {
                        changed = true;
                        let oi = orig.changed_from(oi);
                        first = Some(first.map_or(oi, |f| f.min(oi)));
                    }
                }
                None => {
                    // The carrier of an object's page break shares its element with the object, so nothing can go between them.
                    if let Some(prev) = last_orig {
                        if matches!(&orig.blocks[prev], PBlock::Para(p) if p.page_break_carrier) {
                            return Err(diag::unsupported("a block cannot be inserted between a page break carrier and the picture or table of its paragraph in HWPX"));
                        }
                    }
                    changed = true;
                    let boundary = last_orig.unwrap_or(0);
                    first = Some(first.map_or(boundary, |f| f.min(boundary)));
                    match carrier_fold(orig, &orig_pos, &art.blocks, ai, self.lines) {
                        Some(Fold::NewObject(p)) => {
                            carried = Some(p);
                            continue;
                        }
                        Some(Fold::ExistingHost(host_key, value)) => {
                            ov.set_attr(host_key, "pageBreak", value);
                            continue;
                        }
                        None => {}
                    }
                    let bytes = self.new_block(ab, carrier, ids)?;
                    match last_orig {
                        Some(prev) => ov.after.entry(orig.blocks[prev].host_key().to_string()).or_default().push(bytes),
                        None => match orig.blocks.iter().find(|b| art_ids.contains(b.id())) {
                            Some(head) => ov.before.entry(head.host_key().to_string()).or_default().push(bytes),
                            None => ov.append.entry(orig.key.clone()).or_default().push(bytes),
                        },
                    }
                }
            }
        }
        Ok((changed, first))
    }

    /// A new block. `carrier` is the new paragraph that carries the page break of a new picture or table.
    fn new_block(&mut self, block: &FlowBlock, carrier: Option<&Paragraph>, ids: &mut Ids) -> DltResult<Vec<u8>> {
        match block {
            FlowBlock::Paragraph(p) => self.new_paragraph(p, &paragraph_line(p, None, self.lines).map_err(diag::unsupported)?, ids),
            FlowBlock::Table(t) => self.new_table_paragraph(t, carrier, ids),
            FlowBlock::Image(n) => self.image_paragraph(n, carrier, ids),
            FlowBlock::Opaque { .. } => Err(diag::unsupported("inserting opaque blocks is not supported in HWPX")),
        }
    }

    /// The paragraph shape id and the `styleIDRef` attribute that read back as the format and style of `p`.
    fn paragraph_shape(&mut self, p: &Paragraph, line: &NativeLine) -> DltResult<(u32, String)> {
        let base_para = match p.style_ref.as_deref().and_then(|name| self.header.style_by_name(name)) {
            Some(style) => self.header.para_pr(style.para_pr).ok_or_else(|| diag::malformed("style without paraPr"))?,
            None => self.base_para()?,
        };
        let mut ov = Overrides::default();
        if let Some(head) = self.lines.lists.heads.get(&p.id) {
            head.write(base_para, &mut ov).map_err(diag::unsupported)?;
        }
        let para_id = self.hplan.para_pr_from(self.hxml, base_para, ov, &p.format, Some(line)).map_err(diag::malformed)?;
        // Without a style reference the attribute is omitted, so a reparse reads `None` again.
        let style_attr = match &p.style_ref {
            Some(name) => {
                let id = self
                    .header
                    .style_by_name(name)
                    .ok_or_else(|| diag::unsupported(format!("unknown style {name}")))?
                    .id;
                format!(" styleIDRef=\"{id}\"")
            }
            None => String::new(),
        };
        Ok((para_id, style_attr))
    }

    /// Shape id, `styleIDRef` attribute and `pageBreak` value of the host `hp:p` of a new picture or table. With a
    /// carrier the host takes the carrier's shape and break, which the reader gives back to the carrier; without one
    /// the host starts no page.
    fn object_host(&mut self, id: &str, carrier: Option<&Paragraph>) -> DltResult<(u32, String, &'static str)> {
        let line = new_host_line(id, carrier, self.header, self.lines)?;
        match carrier {
            Some(p) => {
                let (para_id, style_attr) = self.paragraph_shape(p, &line)?;
                Ok((para_id, style_attr, page_break_value(None, true)))
            }
            None => {
                let base = self.base_para()?;
                let format = ParagraphFormat { page_break_before: false, ..base.format.clone() };
                let para_id = self.hplan.para_pr_for(self.hxml, base, &format, Some(&line)).map_err(diag::malformed)?;
                Ok((para_id, String::new(), page_break_value(None, false)))
            }
        }
    }

    fn new_paragraph(&mut self, p: &Paragraph, line: &NativeLine, ids: &mut Ids) -> DltResult<Vec<u8>> {
        let (para_id, style_attr) = self.paragraph_shape(p, line)?;
        let base_char = match p.style_ref.as_deref().and_then(|name| self.header.style_by_name(name)) {
            Some(style) => self.header.char_pr(style.char_pr).ok_or_else(|| diag::malformed("style without charPr"))?,
            None => self.base_char()?,
        };
        // An object or a hidden item that Enter moved here from the paragraph before (record 412), written as the file had it;
        // its bytes go inside `hp:t` (a tab, a line break) or straight inside `hp:run` (`Item::Raw`).
        let raw = |in_t: bool, bytes: Vec<u8>| -> DltResult<Item> {
            Ok(if in_t { Item::TAtom(String::from_utf8(bytes).map_err(|e| diag::malformed(e.to_string()))?) } else { Item::Raw(bytes) })
        };
        let placed = self.hidden.get(&p.id).cloned().unwrap_or_default();
        let mut hidden = crate::hidden::cuts(p, &placed).into_iter().zip(placed).peekable();
        let mut slots: Vec<Slot<'_>> = Vec::new();
        for (index, run) in p.runs.iter().enumerate() {
            if run.protected {
                let Some(piece) = self.moved_atoms.get(&run.id) else {
                    return Err(diag::unsupported("inline objects can only be inserted as separate blocks in HWPX"));
                };
                let cp = self.hplan.char_pr_for(self.hxml, self.header, base_char, &run.style).map_err(diag::malformed)?;
                cut_text(&mut slots, &mut hidden, index, "", cp);
                slots.push(Slot::Shown(cp, raw(piece.in_t, piece.bytes.clone())?));
                continue;
            }
            if run.text.is_empty() {
                continue;
            }
            if run.text.contains(TAB_CHAR) || run.text.contains(LINE_BREAK_CHAR) {
                return Err(diag::unsupported("tab and line-break characters cannot be inserted as text in HWPX"));
            }
            let cp = if let Some(edit) = self.lines.chars.get(&run.id) {
                self.edited_char(*edit, base_char.id, run, None)?
            } else {
                let shapes: Vec<&PCharPr> = self.header.char_prs.iter().collect();
                self.spaced_char(base_char, &shapes, &run.style, &run.text)?
            };
            cut_text(&mut slots, &mut hidden, index, &run.text, cp);
        }
        slots.extend(hidden.map(|(_, placed)| Slot::Hidden(placed)));
        // An empty paragraph keeps the shape of its empty run (Enter at a paragraph's end, record 412).
        let empty = match p.runs.first() {
            Some(run) if slots.is_empty() && self.lines.chars.contains_key(&run.id) => self.edited_char(self.lines.chars[&run.id], base_char.id, run, None)?,
            Some(run) if !slots.iter().any(|slot| matches!(slot, Slot::Shown(..))) => {
                self.hplan.char_pr_for(self.hxml, self.header, base_char, &run.style).map_err(diag::malformed)?
            }
            _ => base_char.id,
        };
        let hidden_bytes = &self.hidden_bytes;
        let runs = group_items(settle_slots(slots, empty, |h| {
            raw(h.in_t, hidden_bytes.get(&h.key).cloned().ok_or_else(|| diag::malformed("hidden item without bytes"))?)
        })?);
        let body = if runs.is_empty() {
            format!("<hp:run charPrIDRef=\"{}\"/>", empty)
        } else {
            runs.iter()
                .map(|run| {
                    // Text and the moved tabs and line breaks (their bytes in `Item::TAtom`) share `hp:t`; a moved object
                    // (`Item::Raw`) stands in `hp:run`.
                    let mut out = format!("<hp:run charPrIDRef=\"{}\">", run.char_pr);
                    let mut t_open = false;
                    for item in &run.items {
                        match item {
                            Item::Text(_) | Item::TAtom(_) if !t_open => {
                                out.push_str("<hp:t>");
                                t_open = true;
                            }
                            Item::Raw(_) | Item::RAtom(_) if t_open => {
                                out.push_str("</hp:t>");
                                t_open = false;
                            }
                            _ => {}
                        }
                        match item {
                            Item::Text(text) => out.push_str(&esc_text(text)?),
                            Item::TAtom(bytes) => out.push_str(bytes),
                            Item::Raw(bytes) => out.push_str(std::str::from_utf8(bytes).map_err(|e| e.to_string())?),
                            Item::RAtom(_) => return Err("an object of the file cannot be written by its anchor in a new paragraph".to_owned()),
                        }
                    }
                    if t_open {
                        out.push_str("</hp:t>");
                    }
                    out.push_str("</hp:run>");
                    Ok(out)
                })
                .collect::<Result<String, String>>()
                .map_err(designllm_contracts::DltError::invalid)?
        };
        let id = ids.take();
        let break_attr = page_break_value(None, p.format.page_break_before);
        Ok(format!(
            "<hp:p id=\"{id}\" paraPrIDRef=\"{para_id}\"{style_attr} pageBreak=\"{break_attr}\" columnBreak=\"0\" merged=\"0\">{body}</hp:p>"
        )
        .into_bytes())
    }

    fn image_paragraph(&mut self, node: &Node, carrier: Option<&Paragraph>, ids: &mut Ids) -> DltResult<Vec<u8>> {
        let asset = node.asset.as_ref().ok_or_else(|| diag::unsupported("image block without an asset"))?;
        let bin = self.asset_bin(asset)?;
        let w = to_hu(node.bounds.width)?;
        let h = to_hu(node.bounds.height)?;
        let para_id = ids.take();
        let pic_id = ids.take();
        let inst_id = ids.take();
        let base_char = self.base_char()?.id;
        let (host_para, style_attr, break_attr) = self.object_host(&node.id, carrier)?;
        let pic = format!(
            "<hp:pic id=\"{pic_id}\" zOrder=\"0\" numberingType=\"PICTURE\" textWrap=\"TOP_AND_BOTTOM\" textFlow=\"BOTH_SIDES\" lock=\"0\" dropcapstyle=\"None\" href=\"\" groupLevel=\"0\" instid=\"{inst_id}\" reverse=\"0\"><hp:offset x=\"0\" y=\"0\"/><hp:orgSz width=\"{w}\" height=\"{h}\"/><hp:curSz width=\"0\" height=\"0\"/><hp:flip horizontal=\"0\" vertical=\"0\"/><hp:rotationInfo angle=\"0\" centerX=\"{cx}\" centerY=\"{cy}\" rotateimage=\"1\"/><hp:renderingInfo><hc:transMatrix e1=\"1\" e2=\"0\" e3=\"0\" e4=\"0\" e5=\"1\" e6=\"0\"/><hc:scaMatrix e1=\"1\" e2=\"0\" e3=\"0\" e4=\"0\" e5=\"1\" e6=\"0\"/><hc:rotMatrix e1=\"1\" e2=\"0\" e3=\"0\" e4=\"0\" e5=\"1\" e6=\"0\"/></hp:renderingInfo><hc:img binaryItemIDRef=\"{bin}\" bright=\"0\" contrast=\"0\" effect=\"REAL_PIC\" alpha=\"0\"/><hp:imgRect><hc:pt0 x=\"0\" y=\"0\"/><hc:pt1 x=\"{w}\" y=\"0\"/><hc:pt2 x=\"{w}\" y=\"{h}\"/><hc:pt3 x=\"0\" y=\"{h}\"/></hp:imgRect><hp:imgClip left=\"0\" right=\"{w}\" top=\"0\" bottom=\"{h}\"/><hp:inMargin left=\"0\" right=\"0\" top=\"0\" bottom=\"0\"/><hp:imgDim dimwidth=\"{w}\" dimheight=\"{h}\"/><hp:effects/><hp:sz width=\"{w}\" widthRelTo=\"ABSOLUTE\" height=\"{h}\" heightRelTo=\"ABSOLUTE\" protect=\"0\"/><hp:pos treatAsChar=\"1\" affectLSpacing=\"0\" flowWithText=\"1\" allowOverlap=\"0\" holdAnchorAndSO=\"0\" vertRelTo=\"PARA\" horzRelTo=\"COLUMN\" vertAlign=\"TOP\" horzAlign=\"LEFT\" vertOffset=\"0\" horzOffset=\"0\"/><hp:outMargin left=\"0\" right=\"0\" top=\"0\" bottom=\"0\"/></hp:pic>",
            cx = w / 2,
            cy = h / 2,
        );
        Ok(format!(
            "<hp:p id=\"{para_id}\" paraPrIDRef=\"{host_para}\"{style_attr} pageBreak=\"{break_attr}\" columnBreak=\"0\" merged=\"0\"><hp:run charPrIDRef=\"{base_char}\">{pic}</hp:run></hp:p>"
        )
        .into_bytes())
    }

    fn new_table(&mut self, t: &Table, carrier: Option<&Paragraph>, ids: &mut Ids) -> DltResult<Vec<u8>> {
        let col_count = t.column_widths.len();
        if col_count == 0 {
            return Err(diag::unsupported("a table needs at least one column"));
        }
        let widths: Vec<i64> = t.column_widths.iter().map(|w| to_hu(*w)).collect::<DltResult<_>>()?;
        let border = self.header.border_fill_ids.first().copied().ok_or_else(|| diag::malformed("header has no borderFill"))?;

        // Grid placement with row and column spans; a cell's anchor is its top-left grid position.
        let mut occupied: Vec<Vec<bool>> = Vec::new();
        let mut placed: Vec<(usize, usize, usize, usize, usize, usize)> = Vec::new(); // (row index, cell index, col, row, cs, rs)
        for (r, row) in t.rows.iter().enumerate() {
            while occupied.len() <= r {
                occupied.push(vec![false; col_count]);
            }
            let mut c = 0usize;
            for (ci, cell) in row.iter().enumerate() {
                while c < col_count && occupied[r][c] {
                    c += 1;
                }
                let cs = cell.column_span.max(1) as usize;
                let rs = cell.row_span.max(1) as usize;
                if c + cs > col_count {
                    return Err(diag::unsupported("table cell spans beyond the table columns"));
                }
                for rr in r..r + rs {
                    while occupied.len() <= rr {
                        occupied.push(vec![false; col_count]);
                    }
                    for cc in c..c + cs {
                        occupied[rr][cc] = true;
                    }
                }
                placed.push((r, ci, c, r, cs, rs));
                c += cs;
            }
        }
        let total_rows = occupied.len().max(t.rows.len());
        let table_width: i64 = widths.iter().sum();
        let table_height = total_rows as i64 * GENERATED_ROW_HU;
        let table_id = ids.take();

        let mut rows_xml: Vec<String> = vec![String::new(); total_rows];
        for (r, ci, c, _, cs, rs) in placed {
            let cell = &t.rows[r][ci];
            let w: i64 = widths[c..c + cs].iter().sum();
            let h = rs as i64 * GENERATED_ROW_HU;
            let cell_xml = self.generated_cell(cell, &t.id, carrier, (c, r, cs, rs), (w, h), None, ids)?;
            rows_xml[r].push_str(&cell_xml);
        }
        let trs: String = rows_xml.iter().map(|r| format!("<hp:tr>{r}</hp:tr>")).collect();
        Ok(format!(
            "<hp:tbl id=\"{table_id}\" zOrder=\"0\" numberingType=\"TABLE\" textWrap=\"TOP_AND_BOTTOM\" textFlow=\"BOTH_SIDES\" lock=\"0\" dropcapstyle=\"None\" pageBreak=\"CELL\" repeatHeader=\"0\" rowCnt=\"{total_rows}\" colCnt=\"{col_count}\" cellSpacing=\"0\" borderFillIDRef=\"{border}\" noAdjust=\"0\"><hp:sz width=\"{table_width}\" widthRelTo=\"ABSOLUTE\" height=\"{table_height}\" heightRelTo=\"ABSOLUTE\" protect=\"0\"/><hp:pos treatAsChar=\"1\" affectLSpacing=\"0\" flowWithText=\"1\" allowOverlap=\"0\" holdAnchorAndSO=\"0\" vertRelTo=\"PARA\" horzRelTo=\"COLUMN\" vertAlign=\"TOP\" horzAlign=\"LEFT\" vertOffset=\"0\" horzOffset=\"0\"/><hp:outMargin left=\"{TABLE_MARGIN_HU}\" right=\"{TABLE_MARGIN_HU}\" top=\"{TABLE_MARGIN_HU}\" bottom=\"{TABLE_MARGIN_HU}\"/><hp:inMargin left=\"{CELL_MARGIN_HU}\" right=\"{CELL_MARGIN_HU}\" top=\"{CELL_MARGIN_HU}\" bottom=\"{CELL_MARGIN_HU}\"/>{trs}</hp:tbl>"
        )
        .into_bytes())
    }

    /// The `hp:tc` element of a generated cell: its paragraphs, its grid position `(column, row, column span, row span)`
    /// and its size `(width, height)` in HWPUNIT. `table_id` and `carrier` seed a paragraph when the cell has none.
    fn generated_cell(
        &mut self,
        cell: &TableCell,
        table_id: &str,
        carrier: Option<&Paragraph>,
        (c, r, cs, rs): (usize, usize, usize, usize),
        (w, h): (i64, i64),
        border: Option<u32>,
        ids: &mut Ids,
    ) -> DltResult<String> {
        let border = match border {
            Some(border) => border,
            None => self.header.border_fill_ids.first().copied().ok_or_else(|| diag::malformed("header has no borderFill"))?,
        };
        let mut paras = String::new();
        for block in &cell.blocks {
            paras.push_str(&String::from_utf8_lossy(&self.new_block(block, None, ids)?));
        }
        // The cell's own vertical alignment. An unset cell is written `TOP`, which reads back as unset; the reader maps
        // only `CENTER` and `BOTTOM`, so the written file and the model agree.
        let valign = match cell.vertical_align.as_deref() {
            Some("center") => "CENTER",
            Some("bottom") => "BOTTOM",
            _ => "TOP",
        };
        if paras.is_empty() {
            // A raw snapshot lacks the insertion-time predecessor (later inserts can change its
            // neighbor). Its host plan, or style 0 for an unplanned host, seeds the missing paragraph.
            let line = new_host_line(table_id, carrier, self.header, self.lines)?;
            paras.push_str(&String::from_utf8_lossy(&self.new_paragraph(&empty_paragraph(), &line.inherited(), ids)?));
        }
        Ok(format!(
            "<hp:tc name=\"\" header=\"0\" hasMargin=\"0\" protect=\"0\" editable=\"0\" dirty=\"0\" borderFillIDRef=\"{border}\"><hp:subList id=\"\" textDirection=\"HORIZONTAL\" lineWrap=\"BREAK\" vertAlign=\"{valign}\" linkListIDRef=\"0\" linkListNextIDRef=\"0\" textWidth=\"0\" textHeight=\"0\" hasTextRef=\"0\" hasNumRef=\"0\">{paras}</hp:subList><hp:cellAddr colAddr=\"{c}\" rowAddr=\"{r}\"/><hp:cellSpan colSpan=\"{cs}\" rowSpan=\"{rs}\"/><hp:cellSz width=\"{w}\" height=\"{h}\"/><hp:cellMargin left=\"{CELL_MARGIN_HU}\" right=\"{CELL_MARGIN_HU}\" top=\"{CELL_MARGIN_HU}\" bottom=\"{CELL_MARGIN_HU}\"/></hp:tc>"
        ))
    }

    /// A generated table inside a cell paragraph (a nested table keeps its own host paragraph).
    fn new_table_paragraph(&mut self, t: &Table, carrier: Option<&Paragraph>, ids: &mut Ids) -> DltResult<Vec<u8>> {
        let table = self.new_table(t, carrier, ids)?;
        let para_id = ids.take();
        let base_char = self.base_char()?.id;
        let (host_para, style_attr, break_attr) = self.object_host(&t.id, carrier)?;
        Ok(format!(
            "<hp:p id=\"{para_id}\" paraPrIDRef=\"{host_para}\"{style_attr} pageBreak=\"{break_attr}\" columnBreak=\"0\" merged=\"0\"><hp:run charPrIDRef=\"{base_char}\">{}</hp:run></hp:p>",
            String::from_utf8_lossy(&table)
        )
        .into_bytes())
    }
}

/// How a new page-break carrier is saved instead of an `hp:p` of its own.
enum Fold<'a> {
    /// On the host of the new picture or table after it, which the carrier gives its shape and break.
    NewObject(&'a Paragraph),
    /// As `pageBreak` (this value) on the host (this key) of the existing picture or table after it.
    ExistingHost(&'a str, &'static str),
}

/// The fold of block `index` of a target section, when it is a new page-break carrier
/// (`designllm_flow::is_page_break_carrier`, not a block of the source): the object's break, kept on the object's
/// host `hp:p`, as the reader takes it back (`section::carrier_of`). `orig_pos` gives the source index of each source
/// block id.
fn carrier_fold<'a>(orig: &'a PSection, orig_pos: &HashMap<&str, usize>, blocks: &'a [FlowBlock], index: usize, lines: &NativeLines) -> Option<Fold<'a>> {
    let FlowBlock::Paragraph(p) = blocks.get(index)? else { return None };
    if orig_pos.contains_key(p.id.as_str()) || !designllm_flow::is_page_break_carrier(blocks, index) {
        return None;
    }
    match orig_pos.get(block_id(&blocks[index + 1])) {
        None => Some(Fold::NewObject(p)),
        Some(&oi) => existing_host_break(&orig.blocks[oi], p, lines).map(|value| Fold::ExistingHost(orig.blocks[oi].host_key(), value)),
    }
}

/// Carriers that have no `hp:p` of their own in the saved file: the carriers of the source, and the new carriers that
/// the save folds into an object's host. They are not preview lines (the writer and the verification both take the
/// preview text with these), and the HWPX layout gives them no line (`designllm_flow::LayoutOptions`).
pub fn folded_carriers<'a>(sections: &'a [PSection], target: &'a FlowDocument, lines: &NativeLines) -> HashSet<&'a str> {
    let mut ids = crate::section::carrier_ids(sections);
    for (orig, section) in sections.iter().zip(&target.sections) {
        let orig_pos: HashMap<&str, usize> = orig.blocks.iter().enumerate().map(|(i, b)| (b.id(), i)).collect();
        for (index, block) in section.blocks.iter().enumerate() {
            if carrier_fold(orig, &orig_pos, &section.blocks, index, lines).is_some() {
                ids.insert(block_id(block));
            }
        }
    }
    ids
}

/// The `pageBreak` value that folds the new carrier `p` into the host of an existing picture or table, when the host
/// has no break and a break on it reads back as `p` (`section::HostShape`). Folding a carrier of another shape would
/// change the object's paragraph shape, which the model does not show, so such a carrier keeps an `hp:p` of its own.
fn existing_host_break(object: &PBlock, p: &Paragraph, lines: &NativeLines) -> Option<&'static str> {
    let shape = match object {
        PBlock::Table(t) => t.host_shape.as_ref()?,
        PBlock::Image(i) => i.host_shape.as_ref()?,
        _ => return None,
    };
    let line = paragraph_line(p, None, lines).ok()?;
    let matches = shape.uniform_line && shape.line == line && format_eq(&shape.format, &p.format)
        && shape.format.line_spacing == p.format.line_spacing && shape.style_ref == p.style_ref;
    matches.then(|| page_break_value(shape.page_break_attr.as_deref(), true))
}

fn empty_paragraph() -> Paragraph {
    Paragraph {
        id: String::new(),
        runs: Vec::new(),
        style_ref: None,
        format: ParagraphFormat::default(),
    }
}

/// Preview text policy: one line per top-level paragraph, CRLF after each line, atoms omitted. The carrier
/// paragraphs (`carriers`, the ids from `folded_carriers`) are not lines: they hold no text of their own.
pub fn preview_text(doc: &FlowDocument, carriers: &HashSet<&str>) -> String {
    let mut out = String::new();
    for section in &doc.sections {
        for block in &section.blocks {
            if let FlowBlock::Paragraph(p) = block {
                if carriers.contains(p.id.as_str()) {
                    continue;
                }
                out.push_str(&crate::text::plain_text(&p.runs));
                out.push_str("\r\n");
            }
        }
    }
    out
}

fn inject_into_first_run(para_bytes: &mut Vec<u8>, lead: &[u8]) -> DltResult<()> {
    let s = std::str::from_utf8(para_bytes).map_err(|e| diag::malformed(e.to_string()))?;
    let start = s
        .find("<hp:run ")
        .or_else(|| s.find("<hp:run>"))
        .ok_or_else(|| diag::malformed("generated block has no hp:run"))?;
    let gt = start + s[start..].find('>').ok_or_else(|| diag::malformed("unclosed hp:run start tag"))?;
    let lead_str = std::str::from_utf8(lead).map_err(|e| diag::malformed(e.to_string()))?;
    let mut out = String::with_capacity(s.len() + lead_str.len() + 9);
    if s.as_bytes()[gt - 1] == b'/' {
        out.push_str(&s[..gt - 1]);
        out.push('>');
        out.push_str(lead_str);
        out.push_str("</hp:run>");
        out.push_str(&s[gt + 1..]);
    } else {
        out.push_str(&s[..gt + 1]);
        out.push_str(lead_str);
        out.push_str(&s[gt + 1..]);
    }
    *para_bytes = out.into_bytes();
    Ok(())
}

/// Keeps `hp:secPr` (and its adjacent `hp:ctrl`) at the start of the section's first `hp:p/hp:run`
/// when a block is inserted before `orig.blocks[0]` or `orig.blocks[0]` is removed.
fn relocate_section_head(
    xml: &Xml<'_>,
    orig: &PSection,
    art: &Section,
    ov: &mut Overrides,
    default_char_pr: u32,
    lines: &NativeLines,
) -> DltResult<bool> {
    let Some(orig_first) = orig.blocks.first() else { return Ok(false) };
    // Refused whether or not the section leads with its head: a section part needs a paragraph.
    let Some(art_first) = art.blocks.first() else {
        return Err(diag::unsupported("removing every block of a section is not supported in HWPX"));
    };
    let Some(orig_node) = xml.node(orig_first.host_key()) else { return Ok(false) };
    let Some((sec_pr, opt_ctrl)) = leading_section_head(orig_node) else { return Ok(false) };
    // A new carrier folded into the existing object after it writes no `hp:p`: that object's host leads the section.
    let orig_pos: HashMap<&str, usize> = orig.blocks.iter().enumerate().map(|(i, b)| (b.id(), i)).collect();
    let art_first = match carrier_fold(orig, &orig_pos, &art.blocks, 0, lines) {
        Some(Fold::ExistingHost(..)) => &art.blocks[1],
        _ => art_first,
    };
    if block_id(art_first) == orig_first.id() {
        return Ok(false);
    }

    let sec_pr_key = xml.key(sec_pr).ok_or_else(|| diag::malformed("secPr without anchor"))?.to_string();
    let mut sec_pr_ov = Overrides::default();
    let page_keys: Vec<(String, String)> = ov
        .attrs
        .keys()
        .filter(|(k, _)| k == &orig.page_key || Some(k.as_str()) == orig.margin_key.as_deref())
        .cloned()
        .collect();
    for key in page_keys {
        if let Some(val) = ov.attrs.remove(&key) {
            sec_pr_ov.attrs.insert(key, val);
        }
    }
    let mut head_bytes = render_key(xml, &sec_pr_key, &sec_pr_ov).map_err(diag::malformed)?;
    ov.drop.insert(sec_pr_key);
    if let Some(ctrl) = opt_ctrl {
        let ctrl_key = xml.key(ctrl).ok_or_else(|| diag::malformed("ctrl without anchor"))?.to_string();
        head_bytes.extend_from_slice(xml.raw(ctrl).as_bytes());
        ov.drop.insert(ctrl_key);
    }

    if let Some(target_orig) = orig.blocks.iter().find(|b| b.id() == block_id(art_first)) {
        if matches!(target_orig, PBlock::Opaque(_)) {
            return Err(diag::unsupported("a non-paragraph block cannot become the first block of a section with section properties"));
        }
        let target_key = target_orig.host_key();
        if let Some(runs) = ov.regen.get_mut(target_key) {
            if let Some(first_run) = runs.first_mut() {
                first_run.items.insert(0, Item::Raw(head_bytes));
            } else {
                let char_pr = match target_orig {
                    PBlock::Para(p) => p.base_char_pr,
                    _ => default_char_pr,
                };
                runs.push(InlineRun { char_pr, items: vec![Item::Raw(head_bytes)] });
            }
        } else {
            let target_node = xml.node(target_key).ok_or_else(|| diag::malformed("target block anchor lost"))?;
            if let Some(run_node) = child_el(target_node, NS_HP, "run") {
                let run_key = xml.key(run_node).ok_or_else(|| diag::malformed("run without anchor"))?.to_string();
                ov.prepend.entry(run_key).or_default().insert(0, head_bytes);
            } else {
                let char_pr = match target_orig {
                    PBlock::Para(p) => p.base_char_pr,
                    _ => default_char_pr,
                };
                let mut wrapped = format!("<hp:run charPrIDRef=\"{char_pr}\">").into_bytes();
                wrapped.extend_from_slice(&head_bytes);
                wrapped.extend_from_slice(b"</hp:run>");
                ov.prepend.entry(target_key.to_string()).or_default().insert(0, wrapped);
            }
        }
    } else {
        let art_ids: HashSet<&str> = art.blocks.iter().map(block_id).collect();
        let slot = match orig.blocks.iter().find(|b| art_ids.contains(b.id())) {
            Some(surviving) => ov.before.get_mut(surviving.host_key()).and_then(|v| v.first_mut()),
            None => ov.append.get_mut(&orig.key).and_then(|v| v.first_mut()),
        };
        let target_bytes = slot.ok_or_else(|| diag::malformed("inserted leading block missing from plan"))?;
        inject_into_first_run(target_bytes, &head_bytes)?;
    }
    Ok(true)
}

/// Encodes `target` as a same-format HWPX package derived from `original`. `figure_targets` maps the
/// pictures that a figure link may update to the render hash the link names. When no part changes, the
/// original bytes are the output, so an unedited save is byte-identical to its source.
pub fn encode(
    original: Vec<u8>,
    target: &FlowDocument,
    lines: &NativeLines,
    assets: &dyn AssetStore,
    figure_targets: &BTreeMap<String, String>,
) -> DltResult<Written> {
    let mut pkg = package::open(&original)?;
    let (edits, diagnostics) = {
        let mut loaded = doc::load_package(&pkg, assets)?;
        crate::native::rename(&mut loaded, &lines.aliases);
        plan_and_render(&pkg, &loaded, &lines.with_source_metrics(target, &loaded), lines, assets, figure_targets)?
    };
    let mut changed = false;
    for edit in edits {
        match edit {
            Edit::Set(name, bytes) => {
                changed |= !pkg.has_part(&name) || pkg.part(&name)? != bytes.as_slice();
                pkg.set_part(&name, bytes)?;
            }
            Edit::Remove(name) => {
                changed = true;
                pkg.remove_part(&name)?;
            }
        }
    }
    if !changed {
        return Ok(Written { bytes: original, diagnostics });
    }
    let bytes = pkg.encode()?;
    Ok(Written { bytes, diagnostics })
}

/// A tab, line break or inline object that moved to another paragraph: whether it goes inside `hp:t`, its bytes as the file
/// has them (for a new paragraph), and its anchor key (for a paragraph of the file).
struct MovedPiece {
    in_t: bool,
    bytes: Vec<u8>,
    key: String,
}

/// The tabs, line breaks and inline objects of `orig`, body and cells, that the target has in another paragraph than the
/// file's (Enter before them, or a join that brought them to the paragraph before, record 412): run id to the object.
fn moved_atoms(xml: &Xml<'_>, orig: &PSection, art: &Section) -> DltResult<HashMap<String, MovedPiece>> {
    fn file_paragraphs<'b>(blocks: &'b [PBlock], out: &mut Vec<&'b PPara>) {
        for block in blocks {
            match block {
                PBlock::Para(p) => out.push(p),
                PBlock::Table(t) => t.rows.iter().flatten().for_each(|cell| file_paragraphs(&cell.blocks, out)),
                _ => {}
            }
        }
    }
    fn paragraphs<'b>(blocks: &'b [FlowBlock], out: &mut Vec<&'b Paragraph>) {
        for block in blocks {
            match block {
                FlowBlock::Paragraph(p) => out.push(p),
                FlowBlock::Table(t) => t.rows.iter().flatten().for_each(|cell| paragraphs(&cell.blocks, out)),
                _ => {}
            }
        }
    }
    let mut file = Vec::new();
    file_paragraphs(&orig.blocks, &mut file);
    let mut owners: HashMap<String, (&str, &PAtom)> = HashMap::new();
    for p in file {
        for (index, atom) in p.runs.iter().enumerate().filter(|(_, run)| run.protected).map(|(index, _)| index).zip(&p.atoms) {
            owners.insert(crate::section::flow_run_id(&p.id, index), (p.id.as_str(), atom));
        }
    }
    let mut target = Vec::new();
    paragraphs(&art.blocks, &mut target);
    let mut moved = HashMap::new();
    for p in target {
        for run in p.runs.iter().filter(|run| run.protected) {
            let Some((owner, atom)) = owners.get(&run.id) else { continue };
            if *owner == p.id {
                continue;
            }
            let bytes = render_key(xml, &atom.key, &Overrides::default()).map_err(diag::malformed)?;
            moved.insert(run.id.clone(), MovedPiece { in_t: atom.in_t, bytes, key: atom.key.clone() });
        }
    }
    Ok(moved)
}

fn plan_and_render(
    pkg: &Package,
    loaded: &Loaded,
    target: &FlowDocument,
    lines: &NativeLines,
    assets: &dyn AssetStore,
    figure_targets: &BTreeMap<String, String>,
) -> DltResult<(Vec<Edit>, Vec<Diagnostic>)> {
    if target.sections.len() != loaded.sections.len() {
        return Err(diag::unsupported("adding or removing sections is not supported in HWPX"));
    }
    let header_src = std::str::from_utf8(pkg.part(HEADER)?).map_err(|e| diag::malformed(e.to_string()))?;
    let hxml = Xml::parse(header_src).map_err(diag::malformed)?;
    let mut hplan = HeaderPlan::new(&hxml, &loaded.header).map_err(diag::malformed)?;
    hplan.lists = lines.lists.definitions().map_err(diag::unsupported)?;
    let mut planner = Planner {
        assets,
        loaded,
        header: &loaded.header,
        lines,
        part: String::new(),
        hxml: &hxml,
        hplan,
        header_changed: false,
        manifest_adds: Vec::new(),
        new_bins: Vec::new(),
        planned_assets: Vec::new(),
        figure_targets,
        moved_atoms: HashMap::new(),
        hidden: HashMap::new(),
        hidden_bytes: HashMap::new(),
    };
    let target = &*crate::floats::settled(&loaded.sections, target, &lines.hidden);
    planner.plan_styles(target)?;

    struct SectionWork {
        part: String,
        ov: Overrides,
        first: Option<usize>,
        changed: bool,
    }
    let mut works: Vec<SectionWork> = Vec::new();
    let mut diagnostics = Vec::new();
    for (orig, art) in loaded.sections.iter().zip(&target.sections) {
        if orig.id != art.id {
            return Err(diag::unsupported("section identity changed"));
        }
        let src = std::str::from_utf8(pkg.part(&orig.part)?).map_err(|e| diag::malformed(e.to_string()))?;
        let xml = Xml::parse(src).map_err(diag::malformed)?;
        let mut ids = Ids(max_numeric_id(&xml) + 1);
        let mut ov = Overrides::default();
        planner.part = orig.part.clone();
        planner.moved_atoms = moved_atoms(&xml, orig, art)?;
        planner.hidden = crate::hidden::placed(orig, &art.blocks, &lines.hidden);
        planner.hidden_bytes = HashMap::new();
        for item in planner.hidden.values().flatten().map(|placed| placed.item).filter(|item| !item.head) {
            planner.hidden_bytes.insert(item.key.clone(), render_key(&xml, &item.key, &Overrides::default()).map_err(diag::malformed)?);
        }
        planner.plan_moved_floats(&xml, orig, art, &mut ids)?;
        let (mut changed, mut first) = planner.plan_section(orig, art, &mut ov, &mut ids)?;
        if !setup_eq(&orig.setup, &art.setup) {
            let page_key = orig.page_key.clone();
            let margin_key = orig.margin_key.clone().ok_or_else(|| diag::malformed("section without hp:margin"))?;
            if orig.setup.size != art.setup.size {
                let (width, height) = (to_hu(art.setup.size.width)?, to_hu(art.setup.size.height)?);
                ov.set_attr(&page_key, "width", width.min(height).to_string());
                ov.set_attr(&page_key, "height", width.max(height).to_string());
                ov.set_attr(&page_key, "landscape", if width > height { "NARROWLY" } else { "WIDELY" });
            }
            // The flow's left, top and bottom margins include the gutter, header and footer distances (as in HWP);
            // the file's own attributes do not.
            let distance = |name: &str| xml.node(&margin_key).and_then(|m| xml.attr_i64(m, name)).unwrap_or(0);
            let left = to_hu(art.setup.margin_left)? - distance("gutter");
            let top = to_hu(art.setup.margin_top)? - distance("header");
            let bottom = to_hu(art.setup.margin_bottom)? - distance("footer");
            if left < 0 || top < 0 || bottom < 0 {
                return Err(diag::unsupported("a margin is smaller than its gutter, header or footer distance"));
            }
            ov.set_attr(&margin_key, "left", left.to_string());
            ov.set_attr(&margin_key, "right", to_hu(art.setup.margin_right)?.to_string());
            ov.set_attr(&margin_key, "top", top.to_string());
            ov.set_attr(&margin_key, "bottom", bottom.to_string());
            changed = true;
            first = Some(0);
        }
        let default_char_pr = planner.base_char()?.id;
        if relocate_section_head(&xml, orig, art, &mut ov, default_char_pr, lines)? {
            changed = true;
            first = Some(0);
        }
        works.push(SectionWork { part: orig.part.clone(), ov, first, changed });
    }

    // Cache policy: an edited paragraph and everything after it in its section lose their
    // line-segment cache. Later sections lose theirs too, because page flow can move.
    let header_changed = planner.header_changed;
    let mut downstream = false;
    for work in works.iter_mut() {
        if header_changed || downstream {
            work.first = Some(0);
        }
        if work.first.is_some() {
            downstream = true;
        }
    }
    let mut dropped = 0usize;
    for (work, orig) in works.iter_mut().zip(&loaded.sections) {
        if let Some(from) = work.first {
            for block in orig.blocks.iter().skip(from) {
                for key in cache_keys(block) {
                    work.ov.drop.insert(key);
                    dropped += 1;
                }
            }
        }
    }
    if dropped > 0 {
        diagnostics.push(diag::info(
            diag::LINESEG_INVALIDATED,
            format!("{dropped} line-segment cache entries removed for edited and downstream paragraphs; layout recomputes on open"),
            None,
        ));
    }

    let mut edits: Vec<Edit> = Vec::new();
    let header_ov = if planner.hplan.has_changes() {
        Some(planner.hplan.finish(&hxml, &loaded.header).map_err(diag::malformed)?)
    } else {
        None
    };
    let header_edited = header_ov.is_some();
    if let Some(ov) = header_ov {
        let bytes = render_part(&hxml, &ov).map_err(diag::malformed)?;
        edits.push(Edit::Set(HEADER.to_string(), bytes));
    }

    let mut any_change = header_edited || !planner.new_bins.is_empty();
    for work in &works {
        if work.changed || !work.ov.is_empty() {
            any_change = true;
            let src = std::str::from_utf8(pkg.part(&work.part)?).map_err(|e| diag::malformed(e.to_string()))?;
            let xml = Xml::parse(src).map_err(diag::malformed)?;
            let bytes = render_part(&xml, &work.ov).map_err(diag::malformed)?;
            edits.push(Edit::Set(work.part.clone(), bytes));
        }
    }

    if !planner.manifest_adds.is_empty() {
        let src = std::str::from_utf8(pkg.part(CONTENT_HPF)?).map_err(|e| diag::malformed(e.to_string()))?;
        let xml = Xml::parse(src).map_err(diag::malformed)?;
        let mut ov = Overrides::default();
        ov.append.insert(loaded.manifest.key.clone(), std::mem::take(&mut planner.manifest_adds));
        let bytes = render_part(&xml, &ov).map_err(diag::malformed)?;
        edits.push(Edit::Set(CONTENT_HPF.to_string(), bytes));
    }
    for (name, bytes) in std::mem::take(&mut planner.new_bins) {
        edits.push(Edit::Set(name, bytes));
    }

    if any_change {
        if pkg.has_part(PREVIEW_TEXT) {
            let carriers = folded_carriers(&loaded.sections, target, lines);
            edits.push(Edit::Set(PREVIEW_TEXT.to_string(), preview_text(target, &carriers).into_bytes()));
            diagnostics.push(diag::info(diag::PREVIEW_TEXT_REGENERATED, "PrvText.txt regenerated from the edited text", None));
        }
        if pkg.has_part(PREVIEW_IMAGE) {
            // Removal is allowed only when no manifest item and no container rootfile names the part.
            let container = std::str::from_utf8(pkg.part(package::CONTAINER)?).map_err(|e| diag::malformed(e.to_string()))?;
            let referenced = loaded.manifest.items.iter().any(|i| i.href == PREVIEW_IMAGE) || container.contains(PREVIEW_IMAGE);
            if referenced {
                return Err(diag::unsupported("PrvImage.png is referenced by the package and cannot be removed safely"));
            }
            edits.push(Edit::Remove(PREVIEW_IMAGE.to_string()));
            diagnostics.push(diag::info(
                diag::PREVIEW_IMAGE_REMOVED,
                "PrvImage.png removed because it no longer describes the edited document",
                None,
            ));
        }
    }
    Ok((edits, diagnostics))
}
