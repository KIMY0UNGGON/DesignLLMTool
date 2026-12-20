//! Legacy worksheet notes, stored in comments and VML parts.
use crate::{invalid, sheet};
use designllm_contracts::{DltResult, WorkbookNote};
use designllm_package::{opc, xml, Package};
use roxmltree::{Document, Node};
use std::collections::BTreeMap;

pub(super) const COMMENTS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments";
const VML: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/vmlDrawing";
const THREADED: &str = "http://schemas.microsoft.com/office/2017/10/relationships/threadedComment";
const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const EMPTY_COMMENTS: &str = r#"<?xml version="1.0" encoding="UTF-8"?><comments xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><authors></authors><commentList></commentList></comments>"#;
const EMPTY_VML: &str = r##"<xml xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:x="urn:schemas-microsoft-com:office:excel"><o:shapelayout v:ext="edit"><o:idmap v:ext="edit" data="1"/></o:shapelayout><v:shapetype id="_x0000_t202" coordsize="21600,21600" o:spt="202" path="m,l,21600r21600,l21600,xe"><v:stroke joinstyle="miter"/><v:path gradientshapeok="t" o:connecttype="rect"/></v:shapetype></xml>"##;

fn relationships(pkg: &Package, owner: &str) -> DltResult<Vec<opc::Relationship>> {
    let part = opc::rels_part_for(owner);
    if pkg.has_part(&part) { opc::parse_rels(pkg.part(&part)?) } else { Ok(Vec::new()) }
}

pub(super) fn target(pkg: &Package, owner: &str, kind: &str) -> DltResult<Option<String>> {
    let matches: Vec<_> = relationships(pkg, owner)?.into_iter().filter(|r| r.rel_type == kind && !r.external).collect();
    if matches.len() > 1 { return Err(invalid("multiple note relationships")); }
    matches.first().map(|r| opc::resolve_target(owner, &r.target)).transpose()
}

pub(super) fn vml_target(pkg: &Package, sheet_part: &str) -> DltResult<Option<String>> {
    let doc = parse(pkg.part(sheet_part)?)?;
    let Some(drawing) = child(doc.root_element(), "legacyDrawing") else { return Ok(None) };
    let id = drawing.attribute((opc::NS_OFFICE_RELATIONSHIPS, "id")).ok_or_else(|| invalid("legacy drawing id is missing"))?;
    let rels = relationships(pkg, sheet_part)?;
    let rel = rels.iter().find(|r| r.id == id && r.rel_type == VML && !r.external).ok_or_else(|| invalid("legacy drawing relationship is missing"))?;
    Ok(Some(opc::resolve_target(sheet_part, &rel.target)?))
}

pub(super) fn add_part(pkg: &mut Package, owner: &str, kind: &str, prefix: &str, suffix: &str, content: &str, data: &str) -> DltResult<(String, String)> {
    let mut n = 1;
    while pkg.has_part(&format!("{prefix}{n}{suffix}")) { n += 1; }
    let path = format!("{prefix}{n}{suffix}");
    pkg.set_part(&path, data.as_bytes().to_vec())?;
    let mut types = opc::ContentTypes::parse(pkg.part("[Content_Types].xml")?)?;
    types.set_override(&path, content);
    pkg.set_part("[Content_Types].xml", types.to_xml())?;
    let mut rels = relationships(pkg, owner)?;
    let id = opc::next_rel_id(&rels);
    let mut source = owner.split('/').collect::<Vec<_>>();
    source.pop();
    let destination = path.split('/').collect::<Vec<_>>();
    let common = source.iter().zip(&destination).take_while(|(a, b)| a == b).count();
    let target = format!("{}{}", "../".repeat(source.len() - common), destination[common..].join("/"));
    rels.push(opc::Relationship { id: id.clone(), rel_type: kind.into(), target, external: false });
    pkg.set_part(&opc::rels_part_for(owner), opc::rels_to_xml(&rels))?;
    Ok((path, id))
}

