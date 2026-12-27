//! Edit mode of the web board (X6). The page's runtime (`designllm_web_preview` `edit_runtime.js`) reports the element the
//! user picks and what the user does with it; the host forwards each report as one `edit\t<json>` line. This module turns a
//! report into one change set through `kind_change`, so every edit is one undo step, one revision and one activity entry.
//!
//! A page report is taken only when it is about the frame the board shows now: the open revision is loaded, no load is in
//! flight, and the report names the frame the last `loaded` line acknowledged. An element's offset is an offset of that
//! frame's source, so a report about an older frame is never sent as a change.

#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use base64::Engine as _;
use designllm_contracts::Operation;
use designllm_web_preview::{mode_frame, restore_frame};
use eframe::egui::{vec2, Align2, Color32, ComboBox, Context, Id, Pos2, Rect, Response, RichText, Sense, Ui, UiBuilder};
use serde::Deserialize;
use serde_json::{json, Value};

use super::super::properties::{row_with, section_head};
use super::super::DesktopApp;
use crate::{dialogs, theme, widgets};

/// The largest image the image replacement takes. Its data URL goes into the HTML file.
const MAX_REPLACEMENT_IMAGE_BYTES: u64 = 2 * 1024 * 1024;

/// The style properties of the panel, in the order they are shown.
const STYLE_FIELDS: [(&str, &str); 15] = [
    ("font-family", "글꼴"),
    ("font-size", "글자 크기"),
    ("font-weight", "글자 굵기"),
    ("color", "글자 색"),
    ("background-color", "배경 색"),
    ("width", "너비"),
    ("height", "높이"),
    ("margin", "바깥 여백"),
    ("padding", "안쪽 여백"),
    ("text-align", "정렬"),
    ("display", "표시"),
    ("flex-direction", "흐름 방향"),
    ("justify-content", "가로 배치"),
    ("align-items", "세로 배치"),
    ("gap", "간격"),
];

/// The values the combo boxes of the panel offer.
const DISPLAY_CHOICES: [&str; 6] = ["block", "inline", "inline-block", "flex", "grid", "none"];
const ALIGN_CHOICES: [&str; 4] = ["left", "center", "right", "justify"];

/// The attribute labels of the panel (the style labels are the second part of `STYLE_FIELDS`).
const ATTRIBUTE_LABELS: [&str; 8] = ["태그", "텍스트", "id", "class", "href", "src", "alt", "title"];

/// The label column of the panel: as wide as its widest label, plus the 8 px gap `row_with` leaves after a label. Every label
/// is measured, shown or not, so the column is the same for every selected element.
fn web_label_column(ui: &Ui) -> f32 {
    let font = theme::display_font(false, 12.0);
    let labels = ATTRIBUTE_LABELS.into_iter().chain(STYLE_FIELDS.iter().map(|(_, label)| *label));
    labels
        .map(|label| ui.painter().layout_no_wrap(crate::i18n::tr(label).into_owned(), font.clone(), Color32::BLACK).size().x)
        .fold(0.0_f32, f32::max)
        + 8.0
}

/// The left inset of a `widgets::labeled_button` label, in points. A button whose box starts this far left of the label column
/// puts its label where the labels of the panel start.
const BUTTON_LABEL_INSET: f32 = 10.0;

/// `add` laid out in a row that starts `BUTTON_LABEL_INSET` left of the content edge, so the label inside each button lines up
/// with the labels above. The row is laid out in a child `Ui`, and `ui` reserves only the content-width rect: a scope that
/// reported the shifted rect would grow the panel's measured width by the inset on every frame.
fn button_row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let cursor = ui.cursor();
    let right = ui.max_rect().right();
    let paint = Rect::from_min_max(Pos2::new(cursor.left() - BUTTON_LABEL_INSET, cursor.top()), Pos2::new(right, cursor.bottom()));
    let mut row = ui.new_child(UiBuilder::new().max_rect(paint));
    let inner = add(&mut row);
    let height = row.min_rect().height();
    ui.allocate_exact_size(vec2(right - cursor.left(), height), Sense::hover());
    inner
}

/// Frames on which an ASCII field tries to close the IME after it gains the keyboard focus, one try per frame. The window's input
/// context is attached only once the window accepts text, which can come a few frames after the gain: a try that finds no context
/// does nothing, so the tries go on until one closes the IME (about a second at 60 frames a second).
const IME_CLOSE_FRAMES: u8 = 60;

/// The IME rule of one field on one frame, as `(try to close the IME now, tries still to come after this frame)`. `gained` is the
/// focus gain of this frame (egui's `gained_focus`), `focused` the focus now and `pending` the tries left from the previous frames.
/// The gain arms the tries on its own: a mouse click moves the focus within the frame, so `focused` may still read false on the
/// gain frame. A field that takes ASCII tries on the frames after its gain while it keeps the focus; the gain frame itself does
/// not try. The caller ends the tries when one closes the IME. The user may switch the IME back to Hangul while the field keeps
/// the focus: nothing closes it again once a try has succeeded, until the focus is gained anew.
fn ime_close_rule(takes_ascii: bool, gained: bool, focused: bool, pending: u8) -> (bool, u8) {
    if !takes_ascii {
        return (false, 0);
    }
    if gained {
        return (false, IME_CLOSE_FRAMES);
    }
    if !focused {
        return (false, 0);
    }
    (pending > 0, pending.saturating_sub(1))
}

/// Closes the IME of the active window, so the keys that follow are typed as ASCII. The close is made on the window's own input
/// context. It reports true when the IME is closed afterwards, and false when the window has no context yet or the IME is still
/// open; the caller tries again on a later frame.
/// Closes the IME of the active window, so the keys that follow are typed as ASCII. The close is made on the window's own input
/// context. It reports true when the IME is closed afterwards, and false when the window has no context yet or the IME is still
/// open; the caller tries again on a later frame.
#[cfg(windows)]
fn close_ime() -> bool {
    use windows::Win32::UI::{
        Input::{
            Ime::{ImmGetContext, ImmGetOpenStatus, ImmReleaseContext, ImmSetOpenStatus},
            KeyboardAndMouse::GetActiveWindow,
        },
    };
    // SAFETY: GetActiveWindow reads the calling thread's active window (the UI thread, which owns it). The context is taken from
    // that window and released to it before the function returns.
    unsafe {
        let window = GetActiveWindow();
        if window.0.is_null() {
            return false;
        }
        let context = ImmGetContext(window);
        if context.0.is_null() {
            return false;
        }
        let _ = ImmSetOpenStatus(context, false);
        let closed = !ImmGetOpenStatus(context).as_bool();
        let _ = ImmReleaseContext(window, context);
        closed
    }
}

