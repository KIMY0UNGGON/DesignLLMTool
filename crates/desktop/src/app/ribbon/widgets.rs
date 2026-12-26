//! Reusable ribbon controls. Callers own command dispatch and selected values.
#![allow(dead_code)]

use std::sync::OnceLock;
use eframe::egui::{self, Align2, Color32, FontFamily, FontId, Id, Response, RichText, Ui, Vec2};
use crate::{icons, theme};

pub struct RibbonGroup<'a> { pub label: &'a str }

impl RibbonGroup<'_> {
    pub fn show<R>(&self, ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
        let p = theme::ribbon_palette(ui.ctx());
        let group = ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let contents = ui.allocate_ui_with_layout(egui::vec2(0.0, 92.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_min_height(92.0);
                ui.set_max_width(10_000.0);
                add(ui)
            });
            let width = contents.response.rect.width().max(ui.fonts_mut(|f| f.layout_no_wrap(self.label.to_owned(), theme::font(theme::Type::Body), p.ink_3).size().x));
            let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 20.0), egui::Sense::hover());
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, self.label, theme::font(theme::Type::Body), p.ink_3);
            #[cfg(test)]
            ui.ctx().data_mut(|data| {
                let id = Id::new("workbook-ribbon-groups-test");
                let mut groups = data.get_temp::<Vec<(egui::Rect, egui::Rect)>>(id).unwrap_or_default();
                groups.push((contents.response.rect, rect));
                data.insert_temp(id, groups);
            });
            contents.inner
        });
        let rect = group.response.rect;
        ui.painter().vline(rect.right() + 3.0, rect.y_range(), egui::Stroke::new(theme::hairline(ui.ctx()), p.line));
        ui.add_space(6.0);
        group
    }
}

fn office_hint(ui: &Ui, icon: &str, label: &str) -> (String, String) {
    use designllm_contracts::ArtifactKind;
    let kind = ui.data(|d| d.get_temp::<ArtifactKind>(Id::new("ribbon-kind")));
    let hangul = matches!(kind, Some(ArtifactKind::Hwp | ArtifactKind::Hwpx));
    let mut text = crate::i18n::tr(label).into_owned();
    if !hangul && kind != Some(ArtifactKind::Docx) { return (text.clone(), text); }
    let key = match icon {
        "bold" => "Ctrl+B", "italic" => "Ctrl+I", "underline" => "Ctrl+U",
        "text-align-center" => if hangul { "Ctrl+Shift+C" } else { "Ctrl+E" },
        "text-align-left" => if hangul { "Ctrl+Shift+L" } else { "Ctrl+L" },
        "text-align-right" => if hangul { "Ctrl+Shift+R" } else { "Ctrl+R" },
        "text-align-justify" => if hangul { "Ctrl+Shift+M" } else { "Ctrl+J" },
        "link" => if hangul { "Ctrl+K, H" } else { "Ctrl+K" },
        _ => match label {
            "각주" | "Footnote" | "각주 삽입" | "Insert Footnote" => if hangul { "Ctrl+N, N" } else { "Ctrl+Alt+F" },
            "미주" | "Endnote" | "미주 삽입" | "Insert Endnote" => if hangul { "Ctrl+N, E" } else { "Ctrl+Alt+D" },
            "페이지 나누기" | "쪽 나누기" | "Page Break" => "Ctrl+Enter",
            "서식 복사" => "Ctrl+Shift+C",
            "모양 복사" => "Alt+C",
            "기호" if hangul => "Ctrl+F10",
            _ => "",
        },
    };
    if !key.is_empty() { text.push_str("  "); text.push_str(key); }
    let reason = match label {
        "셀 병합" | "셀 합치기" | "Merge Cells" => "셀 두 개 이상을 선택하세요",
        "셀 분할" | "셀 나누기" | "Split Cell" | "Split Cells" => "셀 하나를 선택하세요",
        "행 높이" | "줄 높이" | "Row Height" => "한 행만 선택하세요",
        "상호 참조" | "Cross-reference" => "책갈피를 먼저 만드세요",
        "구역 나누기" => "구역을 나눌 본문 문단에 커서를 놓으세요",
        _ => "문서에서 적용할 위치를 선택하세요",
    };
    let disabled = format!("{text} · {}", crate::i18n::tr(reason));
    (text, disabled)
}

