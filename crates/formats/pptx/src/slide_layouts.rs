//! The slide layouts of a deck: the layouts its slide masters list, and the layout each slide uses.

use designllm_contracts::DltResult;
use designllm_package::opc::{self, Relationship};
use designllm_package::Package;

use crate::ns::{self, NS_P, NS_R};
use crate::xmlx::{child, children, parse};

/// A slide layout of the deck: the part that holds it, and the name its `p:cSld` gives it. A layout without a name is
/// named by its part's file name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayoutInfo {
    pub part: String,
    pub name: String,
}

/// The layouts of every slide master of the deck, in master order. A layout whose part is missing is left out.
pub fn deck_layouts(package: &Package) -> DltResult<Vec<LayoutInfo>> {
    let (presentation, _) = parse(package.part(ns::PRESENTATION_PART)?)?;
    let presentation_rels = opc::parse_rels(package.part(ns::PRESENTATION_RELS_PART)?)?;
    let masters = child(presentation.root_element(), NS_P, "sldMasterIdLst")
        .map(|list| children(list, NS_P, "sldMasterId"))
        .unwrap_or_default();
    let mut layouts = Vec::new();
    for master in masters {
        let Some(rid) = master.attribute((NS_R, "id")) else { continue };
        let Some(rel) = presentation_rels.iter().find(|r| r.id == rid) else { continue };
        let master_part = opc::resolve_target(ns::PRESENTATION_PART, &rel.target)?;
        let master_rels = match package.part(&opc::rels_part_for(&master_part)) {
            Ok(bytes) => opc::parse_rels(bytes)?,
            Err(_) => continue,
        };
        let (master_xml, _) = parse(package.part(&master_part)?)?;
        let Some(list) = child(master_xml.root_element(), NS_P, "sldLayoutIdLst") else { continue };
        for entry in children(list, NS_P, "sldLayoutId") {
            let Some(rid) = entry.attribute((NS_R, "id")) else { continue };
            let Some(rel) = master_rels.iter().find(|r| r.id == rid) else { continue };
            let part = opc::resolve_target(&master_part, &rel.target)?;
            let Ok(bytes) = package.part(&part) else { continue };
            let (layout_xml, _) = parse(bytes)?;
            let name = child(layout_xml.root_element(), NS_P, "cSld")
                .and_then(|common| common.attribute("name"))
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| part.rsplit('/').next().unwrap_or(&part).to_string());
            layouts.push(LayoutInfo { part, name });
        }
    }
    Ok(layouts)
}

/// The layout part a slide uses, resolved from the slide's relationships. None when the slide has no layout relationship.
pub fn slide_layout_part(slide_part: &str, relationships: &[Relationship]) -> DltResult<Option<String>> {
    relationships
        .iter()
        .find(|r| r.rel_type == ns::REL_SLIDE_LAYOUT)
        .map(|r| opc::resolve_target(slide_part, &r.target))
        .transpose()
}
