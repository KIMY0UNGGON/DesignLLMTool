//! The PowerPoint Home tab (a Slides artifact). Each control is a command id that the slides engine runs. `SLIDES_HOME_COMMANDS`
//! lists them, and a test checks each one is registered and enabled for a deck, so no control is drawn without a working command.

use super::*;
use egui::Color32;
use super::widgets::{colour_split_button, font_family_combo, font_size_combo, large_button, split_button, RibbonGroup, SplitAction};

/// Every command id the Home tab draws. A control whose command is not enabled is greyed out, not left out.
pub(super) const SLIDES_HOME_COMMANDS: &[&str] = &[
    "edit.paste", "edit.copy", "edit.copy_properties", "edit.paste_properties", "add.slide", "page.remove",
    "props.text_style", "props.text_align", "add.rect", "add.oval", "add.line", "add.text", "props.fill", "props.fill_remove",
    "props.stroke", "props.stroke_remove", "edit.order_forward", "edit.order_front", "edit.order_backward", "edit.order_back",
    "props.align", "props.distribute", "props.rotate_right", "props.rotate_left", "props.flip_horizontal", "props.flip_vertical",
    "layer.find", "text.replace_all",
];

/// Colours offered in the colour menus: the Okabe-Ito palette the app uses for figures, then black and white.
const PALETTE: [Color32; 10] = [
    Color32::from_rgb(0x00, 0x72, 0xB2),
    Color32::from_rgb(0xE6, 0x9F, 0x00),
    Color32::from_rgb(0x56, 0xB4, 0xE9),
    Color32::from_rgb(0x00, 0x9E, 0x73),
    Color32::from_rgb(0xF0, 0xE4, 0x42),
    Color32::from_rgb(0xD5, 0x5E, 0x00),
    Color32::from_rgb(0xCC, 0x79, 0xA7),
    Color32::from_rgb(0x99, 0x99, 0x99),
    Color32::from_rgb(0x00, 0x00, 0x00),
    Color32::from_rgb(0xFF, 0xFF, 0xFF),
];

/// `#RRGGBB`, the form the style patch takes.
fn hex(color: Color32) -> String {
    format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b())
}

/// EMU per point, as the style stores font sizes.
const EMU_PER_POINT: f32 = 12_700.0;

/// The size a font control shows when nothing is selected: PowerPoint's default body size, in points.
const DEFAULT_BODY_POINTS: &str = "18";

/// The reason a text control gives when there is no text to change: nothing selected, or a shape without text.
const NO_TEXT_TARGET: &str = "서식을 적용할 글자가 있는 개체를 선택하세요";

/// One group of the Home tab, in the shared ribbon layout (`RibbonGroup`: a fixed body, the label under it on the baseline every
/// group shares, and the separator after it). A narrow tab shows the group as a menu button. An expanded group stores the width
/// it was drawn at, for the next frame's collapse.
fn slides_group(ui: &mut Ui, label: &str, collapsed: bool, width: &mut f32, contents: impl FnOnce(&mut Ui)) {
    if collapsed {
        ui.menu_button(crate::i18n::tr(label), contents);
        ui.separator();
    } else {
        *width = RibbonGroup { label: &crate::i18n::tr(label) }.show(ui, contents).response.rect.width() + 8.0;
    }
}

/// The minor (body) Latin font of the deck's theme, or nothing when the theme names none.
pub(super) fn theme_body_font(artifact: Option<&designllm_contracts::Artifact>) -> String {
    match artifact.map(|artifact| &artifact.body) {
        Some(designllm_contracts::ArtifactBody::Slides(document)) => document
            .theme
            .as_ref()
            .and_then(|theme| theme.minor_latin.clone())
            .filter(|face| !face.is_empty())
            .or_else(|| document.base_fonts.as_ref().map(|fonts| fonts.minor_latin.clone()))
            .unwrap_or_default(),
        _ => String::new(),
    }
}

