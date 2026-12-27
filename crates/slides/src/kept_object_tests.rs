//! `PAGE_EMPTY` on slides whose only content is an object of the file that the pages have no node for.

use designllm_contracts::EngineAdapter;
use designllm_package::Package;

use crate::ppt_axes::{part_text, slide_parts, Env};
use crate::{is_kept_object, SlidesEngine};

const FIXTURE: &[u8] = include_bytes!("../../../fixtures/office/native-data.pptx");

#[test]
fn scale_audit_slide_edit_reuses_pages_and_mappings() {
    use designllm_contracts::ArtifactBody;
    let source = Env::new().open(FIXTURE).unwrap();
    let mut state = crate::state_of(&source).unwrap();
    state.pages[0].notes = "updated".into();
    let id = state.pages[0].id.clone();
    let pages = state.pages.as_ptr();
    let mapping = state.mappings[&id]["part"].as_str().unwrap().as_ptr();
    let mut expected = source.clone();
    let ArtifactBody::Slides(doc) = &mut expected.body else { panic!() };
    doc.pages[0].notes = "updated".into();
    let edited = crate::with_state(&source, state);
    assert_eq!(serde_json::to_vec(&edited).unwrap(), serde_json::to_vec(&expected).unwrap());
    let ArtifactBody::Slides(doc) = &edited.body else { panic!() };
    assert_eq!(doc.pages.as_ptr(), pages);
    assert_eq!(edited.native.unwrap().mappings[&id]["part"].as_str().unwrap().as_ptr(), mapping);
}

#[test]
fn chart_copy_remains_verifiable_after_removing_the_original_slide() {
    use designllm_contracts::Operation;
    let env = Env::new();
    let source = env.open(FIXTURE).unwrap();
    let page_id = crate::state_of(&source).unwrap().pages[0].id.clone();
    let changed = env.change(&source, vec![
        Operation::DuplicatePage { page_id: page_id.clone(), index: 1 },
        Operation::RemovePage { page_id },
    ]).unwrap();
    let bytes = env.save(&changed).unwrap();
    let report = SlidesEngine.verify_saved(&changed, &bytes, &env.ctx()).unwrap();
    assert!(!report.diagnostics.iter().any(|d| d.blocking), "{:?}", report.diagnostics);
}

#[test]
fn export_normalizes_the_format_before_dispatch_and_validation() {
    use designllm_contracts::{Editability, ExportRequest};
    let env = Env::new();
    let deck = env.open(FIXTURE).unwrap();
    let export = |format: &str| {
        let request = ExportRequest {
            artifact_id: deck.id.clone(), expected_revision: deck.revision, format: format.into(),
            required_editability: Editability::None, allowed_losses: vec![], profile: Default::default(), page_indices: None, node_ids: None,
        };
        SlidesEngine.export(&deck, &request, &env.ctx()).unwrap()
    };
    for (base, variants) in [("pdf", ["PDF", " pdf "]), ("pptx", ["PPTX", " PpTx "])] {
        let expected = export(base);
        for format in variants {
            let actual = export(format);
            assert_eq!(actual.mime, expected.mime);
            assert!(actual.bytes == expected.bytes, "export changed for {format:?}");
        }
    }
}

