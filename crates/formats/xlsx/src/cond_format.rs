//! Conditional formats of a worksheet (X5-C). The view reads every `conditionalFormatting` block that the model can express.
//! The edits work on the sheet XML as byte splices, so a rule the model cannot express keeps its bytes.
//!
//! A rule is addressed by its sheet priority. Excel's XML: rules that share one `sqref` are one block; `dxfId` points into
//! `styles.xml` `dxfs`; a data bar also has an `x14` entry in the worksheet `extLst`, linked by a GUID (see [`sync_x14`]).
//! Excel's formulas for the text and time-period rules are reproduced from the saved XML of Excel 16 (spec-c.md, section 1).
use super::*;
use crate::color::hex_of_argb;
use crate::sheet::document;
use crate::sqref;
use designllm_package::xml;
use designllm_drawingml_chart::workbook::BarLayout;
use roxmltree::{Document, Node};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;

pub(super) const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
pub(super) const X14: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
pub(super) const XM: &str = "http://schemas.microsoft.com/office/excel/2006/main";
/// The `cfRule` extension that names the x14 data bar (`x14:id`).
const DATA_BAR_RULE_EXT: &str = "{B025F937-C7B1-47D3-B67F-A62EFF666E3E}";
/// The worksheet extension that holds the x14 conditional formats.
const SHEET_EXT: &str = "{78C0D931-6437-407d-A8EE-F0AAD7539E65}";
/// The worksheet children that come after `conditionalFormatting` in CT_Worksheet order.
pub(super) const AFTER_CONDITIONAL: &[&str] = &[
    "dataValidations", "hyperlinks", "printOptions", "pageMargins", "pageSetup", "headerFooter", "rowBreaks", "colBreaks",
    "customProperties", "cellWatches", "ignoredErrors", "smartTags", "drawing", "legacyDrawing", "legacyDrawingHF", "picture",
    "oleObjects", "controls", "webPublishItems", "tableParts", "extLst",
];

/// The conditional formats of one worksheet, as the model shows them. `sheet` is the worksheet XML, `styles` the stylesheet.
pub(crate) fn view(sheet: &[u8], styles: &[u8]) -> DltResult<Vec<WorkbookConditionalFormat>> {
    let dxfs = read_dxfs(styles)?;
    let doc = document(sheet)?;
    let mut blocks = Vec::new();
    for block in doc.root_element().children().filter(|n| n.has_tag_name((MAIN, "conditionalFormatting"))) {
        let ranges: Vec<String> = block.attribute("sqref").unwrap_or("").split_whitespace().map(str::to_owned).collect();
        let rules: Vec<WorkbookCfRule> = block.children().filter(|n| n.has_tag_name((MAIN, "cfRule"))).filter_map(|n| {
            let mut rule = read_rule(n, &dxfs)?;
            if let WorkbookCfKind::DataBar { min, options, .. } = &mut rule.kind {
                let main = kid(n, MAIN, "dataBar")?;
                let extended = data_bar_guid_of(n).and_then(|guid| {
                    x14_entries(doc.root_element()).into_iter().find_map(|entry| {
                        entry.children().find(|r| r.has_tag_name((X14, "cfRule")) && r.attribute("id") == Some(guid.as_str()))
                            .and_then(|r| kid(r, X14, "dataBar"))
                    })
                });
                *options = extended.map(cond_x14::read_options);
                cond_x14::bar_layout(main, extended).attach(min);
            }
            Some(rule)
        }).collect();
        if !rules.is_empty() {
            blocks.push(WorkbookConditionalFormat { ranges, rules });
        }
    }
    // The x14 icon sets, after the worksheet's own blocks (the data bars are read above; their x14 entries add nothing).
    for entry in x14_entries(doc.root_element()) {
        let ranges: Vec<String> = x14_sqref(entry).split_whitespace().map(str::to_owned).collect();
        let rules: Vec<WorkbookCfRule> = entry.children().filter(|n| n.has_tag_name((X14, "cfRule"))).filter_map(cond_x14::read_icon_rule).collect();
        if !rules.is_empty() {
            blocks.push(WorkbookConditionalFormat { ranges, rules });
        }
    }
    Ok(blocks)
}

/// Applies one conditional-format edit to the worksheet XML and the stylesheet. Returns the new worksheet and stylesheet bytes.
pub(crate) fn apply(sheet: &[u8], styles: &[u8], edit: &OfficeEdit) -> DltResult<(Vec<u8>, Vec<u8>)> {
    let mut styles = styles.to_vec();
    let mut work = sheet.to_vec();
    match edit {
        OfficeEdit::AddConditionalFormat { range, rule } => {
            let (dxf, next) = dxf_for(&styles, rule)?;
            styles = next;
            let rects = sqref::parse_list(range)?;
            let priority = max_priority(&work)? + 1;
            let key = sqref::to_list(&rects);
            work = if x14_only(rule) {
                add_x14_entries(&work, &x14_rule_entry(rule, priority, &key)?)?
            } else {
                let guid = data_bar_guid(rule, priority);
                let xml_rule = rule_xml(rule, priority, &sqref::anchor(&rects)?, dxf, guid.as_deref())?;
                insert_rule(&work, &key, &xml_rule)?
            };
        }
        OfficeEdit::EditConditionalFormat { priority, range, rule } => {
            let found = find_rule(&work, *priority)?;
            let (dxf, next) = dxf_for(&styles, rule)?;
            styles = next;
            let target = match range {
                Some(range) => sqref::parse_list(range)?,
                None => sqref::parse_list(&found.block_sqref)?,
            };
            let key = sqref::to_list(&target);
            if x14_only(rule) {
                let entry = x14_rule_entry(rule, *priority, &key)?;
                work = add_x14_entries(&remove_rule(&work, &found)?, &entry)?;
            } else {
                // A data bar keeps its x14 link, so its x14 options stay with it.
                let guid = match (&rule.kind, &found.guid) {
                    (WorkbookCfKind::DataBar { .. }, Some(old)) => Some(old.clone()),
                    _ => data_bar_guid(rule, *priority),
                };
                let xml_rule = rule_xml(rule, *priority, &sqref::anchor(&target)?, dxf, guid.as_deref())?;
                if found.x14 {
                    work = insert_rule(&remove_rule(&work, &found)?, &key, &xml_rule)?;
                } else if key == found.block_key() {
                    work = replace_range(&work, &found.rule, &xml_rule)?;
                } else {
                    work = remove_rule(&work, &found)?;
                    work = insert_rule(&work, &key, &xml_rule)?;
                }
            }
        }
        OfficeEdit::DeleteConditionalFormat { priority } => {
            let found = find_rule(&work, *priority)?;
            work = remove_rule(&work, &found)?;
            work = renumber(&work, &all_priorities(&work)?)?;
        }
        OfficeEdit::MoveConditionalFormat { priority, to } => {
            let mut order: Vec<u32> = all_priorities(&work)?;
            let from = order.iter().position(|p| p == priority).ok_or_else(|| invalid("no conditional-format rule has that priority"))?;
            let moved = order.remove(from);
            let index = (*to as usize).saturating_sub(1).min(order.len());
            order.insert(index, moved);
            work = renumber(&work, &order)?;
        }
        OfficeEdit::ClearConditionalFormats { range } => {
            let cut = sqref::parse_list(range)?;
            let mut splices = Vec::new();
            let mut removed_any = false;
            for block in blocks(&work)? {
                let rects = sqref::parse_list(&block.sqref)?;
                if !cut.iter().any(|c| sqref::overlaps(&rects, *c)) {
                    continue;
                }
                let mut left = rects;
                for c in &cut {
                    left = sqref::subtract_all(&left, *c);
                }
                if left.is_empty() {
                    splices.push(xml::remove_element(&block.range));
                    removed_any = true;
                } else {
                    splices.push(xml::set_attribute(&work, &block.range, "sqref", &sqref::to_list(&left))?);
                }
            }
            // x14 icon sets: the same cut on the entry's sqref. Data-bar entries follow their blocks in sync_x14.
            let (x14_splices, x14_removed) = {
                let doc = document(&work)?;
                let mut out = Vec::new();
                let mut removed = false;
                for entry in x14_entries(doc.root_element()) {
                    if !entry.children().any(|c| c.has_tag_name((X14, "cfRule")) && c.attribute("type") == Some("iconSet")) {
                        continue;
                    }
                    let Some(text) = entry.children().find(|n| n.has_tag_name((XM, "sqref"))) else { continue };
                    let rects = sqref::parse_list(text.text().unwrap_or(""))?;
                    if !cut.iter().any(|c| sqref::overlaps(&rects, *c)) {
                        continue;
                    }
                    let mut left = rects;
                    for c in &cut {
                        left = sqref::subtract_all(&left, *c);
                    }
                    if left.is_empty() {
                        out.push(xml::remove_element(&entry.range()));
                        removed = true;
                    } else {
                        out.push(xml::set_text(&work, &text.range(), &sqref::to_list(&left))?);
                    }
                }
                (out, removed)
            };
            splices.extend(x14_splices);
            removed_any |= x14_removed;
            if !splices.is_empty() {
                work = xml::apply_checked(&work, splices)?;
            }
            if removed_any {
                work = renumber(&work, &all_priorities(&work)?)?;
            }
        }
        OfficeEdit::SetDataBarOptions { priority, options } => {
            work = set_data_bar_options(&sync_x14(&work)?, *priority, options, None)?;
        }
        _ => return Err(invalid("not a conditional-format edit")),
    }
    let mut work = sync_x14(&work)?;
    let supplied = match edit {
        OfficeEdit::AddConditionalFormat { rule, .. } => Some((max_priority(&work)?, rule)),
        OfficeEdit::EditConditionalFormat { priority, rule, .. } => Some((*priority, rule)),
        _ => None,
    };
    if let Some((priority, WorkbookCfRule { kind: WorkbookCfKind::DataBar { min, options, .. }, .. })) = supplied {
        let layout = BarLayout::take(&mut min.clone());
        let custom = (layout != BarLayout::default()).then_some(layout);
        if options.is_some() || custom.is_some() {
            work = set_data_bar_options(&work, priority, options.as_ref().unwrap_or(&WorkbookDataBarOptions::default()), custom)?;
        }
    }
    Ok((work, styles))
}

