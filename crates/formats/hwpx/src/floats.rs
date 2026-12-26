//! Floating tables and pictures in the flow model (bugs/hwpx-floating-objects-hidden.md).
//!
//! The file keeps such an object inside the paragraph that holds it, so it is a hidden item of that paragraph, which moves with the
//! text around it (`crate::hidden`). The model also has it as a block of its own right after the paragraph ([`settled`]), and the
//! layout takes its place from [`drawn`]. The id of the block is the id of the item.
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};

use designllm_contracts::{FlowBlock, FlowDocument, Id};
use designllm_flow::HangulFloat;

use crate::hidden::{item_id, placed, Places};
use crate::section::{flow_block, PBlock, PSection};

/// The floating objects of a section by id, those in table cells too.
fn of_section(section: &PSection) -> HashMap<&str, &PBlock> {
    let mut out = HashMap::new();
    crate::export::walk_blocks(&section.blocks, &mut |block| {
        if block.float().is_some() {
            out.insert(block.id(), block);
        }
    });
    out
}

/// The ids of the floating objects of the file.
pub(crate) fn ids(sections: &[PSection]) -> HashSet<&str> {
    sections.iter().flat_map(|section| of_section(section).into_keys()).collect()
}

/// The place of each floating object of `body`, with the paragraph that holds it now.
pub(crate) fn drawn(sections: &[PSection], body: &FlowDocument, places: &Places) -> BTreeMap<Id, HangulFloat> {
    let mut out = BTreeMap::new();
    for (orig, section) in sections.iter().zip(&body.sections) {
        let objects = of_section(orig);
        if objects.is_empty() {
            continue;
        }
        for (host, items) in placed(orig, &section.blocks, places) {
            for (nth, item) in items.iter().enumerate() {
                let id = item_id(&orig.part, item.item);
                if let Some(float) = objects.get(id.as_str()).and_then(|block| block.float()) {
                    out.insert(id, HangulFloat { host: host.clone(), at: item.at, nth: nth as u32, ..float.clone() });
                }
            }
        }
    }
    out
}

fn block_id(block: &FlowBlock) -> &str {
    match block {
        FlowBlock::Paragraph(p) => &p.id,
        FlowBlock::Table(t) => &t.id,
        FlowBlock::Image(n) => &n.id,
        FlowBlock::Opaque { id, .. } => id,
    }
}

/// `body` with every floating object right after the paragraph that holds it now. A document that an earlier version stored has none of
/// them: it gets them as the file has them.
pub(crate) fn settled<'a>(sections: &[PSection], body: &'a FlowDocument, places: &Places) -> Cow<'a, FlowDocument> {
    let mut out = Cow::Borrowed(body);
    for (index, (orig, section)) in sections.iter().zip(&body.sections).enumerate() {
        let objects = of_section(orig);
        if objects.is_empty() {
            continue;
        }
        let hosts: HashMap<String, Vec<String>> = placed(orig, &section.blocks, places)
            .into_iter()
            .map(|(host, items)| (host, items.iter().map(|item| item_id(&orig.part, item.item)).filter(|id| objects.contains_key(id.as_str())).collect()))
            .collect();
        if !in_place(&section.blocks, &hosts, &objects) {
            let blocks = &mut out.to_mut().sections[index].blocks;
            let mut taken = HashMap::new();
            take(blocks, &objects, &mut taken);
            put(blocks, &hosts, &objects, &mut taken);
        }
    }
    out
}

fn in_place(blocks: &[FlowBlock], hosts: &HashMap<String, Vec<String>>, objects: &HashMap<&str, &PBlock>) -> bool {
    let mut expected = [].iter();
    blocks.iter().all(|block| {
        let id = block_id(block);
        let placed = if objects.contains_key(id) { expected.next().is_some_and(|next: &String| next == id) } else { expected.next().is_none() };
        if let FlowBlock::Paragraph(p) = block {
            expected = hosts.get(&p.id).map_or([].iter(), |ids| ids.iter());
        }
        placed && match block {
            FlowBlock::Table(t) => t.rows.iter().flatten().all(|cell| in_place(&cell.blocks, hosts, objects)),
            _ => true,
        }
    }) && expected.next().is_none()
}

fn take(blocks: &mut Vec<FlowBlock>, objects: &HashMap<&str, &PBlock>, out: &mut HashMap<String, FlowBlock>) {
    for mut block in std::mem::take(blocks) {
        if let FlowBlock::Table(t) = &mut block {
            t.rows.iter_mut().flatten().for_each(|cell| take(&mut cell.blocks, objects, out));
        }
        if objects.contains_key(block_id(&block)) {
            out.insert(block_id(&block).to_string(), block);
        } else {
            blocks.push(block);
        }
    }
}

fn put(blocks: &mut Vec<FlowBlock>, hosts: &HashMap<String, Vec<String>>, objects: &HashMap<&str, &PBlock>, taken: &mut HashMap<String, FlowBlock>) {
    for mut block in std::mem::take(blocks) {
        if let FlowBlock::Table(t) = &mut block {
            t.rows.iter_mut().flatten().for_each(|cell| put(&mut cell.blocks, hosts, objects, taken));
        }
        let held = match &block {
            FlowBlock::Paragraph(p) => hosts.get(&p.id),
            _ => None,
        };
        blocks.push(block);
        for id in held.into_iter().flatten() {
            let Some(mut object) = taken.remove(id).or_else(|| objects.get(id.as_str()).map(|block| flow_block(block))) else { continue };
            if let FlowBlock::Table(t) = &mut object {
                t.rows.iter_mut().flatten().for_each(|cell| put(&mut cell.blocks, hosts, objects, taken));
            }
            blocks.push(object);
        }
    }
}
