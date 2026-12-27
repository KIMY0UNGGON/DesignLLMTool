//! The labels of the 수식 tab dialogs against labels_truth.json (next to this file): the Excel 16 (Korean) texts, read through
//! UI Automation and MSAA; the smart tag (error button) menus were read from screenshots, as their MSAA children have no names.
//! The texts are compared without the mnemonic letters (계산(E) is 계산).

pub use super::{defined_names::labels as names, error_check, evaluate, functions};
use designllm_desktop_ui::i18n::{set_language, tr, Language};
pub use serde_json::Value;

const TRUTH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src/labels_truth.json");

pub fn truth() -> Value {
    let text = std::fs::read_to_string(TRUTH).unwrap_or_else(|error| panic!("{TRUTH}: {error}"));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{TRUTH}: {error}"))
}

/// The verified entries of one dialog key.
fn entries<'a>(truth: &'a Value, dialog: &str) -> Vec<&'a Value> {
    truth["verified"].as_array().expect("verified list").iter().filter(|entry| entry["dialog"].as_str() == Some(dialog)).collect()
}

/// The Excel texts of one dialog key, in file order.
fn excel_texts(truth: &Value, dialog: &str) -> Vec<String> {
    entries(truth, dialog).iter().map(|entry| entry["text"].as_str().expect("text").to_owned()).collect()
}