#[test]
fn presentation_exports_match_the_main_type_and_preserve_vba() {
    use designllm_contracts::{Editability, ExportRequest};
    use designllm_package::opc;
    use designllm_pptx::ns;
    let env = Env::new();
    let mut package = Package::open(FIXTURE).unwrap();
    let mut types = opc::ContentTypes::parse(package.part(opc::CONTENT_TYPES_PART).unwrap()).unwrap();
    types.set_override(ns::PRESENTATION_PART, "application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml");
    types.set_override("ppt/vbaProject.bin", "application/vnd.ms-office.vbaProject");
    package.set_part(opc::CONTENT_TYPES_PART, types.to_xml()).unwrap();
    package.set_part("ppt/vbaProject.bin", b"opaque".to_vec()).unwrap();
    let mut rels = opc::parse_rels(package.part(ns::PRESENTATION_RELS_PART).unwrap()).unwrap();
    rels.push(opc::Relationship {
        id: opc::next_rel_id(&rels), rel_type: "http://schemas.microsoft.com/office/2006/relationships/vbaProject".into(),
        target: "vbaProject.bin".into(), external: false,
    });
    package.set_part(ns::PRESENTATION_RELS_PART, opc::rels_to_xml(&rels)).unwrap();
    let deck = env.open(&package.encode().unwrap()).unwrap();
    let mut req = ExportRequest {
        artifact_id: deck.id.clone(), expected_revision: deck.revision, format: "pptx".into(),
        required_editability: Editability::Objects, allowed_losses: vec![], profile: Default::default(), page_indices: None, node_ids: None,
    };
    assert!(SlidesEngine.export(&deck, &req, &env.ctx()).unwrap_err().message.contains(".pptm"));
    req.format = " PPTM ".into();
    let saved = SlidesEngine.export(&deck, &req, &env.ctx()).unwrap();
    assert_eq!(ns::presentation_extension(&saved.mime), Some("pptm"));
    assert_eq!(Package::open(&saved.bytes).unwrap().part("ppt/vbaProject.bin").unwrap(), b"opaque");
    assert!(SlidesEngine.export(&env.open(FIXTURE).unwrap(), &req, &env.ctx()).is_err());
    let mut wrong_type = package.clone();
    types.set_override(ns::PRESENTATION_PART, ns::CT_PRESENTATION);
    wrong_type.set_part(opc::CONTENT_TYPES_PART, types.to_xml()).unwrap();
    let mut unlinked = package.clone();
    rels.pop();
    unlinked.set_part(ns::PRESENTATION_RELS_PART, opc::rels_to_xml(&rels)).unwrap();
    for bad in [wrong_type, unlinked] {
        let report = SlidesEngine.verify_saved(&deck, &bad.encode().unwrap(), &env.ctx()).unwrap();
        assert!(report.diagnostics.iter().any(|d| d.blocking && d.code == "PPTX_RELATIONSHIP_MISMATCH"));
    }
    package.set_part("ppt/vbaProject.bin", b"tampered".to_vec()).unwrap();
    let report = SlidesEngine.verify_saved(&deck, &package.encode().unwrap(), &env.ctx()).unwrap();
    assert!(report.diagnostics.iter().any(|d| d.blocking && d.code == "PPTX_PART_CHANGED"));
}

/// The fixture's slide with its shape tree's objects replaced, or as it is.
fn page_empty(env: &Env, objects: Option<&str>) -> bool {
    let mut bytes = FIXTURE.to_vec();
    if let Some(objects) = objects {
        let name = slide_parts(FIXTURE).remove(0);
        let xml = part_text(FIXTURE, &name);
        let (start, end) = (xml.find("<p:graphicFrame").expect("an object"), xml.rfind("</p:graphicFrame>").expect("an object") + "</p:graphicFrame>".len());
        let mut package = Package::open(FIXTURE).expect("the fixture");
        package.set_part(&name, format!("{}{objects}{}", &xml[..start], &xml[end..]).into_bytes()).expect("the slide");
        bytes = package.encode().expect("the package");
    }
    let artifact = env.open(&bytes).expect("the deck");
    SlidesEngine.validate(&artifact, &env.ctx()).iter().any(|d| d.code == "PAGE_EMPTY")
}

#[test]
fn a_slide_with_only_a_chart_a_table_or_a_group_is_not_empty() {
    let env = Env::new();
    assert!(!page_empty(&env, None), "a chart and a table");

    let xml = part_text(FIXTURE, &slide_parts(FIXTURE)[0]);
    let frames: Vec<&str> = xml.split_inclusive("</p:graphicFrame>").filter_map(|part| part.find("<p:graphicFrame").map(|at| &part[at..])).collect();
    assert_eq!(frames.len(), 2);
    for frame in frames {
        assert!(!page_empty(&env, Some(frame)), "one object alone");
    }

    let group = r#"<p:grpSp><p:nvGrpSpPr><p:cNvPr id="40" name="Group"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="914400" y="914400"/><a:ext cx="1828800" cy="914400"/><a:chOff x="914400" y="914400"/><a:chExt cx="1828800" cy="914400"/></a:xfrm></p:grpSpPr><p:sp><p:nvSpPr><p:cNvPr id="41" name="Box"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="914400" y="914400"/><a:ext cx="1828800" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="2F7D5B"/></a:solidFill></p:spPr></p:sp></p:grpSp>"#;
    assert!(!page_empty(&env, Some(group)), "a group");

    assert!(page_empty(&env, Some("")), "a slide without objects is still reported");
}

