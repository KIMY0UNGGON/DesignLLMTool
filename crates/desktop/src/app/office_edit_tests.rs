use super::test_support::{Host, Window};
use super::*;

#[test]
fn office_replace_all_roundtrips_and_undo_restores_each_native_document() {
    let mut host = Host::start();
    for kind in ["docx", "hwpx", "hwp", "slides"] {
        let id = host.create(kind, "Office");
        let initial = host.artifact(&id);
        let value = "가👩‍🔬 날짜 · 날짜 끝";
        let ops = match initial.body {
            ArtifactBody::Flow(doc) => {
                let Some(designllm_contracts::FlowBlock::Paragraph(p)) = doc.sections[0].blocks.first() else {
                    panic!("blank paragraph")
                };
                vec![Operation::ReplaceText {
                    range: TextRange { paragraph_id: p.id.clone(), start: 0, end: 0 },
                    text: value.into(),
                }]
            }
            ArtifactBody::Slides(_) => {
                let node = serde_json::from_value(json!({"id":"text-1","kind":"text","bounds":{"x":0,"y":0,"width":3000000,"height":1200000},"text":value})).unwrap();
                vec![Operation::InsertPage {
                    index: 0,
                    page: Page {
                        id: "page-1".into(),
                        size: Size::slide(),
                        nodes: vec![node],
                        notes: String::new(),
                        name: None,
                        role: None,
                    },
                }]
            }
            _ => unreachable!(),
        };
        host.apply(&id, ops, [Intent::Content].into()).unwrap();
        let mut window = Window::open(&mut host, &id);
        window.app.invoke_ui("text.replace_all", json!({"find":"날짜","text":"마감일"}));
        window.settle(&mut host);
        let result = host.artifact(&id);
        assert_eq!(result.revision, 2, "{kind} {:?}", window.message());
        let file = std::env::temp_dir().join(format!(
            "office-test-{}.{}",
            new_id(),
            designllm_contracts::artifact_native_extension(result.kind)
        ));
        host.call(
            "artifact.save",
            json!({"artifact_id":id,"expected_revision":2,"request_id":new_id(),"target_path":file}),
        )
        .unwrap();
        let reopened = host.call("artifact.open", json!({"actor":"test","request_id":new_id(),"path":file})).unwrap();
        std::fs::remove_file(file).unwrap();
        let saved = host.artifact(reopened["id"].as_str().unwrap());
        assert!(serde_json::to_string(&saved.body).unwrap().contains("마감일"));
        assert!(super::replace_all::replacements(&saved.body, "날짜", "새 글").is_empty());
        window.app.history(false).unwrap();
        window.settle(&mut host);
        assert_eq!(super::replace_all::replacements(&host.artifact(&id).body, "날짜", "새 글").len(), 2);
    }
}

#[test]
fn office_grid_edits_and_saves_the_formula_in_the_window() {
    let mut host = Host::start();
    let id = host.create("xlsx", "Workbook");
    let mut window = Window::open(&mut host, &id);
    window.draw(&mut host, 1.0);
    let board = window.app.board_rect.expect("worksheet area");
    // Type into the formula bar above the active worksheet.
    let field = egui::pos2(board.left() + 180.0, board.top() + 10.0);
    window.click(&mut host, 1.0, field, false);
    window.frame(&mut host, 1.0, vec![egui::Event::Text("=2+3".into())]);
    let path = std::env::temp_dir().join(format!("office-test-{}.xlsx", new_id()));
    window.app.save_path = path.to_string_lossy().into_owned();
    window.app.save_active();
    window.settle(&mut host);
    window.draw(&mut host, 1.0);
    let saved = host.call("artifact.open", json!({"actor":"test","request_id":new_id(),"path":path})).unwrap();
    let opened_id = saved["id"].as_str().unwrap();
    let mut reopened = Window::open(&mut host, opened_id);
    reopened.app.invoke_ui("text.set", json!({"node_id":"1!B1", "text":"=A1*2"}));
    reopened.settle(&mut host);
    reopened.app.save_active();
    reopened.settle(&mut host);
    let again = host.call("artifact.open", json!({"actor":"test","request_id":new_id(),"path":path})).unwrap();
    let ArtifactBody::Workbook(verified) = host.artifact(again["id"].as_str().unwrap()).body else {
        panic!("workbook")
    };
    assert_eq!(verified[0].cells["B1"].display, "10");
    std::fs::write(&path, b"externally replaced").unwrap();
    reopened.app.save_active();
    reopened.settle(&mut host);
    assert_eq!(std::fs::read(&path).unwrap(), b"externally replaced");
    std::fs::remove_file(&path).unwrap();
    let ArtifactBody::Workbook(ws) = host.artifact(saved["id"].as_str().unwrap()).body else { panic!("workbook") };
    assert_eq!(ws[0].cells["A1"].display, "5");
    assert_eq!(ws[0].cells["A1"].input, "=2+3");
}