fn parse(bytes: &[u8]) -> DltResult<Document<'_>> { sheet::document(bytes) }
pub(super) fn check_protection(pkg: &Package, sheet_part: &str) -> DltResult<()> {
    let doc = parse(pkg.part(sheet_part)?)?;
    if child(doc.root_element(), "sheetProtection").is_some_and(|n| matches!(n.attribute("objects"), Some("1" | "true"))) {
        return Err(invalid("worksheet objects are protected"));
    }
    Ok(())
}
fn check_thread(pkg: &Package, sheet_part: &str, cell: &str) -> DltResult<()> {
    if let Some(part) = target(pkg, sheet_part, THREADED)? {
        let doc = parse(pkg.part(&part)?)?;
        if doc.descendants().any(|n| n.is_element() && n.tag_name().name() == "threadedComment" && n.attribute("ref").is_some_and(|r| r.eq_ignore_ascii_case(cell))) {
            return Err(invalid("a threaded comment already occupies this cell"));
        }
    }
    Ok(())
}
fn child<'a, 'b>(node: Node<'a, 'b>, name: &str) -> Option<Node<'a, 'b>> {
    node.children().find(|n| n.is_element() && n.tag_name().name() == name)
}
fn text_runs<'a, 'b>(node: Node<'a, 'b>) -> Vec<Node<'a, 'b>> {
    node.children().filter(|n| n.is_element()).filter_map(|n| match n.tag_name().name() {
        "t" => Some(n),
        "r" => child(n, "t"),
        _ => None,
    }).collect()
}
pub(super) fn note_shape(node: Node<'_, '_>, row: i32, col: i32) -> bool {
    let Some(data) = node.children().find(|n| n.is_element() && n.tag_name().name() == "ClientData" && n.attribute("ObjectType") == Some("Note")) else { return false };
    child(data, "Row").and_then(|n| n.text()).and_then(|v| v.trim().parse::<i32>().ok()) == Some(row - 1)
        && child(data, "Column").and_then(|n| n.text()).and_then(|v| v.trim().parse::<i32>().ok()) == Some(col - 1)
}

pub(super) fn view(pkg: &Package, sheet_part: &str) -> DltResult<BTreeMap<String, WorkbookNote>> {
    let Some(part) = target(pkg, sheet_part, COMMENTS)? else { return Ok(BTreeMap::new()) };
    let bytes = pkg.part(&part)?;
    let doc = parse(bytes)?;
    let root = doc.root_element();
    let authors: Vec<_> = child(root, "authors").into_iter().flat_map(|n| n.children().filter(|n| n.is_element() && n.tag_name().name() == "author")).map(|n| n.text().unwrap_or("").to_owned()).collect();
    let vml_bytes = vml_target(pkg, sheet_part)?.map(|p| pkg.part(&p).map(|b| b.to_vec())).transpose()?;
    let vml = vml_bytes.as_deref().map(parse).transpose()?;
    let mut out = BTreeMap::new();
    for node in child(root, "commentList").into_iter().flat_map(|n| n.children().filter(|n| n.is_element() && n.tag_name().name() == "comment")) {
        let addr = node.attribute("ref").ok_or_else(|| invalid("note has no cell"))?;
        let (row, col) = sheet::coordinate(addr)?;
        let author = node.attribute("authorId").and_then(|v| v.parse::<usize>().ok()).and_then(|i| authors.get(i)).cloned().unwrap_or_default();
        let text = child(node, "text").map(|n| text_runs(n).iter().filter_map(|n| n.text()).collect()).unwrap_or_default();
        let visible = vml.as_ref().and_then(|d| d.descendants().find(|n| n.is_element() && n.tag_name().name() == "shape" && note_shape(*n, row, col)))
            .and_then(|n| child(n, "ClientData")).is_some_and(|n| child(n, "Visible").is_some());
        if out.insert(addr.to_string(), WorkbookNote { author, text, visible }).is_some() {
            return Err(invalid("multiple notes occupy this cell"));
        }
    }
    Ok(out)
}