#[test]
fn slide_reading_includes_table_cells_and_combines_runs() {
    let env = Env::new();
    let artifact = env.open(FIXTURE).unwrap();
    let texts = SlidesEngine.slide_texts(&artifact, &env.ctx()).unwrap();
    assert_eq!(texts[0], ["팀", "분기", "디자인 팀", "이번 분기"]);
}

#[test]
fn merged_table_cells_read_like_powerpoint_grid_coordinates() {
    let frame = r#"<p:graphicFrame xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
        <p:nvGraphicFramePr><p:cNvPr id="2"/></p:nvGraphicFramePr><a:graphic><a:graphicData><a:tbl>
        <a:tblGrid><a:gridCol/><a:gridCol/></a:tblGrid>
        <a:tr><a:tc gridSpan="2"><a:txBody><a:p><a:r><a:t>A</a:t></a:r><a:br/><a:r><a:t>B</a:t></a:r></a:p></a:txBody></a:tc><a:tc hMerge="1"/></a:tr>
        <a:tr><a:tc/><a:tc rowSpan="2"><a:txBody><a:p><a:r><a:t>C</a:t></a:r></a:p></a:txBody></a:tc></a:tr>
        <a:tr><a:tc/><a:tc vMerge="1"/></a:tr></a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#;
    let mut texts = Vec::new();
    crate::native::table_texts(frame.as_bytes(), &mut texts).unwrap();
    assert_eq!(texts, ["A\nB", "A\nB", "C", "C"]);
}

#[test]
fn only_whole_objects_of_the_shape_tree_count() {
    for anchor in ["p:sld[0]/p:cSld[0]/p:spTree[0]/p:graphicFrame#4[0]", "p:sld[0]/p:cSld[0]/p:spTree[0]/mc:AlternateContent[1]"] {
        assert!(is_kept_object(anchor), "{anchor}");
    }
    for anchor in ["p:sld[0]/p:timing[0]", "p:sld[0]/p:cSld[0]/p:spTree[0]/p:grpSpPr[0]", "p:sld[0]/p:cSld[0]/p:spTree[0]/p:sp#2[0]/p:extLst[0]", "p:sld[0]/p:cSld[0]/p:bg[0]"] {
        assert!(!is_kept_object(anchor), "{anchor}");
    }
}

fn add_table(page: &str) -> designllm_contracts::Operation {
    use serde_json::json;
    let bounds = json!({"x": 762000, "y": 762000, "width": 6858000, "height": 1828800});
    let mut rows = vec![];
    let mut children = vec![];
    for (r, row) in [["분기 Q1", "", "Total"], ["서울", "10", "20"], ["Busan", "30", "40"]].iter().enumerate() {
        let mut ids = vec![];
        for (c, text) in row.iter().enumerate() {
            let id = format!("c{r}{c}");
            children.push(json!({"id": id, "text": text, "kind": "rectangle", "bounds": bounds,
                "style": {"align": (["left", "center", "right"][c]), "font_size": 228600}}));
            ids.push(id);
        }
        rows.push(json!({"id": format!("r{r}"), "cell_ids": ids}));
    }
    let node = serde_json::from_value(json!({
        "id": "sales", "kind": "group", "bounds": bounds, "children": children,
        "table": {"rows": rows, "header_row_id":"r0", "column_widths":[2,1,1],
            "cell_spans": {"c00":{"row_span":1, "column_span":2}}}
    })).unwrap();
    designllm_contracts::Operation::AddNode { page_id: page.into(), parent_id: None, node }
}

