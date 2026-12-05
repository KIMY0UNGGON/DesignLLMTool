//! Ignored errors of a worksheet (오류 무시, Excel's `ignoredErrors`): one `ignoredError` per sqref, with the attribute of each
//! ignored rule set to 1. The element comes after `pageSetup` and before `smartTags`, `drawing` and the elements that follow
//! it. It is read into the worksheet, and written when an error is ignored or the ignored errors are reset. The rest of the
//! part is copied byte for byte.
use crate::{invalid, sheet};
use designllm_contracts::{DltResult, WorkbookIgnoredError, IGNORABLE_ERROR_ATTRIBUTES};
use designllm_package::{xml, Package};
use roxmltree::Node;

/// The elements that come after `ignoredErrors` in a worksheet (CT_Worksheet order).
const FOLLOWERS: [&str; 10] = [
    "smartTags",
    "drawing",
    "legacyDrawing",
    "legacyDrawingHF",
    "picture",
    "oleObjects",
    "controls",
    "webPublishItems",
    "tableParts",
    "extLst",
];

/// The ignored errors of the worksheet `root`, in file order. An `ignoredError` with no known rule is left out.
pub(crate) fn read(root: Node<'_, '_>) -> Vec<WorkbookIgnoredError> {
    let Some(list) = sheet::child(root, "ignoredErrors") else { return Vec::new() };
    list.children()
        .filter(|n| n.is_element() && n.tag_name().name() == "ignoredError")
        .filter_map(|entry| {
            let sqref = entry.attribute("sqref")?.to_owned();
            let rules: Vec<String> = IGNORABLE_ERROR_ATTRIBUTES
                .iter()
                .filter(|name| matches!(entry.attribute(**name), Some("1" | "true")))
                .map(|name| (*name).to_owned())
                .collect();
            (!rules.is_empty()).then_some(WorkbookIgnoredError { sqref, rules })
        })
        .collect()
}

/// Ignores the errors `rules` (names from `IGNORABLE_ERROR_ATTRIBUTES`) in the cells `sqref` (A1 references or ranges) of the
/// worksheet part `part`. An `ignoredError` with the same `sqref` gets the attributes; otherwise one is added.
pub(crate) fn add(pkg: &mut Package, part: &str, sqref: &str, rules: &[String]) -> DltResult<()> {
    let sqref = sqref.split_whitespace().collect::<Vec<_>>().join(" ");
    if sqref.is_empty() {
        return Err(invalid("an ignored error needs a range"));
    }
    if let Some(unknown) = rules.iter().find(|rule| !IGNORABLE_ERROR_ATTRIBUTES.contains(&rule.as_str())) {
        return Err(invalid(format!("unknown error rule {unknown}")));
    }
    // The rules in the order of the attributes list, once each.
    let names: Vec<&str> = IGNORABLE_ERROR_ATTRIBUTES.iter().copied().filter(|name| rules.iter().any(|rule| rule.as_str() == *name)).collect();
    if names.is_empty() {
        return Err(invalid("an ignored error needs a rule"));
    }
    let bytes = pkg.part(part)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let root = doc.root_element();
    let mut splices = Vec::new();
    match sheet::child(root, "ignoredErrors") {
        Some(list) => {
            let same: Vec<_> = list
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() == "ignoredError" && n.attribute("sqref") == Some(sqref.as_str()))
                .collect();
            if same.is_empty() {
                splices.push(xml::insert_child(&bytes, &list.range(), None, &entry(&sqref, &names)?)?);
            }
            for node in &same {
                for name in &names {
                    splices.push(xml::set_attribute(&bytes, &node.range(), name, "1")?);
                }
            }
        }
        None => {
            let before = root.children().filter(|n| n.is_element()).find(|n| FOLLOWERS.contains(&n.tag_name().name())).map(|n| n.range().start);
            let fragment = format!("<ignoredErrors>{}</ignoredErrors>", entry(&sqref, &names)?);
            splices.push(xml::insert_child(&bytes, &root.range(), before, &fragment)?);
        }
    }
    pkg.set_part(part, xml::apply_checked(&bytes, splices)?)
}

