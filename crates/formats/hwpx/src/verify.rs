//! Verification of a saved package. The output is reopened through the same reader as open, and
//! its parts, opaque regions, model, header, manifest, caches, preview parts, unmodeled markup, and
//! figure links are compared with the source and with the target model. A failed check is a
//! blocking diagnostic.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use designllm_contracts::{
    AssetStore, Diagnostic, EMU_PER_HWPUNIT, FigureLink, FlowBlock, FlowDocument, Node, PartFingerprint, PreservationVerification, Table,
};
use designllm_package::parts::{compare_parts, PartState};
use designllm_package::Package;
use serde_json::Value;

use crate::diag;
use crate::doc::{self, Loaded, Region};
use crate::header::{child_els, is_el, paragraph_font_size, restyled_attributes, NativeLine, PHeader, PParaPr, Restyle};
use crate::ops::{all_blocks, new_host_line, paragraph_line, NativeLines};
use crate::package::{self, Role, HEADER, PREVIEW_IMAGE, PREVIEW_TEXT};
use crate::section::{cache_keys, PBlock, PImage, PSection, PTable};
use crate::writer::{format_eq, preview_text};
use crate::xmlx::{declared_namespace_attributes, Xml, NS_HH};

fn strip_ids(value: &mut Value, canonical_single: bool) {
    match value {
        Value::Object(map) => {
            map.remove("id");
            if canonical_single && map.get("line_spacing_percent").and_then(Value::as_u64) == Some(100) {
                map.remove("line_spacing_percent");
            }
            for v in map.values_mut() {
                strip_ids(v, canonical_single);
            }
        }
        Value::Array(items) => {
            for v in items {
                strip_ids(v, canonical_single);
            }
        }
        _ => {}
    }
}

/// Removes `letter_spacing` and the per-class percents that draw it from every style. A run's letter spacing (자간) follows its text's language class, so an edit
/// that changes the class keeps the spacing of the shape the run had (the save keeps that shape), and a document opened
/// before the model held spacing has none. Neither is a difference of the saved file.
fn strip_letter_spacing(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.remove("letter_spacing");
            if let Some(Value::Object(shaping)) = map.get_mut("shaping") {
                if shaping.remove("char_spacing_percent").is_some() && shaping.is_empty() {
                    map.remove("shaping");
                }
            }
            map.values_mut().for_each(strip_letter_spacing);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_letter_spacing),
        _ => {}
    }
}

/// Semantic form of a document: every field except identifiers.
fn normalize(doc: &FlowDocument, canonical_single: bool) -> Value {
    let mut value = serde_json::to_value(doc).unwrap_or(Value::Null);
    strip_ids(&mut value, canonical_single);
    strip_letter_spacing(&mut value);
    // The text columns are read from `hp:colPr`, a protected region, and a document opened before the model held them has none.
    for section in value.get_mut("sections").and_then(Value::as_array_mut).into_iter().flatten() {
        if let Some(Value::Object(setup)) = section.get_mut("setup") {
            setup.remove("columns");
        }
    }
    value
}

/// Where two documents first differ, but for ids and text columns.
pub(crate) fn flow_difference(a: &FlowDocument, b: &FlowDocument) -> Option<String> {
    first_difference(&normalize(a, true), &normalize(b, true), "")
}

/// Path of the first difference between two normalized values, for diagnostics.
fn first_difference(a: &Value, b: &Value, path: &str) -> Option<String> {
    compare_value(a, b, path, false)
}

fn compare_value(a: &Value, b: &Value, path: &str, paragraph: bool) -> Option<String> {
    if a == b {
        return None;
    }
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let keys: BTreeSet<&String> = x.keys().chain(y.keys()).collect();
            for k in keys {
                // `check_glyph_pitches` compares the number and bullet of every paragraph with the shape the file gives it. A
                // document opened before the model held them has none.
                if k == "list" && path.ends_with("/format") {
                    continue;
                }
                match (x.get(k), y.get(k)) {
                    (Some(p), Some(q)) => {
                        if paragraph && k == "runs" && same_visible_runs(p, q) {
                            continue;
                        }
                        let paragraph_value = k == "value" && x.get("type").and_then(Value::as_str) == Some("paragraph")
                            && x.get("type") == y.get("type");
                        if let Some(found) = compare_value(p, q, &format!("{path}/{k}"), paragraph_value) {
                            return Some(found);
                        }
                    }
                    _ => return Some(format!("{path}/{k}")),
                }
            }
            None
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                return Some(format!("{path} (length {} vs {})", x.len(), y.len()));
            }
            x.iter().zip(y).enumerate().find_map(|(i, (p, q))| first_difference(p, q, &format!("{path}[{i}]")))
        }
        _ => Some(path.to_string()),
    }
}

/// Whether two run lists of a paragraph show the same text in the same styles. The file keeps one run per character shape,
/// and neighboring runs of one style are read back as one run, so the split of the model is not compared.
fn same_visible_runs(a: &Value, b: &Value) -> bool {
    let (Some(x), Some(y)) = (a.as_array(), b.as_array()) else { return false };
    visible_runs(x).is_some_and(|runs| Some(runs) == visible_runs(y))
}

// Empty runs are omitted, and neighboring unprotected text of the same style is one run.
fn visible_runs(runs: &[Value]) -> Option<Vec<(String, &Value, bool)>> {
    let mut visible: Vec<(String, &Value, bool)> = Vec::new();
    for run in runs {
        let text = run.get("text")?.as_str()?;
        let style = run.get("style")?;
        let protected = run.get("protected")?.as_bool()?;
        if !protected && text.is_empty() {
            continue;
        }
        match visible.last_mut() {
            Some((prefix, old_style, false)) if !protected && *old_style == style => prefix.push_str(text),
            _ => visible.push((text.to_string(), style, protected)),
        }
    }
    Some(visible)
}

fn region_map(regions: &[Region]) -> BTreeMap<(String, String), String> {
    regions.iter().map(|r| ((r.part.clone(), r.anchor.clone()), r.sha256.clone())).collect()
}

/// Anchor without its occurrence suffix (`…#k` at the end).
pub(crate) fn base_anchor(anchor: &str) -> &str {
    match anchor.rfind('#') {
        Some(i) if anchor[i + 1..].bytes().all(|b| b.is_ascii_digit()) && i + 1 < anchor.len() => &anchor[..i],
        _ => anchor,
    }
}

fn block_id(block: &FlowBlock) -> &str {
    match block {
        FlowBlock::Paragraph(p) => &p.id,
        FlowBlock::Table(t) => &t.id,
        FlowBlock::Image(n) => &n.id,
        FlowBlock::Opaque { id, .. } => id,
    }
}

/// Expected line-segment cache removal, derived from the source model and the target model.
/// Mirrors the writer's policy: an edited block and every block after it lose their caches; a
/// style change or a page change affects the whole document.
fn expected_cache_removals(orig: &Loaded, target: &FlowDocument, lines: &NativeLines) -> Vec<Vec<bool>> {
    let orig_styles_changed = orig.flow.styles != target.styles;
    let mut out = Vec::new();
    let mut downstream = false;
    for (osec, tsec) in orig.sections.iter().zip(&target.sections) {
        let mut first: Option<usize> = None;
        let page_changed = {
            let a = &osec.setup;
            let b = &tsec.setup;
            a.size != b.size
                || a.margin_left != b.margin_left
                || a.margin_top != b.margin_top
                || a.margin_right != b.margin_right
                || a.margin_bottom != b.margin_bottom
        };
        if page_changed {
            first = Some(0);
        }
        let mut last_orig: Option<usize> = None;
        for tb in &tsec.blocks {
            let tid = block_id(tb);
            match osec.blocks.iter().position(|b| b.id() == tid) {
                Some(oi) => {
                    if osec.blocks[oi].float().is_none() {
                        last_orig = Some(oi);
                    }
                    let same = normalize_block(&osec.blocks[oi], tb) && !edited_metrics(tb, lines) && !has_native_override(&osec.blocks[oi], lines);
                    if !same {
                        let oi = osec.changed_from(oi);
                        first = Some(first.map_or(oi, |f| f.min(oi)));
                    }
                }
                None => {
                    let boundary = last_orig.unwrap_or(0);
                    first = Some(first.map_or(boundary, |f| f.min(boundary)));
                }
            }
        }
        // A block that the target drops moves the caches of every block after it.
        let target_ids: HashSet<&str> = tsec.blocks.iter().map(block_id).collect();
        for (oi, block) in osec.blocks.iter().enumerate() {
            if !target_ids.contains(block.id()) {
                let oi = osec.changed_from(oi);
                first = Some(first.map_or(oi, |f| f.min(oi)));
            }
        }
        if orig_styles_changed || downstream {
            first = Some(0);
        }
        if first.is_some() {
            downstream = true;
        }
        let flags: Vec<bool> = (0..osec.blocks.len()).map(|i| first.map(|f| i >= f).unwrap_or(false)).collect();
        out.push(flags);
    }
    out
}

fn edited_metrics(block: &FlowBlock, lines: &NativeLines) -> bool {
    match block {
        FlowBlock::Paragraph(p) => p.runs.iter().any(|run| lines.chars.contains_key(&run.id)),
        FlowBlock::Table(t) => t.rows.iter().flatten().flat_map(|c| &c.blocks).any(|b| edited_metrics(b, lines)),
        _ => false,
    }
}

fn has_native_override(block: &PBlock, lines: &NativeLines) -> bool {
    match block {
        PBlock::Para(p) => lines.resets.contains(&p.id) || lines.lists.heads.contains_key(&p.id) || lines.get(&p.id).is_some_and(|l| !l.approximated()),
        PBlock::Table(t) => t.rows.iter().flatten().flat_map(|c| &c.blocks).any(|b| has_native_override(b, lines)),
        _ => false,
    }
}