pub(super) fn set(pkg: &mut Package, sheet_part: &str, cell: &str, author: &str, text: &str) -> DltResult<()> {
    check_protection(pkg, sheet_part)?;
    let (row, col) = sheet::coordinate(cell)?;
    check_thread(pkg, sheet_part, cell)?;
    let part = match target(pkg, sheet_part, COMMENTS)? {
        Some(part) => part,
        None => add_part(pkg, sheet_part, COMMENTS, "xl/comments", ".xml", "application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml", EMPTY_COMMENTS)?.0,
    };
    let vml = match vml_target(pkg, sheet_part)? {
        Some(part) => part,
        None => {
            let (part, id) = add_part(pkg, sheet_part, VML, "xl/drawings/vmlDrawing", ".vml", "application/vnd.openxmlformats-officedocument.vmlDrawing", EMPTY_VML)?;
            let bytes = pkg.part(sheet_part)?.to_vec();
            let doc = parse(&bytes)?;
            let root = doc.root_element();
            if child(root, "legacyDrawing").is_some() { return Err(invalid("legacy drawing relationship is missing")); }
            let before = root.children().find(|n| n.is_element() && ["legacyDrawingHF", "drawingHF", "picture", "oleObjects", "controls", "webPublishItems", "tableParts", "extLst"].contains(&n.tag_name().name())).map(|n| n.range().start);
            let fragment = format!(r#"<legacyDrawing xmlns:r="{}" r:id="{id}"/>"#, opc::NS_OFFICE_RELATIONSHIPS);
            pkg.set_part(sheet_part, xml::apply_checked(&bytes, vec![xml::insert_child(&bytes, &root.range(), before, &fragment)?])?)?;
            part
        }
    };
    let bytes = pkg.part(&part)?.to_vec();
    let doc = parse(&bytes)?;
    let root = doc.root_element();
    let authors = child(root, "authors").ok_or_else(|| invalid("note authors are missing"))?;
    let list = child(root, "commentList").ok_or_else(|| invalid("note list is missing"))?;
    let matching = list.children().filter(|n| n.is_element() && n.tag_name().name() == "comment" && n.attribute("ref").is_some_and(|r| r.eq_ignore_ascii_case(cell))).collect::<Vec<_>>();
    if matching.len() > 1 { return Err(invalid("multiple notes occupy this cell")); }
    let existing = matching.first().copied();
    if let Some(note) = existing {
        let index = note.attribute("authorId").and_then(|v| v.parse::<usize>().ok());
        if index.and_then(|i| authors.children().filter(|n| n.is_element() && n.tag_name().name() == "author").nth(i))
            .and_then(|n| n.text()).is_some_and(|name| name.get(..3).is_some_and(|prefix| prefix.eq_ignore_ascii_case("tc="))) {
            return Err(invalid("threaded comment fallback cannot be edited as a note"));
        }
    }
    let escaped = xml::escape_text(text)?;
    let text_node = if text.is_empty() { format!(r#"<text xmlns="{MAIN}"/>"#) }
        else { format!(r#"<text xmlns="{MAIN}"><t xml:space="preserve">{escaped}</t></text>"#) };
    let mut edits = Vec::new();
    if let Some(note) = existing {
        let old = child(note, "text").ok_or_else(|| invalid("note text is missing"))?;
        let runs = text_runs(old);
        let original = runs.iter().filter_map(|n| n.text()).collect::<String>();
        if original != text && old.children().any(|n| n.is_element() && matches!(n.tag_name().name(), "rPh" | "phoneticPr")) {
            return Err(invalid("editing a note with phonetic annotations is not supported"));
        }
        if runs.len() > 1 {
            if original != text { return Err(invalid("editing a note with multiple formatted runs is not supported")); }
        } else if let Some(run) = runs.first() {
            if xml::is_self_closing(&bytes, &run.range())? {
                edits.push(xml::replace_element(&run.range(), &format!(r#"<t xmlns="{MAIN}" xml:space="preserve">{escaped}</t>"#)));
            } else {
                edits.push(xml::set_attribute(&bytes, &run.range(), "xml:space", "preserve")?);
                edits.push(xml::set_text(&bytes, &run.range(), text)?);
            }
        } else {
            edits.push(xml::replace_element(&old.range(), &text_node));
        }
    } else {
        let author_nodes: Vec<_> = authors.children().filter(|n| n.is_element() && n.tag_name().name() == "author").collect();
        let author_id = author_nodes.iter().position(|n| n.text() == Some(author)).unwrap_or(author_nodes.len());
        if author_id == author_nodes.len() {
            edits.push(xml::insert_child(&bytes, &authors.range(), None, &format!("<author xmlns=\"{MAIN}\">{}</author>", xml::escape_text(author)?))?);
        }
        let fragment = format!(r#"<comment xmlns="{MAIN}" ref="{}" authorId="{author_id}">{text_node}</comment>"#, xml::escape_attr(cell)?);
        edits.push(xml::insert_child(&bytes, &list.range(), None, &fragment)?);
    }
    pkg.set_part(&part, xml::apply_checked(&bytes, edits)?)?;
    let mut bytes = pkg.part(&vml)?.to_vec();
    let doc = parse(&bytes)?;
    if !doc.descendants().any(|n| n.is_element() && n.tag_name().name() == "shapetype" && n.attribute("id") == Some("_x0000_t202")) {
        let typ = r#"<v:shapetype xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" id="_x0000_t202" coordsize="21600,21600" o:spt="202" path="m,l,21600r21600,l21600,xe"><v:stroke joinstyle="miter"/><v:path gradientshapeok="t" o:connecttype="rect"/></v:shapetype>"#;
        let before = doc.root_element().children().find(|n| n.is_element() && n.tag_name().name() == "shape").map(|n| n.range().start);
        bytes = xml::apply_checked(&bytes, vec![xml::insert_child(&bytes, &doc.root_element().range(), before, typ)?])?;
    }
    let doc = parse(&bytes)?;
    if !doc.descendants().any(|n| n.is_element() && n.tag_name().name() == "shape" && note_shape(n, row, col)) {
        let max = doc.descendants().filter_map(|n| n.attribute("id")).filter_map(|id| id.strip_prefix("_x0000_s")?.parse::<u32>().ok()).max().unwrap_or(1024);
        let id = max.checked_add(1).ok_or_else(|| invalid("no drawing shape id is available"))?;
        let anchor_col = col.min(16_381);
        let anchor_row = (row - 1).min(1_048_571);
        let shape = format!(r##"<v:shape xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" xmlns:x="urn:schemas-microsoft-com:office:excel" id="_x0000_s{}" type="#_x0000_t202" style="position:absolute;margin-left:0pt;margin-top:0pt;width:104pt;height:61.5pt;z-index:1;visibility:hidden" fillcolor="#ffffe1" o:insetmode="auto"><v:fill color2="#ffffe1"/><v:shadow on="t" color="black" obscured="t"/><v:path o:connecttype="none"/><v:textbox style="mso-direction-alt:auto"><div style="text-align:left"/></v:textbox><x:ClientData ObjectType="Note"><x:MoveWithCells/><x:SizeWithCells/><x:Anchor>{}, 10, {}, 2, {}, 10, {}, 2</x:Anchor><x:AutoFill>False</x:AutoFill><x:Row>{}</x:Row><x:Column>{}</x:Column></x:ClientData></v:shape>"##, id, anchor_col, anchor_row, anchor_col + 2, anchor_row + 4, row - 1, col - 1);
        bytes = xml::apply_checked(&bytes, vec![xml::insert_child(&bytes, &doc.root_element().range(), None, &shape)?])?;
    }
    pkg.set_part(&vml, bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    #[derive(Default)]
    struct Assets(std::sync::Mutex<BTreeMap<String, Vec<u8>>>);
    impl AssetStore for Assets {
        fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef> {
            let asset = AssetRef { sha256: sha256(bytes), mime: mime.into(), bytes: bytes.len() as u64 };
            self.0.lock().unwrap().insert(asset.sha256.clone(), bytes.to_vec());
            Ok(asset)
        }
        fn read(&self, asset: &AssetRef) -> DltResult<Vec<u8>> { Ok(self.0.lock().unwrap()[&asset.sha256].clone()) }
        fn lookup(&self, _: &str) -> DltResult<AssetRef> { unreachable!() }
    }
    struct Renderer;
    impl RenderProvider for Renderer {
        fn shape_text(&self, _: &str, _: &Style) -> DltResult<ShapedText> { unreachable!() }
        fn encode(&self, _: &RenderScene, _: &str, _: &RenderProfile, _: &dyn AssetStore) -> DltResult<EncodedOutput> { unreachable!() }
        fn font_catalog_fingerprint(&self) -> String { String::new() }
        fn available_fonts(&self) -> Vec<String> { Vec::new() }
        fn hit_test(&self, _: &RenderPage, _: Point) -> DltResult<Option<HitTestResult>> { unreachable!() }
        fn caret_rect(&self, _: &RenderPage, _: &TextPosition) -> DltResult<Rect> { unreachable!() }
        fn selection_rects(&self, _: &RenderPage, _: &TextRange) -> DltResult<Vec<Rect>> { unreachable!() }
    }

    #[test]
    fn notes_engine_xlsx_and_xlsm_reopen() {
        for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
            let assets = Assets::default();
            let ctx = EngineContext { assets: &assets, renderer: &Renderer };
            let book = WorkbookEngine.create(&CreateRequest { kind, title: "Notes".into(), size: None, template: None }, &ctx).unwrap();
            let edit = OfficeEdit::SetCellNote { cell: "B2".into(), author: "A".into(), text: "hello".into() };
            let op = Operation::EditOfficeObject { object_id: "1".into(), edit };
            let change = WorkbookEngine.prepare_change(&book, &[op], &ctx).unwrap();
            assert_eq!(change.changed_ids, ["1!B2"]);
            let edited = change.artifact;
            let saved = WorkbookEngine.encode_native(&edited, &ctx).unwrap();
            let asset = assets.put(&saved.bytes, &saved.mime).unwrap();
            let reopened = WorkbookEngine.open(&OpenInput { kind, title: "Reopened".into(), asset }, &ctx).unwrap();
            assert_eq!(WorkbookEngine.inspect(&reopened, &["1!B2".into()]).unwrap()[0]["note"]["text"], "hello");
            assert_eq!(WorkbookEngine.inspect(&reopened, &["1!A1:B2".into()]).unwrap()[0]["cells"][3]["note"]["text"], "hello");
            let ArtifactBody::Workbook(sheets) = &reopened.body else { panic!("not a workbook") };
            assert_eq!(sheets[0].notes["B2"].text, "hello");
            assert_eq!(sheets[0].notes["B2"].author, "A");
            let op = Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::DeleteCellNote { cell: "B2".into() } };
            let deleted = WorkbookEngine.prepare_change(&reopened, &[op], &ctx).unwrap().artifact;
            let ArtifactBody::Workbook(sheets) = &deleted.body else { panic!("not a workbook") };
            assert!(sheets[0].notes.is_empty());
        }
    }

    #[test]
    fn threaded_comments_engine_xlsx_and_xlsm_reopen() {
        for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
            let assets = Assets::default();
            let ctx = EngineContext { assets: &assets, renderer: &Renderer };
            let book = WorkbookEngine.create(&CreateRequest { kind, title: "Comments".into(), size: None, template: None }, &ctx).unwrap();
            let edit = |change| Operation::EditOfficeObject { object_id: "1".into(), edit: OfficeEdit::ThreadedComment { cell: "B2".into(), change } };
            let book = WorkbookEngine.prepare_change(&book, &[edit(WorkbookThreadChange::Create { author: "Alice".into(), text: "Question".into() })], &ctx).unwrap().artifact;
            let book = WorkbookEngine.prepare_change(&book, &[edit(WorkbookThreadChange::Reply { author: "Bob".into(), text: "Answer".into() })], &ctx).unwrap().artifact;
            let book = WorkbookEngine.prepare_change(&book, &[edit(WorkbookThreadChange::Resolve { resolved: true })], &ctx).unwrap().artifact;
            let saved = WorkbookEngine.encode_native(&book, &ctx).unwrap();
            let asset = assets.put(&saved.bytes, &saved.mime).unwrap();
            let reopened = WorkbookEngine.open(&OpenInput { kind, title: "Reopened".into(), asset }, &ctx).unwrap();
            assert_eq!(WorkbookEngine.inspect(&reopened, &["1!B2".into()]).unwrap()[0]["thread"]["messages"][1]["text"], "Answer");
            let ArtifactBody::Workbook(sheets) = &reopened.body else { panic!("not a workbook") };
            let thread = &sheets[0].threads["B2"];
            assert!(thread.resolved);
            assert_eq!(thread.messages.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["Question", "Answer"]);
            assert!(!sheets[0].notes.contains_key("B2"));
        }
    }

    #[test]
    fn notes_and_threads_clear_only_with_clear_all() {
        for kind in [ArtifactKind::Xlsx, ArtifactKind::Xlsm] {
            let assets = Assets::default();
            let ctx = EngineContext { assets: &assets, renderer: &Renderer };
            let book = WorkbookEngine.create(&CreateRequest { kind, title: "Clear".into(), size: None, template: None }, &ctx).unwrap();
            let op = |edit| Operation::EditOfficeObject { object_id: "1".into(), edit };
            let book = WorkbookEngine.prepare_change(&book, &[
                op(OfficeEdit::SetCellNote { cell: "A1".into(), author: "A".into(), text: "note".into() }),
                op(OfficeEdit::ThreadedComment { cell: "B2".into(), change: WorkbookThreadChange::Create { author: "B".into(), text: "thread".into() } }),
                op(OfficeEdit::SetCellNote { cell: "C3".into(), author: "C".into(), text: "outside".into() }),
            ], &ctx).unwrap().artifact;
            for what in [ClearCellsWhat::Contents, ClearCellsWhat::Formats, ClearCellsWhat::All] {
                let cleared = WorkbookEngine.prepare_change(&book, &[op(OfficeEdit::ClearCells { range: "A1:B2".into(), what })], &ctx).unwrap().artifact;
                let ArtifactBody::Workbook(sheets) = &cleared.body else { panic!("not a workbook") };
                assert_eq!(sheets[0].notes.contains_key("A1"), what != ClearCellsWhat::All);
                assert_eq!(sheets[0].threads.contains_key("B2"), what != ClearCellsWhat::All);
                assert_eq!(sheets[0].notes["C3"].text, "outside");
                if what == ClearCellsWhat::All {
                    let saved = WorkbookEngine.encode_native(&cleared, &ctx).unwrap();
                    let asset = assets.put(&saved.bytes, &saved.mime).unwrap();
                    let reopened = WorkbookEngine.open(&OpenInput { kind, title: "Reopened".into(), asset }, &ctx).unwrap();
                    let ArtifactBody::Workbook(sheets) = &reopened.body else { panic!("not a workbook") };
                    assert!(!sheets[0].notes.contains_key("A1") && !sheets[0].threads.contains_key("B2"));
                    assert_eq!(sheets[0].notes["C3"].text, "outside");
                }
            }
        }
    }

    #[test]
    fn notes_create_edit_delete_and_keep_other_notes() {
        let mut pkg = Package::open(&crate::blank().unwrap()).unwrap();
        let part = sheet::parts(&pkg).unwrap().remove(0);
        set(&mut pkg, &part, "B2", "Alice", "첫 줄 & <내용>\n두 번째").unwrap();
        set(&mut pkg, &part, "C5", "Bob", "other").unwrap();
        let notes = super::view(&pkg, &part).unwrap();
        assert_eq!(notes["B2"].text, "첫 줄 & <내용>\n두 번째");
        assert_eq!(notes["B2"].author, "Alice");
        assert!(!notes["B2"].visible);
        assert_eq!(notes["C5"].author, "Bob");
        set(&mut pkg, &part, "B2", "ignored", "changed").unwrap();
        let reopened = Package::open(&pkg.encode().unwrap()).unwrap();
        assert_eq!(super::view(&reopened, &part).unwrap()["B2"].author, "Alice");
        assert_eq!(super::view(&reopened, &part).unwrap()["B2"].text, "changed");
        delete(&mut pkg, &part, "B2").unwrap();
        let notes = super::view(&pkg, &part).unwrap();
        assert!(!notes.contains_key("B2"));
        assert_eq!(notes["C5"].text, "other");
        assert!(delete(&mut pkg, &part, "B2").is_err());
    }

    #[test]
    fn notes_never_overwrite_a_threaded_comment_or_protected_object() {
        let mut pkg = Package::open(&crate::blank().unwrap()).unwrap();
        let part = sheet::parts(&pkg).unwrap().remove(0);
        add_part(&mut pkg, &part, THREADED, "xl/threadedComments/threadedComment", ".xml", "application/vnd.ms-excel.threadedcomments+xml", r#"<ThreadedComments xmlns="http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments"><threadedComment ref="B2"/></ThreadedComments>"#).unwrap();
        assert!(set(&mut pkg, &part, "B2", "Alice", "note").is_err());
        assert!(delete(&mut pkg, &part, "B2").is_err());
        crate::protect::protect_sheet(&mut pkg, &part, None, &Default::default()).unwrap();
        assert!(set(&mut pkg, &part, "C5", "Alice", "note").is_err());
    }

    #[test]
    fn notes_calculation_import_keeps_absolute_relationship_and_note() {
        let mut pkg = Package::open(&crate::blank().unwrap()).unwrap();
        let part = sheet::parts(&pkg).unwrap().remove(0);
        set(&mut pkg, &part, "B2", "Alice", "note").unwrap();
        let rel_part = opc::rels_part_for(&part);
        let mut rels = opc::parse_rels(pkg.part(&rel_part).unwrap()).unwrap();
        let rel = rels.iter_mut().find(|r| r.rel_type == COMMENTS).unwrap();
        rel.target = "/xl/comments1.xml".into();
        pkg.set_part(&rel_part, opc::rels_to_xml(&rels)).unwrap();
        let bytes = pkg.encode().unwrap();
        crate::read_model(&bytes).unwrap();
        assert_eq!(super::view(&Package::open(&bytes).unwrap(), &part).unwrap()["B2"].text, "note");
        assert_eq!(opc::parse_rels(Package::open(&bytes).unwrap().part(&rel_part).unwrap()).unwrap().iter().find(|r| r.rel_type == COMMENTS).unwrap().target, "/xl/comments1.xml");
    }

    #[test]
    fn notes_preserve_unrelated_vml_shapes() {
        let mut pkg = Package::open(&crate::blank().unwrap()).unwrap();
        let part = sheet::parts(&pkg).unwrap().remove(0);
        set(&mut pkg, &part, "B2", "Alice", "note").unwrap();
        let vml = vml_target(&pkg, &part).unwrap().unwrap();
        let bytes = pkg.part(&vml).unwrap().to_vec();
        let doc = parse(&bytes).unwrap();
        let other = r#"<v:shape id="_x0000_s9000"><x:ClientData ObjectType="Button"><x:Row>1</x:Row><x:Column>1</x:Column></x:ClientData></v:shape>"#;
        pkg.set_part(&vml, xml::apply_checked(&bytes, vec![xml::insert_child(&bytes, &doc.root_element().range(), None, other).unwrap()]).unwrap()).unwrap();
        set(&mut pkg, &part, "B2", "Alice", "edited").unwrap();
        delete(&mut pkg, &part, "B2").unwrap();
        assert!(std::str::from_utf8(pkg.part(&vml).unwrap()).unwrap().contains(other));
    }

    #[test]
    fn notes_keep_single_run_format_and_refuse_multiple_runs() {
        let mut pkg = Package::open(&crate::blank().unwrap()).unwrap();
        let part = sheet::parts(&pkg).unwrap().remove(0);
        set(&mut pkg, &part, "B2", "A", "original").unwrap();
        let comments = target(&pkg, &part, COMMENTS).unwrap().unwrap();
        let bytes = pkg.part(&comments).unwrap().to_vec();
        let doc = parse(&bytes).unwrap();
        let old = doc.descendants().find(|n| n.is_element() && n.tag_name().name() == "text").unwrap();
        let rich = format!(r#"<text xmlns="{MAIN}"><r><rPr><b/></rPr><t>original</t></r></text>"#);
        pkg.set_part(&comments, xml::apply_checked(&bytes, vec![xml::replace_element(&old.range(), &rich)]).unwrap()).unwrap();
        set(&mut pkg, &part, "B2", "A", " changed ").unwrap();
        let updated = std::str::from_utf8(pkg.part(&comments).unwrap()).unwrap();
        assert!(updated.contains("<rPr><b/></rPr>"));
        assert_eq!(super::view(&pkg, &part).unwrap()["B2"].text, " changed ");
        let bytes = pkg.part(&comments).unwrap().to_vec();
        let doc = parse(&bytes).unwrap();
        let old = doc.descendants().find(|n| n.is_element() && n.tag_name().name() == "text").unwrap();
        let rich = format!(r#"<text xmlns="{MAIN}"><r><rPr><b/></rPr><t>one</t></r><r><t>two</t></r></text>"#);
        pkg.set_part(&comments, xml::apply_checked(&bytes, vec![xml::replace_element(&old.range(), &rich)]).unwrap()).unwrap();
        let before = pkg.part(&comments).unwrap().to_vec();
        assert!(set(&mut pkg, &part, "B2", "A", "changed").is_err());
        assert_eq!(pkg.part(&comments).unwrap(), before);
    }

    #[test]
    fn notes_at_grid_edge_have_an_in_bounds_nonempty_anchor() {
        let mut pkg = Package::open(&crate::blank().unwrap()).unwrap();
        let part = sheet::parts(&pkg).unwrap().remove(0);
        set(&mut pkg, &part, "XFD1048576", "A", "edge").unwrap();
        let vml = vml_target(&pkg, &part).unwrap().unwrap();
        let doc = parse(pkg.part(&vml).unwrap()).unwrap();
        let anchor = doc.descendants().find(|n| n.is_element() && n.tag_name().name() == "Anchor").unwrap().text().unwrap();
        let values = anchor.split(',').map(|v| v.trim().parse::<i32>().unwrap()).collect::<Vec<_>>();
        assert!(values[0] < values[4] && values[4] <= 16_383);
        assert!(values[2] < values[6] && values[6] <= 1_048_575);
    }

    #[test]
    #[ignore = "writes an Excel interoperability fixture"]
    fn notes_excel_fixture() {
        let mut pkg = Package::open(&crate::blank().unwrap()).unwrap();
        let part = sheet::parts(&pkg).unwrap().remove(0);
        set(&mut pkg, &part, "B2", "Alice", "First & second\n줄").unwrap();
        set(&mut pkg, &part, "C5", "Bob", "Other note").unwrap();
        let out = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../target/agile/x5/fixtures"));
        std::fs::create_dir_all(out).unwrap();
        std::fs::write(out.join("notes_generated.xlsx"), pkg.encode().unwrap()).unwrap();
    }
}

pub(super) fn delete(pkg: &mut Package, sheet_part: &str, cell: &str) -> DltResult<()> {
    check_protection(pkg, sheet_part)?;
    let (row, col) = sheet::coordinate(cell)?;
    check_thread(pkg, sheet_part, cell)?;
    let part = target(pkg, sheet_part, COMMENTS)?.ok_or_else(|| invalid("note does not exist"))?;
    let bytes = pkg.part(&part)?.to_vec();
    let doc = parse(&bytes)?;
    let matching = doc.descendants().filter(|n| n.is_element() && n.tag_name().name() == "comment" && n.attribute("ref").is_some_and(|r| r.eq_ignore_ascii_case(cell))).collect::<Vec<_>>();
    if matching.len() > 1 { return Err(invalid("multiple notes occupy this cell")); }
    let note = matching.first().copied().ok_or_else(|| invalid("note does not exist"))?;
    let index = note.attribute("authorId").and_then(|v| v.parse::<usize>().ok());
    if index.and_then(|i| child(doc.root_element(), "authors")?.children().filter(|n| n.is_element() && n.tag_name().name() == "author").nth(i))
        .and_then(|n| n.text()).is_some_and(|name| name.get(..3).is_some_and(|prefix| prefix.eq_ignore_ascii_case("tc="))) {
        return Err(invalid("threaded comment fallback cannot be deleted as a note"));
    }
    pkg.set_part(&part, xml::apply_checked(&bytes, vec![xml::remove_element(&note.range())])?)?;
    if let Some(vml) = vml_target(pkg, sheet_part)? {
        let bytes = pkg.part(&vml)?.to_vec();
        let doc = parse(&bytes)?;
        let edits = doc.descendants().filter(|n| n.is_element() && n.tag_name().name() == "shape" && note_shape(*n, row, col)).map(|n| xml::remove_element(&n.range())).collect();
        pkg.set_part(&vml, xml::apply_checked(&bytes, edits)?)?;
    }
    Ok(())
}

pub(super) fn clear_range(pkg: &mut Package, sheet_part: &str, bounds: ((i32, i32), (i32, i32))) -> DltResult<()> {
    let notes = view(pkg, sheet_part)?;
    for cell in notes.keys() {
        let (row, col) = sheet::coordinate(cell)?;
        if (bounds.0.0..=bounds.1.0).contains(&row) && (bounds.0.1..=bounds.1.1).contains(&col) {
            delete(pkg, sheet_part, cell)?;
        }
    }
    Ok(())
}
