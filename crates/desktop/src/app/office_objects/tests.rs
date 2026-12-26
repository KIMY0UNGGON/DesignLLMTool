use super::super::test_support::{repository_root, Host, Window};
use super::*;
use designllm_contracts::{FlowBlock, OfficeEdit, OfficeObject, Table, TableCell};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn open(host: &mut Host, path: &Path) -> String {
    host.call("artifact.open", json!({"actor":"test","request_id":new_id(),"path":path})).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned()
}
fn objects(host: &mut Host, id: &str) -> Vec<OfficeObject> {
    serde_json::from_value(
        host.call("artifact.inspect", json!({"artifact_id":id,"office_objects":true})).unwrap()["objects"].clone(),
    )
    .unwrap()
}
fn edit(host: &mut Host, id: &str, target: &str, edit: OfficeEdit) {
    let op = Operation::EditOfficeObject { object_id: target.into(), edit };
    let intent = op.intent();
    host.apply(id, vec![op], [intent].into()).unwrap();
}
fn save_and_open(host: &mut Host, id: &str) -> String {
    let a = host.artifact(id);
    let p =
        std::env::temp_dir().join(format!("{}.{}", new_id(), designllm_contracts::artifact_native_extension(a.kind)));
    host.call(
        "artifact.save",
        json!({"artifact_id":id,"request_id":new_id(),"expected_revision":a.revision,"target_path":p}),
    )
    .unwrap();
    let next = open(host, &p);
    fs::remove_file(p).unwrap();
    next
}
fn fixture(file: &str) -> PathBuf {
    repository_root().join("fixtures/office").join(file)
}

#[test]
fn slide_ribbon_inserts_a_native_table_opens_it_and_saves_vector_text() {
    use designllm_contracts::Primitive;
    let mut host = Host::start();
    let id = host.create("slides", "표");
    let mut w = Window::open_with_previews(&mut host, &id);
    w.app.screen = crate::app::Screen::Editor;
    w.step(&mut host, "nav.ribbon_tab", json!({"tab":"insert"})).unwrap();
    let click = |w: &mut Window, host: &mut Host, label: &str| {
        crate::ui_record::begin();
        w.settled_draw(host, 1.0);
        let control = crate::ui_record::finish().into_iter().rfind(|c| c.label == label && c.enabled).expect(label);
        w.click(host, 1.0, control.rect.center(), false);
        w.settled_draw(host, 1.0);
    };
    click(&mut w, &mut host, "표");
    let items = objects(&mut host, &id);
    let [table] = &items[..] else { panic!("{items:?} {:?}", w.message()) };
    let OfficeObjectBody::Table { rows: 2, columns: 2, cells, .. } = &table.body else { panic!() };
    let drawn = |w: &Window, text: &str| {
        let page = &w.app.page_textures[&0].page;
        assert!(!page.primitives.iter().any(|p| matches!(p, Primitive::Image { .. })));
        // A Korean heading and its Latin digit can be separate font runs.
        let runs: String = page.primitives.iter().filter_map(|p| match p {
            Primitive::Text { text, .. } => Some(text.as_str()),
            _ => None,
        }).collect();
        assert!(!text.is_empty() && runs.contains(text), "expected {text:?} in {runs:?}");
    };
    drawn(&w, &cells[0].text);
    let editor = w.app.office_editor.as_mut().expect("the new native table opens for editing");
    assert_eq!(editor.objects[editor.object].id, table.id);
    editor.draft = "서울".into();
    click(&mut w, &mut host, "적용");
    drawn(&w, "서울");
    let reopened = save_and_open(&mut host, &id);
    assert!(matches!(&objects(&mut host, &reopened)[0].body,
        OfficeObjectBody::Table { rows: 2, columns: 2, cells, .. } if cells[0].text == "서울"));
}