/// Compares an original block with its target counterpart in the normalized form.
fn normalize_block(orig: &PBlock, target: &FlowBlock) -> bool {
    let a = crate::section::flow_block(orig);
    let va = normalize_flow_block(&a);
    let vb = normalize_flow_block(target);
    first_difference(&va, &vb, "").is_none()
}

fn normalize_flow_block(block: &FlowBlock) -> Value {
    let mut v = serde_json::to_value(block).unwrap_or(Value::Null);
    strip_ids(&mut v, false);
    strip_letter_spacing(&mut v);
    v
}

fn bin_referenced(out: &Loaded, name: &str) -> bool {
    out.manifest.items.iter().any(|i| i.href == name)
}

/// The picture with this id, top level or inside a table cell, of the source model.
fn picture_in<'a>(blocks: &'a [PBlock], id: &str) -> Option<&'a PImage> {
    for block in blocks {
        match block {
            PBlock::Image(image) if image.id == id => return Some(image),
            PBlock::Table(table) => {
                for cell in table.rows.iter().flatten() {
                    if let Some(found) = picture_in(&cell.blocks, id) {
                        return Some(found);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Section part name and picture of the source model with this id.
fn find_picture<'a>(sections: &'a [PSection], id: &str) -> Option<(&'a str, &'a PImage)> {
    sections.iter().find_map(|section| picture_in(&section.blocks, id).map(|picture| (section.part.as_str(), picture)))
}

/// The picture with this id in the target model, top level or inside a table cell.
fn target_picture<'a>(blocks: &'a [FlowBlock], id: &str) -> Option<&'a Node> {
    for block in blocks {
        match block {
            FlowBlock::Image(node) if node.id == id => return Some(node),
            FlowBlock::Table(table) => {
                for cell in table.rows.iter().flatten() {
                    if let Some(found) = target_picture(&cell.blocks, id) {
                        return Some(found);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn target_picture_in_doc<'a>(doc: &'a FlowDocument, id: &str) -> Option<&'a Node> {
    doc.sections.iter().find_map(|section| target_picture(&section.blocks, id))
}

/// Anchors that a verified save changes on purpose: the protected children of a picture whose image a
/// figure update replaced, and every element under a paragraph that the change removed.
struct Exemptions {
    hosts: Vec<String>,
    /// Paragraphs that a join removed (record 412), or that went with their only picture or table (record 451): their
    /// anchors, by section part, are exempt in the source only, as the paragraphs after one take its anchor (`removal_shifts`).
    paragraphs: Vec<(String, String)>,
    /// Cells that a merge or a row or column edit removed, and floating objects that the change removed (record 488): their
    /// anchors, by section part, are exempt in the source only.
    removed: Vec<(String, String)>,
    children: HashSet<(String, String)>,
}

impl Exemptions {
    fn new(orig: &Loaded, target: &FlowDocument, lines: &NativeLines, figure_links: &[FigureLink]) -> Self {
        let mut hosts = Vec::new();
        let mut paragraphs = Vec::new();
        let mut removed = Vec::new();
        for (osec, tsec) in orig.sections.iter().zip(&target.sections) {
            let target_ids: HashSet<&str> = tsec.blocks.iter().map(block_id).collect();
            let gone = |block: &PBlock| block.float().is_some() && crate::hidden::gone(&lines.hidden, block.id());
            crate::export::walk_blocks(&osec.blocks, &mut |block| {
                if gone(block) {
                    removed.push((osec.part.clone(), block.file_key().0.to_string()));
                }
            });
            for block in &osec.blocks {
                if host_removed(block, &target_ids) {
                    paragraphs.push((osec.part.clone(), block.host_key().to_string()));
                } else if !target_ids.contains(block.id()) && !gone(block) {
                    hosts.push(block.host_key().to_string());
                }
                // A table cell that the target no longer has was covered by a merge or removed by a row or column edit:
                // its element goes with it.
                if let (PBlock::Table(table), Some(FlowBlock::Table(target_table))) =
                    (block, tsec.blocks.iter().find(|b| block_id(b) == block.id()))
                {
                    let target_cells: HashSet<&str> = target_table.rows.iter().flatten().map(|c| c.id.as_str()).collect();
                    removed.extend(table.rows.iter().flatten().filter(|c| !target_cells.contains(c.id.as_str())).map(|c| (osec.part.clone(), c.key.clone())));
                }
            }
        }
        let mut children = HashSet::new();
        for link in figure_links {
            let Some((part, picture)) = find_picture(&orig.sections, &link.target_node_id) else { continue };
            let target_sha = target_picture_in_doc(target, &link.target_node_id).and_then(|n| n.asset.as_ref()).map(|a| a.sha256.clone());
            if target_sha.as_deref() != Some(picture.asset.sha256.as_str()) {
                if let Some(keys) = &picture.figure_keys {
                    for key in keys {
                        children.insert((part.to_string(), key.clone()));
                    }
                }
            }
        }
        Exemptions { hosts, paragraphs, removed, children }
    }

    /// `moved`: the anchor has a place of its own in the saved file, out of the paragraph that went.
    fn covers(&self, part: &str, anchor: &str, moved: bool) -> bool {
        self.covers_out(part, anchor) || self.covers_removed(part, anchor, moved)
    }

    fn covers_removed(&self, part: &str, anchor: &str, moved: bool) -> bool {
        let under = |(p, key): &(String, String)| p == part && anchor_matches_prefix(anchor, key);
        self.removed.iter().any(under) || (!moved && self.paragraphs.iter().any(under))
    }

    /// Covered in the saved document too. Removed cells are not: a moved cell can take the anchor of one that was removed.
    fn covers_out(&self, part: &str, anchor: &str) -> bool {
        self.children.contains(&(part.to_string(), anchor.to_string()))
            || self.hosts.iter().any(|host| anchor_matches_prefix(anchor, host))
    }
}

/// Owner of unmodeled markup: the nearest element with its own anchor. Runs and text elements
/// (`~n` keys) have no anchor of their own and belong to their paragraph.
fn owner_anchor<'a>(xml: &Xml<'a>, node: roxmltree::Node<'_, 'a>) -> Option<String> {
    let mut current = Some(node);
    while let Some(n) = current {
        if let Some(key) = xml.key(n) {
            if !key.starts_with('~') {
                return Some(key.to_string());
            }
        }
        current = n.parent();
    }
    None
}

/// Unmodeled markup of every anchored element: prefixed attributes (for example `hx:mark`) and
/// namespace declarations, as written, keyed by the anchor of the element that carries them.
fn foreign_inventory(xml: &Xml<'_>) -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for node in xml.doc.descendants().filter(|n| n.is_element()) {
        let Some(owner) = owner_anchor(xml, node) else { continue };
        let qname = xml.qname(node);
        let entries = out.entry(owner).or_default();
        let (start, _) = xml.span(node);
        for declaration in declared_namespace_attributes(xml.src, start, xml.start_tag_end(node)) {
            entries.insert(format!("{qname} {declaration}"));
        }
        for attr in node.attributes().filter(|a| a.namespace().is_some()) {
            entries.insert(format!("{qname} {}", &xml.src[attr.range()]));
        }
    }
    out.retain(|_, entries| !entries.is_empty());
    out
}

/// Whether the picture elements of a saved part record the displayed size: `hp:orgSz`, `hp:imgClip`,
/// and `hp:imgDim` in HWPUNIT on the native grid, with the crop covering the whole image.
fn picture_geometry_matches(xml: &Xml<'_>, keys: &[String; 4], width_emu: i64, height_emu: i64) -> bool {
    if width_emu % EMU_PER_HWPUNIT != 0 || height_emu % EMU_PER_HWPUNIT != 0 {
        return false;
    }
    let (w, h) = (width_emu / EMU_PER_HWPUNIT, height_emu / EMU_PER_HWPUNIT);
    let has = |key: &str, pairs: &[(&str, i64)]| -> bool {
        xml.node(key)
            .map(|node| pairs.iter().all(|(name, value)| node.attribute(*name) == Some(value.to_string().as_str())))
            .unwrap_or(false)
    };
    has(&keys[1], &[("width", w), ("height", h)])
        && has(&keys[2], &[("left", 0), ("top", 0), ("right", w), ("bottom", h)])
        && has(&keys[3], &[("dimwidth", w), ("dimheight", h)])
}

/// Anchors of the `hp:ctrl` elements that belong to paragraph `node` itself (not to a table or an
/// object inside it), in document order. Runs are transparent, so every such ctrl is `<para>/hp:ctrl#k`.
fn paragraph_ctrl_keys(xml: &Xml<'_>, node: roxmltree::Node<'_, '_>) -> Vec<String> {
    let Some(base) = xml.key(node) else { return Vec::new() };
    let prefix = format!("{base}/hp:ctrl#");
    node.descendants()
        .filter_map(|n| xml.key(n))
        .filter(|k| matches!(k.strip_prefix(prefix.as_str()), Some(rest) if !rest.contains('/')))
        .map(str::to_string)
        .collect()
}

/// Pairs the ctrl anchors of one paragraph before and after a save, in document order. Only equal
/// counts are paired: otherwise the ordinary region checks report the difference.
fn pair_ctrl_shifts(part: &str, before: &[String], after: &[String], maps: &mut Vec<(String, String, String)>) {
    if before.len() != after.len() {
        return;
    }
    for (from, to) in before.iter().zip(after) {
        if from != to {
            maps.push((part.to_string(), from.clone(), to.clone()));
        }
    }
}

/// Anchor prefix mappings `(part, from_prefix, to_prefix)` for the section head, and the problems
/// found in it. When the section's leading `hp:secPr` moves to a new first paragraph, its adjacent
/// `hp:ctrl` must move with it, and the ctrl siblings that join or leave a retained paragraph are
/// renumbered (`#k` shifts by one). A head that did not move as a whole is a problem.
fn section_head_relocations(orig_pkg: &Package, out_pkg: &Package, orig: &Loaded, out: &Loaded) -> (Vec<(String, String, String)>, Vec<String>) {
    let mut maps = Vec::new();
    let mut problems = Vec::new();
    for osec in &orig.sections {
        let Some(osec_first) = osec.blocks.first() else { continue };
        let Some(usec) = out.sections.iter().find(|s| s.part == osec.part) else { continue };
        let Some(out_first) = usec.blocks.first() else { continue };
        if osec_first.file_key() == out_first.file_key() {
            continue;
        }
        let (Ok(ob), Ok(ub)) = (orig_pkg.part(&osec.part), out_pkg.part(&osec.part)) else { continue };
        let (Ok(os), Ok(us)) = (std::str::from_utf8(ob), std::str::from_utf8(ub)) else { continue };
        let (Ok(xo), Ok(xu)) = (Xml::parse(os), Xml::parse(us)) else { continue };
        let (Some(op), Some(up)) = (xo.node(osec_first.host_key()), xu.node(out_first.host_key())) else { continue };
        let Some((o_sec, o_ctrl)) = crate::section::leading_section_head(op) else { continue };
        let Some(o_sec_key) = xo.key(o_sec).map(str::to_string) else { continue };
        let o_ctrl_key = o_ctrl.and_then(|c| xo.key(c)).map(str::to_string);
        let Some((u_sec, u_ctrl)) = crate::section::leading_section_head(up) else {
            problems.push(format!("{}: hp:secPr did not move to the new first paragraph", osec.part));
            continue;
        };
        if let Some(uk) = xu.key(u_sec) {
            maps.push((osec.part.clone(), o_sec_key, uk.to_string()));
        }
        let u_ctrl_key = u_ctrl.and_then(|c| xu.key(c)).map(str::to_string);
        match (&o_ctrl_key, &u_ctrl_key) {
            (Some(from), Some(to)) => maps.push((osec.part.clone(), from.clone(), to.clone())),
            (Some(from), None) => problems.push(format!("{} {from}: the section ctrl did not move with hp:secPr", osec.part)),
            _ => {}
        }

        // The new first paragraph: a retained paragraph gains the moved ctrl in front of its own ctrls.
        if let Some(ob) = osec.blocks.iter().find(|b| b.file_key() == out_first.file_key()) {
            if let Some(oh) = xo.node(ob.host_key()) {
                let after: Vec<String> = paragraph_ctrl_keys(&xu, up).into_iter().filter(|k| Some(k) != u_ctrl_key.as_ref()).collect();
                pair_ctrl_shifts(&osec.part, &paragraph_ctrl_keys(&xo, oh), &after, &mut maps);
            }
        }
        // The original first paragraph, if it is retained: its moved ctrl left, so later ctrls shift back.
        if let Some(ub) = usec.blocks.iter().find(|b| b.file_key() == osec_first.file_key()) {
            if let Some(uh) = xu.node(ub.host_key()) {
                let before: Vec<String> = paragraph_ctrl_keys(&xo, op).into_iter().filter(|k| Some(k) != o_ctrl_key.as_ref()).collect();
                pair_ctrl_shifts(&osec.part, &before, &paragraph_ctrl_keys(&xu, uh), &mut maps);
            }
        }
    }
    (maps, problems)
}

/// Every table of `blocks`, including the tables in their cells.
fn pt_tables<'a>(blocks: &'a [PBlock], out: &mut Vec<&'a PTable>) {
    for block in blocks {
        if let PBlock::Table(table) = block {
            out.push(table);
            for cell in table.rows.iter().flatten() {
                pt_tables(&cell.blocks, out);
            }
        }
    }
}

/// Anchor prefix mappings `(part, from, to)` for the table cells that a row or column edit moved. A cell keeps its id
/// in the artifact, and the saved table holds it at the grid position the artifact gives it, so the source cell is
/// paired with the saved cell at that position. Its element and regions keep their bytes under the new anchor. The target's
/// and the saved section's tables pair in document order. `default` maps the anchors of what stayed in its place.
fn table_cell_relocations(orig: &Loaded, out: &Loaded, target: &FlowDocument, default: impl Fn(&str, &str) -> String) -> Vec<(String, String, String)> {
    let mut maps = Vec::new();
    for ((section, saved), wanted) in orig.sections.iter().zip(&out.sections).zip(&target.sections) {
        let (mut targets, mut read) = (Vec::new(), Vec::new());
        flow_blocks_of(&wanted.blocks, &mut targets);
        source_blocks(&saved.blocks, &mut read);
        let pairs: HashMap<&str, (&Table, &PTable)> = targets
            .into_iter()
            .zip(read)
            .filter_map(|pair| match pair {
                (FlowBlock::Table(t), PBlock::Table(s)) => Some((t.id.as_str(), (t, s))),
                _ => None,
            })
            .collect();
        let mut tables = Vec::new();
        pt_tables(&section.blocks, &mut tables);
        for table in tables {
            let Some(&(artifact, saved_table)) = pairs.get(table.id.as_str()) else { continue };
            let spans: Vec<Vec<(u32, u32)>> =
                artifact.rows.iter().map(|row| row.iter().map(|c| (c.column_span, c.row_span)).collect()).collect();
            let Ok(placed) = crate::table_edit::place(&spans, artifact.column_widths.len()) else { continue };
            let grid = &placed;
            let at: HashMap<&str, (usize, usize)> = artifact
                .rows
                .iter()
                .enumerate()
                .flat_map(|(r, row)| row.iter().enumerate().map(move |(i, cell)| (cell.id.as_str(), (r, grid[r][i].0))))
                .collect();
            let saved_at: HashMap<(usize, usize), &crate::section::PCell> = saved_table
                .rows
                .iter()
                .enumerate()
                .flat_map(|(r, row)| row.iter().map(move |cell| ((r, cell.col as usize), cell)))
                .collect();
            for cell in table.rows.iter().flatten() {
                let Some(&pos) = at.get(cell.id.as_str()) else { continue };
                let Some(moved) = saved_at.get(&pos) else { continue };
                if moved.key != default(&section.part, &cell.key) {
                    maps.push((section.part.clone(), cell.key.clone(), moved.key.clone()));
                }
            }
        }
    }
    maps
}

/// Whether `block` of the source is gone from the target with its whole `hp:p`: a paragraph that a join removed (record
/// 412), or a picture or a table that was the sole content of its paragraph (record 451). Not the carrier of an object's
/// page break, which shares its element with the object.
fn host_removed(block: &PBlock, target_ids: &HashSet<&str>) -> bool {
    !target_ids.contains(block.id())
        && match block {
            PBlock::Para(p) => !p.page_break_carrier,
            PBlock::Image(i) => i.sole_content,
            PBlock::Table(t) => t.sole_content,
            PBlock::Opaque(_) => false,
        }
}

/// Anchor mappings `(part, from, to)` for the blocks after a paragraph that a join removed (record 412). An anchor counts the
/// `hp:p` elements of one `id` in its section (`xmlx::occurrence`), and Hangul writes most paragraphs with `id="0"`, so a block
/// after a removed paragraph with the same `id` is that many occurrences lower in the saved part.
fn removal_shifts(orig: &Loaded, target: &FlowDocument) -> Vec<(String, String, String)> {
    let split = |key: &str| -> Option<(String, u32)> {
        let at = key.rfind('#')?;
        Some((key[..at].to_string(), key[at + 1..].parse().ok()?))
    };
    let mut maps = Vec::new();
    for (osec, tsec) in orig.sections.iter().zip(&target.sections) {
        let target_ids: HashSet<&str> = tsec.blocks.iter().map(block_id).collect();
        let removed: Vec<(String, u32)> = osec
            .blocks
            .iter()
            .filter(|b| host_removed(b, &target_ids))
            .filter_map(|b| split(b.host_key()))
            .collect();
        if removed.is_empty() {
            continue;
        }
        let mut seen = HashSet::new();
        for block in &osec.blocks {
            let host = block.host_key();
            if !seen.insert(host) {
                continue;
            }
            let Some((base, k)) = split(host) else { continue };
            if removed.contains(&(base.clone(), k)) {
                continue;
            }
            let lower = removed.iter().filter(|(b, j)| *b == base && *j < k).count() as u32;
            if lower > 0 {
                maps.push((osec.part.clone(), host.to_string(), format!("{base}#{}", k - lower)));
            }
        }
    }
    maps
}

fn anchor_matches_prefix(anchor: &str, prefix: &str) -> bool {
    anchor == prefix || (anchor.starts_with(prefix) && anchor[prefix.len()..].starts_with('/'))
}

/// `anchor` under the mapping of the nearest element that holds it: an object inside a moved one can have a mapping of its own.
fn mapped_anchor(maps: &[(String, String, String)], part: &str, anchor: &str) -> Option<String> {
    let (_, from, to) = maps.iter().filter(|(p, from, _)| p == part && anchor_matches_prefix(anchor, from)).max_by_key(|(_, from, _)| from.len())?;
    Some(format!("{to}{}", &anchor[from.len()..]))
}

fn remap_anchor(maps: &[(String, String, String)], part: &str, anchor: &str) -> String {
    mapped_anchor(maps, part, anchor).unwrap_or_else(|| anchor.to_string())
}

/// Flow blocks of `blocks` in document order, the blocks of table cells after their table (`source_blocks`' order).
fn flow_blocks_of<'a>(blocks: &'a [FlowBlock], out: &mut Vec<&'a FlowBlock>) {
    for block in blocks {
        out.push(block);
        if let FlowBlock::Table(table) = block {
            for cell in table.rows.iter().flatten() {
                flow_blocks_of(&cell.blocks, out);
            }
        }
    }
}

/// Anchor mappings `(part, from, to)` for the hidden items that `default`, which maps the anchors of what stayed in its
/// paragraph, does not map to where the saved file has them; and the items that do not stand at their place in the text
/// (`crate::hidden`). The target's and the saved section's blocks pair in document order, as in `check_glyph_pitches`.
fn hidden_moves(
    orig: &Loaded,
    out: &Loaded,
    target: &FlowDocument,
    lines: &NativeLines,
    default: impl Fn(&str, &str) -> String,
) -> (Vec<(String, String, String)>, Vec<String>) {
    let (mut maps, mut problems) = (Vec::new(), Vec::new());
    for ((osec, usec), tsec) in orig.sections.iter().zip(&out.sections).zip(&target.sections) {
        let placed = crate::hidden::placed(osec, &tsec.blocks, &lines.hidden);
        if placed.is_empty() {
            continue;
        }
        let (mut targets, mut saved) = (Vec::new(), Vec::new());
        flow_blocks_of(&tsec.blocks, &mut targets);
        source_blocks(&usec.blocks, &mut saved);
        for (tb, sb) in targets.into_iter().zip(saved) {
            let (FlowBlock::Paragraph(tp), PBlock::Para(sp)) = (tb, sb) else { continue };
            let wanted: Vec<_> = placed.get(&tp.id).into_iter().flatten().filter(|p| !p.item.head).collect();
            let found: Vec<_> = crate::hidden::items(sp).filter(|h| !h.head).collect();
            let (at, saved_at): (Vec<u32>, Vec<u32>) = (wanted.iter().map(|p| p.at).collect(), found.iter().map(|h| h.at).collect());
            if at != saved_at {
                problems.push(format!("{}: notes, fields and other hidden items stand at {saved_at:?} in the text, expected {at:?}", tp.id));
                continue;
            }
            for (a, b) in wanted.iter().zip(found) {
                if default(&osec.part, &a.item.key) != b.key {
                    maps.push((osec.part.clone(), a.item.key.clone(), b.key.clone()));
                }
            }
        }
    }
    (maps, problems)
}

/// Anchor mappings `(part, from, to)` for the tabs, line breaks and inline objects that Enter moved to another paragraph
/// (record 412), or that `default` does not map to where the saved file has them: one after a removed object of the same name. The target's and the saved section's blocks pair in document order, as in `check_glyph_pitches`; an object is
/// known by its run id, which names the file paragraph that had it.
fn moved_atom_maps(orig: &Loaded, out: &Loaded, target: &FlowDocument, default: impl Fn(&str, &str) -> String) -> Vec<(String, String, String)> {
    let mut maps = Vec::new();
    for ((osec, usec), tsec) in orig.sections.iter().zip(&out.sections).zip(&target.sections) {
        let mut file = Vec::new();
        source_blocks(&osec.blocks, &mut file);
        let mut owners: HashMap<String, &crate::section::PAtom> = HashMap::new();
        for block in file {
            let PBlock::Para(p) = block else { continue };
            for (index, atom) in p.runs.iter().enumerate().filter(|(_, run)| run.protected).map(|(index, _)| index).zip(&p.atoms) {
                owners.insert(crate::section::flow_run_id(&p.id, index), atom);
            }
        }
        if owners.is_empty() {
            continue;
        }
        let (mut targets, mut saved) = (Vec::new(), Vec::new());
        flow_blocks_of(&tsec.blocks, &mut targets);
        source_blocks(&usec.blocks, &mut saved);
        for (tb, sb) in targets.into_iter().zip(saved) {
            let (FlowBlock::Paragraph(tp), PBlock::Para(sp)) = (tb, sb) else { continue };
            for (run, atom) in tp.runs.iter().filter(|run| run.protected).zip(&sp.atoms) {
                let Some(from) = owners.get(&run.id) else { continue };
                if default(&osec.part, &from.key) != atom.key {
                    maps.push((osec.part.clone(), from.key.clone(), atom.key.clone()));
                }
            }
        }
    }
    maps
}

/// Parsed blocks in the same document order as `ops::all_blocks`, including objects inside cells.
fn source_blocks<'a>(blocks: &'a [PBlock], out: &mut Vec<&'a PBlock>) {
    for block in blocks {
        out.push(block);
        if let PBlock::Table(table) = block {
            for cell in table.rows.iter().flatten() {
                source_blocks(&cell.blocks, out);
            }
        }
    }
}

/// Sets the line pitch of the paragraphs in `pitches`, top level and inside table cells.
fn set_pitches(blocks: &mut [FlowBlock], pitches: &BTreeMap<String, i64>) {
    for block in blocks {
        match block {
            FlowBlock::Paragraph(p) => {
                if let Some(pitch) = pitches.get(&p.id) {
                    p.format.line_spacing = *pitch;
                }
            }
            FlowBlock::Table(table) => {
                for cell in table.rows.iter_mut().flatten() {
                    set_pitches(&mut cell.blocks, pitches);
                }
            }
            _ => {}
        }
    }
}

/// The parsed header of a package, when it parses.
fn header_xml(pkg: &Package) -> Option<Xml<'_>> {
    std::str::from_utf8(pkg.part(HEADER).ok()?).ok().and_then(|src| Xml::parse(src).ok())
}

