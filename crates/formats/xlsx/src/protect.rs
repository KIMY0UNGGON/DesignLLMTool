//! Sheet and workbook protection (Excel 16, Review > Protect Sheet and Protect Workbook). A password is stored the way Excel 16
//! writes it: SHA-512 over the salt and the UTF-16LE password, then `spinCount` rounds of SHA-512 over the previous digest and the
//! round number (u32 little endian), base64 encoded. The check of a password recomputes the digest with the stored salt.
use super::*;
use ::base64::{engine::general_purpose::STANDARD, Engine as _};
use designllm_contracts::SheetAllowances;
use designllm_package::xml;
use sha2::{Digest, Sha256, Sha384, Sha512};

const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const SPIN_COUNT: u32 = 100_000;
const ALGORITHM: &str = "SHA-512";
/// Largest spin count a stored password may ask for. Excel writes 100000; a file asking for more (up to `u32::MAX`, hours
/// of hashing) is refused.
const MAX_SPIN_COUNT: u32 = 10_000_000;

/// The digest of `password` with `salt` after `spin_count` rounds of `D`.
fn digest_with<D: Digest>(password: &str, salt: &[u8], spin_count: u32) -> Vec<u8> {
    let mut input = salt.to_vec();
    input.extend(password.encode_utf16().flat_map(u16::to_le_bytes));
    let mut hash = D::digest(&input).to_vec();
    for round in 0..spin_count {
        let mut next = D::new();
        next.update(&hash);
        next.update(round.to_le_bytes());
        hash = next.finalize().to_vec();
    }
    hash
}

/// The digest of `password` under the stored `algorithm`. An algorithm this engine does not compute is refused, rather
/// than treated as a match or a mismatch.
fn digest(algorithm: &str, password: &str, salt: &[u8], spin_count: u32) -> DltResult<Vec<u8>> {
    match algorithm.to_ascii_uppercase().as_str() {
        "SHA-512" => Ok(digest_with::<Sha512>(password, salt, spin_count)),
        "SHA-384" => Ok(digest_with::<Sha384>(password, salt, spin_count)),
        "SHA-256" => Ok(digest_with::<Sha256>(password, salt, spin_count)),
        _ => Err(DltError::unsupported(format!("password hash algorithm {algorithm} is not supported"))),
    }
}

/// The legacy 16-bit password verifier of Excel 97-2003 (ECMA-376 Part 4, 14.7.1; the `password` attribute, four hex
/// digits). Each character contributes its low byte (its high byte when the low one is zero).
fn legacy_verifier(password: &str) -> u16 {
    let bytes: Vec<u16> = password
        .encode_utf16()
        .map(|unit| {
            let low = unit & 0xFF;
            if low != 0 { low } else { unit >> 8 }
        })
        .collect();
    if bytes.is_empty() {
        return 0;
    }
    let rotate = |value: u16| ((value << 1) & 0x7FFF) | ((value >> 14) & 1);
    let mut verifier = 0u16;
    for byte in bytes.iter().rev() {
        verifier = rotate(verifier) ^ byte;
    }
    rotate(verifier) ^ (bytes.len() as u16) ^ 0xCE4B
}

/// The password attributes of a `sheetProtection` or `workbookProtection` element.
struct StoredPassword<'a> {
    algorithm: Option<&'a str>,
    hash: Option<&'a str>,
    salt: Option<&'a str>,
    spin_count: Option<&'a str>,
    /// The legacy 16-bit verifier (`password`, `workbookPassword`).
    legacy: Option<&'a str>,
}

impl<'a> StoredPassword<'a> {
    /// The attributes of `node`; `names` are the algorithm, hash, salt, spin count and legacy attribute names.
    fn of(node: roxmltree::Node<'a, '_>, names: [&str; 5]) -> Self {
        StoredPassword {
            algorithm: node.attribute(names[0]),
            hash: node.attribute(names[1]),
            salt: node.attribute(names[2]),
            spin_count: node.attribute(names[3]),
            legacy: node.attribute(names[4]),
        }
    }
}

const SHEET_PASSWORD: [&str; 5] = ["algorithmName", "hashValue", "saltValue", "spinCount", "password"];
const WORKBOOK_PASSWORD: [&str; 5] = ["workbookAlgorithmName", "workbookHashValue", "workbookSaltValue", "workbookSpinCount", "workbookPassword"];

