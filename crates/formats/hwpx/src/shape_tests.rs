//! Character and paragraph shapes as Hangul 2020 writes them (`docs/office/hangul-shape-model.md`).

#[path = "../../../../tests/hangul-oracle/shape_replay.rs"]
mod replay;

use designllm_contracts::ArtifactKind;

fn hangul() -> replay::Replay<'static> {
    replay::Replay { engine: &crate::HwpxEngine, kind: ArtifactKind::Hwpx, mime: crate::package::MIMETYPE, extension: "hwpx", base: include_bytes!("../../../../tests/hangul-oracle/shape/base.hwpx"), lists: true }
}

#[test]
fn underline_strikethrough_and_scripts_are_saved_as_hangul_saves_them() {
    hangul().same_as_hangul("char/");
}

#[test]
fn a_paragraph_style_changes_what_hangul_changes() {
    hangul().same_as_hangul("style/");
}

/// A style can name a paragraph shape that the file does not have (record 486). Applying it is refused by name.
#[test]
fn a_style_without_a_paragraph_shape_is_refused() {
    hangul().a_style_without_a_shape_is_refused(|file| {
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(file)).unwrap();
        let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).unwrap();
            let (name, method) = (entry.name().unwrap().to_string(), entry.compression());
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut entry, &mut bytes).unwrap();
            if name.ends_with("header.xml") {
                let xml = String::from_utf8(bytes).unwrap();
                let at = xml.find("name=\"강조 문단\"").unwrap();
                let from = at + xml[at..].find("paraPrIDRef=\"").unwrap() + 13;
                let to = from + xml[from..].find('"').unwrap();
                bytes = format!("{}9999{}", &xml[..from], &xml[to..]).into_bytes();
            }
            out.start_file(name, zip::write::SimpleFileOptions::default().compression_method(method)).unwrap();
            std::io::Write::write_all(&mut out, &bytes).unwrap();
        }
        out.finish().unwrap().into_inner()
    });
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
fn new_text_has_the_shape_hangul_gives_it() {
    hangul().same_as_hangul("type/");
    hangul().same_as_hangul("find/");
    hangul().an_emptied_paragraph_keeps_its_last_shape();
}

#[test]
fn lists_of_the_contract() {
    hangul().lists_of_the_contract();
}

#[test]
fn hangul_files_with_lists_open_with_their_numbers() {
    let level = include_bytes!("../../../../tests/hangul-oracle/shape/list_level.hwpx");
    hangul().opens_hangul_file("list/level", level);
    hangul().opens_hangul_file("list/number-to-bullet", include_bytes!("../../../../tests/hangul-oracle/shape/list_number-to-bullet.hwpx"));
    hangul().a_session_without_lists_saves(level);
}

#[test]
fn a_hangul_file_with_decorated_text_opens_with_its_shapes() {
    hangul().opens_hangul_file("char/all", include_bytes!("../../../../tests/hangul-oracle/shape/char_all.hwpx"));
}