impl DesktopApp {
    /// A command as a large ribbon button (the icon above the label), run and enabled as `ribbon_command` does.
    fn large_command(&mut self, ui: &mut Ui, id: &str, icon: &str, enabled: bool) {
        let Some(spec) = crate::commands::find(id) else { return };
        let usable = enabled && self.command_enabled_for_current_kind(id);
        let response = ui.add_enabled_ui(usable, |ui| large_button(ui, icon, spec.label, false)).inner;
        if response.on_hover_text(crate::i18n::tr(&super::chrome::tooltip_for(id))).clicked() {
            self.invoke_ui(id, json!({}));
        }
    }

    /// A command as an item of a menu, enabled when the command can run now.
    fn menu_item(&mut self, ui: &mut Ui, label: &str, id: &str, args: serde_json::Value, enabled: bool) {
        if ui.add_enabled(enabled, egui::Button::new(crate::i18n::tr(label))).clicked() {
            self.invoke_ui(id, args);
            ui.close();
        }
    }

    /// The layout menu of the 슬라이드 group: the deck's slide layouts, with the layout the current slide uses marked.
    fn layout_menu(&mut self, ui: &mut Ui, enabled: bool) {
        let (layouts, current) = match self.artifact.as_ref().map(|artifact| &artifact.body) {
            Some(designllm_contracts::ArtifactBody::Slides(document)) => (
                document.base_layouts.clone(),
                self.current_page_id().and_then(|(_, page_id)| document.page_layouts.get(&page_id).cloned()),
            ),
            _ => return,
        };
        ui.add_enabled_ui(enabled && !layouts.is_empty(), |ui| {
            let menu = ui.menu_button(crate::i18n::tr("레이아웃"), |ui| {
                for layout in &layouts {
                    let selected = current.as_deref() == Some(layout.part.as_str());
                    if ui.selectable_label(selected, layout.name.as_str()).clicked() {
                        self.invoke_ui("slide.set_layout", serde_json::json!({ "layout": layout.part }));
                        ui.close();
                    }
                }
            });
            crate::widgets::disabled_reason(&menu.response, &crate::i18n::tr("현재 사용할 수 없습니다"));
        });
    }

    /// A text or paragraph change, applied to the selected shape's text. Without a text target the change has nothing to act
    /// on, so the reason is shown and the control still answers.
    fn text_change(&mut self, target: bool, id: &str, args: serde_json::Value) {
        if target {
            self.invoke_ui(id, args);
        } else {
            self.set_error(crate::i18n::tr(NO_TEXT_TARGET).to_string());
        }
    }