fn push(shown: &mut Vec<(&'static str, String)>, dialog: &'static str, labels: &[&str]) {
    shown.extend(labels.iter().map(|label| (dialog, (*label).to_owned())));
}

/// Every label the 수식 tab dialogs draw (Korean keys), with the dialog key of labels_truth.json it belongs to.
fn shown_labels() -> Vec<(&'static str, String)> {
    let mut shown = Vec::new();
    push(&mut shown, "evaluate", &[evaluate::TITLE, evaluate::step_button_label(), evaluate::ENTER_LABEL, evaluate::EXIT_LABEL, evaluate::RESTART_LABEL, evaluate::CLOSE_LABEL]);
    push(&mut shown, "options_formulas", &[error_check::TITLE, error_check::GROUP_LABEL, error_check::BACKGROUND_LABEL]);
    push(&mut shown, "options_formulas", &[error_check::INDICATOR_LABEL, error_check::RESET_LABEL, error_check::RULES_HEADING]);
    push(&mut shown, "options_formulas", &error_check::DISPLAY_ORDER.map(|index| error_check::RULES[index].0));
    push(&mut shown, "options_formulas", &[error_check::OK_LABEL, error_check::CANCEL_LABEL]);
    push(&mut shown, "indicator_colour", &[error_check::AUTOMATIC_LABEL]);
    push(&mut shown, "smart_tag", error_check::SMART_TAG_LABELS);
    push(&mut shown, "insert_function", &[functions::DIALOG_TITLE, functions::SEARCH_LABEL, functions::CATEGORY_LABEL, functions::FUNCTION_LABEL, functions::OK_LABEL, functions::CANCEL_LABEL]);
    push(&mut shown, "insert_function", &functions::DIALOG_CATEGORY_LABELS);
    let submenu: Vec<&str> = functions::CATEGORIES[functions::LIBRARY_CATEGORY_COUNT..].iter().map(|(label, _)| *label).collect();
    push(&mut shown, "function_submenu", &submenu);
    push(&mut shown, "name_manager", &[names::MANAGER_TITLE, names::NEW_BUTTON, names::EDIT_BUTTON, names::DELETE_BUTTON, names::CLOSE_BUTTON]);
    push(&mut shown, "name_manager", &names::HEADERS);
    push(&mut shown, "name_new", &[names::NEW_NAME_TITLE, names::NAME_LABEL, names::SCOPE_LABEL, names::WORKBOOK_SCOPE, names::COMMENT_LABEL, names::REFERS_TO_LABEL, names::OK_LABEL, names::CANCEL_LABEL]);
    push(&mut shown, "name_edit", &[names::EDIT_NAME_TITLE, names::NAME_LABEL, names::SCOPE_LABEL, names::WORKBOOK_SCOPE, names::COMMENT_LABEL, names::REFERS_TO_LABEL, names::OK_LABEL, names::CANCEL_LABEL]);
    push(&mut shown, "name_from_selection", &[names::FROM_SELECTION_TITLE, names::OK_LABEL, names::CANCEL_LABEL]);
    push(&mut shown, "name_from_selection", &names::FROM_SELECTION_FLAGS);
    shown
}

fn is_hangul(c: char) -> bool {
    ('\u{AC00}'..='\u{D7A3}').contains(&c)
}

#[test]
fn shown_labels_are_the_excel_texts() {
    set_language(Language::Korean);
    let truth = truth();
    for (dialog, label) in shown_labels() {
        let texts = excel_texts(&truth, dialog);
        assert!(texts.contains(&label), "{dialog}: the dialog shows {label:?}, Excel shows {texts:?}");
    }
}

#[test]
fn rules_are_listed_in_excel_order() {
    let truth = truth();
    let mut rules: Vec<(u64, String)> = entries(&truth, "options_formulas")
        .into_iter()
        .filter_map(|entry| Some((entry["order"].as_u64()?, entry["text"].as_str()?.to_owned())))
        .collect();
    rules.sort();
    let excel: Vec<String> = rules.into_iter().map(|(_, text)| text).collect();
    let shown: Vec<String> = error_check::DISPLAY_ORDER.iter().map(|&index| error_check::RULES[index].0.to_owned()).collect();
    assert_eq!(excel.len(), 9);
    assert_eq!(shown, excel);
}

#[test]
fn every_shown_label_has_an_english_text() {
    set_language(Language::English);
    for (dialog, label) in shown_labels() {
        let english = tr(&label).into_owned();
        assert!(!english.chars().any(is_hangul), "{dialog}: {label:?} has no English text (shows {english:?})");
    }
    assert_eq!(evaluate::step_button_label(), "Evaluate");
    set_language(Language::Korean);
}

/// The smart tag menu of each rule, as this build lists it, against the Excel texts of labels_truth.json (dialog smart_tag). Each
/// case: the rule, the error the cell shows (rule 0), the neighbour the formula copies from (rule 3), and the menu lines. The menus
/// leave out Excel's items the engine cannot carry out (`OMITTED`).
#[test]
fn smart_tag_menus_list_the_excel_items_of_each_rule() {
    set_language(Language::Korean);
    let truth = truth();
    let excel = excel_texts(&truth, "smart_tag");
    let formula_error = |header: &'static str| vec![header, "계산 단계 표시...", "오류 무시", "수식 입력줄에서 편집", "오류 검사 옵션..."];
    type ErrorCase<'a> = (&'a str, usize, &'a str, Option<error_check::CopyFrom>, Vec<&'a str>);
    let cases: Vec<ErrorCase<'_>> = vec![
        ("R1_DIV", 0, "#DIV/0!", None, formula_error("0으로 나누기 오류")),
        ("R1_VALUE", 0, "#VALUE!", None, formula_error("값 오류")),
        ("E_REF", 0, "#REF!", None, formula_error("잘못된 셀 참조 오류")),
        ("E_NAME", 0, "#NAME?", None, formula_error("잘못된 이름 오류")),
        ("E_NUM", 0, "#NUM!", None, formula_error("숫자 오류")),
        ("E_NULL", 0, "#NULL!", None, formula_error("Null 오류")),
        ("R2_YEAR", 1, "", None, vec!["텍스트 날짜를 2자리 연도로 표시", "오류 무시", "수식 입력줄에서 편집", "오류 검사 옵션..."]),
        ("R3_TEXT_NUMBER", 2, "", None, vec!["텍스트 형식으로 저장된 숫자", "숫자로 변환", "오류 무시", "수식 입력줄에서 편집", "오류 검사 옵션..."]),
        ("R4_INCONSISTENT", 3, "", Some(error_check::CopyFrom::Above), vec!["일치하지 않는 수식", "위쪽에서 수식 복사", "오류 무시", "수식 입력줄에서 편집", "오류 검사 옵션..."]),
        ("R4_LEFT2", 3, "", Some(error_check::CopyFrom::Left), vec!["일치하지 않는 수식", "왼쪽에서 수식 복사", "오류 무시", "수식 입력줄에서 편집", "오류 검사 옵션..."]),
        ("R5_OMITTED", 4, "", None, vec!["수식에서 인접한 셀 생략", "오류 무시", "수식 입력줄에서 편집", "오류 검사 옵션..."]),
        ("R6_UNLOCKED", 5, "", None, vec!["보호되지 않는 수식", "오류 무시", "수식 입력줄에서 편집", "오류 검사 옵션..."]),
        ("R7_EMPTY_REF", 6, "", None, vec!["수식에서 빈 셀 참조", "오류 무시", "수식 입력줄에서 편집", "오류 검사 옵션..."]),
        ("R9_TABLE_DV", 7, "", None, vec!["데이터 유효성 오류", "오류 무시", "수식 입력줄에서 편집", "오류 검사 옵션..."]),
        ("R2_CALC_COLUMN", 8, "", None, vec!["다른 계산된 열 수식", "오류 무시", "수식 입력줄에서 편집", "오류 검사 옵션..."]),
    ];
    for (case, rule, display, copy, expected) in cases {
        let shown: Vec<String> = error_check::menu_entries(rule, display, copy)
            .into_iter()
            .filter_map(|entry| match entry {
                error_check::Entry::Header(text) => Some(text.to_owned()),
                error_check::Entry::Item(action) => Some(error_check::action_label(action).to_owned()),
                error_check::Entry::Separator => None,
            })
            .collect();
        assert_eq!(shown, expected, "{case}");
        for label in &shown {
            assert!(excel.contains(label), "{case}: {label:?} is not an Excel text of the smart tag menus");
        }
    }
    const OMITTED: [&str; 8] = ["이 오류에 대한 도움말", "XX을(를) 19XX(으)로 변환", "XX을(를) 20XX(으)로 변환", "수식 업데이트하여 셀 포함", "셀 잠금", "빈 셀 추적", "형식 정보 표시", "계산된 열 수식으로 복원"];
    for label in OMITTED {
        assert!(excel.iter().any(|text| text == label), "{label:?} is an Excel item of the smart tag menus");
        assert!(!error_check::SMART_TAG_LABELS.contains(&label), "{label:?} is left out of the menus");
    }
    set_language(Language::Korean);
}