/// Keeps the Windows IME in English while an ASCII field is typed in: the conversion mode is shared by the text fields of the
/// window, so the Hangul left by a Korean field would turn the ASCII typed in the next field into jamo. The tries still to come
/// are kept in the egui memory under the field's key.
#[cfg(windows)]
fn keep_ascii_input(ctx: &Context, key: &str, response: &Response, takes_ascii: bool) {
    let pending_id = Id::new(("web-ime-pending", key));
    let pending = ctx.data(|data| data.get_temp::<u8>(pending_id)).unwrap_or(0);
    let (try_close, mut next) = ime_close_rule(takes_ascii, response.gained_focus(), response.has_focus(), pending);
    if try_close && close_ime() {
        next = 0;
    }
    ctx.data_mut(|data| data.insert_temp(pending_id, next));
    if next > 0 {
        // The next try must come on a later frame: egui does not repaint without a reason.
        ctx.request_repaint();
    }
}

#[cfg(not(windows))]
fn keep_ascii_input(_ctx: &Context, _key: &str, _response: &Response, _takes_ascii: bool) {}

/// Where a style value goes: the element's inline style, or the one stylesheet rule that supplies the look.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(super) enum StyleTarget {
    Inline,
    Rule { path: String, selector: String },
}

/// The element the user picked. `src` is `<file>:<byte offset>` of its start tag; `dom` is its path in the page
/// (`tag:index` segments from `html:0`, the index among the element's siblings).
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub(super) struct WebSelection {
    rev: String,
    src: String,
    dom: String,
    tag: String,
    #[serde(default)]
    id: String,
    #[serde(default, rename = "cls")]
    class: String,
    editable: bool,
    #[serde(default)]
    reason: String,
    #[serde(default, rename = "textEditable")]
    text_editable: bool,
    #[serde(default)]
    text: String,
    #[serde(default)]
    attrs: BTreeMap<String, String>,
    #[serde(default)]
    computed: BTreeMap<String, String>,
    #[serde(default)]
    targets: BTreeMap<String, StyleTarget>,
    #[serde(default, rename = "canRemove")]
    can_remove: bool,
    #[serde(default, rename = "canMoveUp")]
    can_move_up: bool,
    #[serde(default, rename = "canMoveDown")]
    can_move_down: bool,
}

/// One report of the page. `Edit` is an action the user asked for on the selected element.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(super) enum PageMessage {
    Select(WebSelection),
    Deselect { rev: String },
    Gone { rev: String },
    Refused { rev: String, reason: String },
    Edit {
        rev: String,
        op: String,
        src: String,
        #[serde(default)]
        value: String,
    },
    Command { name: String },
}

/// Splits a source reference `<file>:<offset>`. The offset is digits only; the file name keeps any `:` before it.
pub(super) fn split_src(src: &str) -> Option<(&str, &str)> {
    let (file, offset) = src.rsplit_once(':')?;
    (!file.is_empty() && !offset.is_empty() && offset.bytes().all(|b| b.is_ascii_digit())).then_some((file, offset))
}

/// The file and mapping (`@<offset>`) of a selected element.
fn selection_target(selection: &WebSelection) -> Option<(String, String)> {
    let (path, offset) = split_src(&selection.src)?;
    Some((path.to_owned(), format!("@{offset}")))
}

/// A DOM path split into its parent path, the element's tag and its index among its siblings.
fn split_dom(dom: &str) -> Option<(&str, &str, u64)> {
    let (head, last) = dom.rsplit_once('/').unwrap_or(("", dom));
    let (tag, index) = last.rsplit_once(':')?;
    Some((head, tag, index.parse().ok()?))
}

fn join_dom(head: &str, tag: &str, index: u64) -> String {
    if head.is_empty() {
        format!("{tag}:{index}")
    } else {
        format!("{head}/{tag}:{index}")
    }
}

/// The DOM path of an element after it moves `delta` places among its siblings.
pub(super) fn shift_dom(dom: &str, delta: i64) -> Option<String> {
    let (head, tag, index) = split_dom(dom)?;
    Some(join_dom(head, tag, index.checked_add_signed(delta)?))
}

/// The DOM path of an element after its tag is renamed to `tag`.
pub(super) fn with_last_tag(dom: &str, tag: &str) -> Option<String> {
    let (head, _, index) = split_dom(dom)?;
    Some(join_dom(head, tag, index))
}

/// The restore frame of a selection: the element is found again by its path, tag and id after the next load.
fn restore_json(selection: &WebSelection) -> String {
    json!({ "dom": selection.dom, "tag": selection.tag, "id": selection.id }).to_string()
}