    /// The slides Home tab: 클립보드 · 슬라이드 · 글꼴 · 단락 · 그리기 · 편집. The text controls stay enabled on an open deck. With
    /// nothing selected they show the deck's body font and the default size, and a click gives the reason. The arrange controls
    /// need a selected shape, as in PowerPoint.
    pub(super) fn slides_home(&mut self, ui: &mut Ui, p: &theme::Palette, available: f32, ready: bool) {
        // The commands this window can run now. A control shows its command's state, so a greyed control has a reason.
        let live: Vec<&'static str> =
            SLIDES_HOME_COMMANDS.iter().copied().filter(|id| ready && self.command_enabled_for_current_kind(id)).collect();
        let on = |id: &str| live.contains(&id);
        // The selected node's style, and whether it has the text a text change acts on. A text change needs characters to carry
        // it (the engine refuses it otherwise).
        let selected = self
            .selected_node
            .as_deref()
            .filter(|_| self.selected_nodes.len() <= 1)
            .and_then(|id| super::super::doc_tree::find_node(self.artifact.as_ref()?, id))
            .map(|node| (node.style.clone(), node.kind, !node.text.is_empty()));
        let style = selected.as_ref().map(|(style, _, _)| style.clone());
        let text_target = selected.as_ref().is_some_and(|(_, kind, text)| {
            *text && matches!(kind, designllm_contracts::NodeKind::Text | designllm_contracts::NodeKind::Rectangle | designllm_contracts::NodeKind::Ellipse)
        });
        let text_on = on("props.text_style");
        let paragraph_on = on("props.text_align");
        let arranging = style.is_some();
        let siblings = self.selected_siblings().map_or(0, |(nodes, _, _)| nodes.len());
        // The width each group was drawn at last frame, so the collapse follows the text of the current language (English labels
        // are wider than Korean ones). A collapsed group keeps the width it had when it was last drawn open.
        let widths_id = egui::Id::new("slides-ribbon-widths");
        let mut widths: [f32; 6] =
            ui.ctx().data(|data| data.get_temp::<[f32; 6]>(widths_id)).unwrap_or([200.0, 150.0, 330.0, 190.0, 330.0, 150.0]);
        let collapsed = collapsed_groups(available, &widths, 90.0);
        let (family, size, bold, italic) = match &style {
            Some(s) => (s.font_family.clone(), format!("{}", s.font_size as f32 / EMU_PER_POINT), s.bold, s.italic),
            None => (theme_body_font(self.artifact.as_ref()), DEFAULT_BODY_POINTS.to_owned(), false, false),
        };
        let align = style.as_ref().map(|s| s.align.clone()).unwrap_or_default();

        slides_group(ui, "클립보드", collapsed[0], &mut widths[0], |ui| {
            ui.horizontal(|ui| {
                self.large_command(ui, "edit.paste", "paste-style", on("edit.paste"));
                ui.vertical(|ui| {
                    self.ribbon_command(ui, p, "edit.copy", "duplicate", on("edit.copy"));
                    self.ribbon_command(ui, p, "edit.copy_properties", "copy-style", on("edit.copy_properties"));
                    self.ribbon_command(ui, p, "edit.paste_properties", "paste-style", on("edit.paste_properties"));
                });
            });
        });
        slides_group(ui, "슬라이드", collapsed[1], &mut widths[1], |ui| {
            ui.horizontal(|ui| {
                self.large_command(ui, "add.slide", "add-slide", on("add.slide"));
                ui.vertical(|ui| {
                    self.ribbon_command(ui, p, "page.remove", "delete", on("page.remove"));
                    self.layout_menu(ui, on("slide.set_layout"));
                });
            });
        });
        slides_group(ui, "글꼴", collapsed[2], &mut widths[2], |ui| {
            ui.add_enabled_ui(text_on, |ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        let mut name = family.clone();
                        if let Some(chosen) = font_family_combo(ui, &mut name) {
                            self.text_change(text_target, "props.text_style", json!({ "font_family": chosen }));
                        }
                        let mut points = size.clone();
                        if let Some(chosen) = font_size_combo(ui, &mut points) {
                            self.text_change(text_target, "props.text_style", json!({ "font_size": chosen }));
                        }
                    });
                    ui.horizontal(|ui| {
                        // No underline or strikethrough button: the model keeps them on the runs only, so a button could not show
                        // or clear them. Bold and italic are on the shape's style, which the button reads.
                        for (key, icon, label, selected) in [("bold", "bold", "굵게", bold), ("italic", "italic", "기울임", italic)] {
                            if super::widgets::button(ui, icon, label, Some(selected), false).clicked() {
                                self.text_change(text_target, "props.text_style", json!({ (key): !selected }));
                            }
                        }
                        if let Some(Some(chosen)) = colour_split_button(ui, "text-color", "글꼴 색", false, None, PALETTE) {
                            self.text_change(text_target, "props.text_style", json!({ "color": hex(chosen) }));
                        }
                    });
                });
            });
        });
        slides_group(ui, "단락", collapsed[3], &mut widths[3], |ui| {
            ui.add_enabled_ui(paragraph_on, |ui| {
                ui.horizontal(|ui| {
                    for (value, icon, label) in [
                        ("left", "text-align-left", "왼쪽 맞춤"),
                        ("center", "text-align-center", "가운데 맞춤"),
                        ("right", "text-align-right", "오른쪽 맞춤"),
                        ("justify", "text-align-justify", "양쪽 맞춤"),
                    ] {
                        if super::widgets::button(ui, icon, label, Some(align == value), false).clicked() {
                            self.text_change(text_target, "props.text_align", json!({ "align": value }));
                        }
                    }
                });
            });
        });
        slides_group(ui, "그리기", collapsed[4], &mut widths[4], |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(on("add.rect"), |ui| {
                    // The shape gallery: the main action adds a rectangle, and each menu item adds the kind it names.
                    if let Some(action) = split_button(ui, "tool-rect", "도형", false, &["사각형", "타원", "선", "텍스트 상자"]) {
                        let id = match action {
                            SplitAction::Main => "add.rect",
                            SplitAction::Menu(index) => ["add.rect", "add.oval", "add.line", "add.text"][index],
                        };
                        self.invoke_ui(id, json!({}));
                    }
                });
                ui.vertical(|ui| {
                    ui.menu_button(crate::i18n::tr("정렬"), |ui| {
                        self.menu_item(ui, "맨 앞으로 가져오기", "edit.order_front", json!({}), on("edit.order_front") && arranging);
                        self.menu_item(ui, "앞으로 가져오기", "edit.order_forward", json!({}), on("edit.order_forward") && arranging);
                        self.menu_item(ui, "뒤로 보내기", "edit.order_backward", json!({}), on("edit.order_backward") && arranging);
                        self.menu_item(ui, "맨 뒤로 보내기", "edit.order_back", json!({}), on("edit.order_back") && arranging);
                        ui.separator();
                        ui.menu_button(crate::i18n::tr("맞춤"), |ui| {
                            let edges = [
                                ("left", "왼쪽 맞춤"),
                                ("h-center", "가운데 맞춤"),
                                ("right", "오른쪽 맞춤"),
                                ("top", "위쪽 맞춤"),
                                ("v-center", "중간 맞춤"),
                                ("bottom", "아래쪽 맞춤"),
                            ];
                            for (edge, label) in edges {
                                self.menu_item(ui, label, "props.align", json!({ "edge": edge }), on("props.align") && siblings >= 2);
                            }
                        });
                        ui.menu_button(crate::i18n::tr("분배"), |ui| {
                            self.menu_item(ui, "가로 균등 분배", "props.distribute", json!({ "axis": "h" }), on("props.distribute") && siblings >= 3);
                            self.menu_item(ui, "세로 균등 분배", "props.distribute", json!({ "axis": "v" }), on("props.distribute") && siblings >= 3);
                        });
                        ui.menu_button(crate::i18n::tr("회전"), |ui| {
                            self.menu_item(ui, "오른쪽으로 90도 회전", "props.rotate_right", json!({}), on("props.rotate_right") && arranging);
                            self.menu_item(ui, "왼쪽으로 90도 회전", "props.rotate_left", json!({}), on("props.rotate_left") && arranging);
                            self.menu_item(ui, "좌우 대칭", "props.flip_horizontal", json!({}), on("props.flip_horizontal") && arranging);
                            self.menu_item(ui, "상하 대칭", "props.flip_vertical", json!({}), on("props.flip_vertical") && arranging);
                        });
                    });
                    ui.add_enabled_ui(on("props.fill") && arranging, |ui| {
                        match colour_split_button(ui, "fill-solid", "도형 채우기", false, None, PALETTE) {
                            Some(Some(chosen)) => self.invoke_ui("props.fill", json!({ "color": hex(chosen) })),
                            Some(None) => self.invoke_ui("props.fill_remove", json!({})),
                            None => {}
                        }
                    });
                    ui.add_enabled_ui(on("props.stroke") && arranging, |ui| {
                        match colour_split_button(ui, "tool-pen", "도형 윤곽선", false, None, PALETTE) {
                            Some(Some(chosen)) => self.invoke_ui("props.stroke", json!({ "color": hex(chosen) })),
                            Some(None) => self.invoke_ui("props.stroke_remove", json!({})),
                            None => {}
                        }
                    });
                });
            });
        });
        slides_group(ui, "편집", collapsed[5], &mut widths[5], |ui| {
            ui.vertical(|ui| {
                self.ribbon_command(ui, p, "layer.find", "search", on("layer.find"));
                self.ribbon_command(ui, p, "text.replace_all", "text-style", on("text.replace_all"));
            });
        });
        ui.ctx().data_mut(|data| data.insert_temp(widths_id, widths));
    }
}
