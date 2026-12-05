use super::*;
use crate::{theme, widgets};

/// The field a find or replace command puts the focus on (`edit.find`, `edit.replace`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FindField {
    Find,
    Replace,
}

pub(super) fn replacements(body: &ArtifactBody, find: &str, text: &str) -> Vec<Operation> {
    let mut ops = Vec::new();
    if find.is_empty() || find == text || find.contains(designllm_flow::OBJECT_REPLACEMENT) {
        return ops;
    }
    let mut paragraph = |id: &str, content: &str, boundaries: &[usize]| {
        // Work backwards so an earlier match still names its original grapheme range.
        let start = ops.len();
        for (at, _) in content.match_indices(find) {
            if let (Ok(lo), Ok(hi)) = (boundaries.binary_search(&at), boundaries.binary_search(&(at + find.len()))) {
                ops.push(Operation::ReplaceText {
                    range: TextRange { paragraph_id: id.into(), start: lo as u32, end: hi as u32 },
                    text: text.into(),
                });
            }
        }
        ops[start..].reverse();
    };
    match body {
        ArtifactBody::Flow(doc) => {
            let mut paras = Vec::new();
            for section in &doc.sections {
                super::sidebar::collect_flow_paragraphs(&section.blocks, &mut paras);
            }
            for p in paras {
                let logical = designllm_flow::LogicalParagraph::new(p);
                let ends: Vec<_> = std::iter::once(0).chain(logical.graphemes.iter().map(|g| g.logical.end)).collect();
                paragraph(&p.id, &logical.text, &ends);
            }
        }
        ArtifactBody::Slides(doc) => {
            for node in doc.pages.iter().flat_map(|p| &p.nodes) {
                if !matches!(node.kind, NodeKind::Text | NodeKind::Rectangle | NodeKind::Ellipse)
                    || node.ext.locked == Some(true)
                {
                    continue;
                }
                for (index, line) in node.text.split('\n').enumerate() {
                    let ends: Vec<_> = line.grapheme_indices(true).map(|(i, _)| i).chain([line.len()]).collect();
                    paragraph(&format!("{}#p{index}", node.id), line, &ends);
                }
            }
        }
        _ => {}
    }
    ops
}

impl DesktopApp {
    pub(super) fn replace_all(&mut self, args: &Value) -> Result<(), String> {
        if self.inline_text_edit.is_some() {
            return Err("현재 글 입력을 마친 뒤 바꾸세요".into());
        }
        let a = self.artifact.as_ref().ok_or("작업물을 아직 읽는 중입니다")?;
        if !self.shows_revision(&a.id, a.revision) || self.context.as_ref().is_none_or(|c| c.revision != a.revision) {
            return Err("작업물을 아직 읽는 중입니다".into());
        }
        let find = args["find"].as_str().ok_or("찾을 내용을 입력하세요")?;
        let text = args["text"].as_str().ok_or("바꿀 내용을 입력하세요")?;
        self.kind_change(replacements(&a.body, find, text))
    }

    pub(super) fn replace_popover(&mut self, ui: &mut Ui, p: &theme::Palette) {
        let response = widgets::icon_button(ui, p, "search", "찾아 바꾸기", false);
        if !self.key_dialog_open() && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::H)) {
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&response));
        }
        // The find and replace commands open the popover and put the focus on the field they name.
        let focus = self.find_replace_focus.take();
        if focus.is_some() {
            egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&response));
        }
        egui::Popup::from_toggle_button_response(&response)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                let id = ui.id().with(("find-replace", self.active.as_ref().map(|a| &a.id)));
                let (mut find, mut text) = ui.data(|d| d.get_temp::<(String, String)>(id)).unwrap_or_default();
                let find_response = widgets::text_field(ui, p, &mut find, "찾을 내용", 240.0);
                let replace_response = widgets::text_field(ui, p, &mut text, "바꿀 내용", 240.0);
                match focus {
                    Some(FindField::Find) => find_response.request_focus(),
                    Some(FindField::Replace) => replace_response.request_focus(),
                    None => {}
                }
                if ui
                    .add_enabled_ui(!find.is_empty() && find != text && self.inline_text_edit.is_none(), |ui| {
                        widgets::labeled_button(ui, p, None, "모두 바꾸기", true)
                    })
                    .inner
                    .clicked()
                {
                    self.invoke_ui("text.replace_all", json!({"find":find,"text":text}));
                }
                ui.data_mut(|d| d.insert_temp(id, (find, text)));
            });
    }
}