/// Attributes of a paragraph shape that the model carries: alignment, paragraph spacing and indent, line pitch,
/// and the shape's page break. Numbering and margins are compared on their own (`lists::Head`).
fn modeled_shape_attribute(element: &str, attribute: &str) -> bool {
    matches!(
        (element, attribute),
        ("align", "horizontal") | ("prev" | "next" | "intent" | "left" | "right", "value") | ("heading", "type" | "idRef" | "level") | ("lineSpacing", "type" | "value") | ("breakSetting", "pageBreakBefore")
    )
}

/// Canonical text of an element: qualified names, attributes sorted (the `id` attribute left out, and the modeled
/// ones too when `masked`), then the children in order with whitespace-only text left out.
fn canonical_element(node: roxmltree::Node<'_, '_>, masked: bool, out: &mut String) {
    let name = node.tag_name();
    out.push_str(&format!("<{{{}}}{}", name.namespace().unwrap_or(""), name.name()));
    let mut attributes: Vec<String> = node
        .attributes()
        .filter(|a| a.name() != "id" && !(masked && modeled_shape_attribute(name.name(), a.name())))
        .map(|a| format!("{{{}}}{}={:?}", a.namespace().unwrap_or(""), a.name(), a.value()))
        .collect();
    attributes.sort();
    for attribute in &attributes {
        out.push(' ');
        out.push_str(attribute);
    }
    out.push('>');
    for child in node.children() {
        if child.is_element() {
            canonical_element(child, masked, out);
        } else if child.is_text() {
            let text = child.text().unwrap_or("").trim();
            if !text.is_empty() {
                out.push_str(&format!("{text:?}"));
            }
        } else {
            out.push_str(&format!("#{:?}", child.text().unwrap_or("")));
        }
    }
    out.push_str("</>");
}