fn command_info(response: &Response, label: &str, selected: Option<bool>, hint: &(String, String)) {
    crate::widgets::control_info(response, label, egui::accesskit::Role::Button, selected);
    if !response.enabled() && hint.1 != label {
        crate::widgets::disabled_reason(response, &hint.1);
    } else if let Some((_, key)) = hint.0.split_once("  ") {
        response.ctx.accesskit_node_builder(response.id, |node| node.set_keyboard_shortcut(key));
    }
}

pub(super) fn button(ui: &mut Ui, icon: &str, label: &str, selected: Option<bool>, large: bool) -> Response {
    let p = theme::ribbon_palette(ui.ctx());
    let hint = office_hint(ui, icon, label);
    let label = crate::i18n::tr(label);
    let font = theme::font(theme::Type::Body);
    let measured = ui.painter().layout_no_wrap(label.to_string(), font.clone(), p.ink).size().x;
    let width = if large { 76.0_f32.max(measured + 10.0) } else { measured + 27.0 };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, if large { 64.0 } else { 21.0 }), egui::Sense::click());
    if selected == Some(true) || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, theme::RADIUS_SMALL, if selected == Some(true) { p.accent_soft } else { p.surface_2 });
    }
    let ink = if ui.is_enabled() { p.ink } else { p.ink_3 };
    let icon_size = if large { 24.0 } else { 16.0 };
    let center = if large { egui::pos2(rect.center().x, rect.top() + 15.0) } else { egui::pos2(rect.left() + 10.0, rect.center().y) };
    icons::paint(ui, egui::Rect::from_center_size(center, Vec2::splat(icon_size)), icon, ink);
    let (pos, align) = if large { (egui::pos2(rect.center().x, rect.top() + 31.0), Align2::CENTER_TOP) } else { (egui::pos2(rect.left() + 22.0, rect.center().y), Align2::LEFT_CENTER) };
    ui.painter().text(pos, align, label.as_ref(), font, ink);
    command_info(&response, &label, selected, &hint);
    crate::ui_record::note(ui, label.as_ref(), &response);
    crate::widgets::focus_ring(ui, &response, &p);
    response.on_hover_text(hint.0).on_disabled_hover_text(hint.1)
}

pub fn large_button(ui: &mut Ui, icon: &str, label: &str, selected: bool) -> Response { button(ui, icon, label, selected.then_some(true), true) }
pub fn small_button(ui: &mut Ui, icon: &str, label: &str, selected: bool) -> Response { button(ui, icon, label, selected.then_some(true), false) }

/// A ribbon tab. The selected one takes the strip colour with square bottom corners, so it joins the strip below.
pub fn ribbon_tab(ui: &mut Ui, label: &str, on: bool, record: &str) -> Response {
    let band = theme::band(ui.ctx());
    let ink = theme::palette(ui.ctx()).ink;
    let font = theme::font(if on { theme::Type::Strong } else { theme::Type::Body });
    let shown = crate::i18n::tr(label);
    let label_width = ui.painter().layout_no_wrap(shown.to_string(), font.clone(), ink).size().x;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(theme::SIDEBAR_TAB_PADDING_X * 2.0 + label_width, theme::SIDEBAR_TAB_HEIGHT), egui::Sense::click());
    if on {
        let corners = egui::CornerRadius { nw: theme::RADIUS_CONTROL, ne: theme::RADIUS_CONTROL, sw: 0, se: 0 };
        ui.painter().rect_filled(rect, corners, band.strip);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, theme::RADIUS_CONTROL, band.hover);
    }
    ui.painter().text(egui::pos2(rect.left() + theme::SIDEBAR_TAB_PADDING_X, rect.center().y), Align2::LEFT_CENTER, &shown, font, ink);
    crate::widgets::focus_ring(ui, &response, &theme::palette(ui.ctx()));
    crate::widgets::control_info(&response, &shown, egui::accesskit::Role::Tab, Some(on));
    crate::ui_record::note(ui, record, &response);
    response
}

