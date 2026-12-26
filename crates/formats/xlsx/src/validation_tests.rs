//! End-to-end checks of conditional formats and data validation through the workbook engine (X5-C): the edits persist through a
//! save and reopen, a stop alert refuses an entry, and a warning or information alert is reported and applied.
use super::*;

#[derive(Default)]
struct Assets(std::sync::Mutex<BTreeMap<String, Vec<u8>>>);
impl AssetStore for Assets {
    fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef> {
        let asset = AssetRef { sha256: sha256(bytes), mime: mime.into(), bytes: bytes.len() as u64 };
        self.0.lock().unwrap().insert(asset.sha256.clone(), bytes.to_vec());
        Ok(asset)
    }
    fn read(&self, asset: &AssetRef) -> DltResult<Vec<u8>> {
        Ok(self.0.lock().unwrap()[&asset.sha256].clone())
    }
    fn lookup(&self, _: &str) -> DltResult<AssetRef> {
        unreachable!()
    }
}

struct NoRenderer;
impl RenderProvider for NoRenderer {
    fn shape_text(&self, _: &str, _: &Style) -> DltResult<ShapedText> { unreachable!() }
    fn encode(&self, _: &RenderScene, _: &str, _: &RenderProfile, _: &dyn AssetStore) -> DltResult<EncodedOutput> { unreachable!() }
    fn font_catalog_fingerprint(&self) -> String { String::new() }
    fn available_fonts(&self) -> Vec<String> { Vec::new() }
    fn hit_test(&self, _: &RenderPage, _: Point) -> DltResult<Option<HitTestResult>> { unreachable!() }
    fn caret_rect(&self, _: &RenderPage, _: &TextPosition) -> DltResult<Rect> { unreachable!() }
    fn selection_rects(&self, _: &RenderPage, _: &TextRange) -> DltResult<Vec<Rect>> { unreachable!() }
}

fn ctx(assets: &Assets) -> EngineContext<'_> {
    EngineContext { assets, renderer: &NoRenderer }
}

fn open_bytes(bytes: &[u8], assets: &Assets) -> Artifact {
    let asset = assets.put(bytes, MIME).unwrap();
    WorkbookEngine.open(&OpenInput { kind: ArtifactKind::Xlsx, title: "t".into(), asset }, &ctx(assets)).unwrap()
}

fn open_blank(assets: &Assets) -> Artifact {
    open_bytes(&blank().unwrap(), assets)
}

fn change(artifact: &Artifact, assets: &Assets, ops: Vec<Operation>) -> DltResult<PreparedChange> {
    WorkbookEngine.prepare_change(artifact, &ops, &ctx(assets))
}

fn native_bytes(artifact: &Artifact, assets: &Assets) -> Vec<u8> {
    let asset = &artifact.native.as_ref().unwrap().asset;
    assets.read(asset).unwrap()
}

fn sheet(artifact: &Artifact) -> &Worksheet {
    match &artifact.body {
        ArtifactBody::Workbook(sheets) => &sheets[0],
        _ => panic!("not a workbook"),
    }
}

fn edit(edit: OfficeEdit) -> Operation {
    Operation::EditOfficeObject { object_id: "1".into(), edit }
}

fn set_text(node: &str, text: &str) -> Operation {
    Operation::SetText { node_id: node.into(), text: text.into() }
}

fn validation(kind: WorkbookValidationKind, style: WorkbookAlertStyle, text: &str) -> WorkbookValidation {
    WorkbookValidation {
        kind,
        ignore_blank: true,
        in_cell_dropdown: true,
        input: None,
        alert: Some(WorkbookValidationAlert { style, title: String::new(), text: text.into() }),
    }
}

fn set_dv(range: &str, rule: WorkbookValidation) -> Operation {
    edit(OfficeEdit::SetDataValidation { range: range.into(), rule })
}

fn refusal(result: DltResult<PreparedChange>) -> String {
    match result {
        Err(err) => err.message,
        Ok(_) => panic!("the entry was accepted"),
    }
}

