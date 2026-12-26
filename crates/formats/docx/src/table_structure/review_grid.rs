//! The grid Word saves immediately after resolving one revision (word-review-model.md §8.5).
use super::*;

pub(crate) fn review_grid(
    tree: &Tree<'_>, source: Node<'_, '_>, resolved: &[u8], chosen: &review::Chosen, accept: bool,
) -> DltResult<Option<String>> {
    let Some(grid) = child_of(source, "tblGrid") else { return Ok(None) };
    // A recorded grid is restored by the resolver itself. Preserve unrecognised grid extensions too.
    if elements(grid).iter().any(|n| !is_w(*n, "gridCol")) || source.lookup_namespace_uri(Some("w")) != Some(crate::tree::NS_W) {
        return Ok(None);
    }
    let selected = |n: Node<'_, '_>| chosen.elements.contains(&n.id()) && !chosen.partly.contains(&n.id());
    let removed = if accept { "cellDel" } else { "cellIns" };
    let structural = source.descendants().any(|n| selected(n)
        && (is_w(n, removed) || (!accept && (is_w(n, "trPrChange") || is_w(n, "tcPrChange"))))
        && n.ancestors().find(|a| is_w(*a, "tbl")) == Some(source));
    let fit = if !structural && !accept { equal_fit(source, &selected) } else { None };
    if !structural && fit.is_none() { return Ok(None); }

    // A wrapped row or a recorded merge/omission needs its own geometry. Keep the resolved XML intact.
    if source.descendants().any(|n| ["gridBefore", "gridAfter", "wBefore", "wAfter", "gridSpan", "vMerge"].iter().any(|tag| is_w(n, tag))) {
        return Ok(None);
    }
    let Ok(original) = TableXml::read(tree, source) else { return Ok(None) };
    let Ok(columns) = original.grid() else { return Ok(None) };
    if columns.iter().any(|&w| w > i32::MAX as i64) { return Ok(None); }
    let mut widths = original.widths(&columns);
    // Read the surviving cells, including restored properties, under the same namespace bindings.
    let mut xml = String::from("<root");
    for ns in source.namespaces() {
        let suffix = ns.name().map(|prefix| format!(":{prefix}")).unwrap_or_default();
        xml.push_str(&format!(r#" xmlns{suffix}="{}""#, bx::escape_attr(ns.uri())?));
    }
    xml.push('>');
    xml.push_str(std::str::from_utf8(resolved).map_err(|e| DltError::invalid(e.to_string()))?);
    xml.push_str("</root>");
    let after = Tree::parse(xml.as_bytes())?;
    let Some(tbl) = child_of(after.root(), "tbl") else { return Ok(None) };
    let Ok(mut table) = TableXml::read(&after, tbl) else { return Ok(None) };
    if table.rows.len() != original.rows.len() { return Ok(None); }
    if let Some(width) = fit {
        widths[0].fill(width);
    }
    for ((old, row), sizes) in original.rows.iter().zip(&mut table.rows).zip(&mut widths) {
        let changed = |pr: Option<Node<'_, '_>>, name| pr.and_then(|p| child_of(p, name)).is_some_and(selected);
        let row_pr = old.node.and_then(|n| child_of(n, "trPr"));
        let mut restore = !accept && changed(row_pr, "trPrChange");
        let mut cells = Vec::new();
        for (i, cell) in old.cells.iter().enumerate().rev() {
            let pr = cell.node.and_then(|n| child_of(n, "tcPr"));
            if changed(pr, removed) {
                let width = sizes.remove(i);
                if sizes.is_empty() { return Ok(None); }
                sizes[i.saturating_sub(1)] += width;
            } else {
                let recorded = !accept && changed(pr, "tcPrChange");
                restore |= recorded;
                cells.push(recorded);
            }
        }
        if cells.len() != row.cells.len() { return Ok(None); }
        if restore {
            sizes.fill(360);
            for (cell, recorded) in row.cells.iter_mut().zip(cells.into_iter().rev()) {
                if !recorded {
                    cell.pr.set("w:tcW", r#"<w:tcW w:w="0" w:type="auto"/>"#);
                    cell.raw = None;
                    row.raw = None;
                }
            }
        }
    }
    let Ok(grid) = table.regrid(&widths) else { return Ok(None) };
    table.set_grid(&grid, None);
    Ok(Some(table.xml()))
}

/// Rejecting a text insertion keeps the pre-edit fitted widths of an initially uniform grid.
fn equal_fit(tbl: Node<'_, '_>, selected: &impl Fn(Node<'_, '_>) -> bool) -> Option<i64> {
    let pr = child_of(tbl, "tblPr")?;
    let width = child_of(pr, "tblW")?;
    if w_attr(width, "type")? != "dxa" || child_of(pr, "tblLayout").is_some() { return None; }
    let width = w_attr(width, "w")?.parse::<i32>().ok()? as i64;
    let mut rows = tbl.children().filter(|n| is_w(*n, "tr"));
    let row = rows.next()?;
    if rows.next().is_some() || !row.descendants().any(|n| is_w(n, "ins") && selected(n) && n.parent().is_some_and(|p| is_w(p, "p"))) {
        return None;
    }
    let cells: Vec<_> = row.children().filter(|n| is_w(*n, "tc")).collect();
    let columns = elements(child_of(tbl, "tblGrid")?);
    if cells.len() < 2 || cells.len() != columns.len() || width <= 0 || width % cells.len() as i64 != 0 { return None; }
    let fitted = width / cells.len() as i64;
    let original = w_attr(columns[0], "w")?;
    if original.parse::<i64>().ok()? == fitted || columns.iter().any(|c| w_attr(*c, "w") != Some(original)) { return None; }
    let mut previous = None;
    for tc in &cells {
        let props = child_of(*tc, "tcPr")?;
        let preferred = child_of(props, "tcW")?;
        if w_attr(preferred, "w")? != original || w_attr(preferred, "type")? != "dxa" { return None; }
        let mut texts = tc.descendants().filter(|n| is_w(*n, "t")).filter_map(|n| n.text());
        let text = texts.next()?;
        if !text.is_ascii() || texts.next().is_some() || tc.descendants().any(|n| is_w(n, "rPr") || is_w(n, "pPr") || is_w(n, "tbl")) {
            return None;
        }
        // shortcut: one plain ASCII run per cell, use shaped minima when supporting general AutoFit.
        let word = text.split_whitespace().max_by_key(|s| s.len())?;
        if previous.replace(word).is_some_and(|other| other != word) { return None; }
    }
    Some(fitted)
}