pub fn icon_button(ui: &mut Ui, icon: &str, label: &str, selected: Option<bool>) -> Response {
    let p = theme::ribbon_palette(ui.ctx());
    let hint = office_hint(ui, icon, label);
    let label = crate::i18n::tr(label);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(24.0), egui::Sense::click());
    if selected == Some(true) || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, theme::RADIUS_SMALL, if selected == Some(true) { p.accent_soft } else { p.surface_2 });
    }
    icons::paint(ui, egui::Rect::from_center_size(rect.center(), Vec2::splat(16.0)), icon, if ui.is_enabled() { p.ink } else { p.ink_3 });
    command_info(&response, &label, selected, &hint);
    crate::ui_record::note(ui, label.as_ref(), &response);
    crate::widgets::focus_ring(ui, &response, &p);
    response.on_hover_text(hint.0).on_disabled_hover_text(hint.1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitAction { Main, Menu(usize) }

pub fn split_button(ui: &mut Ui, icon: &str, label: &str, selected: bool, items: &[&str]) -> Option<SplitAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        if small_button(ui, icon, label, selected).clicked() { action = Some(SplitAction::Main); }
        let arrow = crate::widgets::split_chevron(ui, &theme::ribbon_palette(ui.ctx()), label);
        egui::Popup::from_toggle_button_response(&arrow).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            for (i, item) in items.iter().enumerate() {
                if ui.button(crate::i18n::tr(item)).clicked() { action = Some(SplitAction::Menu(i)); ui.close(); }
            }
        });
    });
    action
}

pub fn large_split_button(ui: &mut Ui, icon: &str, label: &str, items: &[&str]) -> Option<SplitAction> {
    let mut action = None;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if large_button(ui, icon, label, false).clicked() { action = Some(SplitAction::Main); }
        let arrow = crate::widgets::split_chevron(ui, &theme::ribbon_palette(ui.ctx()), label);
        egui::Popup::from_toggle_button_response(&arrow).show(|ui| {
            for (i, item) in items.iter().enumerate() {
                if ui.button(crate::i18n::tr(item)).clicked() { action = Some(SplitAction::Menu(i)); ui.close(); }
            }
        });
    });
    action
}

fn system_fonts() -> &'static fontdb::Database {
    static FONTS: OnceLock<fontdb::Database> = OnceLock::new();
    FONTS.get_or_init(|| { let mut db = fontdb::Database::new(); db.load_system_fonts(); db })
}

/// Whether Word takes `family` for an East Asian font: one whose OS/2 code pages hold Japanese, Chinese or Korean
/// (`ulCodePageRange1` bits 17–21). Its 글꼴 box writes such a font to the East Asian slot as well; a Latin font leaves Korean
/// text its own face (bugs/docx-font-slots.md). The system's fonts are looked up first, then the bundled ones; a
/// family found in neither counts as East Asian when its name is written in Hangul or CJK.
pub fn east_asian_font(family: &str) -> bool {
    static BUNDLED: OnceLock<fontdb::Database> = OnceLock::new();
    let bundled = BUNDLED.get_or_init(|| {
        let mut db = fontdb::Database::new();
        if let Ok(dir) = designllm_render::bundled_font_directory() {
            db.load_fonts_dir(dir);
        }
        db
    });
    let families = [fontdb::Family::Name(family)];
    let query = fontdb::Query { families: &families, ..Default::default() };
    let pages = [system_fonts(), bundled]
        .into_iter()
        .find_map(|db| db.query(&query).and_then(|id| db.with_face_data(id, os2_code_pages)).flatten());
    match pages {
        Some(pages) => pages & (0b1_1111 << 17) != 0,
        None => family.chars().any(|c| matches!(c, '\u{1100}'..='\u{11FF}' | '\u{3040}'..='\u{30FF}' | '\u{3130}'..='\u{318F}' | '\u{4E00}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}' | '\u{FF00}'..='\u{FFEF}')),
    }
}