#[test]
fn conditional_format_and_validation_survive_a_save_and_reopen() {
    let assets = Assets::default();
    let book = open_blank(&assets);
    let rule = WorkbookCfRule {
        priority: 0,
        stop_if_true: true,
        kind: WorkbookCfKind::CellIs { operator: "greaterThan".into(), formulas: vec!["10".into()] },
        format: Some(WorkbookDxf { fill: Some("#FFC7CE".into()), ..Default::default() }),
    };
    let next = change(&book, &assets, vec![edit(OfficeEdit::AddConditionalFormat { range: "A1:A5".into(), rule })]).unwrap().artifact;
    let next = change(
        &next,
        &assets,
        vec![set_dv("B1:B5", validation(WorkbookValidationKind::Whole { operator: "between".into(), formulas: vec!["1".into(), "10".into()] }, WorkbookAlertStyle::Stop, "1~10"))],
    )
    .unwrap()
    .artifact;
    let reopened = open_bytes(&native_bytes(&next, &assets), &assets);
    let saved = sheet(&reopened);
    assert_eq!(saved.conditional_formats.len(), 1);
    assert_eq!(saved.conditional_formats[0].ranges, vec!["A1:A5".to_owned()]);
    assert_eq!(saved.conditional_formats[0].rules[0].format.as_ref().unwrap().fill.as_deref(), Some("#FFC7CE"));
    assert_eq!(saved.data_validations.len(), 1);
    assert_eq!(saved.data_validations[0].ranges, vec!["B1:B5".to_owned()]);
}

#[test]
fn a_stop_alert_refuses_the_entry_and_a_warning_is_reported_and_applied() {
    let assets = Assets::default();
    let book = open_blank(&assets);
    let book = change(
        &book,
        &assets,
        vec![
            set_dv("B1:B5", validation(WorkbookValidationKind::Whole { operator: "between".into(), formulas: vec!["1".into(), "10".into()] }, WorkbookAlertStyle::Stop, "1~10만")),
            set_dv("C1:C5", validation(WorkbookValidationKind::Decimal { operator: "greaterThan".into(), formulas: vec!["0".into()] }, WorkbookAlertStyle::Warning, "0보다 커야 함")),
        ],
    )
    .unwrap()
    .artifact;
    let message = refusal(change(&book, &assets, vec![set_text("1!B1", "50")]));
    assert!(message.contains("data validation") && message.contains("1~10만"), "{message}");
    assert!(change(&book, &assets, vec![set_text("1!B1", "5")]).unwrap().diagnostics.is_empty());
    let warned = change(&book, &assets, vec![set_text("1!C1", "-3")]).unwrap();
    assert_eq!(warned.diagnostics.len(), 1);
    assert_eq!(warned.diagnostics[0].code, "DATA_VALIDATION");
    assert!(!warned.diagnostics[0].blocking);
}

#[test]
fn a_custom_formula_and_a_list_range_decide_the_entry() {
    let assets = Assets::default();
    let book = open_blank(&assets);
    let book = change(
        &book,
        &assets,
        vec![
            set_text("1!H1", "apple"),
            set_text("1!H2", "pear"),
            set_dv("D1:D5", validation(WorkbookValidationKind::Custom { formula: "=ISNUMBER(D1)".into() }, WorkbookAlertStyle::Stop, "숫자만")),
            set_dv(
                "E1:E5",
                validation(WorkbookValidationKind::List { source: WorkbookListSource::Range { range: "$H$1:$H$2".into() } }, WorkbookAlertStyle::Stop, "목록에서 선택"),
            ),
        ],
    )
    .unwrap()
    .artifact;
    assert!(refusal(change(&book, &assets, vec![set_text("1!D1", "abc")])).contains("data validation"));
    assert!(change(&book, &assets, vec![set_text("1!D1", "7")]).unwrap().diagnostics.is_empty());
    assert!(refusal(change(&book, &assets, vec![set_text("1!E1", "kiwi")])).contains("data validation"));
    assert!(change(&book, &assets, vec![set_text("1!E1", "PEAR")]).unwrap().diagnostics.is_empty());
}