/// Canonical form of the paragraph shape element with this anchor in a parsed header.
fn canonical_shape(header: &Xml<'_>, key: &str, masked: bool) -> Option<String> {
    let node = header.node(key)?;
    let mut out = String::new();
    canonical_element(node, masked, &mut out);
    Some(out)
}

fn saved_shape_edited(p: &designllm_contracts::Paragraph, format: &designllm_contracts::ParagraphFormat) -> bool {
    !format_eq(&p.format, format)
}

/// What the saved shape of a paragraph with a new style holds against the style's rule for each attribute
/// (`header::restyled_attributes`): the new style's value, or the source shape's direct one. The attributes the model
/// carries are left out when the paragraph's format was `edited` too.
fn restyled_shape_problem(header: &PHeader, restyle: Restyle<'_>, own: &PParaPr, saved: &PParaPr, edited: bool) -> Option<String> {
    let (from, to) = (header.para_pr(restyle.from.para_pr)?, header.para_pr(restyle.to.para_pr)?);
    let direct = if restyle.reset { Vec::new() } else { restyled_attributes(&own.elements, &from.elements, &to.elements) };
    if saved.elements.len() != to.elements.len() {
        return Some("paragraph shape has not the elements of its new style".into());
    }
    for (wanted, found) in to.elements.iter().zip(&saved.elements) {
        let mut attrs = wanted.attrs.clone();
        attrs.extend(direct.iter().filter(|(e, _, _)| e.key == wanted.key).map(|(_, name, value)| (name.clone(), value.clone())));
        let kept = |list: &BTreeMap<String, String>| -> BTreeMap<String, String> {
            list.iter().filter(|(name, _)| !(edited && modeled_shape_attribute(&wanted.name, name))).map(|(a, b)| (a.clone(), b.clone())).collect()
        };
        if wanted.name != found.name || wanted.branch != found.branch || kept(&attrs) != kept(&found.attrs) {
            return Some(format!("paragraph shape hh:{} differs from the one its new style gives it", wanted.name));
        }
    }
    None
}