/// `ulCodePageRange1` of the face's OS/2 table (version 1 and later), from the font file or collection.
fn os2_code_pages(data: &[u8], index: u32) -> Option<u32> {
    let u16_at = |at: usize| data.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let u32_at = |at: usize| data.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let start = if data.get(0..4) == Some(b"ttcf".as_slice()) { u32_at(12 + 4 * index as usize)? as usize } else { 0 };
    let tables = u16_at(start + 4)? as usize;
    let record = (0..tables).map(|i| start + 12 + 16 * i).find(|&record| data.get(record..record + 4) == Some(b"OS/2".as_slice()))?;
    let table = u32_at(record + 8)? as usize;
    if u16_at(table)? < 1 {
        return None;
    }
    u32_at(table + 78)
}

fn font_names() -> &'static Vec<String> {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut names: Vec<_> = system_fonts().faces().flat_map(|face| face.families.iter().map(|(name, _)| name.clone())).collect();
        names.sort_by_key(|name| name.to_lowercase());
        names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        names.retain(|name| !name.eq_ignore_ascii_case("Pretendard"));
        names.insert(0, "Pretendard".to_owned());
        names
    })
}

fn preview_font(ui: &Ui, name: &str) -> FontId {
    if name == "Pretendard" { return theme::display_font(false, 13.0); }
    let key = format!("ribbon-font:{name}");
    let family = FontFamily::Name(key.clone().into());
    if ui.fonts(|fonts| fonts.families().contains(&family)) { return FontId::new(13.0, family); }
    let requested = Id::new(("ribbon-font-requested", &key));
    if !ui.ctx().data(|data| data.get_temp::<bool>(requested).unwrap_or(false)) {
        ui.ctx().data_mut(|data| data.insert_temp(requested, true));
        let families = [fontdb::Family::Name(name)];
        let query = fontdb::Query { families: &families, ..Default::default() };
        if let Some(data) = system_fonts().query(&query).and_then(|id| system_fonts().with_face_data(id, |bytes, index| {
            let mut data = egui::FontData::from_owned(bytes.to_vec()); data.index = index; data
        })) {
            ui.ctx().add_font(egui::epaint::text::FontInsert::new(&key, data, vec![egui::epaint::text::InsertFontFamily { family, priority: egui::epaint::text::FontPriority::Highest }]));
            ui.ctx().request_repaint();
        }
    }
    theme::display_font(false, 13.0)
}

fn commit_font_field(ui: &mut Ui, field: &Response, original: String, value: &mut String, valid: bool) -> bool {
    crate::widgets::disabled_reason(field, &crate::i18n::tr("문서에서 적용할 위치를 선택하세요"));
    let key = field.id.with("original");
    if field.gained_focus() { ui.data_mut(|d| d.insert_temp(key, original)); }
    if !valid && field.has_focus() {
        ui.colored_label(ui.visuals().error_fg_color, crate::i18n::tr("입력한 값과 필수 항목을 확인하세요"));
    }
    if !field.lost_focus() { return false; }
    let Some(before) = ui.data_mut(|d| d.remove_temp::<String>(key)) else { return false };
    if !valid || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        *value = before;
        return false;
    }
    *value != before
}

/// Edits the filter in `value`; returns a selected family, or a typed family on Enter.
pub fn font_family_combo(ui: &mut Ui, value: &mut String) -> Option<String> {
    font_family_field(ui, value, false).0
}