/// The protection attributes that store `password`: `(algorithm, hash, salt, spin count)` as Excel 16 writes them.
fn stored_password(password: &str) -> DltResult<(String, String, String, u32)> {
    let mut salt = [0u8; 16];
    getrandom::getrandom(&mut salt).map_err(|error| invalid(format!("random salt: {error}")))?;
    let hash = digest(ALGORITHM, password, &salt, SPIN_COUNT)?;
    Ok((ALGORITHM.to_owned(), STANDARD.encode(hash), STANDARD.encode(salt), SPIN_COUNT))
}

/// Whether `password` matches the stored password: the hash (with its algorithm, salt and spin count) when there is one,
/// else the legacy 16-bit verifier. A protection with neither has no password.
fn password_matches(password: Option<&str>, stored: &StoredPassword<'_>) -> DltResult<bool> {
    let password = password.unwrap_or("");
    if let Some(hash) = stored.hash {
        let algorithm = stored.algorithm.ok_or_else(|| DltError::unsupported("the stored password hash names no algorithm"))?;
        let salt = STANDARD.decode(stored.salt.ok_or_else(|| invalid("missing salt value"))?).map_err(invalid)?;
        let spin: u32 = stored.spin_count.unwrap_or("100000").parse().map_err(invalid)?;
        if spin > MAX_SPIN_COUNT {
            return Err(DltError::unsupported(format!("the stored password asks for {spin} hash rounds; at most {MAX_SPIN_COUNT} are computed")));
        }
        let computed = digest(algorithm, password, &salt, spin)?;
        return Ok(STANDARD.decode(hash).map_err(invalid)? == computed);
    }
    match stored.legacy {
        Some(legacy) => {
            let expected = u16::from_str_radix(legacy.trim(), 16).map_err(|_| invalid(format!("invalid legacy password verifier {legacy}")))?;
            Ok(legacy_verifier(password) == expected)
        }
        None => Ok(true),
    }
}

/// Child elements that follow `sheetProtection` in the worksheet schema.
const AFTER_SHEET_PROTECTION: &[&str] = &[
    "protectedRanges", "scenarios", "autoFilter", "sortState", "dataConsolidate", "customSheetViews", "mergeCells", "phoneticPr",
    "conditionalFormatting", "dataValidations", "hyperlinks", "printOptions", "pageMargins", "pageSetup", "headerFooter", "rowBreaks",
    "colBreaks", "customProperties", "cellWatches", "ignoredErrors", "smartTags", "drawing", "legacyDrawing", "legacyDrawingHF",
    "picture", "oleObjects", "controls", "webPublishItems", "tableParts", "extLst",
];

/// Child elements that follow `workbookProtection` in the workbook schema.
const AFTER_WORKBOOK_PROTECTION: &[&str] = &[
    "bookViews", "sheets", "functionGroups", "externalReferences", "definedNames", "calcPr", "oleSize", "customWorkbookViews",
    "pivotCaches", "smartTagPr", "smartTagTypes", "webPublishing", "fileRecoveryPr", "webPublishObjects", "extLst",
];