fn check_native_line(id: &str, saved: &NativeLine, wanted: &NativeLine, branches_ok: bool, problems: &mut Vec<String>) {
    if saved != wanted {
        problems.push(format!("{id} line spacing {} {} differs from expected {} {}", saved.kind, saved.value, wanted.kind, wanted.value));
    } else if !branches_ok {
        problems.push(format!("{id} line spacing differs between compatibility branches"));
    }
}

/// Check native kinds before comparing the projected pitches. New blocks acquire XML-derived IDs on
/// reopen, so pair the target and output in document order (including cells). The model check verifies structure.
fn check_glyph_pitches(orig_pkg: &Package, out_pkg: &Package, orig: &Loaded, out: &Loaded, target: &FlowDocument,
                       lines: &NativeLines, carriers: &HashSet<&str>) -> (BTreeMap<String, i64>, Vec<String>) {
    let mut original = Vec::new();
    for section in &orig.sections {
        source_blocks(&section.blocks, &mut original);
    }
    let sources: BTreeMap<_, _> = original.into_iter().map(|b| (b.id(), b)).collect();
    let mut saved = Vec::new();
    for section in &out.sections {
        source_blocks(&section.blocks, &mut saved);
    }
    let orig_header = header_xml(orig_pkg);
    let out_header = header_xml(out_pkg);
    let mut pitches = BTreeMap::new();
    let mut problems = Vec::new();
    let targets = all_blocks(target);
    for (index, (tb, sb)) in targets.iter().copied().zip(saved).enumerate() {
        let (FlowBlock::Paragraph(tp), PBlock::Para(sp)) = (tb, sb) else {
            let host = match (tb, sb) {
                (FlowBlock::Table(_), PBlock::Table(t)) => &t.host_shape,
                (FlowBlock::Image(_), PBlock::Image(i)) => &i.host_shape,
                _ => continue,
            };
            let id = block_id(tb);
            if sources.contains_key(id) {
                continue;
            }
            let folded = index > 0 && carriers.contains(block_id(targets[index - 1]));
            match (host, folded) {
                (Some(shape), false) => match new_host_line(id, None, &orig.header, lines) {
                    Ok(wanted) => check_native_line(id, &shape.line, &wanted, shape.uniform_line, &mut problems),
                    Err(error) => problems.push(format!("{id} line spacing: {}", error.message)),
                },
                // The reader took the preceding carrier's paraPr from this very hp:p; its line was checked above.
                (None, true) => {}
                _ => problems.push(format!("{id} page break carrier differs from the planned host")),
            }
            continue;
        };
        let id = &tp.id;
        let source = sources.get(id.as_str()).copied().and_then(|b| match b {
            PBlock::Para(p) => orig.header.para_pr(p.para_pr).map(|s| (p, s)),
            _ => None,
        });
        let restyle = source.and_then(|(p, _)| orig.header.restyle(p.style_ref.as_deref(), tp.style_ref.as_deref(), lines.resets.contains(id.as_str())));
        // Adjacent identical runs may have merged. Compare every edited character against the saved native slots.
        if edited_metrics(tb, lines) {
            let expected = tp.runs.iter().flat_map(|r| std::iter::repeat_n(lines.chars.get(&r.id), r.text.len()));
            let written = sp.runs.iter().zip(&sp.run_cps).flat_map(|(r, cp)| std::iter::repeat_n(out.header.char_pr(*cp), r.text.len()));
            if expected.zip(written).any(|(edit, shape)| edit.is_some_and(|e| shape.is_none_or(|s| {
                let m = e.metrics;
                let base = e.source.filter(|_| restyle.is_none()).and_then(|id| orig.header.char_pr(id));
                let differs = |saved, edit: Option<i64>, old| edit.map(|v| [v; 7]).or(old).is_some_and(|want| saved != want);
                differs(s.shape.ratio, m.ratio, base.map(|b| b.shape.ratio)) || differs(s.spacings, m.spacing, base.map(|b| b.spacings))
                    || differs(s.shape.size, m.rel_size, base.map(|b| b.shape.size)) || differs(s.shape.offset, m.offset, base.map(|b| b.shape.offset))
            }))) {
                problems.push(format!("{id} saved character spacing or width, relative size or offset differs from the requested range"));
            }
        }
        let Some(saved_shape) = out.header.para_pr(sp.para_pr) else { continue };
        let (head, saved_head) = (crate::lists::head_of(&orig.header, source.map(|(p, _)| p), tp, lines), crate::lists::Head::of(saved_shape));
        if head != saved_head {
            problems.push(format!("{id} numbering {saved_head:?} differs from expected {head:?}"));
        }
        let restyled = match restyle.zip(source).map(|(r, (p, s))| {
            let base = r.para(s).map_err(diag::malformed)?.0;
            let format = crate::writer::restyled_format(p, &base, r, &tp.runs)?;
            Ok::<_, designllm_contracts::DltError>((base, format, crate::writer::restyled_base_size(p, r)?))
        }).transpose() {
            Ok(restyled) => restyled,
            Err(error) => {
                problems.push(format!("{id} style: {}", error.message));
                continue;
            }
        };
        let before = match (&restyled, source) {
            (Some((base, format, _)), _) => Some((format, base)),
            (None, Some((p, s))) => Some((&p.format, s)),
            (None, None) => None,
        };
        let wanted = match paragraph_line(tp, before.map(|(f, s)| (f, &s.line)), lines) {
            Ok(line) => line,
            Err(error) => {
                problems.push(format!("{id} line spacing: {error}"));
                continue;
            }
        };
        let mut unchanged = false;
        let base = match source.zip(before) {
            Some(((op, own), (format, shape))) if restyle.is_some() => {
                unchanged = !lines.contains_key(id) && wanted == shape.line && designllm_flow::line_spacing::same_line_spacing(&tp.format, format);
                if let Some(problem) = restyled_shape_problem(&orig.header, restyle.expect("checked"), own, saved_shape, saved_shape_edited(tp, format) || !unchanged || lines.lists.heads.contains_key(id)) {
                    problems.push(format!("{id} {problem}"));
                }
                restyled.as_ref().and_then(|r| r.2).or_else(|| op.orig_cps.first().and_then(|cp| orig.header.char_pr(*cp)).map(|c| c.style.font_size))
            }
            Some(((op, shape), _)) => {
                unchanged = !lines.contains_key(id) && wanted == shape.line && designllm_flow::line_spacing::same_line_spacing(&tp.format, &op.format);
                let masked = !format_eq(&tp.format, &op.format) || !unchanged || lines.lists.heads.contains_key(id);
                let source_form = orig_header.as_ref().and_then(|h| canonical_shape(h, &shape.key, masked));
                let saved_form = out_header.as_ref().and_then(|h| canonical_shape(h, &saved_shape.key, masked));
                if source_form.is_none() || source_form != saved_form {
                    problems.push(format!("{id} paragraph shape differs from the source in content the model does not carry"));
                }
                op.orig_cps.first().and_then(|cp| orig.header.char_pr(*cp)).map(|c| c.style.font_size)
            }
            None => orig.header.char_prs.first().map(|c| c.style.font_size),
        };
        check_native_line(id, &saved_shape.line, &wanted, unchanged || saved_shape.uniform_line, &mut problems);
        let size = match (source, tp.runs.as_slice()) {
            // A new empty paragraph's one run is its base shape, as the reader takes it (Enter at the end, record 412).
            (None, [run]) if run.text.is_empty() => run.style.font_size,
            _ => paragraph_font_size(&tp.runs, base),
        };
        let expected = wanted.pitch(size).0;
        if unchanged {
            if sp.format.line_spacing != expected {
                problems.push(format!("{id} line pitch {} differs from {expected}, derived from its paraPr and the target glyph sizes", sp.format.line_spacing));
            }
            pitches.insert(sp.id.clone(), tp.format.line_spacing);
        } else if sp.format.line_spacing != expected || tp.format.line_spacing != expected {
            problems.push(format!(
                "{id} line_spacing: line pitch {} (target {}) differs from {expected}, derived from its percentage and base character shape or native spacing",
                sp.format.line_spacing, tp.format.line_spacing
            ));
        }
    }
    (pitches, problems)
}