#[test]
fn a_date_between_formula_operands_is_evaluated() {
    let assets = Assets::default();
    let book = open_blank(&assets);
    let rule = validation(
        WorkbookValidationKind::Date { operator: "between".into(), formulas: vec!["DATE(2026,1,1)".into(), "DATE(2026,12,31)".into()] },
        WorkbookAlertStyle::Stop,
        "2026년 날짜만",
    );
    let book = change(&book, &assets, vec![set_dv("F1:F5", rule)]).unwrap().artifact;
    assert!(change(&book, &assets, vec![set_text("1!F1", "2026-06-01")]).unwrap().diagnostics.is_empty());
    assert!(refusal(change(&book, &assets, vec![set_text("1!F1", "2025-12-31")])).contains("data validation"));
}

#[test]
fn a_rule_without_an_alert_accepts_any_entry() {
    let assets = Assets::default();
    let book = open_blank(&assets);
    let mut rule = validation(WorkbookValidationKind::Whole { operator: "between".into(), formulas: vec!["1".into(), "10".into()] }, WorkbookAlertStyle::Stop, "");
    rule.alert = None;
    let book = change(&book, &assets, vec![set_dv("G1:G5", rule)]).unwrap().artifact;
    assert!(change(&book, &assets, vec![set_text("1!G1", "999")]).unwrap().diagnostics.is_empty());
}

#[test]
fn a_warning_or_information_alert_keeps_a_grid_entry_until_it_is_confirmed() {
    let assets = Assets::default();
    let book = open_blank(&assets);
    let warning = WorkbookValidation {
        kind: WorkbookValidationKind::Decimal { operator: "greaterThan".into(), formulas: vec!["0".into()] },
        ignore_blank: true,
        in_cell_dropdown: true,
        input: None,
        alert: Some(WorkbookValidationAlert { style: WorkbookAlertStyle::Warning, title: "경고 제목".into(), text: "0보다 커야 함".into() }),
    };
    let book = change(
        &book,
        &assets,
        vec![
            set_dv("B1:B5", validation(WorkbookValidationKind::Whole { operator: "between".into(), formulas: vec!["1".into(), "10".into()] }, WorkbookAlertStyle::Stop, "1~10만")),
            set_dv("C1:C5", warning),
            set_dv("D1:D5", validation(WorkbookValidationKind::Whole { operator: "greaterThan".into(), formulas: vec!["0".into()] }, WorkbookAlertStyle::Information, "")),
        ],
    )
    .unwrap()
    .artifact;
    let typed = |cell: &str, text: &str, confirmed: bool| edit(OfficeEdit::SetCellText { cell: cell.into(), text: text.into(), confirmed });
    // A warning asks first: the refusal names its style, title and text and says that the user must answer.
    let err = change(&book, &assets, vec![typed("C1", "-3", false)]).err().expect("refused until confirmed");
    let found = &err.diagnostics[0];
    assert_eq!((found.code.as_str(), found.blocking), ("DATA_VALIDATION", true));
    assert_eq!(found.params["style"], json!("warning"));
    assert_eq!(found.params["title"], json!("경고 제목"));
    assert_eq!(found.params["needs_confirmation"], json!(true));
    assert!(err.message.contains("0보다 커야 함"), "{}", err.message);
    // Confirmed, the entry is kept.
    let kept = change(&book, &assets, vec![typed("C1", "-3", true)]).unwrap();
    assert!(kept.diagnostics.is_empty());
    assert_eq!(sheet(&kept.artifact).cells.get("C1").map(|c| c.input.as_str()), Some("-3"));
    // Information asks too, and without a title of its own it has none.
    let err = change(&book, &assets, vec![typed("D1", "0", false)]).err().expect("refused until confirmed");
    assert_eq!((err.diagnostics[0].params["style"].clone(), err.diagnostics[0].params["needs_confirmation"].clone()), (json!("information"), json!(true)));
    assert_eq!(err.diagnostics[0].params["title"], json!(""));
    // A Stop alert is never overridden by confirmation.
    let err = change(&book, &assets, vec![typed("B1", "50", true)]).err().expect("a stop alert refuses");
    assert_eq!((err.diagnostics[0].params["style"].clone(), err.diagnostics[0].params["needs_confirmation"].clone()), (json!("stop"), json!(false)));
    // The SetText path keeps its behaviour: a warning is reported as a diagnostic and the entry is written.
    assert_eq!(change(&book, &assets, vec![set_text("1!C2", "-4")]).unwrap().diagnostics.len(), 1);
}