/// One rule found in the worksheet, with the block it belongs to.
struct Found {
    rule: Range<usize>,
    block: Range<usize>,
    block_sqref: String,
    block_rules: usize,
    /// The rule is an x14 icon set: its block is an x14 entry, not a `conditionalFormatting`.
    x14: bool,
    /// The GUID that links a data bar to its x14 entry.
    guid: Option<String>,
}

impl Found {
    fn block_key(&self) -> String {
        sqref::parse_list(&self.block_sqref).map(|r| sqref::to_list(&r)).unwrap_or_default()
    }
}

struct Block {
    range: Range<usize>,
    sqref: String,
}

fn blocks(sheet: &[u8]) -> DltResult<Vec<Block>> {
    let doc = document(sheet)?;
    Ok(doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name((MAIN, "conditionalFormatting")))
        .map(|n| Block { range: n.range(), sqref: n.attribute("sqref").unwrap_or("").to_owned() })
        .collect())
}

fn find_rule(sheet: &[u8], priority: u32) -> DltResult<Found> {
    let doc = document(sheet)?;
    let root = doc.root_element();
    for block in root.children().filter(|n| n.has_tag_name((MAIN, "conditionalFormatting"))) {
        let rules: Vec<Node> = block.children().filter(|n| n.has_tag_name((MAIN, "cfRule"))).collect();
        for rule in &rules {
            if rule.attribute("priority").and_then(|p| p.parse::<u32>().ok()) == Some(priority) {
                return Ok(Found {
                    rule: rule.range(),
                    block: block.range(),
                    block_sqref: block.attribute("sqref").unwrap_or("").to_owned(),
                    block_rules: rules.len(),
                    x14: false,
                    guid: data_bar_guid_of(*rule),
                });
            }
        }
    }
    for entry in x14_entries(root) {
        let rules: Vec<Node> = entry.children().filter(|n| n.has_tag_name((X14, "cfRule"))).collect();
        for rule in &rules {
            if rule.attribute("priority").and_then(|p| p.parse::<u32>().ok()) == Some(priority) {
                return Ok(Found { rule: rule.range(), block: entry.range(), block_sqref: x14_sqref(entry), block_rules: rules.len(), x14: true, guid: None });
            }
        }
    }
    Err(invalid("no conditional-format rule has that priority"))
}

fn all_priorities(sheet: &[u8]) -> DltResult<Vec<u32>> {
    let doc = document(sheet)?;
    let mut priorities: Vec<u32> = rule_nodes(&doc).into_iter().filter_map(|n| n.attribute("priority").and_then(|p| p.parse().ok())).collect();
    priorities.sort_unstable();
    Ok(priorities)
}

fn max_priority(sheet: &[u8]) -> DltResult<u32> {
    Ok(all_priorities(sheet)?.last().copied().unwrap_or(0))
}

/// Every rule that has a sheet priority: the worksheet's `cfRule`s and the x14 icon-set rules (their priority is on the x14 `cfRule`).
fn rule_nodes<'a, 'i>(doc: &'a Document<'i>) -> Vec<Node<'a, 'i>> {
    let root = doc.root_element();
    let mut nodes = Vec::new();
    for block in root.children().filter(|n| n.has_tag_name((MAIN, "conditionalFormatting"))) {
        nodes.extend(block.children().filter(|n| n.has_tag_name((MAIN, "cfRule"))));
    }
    nodes.extend(x14_entries(root).into_iter().filter_map(|entry| entry.children().find(|n| n.has_tag_name((X14, "cfRule")) && n.attribute("type") == Some("iconSet"))));
    nodes
}

/// Gives the rules, in ascending order of `order`, the priorities 1..n. `order` lists the current priorities in the wanted order.
fn renumber(sheet: &[u8], order: &[u32]) -> DltResult<Vec<u8>> {
    let doc = document(sheet)?;
    let target: std::collections::BTreeMap<u32, u32> = order.iter().enumerate().map(|(i, p)| (*p, i as u32 + 1)).collect();
    let mut splices = Vec::new();
    for rule in rule_nodes(&doc) {
        let Some(current) = rule.attribute("priority").and_then(|p| p.parse::<u32>().ok()) else { continue };
        let Some(next) = target.get(&current) else { continue };
        if *next != current {
            splices.push(xml::set_attribute(sheet, &rule.range(), "priority", &next.to_string())?);
        }
    }
    if splices.is_empty() {
        return Ok(sheet.to_vec());
    }
    xml::apply_checked(sheet, splices)
}