/// Verifies `output` against `target`, using the original bytes as the reference.
pub fn verify(
    target: &FlowDocument,
    lines: &NativeLines,
    original: &[u8],
    output: &[u8],
    assets: &dyn AssetStore,
    figure_links: &[FigureLink],
) -> PreservationVerification {
    let mut report = PreservationVerification::default();
    let blocking = |report: &mut PreservationVerification, code: &str, message: String| {
        report.diagnostics.push(Diagnostic { code: code.to_string(), message, node_id: None, blocking: true, params: Default::default() });
    };

    // The entry is copied from the source, so it is stored and first in the output when it is in the source.
    if package::check_mimetype(original).is_ok() {
        if let Err(e) = package::check_mimetype(output) {
            blocking(&mut report, diag::VERIFY_REPARSE, e.message);
            return report;
        }
    }
    let (orig_pkg, orig) = match doc::load_bytes(original, assets) {
        Ok((package, mut loaded)) => {
            crate::native::rename(&mut loaded, &lines.aliases);
            (package, loaded)
        }
        Err(e) => {
            blocking(&mut report, diag::VERIFY_REPARSE, format!("source cannot be read: {}", e.message));
            return report;
        }
    };
    let target = &*lines.with_source_metrics(target, &orig);
    let target = &*crate::floats::settled(&orig.sections, target, &lines.hidden);
    let (out_pkg, mut out) = match doc::load_bytes(output, assets) {
        Ok(v) => v,
        Err(e) => {
            blocking(&mut report, diag::VERIFY_REPARSE, format!("output does not reparse: {}", e.message));
            return report;
        }
    };

    // Parts: immutable parts keep their payload; editable parts are checked through the model.
    let (checked, problems) = source_part_problems(&orig.fingerprints.parts, &out.fingerprints.parts);
    report.checked_parts += checked;
    for (code, message) in problems {
        blocking(&mut report, code, message);
    }
    for name in out.fingerprints.parts.keys() {
        if !orig.fingerprints.parts.contains_key(name) {
            report.checked_parts += 1;
            let allowed = name.starts_with("BinData/") && bin_referenced(&out, name);
            if !allowed {
                blocking(&mut report, diag::VERIFY_PART_UNEXPECTED, format!("{name} was added without a model change"));
            }
        }
    }

    // Manifest: every original item is kept as written; additions are only embedded binaries.
    report.checked_parts += 1;
    for item in &orig.manifest.items {
        let kept = out
            .manifest
            .items
            .iter()
            .any(|o| o.id == item.id && o.href == item.href && o.media_type == item.media_type);
        if !kept {
            blocking(&mut report, diag::VERIFY_MANIFEST, format!("manifest item {} changed or disappeared", item.id));
        }
    }
    for item in &out.manifest.items {
        if !orig.manifest.items.iter().any(|o| o.id == item.id) && !item.href.starts_with("BinData/") {
            blocking(&mut report, diag::VERIFY_MANIFEST, format!("manifest item {} added without a binary", item.id));
        }
    }

    // Opaque regions: every original region keeps its anchor and bytes; counts per anchor are kept.
    // The regions that a figure update or a removed paragraph changes on purpose are exempt.
    // Leading secPr/ctrl relocated to a new first paragraph are verified at their new anchor.
    let (relocations, head_problems) = section_head_relocations(&orig_pkg, &out_pkg, &orig, &out);
    for problem in head_problems {
        blocking(&mut report, diag::VERIFY_REGION_MISSING, problem);
    }
    let exempt = Exemptions::new(&orig, target, lines, figure_links);
    let shifts = removal_shifts(&orig, target);
    // An object that Enter moved is found under its new paragraph; the file's anchors move there, else they shift.
    // Those mappings, and those of moved cells, lead from the file's anchor to the saved one itself, so a moved section head does not
    // change it again.
    let stay = |part: &str, anchor: &str| remap_anchor(&shifts, part, &remap_anchor(&relocations, part, anchor));
    let (mut moves, hidden_problems) = hidden_moves(&orig, &out, target, lines, stay);
    for problem in hidden_problems {
        blocking(&mut report, diag::VERIFY_REGION_MISSING, problem);
    }
    moves.extend(moved_atom_maps(&orig, &out, target, stay));
    moves.extend(table_cell_relocations(&orig, &out, target, stay));
    let follow = |part: &str, anchor: &str| -> String {
        mapped_anchor(&moves, part, anchor).unwrap_or_else(|| stay(part, anchor))
    };
    let orig_regions: BTreeMap<(String, String), String> = region_map(&orig.regions)
        .into_iter()
        .filter(|((part, anchor), _)| !exempt.covers(part, &remap_anchor(&relocations, part, anchor), mapped_anchor(&moves, part, anchor).is_some()))
        .map(|((part, anchor), sha)| {
            let moved = follow(&part, &anchor);
            ((part, moved), sha)
        })
        .collect();
    let out_regions: BTreeMap<(String, String), String> =
        region_map(&out.regions).into_iter().filter(|((part, anchor), _)| !exempt.covers_out(part, anchor)).collect();
    for ((part, anchor), sha) in &orig_regions {
        report.checked_regions += 1;
        match out_regions.get(&(part.clone(), anchor.clone())) {
            Some(o) if o == sha => {}
            Some(_) => blocking(&mut report, diag::VERIFY_REGION_CHANGED, format!("{part} {anchor} bytes changed")),
            None => blocking(&mut report, diag::VERIFY_REGION_MISSING, format!("{part} {anchor} is missing")),
        }
    }
    let mut orig_counts: BTreeMap<(String, String), usize> = BTreeMap::new();
    for (part, anchor) in orig_regions.keys() {
        *orig_counts.entry((part.clone(), base_anchor(anchor).to_string())).or_default() += 1;
    }
    let mut out_counts: BTreeMap<(String, String), usize> = BTreeMap::new();
    for (part, anchor) in out_regions.keys() {
        let base = base_anchor(anchor).to_string();
        if orig_counts.contains_key(&(part.clone(), base.clone())) {
            *out_counts.entry((part.clone(), base)).or_default() += 1;
        }
    }
    for (key, count) in &orig_counts {
        let actual = out_counts.get(key).copied().unwrap_or(0);
        if actual != *count {
            blocking(&mut report, diag::VERIFY_REGION_COUNT, format!("{} {}: {actual} regions, expected {count}", key.0, key.1));
        }
    }

    // Unmodeled markup: a prefixed attribute or a namespace declaration that an anchored element had
    // must still be there, unchanged. Elements that the save adds are not compared.
    for name in orig.fingerprints.parts.keys().filter(|n| matches!(package::role_of(n.as_str()), Role::Editable)) {
        let (Ok(before), Ok(after)) = (orig_pkg.part(name), out_pkg.part(name)) else { continue };
        let (Ok(before), Ok(after)) = (std::str::from_utf8(before), std::str::from_utf8(after)) else { continue };
        let (Ok(xo), Ok(xu)) = (Xml::parse(before), Xml::parse(after)) else { continue };
        let inv_before: BTreeMap<String, BTreeSet<String>> = foreign_inventory(&xo)
            .into_iter()
            .filter(|(anchor, _)| !exempt.covers_removed(name, anchor, mapped_anchor(&moves, name, anchor).is_some()))
            .map(|(anchor, entries)| {
                (follow(name, &anchor), entries)
            })
            .collect();
        let inv_after = foreign_inventory(&xu);
        let mut anchors: BTreeSet<String> = inv_before.keys().cloned().collect();
        anchors.extend(
            inv_after
                .keys()
                .filter(|a| {
                    xo.node(a.as_str()).is_some()
                        || relocations.iter().chain(shifts.iter()).chain(moves.iter()).any(|(p, _, to)| p == name && anchor_matches_prefix(a, to))
                })
                .cloned(),
        );
        let empty = BTreeSet::new();
        for anchor in anchors {
            let expected = inv_before.get(&anchor).unwrap_or(&empty);
            let found = inv_after.get(&anchor).unwrap_or(&empty);
            if expected != found {
                blocking(
                    &mut report,
                    diag::VERIFY_FOREIGN_ATTRIBUTE,
                    format!("{name} {anchor}: unmodeled attributes or namespace declarations changed (expected {expected:?}, found {found:?})"),
                );
            }
        }
    }

    // Figure links: the target is a picture of the document and shows the render asset. A picture whose
    // image a figure update replaced also records the new size in its image elements.
    for link in figure_links {
        let Some(node) = target_picture_in_doc(target, &link.target_node_id) else {
            blocking(&mut report, diag::VERIFY_FIGURE_LINK, format!("figure link target {} is not a picture of the document", link.target_node_id));
            continue;
        };
        if node.asset.as_ref().map(|a| a.sha256.as_str()) != Some(link.render_hash.as_str()) {
            blocking(&mut report, diag::VERIFY_FIGURE_LINK, format!("figure link target {} does not show render {}", link.target_node_id, link.render_hash));
        }
        let Some((part, picture)) = find_picture(&orig.sections, &link.target_node_id) else { continue };
        let Some(keys) = &picture.figure_keys else { continue };
        if picture.asset.sha256 == link.render_hash {
            continue;
        }
        let geometry_ok = match std::str::from_utf8(out_pkg.part(part).unwrap_or(&[])).ok().and_then(|s| Xml::parse(s).ok()) {
            Some(xml) => picture_geometry_matches(&xml, keys, node.bounds.width, node.bounds.height),
            None => false,
        };
        if !geometry_ok {
            blocking(
                &mut report,
                diag::VERIFY_FIGURE_LINK,
                format!("picture {} shows render {} but its image elements do not record its size", link.target_node_id, link.render_hash),
            );
        }
    }

    // Model: the reparsed document must equal the target in every field except identifiers. A line pitch that
    // follows the glyphs is checked against its derived value, then compared as the target's value.
    let carriers = crate::writer::folded_carriers(&orig.sections, target, lines);
    let (glyph_pitches, pitch_problems) = check_glyph_pitches(&orig_pkg, &out_pkg, &orig, &out, target, lines, &carriers);
    for problem in pitch_problems {
        blocking(&mut report, diag::VERIFY_SEMANTIC, problem);
    }
    for section in &mut out.flow.sections {
        set_pitches(&mut section.blocks, &glyph_pitches);
    }
    let a = normalize(target, true);
    let b = normalize(&out.flow, true);
    if let Some(at) = first_difference(&a, &b, "") {
        blocking(&mut report, diag::VERIFY_SEMANTIC, format!("reparsed model differs from the target at {at}"));
    }

    // Header: list counts and font counts match their children.
    for (list, declared, actual) in &out.header.item_counts {
        if *declared != Some(*actual) {
            blocking(&mut report, diag::VERIFY_HEADER_COUNT, format!("{list}: itemCnt {declared:?}, children {actual}"));
        }
    }
    if let Ok(src) = std::str::from_utf8(out_pkg.part(HEADER).unwrap_or(&[])) {
        if let Ok(xml) = Xml::parse(src) {
            let root = xml.doc.root_element();
            for list in root.children().filter(|c| is_el(*c, NS_HH, "refList")).flat_map(|r| child_els(r, NS_HH, "fontfaces")) {
                for face in child_els(list, NS_HH, "fontface") {
                    let declared = xml.attr_u32(face, "fontCnt");
                    let actual = child_els(face, NS_HH, "font").len() as u32;
                    if declared != Some(actual) {
                        blocking(&mut report, diag::VERIFY_HEADER_COUNT, format!("fontface {:?}: fontCnt {declared:?}, fonts {actual}", face.attribute("lang")));
                    }
                }
            }
        }
    }

    // Caches: removed exactly where the policy says, kept everywhere else.
    let removals = expected_cache_removals(&orig, target, lines);
    for (si, osec) in orig.sections.iter().enumerate() {
        let src = match std::str::from_utf8(out_pkg.part(&osec.part).unwrap_or(&[])) {
            Ok(s) => s,
            Err(_) => continue,
        };
        let xml = match Xml::parse(src) {
            Ok(x) => x,
            Err(_) => continue,
        };
        let target_ids: HashSet<&str> = target.sections.get(si).map(|t| t.blocks.iter().map(block_id).collect()).unwrap_or_default();
        for (bi, block) in osec.blocks.iter().enumerate() {
            // A paragraph that a join removed, or that went with its only picture or table, has no caches left (records
            // 412, 451).
            if host_removed(block, &target_ids) {
                continue;
            }
            let expect_removed = removals.get(si).and_then(|f| f.get(bi)).copied().unwrap_or(false);
            for key in cache_keys(block) {
                let present = xml.node(&remap_anchor(&shifts, &osec.part, &key)).is_some();
                if expect_removed == present {
                    blocking(
                        &mut report,
                        diag::VERIFY_CACHE_POLICY,
                        format!("{} {key}: cache {} but policy expects {}", osec.part, if present { "kept" } else { "removed" }, if expect_removed { "removed" } else { "kept" }),
                    );
                }
            }
        }
    }

    // Derived preview parts: regenerated or removed only when the content changed.
    let changed = first_difference(&normalize(&orig.flow, false), &normalize(target, false), "").is_some()
        || target.sections.iter().flat_map(|s| &s.blocks).any(|b| edited_metrics(b, lines))
        || orig.sections.iter().flat_map(|s| &s.blocks).any(|b| has_native_override(b, lines));
    let expected_text = preview_text(target, &carriers);
    if changed {
        if out_pkg.has_part(PREVIEW_IMAGE) {
            blocking(&mut report, diag::VERIFY_DERIVED, "PrvImage.png is stale and must be removed".into());
        }
        if orig_pkg.has_part(PREVIEW_TEXT) {
            match out_pkg.part(PREVIEW_TEXT) {
                Ok(bytes) if bytes == expected_text.as_bytes() => {}
                _ => blocking(&mut report, diag::VERIFY_DERIVED, "PrvText.txt does not match the edited text".into()),
            }
        }
    } else {
        for (name, state) in kept_preview_problems(&orig.fingerprints.parts, &out.fingerprints.parts) {
            let message = match state {
                PartState::Missing => format!("{name} is missing although the content did not change"),
                _ => format!("{name} changed although the content did not"),
            };
            blocking(&mut report, diag::VERIFY_DERIVED, message);
        }
    }

    report
}