/// The MIME type of a replacement image, from its file name. Only the raster types the engine accepts in a `data:` URL.
fn image_mime(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

/// The `data:` URL of a picked image, or the reason it cannot be used.
fn image_data_url(path: &Path) -> Result<String, String> {
    let mime = image_mime(path).ok_or("PNG, JPEG, GIF, WebP 이미지만 쓸 수 있습니다")?;
    let size = std::fs::metadata(path).map_err(|error| error.to_string())?.len();
    if size > MAX_REPLACEMENT_IMAGE_BYTES {
        return Err("이미지가 2 MiB보다 큽니다".into());
    }
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    Ok(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

/// The reason the page gives for an element it does not edit.
fn refusal_text(reason: &str) -> &'static str {
    match reason {
        "script" => "스크립트가 만든 요소는 원본이 없어 편집할 수 없습니다",
        _ => "원본 요소의 복제본은 편집할 수 없습니다",
    }
}

/// The draft of a field that is not being edited follows the current value, so a value the page reports later and an undo show at
/// once, and a refused style value is not kept. A focused field keeps the text being typed: no refresh overwrites it.
fn follow_current(draft: &mut String, current: &str, focused: bool) {
    if !focused && draft.as_str() != current {
        draft.clear();
        draft.push_str(current);
    }
}

impl DesktopApp {
    /// Whether a page report is about the frame the board shows now.
    fn web_frame_current(&self, rev: &str) -> bool {
        self.web_edit_frame_current() && self.web_preview_state.shown.as_deref() == Some(rev)
    }

    /// Whether the open revision is the one the page shows, with no load in flight.
    pub(super) fn web_edit_frame_current(&self) -> bool {
        let state = &self.web_preview_state;
        state.loading.is_none() && self.active.as_ref().is_some_and(|active| active.revision == state.loaded_revision)
    }

    /// One page report (the JSON after `edit\t`). Ignored unless edit mode is currently active so untrusted page scripts
    /// can never mutate source files or trigger undo/redo while viewing a preview.
    pub(super) fn web_page_message(&mut self, json: &str) {
        if self.web_preview_state.source_view == super::SourceView::Source || self.web_preview_state.failure.is_some() || !self.web_preview_state.edit_mode {
            return;
        }
        let Ok(message) = serde_json::from_str::<PageMessage>(json) else { return };
        match message {
            PageMessage::Command { name } => match name.as_str() {
                "undo" => self.invoke_ui("edit.undo", json!({})),
                "redo" => self.invoke_ui("edit.redo", json!({})),
                _ => {}
            },
            PageMessage::Select(selection) => {
                if !self.web_frame_current(&selection.rev) {
                    return;
                }
                let state = &mut self.web_preview_state;
                if state.selection.as_ref().is_none_or(|old| old.src != selection.src || old.dom != selection.dom) {
                    state.drafts.clear();
                }
                state.selection = Some(selection);
                state.edit_notice = None;
            }
            PageMessage::Deselect { rev } => {
                if self.web_frame_current(&rev) {
                    self.web_preview_state.selection = None;
                }
            }
            PageMessage::Gone { rev } => {
                if self.web_frame_current(&rev) {
                    self.web_preview_state.selection = None;
                    self.web_preview_state.edit_notice = Some("선택한 요소를 찾지 못했습니다".into());
                }
            }
            PageMessage::Refused { rev, reason } => {
                if self.web_frame_current(&rev) {
                    self.web_preview_state.edit_notice = Some(refusal_text(&reason).into());
                }
            }
            PageMessage::Edit { rev, op, src, value } => {
                if !self.web_frame_current(&rev) {
                    self.web_preview_state.edit_notice = Some("화면이 바뀌었습니다. 요소를 다시 고르세요".into());
                    return;
                }
                let result = self.web_page_edit(&src, &op, &value);
                self.web_preview_state.edit_notice = result.err();
            }
        }
    }

    /// The change for one action on the page: `text` with a value, or `remove`, `duplicate`, `move-up`, `move-down`.
    fn web_page_edit(&mut self, src: &str, op: &str, value: &str) -> Result<(), String> {
        let (path, offset) = split_src(src).ok_or("요소 위치를 읽지 못했습니다")?;
        let (path, mapping) = (path.to_owned(), format!("@{offset}"));
        match op {
            "text" => self.web_element_operation(&path, &mapping, "text", value),
            "remove" | "duplicate" | "move-up" | "move-down" => self.web_element_operation(&path, &mapping, op, ""),
            _ => Err("지원하지 않는 편집입니다".into()),
        }
    }

    /// One `mapped_web_edit` of the file `path`. `mapping` names the element (`@<offset>`, or `sel:<selector>` for a css rule)
    /// and `property` the change (see `ops.rs` `mapped`). Returns the engine's refusal as the reason.
    pub(in crate::app) fn web_element_operation(&mut self, path: &str, mapping: &str, property: &str, value: &str) -> Result<(), String> {
        let expected_hash = self
            .web_document()
            .and_then(|document| document.files.get(path))
            .map(|file| file.sha256.clone())
            .ok_or("파일을 찾지 못했습니다")?;
        self.kind_change(vec![Operation::MappedWebEdit {
            path: path.to_owned(),
            expected_hash,
            mapping_id: mapping.to_owned(),
            property: property.to_owned(),
            value: value.to_owned(),
        }])?;
        self.web_follow_change(property, value);
        Ok(())
    }

    /// Keeps the selection pointing at the same element after a change of this element: a removed one is deselected, a moved
    /// one takes its new path, a renamed one its new tag, and an id change its new id (the restore finds the element by these).
    fn web_follow_change(&mut self, property: &str, value: &str) {
        if property == "remove" {
            self.web_preview_state.selection = None;
            return;
        }
        let Some(selection) = self.web_preview_state.selection.as_mut() else { return };
        match property {
            "move-up" | "move-down" => {
                let delta = if property == "move-up" { -1 } else { 1 };
                if let Some(dom) = shift_dom(&selection.dom, delta) {
                    selection.dom = dom;
                }
            }
            "attr:id" => selection.id = value.to_owned(),
            _ => {
                if let Some(name) = property.strip_prefix("tag:") {
                    if let Some(dom) = with_last_tag(&selection.dom, name) {
                        selection.dom = dom;
                        selection.tag = name.to_owned();
                    }
                }
            }
        }
    }

    /// Runs one change of the selected element and keeps its outcome as the notice under the board.
    fn web_act(&mut self, path: &str, mapping: &str, property: &str, value: &str) {
        let result = self.web_element_operation(path, mapping, property, value);
        self.web_preview_state.edit_notice = result.err();
    }

    /// Edit mode on or off. The page is told at once when it has a frame; the next load carries the mode otherwise.
    pub(in crate::app) fn set_web_edit_mode(&mut self, on: bool) {
        let state = &mut self.web_preview_state;
        state.edit_mode = on;
        state.edit_notice = None;
        if !on {
            state.selection = None;
            state.drafts.clear();
        }
        if let Some(pipe) = self.web_preview_child.as_mut().and_then(|child| child.stdin.as_mut()) {
            let _ = writeln!(pipe, "{}", mode_frame(on));
        }
    }

    /// After a load frame: the edit mode and, when an element is selected, the selection to restore once the load completes.
    pub(super) fn send_web_board_frames(&mut self) {
        let mode = self.web_preview_state.edit_mode;
        let restore = self.web_preview_state.selection.as_ref().and_then(|selection| restore_frame(&restore_json(selection)).ok());
        let Some(pipe) = self.web_preview_child.as_mut().and_then(|child| child.stdin.as_mut()) else { return };
        let _ = writeln!(pipe, "{}", mode_frame(mode));
        if let Some(frame) = restore {
            let _ = writeln!(pipe, "{frame}");
        }
    }

    /// Whether the board is in edit mode (read by the tests of `web.edit_mode`).
    #[cfg(test)]
    pub(in crate::app) fn web_edit_mode_is_on(&self) -> bool {
        self.web_preview_state.edit_mode
    }

    /// The `web.edit_mode` command: `on` (default: the other state). Windows only: the page host exists there alone.
    pub(in crate::app) fn web_edit_mode_command(&mut self, args: &Value) -> Result<(), String> {
        if self.web_document().is_none() {
            return Err("웹 작업물이 열려 있지 않습니다".into());
        }
        if !cfg!(windows) {
            return Err("웹 편집 모드는 Windows에서만 쓸 수 있습니다".into());
        }
        let on = args.get("on").and_then(Value::as_bool).unwrap_or(!self.web_preview_state.edit_mode);
        self.set_web_edit_mode(on);
        Ok(())
    }

    /// The notice of the last refused or failed edit: a callout at the bottom centre of the page. The toolbar stays above the
    /// page, so the callout is the only thing the page shows over its content.
    pub(super) fn draw_web_edit_notice(&self, ctx: &eframe::egui::Context, palette: &theme::Palette, page: eframe::egui::Rect) {
        let Some(notice) = self.web_preview_state.edit_notice.as_deref() else { return };
        let text = crate::i18n::tr(notice).to_string();
        eframe::egui::Area::new(eframe::egui::Id::new("web-edit-notice")).order(eframe::egui::Order::Foreground)
            .pivot(eframe::egui::Align2::CENTER_BOTTOM)
            .fixed_pos(eframe::egui::Pos2::new(page.center().x, page.bottom() - 16.0))
            .show(ctx, |ui| {
                widgets::callout(ui, palette, &text, &[], true);
            });
    }

    /// One text field of the panel: the label in the label column and the field across the rest of the row. `suffix` is written
    /// inside the field at its right edge (the selector of the stylesheet rule that supplies the value). Returns the typed value
    /// when the field loses focus with a different value.
    fn web_field(&mut self, ui: &mut Ui, palette: &theme::Palette, column: f32, (key, label): (&str, &str), current: &str, suffix: &str) -> Option<String> {
        let id = Id::new(("web-field", key));
        let draft = self.web_preview_state.drafts.entry(key.to_owned()).or_insert_with(|| current.to_owned());
        follow_current(draft, current, ui.ctx().memory(|memory| memory.has_focus(id)));
        let response = row_with(ui, palette, Some(label), column, |ui| {
            let width = ui.available_width();
            let small = theme::display_font(false, 12.0);
            // The right margin keeps the typed text clear of the suffix.
            let suffix_width = if suffix.is_empty() { 0.0 } else { ui.painter().layout_no_wrap(suffix.to_owned(), small.clone(), Color32::BLACK).size().x + 6.0 };
            let margin = eframe::egui::Margin { left: 8, right: (8.0 + suffix_width).round() as i8, top: 4, bottom: 4 };
            let response = widgets::edit_line(ui, palette, draft, widgets::Field { width, id: Some(id), margin: Some(margin), ..Default::default() });
            if !suffix.is_empty() {
                ui.painter().text(Pos2::new(response.rect.right() - 8.0, response.rect.center().y), Align2::RIGHT_CENTER, suffix, small, palette.ink_3);
            }
            response
        });
        // The text values (`href`, `src`, `alt`, `title`) and the font family take Korean and keep the IME's mode. The other fields
        // take ASCII (a tag or id name, a class, a colour, a length): the IME is closed when one of them gains the focus, the close
        // is tried again on the following frames until it works, and the user may switch it back to Hangul in that field.
        let takes_ascii = !matches!(key, "href" | "src" | "alt" | "title" | "style:font-family");
        keep_ascii_input(ui.ctx(), key, &response, takes_ascii);
        self.committed_draft(key, current, &response)
    }

    /// The multi-line text of the panel: the label at the top of the label column, the text across the rest of the row.
    fn web_area(&mut self, ui: &mut Ui, palette: &theme::Palette, column: f32, key: &str, label: &str, current: &str) -> Option<String> {
        let id = Id::new(("web-field", key));
        let draft = self.web_preview_state.drafts.entry(key.to_owned()).or_insert_with(|| current.to_owned());
        follow_current(draft, current, ui.ctx().memory(|memory| memory.has_focus(id)));
        let response = ui
            .horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (label_rect, _) = ui.allocate_exact_size(vec2(column - 8.0, theme::FIELD_HEIGHT), Sense::hover());
                ui.painter().text(label_rect.left_center(), Align2::LEFT_CENTER, crate::i18n::tr(label), theme::display_font(false, 12.0), palette.ink_2);
                let width = ui.available_width();
                widgets::edit_area(ui, palette, draft, widgets::Field { width, rows: 3, id: Some(id), ..Default::default() })
            })
            .inner;
        self.committed_draft(key, current, &response)
    }

    /// The draft of `key` when its field has just lost focus with a value other than `current`. The draft is dropped either way.
    fn committed_draft(&mut self, key: &str, current: &str, response: &Response) -> Option<String> {
        if !response.lost_focus() {
            return None;
        }
        let value = self.web_preview_state.drafts.remove(key).unwrap_or_default();
        (value != current).then_some(value)
    }

    /// One style field. A value goes to the rule that supplies the look when `targets` names one (the rule's selector is written
    /// inside the field), else to the inline style.
    fn web_style_field(&mut self, ui: &mut Ui, palette: &theme::Palette, column: f32, selection: &WebSelection, prop: &str, label: &str) {
        let current = selection.computed.get(prop).cloned().unwrap_or_default();
        if prop == "display" || prop == "text-align" {
            let choices: &[&'static str] = if prop == "display" { &DISPLAY_CHOICES } else { &ALIGN_CHOICES };
            let mut picked: Option<&'static str> = None;
            row_with(ui, palette, Some(label), column, |ui| {
                let width = ui.available_width();
                ComboBox::from_id_salt(("web-style", prop)).width(width).selected_text(current.clone()).show_ui(ui, |ui| {
                    for choice in choices {
                        if ui.selectable_label(current == *choice, *choice).clicked() {
                            picked = Some(*choice);
                        }
                    }
                });
            });
            if let Some(value) = picked {
                self.web_style_write(selection, prop, value);
            }
            return;
        }
        let key = format!("style:{prop}");
        let rule = match selection.targets.get(prop) {
            Some(StyleTarget::Rule { selector, .. }) => selector.as_str(),
            _ => "",
        };
        if let Some(value) = self.web_field(ui, palette, column, (&key, label), &current, rule) {
            self.web_style_write(selection, prop, &value);
        }
    }

    /// Writes one style value to its target: the stylesheet rule (`css:<prop>` on `sel:<selector>`) or the inline style.
    fn web_style_write(&mut self, selection: &WebSelection, prop: &str, value: &str) {
        let Some((path, mapping)) = selection_target(selection) else { return };
        match selection.targets.get(prop) {
            Some(StyleTarget::Rule { path: sheet, selector }) => {
                let mapping = format!("sel:{selector}");
                self.web_act(sheet, &mapping, &format!("css:{prop}"), value);
            }
            _ => self.web_act(&path, &mapping, &format!("style:{prop}"), value),
        }
    }

    /// The image replacement: a picked raster image becomes the element's `src` as a `data:` URL (project files are text).
    fn web_replace_image(&mut self, path: &str, mapping: &str) {
        let Some(picked) = dialogs::open_image_replacement(self.parent_hwnd) else { return };
        match image_data_url(&picked) {
            Ok(data) => self.web_act(path, mapping, "attr:src", &data),
            Err(message) => self.web_preview_state.edit_notice = Some(message),
        }
    }

    /// The properties section of the selected web element. It is drawn only in edit mode with an element selected. Every field
    /// is a row of the panel (`row_with`): the label in the label column, the field across the rest of the row, and the rows sit
    /// flush as the other sections' rows do.
    pub(in crate::app) fn draw_web_element_section(&mut self, ui: &mut Ui, palette: &theme::Palette, first: &mut bool) {
        if !self.web_preview_state.edit_mode {
            return;
        }
        let Some(selection) = self.web_preview_state.selection.clone() else { return };
        section_head(ui, palette, first, "웹 요소", None);
        if !selection.editable {
            ui.label(RichText::new(crate::i18n::tr(refusal_text(&selection.reason))).color(palette.ink_3));
            return;
        }
        if !self.web_frame_current(&selection.rev) {
            ui.label(RichText::new(crate::i18n::tr("화면을 다시 불러오는 중입니다")).color(palette.ink_3));
            return;
        }
        let Some((path, mapping)) = selection_target(&selection) else { return };
        let mut replace_image = false;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let column = web_label_column(ui);
            if let Some(value) = self.web_field(ui, palette, column, ("tag", "태그"), &selection.tag, "") {
                self.web_act(&path, &mapping, &format!("tag:{value}"), "");
            }
            if selection.text_editable {
                if let Some(value) = self.web_area(ui, palette, column, "text", "텍스트", &selection.text) {
                    self.web_act(&path, &mapping, "text", &value);
                }
            }
            for name in ["id", "class"] {
                let current = if name == "id" { selection.id.as_str() } else { selection.class.as_str() };
                if let Some(value) = self.web_field(ui, palette, column, (name, name), current, "") {
                    self.web_act(&path, &mapping, &format!("attr:{name}"), &value);
                }
            }
            for name in ["href", "src", "alt", "title"] {
                if let Some(current) = selection.attrs.get(name) {
                    if let Some(value) = self.web_field(ui, palette, column, (name, name), current, "") {
                        self.web_act(&path, &mapping, &format!("attr:{name}"), &value);
                    }
                }
            }
            if selection.tag == "img" && selection.attrs.contains_key("src") {
                replace_image = button_row(ui, |ui| row_with(ui, palette, None, column, |ui| widgets::labeled_button(ui, palette, None, "이미지 바꾸기", false).clicked()));
            }
            for (prop, label) in STYLE_FIELDS {
                self.web_style_field(ui, palette, column, &selection, prop, label);
            }
        });
        if replace_image {
            self.web_replace_image(&path, &mapping);
        }
        ui.add_space(6.0);
        button_row(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if selection.can_remove && widgets::labeled_button(ui, palette, None, "삭제", false).clicked() {
                    self.web_act(&path, &mapping, "remove", "");
                }
                if selection.can_remove && widgets::labeled_button(ui, palette, None, "복제", false).clicked() {
                    self.web_act(&path, &mapping, "duplicate", "");
                }
                if selection.can_move_up && widgets::labeled_button(ui, palette, None, "위로", false).clicked() {
                    self.web_act(&path, &mapping, "move-up", "");
                }
                if selection.can_move_down && widgets::labeled_button(ui, palette, None, "아래로", false).clicked() {
                    self.web_act(&path, &mapping, "move-down", "");
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::{primary_button, screen, Host, Window};
    use designllm_contracts::{ArtifactBody, Intent};
    use eframe::egui::{epaint::Shape, Event, Key, Modifiers};

    #[test]
    fn a_source_reference_splits_at_its_last_colon() {
        assert_eq!(split_src("index.html:120"), Some(("index.html", "120")));
        assert_eq!(split_src("docs/a:b.html:7"), Some(("docs/a:b.html", "7")));
        assert_eq!(split_src("index.html:"), None);
        assert_eq!(split_src("index.html:1a"), None);
        assert_eq!(split_src(":4"), None);
    }

    #[test]
    fn a_moved_or_renamed_element_takes_its_new_dom_path() {
        assert_eq!(shift_dom("html:0/body:0/p:2", -1).as_deref(), Some("html:0/body:0/p:1"));
        assert_eq!(shift_dom("html:0/body:0/p:2", 1).as_deref(), Some("html:0/body:0/p:3"));
        assert_eq!(shift_dom("html:0/body:0/p:0", -1), None);
        assert_eq!(shift_dom("html:0", 1).as_deref(), Some("html:1"));
        assert_eq!(with_last_tag("html:0/body:0/p:2", "section").as_deref(), Some("html:0/body:0/section:2"));
        assert_eq!(with_last_tag("html:0", "body"), Some("body:0".into()));
        assert_eq!(with_last_tag("html:0/body:x", "p"), None);
    }

    #[test]
    fn only_raster_images_are_replacements() {
        assert_eq!(image_mime(Path::new("a.PNG")), Some("image/png"));
        assert_eq!(image_mime(Path::new("a.jpeg")), Some("image/jpeg"));
        assert_eq!(image_mime(Path::new("a.svg")), None, "SVG can carry script");
        assert_eq!(image_mime(Path::new("a")), None);
    }

    #[test]
    fn page_reports_parse_to_their_kinds() {
        let select = r#"{"kind":"select","rev":"h1","src":"index.html:12","dom":"html:0/body:0/p:1","tag":"p","id":"","cls":"a b","editable":true,"reason":"","textEditable":true,"text":"Hi","attrs":{"class":"a b"},"computed":{"color":"rgb(0, 0, 0)"},"targets":{"color":{"kind":"inline"},"gap":{"kind":"rule","path":"style.css","selector":".a"}},"canRemove":true,"canMoveUp":true,"canMoveDown":false}"#;
        match serde_json::from_str::<PageMessage>(select).unwrap() {
            PageMessage::Select(selection) => {
                assert_eq!(selection.dom, "html:0/body:0/p:1");
                assert_eq!(selection.class, "a b");
                assert!(selection.text_editable && !selection.can_move_down);
                assert_eq!(selection.targets["gap"], StyleTarget::Rule { path: "style.css".into(), selector: ".a".into() });
                assert_eq!(selection.targets["color"], StyleTarget::Inline);
            }
            other => panic!("{other:?}"),
        }
        let edit = r#"{"kind":"edit","rev":"h1","op":"move-up","src":"index.html:12"}"#;
        assert_eq!(
            serde_json::from_str::<PageMessage>(edit).unwrap(),
            PageMessage::Edit { rev: "h1".into(), op: "move-up".into(), src: "index.html:12".into(), value: String::new() }
        );
        let command = r#"{"kind":"command","rev":"h1","name":"undo"}"#;
        assert_eq!(serde_json::from_str::<PageMessage>(command).unwrap(), PageMessage::Command { name: "undo".into() });
        assert!(serde_json::from_str::<PageMessage>(r#"{"kind":"unknown"}"#).is_err());
    }

    #[test]
    fn a_refused_element_says_why() {
        assert!(refusal_text("script").contains("스크립트"));
        assert!(refusal_text("copy").contains("복제본"));
    }

    #[test]
    fn the_restore_frame_names_the_element_by_path_tag_and_id() {
        let selection = WebSelection {
            rev: "h".into(),
            src: "index.html:3".into(),
            dom: "html:0/body:0/p:1".into(),
            tag: "p".into(),
            id: "lead".into(),
            class: String::new(),
            editable: true,
            reason: String::new(),
            text_editable: false,
            text: String::new(),
            attrs: BTreeMap::new(),
            computed: BTreeMap::new(),
            targets: BTreeMap::new(),
            can_remove: true,
            can_move_up: false,
            can_move_down: false,
        };
        let frame = restore_frame(&restore_json(&selection)).unwrap();
        assert!(frame.starts_with("edit restore\t{"), "{frame}");
        assert!(frame.contains("\"dom\":\"html:0/body:0/p:1\"") && frame.contains("\"id\":\"lead\""), "{frame}");
    }

    #[test]
    fn the_ime_closes_once_when_an_ascii_field_gains_the_focus() {
        // The field has the focus on frames 1 to 3, loses it on 4 and 5, and gains it again on frame 6. The window's input context
        // is there from the start, so the first try after each gain closes the IME and no try follows it.
        let focused = [false, true, true, true, false, false, true, true];
        let mut pending = 0;
        let mut closes = Vec::new();
        for (frame, &now) in focused.iter().enumerate() {
            let before = frame > 0 && focused[frame - 1];
            let (try_close, next) = ime_close_rule(true, now && !before, now, pending);
            closes.push(try_close);
            pending = if try_close { 0 } else { next };
        }
        assert_eq!(closes, [false, false, true, false, false, false, false, true]);
    }

    #[test]
    fn the_ime_close_is_tried_on_later_frames_until_the_context_is_there() {
        // The field gains the focus on frame 1 and keeps it. The window's input context is attached from frame 4 on: the tries of
        // frames 2 and 3 find none, the try of frame 4 closes the IME, and no try follows it. The gain frame itself does not try.
        assert_eq!(ime_close_rule(true, true, true, 0), (false, IME_CLOSE_FRAMES));
        let mut pending = 0;
        let mut tries = Vec::new();
        for frame in 1..=10u8 {
            let (try_close, next) = ime_close_rule(true, frame == 1, true, pending);
            pending = next;
            if try_close {
                tries.push(frame);
                if frame >= 4 {
                    pending = 0;
                }
            }
        }
        assert_eq!(tries, [2, 3, 4]);
    }

    #[test]
    fn the_ime_close_tries_stop_after_the_bounded_count() {
        // A window that never gets a context: the tries stop after IME_CLOSE_FRAMES, so the field asks for no more frames.
        let mut pending = 0;
        let mut tries = 0;
        for frame in 1..=200u32 {
            let (try_close, next) = ime_close_rule(true, frame == 1, true, pending);
            pending = next;
            tries += usize::from(try_close);
        }
        assert_eq!(tries, usize::from(IME_CLOSE_FRAMES));
        assert_eq!(pending, 0);
    }

    #[test]
    fn a_mouse_gain_that_reads_no_focus_still_arms_the_close() {
        // A click gives the field the focus on frame 1, but the focus flag reads false on that frame and true from frame 2 on. The
        // window's input context is there from frame 2, so the try of frame 2 closes the IME.
        assert_eq!(ime_close_rule(true, true, false, 0), (false, IME_CLOSE_FRAMES));
        let mut pending = 0;
        let mut tries = Vec::new();
        for frame in 1..=5u8 {
            let (try_close, next) = ime_close_rule(true, frame == 1, frame > 1, pending);
            pending = next;
            if try_close {
                tries.push(frame);
                pending = 0;
            }
        }
        assert_eq!(tries, [2]);
    }

    #[test]
    fn a_field_that_takes_hangul_keeps_the_ime_mode() {
        assert_eq!(ime_close_rule(false, true, true, 0), (false, 0));
        assert_eq!(ime_close_rule(false, false, true, 5), (false, 0));
    }

    #[test]
    fn a_field_that_loses_the_focus_before_the_close_is_not_closed() {
        assert_eq!(ime_close_rule(true, false, false, 5), (false, 0));
    }

    /// A WebCode page with one paragraph that has an empty class, an id and a text: the element the panel edits below.
    const CLASSED_PAGE: &str = "<!doctype html>\n<html><head><meta charset=\"utf-8\"><title>웹</title></head>\n<body><p class=\"\" id=\"lead\">본문</p></body></html>\n";

    /// A WebCode project whose entry page holds `page`. Returns its artifact id.
    fn project(host: &mut Host, page: &str) -> String {
        let id = host.create("web_code", "웹 화면");
        let (entry, expected_hash) = match &host.artifact(&id).body {
            ArtifactBody::WebCode(document) => (document.entry.clone(), document.files[&document.entry].sha256.clone()),
            _ => panic!("a WebCode project"),
        };
        assert_eq!(entry, "index.html", "the blank project's entry file");
        let operation = Operation::ReplaceWebSource { path: "index.html".into(), expected_hash, content: page.into() };
        host.apply(&id, vec![operation], [Intent::Content].into_iter().collect()).expect("the page is written");
        id
    }

    /// The text of `index.html` in the project `artifact`.
    fn source(host: &mut Host, artifact: &str) -> String {
        match &host.artifact(artifact).body {
            ArtifactBody::WebCode(document) => document.files["index.html"].content.clone(),
            _ => panic!("a WebCode project"),
        }
    }

    /// The report the page makes for the paragraph at `offset` of its source, on the frame `rev`, with its class and text.
    fn paragraph(rev: &str, class: &str, text: &str, offset: usize) -> WebSelection {
        serde_json::from_value(json!({
            "rev": rev,
            "src": format!("index.html:{offset}"),
            "dom": "html:0/body:0/p:0",
            "tag": "p",
            "id": "lead",
            "cls": class,
            "editable": true,
            "textEditable": true,
            "text": text,
            "attrs": { "class": class, "id": "lead" },
            "computed": {},
            "targets": {},
            "canRemove": false,
            "canMoveUp": false,
            "canMoveDown": false,
        }))
        .expect("the report of a paragraph")
    }

    /// Edit mode on, with `selection` picked on the frame the window shows (the board has loaded the window's revision).
    fn pick(window: &mut Window, selection: WebSelection) {
        let revision = window.app.active.as_ref().expect("an open document").revision;
        let state = &mut window.app.web_preview_state;
        state.edit_mode = true;
        state.loading = None;
        state.loaded_revision = revision;
        state.shown = Some(selection.rev.clone());
        state.selection = Some(selection);
    }

    /// The texts the last frame drew, with their centres.
    fn drawn(window: &Window) -> Vec<(String, Pos2)> {
        fn walk(shape: &Shape, found: &mut Vec<(String, Pos2)>) {
            match shape {
                Shape::Text(text) => found.push((text.galley.text().to_owned(), text.pos + text.galley.size() / 2.0)),
                Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(shape, found)),
                _ => {}
            }
        }
        let mut found = Vec::new();
        for clipped in &window.shapes {
            walk(&clipped.shape, &mut found);
        }
        found
    }

    /// Whether a centre lies in the properties panel on the right of the 1280 px test screen.
    fn in_panel(centre: &Pos2) -> bool {
        centre.x > 640.0
    }

    /// The centre of the label `name` (translated) that the last frame drew in the properties panel.
    fn label(window: &Window, name: &str) -> Pos2 {
        let wanted = crate::i18n::tr(name).into_owned();
        let found: Vec<Pos2> = drawn(window).iter().filter(|(text, centre)| *text == wanted && in_panel(centre)).map(|(_, centre)| *centre).collect();
        match found.as_slice() {
            [centre] => *centre,
            _ => panic!("{} panel texts read {wanted:?}", found.len()),
        }
    }

    /// Whether the last frame drew `text` on the row of the panel whose label is centred at height `y`.
    fn drawn_on_row(window: &Window, text: &str, y: f32) -> bool {
        drawn(window).iter().any(|(shown, centre)| shown == text && in_panel(centre) && (centre.y - y).abs() < 8.0)
    }

    /// A frame the host has not answered: a change that the frame before sent is still on its way, as it is in a running window.
    fn frame_before_the_answer(window: &mut Window, events: Vec<Event>) {
        let mut input = screen(1.0, 1280.0, 800.0);
        input.events = events;
        let ctx = window.ctx.clone();
        let _ = ctx.run(input, |ctx| {
            window.app.draw_frame(ctx);
        });
    }

    fn key_press(key: Key, modifiers: Modifiers) -> Event {
        Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers }
    }

    /// The events of a primary-button click at `position`, for a frame made by `frame_before_the_answer`.
    fn click_at(position: Pos2) -> Vec<Event> {
        vec![Event::PointerMoved(position), primary_button(position, true), primary_button(position, false)]
    }

    fn type_text(window: &mut Window, host: &mut Host, text: &str) {
        window.frame(host, 1.0, vec![Event::Text(text.into())]);
        window.frame(host, 1.0, Vec::new());
    }

    #[test]
    fn a_committed_class_stays_on_the_panel_and_a_later_blur_does_not_undo_it() {
        let mut host = Host::start();
        let artifact = project(&mut host, CLASSED_PAGE);
        let mut window = Window::open(&mut host, &artifact);
        window.draw(&mut host, 1.0);
        let offset = CLASSED_PAGE.find("<p ").expect("the paragraph");
        pick(&mut window, paragraph("r0", "", "본문", offset));
        window.draw(&mut host, 1.0);

        let class = label(&window, "class");
        window.click(&mut host, 1.0, Pos2::new(class.x + 120.0, class.y), false);
        type_text(&mut window, &mut host, "x");
        // Enter commits the class. The host answers one frame later, and that frame draws the panel with the old report.
        frame_before_the_answer(&mut window, vec![key_press(Key::Enter, Modifiers::default())]);
        frame_before_the_answer(&mut window, Vec::new());
        window.settle(&mut host);
        assert!(source(&mut host, &artifact).contains("class=\"x\""), "the commit reached the source");

        // The page loads the change and reports the paragraph with its new class.
        pick(&mut window, paragraph("r1", "x", "본문", offset));
        window.draw(&mut host, 1.0);
        assert!(drawn_on_row(&window, "x", class.y), "the class field shows the committed value");

        // Focus the class and leave it without typing: nothing is sent, so the class stays.
        window.click(&mut host, 1.0, Pos2::new(class.x + 120.0, class.y), false);
        let id = label(&window, "id");
        window.click(&mut host, 1.0, Pos2::new(id.x + 120.0, id.y), false);
        assert!(source(&mut host, &artifact).contains("class=\"x\""), "a blur that changed nothing keeps the class");
    }

    #[test]
    fn a_committed_text_stays_on_the_panel_and_a_later_blur_does_not_undo_it() {
        let mut host = Host::start();
        let artifact = project(&mut host, CLASSED_PAGE);
        let mut window = Window::open(&mut host, &artifact);
        window.draw(&mut host, 1.0);
        let offset = CLASSED_PAGE.find("<p ").expect("the paragraph");
        pick(&mut window, paragraph("r0", "", "본문", offset));
        window.draw(&mut host, 1.0);

        // Select the text and type over it. Leaving the text area commits it: the class field takes the focus in a frame the host has
        // not answered, as in a running window.
        let text = label(&window, "텍스트");
        window.click(&mut host, 1.0, Pos2::new(text.x + 120.0, text.y + 15.0), false);
        window.frame(&mut host, 1.0, vec![key_press(Key::A, Modifiers { command: true, ctrl: true, ..Default::default() })]);
        type_text(&mut window, &mut host, "Zed");
        let class = label(&window, "class");
        frame_before_the_answer(&mut window, click_at(Pos2::new(class.x + 120.0, class.y)));
        frame_before_the_answer(&mut window, Vec::new());
        window.settle(&mut host);
        assert!(source(&mut host, &artifact).contains(">Zed</p>"), "the blur committed the text");

        pick(&mut window, paragraph("r1", "", "Zed", offset));
        window.draw(&mut host, 1.0);
        assert!(drawn(&window).iter().any(|(shown, centre)| shown == "Zed" && in_panel(centre)), "the text area shows the committed text");

        // Focus the text area and leave it without typing: nothing is sent, so the text stays.
        window.click(&mut host, 1.0, Pos2::new(text.x + 120.0, text.y + 15.0), false);
        window.click(&mut host, 1.0, Pos2::new(class.x + 120.0, class.y), false);
        assert!(source(&mut host, &artifact).contains(">Zed</p>"), "a blur that changed nothing keeps the text");
    }

    #[test]
    fn a_refused_style_value_leaves_the_source_and_the_field_shows_the_page_value_again() {
        let mut host = Host::start();
        let artifact = project(&mut host, CLASSED_PAGE);
        let mut window = Window::open(&mut host, &artifact);
        window.draw(&mut host, 1.0);
        let offset = CLASSED_PAGE.find("<p ").expect("the paragraph");
        let mut selection = paragraph("r0", "", "본문", offset);
        selection.computed.insert("color".into(), "rgb(0, 0, 0)".into());
        pick(&mut window, selection);
        window.draw(&mut host, 1.0);
        let before = source(&mut host, &artifact);

        // A colour with a brace is refused by the host, which answers after the next frame. The panel keeps the page's colour, as
        // the selection is not changed by a commit that is not applied.
        let color = label(&window, "글자 색");
        window.click(&mut host, 1.0, Pos2::new(color.x + 120.0, color.y), false);
        window.frame(&mut host, 1.0, vec![key_press(Key::A, Modifiers { command: true, ctrl: true, ..Default::default() })]);
        type_text(&mut window, &mut host, "red}");
        frame_before_the_answer(&mut window, vec![key_press(Key::Enter, Modifiers::default())]);
        frame_before_the_answer(&mut window, Vec::new());
        window.settle(&mut host);
        assert_eq!(source(&mut host, &artifact), before, "the refused colour left the source alone");
        window.draw(&mut host, 1.0);
        assert!(drawn_on_row(&window, "rgb(0, 0, 0)", color.y), "the colour field shows the page's colour again");
    }

    #[test]
    fn page_edit_and_command_messages_are_ignored_when_edit_mode_is_off() {
        let mut host = Host::start();
        let artifact = project(&mut host, CLASSED_PAGE);
        let mut window = Window::open(&mut host, &artifact);
        window.draw(&mut host, 1.0);
        let before = source(&mut host, &artifact);
        let offset = CLASSED_PAGE.find("<p ").expect("the paragraph");
        let revision = window.app.active.as_ref().expect("open").revision;
        {
            let state = &mut window.app.web_preview_state;
            state.edit_mode = false;
            state.loading = None;
            state.loaded_revision = revision;
            state.shown = Some("r0".into());
        }
        let forged_edit = json!({
            "kind": "edit",
            "rev": "r0",
            "op": "text",
            "src": format!("index.html:{offset}"),
            "value": "PWNED"
        })
        .to_string();
        window.app.web_page_message(&forged_edit);
        window.app.web_page_message(r#"{"kind":"command","name":"undo"}"#);
        window.settle(&mut host);
        assert_eq!(source(&mut host, &artifact), before, "forged page messages must do nothing when edit_mode is false");
        assert!(window.app.web_preview_state.selection.is_none());
    }

    #[test]
    fn a_draft_follows_the_current_value_only_while_its_field_is_not_focused() {
        let mut draft = String::from("typed");
        follow_current(&mut draft, "page", true);
        assert_eq!(draft, "typed", "a focused field keeps the text being typed");
        follow_current(&mut draft, "page", false);
        assert_eq!(draft, "page", "an unfocused field shows the current value");
    }
}