/// Inserts `xml_rule` at the end of the block whose normalized `sqref` is `key`, creating the block when none has that range.
fn insert_rule(sheet: &[u8], key: &str, xml_rule: &str) -> DltResult<Vec<u8>> {
    let existing = blocks(sheet)?.into_iter().find(|b| sqref::parse_list(&b.sqref).map(|r| sqref::to_list(&r)).ok().as_deref() == Some(key));
    if let Some(block) = existing {
        let splice = xml::insert_child(sheet, &block.range, None, xml_rule)?;
        return xml::apply_checked(sheet, vec![splice]);
    }
    let block_xml = format!(r#"<conditionalFormatting sqref="{}">{xml_rule}</conditionalFormatting>"#, xml::escape_attr(key)?);
    let doc = document(sheet)?;
    let root = doc.root_element();
    let last = root.children().filter(|n| n.has_tag_name((MAIN, "conditionalFormatting"))).last().map(|n| n.range().end);
    let splice = match last {
        Some(end) => xml::insert_at(end, &block_xml),
        None => {
            let before = root.children().filter(|n| n.is_element()).find(|n| AFTER_CONDITIONAL.contains(&n.tag_name().name())).map(|n| n.range().start);
            xml::insert_child(sheet, &root.range(), before, &block_xml)?
        }
    };
    xml::apply_checked(sheet, vec![splice])
}

/// Removes the rule. Its block goes too when the rule was the block's last one.
fn remove_rule(sheet: &[u8], found: &Found) -> DltResult<Vec<u8>> {
    let target = if found.block_rules <= 1 { found.block.clone() } else { found.rule.clone() };
    xml::apply_checked(sheet, vec![xml::remove_element(&target)])
}

fn replace_range(sheet: &[u8], range: &Range<usize>, xml_rule: &str) -> DltResult<Vec<u8>> {
    xml::apply_checked(sheet, vec![xml::replace_element(range, xml_rule)])
}

fn data_bar_guid(rule: &WorkbookCfRule, salt: u32) -> Option<String> {
    matches!(rule.kind, WorkbookCfKind::DataBar { .. }).then(|| new_guid(salt))
}

fn data_bar_guid_of(rule: Node) -> Option<String> {
    let ext = rule.children().find(|n| n.has_tag_name((MAIN, "extLst")))?.children().find(|n| n.has_tag_name((MAIN, "ext")) && n.attribute("uri") == Some(DATA_BAR_RULE_EXT))?;
    let id = ext.children().find(|n| n.has_tag_name((X14, "id")))?;
    id.text().map(str::to_owned)
}

/// A GUID in Excel's form for the x14 link of a data bar. It only has to be unique within the workbook.
fn new_guid(salt: u32) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let mut first = DefaultHasher::new();
    (nanos, salt, COUNTER.fetch_add(1, Ordering::Relaxed)).hash(&mut first);
    let mut second = DefaultHasher::new();
    first.finish().hash(&mut second);
    let (a, b) = (first.finish(), second.finish());
    let hex = format!("{:016X}{:016X}", a, b);
    format!("{{{}-{}-{}-{}-{}}}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

// ---------------------------------------------------------------------------------------------------------------------
// Rules: XML <-> model
// ---------------------------------------------------------------------------------------------------------------------

fn is_on(value: Option<&str>) -> bool {
    matches!(value, Some("1" | "true"))
}

fn kid<'a>(node: Node<'a, 'a>, ns: &str, name: &str) -> Option<Node<'a, 'a>> {
    node.children().find(|n| n.has_tag_name((ns, name)))
}

fn formulas_of(node: Node) -> Vec<String> {
    node.children().filter(|n| n.has_tag_name((MAIN, "formula"))).map(|n| n.text().unwrap_or("").to_owned()).collect()
}

fn points_of(node: Node) -> Vec<WorkbookCfPoint> {
    node.children()
        .filter(|n| n.has_tag_name((MAIN, "cfvo")))
        .map(|n| WorkbookCfPoint {
            kind: n.attribute("type").unwrap_or("").to_owned(),
            value: n.attribute("val").unwrap_or("").to_owned(),
            gte: !matches!(n.attribute("gte"), Some("0" | "false")),
        })
        .collect()
}

pub(super) fn argb_of_hex(colour: &str) -> DltResult<String> {
    Ok(format!("FF{}", crate::color::rgb_of_hex(colour)?))
}

fn colour_of(node: Node) -> Option<String> {
    node.children().find(|n| n.has_tag_name((MAIN, "color")))?.attribute("rgb").and_then(hex_of_argb)
}

fn read_rule(node: Node, dxfs: &[WorkbookDxf]) -> Option<WorkbookCfRule> {
    let priority: u32 = node.attribute("priority")?.parse().ok()?;
    let kind = match node.attribute("type")? {
        "cellIs" => WorkbookCfKind::CellIs { operator: node.attribute("operator")?.to_owned(), formulas: formulas_of(node) },
        "containsText" | "notContainsText" | "beginsWith" | "endsWith" => WorkbookCfKind::Text {
            operator: node.attribute("operator")?.to_owned(),
            text: node.attribute("text").unwrap_or("").to_owned(),
        },
        "containsBlanks" | "notContainsBlanks" | "containsErrors" | "notContainsErrors" => {
            let formula = formulas_of(node).into_iter().next().filter(|f| !f.trim().is_empty()).unwrap_or_else(|| {
                let anchor = node.parent().and_then(|p| p.attribute("sqref")).unwrap_or("A1")
                    .split_whitespace().next().unwrap_or("A1").split(':').next().unwrap_or("A1").replace('$', "");
                match node.attribute("type") {
                    Some("containsBlanks") => format!("LEN(TRIM({anchor}))=0"),
                    Some("notContainsBlanks") => format!("LEN(TRIM({anchor}))>0"),
                    Some("containsErrors") => format!("ISERROR({anchor})"),
                    _ => format!("NOT(ISERROR({anchor}))"),
                }
            });
            // DisplayFormat treats an error as nonblank even though TRIM(error) itself fails.
            let formula = if node.attribute("type") == Some("notContainsBlanks") {
                format!("IFERROR({},TRUE)", formula.trim_start_matches('='))
            } else { formula };
            WorkbookCfKind::Expression { formula }
        }
        "expression" => WorkbookCfKind::Expression { formula: formulas_of(node).into_iter().next()? },
        "top10" => WorkbookCfKind::TopBottom {
            bottom: is_on(node.attribute("bottom")),
            percent: is_on(node.attribute("percent")),
            rank: node.attribute("rank").and_then(|v| v.parse().ok()).unwrap_or(10),
        },
        "aboveAverage" => WorkbookCfKind::AboveAverage {
            above: node.attribute("aboveAverage") != Some("0"),
            equal_average: is_on(node.attribute("equalAverage")),
            std_dev: node.attribute("stdDev").and_then(|v| v.parse().ok()).unwrap_or(0),
        },
        "duplicateValues" => WorkbookCfKind::Duplicate { unique: false },
        "uniqueValues" => WorkbookCfKind::Duplicate { unique: true },
        "timePeriod" => WorkbookCfKind::TimePeriod { period: node.attribute("timePeriod")?.to_owned() },
        "colorScale" => {
            let scale = kid(node, MAIN, "colorScale")?;
            let colours: Vec<String> = scale.children().filter(|n| n.has_tag_name((MAIN, "color"))).filter_map(|n| n.attribute("rgb").and_then(hex_of_argb)).collect();
            WorkbookCfKind::ColorScale { points: points_of(scale), colors: colours }
        }
        "dataBar" => {
            let bar = kid(node, MAIN, "dataBar")?;
            let points = points_of(bar);
            WorkbookCfKind::DataBar {
                min: points.first()?.clone(),
                max: points.get(1)?.clone(),
                color: colour_of(bar)?,
                show_value: bar.attribute("showValue") != Some("0"),
                options: None,
            }
        }
        "iconSet" => {
            let set = kid(node, MAIN, "iconSet")?;
            WorkbookCfKind::IconSet {
                set: set.attribute("iconSet").unwrap_or("3TrafficLights1").to_owned(),
                points: points_of(set),
                reverse: is_on(set.attribute("reverse")),
                show_value: set.attribute("showValue") != Some("0"),
            }
        }
        _ => return None,
    };
    let takes_format = !matches!(kind, WorkbookCfKind::ColorScale { .. } | WorkbookCfKind::DataBar { .. } | WorkbookCfKind::IconSet { .. });
    let format = if takes_format { node.attribute("dxfId").and_then(|v| v.parse::<usize>().ok()).and_then(|i| dxfs.get(i).cloned()) } else { None };
    Some(WorkbookCfRule { priority, stop_if_true: is_on(node.attribute("stopIfTrue")), kind, format })
}

// ---------------------------------------------------------------------------------------------------------------------
// Rule XML
// ---------------------------------------------------------------------------------------------------------------------

/// Excel's formula text: no leading `=`, and the `_xlfn.` prefix on newer functions.
fn formula_text(formula: &str) -> String {
    crate::xlfn::with_prefixes(formula.strip_prefix('=').unwrap_or(formula))
}

fn formula_elements(formulas: &[String]) -> DltResult<String> {
    formulas.iter().map(|f| Ok(format!("<formula>{}</formula>", xml::escape_text(&formula_text(f))?))).collect()
}

/// The `cfRule` for `rule` at `priority`, anchored at `anchor` (top-left cell of the range; relative references are written against it).
fn rule_xml(rule: &WorkbookCfRule, priority: u32, anchor: &str, dxf: Option<usize>, guid: Option<&str>) -> DltResult<String> {
    let takes_format = !matches!(rule.kind, WorkbookCfKind::ColorScale { .. } | WorkbookCfKind::DataBar { .. } | WorkbookCfKind::IconSet { .. });
    let dxf_attr = match (dxf, takes_format) {
        (Some(index), true) => format!(r#" dxfId="{index}""#),
        _ => String::new(),
    };
    let stop = if rule.stop_if_true && takes_format { r#" stopIfTrue="1""# } else { "" };
    let p = priority;
    Ok(match &rule.kind {
        WorkbookCfKind::CellIs { operator, formulas } => format!(
            r#"<cfRule type="cellIs"{dxf_attr} priority="{p}"{stop} operator="{}">{}</cfRule>"#,
            xml::escape_attr(operator)?,
            formula_elements(formulas)?
        ),
        WorkbookCfKind::Text { operator, text } => {
            let quoted = format!("\"{}\"", text.replace('"', "\"\""));
            let (kind, formula) = match operator.as_str() {
                "containsText" => ("containsText", format!("NOT(ISERROR(SEARCH({quoted},{anchor})))")),
                "notContains" => ("notContainsText", format!("ISERROR(SEARCH({quoted},{anchor}))")),
                "beginsWith" => ("beginsWith", format!("LEFT({anchor},LEN({quoted}))={quoted}")),
                "endsWith" => ("endsWith", format!("RIGHT({anchor},LEN({quoted}))={quoted}")),
                _ => return Err(invalid("text rules take containsText, notContains, beginsWith or endsWith")),
            };
            format!(
                r#"<cfRule type="{kind}"{dxf_attr} priority="{p}"{stop} operator="{}" text="{}"><formula>{}</formula></cfRule>"#,
                xml::escape_attr(operator)?,
                xml::escape_attr(text)?,
                xml::escape_text(&formula)?
            )
        }
        WorkbookCfKind::Expression { formula } => format!(
            r#"<cfRule type="expression"{dxf_attr} priority="{p}"{stop}><formula>{}</formula></cfRule>"#,
            xml::escape_text(&formula_text(formula))?
        ),
        WorkbookCfKind::TopBottom { bottom, percent, rank } => format!(
            r#"<cfRule type="top10"{dxf_attr} priority="{p}"{}{} rank="{rank}"/>"#,
            if *percent { r#" percent="1""# } else { "" },
            if *bottom { r#" bottom="1""# } else { "" }
        ),
        WorkbookCfKind::AboveAverage { above, equal_average, std_dev } => format!(
            r#"<cfRule type="aboveAverage"{dxf_attr} priority="{p}"{stop}{}{}{}/>"#,
            if *above { "" } else { r#" aboveAverage="0""# },
            if *equal_average { r#" equalAverage="1""# } else { "" },
            if *std_dev > 0 { format!(r#" stdDev="{std_dev}""#) } else { String::new() }
        ),
        WorkbookCfKind::Duplicate { unique } => format!(
            r#"<cfRule type="{}"{dxf_attr} priority="{p}"{stop}/>"#,
            if *unique { "uniqueValues" } else { "duplicateValues" }
        ),
        WorkbookCfKind::TimePeriod { period } => format!(
            r#"<cfRule type="timePeriod"{dxf_attr} priority="{p}"{stop} timePeriod="{}"><formula>{}</formula></cfRule>"#,
            xml::escape_attr(period)?,
            xml::escape_text(&time_period_formula(period, anchor)?)?
        ),
        WorkbookCfKind::ColorScale { points, colors } => {
            if !(points.len() == 2 || points.len() == 3) || points.len() != colors.len() {
                return Err(invalid("a colour scale has 2 or 3 points, each with one colour"));
            }
            let colours: String = colors.iter().map(|c| Ok(format!(r#"<color rgb="{}"/>"#, argb_of_hex(c)?))).collect::<DltResult<_>>()?;
            format!(r#"<cfRule type="colorScale" priority="{p}"><colorScale>{}{colours}</colorScale></cfRule>"#, cfvo_elements(points)?)
        }
        WorkbookCfKind::DataBar { min, max, color, show_value, .. } => {
            let guid = guid.ok_or_else(|| invalid("a data bar needs its x14 GUID"))?;
            let mut min = min.clone();
            let layout = BarLayout::take(&mut min);
            let lengths = if (layout.min, layout.max) == (0, 100) { String::new() } else {
                format!(r#" minLength="{}" maxLength="{}""#, layout.min, layout.max)
            };
            format!(
                r#"<cfRule type="dataBar" priority="{p}"><dataBar{lengths}{}>{}<color rgb="{}"/></dataBar><extLst><ext uri="{DATA_BAR_RULE_EXT}" xmlns:x14="{X14}"><x14:id>{guid}</x14:id></ext></extLst></cfRule>"#,
                if *show_value { "" } else { r#" showValue="0""# },
                cfvo_elements(&[min, max.clone()])?,
                argb_of_hex(color)?
            )
        }
        WorkbookCfKind::IconSet { set, points, reverse, show_value } => {
            let count: usize = set.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0);
            if count != points.len() || !(3..=5).contains(&count) {
                return Err(invalid("an icon set has one threshold per icon (3, 4 or 5)"));
            }
            format!(
                r#"<cfRule type="iconSet" priority="{p}"><iconSet{}{}{}>{}</iconSet></cfRule>"#,
                if set == "3TrafficLights1" { String::new() } else { format!(r#" iconSet="{}""#, xml::escape_attr(set)?) },
                if *show_value { "" } else { r#" showValue="0""# },
                if *reverse { r#" reverse="1""# } else { "" },
                cfvo_elements(points)?
            )
        }
    })
}

fn cfvo_elements(points: &[WorkbookCfPoint]) -> DltResult<String> {
    points
        .iter()
        .map(|p| {
            let needs_value = !matches!(p.kind.as_str(), "min" | "max");
            let value = if needs_value { format!(r#" val="{}""#, xml::escape_attr(&p.value)?) } else { String::new() };
            let gte = if p.gte || !needs_value { "" } else { r#" gte="0""# };
            Ok(format!(r#"<cfvo type="{}"{value}{gte}/>"#, xml::escape_attr(&p.kind)?))
        })
        .collect()
}

/// Excel's formula for each `timePeriod` (spec-c.md section 1.2; written by Excel 16 for C1, the anchor here).
fn time_period_formula(period: &str, anchor: &str) -> DltResult<String> {
    let a = anchor;
    Ok(match period {
        "today" => format!("FLOOR({a},1)=TODAY()"),
        "yesterday" => format!("FLOOR({a},1)=TODAY()-1"),
        "tomorrow" => format!("FLOOR({a},1)=TODAY()+1"),
        "last7Days" => format!("AND(TODAY()-FLOOR({a},1)<=6,FLOOR({a},1)<=TODAY())"),
        "thisWeek" => format!("AND(TODAY()-ROUNDDOWN({a},0)<=WEEKDAY(TODAY())-1,ROUNDDOWN({a},0)-TODAY()<=7-WEEKDAY(TODAY()))"),
        "lastWeek" => format!("AND(TODAY()-ROUNDDOWN({a},0)>=(WEEKDAY(TODAY())),TODAY()-ROUNDDOWN({a},0)<(WEEKDAY(TODAY())+7))"),
        "nextWeek" => format!("AND(ROUNDDOWN({a},0)-TODAY()>(7-WEEKDAY(TODAY())),ROUNDDOWN({a},0)-TODAY()<(15-WEEKDAY(TODAY())))"),
        "thisMonth" => format!("AND(MONTH({a})=MONTH(TODAY()),YEAR({a})=YEAR(TODAY()))"),
        "lastMonth" => format!("AND(MONTH({a})=MONTH(EDATE(TODAY(),0-1)),YEAR({a})=YEAR(EDATE(TODAY(),0-1)))"),
        "nextMonth" => format!("AND(MONTH({a})=MONTH(EDATE(TODAY(),0+1)),YEAR({a})=YEAR(EDATE(TODAY(),0+1)))"),
        _ => return Err(invalid("unknown time period")),
    })
}

// ---------------------------------------------------------------------------------------------------------------------
// x14 data bars (worksheet extLst)
// ---------------------------------------------------------------------------------------------------------------------

/// Where the x14 conditional formats sit in the worksheet `extLst`: the list, its `x14` extension and their containers.
struct X14Place<'a, 'i> {
    ext_list: Option<Node<'a, 'i>>,
    sheet_ext: Option<Node<'a, 'i>>,
    containers: Vec<Node<'a, 'i>>,
}

fn x14_place<'a, 'i>(root: Node<'a, 'i>) -> X14Place<'a, 'i> {
    let ext_list = root.children().find(|n| n.has_tag_name((MAIN, "extLst")));
    let sheet_ext = ext_list.and_then(|list| list.children().find(|n| n.has_tag_name((MAIN, "ext")) && n.attribute("uri") == Some(SHEET_EXT)));
    let containers = sheet_ext.map(|ext| ext.children().filter(|n| n.has_tag_name((X14, "conditionalFormattings"))).collect()).unwrap_or_default();
    X14Place { ext_list, sheet_ext, containers }
}

/// Every x14 conditional format (`x14:conditionalFormatting`) of the worksheet, in document order.
fn x14_entries<'a, 'i>(root: Node<'a, 'i>) -> Vec<Node<'a, 'i>> {
    x14_place(root).containers.iter().flat_map(|c| c.children().filter(|n| n.has_tag_name((X14, "conditionalFormatting")))).collect()
}

/// The splice that appends the x14 `entries` (XML) to the worksheet's x14 conditional formats. The containers are created when missing.
fn x14_insert(sheet: &[u8], place: &X14Place, root: &Range<usize>, entries: &str) -> DltResult<xml::Splice> {
    Ok(match (place.ext_list, place.sheet_ext, place.containers.first()) {
        (_, _, Some(container)) => xml::insert_child(sheet, &container.range(), None, entries)?,
        (_, Some(ext), None) => xml::insert_child(sheet, &ext.range(), None, &format!("<x14:conditionalFormattings>{entries}</x14:conditionalFormattings>"))?,
        (Some(list), None, None) => xml::insert_child(
            sheet,
            &list.range(),
            None,
            &format!(r#"<ext uri="{SHEET_EXT}" xmlns:x14="{X14}"><x14:conditionalFormattings>{entries}</x14:conditionalFormattings></ext>"#),
        )?,
        (None, _, None) => xml::insert_child(
            sheet,
            root,
            None,
            &format!(r#"<extLst><ext uri="{SHEET_EXT}" xmlns:x14="{X14}"><x14:conditionalFormattings>{entries}</x14:conditionalFormattings></ext></extLst>"#),
        )?,
    })
}

/// Appends the x14 `entries` (XML) to the worksheet.
fn add_x14_entries(sheet: &[u8], entries: &str) -> DltResult<Vec<u8>> {
    let doc = document(sheet)?;
    let root = doc.root_element();
    let splice = x14_insert(sheet, &x14_place(root), &root.range(), entries)?;
    xml::apply_checked(sheet, vec![splice])
}

/// Whether the rule is an icon set that only the x14 part can hold (3 stars, 3 triangles, 5 boxes).
fn x14_only(rule: &WorkbookCfRule) -> bool {
    matches!(&rule.kind, WorkbookCfKind::IconSet { set, .. } if cond_x14::is_x14_icon_set(set))
}

/// The x14 entry of an x14-only icon-set rule at `priority` over the sqref `key`. Its GUID only links the entry to the rule.
fn x14_rule_entry(rule: &WorkbookCfRule, priority: u32, key: &str) -> DltResult<String> {
    match &rule.kind {
        WorkbookCfKind::IconSet { set, points, reverse, show_value } => cond_x14::icon_entry(&new_guid(priority), priority, key, set, points, *reverse, *show_value),
        _ => Err(invalid("only an icon set is written in the x14 part")),
    }
}

/// The sqref text of an x14 entry (`xm:sqref`).
fn x14_sqref(entry: Node) -> String {
    entry.children().find(|n| n.has_tag_name((XM, "sqref"))).and_then(|n| n.text()).unwrap_or("").to_owned()
}

/// The two thresholds of a data bar rule (`dataBar/cfvo`).
fn data_bar_points(rule: Node) -> DltResult<(WorkbookCfPoint, WorkbookCfPoint)> {
    let bar = kid(rule, MAIN, "dataBar").ok_or_else(|| invalid("a data bar rule has no dataBar"))?;
    let points = points_of(bar);
    match (points.first(), points.get(1)) {
        (Some(min), Some(max)) => Ok((min.clone(), max.clone())),
        _ => Err(invalid("a data bar needs two thresholds")),
    }
}

/// Replaces the x14 entry of the data bar with the sheet priority `priority` by an entry with `options`.
fn set_data_bar_options(sheet: &[u8], priority: u32, options: &WorkbookDataBarOptions, layout: Option<BarLayout>) -> DltResult<Vec<u8>> {
    let found = find_rule(sheet, priority)?;
    let guid = match (&found.guid, found.x14) {
        (Some(guid), false) => guid.clone(),
        _ => return Err(invalid("data bar options apply to a data bar")),
    };
    let doc = document(sheet)?;
    let bar = rule_nodes(&doc).into_iter().find(|n| n.range() == found.rule).ok_or_else(|| invalid("no conditional-format rule has that priority"))?;
    let (mut min, max) = data_bar_points(bar)?;
    let entry = x14_entries(doc.root_element())
        .into_iter()
        .find(|e| e.children().any(|c| c.has_tag_name((X14, "cfRule")) && c.attribute("id") == Some(guid.as_str())))
        .ok_or_else(|| invalid("the data bar has no x14 entry"))?;
    let key = sqref::to_list(&sqref::parse_list(&found.block_sqref)?);
    let old = entry.descendants().find(|n| n.has_tag_name((X14, "dataBar")));
    if let Some(main) = kid(bar, MAIN, "dataBar") {
        layout.unwrap_or_else(|| cond_x14::bar_layout(main, old)).attach(&mut min);
    }
    let replacement = cond_x14::data_bar_entry(&guid, &key, &min, &max, options)?;
    xml::apply_checked(sheet, vec![xml::replace_element(&entry.range(), &replacement)])
}

/// The Excel 2010 options of the data bar with the sheet priority `priority`, read from its x14 entry. `None` when that rule is not a data bar.
/// A separate lookup used by the XML round-trip tests.
#[cfg(test)]
pub(crate) fn data_bar_options(sheet: &[u8], priority: u32) -> DltResult<Option<WorkbookDataBarOptions>> {
    let found = find_rule(sheet, priority)?;
    let (Some(guid), false) = (found.guid.as_deref(), found.x14) else { return Ok(None) };
    let doc = document(sheet)?;
    let entry = x14_entries(doc.root_element()).into_iter().find(|e| e.children().any(|c| c.has_tag_name((X14, "cfRule")) && c.attribute("id") == Some(guid)));
    let bar = entry
        .and_then(|e| e.children().find(|n| n.has_tag_name((X14, "cfRule"))))
        .and_then(|rule| rule.children().find(|n| n.has_tag_name((X14, "dataBar"))));
    Ok(Some(bar.map(cond_x14::read_options).unwrap_or_default()))
}

/// Makes the worksheet `extLst` agree with the data bars: an x14 entry for every data bar (keyed by its GUID), the entry's
/// sqref equal to its block, and no data-bar entry for a GUID that no rule uses. Icon-set entries are left as they are.
/// Runs after every conditional-format edit.
fn sync_x14(sheet: &[u8]) -> DltResult<Vec<u8>> {
    let doc = document(sheet)?;
    let root = doc.root_element();
    // Wanted entries: GUID -> (block sqref, rule node).
    let mut wanted: Vec<(String, String, Node)> = Vec::new();
    for block in root.children().filter(|n| n.has_tag_name((MAIN, "conditionalFormatting"))) {
        let sqref = sqref::to_list(&sqref::parse_list(block.attribute("sqref").unwrap_or(""))?);
        for rule in block.children().filter(|n| n.has_tag_name((MAIN, "cfRule"))) {
            if let Some(guid) = data_bar_guid_of(rule) {
                wanted.push((guid, sqref.clone(), rule));
            }
        }
    }
    let place = x14_place(root);
    let mut splices = Vec::new();
    let mut present: BTreeSet<String> = BTreeSet::new();
    let mut orphans: Vec<Vec<Range<usize>>> = vec![Vec::new(); place.containers.len()];
    let mut kept: Vec<usize> = vec![0; place.containers.len()];
    for (index, container) in place.containers.iter().enumerate() {
        for entry in container.children().filter(|n| n.has_tag_name((X14, "conditionalFormatting"))) {
            let rule = entry.children().find(|n| n.has_tag_name((X14, "cfRule")));
            // Only data-bar entries follow the blocks. Icon-set entries and anything else stay as they are.
            let Some(id) = rule.filter(|r| r.attribute("type") == Some("dataBar")).and_then(|r| r.attribute("id")) else {
                kept[index] += 1;
                continue;
            };
            match wanted.iter().find(|(guid, _, _)| guid == id) {
                None => orphans[index].push(entry.range()),
                Some((_, sqref, _)) => {
                    present.insert(id.to_owned());
                    kept[index] += 1;
                    if let Some(text) = entry.children().find(|n| n.has_tag_name((XM, "sqref"))) {
                        if text.text().unwrap_or("") != sqref {
                            splices.push(xml::set_text(sheet, &text.range(), sqref)?);
                        }
                    }
                }
            }
        }
    }
    // A data bar without an entry gets one with Excel's defaults (gradient, no border, no axis).
    let mut fresh = String::new();
    for (guid, sqref, rule) in wanted.iter().filter(|(guid, _, _)| !present.contains(guid)) {
        let (min, max) = data_bar_points(*rule)?;
        fresh.push_str(&cond_x14::data_bar_entry(guid, sqref, &min, &max, &WorkbookDataBarOptions::default())?);
    }
    // Orphans go. A container left with no entry goes too, then the extension and the list when nothing else is in them.
    let fresh_into_first = !fresh.is_empty() && !place.containers.is_empty();
    let emptied: Vec<bool> = (0..place.containers.len()).map(|i| kept[i] == 0 && !(i == 0 && fresh_into_first)).collect();
    let emptied_count = emptied.iter().filter(|e| **e).count();
    let ext_emptied = place.sheet_ext.is_some_and(|ext| emptied_count > 0 && ext.children().filter(|n| n.is_element()).count() == emptied_count);
    let list_emptied = ext_emptied && place.ext_list.is_some_and(|list| list.children().filter(|n| n.is_element()).count() == 1);
    if list_emptied {
        if let Some(list) = place.ext_list {
            splices.push(xml::remove_element(&list.range()));
        }
    } else if ext_emptied {
        if let Some(ext) = place.sheet_ext {
            splices.push(xml::remove_element(&ext.range()));
        }
    } else {
        for (i, container) in place.containers.iter().enumerate() {
            if emptied[i] {
                splices.push(xml::remove_element(&container.range()));
            } else {
                splices.extend(orphans[i].iter().map(xml::remove_element));
            }
        }
    }
    if !fresh.is_empty() {
        splices.push(x14_insert(sheet, &place, &root.range(), &fresh)?);
    }
    if splices.is_empty() {
        return Ok(sheet.to_vec());
    }
    xml::apply_checked(sheet, splices)
}

// ---------------------------------------------------------------------------------------------------------------------
// Differential formats (styles.xml dxfs)
// ---------------------------------------------------------------------------------------------------------------------

fn read_dxfs(styles: &[u8]) -> DltResult<Vec<WorkbookDxf>> {
    if styles.is_empty() {
        return Ok(Vec::new());
    }
    let doc = document(styles)?;
    let Some(dxfs) = doc.root_element().children().find(|n| n.has_tag_name((MAIN, "dxfs"))) else { return Ok(Vec::new()) };
    Ok(dxfs.children().filter(|n| n.has_tag_name((MAIN, "dxf"))).map(read_dxf).collect())
}

fn read_dxf(node: Node) -> WorkbookDxf {
    let font = kid(node, MAIN, "font");
    let flag = |name: &str| font.and_then(|f| kid(f, MAIN, name)).map(|e| !matches!(e.attribute("val"), Some("0" | "false")));
    let font_colour = font.and_then(|f| kid(f, MAIN, "color")).and_then(|c| c.attribute("rgb")).and_then(hex_of_argb);
    let fill = kid(node, MAIN, "fill")
        .and_then(|f| kid(f, MAIN, "patternFill"))
        .and_then(|p| kid(p, MAIN, "bgColor").or_else(|| kid(p, MAIN, "fgColor")))
        .and_then(|c| c.attribute("rgb"))
        .and_then(hex_of_argb);
    WorkbookDxf { fill, font_color: font_colour, bold: flag("b"), italic: flag("i"), strikethrough: flag("strike") }
}

fn dxf_xml(dxf: &WorkbookDxf) -> DltResult<String> {
    let mut font = String::new();
    if let Some(b) = dxf.bold {
        font.push_str(if b { "<b/>" } else { r#"<b val="0"/>"# });
    }
    if let Some(i) = dxf.italic {
        font.push_str(if i { "<i/>" } else { r#"<i val="0"/>"# });
    }
    if let Some(s) = dxf.strikethrough {
        font.push_str(if s { "<strike/>" } else { r#"<strike val="0"/>"# });
    }
    if let Some(colour) = &dxf.font_color {
        font.push_str(&format!(r#"<color rgb="{}"/>"#, argb_of_hex(colour)?));
    }
    let mut out = String::from("<dxf>");
    if !font.is_empty() {
        out.push_str(&format!("<font>{font}</font>"));
    }
    if let Some(fill) = &dxf.fill {
        out.push_str(&format!(r#"<fill><patternFill><bgColor rgb="{}"/></patternFill></fill>"#, argb_of_hex(fill)?));
    }
    out.push_str("</dxf>");
    Ok(out)
}

/// The dxf index for `rule` (none when the rule has no format), appending a new dxf when no existing one is equal.
fn dxf_for(styles: &[u8], rule: &WorkbookCfRule) -> DltResult<(Option<usize>, Vec<u8>)> {
    let takes_format = !matches!(rule.kind, WorkbookCfKind::ColorScale { .. } | WorkbookCfKind::DataBar { .. } | WorkbookCfKind::IconSet { .. });
    let Some(format) = rule.format.as_ref().filter(|_| takes_format) else { return Ok((None, styles.to_vec())) };
    let wanted = normalized_dxf(format)?;
    let existing = read_dxfs(styles)?;
    if let Some(index) = existing.iter().position(|d| *d == wanted) {
        return Ok((Some(index), styles.to_vec()));
    }
    let xml_dxf = dxf_xml(&wanted)?;
    let doc = document(styles)?;
    let root = doc.root_element();
    let next = existing.len();
    let updated = match root.children().find(|n| n.has_tag_name((MAIN, "dxfs"))) {
        Some(dxfs) if !xml::is_self_closing(styles, &dxfs.range())? => {
            let insert = xml::insert_child(styles, &dxfs.range(), None, &xml_dxf)?;
            let count = xml::set_attribute(styles, &dxfs.range(), "count", &(next + 1).to_string())?;
            xml::apply_checked(styles, vec![insert, count])?
        }
        Some(dxfs) => xml::apply_checked(styles, vec![xml::replace_element(&dxfs.range(), &format!(r#"<dxfs count="1">{xml_dxf}</dxfs>"#))])?,
        None => {
            let before = root.children().filter(|n| n.is_element()).find(|n| matches!(n.tag_name().name(), "tableStyles" | "colors" | "extLst")).map(|n| n.range().start);
            let fragment = format!(r#"<dxfs count="1">{xml_dxf}</dxfs>"#);
            xml::apply_checked(styles, vec![xml::insert_child(styles, &root.range(), before, &fragment)?])?
        }
    };
    Ok((Some(next), updated))
}

/// The dxf with its colours in the `#RRGGBB` form that [`read_dxf`] returns, so equal formats compare equal.
fn normalized_dxf(dxf: &WorkbookDxf) -> DltResult<WorkbookDxf> {
    let colour = |c: &Option<String>| -> DltResult<Option<String>> {
        c.as_ref().map(|v| argb_of_hex(v).map(|argb| hex_of_argb(&argb).unwrap_or_default())).transpose()
    };
    Ok(WorkbookDxf {
        fill: colour(&dxf.fill)?,
        font_color: colour(&dxf.font_color)?,
        bold: dxf.bold,
        italic: dxf.italic,
        strikethrough: dxf.strikethrough,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHEET: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="2"><c r="A2"><v>3</v></c></row></sheetData><pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/></worksheet>"#;
    const STYLES: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><fonts count="1"><font><sz val="11"/></font></fonts><cellXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/></cellXfs><tableStyles count="0"/></styleSheet>"#;

    #[test]
    fn blank_and_error_rules_without_cached_formulas_use_the_first_anchor() {
        for (kind, expected) in [
            ("containsBlanks", "LEN(TRIM(C3))=0"), ("notContainsBlanks", "IFERROR(LEN(TRIM(C3))>0,TRUE)"),
            ("containsErrors", "ISERROR(C3)"), ("notContainsErrors", "NOT(ISERROR(C3))"),
        ] {
            let xml = format!(r#"<worksheet xmlns="{MAIN}"><conditionalFormatting sqref="C3:C7 E1"><cfRule type="{kind}" priority="1"/></conditionalFormatting></worksheet>"#);
            let blocks = view(xml.as_bytes(), STYLES.as_bytes()).unwrap();
            assert_eq!(blocks[0].rules[0].kind, WorkbookCfKind::Expression { formula: expected.into() });
        }
    }

    #[test]
    fn copying_an_imported_bar_keeps_its_lengths_direction_and_threshold() {
        let mut min = WorkbookCfPoint { kind: "num".into(), value: "-8".into(), gte: true };
        let layout = BarLayout { min: 20, max: 80, rtl: true };
        layout.attach(&mut min);
        let kind = WorkbookCfKind::DataBar { min, max: WorkbookCfPoint { kind: "max".into(), value: String::new(), gte: true },
            color: "#638EC6".into(), show_value: true, options: Some(Default::default()) };
        let rule = WorkbookCfRule { priority: 1, kind, format: None, stop_if_true: false };
        let (sheet, styles) = apply(SHEET.as_bytes(), STYLES.as_bytes(), &OfficeEdit::AddConditionalFormat { range: "A2:A7".into(), rule }).unwrap();
        let xml = std::str::from_utf8(&sheet).unwrap();
        assert!(xml.contains(r#"minLength="20" maxLength="80" direction="rightToLeft""#));
        let mut blocks = view(&sheet, &styles).unwrap();
        let WorkbookCfKind::DataBar { min, .. } = &mut blocks[0].rules[0].kind else { panic!() };
        assert_eq!(BarLayout::take(min), layout);
        assert_eq!(min.value, "-8");
    }

    fn cell_rule(priority: u32, operator: &str, value: &str) -> WorkbookCfRule {
        WorkbookCfRule {
            priority,
            stop_if_true: true,
            kind: WorkbookCfKind::CellIs { operator: operator.into(), formulas: vec![value.into()] },
            format: None,
        }
    }

    fn add(sheet: &[u8], styles: &[u8], range: &str, rule: WorkbookCfRule) -> (Vec<u8>, Vec<u8>) {
        apply(sheet, styles, &OfficeEdit::AddConditionalFormat { range: range.into(), rule }).unwrap()
    }

    fn text(bytes: &[u8]) -> String {
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[test]
    fn cell_rule_matches_excel_xml() {
        let (sheet, _) = add(SHEET.as_bytes(), STYLES.as_bytes(), "A2:A21", cell_rule(0, "greaterThan", "=10"));
        let out = text(&sheet);
        assert!(out.contains(r#"<conditionalFormatting sqref="A2:A21"><cfRule type="cellIs" priority="1" stopIfTrue="1" operator="greaterThan"><formula>10</formula></cfRule></conditionalFormatting>"#), "{out}");
        // The block is placed before pageMargins, as the schema order requires.
        assert!(out.find("<conditionalFormatting").unwrap() < out.find("<pageMargins").unwrap());
    }

    #[test]
    fn rules_on_one_range_share_a_block_and_take_the_next_priority() {
        let (sheet, styles) = add(SHEET.as_bytes(), STYLES.as_bytes(), "A2:A21", cell_rule(0, "greaterThan", "10"));
        let (sheet, _) = add(&sheet, &styles, "A2:A21", cell_rule(0, "greaterThan", "5"));
        let out = text(&sheet);
        assert_eq!(out.matches("<conditionalFormatting ").count(), 1, "{out}");
        assert!(out.contains(r#"priority="2" stopIfTrue="1" operator="greaterThan"><formula>5</formula>"#));
        let blocks = view(sheet.as_slice(), &styles).unwrap();
        assert_eq!(blocks[0].rules.iter().map(|r| r.priority).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn move_and_delete_renumber_the_priorities() {
        let (sheet, styles) = add(SHEET.as_bytes(), STYLES.as_bytes(), "A2:A21", cell_rule(0, "greaterThan", "10"));
        let (sheet, styles) = add(&sheet, &styles, "A2:A21", cell_rule(0, "greaterThan", "5"));
        let (sheet, styles) = apply(&sheet, &styles, &OfficeEdit::MoveConditionalFormat { priority: 2, to: 1 }).unwrap();
        let out = text(&sheet);
        // The rule written second (value 5) now has priority 1; the XML order stays as it was.
        assert!(out.contains(r#"priority="2" stopIfTrue="1" operator="greaterThan"><formula>10</formula>"#), "{out}");
        assert!(out.contains(r#"priority="1" stopIfTrue="1" operator="greaterThan"><formula>5</formula>"#), "{out}");
        let (sheet, _) = apply(&sheet, &styles, &OfficeEdit::DeleteConditionalFormat { priority: 1 }).unwrap();
        let out = text(&sheet);
        assert!(out.contains(r#"priority="1" stopIfTrue="1" operator="greaterThan"><formula>10</formula>"#), "{out}");
        assert!(!out.contains("<formula>5</formula>"));
    }

    #[test]
    fn deleting_the_last_rule_removes_its_block() {
        let (sheet, styles) = add(SHEET.as_bytes(), STYLES.as_bytes(), "A2:A21", cell_rule(0, "lessThan", "1"));
        let (sheet, _) = apply(&sheet, &styles, &OfficeEdit::DeleteConditionalFormat { priority: 1 }).unwrap();
        assert!(!text(&sheet).contains("conditionalFormatting"));
    }

    #[test]
    fn text_rules_write_excels_formulas() {
        let rule = WorkbookCfRule {
            priority: 0,
            stop_if_true: true,
            kind: WorkbookCfKind::Text { operator: "containsText".into(), text: "사".into() },
            format: None,
        };
        let (sheet, _) = add(SHEET.as_bytes(), STYLES.as_bytes(), "B2:B21", rule);
        assert!(text(&sheet).contains(r#"<cfRule type="containsText" priority="1" stopIfTrue="1" operator="containsText" text="사"><formula>NOT(ISERROR(SEARCH("사",B2)))</formula></cfRule>"#));
    }

    #[test]
    fn expression_escapes_greater_than_and_drops_the_equals_sign() {
        let rule = WorkbookCfRule {
            priority: 0,
            stop_if_true: true,
            kind: WorkbookCfKind::Expression { formula: "=$P2>10".into() },
            format: None,
        };
        let (sheet, _) = add(SHEET.as_bytes(), STYLES.as_bytes(), "A2:A21", rule);
        assert!(text(&sheet).contains(r#"<cfRule type="expression" priority="1" stopIfTrue="1"><formula>$P2&gt;10</formula></cfRule>"#));
    }

    #[test]
    fn dxf_is_appended_once_and_reused() {
        let format = WorkbookDxf { fill: Some("#FFC7CE".into()), ..Default::default() };
        let rule = WorkbookCfRule { priority: 0, stop_if_true: true, kind: WorkbookCfKind::CellIs { operator: "greaterThan".into(), formulas: vec!["10".into()] }, format: Some(format.clone()) };
        let (sheet, styles) = add(SHEET.as_bytes(), STYLES.as_bytes(), "A2:A21", rule.clone());
        let (sheet, styles) = add(&sheet, &styles, "C2:C21", rule);
        let styles_text = text(&styles);
        assert_eq!(styles_text.matches("<dxf>").count(), 1, "{styles_text}");
        assert!(styles_text.contains(r#"<dxfs count="1"><dxf><fill><patternFill><bgColor rgb="FFFFC7CE"/></patternFill></fill></dxf></dxfs>"#), "{styles_text}");
        assert!(text(&sheet).contains(r#"<cfRule type="cellIs" dxfId="0" priority="1" stopIfTrue="1" operator="greaterThan">"#));
        assert_eq!(read_dxfs(&styles).unwrap(), vec![format]);
    }

    #[test]
    fn data_bar_writes_the_x14_pair_and_round_trips() {
        let rule = WorkbookCfRule {
            priority: 0,
            stop_if_true: false,
            kind: WorkbookCfKind::DataBar { min: WorkbookCfPoint { kind: "min".into(), value: String::new(), gte: true }, max: WorkbookCfPoint { kind: "max".into(), value: String::new(), gte: true }, color: "#638EC6".into(), show_value: true, options: None },
            format: None,
        };
        let (sheet, _) = add(SHEET.as_bytes(), STYLES.as_bytes(), "A2:A21", rule.clone());
        let out = text(&sheet);
        assert!(out.contains(r#"<cfRule type="dataBar" priority="1"><dataBar><cfvo type="min"/><cfvo type="max"/><color rgb="FF638EC6"/></dataBar><extLst><ext uri="{B025F937-C7B1-47D3-B67F-A62EFF666E3E}" xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main"><x14:id>{"#), "{out}");
        assert!(out.contains(r#"<extLst><ext uri="{78C0D931-6437-407d-A8EE-F0AAD7539E65}""#));
        assert!(out.contains(r#"<x14:dataBar minLength="0" maxLength="100" negativeBarColorSameAsPositive="1" axisPosition="none"><x14:cfvo type="min"/><x14:cfvo type="max"/></x14:dataBar>"#));
        assert!(out.contains(r#"<xm:sqref>A2:A21</xm:sqref>"#));
        // The read path gives the rule back.
        let blocks = view(sheet.as_slice(), STYLES.as_bytes()).unwrap();
        let mut expected = rule.kind;
        let WorkbookCfKind::DataBar { options, .. } = &mut expected else { panic!("not a data bar") };
        *options = Some(WorkbookDataBarOptions::default());
        assert_eq!(blocks[0].rules[0].kind, expected);
        // Deleting the rule removes its x14 entry as well.
        let (sheet, _) = apply(&sheet, STYLES.as_bytes(), &OfficeEdit::DeleteConditionalFormat { priority: 1 }).unwrap();
        assert!(!text(&sheet).contains("x14:conditionalFormatting"));
    }

    #[test]
    fn clear_cuts_the_range_out_of_every_rule() {
        let (sheet, styles) = add(SHEET.as_bytes(), STYLES.as_bytes(), "A2:A21", cell_rule(0, "greaterThan", "10"));
        let (sheet, _) = apply(&sheet, &styles, &OfficeEdit::ClearConditionalFormats { range: "A5:A21".into() }).unwrap();
        assert!(text(&sheet).contains(r#"<conditionalFormatting sqref="A2:A4">"#), "{}", text(&sheet));
    }

    #[test]
    fn time_period_formulas_match_the_saved_excel_xml() {
        assert_eq!(time_period_formula("thisMonth", "C2").unwrap(), "AND(MONTH(C2)=MONTH(TODAY()),YEAR(C2)=YEAR(TODAY()))");
        assert_eq!(time_period_formula("last7Days", "C1").unwrap(), "AND(TODAY()-FLOOR(C1,1)<=6,FLOOR(C1,1)<=TODAY())");
        assert!(time_period_formula("someday", "C1").is_err());
    }

    #[test]
    fn colour_scale_and_icon_set_write_their_thresholds() {
        let scale = WorkbookCfRule {
            priority: 0,
            stop_if_true: false,
            kind: WorkbookCfKind::ColorScale {
                points: vec![WorkbookCfPoint { kind: "min".into(), value: String::new(), gte: true }, WorkbookCfPoint { kind: "percentile".into(), value: "50".into(), gte: true }, WorkbookCfPoint { kind: "max".into(), value: String::new(), gte: true }],
                colors: vec!["#F8696B".into(), "#FFEB84".into(), "#63BE7B".into()],
            },
            format: None,
        };
        let (sheet, _) = add(SHEET.as_bytes(), STYLES.as_bytes(), "A2:A21", scale);
        assert!(text(&sheet).contains(r#"<colorScale><cfvo type="min"/><cfvo type="percentile" val="50"/><cfvo type="max"/><color rgb="FFF8696B"/><color rgb="FFFFEB84"/><color rgb="FF63BE7B"/></colorScale>"#));
        let icons = WorkbookCfRule {
            priority: 0,
            stop_if_true: false,
            kind: WorkbookCfKind::IconSet {
                set: "3TrafficLights1".into(),
                points: vec![WorkbookCfPoint { kind: "percent".into(), value: "0".into(), gte: true }, WorkbookCfPoint { kind: "percent".into(), value: "33".into(), gte: true }, WorkbookCfPoint { kind: "percent".into(), value: "67".into(), gte: true }],
                reverse: false,
                show_value: true,
            },
            format: None,
        };
        let (sheet, _) = add(SHEET.as_bytes(), STYLES.as_bytes(), "A2:A21", icons);
        assert!(text(&sheet).contains(r#"<iconSet><cfvo type="percent" val="0"/><cfvo type="percent" val="33"/><cfvo type="percent" val="67"/></iconSet>"#));
    }

    #[test]
    fn icon_threshold_greater_than_round_trips_as_gte_zero() {
        // Excel 16 writes a "greater than" threshold of an icon set as cfvo gte="0" (icon/icon_flags_gt).
        let greater = |value: &str| WorkbookCfPoint { kind: "num".into(), value: value.into(), gte: false };
        let icons = WorkbookCfRule {
            priority: 0,
            stop_if_true: false,
            kind: WorkbookCfKind::IconSet {
                set: "3Flags".into(),
                points: vec![WorkbookCfPoint { kind: "percent".into(), value: "0".into(), gte: true }, greater("5"), greater("10")],
                reverse: false,
                show_value: true,
            },
            format: None,
        };
        let (sheet, styles) = add(SHEET.as_bytes(), STYLES.as_bytes(), "A1:A16", icons);
        assert!(text(&sheet).contains(r#"<iconSet iconSet="3Flags"><cfvo type="percent" val="0"/><cfvo type="num" val="5" gte="0"/><cfvo type="num" val="10" gte="0"/></iconSet>"#), "{}", text(&sheet));
        let blocks = view(sheet.as_slice(), &styles).unwrap();
        match &blocks[0].rules[0].kind {
            WorkbookCfKind::IconSet { points, .. } => assert_eq!(points.iter().map(|p| p.gte).collect::<Vec<_>>(), vec![true, false, false]),
            other => panic!("{other:?}"),
        }
    }
}