#[test]
fn native_office_powerpoint_data_stays_editable_after_save() {
    let mut host = Host::start();
    let id = open(&mut host, &fixture("native-data.pptx"));
    let items = objects(&mut host, &id);
    let tbl = &items.iter().find(|o| matches!(o.body, OfficeObjectBody::Table { .. })).unwrap().id;
    let chart = &items.iter().find(|o| matches!(o.body, OfficeObjectBody::Chart { .. })).unwrap().id;
    let page = match host.artifact(&id).body {
        ArtifactBody::Slides(doc) => doc.pages[0].id.clone(),
        _ => unreachable!(),
    };
    host.apply(
        &id,
        vec![
            Operation::SetPageNotes { page_id: page, notes: "Keep this note".into() },
            Operation::EditOfficeObject {
                object_id: tbl.clone(),
                edit: OfficeEdit::TableText { row: 1, column: 0, text: "연구 팀".into() },
            },
        ],
        [Intent::Content].into(),
    )
    .unwrap();
    edit(&mut host, &id, tbl, OfficeEdit::Merge { row: 1, column: 0, row_span: 1, column_span: 2 });
    let after = save_and_open(&mut host, &id);
    let items = objects(&mut host, &after);
    assert!(
        matches!(&items[0].body,OfficeObjectBody::Table{cells,..} if cells.last().is_some_and(|c|c.column_span==2 && c.text=="연구 팀\n이번 분기"))
    );
    edit(&mut host, &after, tbl, OfficeEdit::Split { row: 1, column: 0, into: None });
    edit(
        &mut host,
        &after,
        chart,
        OfficeEdit::ChartValue { series: 1, field: "value".into(), index: 1, value: "53.5".into() },
    );
    edit(
        &mut host,
        &after,
        chart,
        OfficeEdit::ChartValue { series: 0, field: "category".into(), index: 0, value: "첫 분기".into() },
    );
    edit(
        &mut host,
        &after,
        chart,
        OfficeEdit::ChartValue { series: 0, field: "name".into(), index: 0, value: "목표".into() },
    );
    let reopened = save_and_open(&mut host, &after);
    let items = objects(&mut host, &reopened);
    assert!(matches!(&items[0].body,OfficeObjectBody::Table{cells,..} if cells.len()==4));
    assert!(
        matches!(&items[1].body,OfficeObjectBody::Chart{fields} if fields.iter().any(|v|v.value=="53.5")&&fields.iter().any(|v|v.value=="목표")&&fields.iter().filter(|v|v.value=="첫 분기").count()==2)
    );
    assert!(matches!(host.artifact(&reopened).body,ArtifactBody::Slides(d) if d.pages[0].notes=="Keep this note"));
    let mut window = Window::open(&mut host, &reopened);
    window.app.open_office_object(Some(chart.clone()));
    window.settle(&mut host);
    window.draw(&mut host, 1.0);
    let editor = window.app.office_editor.as_ref().unwrap();
    assert_eq!(editor.objects[editor.object].id, *chart);
    assert!(editor.ticket.is_none());
    assert!(editor.message.is_empty());
}

#[test]
fn native_office_hwp_merge_moves_paragraphs_and_preserves_other_cells() {
    let mut host = Host::start();
    let id = host.create("hwp", "Merge");
    let ArtifactBody::Flow(doc) = host.artifact(&id).body else { unreachable!() };
    let rows = (0..2)
        .map(|r| {
            (0..3)
                .map(|c| TableCell { fill: None, vertical_align: None, padding: Default::default(), 
                    id: format!("cell{r}{c}"),
                    column_span: 1,
                    row_span: 1,
                    blocks: vec![FlowBlock::Paragraph(Paragraph {
                        id: format!("p{r}{c}"),
                        style_ref: None,
                        format: Default::default(),
                        runs: vec![TextRun {
                            id: format!("r{r}{c}"),
                            text: format!("값{r}{c}"),
                            style: Default::default(),
                            protected: false,
                        }],
                    })],
                })
                .collect()
        })
        .collect();
    host.apply(
        &id,
        vec![Operation::InsertFlowBlock {
            section_id: doc.sections[0].id.clone(),
            index: doc.sections[0].blocks.len() as u32,
            block: FlowBlock::Table(Table {
                id: "table1".into(),
                rows,
                column_widths: vec![820000; 3],
                style: Default::default(),
            }),
        }],
        [Intent::Content].into(),
    )
    .unwrap();
    let imported = save_and_open(&mut host, &id);
    let table = objects(&mut host, &imported)[0].id.clone();
    // Hangul drops a column in which no cell starts (docs/office/hangul-table-model.md): the merged cell takes one column.
    edit(&mut host, &imported, &table, OfficeEdit::Merge { row: 0, column: 0, row_span: 2, column_span: 2 });
    let merged = save_and_open(&mut host, &imported);
    let t = objects(&mut host, &merged).remove(0);
    assert!(
        matches!(&t.body,OfficeObjectBody::Table{cells,..} if cells.len()==3 && cells[0].text=="값00\n값01\n값10\n값11" && cells[0].row_span==2 && cells[0].column_span==1)
    );
    edit(&mut host, &merged, &t.id, OfficeEdit::Split { row: 0, column: 0, into: None });
    let split = save_and_open(&mut host, &merged);
    assert!(
        matches!(&objects(&mut host,&split)[0].body,OfficeObjectBody::Table{cells,..} if cells.len()==4&&cells.last().unwrap().text=="값12"&&cells[2].text.is_empty())
    );
}