/// `font_family_combo`, with the id of its text field. `focus` puts the keyboard in the field.
pub fn font_family_field(ui: &mut Ui, value: &mut String, focus: bool) -> (Option<String>, egui::Id) {
    let mut result = None;
    let field = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let original = value.clone();
        let input = ui.add(egui::TextEdit::singleline(&mut *value).desired_width(125.0));
        if focus {
            input.request_focus();
            input.scroll_to_me(None);
        }
        crate::ui_record::note(ui, "글꼴", &input);
        crate::widgets::accessible_name(&input, &crate::i18n::tr("글꼴"));
        if commit_font_field(ui, &input, original, value, !value.trim().is_empty()) { result = Some(value.trim().to_owned()); }
        let arrow = crate::widgets::split_chevron(ui, &theme::ribbon_palette(ui.ctx()), "글꼴");
        let filter_id = arrow.id.with("filter");
        egui::Popup::from_toggle_button_response(&arrow).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            let mut filter = ui.ctx().data(|data| data.get_temp::<String>(filter_id).unwrap_or_default());
            ui.add(egui::TextEdit::singleline(&mut filter).hint_text(crate::i18n::tr("글꼴 검색")));
            ui.ctx().data_mut(|data| data.insert_temp(filter_id, filter.clone()));
            let filter = filter.to_lowercase();
            let matches: Vec<_> = font_names().iter().filter(|name| name.to_lowercase().contains(&filter)).collect();
            egui::ScrollArea::vertical().max_height(240.0).show_rows(ui, 22.0, matches.len(), |ui, range| {
                for name in &matches[range] {
                    let font = preview_font(ui, name);
                    if ui.button(RichText::new(*name).font(font)).clicked() { *value = (*name).clone(); result = Some((*name).clone()); ui.close(); }
                }
            });
        });
        input.id
    }).inner;
    (result, field)
}

pub const FONT_SIZES: [f32; 17] = [8.0, 9.0, 10.0, 10.5, 11.0, 12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 24.0, 26.0, 28.0, 36.0, 48.0, 72.0];
pub fn parse_font_size(text: &str) -> Option<f32> {
    let text = text.trim();
    let text = text.strip_suffix("pt").or_else(|| text.strip_suffix("PT")).unwrap_or(text).trim();
    text.parse::<f32>().ok().filter(|value| value.is_finite() && *value > 0.0 && *value <= 409.0)
}

pub fn font_size_combo(ui: &mut Ui, value: &mut String) -> Option<f32> {
    let mut result = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let original = value.clone();
        let input = ui.add(egui::TextEdit::singleline(&mut *value).desired_width(40.0));
        crate::ui_record::note(ui, "글꼴 크기", &input);
        crate::widgets::accessible_name(&input, &crate::i18n::tr("글꼴 크기"));
        let size = parse_font_size(value).filter(|size| *size >= 1.0);
        if commit_font_field(ui, &input, original, value, size.is_some()) { result = size; }
        let arrow = crate::widgets::split_chevron(ui, &theme::ribbon_palette(ui.ctx()), "글꼴 크기");
        egui::Popup::from_toggle_button_response(&arrow).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            egui::ScrollArea::vertical().max_height(240.0).show(ui, |ui| {
                for size in FONT_SIZES { if ui.button(size.to_string()).clicked() { *value = size.to_string(); result = Some(size); ui.close(); } }
            });
        });
    });
    result
}

/// Mixes an opaque base with white (positive) or black (negative), by 0..=1.
pub fn palette_tint(base: Color32, amount: f32) -> Color32 {
    let amount = amount.clamp(-1.0, 1.0);
    let channel = |c: u8| { let c = c as f32; (if amount >= 0.0 { c + (255.0 - c) * amount } else { c * (1.0 + amount) }).round() as u8 };
    Color32::from_rgb(channel(base.r()), channel(base.g()), channel(base.b()))
}

/// Returns `Some(None)` for no colour; the caller stores the last selected colour.
pub fn colour_split_button(ui: &mut Ui, icon: &str, label: &str, selected: bool, last: Option<Color32>, theme_colours: [Color32; 10]) -> Option<Option<Color32>> {
    colour_split_button_with(ui, icon, label, selected, last, theme_colours, true)
}