/// Relative references of a rule are read from each cell's own offset: B2 compares with H2 (3), not H1 (10).
#[test]
fn a_relative_rule_reads_each_cell_at_its_own_offset() {
    let assets = Assets::default();
    let book = open_blank(&assets);
    let whole = WorkbookValidationKind::Whole { operator: "lessThanOrEqual".into(), formulas: vec!["H1".into()] };
    let custom = WorkbookValidationKind::Custom { formula: "=D1<5".into() };
    let book = change(
        &book,
        &assets,
        vec![set_text("1!H1", "10"), set_text("1!H2", "3"), set_dv("B1:B2", validation(whole, WorkbookAlertStyle::Stop, "")), set_dv("D1:D2", validation(custom, WorkbookAlertStyle::Stop, ""))],
    )
    .unwrap()
    .artifact;
    assert!(refusal(change(&book, &assets, vec![set_text("1!B2", "8")])).contains("data validation"));
    assert!(change(&book, &assets, vec![set_text("1!B2", "2")]).unwrap().diagnostics.is_empty());
    assert!(change(&book, &assets, vec![set_text("1!B1", "8")]).unwrap().diagnostics.is_empty());
    assert!(refusal(change(&book, &assets, vec![set_text("1!D2", "9")])).contains("data validation"));
    assert!(change(&book, &assets, vec![set_text("1!D2", "2")]).unwrap().diagnostics.is_empty());
}

/// An absolute reference and a COUNTIF over the rule's own range read the entry being typed, not the cell's old value.
#[test]
fn a_rule_checks_the_typed_value_in_the_cell_it_protects() {
    let assets = Assets::default();
    let book = open_blank(&assets);
    let absolute = WorkbookValidationKind::Custom { formula: "=$C$1<5".into() };
    let countif = WorkbookValidationKind::Custom { formula: "=COUNTIF($E$1:$E$3,E1)=1".into() };
    let book = change(
        &book,
        &assets,
        vec![
            set_text("1!C1", "1"),
            set_text("1!E1", "1"),
            set_text("1!E2", "2"),
            set_dv("C1:C3", validation(absolute, WorkbookAlertStyle::Stop, "")),
            set_dv("E1:E3", validation(countif, WorkbookAlertStyle::Stop, "")),
        ],
    )
    .unwrap()
    .artifact;
    assert!(refusal(change(&book, &assets, vec![set_text("1!C1", "9")])).contains("data validation"));
    assert!(change(&book, &assets, vec![set_text("1!C1", "4")]).unwrap().diagnostics.is_empty());
    assert!(refusal(change(&book, &assets, vec![set_text("1!E3", "1")])).contains("data validation"));
    assert!(change(&book, &assets, vec![set_text("1!E3", "3")]).unwrap().diagnostics.is_empty());
}

/// A date that the calendar does not have (2024-02-30) is refused by a date range that contains its neighbours.
#[test]
fn a_date_that_the_calendar_does_not_have_is_refused() {
    let assets = Assets::default();
    let book = open_blank(&assets);
    let rule = validation(
        WorkbookValidationKind::Date { operator: "between".into(), formulas: vec!["DATE(2024,2,29)".into(), "DATE(2024,3,1)".into()] },
        WorkbookAlertStyle::Stop,
        "",
    );
    let book = change(&book, &assets, vec![set_dv("J1:J3", rule)]).unwrap().artifact;
    assert!(refusal(change(&book, &assets, vec![set_text("1!J1", "2024-02-30")])).contains("data validation"));
    assert!(change(&book, &assets, vec![set_text("1!J1", "2024-02-29")]).unwrap().diagnostics.is_empty());
}

#[test]
fn text_length_counts_utf16_code_units() {
    let assets = Assets::default();
    let book = open_blank(&assets);
    let rule = validation(WorkbookValidationKind::TextLength { operator: "lessThanOrEqual".into(), formulas: vec!["3".into()] }, WorkbookAlertStyle::Stop, "length");
    let book = change(&book, &assets, vec![set_dv("A1", rule)]).unwrap().artifact;
    assert!(change(&book, &assets, vec![set_text("1!A1", "A😃")]).is_ok());
    assert!(change(&book, &assets, vec![set_text("1!A1", "A😃B")]).is_err());
}