fn role_of_name(name: &str) -> Role {
    package::role_of(name)
}

/// Source parts other than derived previews, compared with the saved parts. Each one counts as checked. An
/// immutable part must keep its payload hash; an editable part only has to be present, its content is checked
/// through the model. Problems are in part name order, as codes and messages.
fn source_part_problems(
    orig: &BTreeMap<String, PartFingerprint>,
    out: &BTreeMap<String, PartFingerprint>,
) -> (u32, Vec<(&'static str, String)>) {
    let expected = orig
        .iter()
        .filter(|(name, _)| role_of_name(name) != Role::Derived)
        .map(|(name, fp)| (name.as_str(), fp.sha256.as_str()));
    let states = compare_parts(expected, |name| out.get(name).map(|fp| fp.sha256.as_str()));
    let problems = states
        .iter()
        .filter_map(|&(name, state)| match (state, role_of_name(name)) {
            (PartState::Changed, Role::Immutable) => Some((diag::VERIFY_PART_CHANGED, format!("{name} payload changed"))),
            (PartState::Missing, _) => Some((diag::VERIFY_PART_MISSING, format!("{name} is missing"))),
            _ => None,
        })
        .collect();
    (states.len() as u32, problems)
}

/// Preview parts of the source whose saved payload changed or is missing, in the order text, image. Used when
/// the content did not change, so the previews must be kept as they were.
fn kept_preview_problems<'a>(orig: &'a BTreeMap<String, PartFingerprint>, out: &BTreeMap<String, PartFingerprint>) -> Vec<(&'a str, PartState)> {
    let expected = [PREVIEW_TEXT, PREVIEW_IMAGE]
        .into_iter()
        .filter_map(|name| orig.get_key_value(name).map(|(name, fp)| (name.as_str(), fp.sha256.as_str())));
    compare_parts(expected, |name| out.get(name).map(|fp| fp.sha256.as_str()))
        .into_iter()
        .filter(|(_, state)| *state != PartState::Kept)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(entries: &[(&str, &str)]) -> BTreeMap<String, PartFingerprint> {
        entries
            .iter()
            .map(|(name, sha)| (name.to_string(), PartFingerprint { sha256: sha.to_string(), content_type: None, immutable: true }))
            .collect()
    }

    #[test]
    fn immutable_and_editable_source_parts_count_and_report_in_name_order() {
        let orig = parts(&[
            ("BinData/a.bmp", "1"),
            ("BinData/b.bmp", "2"),
            ("BinData/c.bmp", "3"),
            ("Contents/header.xml", "4"),
            ("Contents/section0.xml", "5"),
            ("Contents/section1.xml", "6"),
            (PREVIEW_TEXT, "7"),
            (PREVIEW_IMAGE, "8"),
        ]);
        let out = parts(&[("BinData/a.bmp", "1"), ("BinData/b.bmp", "9"), ("Contents/header.xml", "9"), ("Contents/section0.xml", "5")]);
        let (checked, problems) = source_part_problems(&orig, &out);
        assert_eq!(checked, 6, "derived previews are not counted; missing and changed parts are");
        let found: Vec<(&str, &str)> = problems.iter().map(|(code, message)| (*code, message.as_str())).collect();
        assert_eq!(
            found,
            vec![
                (diag::VERIFY_PART_CHANGED, "BinData/b.bmp payload changed"),
                (diag::VERIFY_PART_MISSING, "BinData/c.bmp is missing"),
                (diag::VERIFY_PART_MISSING, "Contents/section1.xml is missing"),
            ]
        );
    }

    #[test]
    fn kept_previews_report_a_change_and_a_loss_alike() {
        let orig = parts(&[(PREVIEW_IMAGE, "1"), (PREVIEW_TEXT, "2")]);
        assert!(kept_preview_problems(&orig, &orig).is_empty());
        let out = parts(&[(PREVIEW_TEXT, "9")]);
        assert_eq!(kept_preview_problems(&orig, &out), vec![(PREVIEW_TEXT, PartState::Changed), (PREVIEW_IMAGE, PartState::Missing)]);
        assert!(kept_preview_problems(&parts(&[]), &out).is_empty(), "a preview the source lacks is not checked");
    }

    #[test]
    fn base_anchor_strips_only_the_occurrence_suffix() {
        assert_eq!(base_anchor("hs:sec#0/hp:p[id=0]#2"), "hs:sec#0/hp:p[id=0]");
        assert_eq!(base_anchor("hs:sec#0"), "hs:sec");
    }

    #[test]
    fn first_difference_reports_a_path() {
        let a = serde_json::json!({"x": [1, 2], "y": "a"});
        let b = serde_json::json!({"x": [1, 3], "y": "a"});
        assert_eq!(first_difference(&a, &b, "").as_deref(), Some("/x[1]"));
        assert_eq!(first_difference(&a, &a, ""), None);
    }

    #[test]
    fn exemptions_cover_only_the_anchor_and_its_descendants() {
        let exempt = Exemptions { hosts: vec!["hs:sec#0/hp:p[id=5]#1".into()], paragraphs: Vec::new(), removed: Vec::new(), children: HashSet::new() };
        assert!(exempt.covers("Contents/section0.xml", "hs:sec#0/hp:p[id=5]#1", false));
        assert!(exempt.covers("Contents/section0.xml", "hs:sec#0/hp:p[id=5]#1/hp:pic[id=9]#0/hc:img#0", false));
        assert!(!exempt.covers("Contents/section0.xml", "hs:sec#0/hp:p[id=5]#10", false));
        assert!(!exempt.covers("Contents/section0.xml", "hs:sec#0/hp:p[id=5]#1x", false));
    }

    use designllm_contracts::{sha256, AssetRef, AssetStore, DltError, DltResult, ErrorCode, Operation, StylePatch, TextRange};

    struct NoAssets;

    impl AssetStore for NoAssets {
        fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef> {
            Ok(AssetRef { sha256: sha256(bytes), mime: mime.to_string(), bytes: bytes.len() as u64 })
        }
        fn read(&self, _asset: &AssetRef) -> DltResult<Vec<u8>> {
            Err(DltError::new(ErrorCode::NotFound, "the run tests store no asset"))
        }
        fn lookup(&self, _hash: &str) -> DltResult<AssetRef> {
            Err(DltError::new(ErrorCode::NotFound, "the run tests store no asset"))
        }
    }

    const SECTION_PART: &str = "Contents/section0.xml";

    /// A blank package with five character shapes: 0 plain, 1 plain with another id, 2 bold, 3 underlined, 4 struck
    /// through. Its body is one paragraph
    /// with one run per `(charPr, text)` item, in the style `Style` (바탕글).
    fn package_with_runs(runs: &[(u32, &str)]) -> Vec<u8> {
        use crate::template::{blank_package, A4_HEIGHT_HU, A4_WIDTH_HU, DEFAULT_MARGINS_HU};
        let blank = blank_package(A4_WIDTH_HU, A4_HEIGHT_HU, DEFAULT_MARGINS_HU).expect("blank");
        let mut pkg = crate::package::open(&blank).expect("package");
        let header = String::from_utf8(pkg.part(crate::package::HEADER).expect("header").to_vec()).expect("utf-8");
        let start = header.find("<hh:charPr ").expect("charPr");
        let end = start + header[start..].find("</hh:charPr>").expect("charPr end") + "</hh:charPr>".len();
        let plain = header[start..end].to_string();
        let copy = plain.replacen("id=\"0\"", "id=\"1\"", 1);
        let bold = plain.replacen("id=\"0\"", "id=\"2\"", 1).replacen("<hh:underline", "<hh:bold/><hh:underline", 1);
        let underlined = plain.replacen("id=\"0\"", "id=\"3\"", 1).replacen("<hh:underline type=\"NONE\"", "<hh:underline type=\"BOTTOM\"", 1);
        let struck = plain.replacen("id=\"0\"", "id=\"4\"", 1).replacen("<hh:strikeout shape=\"NONE\"", "<hh:strikeout shape=\"SOLID\"", 1);
        let header = header
            .replacen("<hh:charProperties itemCnt=\"1\">", "<hh:charProperties itemCnt=\"5\">", 1)
            .replacen(&plain, &format!("{plain}{copy}{bold}{underlined}{struck}"), 1);
        pkg.set_part(crate::package::HEADER, header.into_bytes()).expect("header");
        let section = String::from_utf8(pkg.part(SECTION_PART).expect("section").to_vec()).expect("utf-8");
        let body: String = runs.iter().map(|(cp, text)| format!(r#"<hp:run charPrIDRef="{cp}"><hp:t>{text}</hp:t></hp:run>"#)).collect();
        let paragraph = format!(r#"<hp:p id="1" paraPrIDRef="0" styleIDRef="0" pageBreak="0" columnBreak="0" merged="0">{body}</hp:p>"#);
        pkg.set_part(SECTION_PART, section.replacen("</hs:sec>", &format!("{paragraph}</hs:sec>"), 1).into_bytes()).expect("section");
        pkg.encode().expect("encode")
    }

    fn paragraph_id(source: &[u8], text: &str) -> String {
        let (_, loaded) = crate::doc::load_bytes(source, &NoAssets).expect("load");
        let mut found = None;
        designllm_flow::tree::for_each_paragraph(&loaded.flow, |p| {
            if crate::text::plain_text(&p.runs) == text {
                found = Some(p.id.clone());
            }
        });
        found.expect("paragraph with the text")
    }

    /// The runs of the last paragraph that has text, as `(text, bold)`.
    fn last_runs(bytes: &[u8]) -> Vec<(String, bool)> {
        let (_, loaded) = crate::doc::load_bytes(bytes, &NoAssets).expect("load");
        let mut runs = Vec::new();
        designllm_flow::tree::for_each_paragraph(&loaded.flow, |p| {
            if !crate::text::plain_text(&p.runs).is_empty() {
                runs = p.runs.iter().map(|r| (r.text.clone(), r.style.bold)).collect();
            }
        });
        runs
    }

    /// The runs of the last paragraph that has text, as `(text, underline, strikethrough)`.
    fn last_decorations(bytes: &[u8]) -> Vec<(String, bool, bool)> {
        let (_, loaded) = crate::doc::load_bytes(bytes, &NoAssets).expect("load");
        let mut runs = Vec::new();
        designllm_flow::tree::for_each_paragraph(&loaded.flow, |p| {
            if !crate::text::plain_text(&p.runs).is_empty() {
                runs = p.runs.iter().map(|r| (r.text.clone(), r.style.underline == Some(true), r.style.strikethrough == Some(true))).collect();
            }
        });
        runs
    }

    /// Adjacent runs of one weight become one, so the comparison does not depend on how the file splits its runs.
    fn by_weight(runs: &[(String, bool)]) -> Vec<(String, bool)> {
        let mut out: Vec<(String, bool)> = Vec::new();
        for (text, bold) in runs {
            match out.last_mut() {
                Some((prefix, last)) if last == bold => prefix.push_str(text),
                _ => out.push((text.clone(), *bold)),
            }
        }
        out
    }

    /// Applies `operations` to the source body as a change does, saves the result and verifies it. Returns the saved bytes
    /// and the messages of the blocking diagnostics.
    fn change_save_verify(source: &[u8], operations: &[Operation]) -> (Vec<u8>, Vec<String>) {
        let (_, loaded) = crate::doc::load_bytes(source, &NoAssets).expect("load");
        let locked: HashSet<String> = HashSet::new();
        let source_blocks: HashSet<String> = HashSet::new();
        let removable: HashSet<String> = HashSet::new();
        let inputs = crate::ops::ChangeInputs {
            assets: &NoAssets,
            figure_links: &[],
            locked_paragraphs: &locked,
            source_blocks: &source_blocks,
            removable_objects: &removable,
            loaded: &loaded,
        };
        let mut lines = crate::ops::NativeLines::new();
        let prepared = crate::ops::prepare(&loaded.flow, operations, &inputs, &mut lines).expect("prepare");
        let written = crate::writer::encode(source.to_vec(), &prepared.body, &lines, &NoAssets, &BTreeMap::new()).expect("encode");
        let report = verify(&prepared.body, &lines, source, &written.bytes, &NoAssets, &[]);
        let blocking = report.diagnostics.iter().filter(|d| d.blocking).map(|d| d.message.clone()).collect();
        (written.bytes, blocking)
    }

    #[test]
    fn a_replacement_across_runs_keeps_each_run_and_verifies() {
        // 일 (plain) | 반 (plain, another shape id) | 가나 (bold). Replacing 일 must keep the three runs.
        let source = package_with_runs(&[(0, "일"), (1, "반"), (2, "가나")]);
        let range = TextRange { paragraph_id: paragraph_id(&source, "일반가나"), start: 0, end: 1 };
        let (saved, blocking) = change_save_verify(&source, &[Operation::ReplaceText { range, text: "ZZ".into() }]);
        assert!(blocking.is_empty(), "{blocking:?}");
        assert_eq!(last_runs(&saved), vec![("ZZ".to_string(), false), ("반".to_string(), false), ("가나".to_string(), true)]);
    }

    #[test]
    fn a_named_style_change_across_runs_verifies_with_the_same_text() {
        let source = package_with_runs(&[(0, "일"), (1, "반"), (2, "가나")]);
        let patch = StylePatch { bold: Some(true), ..Default::default() };
        let op = Operation::SetNamedStyle { name: "바탕글".into(), patch, clear_overrides: false };
        let (saved, blocking) = change_save_verify(&source, &[op]);
        assert!(blocking.is_empty(), "{blocking:?}");
        assert_eq!(by_weight(&last_runs(&saved)), vec![("일반가나".to_string(), true)]);
    }

    #[test]
    fn adjacent_runs_of_one_style_are_one_run_to_the_verifier() {
        let plain = serde_json::json!({"bold": false});
        let bold = serde_json::json!({"bold": true});
        let run = |text: &str, style: &serde_json::Value| serde_json::json!({"text": text, "style": style, "protected": false});
        let split = serde_json::json!([run("ZZ", &plain), run("반", &plain), run("가나", &bold)]);
        let merged = serde_json::json!([run("ZZ반", &plain), run("가나", &bold)]);
        assert!(same_visible_runs(&split, &merged));
        assert!(same_visible_runs(&merged, &split));
        let other = serde_json::json!([run("ZZ반", &bold), run("가나", &bold)]);
        assert!(!same_visible_runs(&split, &other));
    }

    #[test]
    fn an_underlined_run_is_read_and_keeps_its_underline_when_its_text_is_replaced() {
        // 일 (underlined) | 반 (plain). Replacing 일 keeps the underline of its run.
        let source = package_with_runs(&[(3, "일"), (0, "반")]);
        assert_eq!(last_decorations(&source), vec![("일".to_string(), true, false), ("반".to_string(), false, false)]);
        let range = TextRange { paragraph_id: paragraph_id(&source, "일반"), start: 0, end: 1 };
        let (saved, blocking) = change_save_verify(&source, &[Operation::ReplaceText { range, text: "ZZ".into() }]);
        assert!(blocking.is_empty(), "{blocking:?}");
        assert_eq!(last_decorations(&saved), vec![("ZZ".to_string(), true, false), ("반".to_string(), false, false)]);
    }

    #[test]
    fn a_struck_run_is_read_and_keeps_its_strikethrough_when_its_text_is_replaced() {
        // 가 (struck through) | 나 (plain). Replacing 가 keeps the strikethrough of its run.
        let source = package_with_runs(&[(4, "가"), (0, "나")]);
        assert_eq!(last_decorations(&source), vec![("가".to_string(), false, true), ("나".to_string(), false, false)]);
        let range = TextRange { paragraph_id: paragraph_id(&source, "가나"), start: 0, end: 1 };
        let (saved, blocking) = change_save_verify(&source, &[Operation::ReplaceText { range, text: "ZZ".into() }]);
        assert!(blocking.is_empty(), "{blocking:?}");
        assert_eq!(last_decorations(&saved), vec![("ZZ".to_string(), false, true), ("나".to_string(), false, false)]);
    }
}