/// `colour_split_button`, with the "색 없음" (no colour) item only when `clear` is set. A document whose engine cannot clear a
/// colour (DOCX text takes #RRGGBB only) leaves it out, so no menu item does nothing.
pub fn colour_split_button_with(ui: &mut Ui, icon: &str, label: &str, selected: bool, last: Option<Color32>, theme_colours: [Color32; 10], clear: bool) -> Option<Option<Color32>> {
    const STANDARD: [Color32; 10] = [Color32::from_rgb(192,0,0), Color32::RED, Color32::from_rgb(255,192,0), Color32::YELLOW, Color32::from_rgb(146,208,80), Color32::from_rgb(0,176,80), Color32::from_rgb(0,176,240), Color32::from_rgb(0,112,192), Color32::from_rgb(0,32,96), Color32::from_rgb(112,48,160)];
    let mut result = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let main = small_button(ui, icon, label, selected);
        if let Some(color) = last { ui.painter().line_segment([egui::pos2(main.rect.left()+2.0, main.rect.bottom()-2.0), egui::pos2(main.rect.left()+18.0, main.rect.bottom()-2.0)], egui::Stroke::new(3.0, color)); }
        if main.clicked() { result = Some(last); }
        let arrow = crate::widgets::split_chevron(ui, &theme::ribbon_palette(ui.ctx()), label);
        let state_id = arrow.id.with("more-colours");
        egui::Popup::from_toggle_button_response(&arrow).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            let mut swatch = |ui: &mut Ui, color: Color32| {
                let hex = format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b());
                let response = ui.add(egui::Button::new("").fill(color).min_size(Vec2::splat(18.0))).on_hover_text(&hex);
                crate::widgets::accessible_name(&response, &hex);
                if response.clicked() { result = Some(Some(color)); ui.close(); }
            };
            ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
            for amount in [0.0, 0.8, 0.6, 0.4, -0.25, -0.5] {
                ui.horizontal(|ui| { for color in theme_colours { swatch(ui, palette_tint(color, amount)); } });
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| { for color in STANDARD { swatch(ui, color); } });
            if clear && ui.button(crate::i18n::tr("색 없음")).clicked() { result = Some(None); ui.close(); }
            let mut more = ui.ctx().data(|data| data.get_temp::<bool>(state_id).unwrap_or(false));
            if ui.button(crate::i18n::tr("다른 색")).clicked() { more = !more; ui.ctx().data_mut(|data| data.insert_temp(state_id, more)); }
            if more {
                let hex_id = state_id.with("hex");
                let mut hex = ui.ctx().data(|data| data.get_temp::<String>(hex_id).unwrap_or_default());
                ui.horizontal(|ui| {
                    let input = ui.add(egui::TextEdit::singleline(&mut hex).hint_text("#RRGGBB").desired_width(90.0));
                    crate::widgets::accessible_name(&input, "#RRGGBB");
                    let apply = ui.button("OK").clicked() || (input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                    if apply { if let Some(color) = crate::widgets::parse_hex(&hex) { result = Some(Some(color)); ui.close(); } }
                });
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) { hex.clear(); }
                if !hex.is_empty() && crate::widgets::parse_hex(&hex).is_none() {
                    ui.colored_label(ui.visuals().error_fg_color, crate::i18n::tr("색상은 #RRGGBB 형식으로 입력하세요"));
                }
                ui.ctx().data_mut(|data| data.insert_temp(hex_id, hex));
            }
        });
    });
    result
}

#[cfg(test)]
mod audit_tests {
    use super::*;
    use designllm_contracts::ArtifactKind;

    #[test]
    fn english_ribbon_measures_labels_and_uses_document_shortcuts() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for label in ["Table of Contents", "Cross-reference", "Insert Footnote", "Track Changes"] {
                    let measured = ui.painter().layout_no_wrap(label.into(), theme::font(theme::Type::Body), Color32::BLACK).size().x;
                    assert!(large_button(ui, "link", label, false).rect.width() >= measured);
                }
                for (kind, key) in [(ArtifactKind::Docx, "Ctrl+E"), (ArtifactKind::Hwp, "Ctrl+Shift+C"), (ArtifactKind::Hwpx, "Ctrl+Shift+C")] {
                    ui.data_mut(|d| d.insert_temp(Id::new("ribbon-kind"), kind));
                    assert!(office_hint(ui, "text-align-center", "가운데 맞춤").0.contains(key));
                    assert!(office_hint(ui, "grid-span", "셀 병합").1.contains("두 개"));
                }
            });
        });
    }
}