/// The `sheetProtection` attributes for `allow`. An action is locked by default: an allowed action is written as `0`, a locked
/// one is left out. Selection is open by default: a selection kind that is locked is written as `1` (Excel 16, Protect Sheet).
fn sheet_allowance_attributes(allow: &SheetAllowances) -> String {
    let actions = [
        ("formatCells", allow.format_cells), ("formatColumns", allow.format_columns), ("formatRows", allow.format_rows),
        ("insertColumns", allow.insert_columns), ("insertRows", allow.insert_rows), ("insertHyperlinks", allow.insert_hyperlinks),
        ("deleteColumns", allow.delete_columns), ("deleteRows", allow.delete_rows), ("sort", allow.sort), ("autoFilter", allow.autofilter),
        ("pivotTables", allow.pivot_tables),
    ];
    let mut text = String::new();
    for (name, allowed) in actions {
        if allowed {
            text.push_str(&format!(r#" {name}="0""#));
        }
    }
    if !allow.select_locked_cells {
        text.push_str(r#" selectLockedCells="1""#);
    }
    if !allow.select_unlocked_cells {
        text.push_str(r#" selectUnlockedCells="1""#);
    }
    text
}

/// Insertion point for an element that goes before `successors` (the first of them in the document), or the end of the parent.
fn insertion_point(root: roxmltree::Node<'_, '_>, successors: &[&str]) -> Option<usize> {
    root.children().filter(|n| n.is_element()).find(|n| successors.contains(&n.tag_name().name())).map(|n| n.range().start)
}

/// Data > Protect Sheet: `sheet="1"` with the allowed actions; with a password the hash, salt and spin count are stored.
pub(super) fn protect_sheet(pkg: &mut Package, part: &str, password: Option<&str>, allow: &SheetAllowances) -> DltResult<()> {
    let bytes = pkg.part(part)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let root = doc.root_element();
    if sheet::child(root, "sheetProtection").is_some() {
        return Err(invalid("worksheet is already protected"));
    }
    let stored = match password.filter(|p| !p.is_empty()) {
        Some(password) => {
            let (algorithm, hash, salt, spin) = stored_password(password)?;
            format!(r#" algorithmName="{algorithm}" hashValue="{hash}" saltValue="{salt}" spinCount="{spin}""#)
        }
        None => String::new(),
    };
    // Excel locks drawing objects and scenarios with the sheet by default (objects="1" scenarios="1", Excel 16 capture in
    // target/agile/x5/g/protect_flags.json); a dialog that allows them leaves the attribute out.
    let objects = if allow.edit_objects { "" } else { r#" objects="1""# };
    let scenarios = if allow.edit_scenarios { "" } else { r#" scenarios="1""# };
    let element = format!(r#"<sheetProtection xmlns="{NS}"{stored} sheet="1"{objects}{scenarios}{}/>"#, sheet_allowance_attributes(allow));
    let before = insertion_point(root, AFTER_SHEET_PROTECTION);
    let splice = xml::insert_child(&bytes, &root.range(), before, &element)?;
    pkg.set_part(part, xml::apply_checked(&bytes, vec![splice])?)
}

/// Data > Unprotect Sheet: removes `sheetProtection` when `password` matches (or the sheet has none).
pub(super) fn unprotect_sheet(pkg: &mut Package, part: &str, password: Option<&str>) -> DltResult<()> {
    let bytes = pkg.part(part)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let protection = sheet::child(doc.root_element(), "sheetProtection").ok_or_else(|| invalid("worksheet is not protected"))?;
    if !password_matches(password, &StoredPassword::of(protection, SHEET_PASSWORD))? {
        return Err(invalid("the password is incorrect"));
    }
    let range = protection.range();
    pkg.set_part(part, xml::apply_checked(&bytes, vec![xml::remove_element(&range)])?)
}

/// Whether the cell style `style` (an index into `cellXfs`) leaves the cell unlocked. Cells are locked unless the style says otherwise.
pub(super) fn style_is_unlocked(styles: &[u8], style: usize) -> DltResult<bool> {
    let doc = sheet::document(styles)?;
    let Some(cell_xfs) = doc.root_element().children().find(|n| n.has_tag_name((NS, "cellXfs"))) else { return Ok(false) };
    let Some(xf) = cell_xfs.children().filter(|n| n.has_tag_name((NS, "xf"))).nth(style) else { return Ok(false) };
    Ok(xf.children().find(|n| n.has_tag_name((NS, "protection"))).is_some_and(|p| p.attribute("locked") == Some("0")))
}

/// Whether the cell at `addr` on the protected worksheet `part` may be changed: its style must be unlocked.
pub(super) fn cell_is_editable(pkg: &Package, part: &str, addr: &str) -> DltResult<bool> {
    let doc = sheet::document(pkg.part(part)?)?;
    let style = match doc.root_element().descendants().find(|n| n.has_tag_name((NS, "c")) && n.attribute("r") == Some(addr)) {
        Some(cell) => cell.attribute("s").map_or(Ok(0), str::parse::<usize>).map_err(invalid)?,
        None => 0,
    };
    style_is_unlocked(pkg.part("xl/styles.xml")?, style)
}

/// Data > Protect Workbook: `lockStructure` (sheets cannot be added, deleted, renamed or moved) and `lockWindows`.
pub(super) fn protect_workbook(pkg: &mut Package, password: Option<&str>, structure: bool, windows: bool) -> DltResult<()> {
    const BOOK: &str = "xl/workbook.xml";
    let bytes = pkg.part(BOOK)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let root = doc.root_element();
    if sheet::child(root, "workbookProtection").is_some() {
        return Err(invalid("workbook is already protected"));
    }
    let stored = match password.filter(|p| !p.is_empty()) {
        Some(password) => {
            let (algorithm, hash, salt, spin) = stored_password(password)?;
            format!(r#" workbookAlgorithmName="{algorithm}" workbookHashValue="{hash}" workbookSaltValue="{salt}" workbookSpinCount="{spin}""#)
        }
        None => String::new(),
    };
    let flags = format!("{}{}", if structure { r#" lockStructure="1""# } else { "" }, if windows { r#" lockWindows="1""# } else { "" });
    let element = format!(r#"<workbookProtection xmlns="{NS}"{stored}{flags}/>"#);
    let before = insertion_point(root, AFTER_WORKBOOK_PROTECTION);
    let splice = xml::insert_child(&bytes, &root.range(), before, &element)?;
    pkg.set_part(BOOK, xml::apply_checked(&bytes, vec![splice])?)
}

/// Data > Unprotect Workbook: removes `workbookProtection` when `password` matches.
pub(super) fn unprotect_workbook(pkg: &mut Package, password: Option<&str>) -> DltResult<()> {
    const BOOK: &str = "xl/workbook.xml";
    let bytes = pkg.part(BOOK)?.to_vec();
    let doc = sheet::document(&bytes)?;
    let protection = sheet::child(doc.root_element(), "workbookProtection").ok_or_else(|| invalid("workbook is not protected"))?;
    if !password_matches(password, &StoredPassword::of(protection, WORKBOOK_PASSWORD))? {
        return Err(invalid("the password is incorrect"));
    }
    let range = protection.range();
    pkg.set_part(BOOK, xml::apply_checked(&bytes, vec![xml::remove_element(&range)])?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `pw123` as Excel 16 stored it (capture of Protect with a password, SHA-512, spin 100000).
    const EXCEL_HASH: &str = "Fjgfim3zVpsb3RZl3Rh6ERhlcuNbZJNpZ8tdTk4xSmHekszg8IZcjj+bVzSLz+bmzfqcjNJOXKbk1G9jesegfg==";
    const EXCEL_SALT: &str = "1fxDKeftkhNSTfPbAHS2mQ==";

    fn hashed<'a>(algorithm: Option<&'a str>, spin: &'a str) -> StoredPassword<'a> {
        StoredPassword { algorithm, hash: Some(EXCEL_HASH), salt: Some(EXCEL_SALT), spin_count: Some(spin), legacy: None }
    }

    const NONE: StoredPassword<'static> = StoredPassword { algorithm: None, hash: None, salt: None, spin_count: None, legacy: None };

    #[test]
    fn the_password_check_matches_the_hash_excel_16_wrote() {
        let stored = hashed(Some("SHA-512"), "100000");
        assert!(password_matches(Some("pw123"), &stored).unwrap());
        assert!(!password_matches(Some("wrong"), &stored).unwrap());
        assert!(!password_matches(Some("PW123"), &stored).unwrap());
        assert!(password_matches(None, &NONE).unwrap());
    }

    /// An unknown or missing algorithm and a spin count past the cap are refused before any hashing.
    #[test]
    fn unknown_algorithms_and_huge_spin_counts_are_refused() {
        assert!(password_matches(Some("pw123"), &hashed(Some("WHIRLPOOL"), "100000")).is_err());
        assert!(password_matches(Some("pw123"), &hashed(None, "100000")).is_err());
        let started = std::time::Instant::now();
        assert!(password_matches(Some("pw123"), &hashed(Some("SHA-512"), "4294967295")).is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }

    /// The legacy `password` verifier is checked: only the right password unprotects (openpyxl's vector: "secret" is DAA7).
    #[test]
    fn the_legacy_verifier_is_checked() {
        assert_eq!(legacy_verifier("secret"), 0xDAA7);
        let stored = StoredPassword { legacy: Some("DAA7"), ..NONE };
        assert!(password_matches(Some("secret"), &stored).unwrap());
        assert!(!password_matches(Some("anything"), &stored).unwrap());
        assert!(!password_matches(None, &stored).unwrap());
        let mut pkg = sheet_pkg();
        let xml = format!(r#"<worksheet xmlns="{NS}"><sheetData/><sheetProtection password="DAA7" sheet="1"/></worksheet>"#);
        pkg.set_part(PART, xml.into_bytes()).unwrap();
        assert!(unprotect_sheet(&mut pkg, PART, Some("wrong")).is_err());
        unprotect_sheet(&mut pkg, PART, Some("secret")).unwrap();
        assert!(protection_element(&pkg).is_none());
    }

    fn sheet_pkg() -> Package {
        let mut pkg = Package::open(&crate::blank().unwrap()).unwrap();
        let xml = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="{NS}"><sheetData/></worksheet>"#);
        pkg.set_part(PART, xml.into_bytes()).unwrap();
        pkg
    }

    const PART: &str = "xl/worksheets/sheet1.xml";

    fn protection_element(pkg: &Package) -> Option<String> {
        let xml = String::from_utf8(pkg.part(PART).unwrap().to_vec()).unwrap();
        xml.find("<sheetProtection").map(|start| xml[start..].split("/>").next().unwrap().to_owned() + "/>")
    }

    #[test]
    fn protect_writes_the_stored_password_and_unprotect_needs_it() {
        let mut pkg = sheet_pkg();
        protect_sheet(&mut pkg, PART, Some("pw123"), &SheetAllowances::default()).unwrap();
        let element = protection_element(&pkg).unwrap();
        assert!(element.contains(r#"algorithmName="SHA-512""#) && element.contains(r#"spinCount="100000""#), "{element}");
        assert!(element.contains(r#"sheet="1""#) && !element.contains("formatCells"), "{element}");
        assert!(unprotect_sheet(&mut pkg, PART, Some("wrong")).is_err());
        assert!(protection_element(&pkg).is_some());
        unprotect_sheet(&mut pkg, PART, Some("pw123")).unwrap();
        assert!(protection_element(&pkg).is_none());
    }

    #[test]
    fn allowed_actions_are_written_as_zero_and_locked_selection_as_one() {
        let mut pkg = sheet_pkg();
        let allow = SheetAllowances { format_rows: true, select_locked_cells: false, ..SheetAllowances::default() };
        protect_sheet(&mut pkg, PART, None, &allow).unwrap();
        let element = protection_element(&pkg).unwrap();
        assert!(element.contains(r#"formatRows="0""#), "{element}");
        assert!(element.contains(r#"selectLockedCells="1""#) && !element.contains("selectUnlockedCells"), "{element}");
        assert!(!element.contains("algorithmName"), "{element}");
    }

    #[test]
    fn a_protected_sheet_cannot_be_protected_again() {
        let mut pkg = sheet_pkg();
        protect_sheet(&mut pkg, PART, None, &SheetAllowances::default()).unwrap();
        assert!(protect_sheet(&mut pkg, PART, None, &SheetAllowances::default()).is_err());
    }

    #[test]
    fn drawing_objects_and_scenarios_are_locked_unless_the_dialog_allows_them() {
        let mut locked = sheet_pkg();
        protect_sheet(&mut locked, PART, None, &SheetAllowances::default()).unwrap();
        let element = protection_element(&locked).unwrap();
        assert!(element.contains(r#"sheet="1" objects="1" scenarios="1""#), "{element}");

        let mut open = sheet_pkg();
        let allow = SheetAllowances { edit_objects: true, edit_scenarios: true, ..SheetAllowances::default() };
        protect_sheet(&mut open, PART, None, &allow).unwrap();
        let element = protection_element(&open).unwrap();
        assert!(!element.contains("objects=") && !element.contains("scenarios="), "{element}");
    }

    /// Writes a protected sheet for the Excel check (target/agile/x5/g/verify_engine_protection.py); `DLT_PROTECT_SAMPLE` is the
    /// output path. Ignored in normal runs.
    #[test]
    #[ignore = "writes the workbook that the Excel check opens; set DLT_PROTECT_SAMPLE"]
    fn writes_a_protected_sample_for_the_excel_check() {
        let path = std::env::var("DLT_PROTECT_SAMPLE").expect("DLT_PROTECT_SAMPLE");
        let mut pkg = sheet_pkg();
        protect_sheet(&mut pkg, PART, Some("pw123"), &SheetAllowances::default()).unwrap();
        std::fs::write(path, pkg.encode().unwrap()).unwrap();
    }

    #[test]
    fn cells_are_editable_only_when_their_style_is_unlocked() {
        let styles = format!(r#"<styleSheet xmlns="{NS}"><cellXfs count="2"><xf/><xf><protection locked="0"/></xf></cellXfs></styleSheet>"#);
        assert!(!style_is_unlocked(styles.as_bytes(), 0).unwrap());
        assert!(style_is_unlocked(styles.as_bytes(), 1).unwrap());
        assert!(!style_is_unlocked(styles.as_bytes(), 5).unwrap());
    }

    #[test]
    fn workbook_protection_is_written_and_removed_with_its_password() {
        let mut pkg = Package::open(&crate::blank().unwrap()).unwrap();
        protect_workbook(&mut pkg, Some("pw123"), true, false).unwrap();
        let book = String::from_utf8(pkg.part("xl/workbook.xml").unwrap().to_vec()).unwrap();
        assert!(book.contains(r#"lockStructure="1""#) && book.contains(r#"workbookSpinCount="100000""#), "{book}");
        assert!(book.find("<workbookProtection").unwrap() < book.find("<bookViews").unwrap_or(usize::MAX));
        assert!(unprotect_workbook(&mut pkg, Some("nope")).is_err());
        unprotect_workbook(&mut pkg, Some("pw123")).unwrap();
        assert!(!String::from_utf8(pkg.part("xl/workbook.xml").unwrap().to_vec()).unwrap().contains("workbookProtection"));
    }
}