/// Removes every ignored error of the worksheet part `part` (무시한 오류를 원래대로).
pub(crate) fn reset(pkg: &mut Package, part: &str) -> DltResult<()> {
    let bytes = pkg.part(part)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let Some(list) = sheet::child(doc.root_element(), "ignoredErrors") else { return Ok(()) };
    pkg.set_part(part, xml::apply_checked(&bytes, vec![xml::remove_element(&list.range())])?)
}

/// One `ignoredError` element for `sqref` with the attributes `names` set to 1.
fn entry(sqref: &str, names: &[&str]) -> DltResult<String> {
    let mut out = format!(r#"<ignoredError sqref="{}""#, xml::escape_attr(sqref)?);
    for name in names {
        out.push_str(&format!(r#" {name}="1""#));
    }
    out.push_str("/>");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHEET: &str = r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/><pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/><tableParts count="0"/></worksheet>"#;

    fn package(sheet_xml: &str) -> Package {
        let blank = crate::blank().expect("blank workbook");
        let mut pkg = Package::open(&blank).expect("open");
        let part = sheet::parts(&pkg).expect("parts")[0].clone();
        pkg.set_part(&part, sheet_xml.as_bytes().to_vec()).expect("set");
        pkg
    }

    fn part_text(pkg: &Package) -> String {
        let part = sheet::parts(pkg).expect("parts")[0].clone();
        String::from_utf8(pkg.part(&part).expect("part").to_vec()).expect("utf8")
    }

    fn read_back(pkg: &Package) -> Vec<WorkbookIgnoredError> {
        let part = sheet::parts(pkg).expect("parts")[0].clone();
        let doc = sheet::document(pkg.part(&part).expect("part")).expect("document");
        read(doc.root_element())
    }

    #[test]
    fn an_ignored_error_is_written_before_the_elements_that_follow_it() {
        let mut pkg = package(SHEET);
        let part = sheet::parts(&pkg).unwrap()[0].clone();
        add(&mut pkg, &part, "A1  B2:B3", &["numberStoredAsText".to_owned()]).unwrap();
        assert!(
            part_text(&pkg).contains(r#"<pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/><ignoredErrors><ignoredError sqref="A1 B2:B3" numberStoredAsText="1"/></ignoredErrors><tableParts count="0"/>"#),
            "{}",
            part_text(&pkg)
        );
        assert_eq!(read_back(&pkg), vec![WorkbookIgnoredError { sqref: "A1 B2:B3".into(), rules: vec!["numberStoredAsText".into()] }]);
    }

    #[test]
    fn the_same_range_gets_each_rule_once_and_reset_removes_them() {
        let mut pkg = package(SHEET);
        let part = sheet::parts(&pkg).unwrap()[0].clone();
        add(&mut pkg, &part, "A1", &["formula".to_owned()]).unwrap();
        add(&mut pkg, &part, "A1", &["evalError".to_owned(), "formula".to_owned()]).unwrap();
        assert_eq!(read_back(&pkg), vec![WorkbookIgnoredError { sqref: "A1".into(), rules: vec!["evalError".into(), "formula".into()] }]);
        reset(&mut pkg, &part).unwrap();
        assert!(read_back(&pkg).is_empty());
        assert!(!part_text(&pkg).contains("ignoredErrors"), "{}", part_text(&pkg));
    }

    #[test]
    fn an_unknown_rule_is_refused_and_the_part_is_unchanged() {
        let mut pkg = package(SHEET);
        let part = sheet::parts(&pkg).unwrap()[0].clone();
        assert!(add(&mut pkg, &part, "A1", &["noSuchRule".to_owned()]).is_err());
        assert_eq!(part_text(&pkg), SHEET);
    }
}
