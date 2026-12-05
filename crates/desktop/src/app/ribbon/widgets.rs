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

fn button(ui: &mut Ui, icon: &str, label: &str, selected: bool, large: bool) -> Response {
    let p = theme::ribbon_palette(ui.ctx());
    let label = crate::i18n::tr(label);
    let font = theme::font(theme::Type::Body);
    let width = if large { 76.0 } else {
        ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), p.ink).size().x) + 27.0
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, if large { 64.0 } else { 21.0 }), egui::Sense::click());
    if selected || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, theme::RADIUS_SMALL, if selected { p.accent_soft } else { p.surface_2 });
    }
    let ink = if ui.is_enabled() { p.ink } else { p.ink_3 };
    let icon_size = if large { 24.0 } else { 16.0 };
    let center = if large { egui::pos2(rect.center().x, rect.top() + 15.0) } else { egui::pos2(rect.left() + 10.0, rect.center().y) };
    icons::paint(ui, egui::Rect::from_center_size(center, Vec2::splat(icon_size)), icon, ink);
    let (pos, align) = if large { (egui::pos2(rect.center().x, rect.top() + 31.0), Align2::CENTER_TOP) } else { (egui::pos2(rect.left() + 22.0, rect.center().y), Align2::LEFT_CENTER) };
    ui.painter().text(pos, align, label.as_ref(), font, ink);
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), selected, label.as_ref()));
    crate::ui_record::note(ui, label.as_ref(), &response);
    response
}

pub fn large_button(ui: &mut Ui, icon: &str, label: &str, selected: bool) -> Response { button(ui, icon, label, selected, true) }
pub fn small_button(ui: &mut Ui, icon: &str, label: &str, selected: bool) -> Response { button(ui, icon, label, selected, false) }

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
    crate::ui_record::note(ui, record, &response);
    response
}

pub fn icon_button(ui: &mut Ui, icon: &str, label: &str, selected: bool) -> Response {
    let p = theme::ribbon_palette(ui.ctx());
    let label = crate::i18n::tr(label);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(24.0), egui::Sense::click());
    if selected || response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, theme::RADIUS_SMALL, if selected { p.accent_soft } else { p.surface_2 });
    }
    icons::paint(ui, egui::Rect::from_center_size(rect.center(), Vec2::splat(16.0)), icon, if ui.is_enabled() { p.ink } else { p.ink_3 });
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), selected, label.as_ref()));
    crate::ui_record::note(ui, label.as_ref(), &response);
    response.on_hover_text(label)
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

/// Edits the filter in `value`; returns a selected family, or a typed family on Enter.
pub fn font_family_combo(ui: &mut Ui, value: &mut String) -> Option<String> {
    let mut result = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let input = ui.add(egui::TextEdit::singleline(value).desired_width(125.0));
        crate::ui_record::note(ui, "글꼴", &input);
        if input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !value.trim().is_empty() { result = Some(value.trim().to_owned()); }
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
    });
    result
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
        let input = ui.add(egui::TextEdit::singleline(value).desired_width(40.0));
        crate::ui_record::note(ui, "글꼴 크기", &input);
        if input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) { result = parse_font_size(value); }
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

fn hex_color(text: &str) -> Option<Color32> {
    let text = text.trim().strip_prefix('#').unwrap_or(text.trim());
    if text.len() != 6 || !text.is_ascii() { return None; }
    let n = u32::from_str_radix(text, 16).ok()?;
    Some(Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8))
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
                let response = ui.add(egui::Button::new("").fill(color).min_size(Vec2::splat(18.0))).on_hover_text(format!("#{:02X}{:02X}{:02X}", color.r(), color.g(), color.b()));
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
                    let apply = ui.button("OK").clicked() || (input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                    if apply { if let Some(color) = hex_color(&hex) { result = Some(Some(color)); ui.close(); } }
                });
                ui.ctx().data_mut(|data| data.insert_temp(hex_id, hex));
            }
        });
    });
    result
}