#[test]
fn native_office_macro_is_explicit_and_roundtrips_in_xlsm() {
    let mut host = Host::start();
    let id = open(&mut host, &fixture("native-macro.xlsm"));
    assert_eq!(host.artifact(&id).revision, 0);
    let m = objects(&mut host, &id)
        .into_iter()
        .find(
            |o| matches!(&o.body,OfficeObjectBody::MacroModule{procedures} if procedures.iter().any(|p|p=="say_hello")),
        )
        .unwrap();
    let missing = Operation::EditOfficeObject {
        object_id: m.id.clone(),
        edit: OfficeEdit::RunMacro { procedure: "NoSuchSub".into(), sheet: 0 },
    };
    assert!(host.apply(&id, vec![missing], [Intent::Content].into()).is_err());
    assert_eq!(host.artifact(&id).revision, 0);
    let mut window = Window::open(&mut host, &id);
    window.app.open_office_object(Some(m.id.clone()));
    window.settle(&mut host);
    window.draw(&mut host, 1.0);
    fn button(shape: &egui::epaint::Shape) -> Option<Pos2> {
        match shape {
            egui::epaint::Shape::Text(text) if ["매크로 실행", "Run macro"].contains(&text.galley.text()) => {
                Some(text.pos + text.galley.size() * 0.5)
            }
            egui::epaint::Shape::Vec(shapes) => shapes.iter().find_map(button),
            _ => None,
        }
    }
    let position = window.shapes.iter().find_map(|s| button(&s.shape)).expect("run macro button");
    window.click(&mut host, 1.0, position, false);
    window.draw(&mut host, 1.0);
    assert!(window.app.office_editor.as_ref().unwrap().message.contains("Hello from Python!"));
    let next = save_and_open(&mut host, &id);
    assert_eq!(host.artifact(&next).kind, ArtifactKind::Xlsm);
    assert!(objects(&mut host, &next).iter().any(|o| o.id == m.id));
}

#[test]
fn the_office_editor_sends_each_edit_with_every_intent_its_operation_needs() {
    use std::collections::BTreeSet;
    let mut host = Host::start();
    let id = open(&mut host, &fixture("native-macro.xlsm"));
    let m = objects(&mut host, &id)
        .into_iter()
        .find(|o| matches!(&o.body,OfficeObjectBody::MacroModule{procedures} if procedures.iter().any(|p|p=="say_hello")))
        .unwrap();
    let mut window = Window::open(&mut host, &id);
    window.app.open_office_object(Some(m.id.clone()));
    window.settle(&mut host);
    window.draw(&mut host, 1.0);
    fn button(shape: &egui::epaint::Shape) -> Option<Pos2> {
        match shape {
            egui::epaint::Shape::Text(text) if ["매크로 실행", "Run macro"].contains(&text.galley.text()) => {
                Some(text.pos + text.galley.size() * 0.5)
            }
            egui::epaint::Shape::Vec(shapes) => shapes.iter().find_map(button),
            _ => None,
        }
    }
    let position = window.shapes.iter().find_map(|s| button(&s.shape)).expect("run macro button");
    let mark = window.calls.len();
    window.click(&mut host, 1.0, position, false);
    let sent: Vec<serde_json::Value> = window.calls[mark..]
        .iter()
        .filter(|(method, _, _)| method == "changes.apply")
        .map(|(_, params, _)| params.clone())
        .collect();
    let [params] = sent.as_slice() else { panic!("the run sends one change, it sent {}", sent.len()) };
    let operations: Vec<Operation> = serde_json::from_value(params["operations"].clone()).unwrap();
    let [operation] = operations.as_slice() else { panic!("the change holds one operation") };
    let allowed: BTreeSet<Intent> = serde_json::from_value(params["allowed_intents"].clone()).unwrap();
    assert_eq!(allowed, operation.intents(), "the editor allows every intent the operation needs");
}
