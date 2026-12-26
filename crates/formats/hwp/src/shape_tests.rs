//! Character and paragraph shapes as Hangul 2020 writes them (`docs/office/hangul-shape-model.md`).

#[path = "../../../../tests/hangul-oracle/shape_replay.rs"]
mod replay;

use designllm_contracts::ArtifactKind;

fn hangul() -> replay::Replay<'static> {
    replay::Replay { engine: Box::leak(Box::new(crate::HwpEngine::default())), kind: ArtifactKind::Hwp, mime: crate::MIME_HWP, extension: "hwp", base: include_bytes!("../../../../tests/hangul-oracle/shape/base.hwp"), lists: true }
}

#[test]
fn underline_strikethrough_and_scripts_are_saved_as_hangul_saves_them() {
    hangul().same_as_hangul("char/");
}

#[test]
fn a_paragraph_style_changes_what_hangul_changes() {
    hangul().same_as_hangul("style/");
}

#[test]
fn new_paragraphs_take_their_style() {
    hangul().new_paragraphs_take_their_style();
}

#[test]
fn numbers_bullets_and_levels_are_hanguls() {
    hangul().same_as_hangul("list/");
}

#[test]
fn lists_of_the_contract() {
    hangul().lists_of_the_contract();
}

#[test]
fn new_text_has_the_shape_hangul_gives_it() {
    hangul().same_as_hangul("type/");
    hangul().same_as_hangul("find/");
    hangul().an_emptied_paragraph_keeps_its_last_shape();
}

#[test]
fn hangul_files_with_lists_open_with_their_numbers() {
    let level = include_bytes!("../../../../tests/hangul-oracle/shape/list_level.hwp");
    hangul().opens_hangul_file("list/level", level);
    hangul().opens_hangul_file("list/number-to-bullet", include_bytes!("../../../../tests/hangul-oracle/shape/list_number-to-bullet.hwp"));
    hangul().a_session_without_lists_saves(level);
}

#[test]
fn a_hangul_file_with_decorated_text_opens_with_its_shapes() {
    hangul().opens_hangul_file("char/all", include_bytes!("../../../../tests/hangul-oracle/shape/char_all.hwp"));
}
