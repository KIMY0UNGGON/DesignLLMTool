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
                // Last paragraph first: a replacement with a line break splits its paragraph, and `#pN` of a later
                // paragraph would then name the one after it.
                let lines: Vec<&str> = node.text.split('\n').collect();
                for (index, line) in lines.into_iter().enumerate().rev() {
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
        let popup = egui::Popup::default_response_id(&response);
        // The find and replace commands open the popover and put the focus on the field they name.
        let focus = self.find_replace_focus.take();
        if focus.is_some() {
            egui::Popup::open_id(ui.ctx(), popup);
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
                    // Ctrl+H starts at the text to find, as in Word and Hangul, and goes on to the replacement once there is one.
                    Some(FindField::Replace) if find.is_empty() => find_response.request_focus(),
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

#[cfg(test)]
mod tests {
    use super::super::test_support::Host;
    use super::*;

    /// A slide replacement that adds a line break splits its paragraph; the later paragraphs are replaced first, so each
    /// `#pN` still names the paragraph its match was found in.
    #[test]
    fn a_replacement_with_a_line_break_reaches_every_slide_paragraph_it_was_found_in() {
        let mut host = Host::start();
        let id = host.create("slides", "Replace");
        let node = serde_json::from_value(json!({"id": "text-1", "kind": "text", "bounds": {"x": 0, "y": 0, "width": 3000000, "height": 1200000}, "text": "a a\nb\na"})).unwrap();
        let page = Page { id: "page-1".into(), size: Size::slide(), nodes: vec![node], notes: String::new(), name: None, role: None };
        host.apply(&id, vec![Operation::InsertPage { index: 0, page }], [Intent::Content].into()).unwrap();

        let ops = replacements(&host.artifact(&id).body, "a", "x\ny");
        let order: Vec<String> = ops.iter().map(|op| match op {
            Operation::ReplaceText { range, .. } => format!("{}@{}", range.paragraph_id, range.start),
            other => panic!("a text replacement, not {other:?}"),
        }).collect();
        assert_eq!(order, ["text-1#p2@0", "text-1#p0@2", "text-1#p0@0"], "last paragraph first, last match first");
        host.apply(&id, ops, [Intent::Content].into()).unwrap();
        let ArtifactBody::Slides(document) = &host.artifact(&id).body else { panic!("slides") };
        let text = document.pages.iter().flat_map(|page| &page.nodes).find(|node| node.id == "text-1").map(|node| node.text.clone());
        assert_eq!(text.as_deref(), Some("x\ny x\ny\nb\nx\ny"));
    }
}