#[test]
fn a_new_table_is_native_editable_and_drawn_as_text() {
    use designllm_contracts::{Editability, ExportRequest, OfficeEdit::*, OfficeObjectBody, Operation, Primitive, Size};
    let env = Env::new();
    let source = env.open(&designllm_pptx::blank_deck("Sales", Size::slide()).unwrap()).unwrap();
    let page = &crate::ppt_axes::pages(&source)[0].id;
    let edit = |id: &str, edit| Operation::EditOfficeObject { object_id: id.into(), edit };
    let deck = env.change(&source, vec![
        add_table(page),
        edit("sales", TableText { row: 1, column: 1, text: "A & B".into() }),
    ]).unwrap();
    if let Some(path) = std::env::var_os("DLT_PPT_TABLE_EDITED") {
        let edited = env.open(&std::fs::read(path).unwrap()).unwrap();
        let objects = SlidesEngine.office_objects(&edited, &env.ctx()).unwrap();
        let OfficeObjectBody::Table { rows: 3, columns: 3, cells, .. } = &objects[0].body else { panic!() };
        assert_eq!(cells[0].column_span, 2);
        assert_eq!(cells[3].text, "편집 OK");
    }
    let table = SlidesEngine.office_objects(&deck, &env.ctx()).unwrap().remove(0);
    let id = &table.id;
    let deck = env.change(&deck, vec![
        edit(id, InsertColumns { column: 1, count: 1 }),
        edit(id, DeleteColumns { column: 1, count: 1 }),
        edit(id, InsertRows { row: 2, count: 2, above: false }),
        edit(id, DeleteRows { row: 2, count: 2 }),
        edit(id, Split { row: 0, column: 0, into: None }),
        edit(id, Merge { row: 0, column: 0, row_span: 1, column_span: 2 }),
        edit(id, ColumnWidth { column: 0, width: 270.0 }),
        edit(id, ColumnWidth { column: 1, width: 135.0 }),
        edit(id, ColumnWidth { column: 2, width: 135.0 }),
        edit(id, RowHeight { row: 2, height: 54.0 }),
    ]).unwrap();
    for invalid in [DeleteRows { row: 0, count: 3 }, InsertColumns { column: 0, count: u32::MAX },
        ColumnWidth { column: 1, width: f64::NAN }, TableText { row: 0, column: 1, text: "covered".into() }] {
        assert!(env.change(&deck, vec![edit(id, invalid)]).is_err());
    }
    let saved = env.save(&deck).unwrap();
    let reopened = env.open(&saved).unwrap();
    let objects = SlidesEngine.office_objects(&reopened, &env.ctx()).unwrap();
    let OfficeObjectBody::Table { rows: 3, columns: 3, cells, .. } = &objects[0].body else { panic!() };
    assert_eq!(cells.len(), 8);
    assert_eq!(cells[0].column_span, 2);
    assert_eq!(cells[0].text, "분기 Q1");
    assert_eq!(cells[3].text, "A & B");
    let scene = SlidesEngine.layout(&deck, &env.ctx()).unwrap();
    let page = &scene.pages[0];
    let region = page.source_map.iter().find(|r| &r.node_id == id).unwrap();
    assert_eq!(region.bounds.height, (48 + 48 + 54) * 12700);
    assert_eq!(page.node_clips.len(), 8);
    assert_eq!(page.node_clips[0].rect.width, 405 * 12700);
    assert_eq!(page.node_clips[7].rect.height, 54 * 12700);
    assert!(!page.primitives.iter().any(|p| matches!(p, Primitive::Image { .. })));
    for format in ["pptx", "pdf", "svg", "png"] {
        let req = ExportRequest {
            artifact_id: deck.id.clone(), expected_revision: deck.revision, format: format.into(),
            required_editability: Editability::None, allowed_losses: vec![], profile: Default::default(), page_indices: None, node_ids: None,
        };
        let result = SlidesEngine.export(&deck, &req, &env.ctx()).unwrap();
        assert!(!result.bytes.is_empty());
        if format == "svg" {
            let svg = std::str::from_utf8(&result.bytes).unwrap();
            assert!(svg.contains("<text") && svg.contains("Busan") && !svg.contains("<image"));
        }
        if let Some(dir) = std::env::var_os("DLT_PPT_DUMP") {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(std::path::Path::new(&dir).join(format!("sales.{format}")), result.bytes).unwrap();
        }
    }
}

#[test]
fn a_table_on_an_inserted_slide_survives_save() {
    use designllm_contracts::{Operation, Page, Size};
    let env = Env::new();
    let source = env.open(&designllm_pptx::blank_deck("Sales", Size::slide()).unwrap()).unwrap();
    let deck = env.change(&source, vec![
        Operation::InsertPage { index: 1, page: Page::new("new", Size::slide()) },
        add_table("new"),
    ]).unwrap();
    let bytes = env.save(&deck).unwrap();
    let reopened = env.open(&bytes).unwrap();
    assert_eq!(SlidesEngine.office_objects(&reopened, &env.ctx()).unwrap()[0].page, Some(1));
    let report = SlidesEngine.verify_saved(&deck, &bytes, &env.ctx()).unwrap();
    assert!(!report.diagnostics.iter().any(|d| d.blocking), "{:?}", report.diagnostics);
}
