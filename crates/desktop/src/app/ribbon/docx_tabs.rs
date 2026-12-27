//! The Word tabs after Home (a DOCX artifact): 삽입, 디자인, 레이아웃, 참조, 검토 and 보기, in Word's groups and Korean labels,
//! and the dialogs their buttons open. Each control sends a command that the DOCX engine runs; a Word command the engine has no
//! operation for is not drawn (docs/office/word-ribbon-map.md lists them).

use super::docx::{docx_state, group, DocxState};
use super::widgets::{large_button, small_button};
use super::*;
use crate::app::doc_tree::find_paragraph_in_flow;
use designllm_contracts::{ArtifactBody, Feature, FlowBlock, FlowDocument, PageSetup, Paragraph, StoryKind, Style, EMU_PER_MM, EMU_PER_PT};
use egui::Id;
use serde_json::json;

/// Every command id the Word tabs after Home draw.
#[cfg(test)]
pub(super) const DOCX_TAB_COMMANDS: &[&str] = &[
    "add.page_break", "add.table", "add.image", "doc.header_footer", "text.replace", "doc.theme_fonts", "doc.page_setup",
    "doc.section_break", "doc.column_break", "doc.paragraph_format", "doc.update_fields", "doc.footnote", "doc.endnote", "doc.bookmark", "doc.cross_reference", "doc.caption", "doc.text_box", "doc.shape", "view.zoom_out", "view.zoom_in",
    "view.zoom_100", "view.zoom_fit", "doc.track_changes", "doc.comment", "doc.comment_delete", "doc.comment_reply", "doc.comment_done", "doc.toc", "doc.revisions", "doc.revision", "doc.revision_previous", "doc.revision_next", "doc.hyperlink",
];

/// Word's margin gallery: name and top, bottom, left, right in mm (the en-US gallery's inch values).
pub(super) const MARGINS: [(&str, [f64; 4]); 5] = [
    ("보통", [25.4, 25.4, 25.4, 25.4]),
    ("좁게", [12.7, 12.7, 12.7, 12.7]),
    ("중간", [25.4, 25.4, 19.05, 19.05]),
    ("넓게", [25.4, 25.4, 50.8, 50.8]),
    ("Office 2003 기본값", [25.4, 25.4, 31.75, 31.75]),
];

/// Word's paper size list: name, width and height in mm (portrait).
pub(super) const PAPER: [(&str, f64, f64); 8] = [
    ("Letter", 215.9, 279.4),
    ("Legal", 215.9, 355.6),
    ("Executive", 184.15, 266.7),
    ("A3", 297.0, 420.0),
    ("A4", 210.0, 297.0),
    ("A5", 148.0, 210.0),
    ("B4 (JIS)", 257.0, 364.0),
    ("B5 (JIS)", 182.0, 257.0),
];

/// Word's 기호 gallery (the default recent symbols) and the marks Korean documents use most.
const SYMBOLS: [&str; 30] = [
    "€", "£", "¥", "©", "®", "™", "±", "≠", "≤", "≥", "÷", "×", "∞", "µ", "α", "β", "π", "Ω", "∑", "☺", "※", "○", "●", "□", "■",
    "☆", "★", "→", "←", "·",
];

pub(super) fn symbol_menu(ui: &mut Ui, symbols: &[&str], focus: bool, mut insert: impl FnMut(&str)) {
    let button = large_button(ui, "more", "기호", false);
    if focus {
        super::hangul::open_menu_for_key(&button);
    }
    egui::Popup::menu(&button).show(|ui| {
        egui::Grid::new("document-symbols").spacing(egui::vec2(2.0, 2.0)).show(ui, |ui| {
            for (index, &symbol) in symbols.iter().enumerate() {
                let item = ui.add_sized([26.0, 26.0], egui::Button::new(symbol));
                crate::ui_record::note(ui, symbol, &item);
                if index == 0 && focus {
                    super::hangul::focus_menu_item(&item);
                }
                if item.clicked() {
                    insert(symbol);
                    ui.close();
                }
                if index % 10 == 9 {
                    ui.end_row();
                }
            }
        });
    });
}

/// Word's theme font pairs (Design > Fonts): name, heading font, body font.
const THEME_FONTS: [(&str, &str, &str); 6] = [
    ("Office", "맑은 고딕", "맑은 고딕"),
    ("Office 2007 - 2010", "Cambria", "Calibri"),
    ("Calibri", "Calibri", "Calibri"),
    ("Arial", "Arial", "Arial"),
    ("Times New Roman", "Times New Roman", "Times New Roman"),
    ("바탕", "바탕", "바탕"),
];

/// Word's watermark gallery (디자인 > 워터마크, Word 16 Korean, record 435): its categories and entries, each with the string it
/// writes and whether it is the horizontal one. 대외비 writes 기밀, as Word's entries do.
/// Word's 페이지 색 standard colours (the Office 표준 색 row), in its order (record 436).
const PAGE_COLORS: [(&str, &str); 10] = [
    ("C00000", "진한 빨강"),
    ("FF0000", "빨강"),
    ("FFC000", "주황"),
    ("FFFF00", "노랑"),
    ("92D050", "연한 녹색"),
    ("00B050", "녹색"),
    ("00B0F0", "연한 파랑"),
    ("0070C0", "파랑"),
    ("002060", "진한 파랑"),
    ("7030A0", "자주"),
];

fn hex_color(hex: &str) -> egui::Color32 {
    let byte = |k: usize| u8::from_str_radix(&hex[k..k + 2], 16).unwrap_or(0);
    egui::Color32::from_rgb(byte(0), byte(2), byte(4))
}

/// Word's 페이지 테두리 widths in eighths of a point, as its dialog lists them (record 437).
const BORDER_WIDTHS: [(u32, &str); 9] = [(2, "¼ pt"), (4, "½ pt"), (6, "¾ pt"), (8, "1 pt"), (12, "1½ pt"), (18, "2¼ pt"), (24, "3 pt"), (36, "4½ pt"), (48, "6 pt")];

type Watermark = (&'static str, &'static str, bool);
const WATERMARKS: [(&str, &[Watermark]); 3] = [
    ("기밀", &[("대외비 1", "기밀", false), ("대외비 2", "기밀", true), ("복사 금지 1", "복사 금지", false), ("복사 금지 2", "복사 금지", true)]),
    ("부인", &[("초안 1", "초안", false), ("초안 2", "초안", true), ("예제 1", "예제", false), ("예제 2", "예제", true)]),
    ("긴급", &[("급함 1", "급함", false), ("급함 2", "급함", true), ("긴급 1", "긴급", false), ("긴급 2", "긴급", true)]),
];

/// A label in the window's language where the Korean word has another English meaning in the shared table (가로, 세로).
pub(super) fn word_label(korean: &'static str, english: &'static str) -> &'static str {
    if crate::i18n::language() == crate::i18n::Language::English { english } else { korean }
}

/// The dialogs the Word tabs open. One is open at a time, for the work it was opened on.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum DocxDialog {
    Table { rows: u32, columns: u32 },
    Margins { top: f64, bottom: f64, left: f64, right: f64 },
    PaperSize { width: f64, height: f64 },
    Footnote { text: String },
    Endnote { text: String },
    Bookmark { name: String },
    CrossReference { bookmark: String, hyperlink: bool },
    /// `number_format`: a `doc.caption` number format, empty for the format of the label's captions.
    Caption { label: String, title: String, above: bool, exclude_label: bool, number_format: &'static str },
    /// `wrap`: the `doc.text_box` wrap (`inline`, `square`, `top_and_bottom`, `behind`, `in_front`).
    TextBox { text: String, wrap: &'static str },
    Comment { text: String },
    /// A reply to the comment `comment_id`; `on` is that comment's line, shown above the text.
    CommentReply { comment_id: String, on: String, text: String },
    Hyperlink { url: String, tooltip: String },
    HeaderFooter { footer: bool, kind: StoryKind, text: String },
    NoteText { id: String, start: u32, end: u32, text: String },
    ModifyStyle { name: String, family: String, size: String, bold: bool, italic: bool },
    WordCount,
    /// The size in mm of the picture `image_id` (HWPX).
    PictureSize { image_id: String, width: f64, height: f64 },
    /// 셀 나누기 of the caret's cell (HWP and HWPX).
    SplitCell { rows: u32, columns: u32 },
}

/// The dialogs a key opens (`native_keys`), each empty, with the keyboard in its first field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) enum NativeDialog {
    Hyperlink,
    Footnote,
    Endnote,
    Comment,
}

impl NativeDialog {
    /// The command the dialog's 확인 sends.
    pub(in crate::app) fn command(self) -> &'static str {
        match self {
            Self::Hyperlink => "doc.hyperlink",
            Self::Footnote => "doc.footnote",
            Self::Endnote => "doc.endnote",
            Self::Comment => "doc.comment",
        }
    }
}

pub(in crate::app) fn open_native_dialog(ctx: &egui::Context, dialog: NativeDialog) {
    let text = String::new();
    open_dialog(ctx, match dialog {
        NativeDialog::Hyperlink => DocxDialog::Hyperlink { url: text.clone(), tooltip: text },
        NativeDialog::Footnote => DocxDialog::Footnote { text },
        NativeDialog::Endnote => DocxDialog::Endnote { text },
        NativeDialog::Comment => DocxDialog::Comment { text },
    });
    ctx.data_mut(|data| data.insert_temp(Id::new((DIALOG, "focus")), true));
}

/// Opens Hangul's 셀 나누기: two columns, the number of rows as it is.
pub(in crate::app) fn open_split_dialog(ctx: &egui::Context) {
    open_dialog(ctx, DocxDialog::SplitCell { rows: 1, columns: 2 });
}

/// Puts the keyboard in `field`, the first one of a dialog a key opened, once.
fn focus_first_field(ui: &Ui, field: &egui::Response) {
    if ui.ctx().data_mut(|data| data.remove_temp::<bool>(Id::new((DIALOG, "focus")))) == Some(true) {
        field.request_focus();
    }
}

/// Whether a dialog of the Word and Hangul tabs is open.
pub(in crate::app) fn dialog_open(ctx: &egui::Context) -> bool {
    open_docx_dialog(ctx).is_some()
}

impl DocxDialog {
    pub(super) fn modify_style(name: &str, style: &Style) -> Self {
        Self::ModifyStyle {
            name: name.to_owned(),
            family: style.font_family.clone(),
            size: format!("{}", style.font_size as f32 / EMU_PER_PT as f32),
            bold: style.bold,
            italic: style.italic,
        }
    }

    fn title(&self) -> &'static str {
        match self {
            Self::Table { .. } => "표 삽입",
            Self::Margins { .. } => "사용자 지정 여백",
            Self::PaperSize { .. } => "기타 용지 크기",
            Self::NoteText { .. } => word_label("주석 편집", "Edit note"),
            Self::Footnote { .. } => "각주 삽입",
            Self::Endnote { .. } => "미주 삽입",
            Self::Bookmark { .. } => "책갈피",
            Self::CrossReference { .. } => "상호 참조",
            Self::Caption { .. } => "캡션 삽입",
            Self::TextBox { .. } => "텍스트 상자",
            Self::Comment { .. } => "새 메모",
            Self::CommentReply { .. } => "메모 회신",
            Self::Hyperlink { .. } => "링크 삽입",
            Self::HeaderFooter { footer: false, .. } => "머리글 편집",
            Self::HeaderFooter { footer: true, .. } => "바닥글 편집",
            Self::ModifyStyle { .. } => "스타일 수정",
            Self::WordCount => "단어 개수",
            Self::PictureSize { .. } => "그림 크기",
            Self::SplitCell { .. } => "셀 나누기",
        }
    }

    /// The title in an HWP or HWPX document, in Hangul's words.
    fn hangul_title(&self) -> &'static str {
        match self {
            Self::TextBox { .. } => "글상자",
            Self::Hyperlink { .. } => "하이퍼링크",
            Self::HeaderFooter { footer: false, kind: StoryKind::Default, .. } => "머리말",
            Self::HeaderFooter { footer: true, kind: StoryKind::Default, .. } => "꼬리말",
            Self::HeaderFooter { footer: false, kind: StoryKind::Even, .. } => "짝수 쪽 머리말",
            Self::HeaderFooter { footer: true, kind: StoryKind::Even, .. } => "짝수 쪽 꼬리말",
            Self::HeaderFooter { footer: false, kind: StoryKind::First, .. } => "첫 쪽 머리말",
            Self::HeaderFooter { footer: true, kind: StoryKind::First, .. } => "첫 쪽 꼬리말",
            _ => self.title(),
        }
    }
}

const DIALOG: &str = "docx-ribbon-dialog";

/// Opens `dialog` for the work open now.
pub(super) fn open_dialog(ctx: &egui::Context, dialog: DocxDialog) {
    let previous = ctx.memory(|m| m.focused());
    ctx.data_mut(|data| {
        data.insert_temp(Id::new((DIALOG, "focus")), true);
        data.insert_temp(Id::new((DIALOG, "previous")), previous);
        data.insert_temp(Id::new((DIALOG, "ime")), false);
        data.insert_temp(Id::new((DIALOG, "linked")), false);
        data.insert_temp(Id::new((DIALOG, "clear")), false);
        data.insert_temp(Id::new(DIALOG), dialog);
    });
}

/// The dialog open now, if any.
pub(super) fn open_docx_dialog(ctx: &egui::Context) -> Option<DocxDialog> {
    ctx.data(|data| data.get_temp::<DocxDialog>(Id::new(DIALOG)))
}

fn close_dialog(ctx: &egui::Context) {
    ctx.data_mut(|data| data.remove::<DocxDialog>(Id::new(DIALOG)));
}

/// The text of every paragraph, in reading order, in sections and table cells.
fn paragraphs(flow: &FlowDocument) -> Vec<&Paragraph> {
    fn walk<'a>(block: &'a FlowBlock, out: &mut Vec<&'a Paragraph>) {
        match block {
            FlowBlock::Paragraph(paragraph) => out.push(paragraph),
            FlowBlock::Table(table) => table.rows.iter().flatten().flat_map(|cell| &cell.blocks).for_each(|child| walk(child, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    flow.sections.iter().flat_map(|section| &section.blocks).for_each(|block| walk(block, &mut out));
    out
}

/// Word's 단어 개수 statistics of the document: words (runs of non-space characters), characters without and with spaces,
/// and paragraphs that hold text. Page breaks and inline objects are not counted.
pub(super) fn word_count(flow: &FlowDocument) -> [usize; 4] {
    let mut counts = [0; 4];
    for paragraph in paragraphs(flow) {
        let text: String = designllm_flow::LogicalParagraph::new(paragraph)
            .text
            .chars()
            .filter(|c| *c != '\u{FFFC}' && *c != '\u{000C}')
            .collect();
        if text.trim().is_empty() {
            continue;
        }
        counts[0] += text.split_whitespace().count();
        counts[1] += text.chars().filter(|c| !c.is_whitespace()).count();
        counts[2] += text.chars().count();
        counts[3] += 1;
    }
    counts
}

/// The civil date (year, month, day, weekday with Sunday 0) of a day count since 1970-01-01.
fn civil_date(days: i64) -> (i64, u32, u32, usize) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day, (days + 4).rem_euclid(7) as usize)
}

/// Today's date in the formats of Word's 날짜 및 시간 list (ko-KR).
pub(super) fn date_formats(days: i64) -> Vec<String> {
    let (year, month, day, weekday) = civil_date(days);
    let weekday = ["일", "월", "화", "수", "목", "금", "토"][weekday];
    vec![
        format!("{year}-{month:02}-{day:02}"),
        format!("{year}년 {month}월 {day}일 {weekday}요일"),
        format!("{year}년 {month}월 {day}일"),
        format!("{:02}-{month:02}-{day:02}", year.rem_euclid(100)),
        format!("{year}. {month}. {day}."),
    ]
}

/// The section of the caret's paragraph and its index.
fn caret_section<'a>(flow: &'a FlowDocument, state: &DocxState) -> Option<(usize, &'a PageSetup)> {
    let caret = state.caret.as_deref()?;
    flow.sections.iter().enumerate().find_map(|(index, section)| {
        section.blocks.iter().any(|block| find_paragraph_in_flow(block, caret).is_some()).then_some((index, &section.setup))
    })
}

pub(super) fn mm(emu: i64) -> f64 {
    emu as f64 / EMU_PER_MM as f64
}

/// The document's comments as the engine lists them (`docx.comments`): id, author, date, the text they are on, and their text.
fn comments_of(artifact: Option<&designllm_contracts::Artifact>) -> Vec<serde_json::Value> {
    artifact
        .and_then(|artifact| artifact.native.as_ref())
        .and_then(|native| native.preserved.get(designllm_contracts::DOCX_COMMENTS_KEY))
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Whether the comment is marked 완료.
fn comment_done(comment: &serde_json::Value) -> bool {
    comment.get("done").and_then(serde_json::Value::as_bool).unwrap_or(false)
}

/// Whether the comment starts a thread: Word's 회신 and 완료 act on a thread, whose replies name their `parent`.
fn starts_thread(comment: &serde_json::Value) -> bool {
    comment.get("parent").is_none_or(serde_json::Value::is_null)
}

/// One comment's line in the 메모 lists: author · date, the text it is on, and its text. A reply is indented under its comment.
fn comment_line(comment: &serde_json::Value) -> String {
    let field = |key: &str| comment.get(key).and_then(serde_json::Value::as_str).unwrap_or_default();
    let date = field("date").get(..10).unwrap_or_default();
    let short = |text: &str, n: usize| {
        let text = text.replace('\n', " ");
        if text.chars().count() > n { format!("{}…", text.chars().take(n).collect::<String>()) } else { text }
    };
    if !starts_thread(comment) {
        return format!("      {} · {date}  {}", field("author"), short(field("text"), 40));
    }
    let done = if comment_done(comment) { format!(" · {}", word_label("완료", "Done")) } else { String::new() };
    format!("{} · {date}{done}  “{}”  {}", field("author"), short(field("anchor"), 16), short(field("text"), 40))
}

/// Whether two lengths in mm are the same to Word's displayed precision.
pub(super) fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.3
}

impl DesktopApp {
    /// The window's DOCX state and the caret section's page setup.
    pub(super) fn word_state(&self) -> (DocxState, Option<(usize, PageSetup)>) {
        let selection = self.context.as_ref().and_then(|c| c.selection.text_range.clone());
        match self.artifact.as_ref().map(|artifact| &artifact.body) {
            Some(ArtifactBody::Flow(flow)) => {
                let state = docx_state(flow, selection.as_ref());
                let section = caret_section(flow, &state).map(|(index, setup)| (index, setup.clone()));
                (state, section)
            }
            _ => (DocxState::default(), None),
        }
    }

    /// Whether `id` runs in this window now (the ribbon's work is current and the command is on for its kind).
    pub(super) fn word_live(&self, id: &str) -> bool {
        self.ribbon_ready() && self.command_enabled_for_current_kind(id)
    }

    /// Insert: 페이지, 표, 일러스트레이션, 머리글/바닥글, 텍스트, 기호.
    pub(super) fn docx_insert(&mut self, ui: &mut Ui, _p: &theme::Palette, available: f32) {
        let (state, _) = self.word_state();
        let text_on = self.feature_write_supported(Feature::Text);
        let break_on = self.word_live("add.page_break") && text_on;
        let table_on = self.word_live("add.table") && self.feature_write_supported(Feature::Tables);
        let image_on = self.word_live("add.image") && self.feature_write_supported(Feature::Images);
        let story_on = self.word_live("doc.header_footer");
        let insert_on = self.word_live("text.replace") && state.caret.is_some() && text_on;
        let comment_on = self.word_live("doc.comment") && state.caret.is_some() && text_on;
        let link_on = self.word_live("doc.hyperlink") && state.caret.is_some() && text_on;
        let mark_at = state.caret.is_some() && text_on;
        let bookmark_on = self.word_live("doc.bookmark") && mark_at;
        let bookmarks = self.docx_bookmarks();
        let cross_on = self.word_live("doc.cross_reference") && mark_at && !bookmarks.is_empty();
        // With Track Changes on the text box is a tracked insertion (record 425).
        let text_box_on = self.word_live("doc.text_box") && mark_at;
        let shape_on = self.word_live("doc.shape") && mark_at && !self.docx_tracking();
        let collapsed = collapsed_groups(available, &[170.0, 80.0, 80.0, 200.0, 70.0, 250.0, 100.0, 80.0], 90.0);
        group(ui, "페이지", collapsed[0], |ui| {
            ui.add_enabled_ui(break_on, |ui| {
                ui.horizontal(|ui| {
                    if large_button(ui, "page-add", "빈 페이지", false).clicked() {
                        self.invoke_ui("add.page_break", json!({ "blank": true }));
                    }
                    if large_button(ui, "ins-paragraph", "페이지 나누기", false).clicked() {
                        self.invoke_ui("add.page_break", json!({}));
                    }
                });
            });
        });
        group(ui, "표", collapsed[1], |ui| {
            ui.add_enabled_ui(table_on, |ui| {
                let button = large_button(ui, "ins-table", "표", false);
                egui::Popup::menu(&button).show(|ui| {
                    if let Some((rows, columns)) = table_grid(ui) {
                        self.invoke_ui("add.table", json!({ "rows": rows, "columns": columns }));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button(crate::i18n::tr("표 삽입…")).clicked() {
                        open_dialog(ui.ctx(), DocxDialog::Table { rows: 2, columns: 5 });
                        ui.close();
                    }
                });
            });
        });
        group(ui, "일러스트레이션", collapsed[2], |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(image_on, |ui| {
                    if large_button(ui, "ins-image", "그림", false).clicked() {
                        self.invoke_ui("add.image", json!({}));
                    }
                });
                // Word's Shapes gallery: the shapes the engine inserts, in front of the text at the caret's paragraph (record 470).
                ui.add_enabled_ui(shape_on, |ui| {
                    let button = large_button(ui, "shape-diamond", "도형", false);
                    egui::Popup::menu(&button).show(|ui| {
                        for (text, shape) in SHAPES {
                            let pick = ui.button(crate::i18n::tr(text));
                            crate::ui_record::note(ui, text, &pick);
                            if pick.clicked() {
                                self.invoke_ui("doc.shape", json!({ "shape": shape }));
                                ui.close();
                            }
                        }
                    });
                });
            });
        });
        group(ui, word_label("링크", "Links"), collapsed[3], |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(link_on, |ui| {
                    if large_button(ui, "link", word_label("링크", "Link"), false).clicked() {
                        open_dialog(ui.ctx(), DocxDialog::Hyperlink { url: String::new(), tooltip: String::new() });
                    }
                });
                ui.add_enabled_ui(bookmark_on, |ui| {
                    if large_button(ui, "evidence", "책갈피", false).clicked() {
                        open_dialog(ui.ctx(), DocxDialog::Bookmark { name: String::new() });
                    }
                });
                ui.add_enabled_ui(cross_on, |ui| {
                    if large_button(ui, "link", "상호 참조", false).clicked() {
                        open_dialog(ui.ctx(), cross_reference_dialog(&bookmarks));
                    }
                });
            });
        });
        group(ui, word_label("메모", "Comments"), collapsed[4], |ui| {
            ui.add_enabled_ui(comment_on, |ui| {
                if large_button(ui, "tool-memo", word_label("메모", "Comment"), false).clicked() {
                    open_dialog(ui.ctx(), DocxDialog::Comment { text: String::new() });
                }
            });
        });
        group(ui, "머리글/바닥글", collapsed[5], |ui| {
            ui.add_enabled_ui(story_on, |ui| {
                ui.horizontal(|ui| {
                    for (icon, label, footer) in [("align-top", "머리글", false), ("align-bottom", "바닥글", true)] {
                        let button = large_button(ui, icon, label, false);
                        egui::Popup::menu(&button).show(|ui| {
                            let edit = if footer { "바닥글 편집" } else { "머리글 편집" };
                            if ui.button(crate::i18n::tr(edit)).clicked() {
                                self.edit_story(ui.ctx(), footer, StoryKind::Default, false);
                                ui.close();
                            }
                        });
                    }
                    let button = large_button(ui, "layer-page", "페이지 번호", false);
                    egui::Popup::menu(&button).show(|ui| {
                        for (label, part) in [("페이지 위쪽", "header"), ("페이지 아래쪽", "footer")] {
                            if ui.button(crate::i18n::tr(label)).clicked() {
                                self.edit_story(ui.ctx(), part == "footer", StoryKind::Default, true);
                                ui.close();
                            }
                        }
                    });
                });
            });
        });
        let caret = state.caret.clone();
        let (start, end) = state
            .target
            .as_ref()
            .filter(|target| Some(&target.paragraph_id) == caret.as_ref() && target.start < target.end && self.has_selection())
            .map_or((state.offset, state.offset), |target| (target.start, target.end));
        let insert = |app: &mut Self, text: String| {
            if let Some(caret) = caret.as_ref() {
                app.invoke_ui("text.replace", json!({ "paragraph_id": caret, "start": start, "end": end, "text": text }));
            }
        };
        group(ui, "텍스트", collapsed[6], |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(text_box_on, |ui| {
                    if large_button(ui, "tool-text", "텍스트 상자", false).clicked() {
                        open_dialog(ui.ctx(), DocxDialog::TextBox { text: String::new(), wrap: "inline" });
                    }
                });
                ui.add_enabled_ui(insert_on, |ui| {
                    let button = large_button(ui, "tool-text", "날짜 및 시간", false);
                    egui::Popup::menu(&button).show(|ui| {
                        let days = (crate::app::home::now_ms() as i64 / 60_000 + crate::app::home::local_offset_minutes()).div_euclid(1440);
                        for value in date_formats(days) {
                            if ui.button(&value).clicked() {
                                insert(self, value);
                                ui.close();
                            }
                        }
                    });
                });
            });
        });
        group(ui, "기호", collapsed[7], |ui| {
            ui.add_enabled_ui(insert_on, |ui| {
                symbol_menu(ui, &SYMBOLS, false, |symbol| insert(self, symbol.to_owned()));
            });
        });
    }

    /// Whether the selection holds characters (a range, not a caret).
    fn has_selection(&self) -> bool {
        self.context.as_ref().and_then(|c| c.selection.text_range.as_ref()).is_some_and(|range| range.start < range.end)
    }

    /// Design: 문서 서식 (글꼴) and 페이지 배경 (워터마크: Word's gallery and 워터마크 제거, record 435; 페이지 색: the Office
    /// standard colours and 색 없음, record 436; 페이지 테두리: a box of solid or double lines, Word's widths, automatic or a
    /// standard colour, and 없음, record 437).
    pub(super) fn docx_design(&mut self, ui: &mut Ui, _p: &theme::Palette, available: f32) {
        let on = self.word_live("doc.theme_fonts") && self.feature_edit_supported(Feature::NamedStyles);
        let watermark_on = self.word_live("doc.watermark") && !self.docx_tracking();
        let color_on = self.word_live("doc.page_color") && !self.docx_tracking();
        let border_on = self.word_live("doc.page_borders") && !self.docx_tracking();
        let collapsed = collapsed_groups(available, &[90.0, 210.0], 90.0);
        group(ui, "문서 서식", collapsed[0], |ui| {
            ui.add_enabled_ui(on, |ui| {
                let button = large_button(ui, "text-style", "글꼴", false);
                egui::Popup::menu(&button).show(|ui| {
                    for (name, heading, body) in THEME_FONTS {
                        let shown = format!("{name}   {heading} / {body}");
                        if ui.button(shown).clicked() {
                            self.invoke_ui("doc.theme_fonts", json!({ "heading": heading, "body": body }));
                            ui.close();
                        }
                    }
                });
            });
        });
        group(ui, "페이지 배경", collapsed[1], |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(watermark_on, |ui| {
                    let button = large_button(ui, "layer-page", "워터마크", false);
                    egui::Popup::menu(&button).show(|ui| {
                        for (category, entries) in WATERMARKS {
                            ui.label(crate::i18n::tr(category));
                            for &(name, text, horizontal) in entries.iter() {
                                let entry = ui.button(crate::i18n::tr(name));
                                crate::ui_record::note(ui, &crate::i18n::tr(name), &entry);
                                if entry.clicked() {
                                    self.invoke_ui("doc.watermark", json!({ "text": text, "horizontal": horizontal }));
                                    ui.close();
                                }
                            }
                        }
                        ui.separator();
                        let remove = ui.button(crate::i18n::tr("워터마크 제거"));
                        crate::ui_record::note(ui, &crate::i18n::tr("워터마크 제거"), &remove);
                        if remove.clicked() {
                            self.invoke_ui("doc.watermark", json!({}));
                            ui.close();
                        }
                    });
                });
                ui.add_enabled_ui(color_on, |ui| {
                    let button = large_button(ui, "fill-solid", "페이지 색", false);
                    egui::Popup::menu(&button).show(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                        ui.horizontal(|ui| {
                            for (hex, name) in PAGE_COLORS {
                                let swatch = ui.add(egui::Button::new("").fill(hex_color(hex)).min_size(egui::Vec2::splat(18.0)));
                                crate::ui_record::note(ui, &crate::i18n::tr(name), &swatch);
                                crate::widgets::accessible_name(&swatch, &crate::i18n::tr(name));
                                if swatch.on_hover_text(crate::i18n::tr(name)).clicked() {
                                    self.invoke_ui("doc.page_color", json!({ "color": hex }));
                                    ui.close();
                                }
                            }
                        });
                        let none = ui.button(crate::i18n::tr("색 없음"));
                        crate::ui_record::note(ui, &crate::i18n::tr("색 없음"), &none);
                        if none.clicked() {
                            self.invoke_ui("doc.page_color", json!({}));
                            ui.close();
                        }
                    });
                });
                ui.add_enabled_ui(border_on, |ui| {
                    let button = large_button(ui, "border-solid", "페이지 테두리", false);
                    egui::Popup::menu(&button).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                        // The dialog's choices stay between openings: double, width (eighths of a point), colour (None automatic).
                        let key = egui::Id::new("docx_page_border");
                        let (mut double, mut size, mut color) = ui.data(|d| d.get_temp::<(bool, u32, Option<&'static str>)>(key)).unwrap_or((false, 4, None));
                        ui.label(crate::i18n::tr("스타일"));
                        ui.horizontal(|ui| {
                            for (name, value) in [("실선", false), ("이중선", true)] {
                                let pick = ui.selectable_label(double == value, crate::i18n::tr(name));
                                crate::ui_record::note(ui, &crate::i18n::tr(name), &pick);
                                if pick.clicked() {
                                    double = value;
                                }
                            }
                        });
                        ui.label(crate::i18n::tr("두께"));
                        ui.horizontal_wrapped(|ui| {
                            for (eighths, shown) in BORDER_WIDTHS {
                                let pick = ui.selectable_label(size == eighths, shown);
                                crate::ui_record::note(ui, shown, &pick);
                                if pick.clicked() {
                                    size = eighths;
                                }
                            }
                        });
                        ui.label(crate::i18n::tr("색"));
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(2.0, 2.0);
                            let auto = ui.selectable_label(color.is_none(), crate::i18n::tr("자동"));
                            crate::ui_record::note(ui, &crate::i18n::tr("자동"), &auto);
                            if auto.clicked() {
                                color = None;
                            }
                            for (hex, name) in PAGE_COLORS {
                                let ring = egui::Stroke::new(if color == Some(hex) { 2.0 } else { 0.5 }, ui.visuals().text_color());
                                let swatch = ui.add(egui::Button::new("").fill(hex_color(hex)).stroke(ring).min_size(egui::Vec2::splat(18.0)));
                                crate::ui_record::note(ui, &crate::i18n::tr(name), &swatch);
                                crate::widgets::accessible_name(&swatch, &crate::i18n::tr(name));
                                crate::widgets::toggle_state(&swatch, color == Some(hex));
                                if swatch.on_hover_text(crate::i18n::tr(name)).clicked() {
                                    color = Some(hex);
                                }
                            }
                        });
                        ui.data_mut(|d| d.insert_temp(key, (double, size, color)));
                        ui.separator();
                        ui.horizontal(|ui| {
                            let boxed = ui.button(crate::i18n::tr("상자"));
                            crate::ui_record::note(ui, &crate::i18n::tr("상자"), &boxed);
                            if boxed.clicked() {
                                let mut args = json!({ "style": if double { "double" } else { "single" }, "size": size });
                                if let Some(hex) = color {
                                    args["color"] = json!(hex);
                                }
                                self.invoke_ui("doc.page_borders", args);
                                ui.close();
                            }
                            let none = ui.button(crate::i18n::tr("없음"));
                            crate::ui_record::note(ui, &crate::i18n::tr("없음"), &none);
                            if none.clicked() {
                                self.invoke_ui("doc.page_borders", json!({ "style": "none" }));
                                ui.close();
                            }
                        });
                    });
                });
            });
        });
    }

    /// Layout: 페이지 설정 (여백, 용지 방향, 크기, 단, 나누기) and 단락 (들여쓰기, 간격).
    pub(super) fn docx_layout(&mut self, ui: &mut Ui, _p: &theme::Palette, available: f32) {
        let (state, section) = self.word_state();
        let setup_on = self.word_live("doc.page_setup") && self.feature_edit_supported(Feature::PageSetup);
        let break_on = self.word_live("add.page_break") && self.feature_write_supported(Feature::Text);
        let section_on = self.word_live("doc.section_break");
        // The engine puts a column break in the text of the body, and not while changes are tracked.
        let column_on = break_on && self.word_live("doc.column_break") && self.insertion_range().is_some() && self.word_table_cells().is_none() && !self.docx_tracking();
        let paragraph_on = self.word_live("doc.paragraph_format") && state.caret.is_some() && self.feature_edit_supported(Feature::ParagraphFormat);
        let setup = section.as_ref().map(|(_, setup)| setup.clone()).unwrap_or_default();
        let (width, height) = (mm(setup.size.width), mm(setup.size.height));
        let landscape = width > height;
        let margins = [mm(setup.margin_top), mm(setup.margin_bottom), mm(setup.margin_left), mm(setup.margin_right)];
        let collapsed = collapsed_groups(available, &[400.0, 260.0], 90.0);
        group(ui, "페이지 설정", collapsed[0], |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(setup_on, |ui| {
                    let button = large_button(ui, "padding-sides", "여백", false);
                    egui::Popup::menu(&button).show(|ui| {
                        for (name, [top, bottom, left, right]) in MARGINS {
                            let on = margins.iter().zip([top, bottom, left, right]).all(|(a, b)| same(*a, b));
                            let shown = format!(
                                "{}   {} {top} · {} {bottom} · {} {left} · {} {right} mm",
                                crate::i18n::tr(margin_name(name)),
                                crate::i18n::tr("위쪽"),
                                crate::i18n::tr("아래쪽"),
                                crate::i18n::tr("왼쪽"),
                                crate::i18n::tr("오른쪽"),
                            );
                            if ui.selectable_label(on, shown).clicked() {
                                self.invoke_ui(
                                    "doc.page_setup",
                                    json!({ "margin_top": top, "margin_bottom": bottom, "margin_left": left, "margin_right": right }),
                                );
                                ui.close();
                            }
                        }
                        ui.separator();
                        if ui.button(crate::i18n::tr("사용자 지정 여백…")).clicked() {
                            let [top, bottom, left, right] = margins;
                            open_dialog(ui.ctx(), DocxDialog::Margins { top, bottom, left, right });
                            ui.close();
                        }
                    });
                    let button = large_button(ui, if landscape { "orient-landscape" } else { "orient-portrait" }, "용지 방향", false);
                    egui::Popup::menu(&button).show(|ui| {
                        for (label, value, on) in
                            [(word_label("세로", "Portrait"), "portrait", !landscape), (word_label("가로", "Landscape"), "landscape", landscape)]
                        {
                            if ui.selectable_label(on, label).clicked() {
                                self.invoke_ui("doc.page_setup", json!({ "orientation": value }));
                                ui.close();
                            }
                        }
                    });
                    let button = large_button(ui, "preset-paper", "크기", false);
                    egui::Popup::menu(&button).show(|ui| {
                        for (name, w, h) in PAPER {
                            let on = same(width.min(height), w) && same(width.max(height), h);
                            if ui.selectable_label(on, format!("{name}   {w} × {h} mm")).clicked() {
                                let (w, h) = if landscape { (h, w) } else { (w, h) };
                                self.invoke_ui("doc.page_setup", json!({ "width": w, "height": h }));
                                ui.close();
                            }
                        }
                        ui.separator();
                        if ui.button(crate::i18n::tr("기타 용지 크기…")).clicked() {
                            open_dialog(ui.ctx(), DocxDialog::PaperSize { width, height });
                            ui.close();
                        }
                    });
                    let button = large_button(ui, "layer-col", "단", false);
                    egui::Popup::menu(&button).show(|ui| {
                        for (label, count) in [("하나", 1), ("둘", 2), ("셋", 3)] {
                            if ui.selectable_label(setup.columns.count.max(1) == count, crate::i18n::tr(label)).clicked() {
                                self.invoke_ui("doc.page_setup", json!({ "columns": count }));
                                ui.close();
                            }
                        }
                    });
                });
                ui.add_enabled_ui(break_on || section_on, |ui| {
                    let button = large_button(ui, "ins-paragraph", word_label("나누기", "Breaks"), false);
                    egui::Popup::menu(&button).show(|ui| {
                        ui.label(egui::RichText::new(crate::i18n::tr("페이지 나누기")).strong());
                        if ui.add_enabled(break_on, egui::Button::new(crate::i18n::tr("페이지"))).clicked() {
                            self.invoke_ui("add.page_break", json!({}));
                            ui.close();
                        }
                        let column = ui.add_enabled(column_on, egui::Button::new(word_label("단", "Column")));
                        crate::ui_record::note(ui, "단 나누기", &column);
                        if column.clicked() {
                            self.invoke_ui("doc.column_break", json!({}));
                            ui.close();
                        }
                        ui.separator();
                        ui.label(egui::RichText::new(crate::i18n::tr("구역 나누기")).strong());
                        for (label, start) in [
                            ("다음 페이지부터", "next_page"),
                            ("이어서", "continuous"),
                            ("짝수 페이지부터", "even_page"),
                            ("홀수 페이지부터", "odd_page"),
                        ] {
                            if ui.add_enabled(section_on, egui::Button::new(crate::i18n::tr(label))).clicked() {
                                self.invoke_ui("doc.section_break", json!({ "start": start }));
                                ui.close();
                            }
                        }
                    });
                });
            });
        });
        group(ui, "단락", collapsed[1], |ui| {
            ui.add_enabled_ui(paragraph_on, |ui| {
                let caret = state.caret.clone().unwrap_or_default();
                egui::Grid::new("docx-layout-paragraph").num_columns(4).spacing(egui::vec2(6.0, 2.0)).show(ui, |ui| {
                    ui.label(crate::i18n::tr("들여쓰기"));
                    ui.label("");
                    ui.label(word_label("간격", "Spacing"));
                    ui.end_row();
                    for (row, [(indent_label, indent_key, indent), (space_label, space_key, space)]) in [
                        [("왼쪽", "left_indent", state.left_pt), (word_label("앞", "Before"), "space_before", state.space_before)],
                        [("오른쪽", "right_indent", state.right_pt), (word_label("뒤", "After"), "space_after", state.space_after)],
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        for (label, key, value, record) in [
                            (indent_label, indent_key, indent, if row == 0 { "들여쓰기 왼쪽" } else { "들여쓰기 오른쪽" }),
                            (space_label, space_key, space, if row == 0 { "간격 앞" } else { "간격 뒤" }),
                        ] {
                            ui.label(crate::i18n::tr(label));
                            if let Some(next) = point_field(ui, (caret.as_str(), key), value, key.starts_with("space"), record) {
                                self.invoke_ui("doc.paragraph_format", json!({ "paragraph_id": caret, (key): next }));
                            }
                        }
                        ui.end_row();
                    }
                });
            });
        });
    }

    /// References: 목차 (목차 삽입 before the caret's block as Word's 자동 목차 1, 목차 업데이트) and 각주 (각주 삽입, 미주 삽입:
    /// at a caret; with Track Changes on the note is a tracked insertion, record 425; 미주 위치: 구역 끝 or 문서 끝, record 440).
    pub(super) fn docx_references(&mut self, ui: &mut Ui, _p: &theme::Palette, available: f32) {
        let (state, _) = self.word_state();
        let fields_on = self.word_live("doc.update_fields");
        let toc_on = self.word_live("doc.toc") && self.feature_write_supported(Feature::Text);
        let note_at = state.caret.is_some();
        let note_on = self.word_live("doc.footnote") && note_at;
        let endnote_on = self.word_live("doc.endnote") && note_at;
        let position_on = self.word_live("doc.endnote_position") && !self.docx_tracking();
        let section_end = self.docx_endnotes_section_end();
        let bookmarks = self.docx_bookmarks();
        let cross_on = self.word_live("doc.cross_reference") && note_at && self.feature_write_supported(Feature::Text) && !bookmarks.is_empty();
        // With Track Changes on the caption is a tracked insertion (record 425).
        let caption_on = self.word_live("doc.caption") && note_at && self.feature_write_supported(Feature::Text);
        // Word's dialog opens on 표 in a table, else on the figure label.
        let in_table = match (self.artifact.as_ref().map(|artifact| &artifact.body), state.caret.as_deref()) {
            (Some(ArtifactBody::Flow(flow)), Some(caret)) => crate::app::kind_commands::caption_table(flow, caret).is_some(),
            _ => false,
        };
        let collapsed = collapsed_groups(available, &[180.0, 180.0, 180.0], 90.0);
        group(ui, "목차", collapsed[0], |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(toc_on, |ui| {
                    if large_button(ui, "list-number", "목차 삽입", false).clicked() {
                        self.invoke_ui("doc.toc", json!({}));
                    }
                });
                ui.add_enabled_ui(fields_on, |ui| {
                    if large_button(ui, "refresh", "목차 업데이트", false).clicked() {
                        self.invoke_ui("doc.update_fields", json!({}));
                    }
                });
            });
        });
        group(ui, "각주", collapsed[1], |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(note_on, |ui| {
                    if large_button(ui, "evidence", "각주 삽입", false).clicked() {
                        open_dialog(ui.ctx(), DocxDialog::Footnote { text: String::new() });
                    }
                });
                ui.add_enabled_ui(endnote_on, |ui| {
                    if large_button(ui, "evidence", "미주 삽입", false).clicked() {
                        open_dialog(ui.ctx(), DocxDialog::Endnote { text: String::new() });
                    }
                });
                ui.add_enabled_ui(position_on, |ui| {
                    let button = large_button(ui, "evidence", "미주 위치", false);
                    egui::Popup::menu(&button).show(|ui| {
                        for (text, value) in [("구역 끝", true), ("문서 끝", false)] {
                            let pick = ui.selectable_label(section_end == value, crate::i18n::tr(text));
                            crate::ui_record::note(ui, text, &pick);
                            if pick.clicked() {
                                if section_end != value {
                                    self.invoke_ui("doc.endnote_position", json!({ "section_end": value }));
                                }
                                ui.close();
                            }
                        }
                    });
                });
            });
        });
        group(ui, word_label("캡션", "Captions"), collapsed[2], |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(caption_on, |ui| {
                    if large_button(ui, "ins-image", "캡션 삽입", false).clicked() {
                        let label = if in_table { "표" } else { "그림" };
                        open_dialog(ui.ctx(), DocxDialog::Caption { label: label.into(), title: String::new(), above: false, exclude_label: false, number_format: "" });
                    }
                });
                ui.add_enabled_ui(cross_on, |ui| {
                    if large_button(ui, "link", "상호 참조", false).clicked() {
                        open_dialog(ui.ctx(), cross_reference_dialog(&bookmarks));
                    }
                });
            });
        });
    }

    /// The bookmarks of the open Word document that Word's dialogs list: name and text (`docx.bookmarks`).
    fn docx_bookmarks(&self) -> Vec<(String, String)> {
        self.artifact
            .as_ref()
            .and_then(|artifact| artifact.native.as_ref())
            .and_then(|native| native.preserved.get(designllm_contracts::DOCX_BOOKMARKS_KEY))
            .and_then(serde_json::Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|entry| Some((entry.get("name")?.as_str()?.to_owned(), entry.get("text").and_then(|t| t.as_str()).unwrap_or_default().to_owned())))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The open Word document tracks changes (`w:trackRevisions`).
    /// Whether the document puts its endnotes at the end of each section (record 440).
    fn docx_endnotes_section_end(&self) -> bool {
        self.artifact
            .as_ref()
            .and_then(|artifact| artifact.native.as_ref())
            .and_then(|native| native.preserved.get(designllm_contracts::DOCX_ENDNOTES_SECTION_END_KEY))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    }

    fn docx_tracking(&self) -> bool {
        self.artifact
            .as_ref()
            .and_then(|artifact| artifact.native.as_ref())
            .and_then(|native| native.preserved.get(designllm_contracts::DOCX_TRACK_REVISIONS_KEY))
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    }

    /// Review: 언어 교정 (단어 개수), 메모 (새 메모, 회신, 완료, 삭제 and 메모 표시 listing the comments), 추적 (변경 내용 추적, on while
    /// the document tracks changes) and 변경 내용 (적용, 적용 안 함, 이전 and 다음, on while any story has listed changes; 모두 적용,
    /// 모두 거절, on while the document has any).
    pub(super) fn docx_review(&mut self, ui: &mut Ui, _p: &theme::Palette, available: f32) {
        let ready = self.ribbon_ready();
        let (state, _) = self.word_state();
        let comments = comments_of(self.artifact.as_ref());
        let comment_on = self.word_live("doc.comment") && state.caret.is_some();
        let delete_on = self.word_live("doc.comment_delete") && !comments.is_empty();
        let reply_on = self.word_live("doc.comment_reply") && !comments.is_empty();
        let done_on = self.word_live("doc.comment_done") && !comments.is_empty();
        let revisions = self
            .artifact
            .as_ref()
            .and_then(|artifact| artifact.native.as_ref())
            .and_then(|native| native.preserved.get(designllm_contracts::DOCX_REVISION_COUNT_KEY))
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        let resolve_on = self.word_live("doc.revisions") && revisions > 0;
        let review_on = self.word_live("doc.revision") && self.has_review_changes();
        let track_on = self.word_live("doc.track_changes");
        let tracking = self.docx_tracking();
        let collapsed = collapsed_groups(available, &[90.0, 330.0, 110.0, 380.0], 90.0);
        group(ui, "언어 교정", collapsed[0], |ui| {
            ui.add_enabled_ui(ready, |ui| {
                if large_button(ui, "view-list", "단어 개수", false).clicked() {
                    open_dialog(ui.ctx(), DocxDialog::WordCount);
                }
            });
        });
        group(ui, word_label("메모", "Comments"), collapsed[1], |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(comment_on, |ui| {
                    if large_button(ui, "tool-memo", "새 메모", false).clicked() {
                        open_dialog(ui.ctx(), DocxDialog::Comment { text: String::new() });
                    }
                });
                ui.add_enabled_ui(reply_on, |ui| {
                    let button = large_button(ui, "tool-memo", word_label("회신", "Reply"), false);
                    egui::Popup::menu(&button).show(|ui| {
                        for comment in comments.iter().filter(|comment| starts_thread(comment)) {
                            let Some(id) = comment.get("id").and_then(serde_json::Value::as_str) else { continue };
                            let line = comment_line(comment);
                            let response = ui.button(&line);
                            crate::ui_record::note(ui, &line, &response);
                            if response.clicked() {
                                open_dialog(ui.ctx(), DocxDialog::CommentReply { comment_id: id.to_owned(), on: line, text: String::new() });
                                ui.close();
                            }
                        }
                    });
                });
                ui.add_enabled_ui(done_on, |ui| {
                    let button = large_button(ui, "check", word_label("완료", "Done"), false);
                    egui::Popup::menu(&button).show(|ui| {
                        for comment in comments.iter().filter(|comment| starts_thread(comment)) {
                            let Some(id) = comment.get("id").and_then(serde_json::Value::as_str) else { continue };
                            let done = comment_done(comment);
                            let line = comment_line(comment);
                            let response = ui.selectable_label(done, &line);
                            crate::ui_record::note(ui, &line, &response);
                            if response.clicked() {
                                self.invoke_ui("doc.comment_done", json!({ "comment_id": id, "done": !done }));
                                ui.close();
                            }
                        }
                    });
                });
                ui.add_enabled_ui(delete_on, |ui| {
                    let button = large_button(ui, "delete", "삭제", false);
                    egui::Popup::menu(&button).show(|ui| {
                        for comment in &comments {
                            let Some(id) = comment.get("id").and_then(serde_json::Value::as_str) else { continue };
                            if ui.button(comment_line(comment)).clicked() {
                                self.invoke_ui("doc.comment_delete", json!({ "comment_id": id }));
                                ui.close();
                            }
                        }
                    });
                });
                ui.add_enabled_ui(ready, |ui| {
                    let button = large_button(ui, "view-list", "메모 표시", false);
                    egui::Popup::menu(&button).show(|ui| {
                        if comments.is_empty() {
                            ui.label(crate::i18n::tr("메모가 없습니다"));
                        }
                        for comment in &comments {
                            ui.label(comment_line(comment));
                        }
                    });
                });
            });
        });
        group(ui, "추적", collapsed[2], |ui| {
            ui.add_enabled_ui(track_on, |ui| {
                if super::widgets::button(ui, "tool-pencil", "변경 내용 추적", Some(tracking), true).clicked() {
                    self.invoke_ui("doc.track_changes", json!({ "on": !tracking }));
                }
            });
        });
        group(ui, "변경 내용", collapsed[3], |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(review_on, |ui| {
                    if large_button(ui, "check", word_label("적용", "Accept"), false).clicked() {
                        self.invoke_ui("doc.revision", json!({ "accept": true }));
                    }
                    if large_button(ui, "close", "적용 안 함", false).clicked() {
                        self.invoke_ui("doc.revision", json!({ "accept": false }));
                    }
                    ui.vertical(|ui| {
                        if small_button(ui, "chev-left", word_label("이전", "Previous"), false).clicked() {
                            self.invoke_ui("doc.revision_previous", json!({}));
                        }
                        if small_button(ui, "chev-right", "다음", false).clicked() {
                            self.invoke_ui("doc.revision_next", json!({}));
                        }
                    });
                });
                ui.add_enabled_ui(resolve_on, |ui| {
                    if large_button(ui, "check", "모두 적용", false).clicked() {
                        self.invoke_ui("doc.revisions", json!({ "accept": true }));
                    }
                    if large_button(ui, "close", "모두 거절", false).clicked() {
                        self.invoke_ui("doc.revisions", json!({ "accept": false }));
                    }
                });
            });
        });
    }

    /// View: 표시 (the side panels) and 확대/축소.
    pub(super) fn docx_view(&mut self, ui: &mut Ui, p: &theme::Palette, available: f32) {
        let collapsed = collapsed_groups(available, &[320.0, 330.0], 90.0);
        group(ui, "표시", collapsed[0], |ui| {
            ui.horizontal(|ui| {
                self.ribbon_view_panels(ui, p, ArtifactKind::Docx);
                // 눈금자 and 탐색 창 (record 472): Word's check boxes; view settings only.
                self.view_checks(ui, &[("view.ruler", self.view_ref().ruler), ("view.navigation_pane", self.navigation_pane_shown())]);
            });
        });
        group(ui, "확대/축소", collapsed[1], |ui| {
            ui.horizontal(|ui| {
                for (id, icon) in [("view.zoom_out", "zoom-out"), ("view.zoom_in", "zoom-in"), ("view.zoom_100", "zoom-selection"), ("view.zoom_fit", "zoom-fit")] {
                    self.ribbon_command(ui, p, id, icon, true);
                }
            });
        });
    }

    /// The dialog the Word tabs opened, if any. 확인 sends its command; 취소, the close button or another work closes it.
    pub(in crate::app) fn docx_dialogs(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = open_docx_dialog(ctx) else {
            self.office_dialog_owner = None;
            return;
        };
        let Some(active) = self.active.as_ref() else { return self.dismiss_office_dialog(ctx) };
        let selection = self.local_selection.as_ref().or(self.context.as_ref().map(|c| &c.selection));
        let target = selection.and_then(|s| s.text_range.as_ref()).map_or_else(|| json!([selection, self.selected_nodes]), |r| json!(r));
        let owner = (active.id.clone(), active.revision, target);
        if self.office_dialog_owner.as_ref().is_some_and(|opened| *opened != owner) {
            return self.dismiss_office_dialog(ctx);
        }
        self.office_dialog_owner = Some(owner);
        let section = self.caret_block(&json!({})).map_or(0, |(index, _, _)| index);
        let mut linked = ctx.data(|d| d.get_temp::<bool>(Id::new((DIALOG, "linked")))).unwrap_or(false);
        let mut clear = ctx.data(|d| d.get_temp::<bool>(Id::new((DIALOG, "clear")))).unwrap_or(false);
        let busy = self.office_dialog_ticket.is_some();
        let mut composing = ctx.data(|d| d.get_temp::<bool>(Id::new((DIALOG, "ime")))).unwrap_or(false);
        let ime_frame = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))));
        ctx.input(|i| for e in &i.events {
            if let egui::Event::Ime(event) = e {
                composing = matches!(event, egui::ImeEvent::Preedit(s) if !s.is_empty());
            }
        });
        ctx.data_mut(|d| d.insert_temp(Id::new((DIALOG, "ime")), composing));
        let multiline = matches!(dialog, DocxDialog::TextBox { .. } | DocxDialog::CommentReply { .. })
            || (!matches!(active.kind, ArtifactKind::Hwp | ArtifactKind::Hwpx)
                && matches!(dialog, DocxDialog::Comment { .. } | DocxDialog::Footnote { .. } | DocxDialog::Endnote { .. }));
        let keys = !composing && !ime_frame && !busy && !egui::Popup::is_any_open(ctx);
        let enter = keys && ctx.input_mut(|i| crate::commands::consume_exact(i, &egui::KeyboardShortcut::new(
            if multiline { egui::Modifiers::COMMAND } else { egui::Modifiers::NONE }, egui::Key::Enter)));
        let escape = keys && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let mut open = true;
        let mut submit = false;
        let mut cancel = false;
        let flow = match self.artifact.as_ref().map(|artifact| &artifact.body) {
            Some(ArtifactBody::Flow(flow)) => Some(flow.clone()),
            _ => None,
        };
        let listed_bookmarks = self.docx_bookmarks();
        let hangul = self.active.as_ref().is_some_and(|active| matches!(active.kind, ArtifactKind::Hwp | ArtifactKind::Hwpx));
        let title = crate::i18n::tr(if hangul { dialog.hangul_title() } else { dialog.title() });
        egui::Window::new(title.as_ref())
            .id(Id::new((DIALOG, "window")))
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.memory_mut(|m| m.set_modal_layer(ui.layer_id()));
                ctx.accesskit_node_builder(ui.unique_id(), |node| {
                    node.set_role(egui::accesskit::Role::Dialog);
                    node.set_label(title.as_ref());
                    node.set_modal();
                });
                if busy { ui.disable(); }
                let number = |ui: &mut Ui, label: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>, suffix: &str| {
                    ui.horizontal(|ui| {
                        ui.label(crate::i18n::tr(label));
                        let response = ui.add(egui::DragValue::new(value).range(range).speed(0.5).suffix(suffix));
                        crate::ui_record::note(ui, label, &response);
                        crate::widgets::accessible_name(&response, &crate::i18n::tr(label));
                        focus_first_field(ui, &response);
                    });
                };
                match &mut dialog {
                    DocxDialog::Table { rows, columns } => {
                        let mut c = f64::from(*columns);
                        let mut r = f64::from(*rows);
                        number(ui, "열 개수", &mut c, 1.0..=20.0, "");
                        number(ui, "행 개수", &mut r, 1.0..=50.0, "");
                        (*columns, *rows) = (c as u32, r as u32);
                    }
                    DocxDialog::Margins { top, bottom, left, right } => {
                        number(ui, "위쪽", top, 0.0..=500.0, " mm");
                        number(ui, "아래쪽", bottom, 0.0..=500.0, " mm");
                        number(ui, "왼쪽", left, 0.0..=500.0, " mm");
                        number(ui, "오른쪽", right, 0.0..=500.0, " mm");
                    }
                    DocxDialog::PaperSize { width, height } => {
                        number(ui, "너비", width, 10.0..=558.0, " mm");
                        number(ui, "높이", height, 10.0..=558.0, " mm");
                    }
                    DocxDialog::PictureSize { width, height, .. } => {
                        number(ui, "너비", width, 1.0..=1000.0, " mm");
                        number(ui, "높이", height, 1.0..=1000.0, " mm");
                    }
                    DocxDialog::SplitCell { rows, columns } => {
                        let (mut r, mut c) = (f64::from(*rows), f64::from(*columns));
                        number(ui, "줄 개수", &mut r, 1.0..=63.0, "");
                        number(ui, "칸 개수", &mut c, 1.0..=63.0, "");
                        (*rows, *columns) = (r as u32, c as u32);
                    }
                    DocxDialog::NoteText { text, .. } | DocxDialog::HeaderFooter { text, .. } => {
                        let response = ui.add(egui::TextEdit::singleline(&mut *text).desired_width(320.0).clip_text(true));
                        focus_first_field(ui, &response);
                        crate::ui_record::note(ui, "내용", &response);
                        crate::widgets::accessible_name(&response, &crate::i18n::tr("내용"));
                        if text.contains(['\n', '\r']) {
                            ui.colored_label(ui.visuals().error_fg_color, word_label("한 문단만 입력하세요", "Enter a single paragraph"));
                        }
                        let empty = text.trim().is_empty();
                        let first = matches!(dialog, DocxDialog::HeaderFooter { kind: StoryKind::First, .. });
                        if empty {
                            let label = if first { word_label("첫 쪽 감추기", "Hide on first page") } else { word_label("기존 내용 지우기", "Clear existing text") };
                            ui.checkbox(&mut clear, label);
                        }
                        if first {
                            ui.small(word_label("다른 글을 넣으려면 둘째 쪽에서 시작하는 문단이 필요합니다.", "Different text requires a paragraph starting on page two."));
                        } else if matches!(dialog, DocxDialog::HeaderFooter { .. }) {
                            ui.small(crate::i18n::tr("{PAGE}는 쪽 번호, {NUMPAGES}는 쪽 수 필드가 됩니다"));
                            if section > 0 {
                                ui.checkbox(&mut linked, word_label("이전 구역과 연결", "Link to previous"));
                            }
                            ui.small(format!("{} {} · {}", word_label("구역", "Section"), section + 1,
                                if linked { word_label("이전 구역과 연결된 모든 구역에 적용", "Applies to all sections sharing the previous definition") }
                                else { word_label("이 구역과 이후 연결된 구역에 적용", "Applies here and to subsequent linked sections") }));
                            ui.small(word_label("확인하면 첫 문단을 위 내용으로 바꿉니다", "Confirm to replace the first paragraph with the text above"));
                        }
                    }
                    DocxDialog::Footnote { text } | DocxDialog::Endnote { text } | DocxDialog::Comment { text } => {
                        // The HWPX engine writes a note, a header and a footer of one paragraph.
                        let field = if hangul { egui::TextEdit::singleline(text) } else { egui::TextEdit::multiline(text).desired_rows(3) };
                        let response = ui.add(field.desired_width(320.0));
                        crate::ui_record::note(ui, "내용", &response);
                        crate::widgets::accessible_name(&response, &crate::i18n::tr("내용"));
                        focus_first_field(ui, &response);
                    }
                    DocxDialog::CommentReply { on, text, .. } => {
                        ui.label(on.as_str());
                        let response = ui.add(egui::TextEdit::multiline(text).desired_rows(3).desired_width(320.0));
                        crate::ui_record::note(ui, "내용", &response);
                        crate::widgets::accessible_name(&response, &crate::i18n::tr("내용"));
                    }
                    DocxDialog::TextBox { text, wrap } => {
                        ui.label(crate::i18n::tr("상자에 넣을 글"));
                        let response = ui.add(egui::TextEdit::multiline(text).desired_width(300.0).desired_rows(4));
                        crate::ui_record::note(ui, "상자에 넣을 글", &response);
                        crate::widgets::accessible_name(&response, &crate::i18n::tr("상자에 넣을 글"));
                        focus_first_field(ui, &response);
                        ui.label(crate::i18n::tr("텍스트 줄 바꿈"));
                        ui.horizontal(|ui| {
                            for (label, value) in TEXT_BOX_WRAPS {
                                let response = ui.selectable_label(*wrap == value, crate::i18n::tr(label));
                                crate::ui_record::note(ui, label, &response);
                                if response.clicked() {
                                    *wrap = value;
                                }
                            }
                        });
                    }
                    DocxDialog::Caption { label, title, above, exclude_label, number_format } => {
                        ui.label(crate::i18n::tr("레이블"));
                        ui.horizontal(|ui| {
                            for choice in CAPTION_LABELS {
                                let response = ui.selectable_label(label == choice, choice);
                                crate::ui_record::note(ui, choice, &response);
                                if response.clicked() {
                                    *label = choice.to_string();
                                }
                            }
                        });
                        ui.label(crate::i18n::tr("캡션 뒤에 붙일 글"));
                        let response = ui.add(egui::TextEdit::singleline(title).desired_width(300.0));
                        crate::ui_record::note(ui, "캡션 뒤에 붙일 글", &response);
                        crate::widgets::accessible_name(&response, &crate::i18n::tr("캡션 뒤에 붙일 글"));
                        focus_first_field(ui, &response);
                        ui.label(crate::i18n::tr("위치"));
                        ui.horizontal(|ui| {
                            for (text, value) in [("선택한 항목 아래", false), ("선택한 항목 위", true)] {
                                let response = ui.selectable_label(*above == value, crate::i18n::tr(text));
                                crate::ui_record::note(ui, text, &response);
                                if response.clicked() {
                                    *above = value;
                                }
                            }
                        });
                        let response = ui.checkbox(exclude_label, crate::i18n::tr("레이블 제외"));
                        crate::ui_record::note(ui, "레이블 제외", &response);
                        ui.label(crate::i18n::tr("번호 매기기"));
                        ui.horizontal_wrapped(|ui| {
                            for (text, value) in CAPTION_NUMBER_FORMATS {
                                let response = ui.selectable_label(*number_format == value, text);
                                crate::ui_record::note(ui, text, &response);
                                if response.clicked() {
                                    *number_format = if *number_format == value { "" } else { value };
                                }
                            }
                        });
                        let first = CAPTION_NUMBER_FORMATS.iter().find(|(_, value)| *value == *number_format).map_or("1", |(text, _)| text.split(',').next().unwrap_or("1"));
                        let shown = if *exclude_label { first.to_string() } else { format!("{label} {first}") };
                        ui.label(format!("{shown}{title}"));
                    }
                    DocxDialog::Bookmark { name } => {
                        ui.label(crate::i18n::tr("책갈피 이름"));
                        let response = ui.add(egui::TextEdit::singleline(name).desired_width(300.0));
                        crate::ui_record::note(ui, "책갈피 이름", &response);
                        crate::widgets::accessible_name(&response, &crate::i18n::tr("책갈피 이름"));
                        focus_first_field(ui, &response);
                    }
                    DocxDialog::CrossReference { bookmark, hyperlink } => {
                        ui.label(crate::i18n::tr("책갈피 텍스트"));
                        egui::ScrollArea::vertical().max_height(160.0).show(ui, |ui| {
                            for (name, text) in &listed_bookmarks {
                                let response = ui.selectable_label(bookmark == name, format!("{name}  {text}"));
                                crate::ui_record::note(ui, name, &response);
                                if response.clicked() {
                                    *bookmark = name.clone();
                                }
                            }
                        });
                        ui.checkbox(hyperlink, crate::i18n::tr("하이퍼링크로 삽입"));
                    }
                    DocxDialog::Hyperlink { url, tooltip } => {
                        egui::Grid::new("docx-hyperlink").num_columns(2).show(ui, |ui| {
                            ui.label(crate::i18n::tr("주소"));
                            let response = ui.add(egui::TextEdit::singleline(url).hint_text("https://").desired_width(300.0));
                            crate::ui_record::note(ui, "주소", &response);
                            crate::widgets::accessible_name(&response, &crate::i18n::tr("주소"));
                            focus_first_field(ui, &response);
                            ui.end_row();
                            // A Hangul link has no tooltip.
                            if !hangul {
                                ui.label(crate::i18n::tr("화면 설명"));
                                let response = ui.add(egui::TextEdit::singleline(tooltip).desired_width(300.0));
                                crate::ui_record::note(ui, "화면 설명", &response);
                                crate::widgets::accessible_name(&response, &crate::i18n::tr("화면 설명"));
                                ui.end_row();
                            }
                        });
                    }
                    DocxDialog::ModifyStyle { name, family, size, bold, italic } => {
                        ui.label(style_label_line(name));
                        ui.horizontal(|ui| {
                            if let Some(chosen) = super::widgets::font_family_combo(ui, family) {
                                *family = chosen;
                            }
                            if let Some(chosen) = super::widgets::font_size_combo(ui, size) {
                                *size = format!("{chosen}");
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.checkbox(bold, crate::i18n::tr("굵게"));
                            ui.checkbox(italic, crate::i18n::tr("기울임꼴"));
                        });
                    }
                    DocxDialog::WordCount => {
                        let counts = flow.as_ref().map(word_count).unwrap_or_default();
                        egui::Grid::new("docx-word-count").num_columns(2).spacing(egui::vec2(24.0, 4.0)).show(ui, |ui| {
                            for (label, value) in ["단어", "문자(공백 제외)", "문자(공백 포함)", "단락"].into_iter().zip(counts) {
                                ui.label(crate::i18n::tr(label));
                                ui.label(value.to_string());
                                ui.end_row();
                            }
                        });
                    }
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if dialog != DocxDialog::WordCount {
                        let valid = match &dialog {
                            DocxDialog::HeaderFooter { text, .. } | DocxDialog::NoteText { text, .. } =>
                                !text.contains(['\n', '\r']) && (clear || !text.trim().is_empty()),
                            DocxDialog::Footnote { text } | DocxDialog::Endnote { text } | DocxDialog::Comment { text } | DocxDialog::CommentReply { text, .. } => {
                                !text.trim().is_empty()
                            }
                            DocxDialog::Bookmark { name } if hangul => !name.trim().is_empty() && !name.contains(['{', '}']),
                            DocxDialog::Bookmark { name } => valid_bookmark_name(name),
                            DocxDialog::SplitCell { rows, columns } => rows * columns > 1,
                            DocxDialog::Caption { label, .. } => CAPTION_LABELS.contains(&label.as_str()),
                            DocxDialog::TextBox { text, .. } => !text.trim().is_empty(),
                            DocxDialog::CrossReference { bookmark, .. } => listed_bookmarks.iter().any(|(name, _)| name == bookmark),
                            DocxDialog::Hyperlink { url, .. } => !url.trim().is_empty() && !url.trim().contains(char::is_whitespace),
                            DocxDialog::ModifyStyle { size, family, .. } => {
                                !family.trim().is_empty() && super::widgets::parse_font_size(size).is_some()
                            }
                            _ => true,
                        };
                        let response = ui.add_enabled(valid, egui::Button::new(crate::i18n::tr("확인")));
                        crate::ui_record::note(ui, "확인", &response);
                        crate::widgets::disabled_reason(&response, &crate::i18n::tr("입력한 내용을 확인하세요"));
                        if response.clicked() || (valid && enter) {
                            submit = true;
                        }
                    }
                    let label = if dialog == DocxDialog::WordCount { "닫기" } else { "취소" };
                    let response = ui.button(crate::i18n::tr(label));
                    crate::ui_record::note(ui, label, &response);
                    if response.clicked() {
                        cancel = true;
                    }
                });
            });
        if !busy && (!open || cancel || escape || (enter && dialog == DocxDialog::WordCount)) {
            return self.dismiss_office_dialog(ctx);
        }
        ctx.data_mut(|d| {
            d.insert_temp(Id::new((DIALOG, "linked")), linked);
            d.insert_temp(Id::new((DIALOG, "clear")), clear);
            d.insert_temp(Id::new(DIALOG), dialog.clone());
        });
        if submit && !busy {
            if let Some((command, mut args)) = dialog_command(&dialog) {
                if command == "doc.header_footer" { args["unlink"] = json!(section > 0 && !linked); }
                let before: std::collections::HashSet<_> = self.pending.keys().copied().collect();
                match self.invoke(command, args) {
                    Ok(()) => {
                        self.office_dialog_ticket = self.pending.iter().find(|(t, p)| !before.contains(t) && p.apply.is_some()).map(|(t, _)| *t);
                    }
                    Err(error) => self.set_error(error),
                }
            }
        }
    }

    pub(in crate::app) fn dismiss_office_dialog(&mut self, ctx: &egui::Context) {
        close_dialog(ctx);
        self.office_dialog_owner = None;
        self.office_dialog_ticket = None;
        if let Some(Some(id)) = ctx.data_mut(|d| d.remove_temp::<Option<Id>>(Id::new((DIALOG, "previous")))) {
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }
}

/// The command 확인 sends for a dialog, with its arguments; the word count has none.
pub(super) fn dialog_command(dialog: &DocxDialog) -> Option<(&'static str, serde_json::Value)> {
    Some(match dialog {
        DocxDialog::Table { rows, columns } => ("add.table", json!({ "rows": rows, "columns": columns })),
        DocxDialog::Margins { top, bottom, left, right } => {
            ("doc.page_setup", json!({ "margin_top": top, "margin_bottom": bottom, "margin_left": left, "margin_right": right }))
        }
        DocxDialog::PaperSize { width, height } => ("doc.page_setup", json!({ "width": width, "height": height })),
        DocxDialog::PictureSize { image_id, width, height } => ("doc.picture_size", json!({ "image_id": image_id, "width": width, "height": height })),
        DocxDialog::Footnote { text } => ("doc.footnote", json!({ "text": text })),
        DocxDialog::Endnote { text } => ("doc.endnote", json!({ "text": text })),
        DocxDialog::Bookmark { name } => ("doc.bookmark", json!({ "name": name.trim() })),
        DocxDialog::TextBox { text, wrap } => ("doc.text_box", json!({ "text": text, "wrap": wrap })),
        DocxDialog::Caption { label, title, above, exclude_label, number_format } => {
            let mut args = json!({ "label": label, "title": title, "above": above, "exclude_label": exclude_label });
            if !number_format.is_empty() {
                args["number_format"] = json!(number_format);
            }
            ("doc.caption", args)
        }
        DocxDialog::CrossReference { bookmark, hyperlink } => ("doc.cross_reference", json!({ "bookmark": bookmark, "hyperlink": hyperlink })),
        DocxDialog::Comment { text } => ("doc.comment", json!({ "text": text })),
        DocxDialog::CommentReply { comment_id, text, .. } => ("doc.comment_reply", json!({ "comment_id": comment_id, "text": text })),
        DocxDialog::Hyperlink { url, tooltip } => ("doc.hyperlink", json!({ "url": url.trim(), "tooltip": tooltip.trim() })),
        DocxDialog::NoteText { id, start, end, text } => ("text.replace", json!({ "paragraph_id":id, "start":start, "end":end, "text":text })),
        DocxDialog::HeaderFooter { footer, kind, text } => {
            let text = if *kind == StoryKind::First && text.trim().is_empty() { "" } else { text };
            let fields = text.contains("{PAGE}") || text.contains("{NUMPAGES}");
            let mut args = json!({ "part": if *footer { "footer" } else { "header" }, "text": text, "fields": fields });
            if *kind != StoryKind::Default {
                args["pages"] = json!(kind);
            }
            ("doc.header_footer", args)
        }
        DocxDialog::SplitCell { rows, columns } => ("doc.table.split_cell", json!({ "rows": rows, "columns": columns })),
        DocxDialog::ModifyStyle { name, family, size, bold, italic } => (
            "doc.named_style",
            json!({
                "name": name, "font_family": family.trim(), "font_size": super::widgets::parse_font_size(size).unwrap_or(11.0),
                "bold": bold, "italic": italic,
            }),
        ),
        DocxDialog::WordCount => return None,
    })
}

/// The shapes of Word's 도형 gallery that the engine inserts: Word's names and the `doc.shape` shapes.
const SHAPES: [(&str, &str); 11] = [
    ("선", "line"), ("화살표", "arrow"), ("사각형", "rectangle"), ("사각형: 둥근 모서리", "rounded_rectangle"), ("타원", "ellipse"),
    ("이등변 삼각형", "triangle"), ("다이아몬드", "diamond"), ("화살표: 오른쪽", "right_arrow"), ("화살표: 왼쪽", "left_arrow"),
    ("별: 꼭짓점 5개", "star5"), ("말풍선: 사각형", "rectangle_callout"),
];

/// The labels of Word's 캡션 dialog (Korean Word: 그림, 표, 수식).
const CAPTION_LABELS: [&str; 3] = ["그림", "표", "수식"];
/// Word's caption numbering formats (번호 매기기, record 441) and their `SEQ` switches.
const CAPTION_NUMBER_FORMATS: [(&str, &str); 8] = [
    ("1, 2, 3, …", "ARABIC"),
    ("a, b, c, …", "alphabetic"),
    ("A, B, C, …", "ALPHABETIC"),
    ("i, ii, iii, …", "roman"),
    ("I, II, III, …", "ROMAN"),
    ("①, ②, ③, …", "CIRCLENUM"),
    ("가, 나, 다, …", "GANADA"),
    ("ㄱ, ㄴ, ㄷ, …", "CHOSUNG"),
];
/// Word's 텍스트 줄 바꿈 choices for a text box (Layout Options, record 438) and their `doc.text_box` wraps.
const TEXT_BOX_WRAPS: [(&str, &str); 5] =
    [("텍스트 줄 안", "inline"), ("정사각형", "square"), ("위/아래", "top_and_bottom"), ("텍스트 뒤", "behind"), ("텍스트 앞", "in_front")];

/// The 상호 참조 dialog for `bookmarks`, the first one chosen and 하이퍼링크로 삽입 on, as Word opens it.
fn cross_reference_dialog(bookmarks: &[(String, String)]) -> DocxDialog {
    DocxDialog::CrossReference { bookmark: bookmarks.first().map(|(name, _)| name.clone()).unwrap_or_default(), hyperlink: true }
}

/// A bookmark name Word takes: a letter first, then letters, digits and `_` (Word refuses `1abc`, `a b`, `a-b`; a leading `_`
/// is Word's own hidden bookmarks).
fn valid_bookmark_name(name: &str) -> bool {
    let name = name.trim();
    name.chars().next().is_some_and(char::is_alphabetic) && name.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// The 스타일 수정 dialog's first line: the style's name as Word shows it.
fn style_label_line(name: &str) -> String {
    format!("{}: {}", crate::i18n::tr("스타일"), super::docx::style_label(name))
}

/// Word's table grid (10 columns, 8 rows): the cells up to the pointer are lit, and a click gives (rows, columns).
fn table_grid(ui: &mut Ui) -> Option<(u32, u32)> {
    const COLUMNS: u32 = 10;
    const ROWS: u32 = 8;
    const CELL: f32 = 16.0;
    const GAP: f32 = 3.0;
    let p = theme::ribbon_palette(ui.ctx());
    let pitch = CELL + GAP;
    let size = egui::vec2(COLUMNS as f32 * pitch, ROWS as f32 * pitch);
    let title = ui.label("");
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let hover = response.hover_pos().map(|pos| {
        let column = (((pos.x - rect.left()) / pitch).floor() as u32 + 1).clamp(1, COLUMNS);
        let row = (((pos.y - rect.top()) / pitch).floor() as u32 + 1).clamp(1, ROWS);
        (row, column)
    });
    for row in 1..=ROWS {
        for column in 1..=COLUMNS {
            let min = rect.min + egui::vec2((column - 1) as f32 * pitch, (row - 1) as f32 * pitch);
            let cell = egui::Rect::from_min_size(min, egui::vec2(CELL, CELL));
            let lit = hover.is_some_and(|(r, c)| row <= r && column <= c);
            ui.painter().rect_filled(cell, 0.0, if lit { p.accent_soft } else { p.surface });
            ui.painter().rect_stroke(cell, 0.0, egui::Stroke::new(1.0, if lit { p.accent } else { p.line }), egui::StrokeKind::Inside);
        }
    }
    let caption = match hover {
        Some((rows, columns)) => format!("{columns}x{rows} {}", crate::i18n::tr("표")),
        None => crate::i18n::tr("표 삽입").into_owned(),
    };
    crate::widgets::button_info(&response, &caption);
    crate::widgets::focus_ring(ui, &response, &p);
    ui.painter().text(title.rect.left_center(), egui::Align2::LEFT_CENTER, caption, theme::font(theme::Type::Body), p.ink);
    crate::ui_record::note(ui, "표 그리드", &response);
    if response.clicked() && !response.clicked_by(egui::PointerButton::Primary) {
        // Keyboard and UIA activation have no grid coordinates. Offer the same numeric picker as the menu.
        open_dialog(ui.ctx(), DocxDialog::Table { rows: 2, columns: 5 });
        ui.close();
        None
    } else if response.clicked() { hover } else { None }
}

/// A points field (Layout > 단락) for the caret's paragraph. Sends the value when the drag ends or the field loses focus with a
/// new value; spacing does not go below 0.
fn point_field(ui: &mut Ui, key: (&str, &str), value: f64, spacing: bool, record: &str) -> Option<f64> {
    let id = Id::new(("docx-point-field", key.0, key.1));
    let mut shown = ui.ctx().data(|data| data.get_temp::<(f64, f64)>(id)).filter(|(base, _)| *base == value).map_or(value, |(_, edit)| edit);
    let range = if spacing { 0.0..=1584.0 } else { -1584.0..=1584.0 };
    let response = ui.add(egui::DragValue::new(&mut shown).range(range).speed(0.5).max_decimals(1).suffix(" pt"));
    crate::ui_record::note(ui, record, &response);
    crate::widgets::accessible_name(&response, &crate::i18n::tr(record));
    ui.ctx().data_mut(|data| data.insert_temp(id, (value, shown)));
    let done = response.drag_stopped() || response.lost_focus();
    (done && (shown - value).abs() > 0.05).then_some(shown)
}

/// A margin preset's name in the window's language: Word's English names where the shared table means something else (중간).
fn margin_name(name: &'static str) -> &'static str {
    match name {
        "보통" => word_label("보통", "Normal"),
        "중간" => word_label("중간", "Moderate"),
        _ => name,
    }
}

/// Headers and notes live outside FlowDocument. Only use a current page, never a cached page of another revision.
fn story_id(node: &str) -> Option<(String, bool)> {
    if node.starts_with("hwp-note:") {
        let (paragraph, _) = node.rsplit_once(".r")?;
        return Some((paragraph.into(), false));
    }
    if let Some((paragraph, run)) = node.rsplit_once("#r") {
        return Some((paragraph.into(), is_note(paragraph) && run == "0"));
    }
    let (part, run) = node.rsplit_once('#')?;
    run.parse::<u32>().ok()?;
    Some((format!("{part}#1"), is_note(part) && run == "2"))
}

fn story_lines(page: &designllm_contracts::RenderPage) -> Vec<(String, String, u32)> {
    let mut lines: Vec<(String, String, u32)> = Vec::new();
    let mut previous = std::collections::HashMap::new();
    for primitive in &page.primitives {
        let designllm_contracts::Primitive::Text { node_id, text, .. } = primitive else { continue };
        if !is_note(node_id) && !node_id.contains("header") && !node_id.contains("footer") { continue; }
        let Some((mut id, mark)) = story_id(node_id) else { continue };
        if let Some(range) = page.source_map.iter().find(|r| r.node_id == *node_id).and_then(|r| r.logical_range.as_ref()) {
            id.clone_from(&range.paragraph_id);
        } else if let Some((part, run)) = node_id.rsplit_once('#').and_then(|(part, run)| Some((part, run.parse::<u32>().ok()?))) {
            // DOCX numbers paragraphs and runs together. A gap begins another paragraph.
            let last = previous.entry(part).or_insert(1_u32);
            if run > last.saturating_add(1) { continue; }
            *last = run;
        }
        if lines.last().is_none_or(|line| line.0 != id) {
            // HWP gives the automatic number its own atom ID outside the note's text runs.
            let start = u32::from(id.starts_with("hwp-note:") && id.ends_with(":0"));
            lines.push((id, String::new(), start));
        }
        if let Some((_, shown, start)) = lines.last_mut() {
            if mark { *start = 1; } else { shown.push_str(text); }
        }
    }
    lines
}

fn is_note(id: &str) -> bool {
    id.starts_with("footnote-f") || id.starts_with("endnote-e") || id.starts_with("hwpx-note:") || id.starts_with("hwp-note:")
        || id.contains(":footNote") || id.contains(":endNote") || id.contains("/footNote") || id.contains("/endNote")
}

impl DesktopApp {
    pub(super) fn edit_story(&self, ctx: &egui::Context, footer: bool, kind: StoryKind, page_number: bool) {
        let part = if footer { "footer" } else { "header" };
        let section = self.caret_block(&json!({})).ok().map_or(0, |(index, _, _)| index);
        let target = self.artifact.as_ref().and_then(|a| match &a.body {
            ArtifactBody::Flow(flow) => flow.sections.get(section),
            _ => None,
        });
        let binary = self.active.as_ref().is_some_and(|a| a.kind == ArtifactKind::Hwp);
        let running = self.render.as_ref().filter(|r| self.shows_revision(&r.artifact_id, r.revision))
            .and_then(|r| r.scene.metadata.get("sections")).and_then(|sections| sections.get(section))
            .and_then(|s| s[part][if kind == StoryKind::Even { "even" } else { "default" }].as_str())
            .filter(|_| kind != StoryKind::First);
        let mut text = self.current_pages().into_iter()
            .filter(|(index, page)| target.is_some_and(|s| page.page.id.rsplit_once("/page/").is_some_and(|(id, local)| {
                id == s.id && match kind {
                    StoryKind::First => local == "0",
                    StoryKind::Default => running.is_some() || index % 2 == 0,
                    StoryKind::Even => running.is_some() || index % 2 == 1,
                }
            })))
            .find_map(|(_, page)| {
                if binary {
                    let setup = &target?.setup;
                    let mut content = String::new();
                    for primitive in &page.page.primitives {
                        let designllm_contracts::Primitive::Text { node_id, text, bounds, .. } = primitive else { continue };
                        let Some((path, _)) = node_id.rsplit_once(".r") else { continue };
                        if running.is_none_or(|id| id == path) && path.starts_with('p') && path.split('.').count() == 4 && path.ends_with(".0")
                            && if footer { bounds.y >= page.page.size.height - setup.margin_bottom } else { bounds.y < setup.margin_top } {
                            content.push_str(text);
                        }
                    }
                    return (!content.is_empty()).then_some(content);
                }
                story_lines(&page.page).into_iter().find(|(id, _, _)| id.contains(part) && running.is_none_or(|p| p == id)).map(|(_, text, _)| text)
            }).unwrap_or_default();
        if page_number && !text.contains("{PAGE}") {
            if !text.is_empty() && !text.ends_with(char::is_whitespace) { text.push(' '); }
            text.push_str("{PAGE}");
        }
        open_dialog(ctx, DocxDialog::HeaderFooter { footer, kind, text });
    }

    pub(in crate::app) fn edit_rendered_note(&mut self, ctx: &egui::Context, page_index: u32, node: &str, paragraph: Option<&str>) -> bool {
        use unicode_segmentation::UnicodeSegmentation;
        if !self.active.as_ref().is_some_and(|a| matches!(a.kind, ArtifactKind::Docx | ArtifactKind::Hwpx | ArtifactKind::Hwp)) { return false; }
        let Some(id) = paragraph.filter(|p| is_note(p)).map(str::to_owned).or_else(|| story_id(node).map(|pair| pair.0)) else { return false };
        if !is_note(&id) { return false; }
        let pages = self.current_pages();
        let lines = |index| {
            let (_, page) = pages.iter().find(|(i, _)| *i == index)?;
            Some(story_lines(&page.page).into_iter().find(|line| line.0 == id))
        };
        let Some((_, text, mut start)) = lines(page_index).flatten() else { return false };
        // A continued HWP paragraph uses the same run IDs on each page. Count the previous fragments first.
        if id.starts_with("hwp-note:") {
            for index in (0..page_index).rev() {
                let Some(previous) = lines(index) else {
                    self.request_story_page(index);
                    self.set_error("페이지를 그리는 중입니다. 잠시 뒤 다시 누르세요".into());
                    return true;
                };
                let Some((_, prefix, _)) = previous else { break };
                start += prefix.graphemes(true).count() as u32;
            }
        }
        let end = start + text.graphemes(true).count() as u32;
        open_dialog(ctx, DocxDialog::NoteText { id, start, end, text });
        true
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::app::link_flow_tests::paragraph;
    use crate::app::test_support::{Host, Window};
    use crate::app::Screen;
    use designllm_contracts::{Intent, Operation, SectionBreak, Selection, TextRange};
    use serde_json::Value;

    #[test]
    fn accesskit_table_picker_opens_dimensions_without_a_pointer() {
        use egui::accesskit::{Action, ActionRequest};
        let ctx = egui::Context::default();
        theme::install(&ctx);
        ctx.enable_accesskit();
        let draw = |ctx: &egui::Context| {
            egui::CentralPanel::default().show(ctx, |ui| assert_eq!(table_grid(ui), None));
        };
        let out = ctx.run(Default::default(), draw);
        let tree = out.platform_output.accesskit_update.unwrap();
        let target = tree.nodes.iter().find(|(_, node)| node.label() == Some("표 삽입")).unwrap().0;
        let mut input = egui::RawInput::default();
        input.events.push(egui::Event::AccessKitActionRequest(ActionRequest { action: Action::Click, target, data: None }));
        let _ = ctx.run(input, draw);
        assert!(matches!(open_docx_dialog(&ctx), Some(DocxDialog::Table { .. })));
    }

    /// The controls the frame draws (their recorded names), with whether each one is enabled.
    fn drawn(window: &mut Window, host: &mut Host) -> Vec<(String, bool)> {
        crate::ui_record::begin();
        window.settled_draw(host, 1.0);
        crate::ui_record::finish().into_iter().map(|control| (control.label, control.enabled)).collect()
    }

    /// The texts the last frame painted.
    fn painted(window: &Window) -> Vec<String> {
        let output = egui::FullOutput { shapes: window.shapes.clone(), ..Default::default() };
        crate::app::test_support::drawn_text(&output)
    }

    /// The texts the last frame painted between the title row and the board: the ribbon's.
    pub(crate) fn ribbon_texts(window: &Window, board_top: f32) -> Vec<String> {
        fn walk(shape: &egui::epaint::Shape, top: f32, bottom: f32, out: &mut Vec<String>) {
            match shape {
                egui::epaint::Shape::Text(text) if (top..bottom).contains(&text.pos.y) => out.push(text.galley.text().to_owned()),
                egui::epaint::Shape::Vec(shapes) => shapes.iter().for_each(|shape| walk(shape, top, bottom, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        window.shapes.iter().for_each(|clipped| walk(&clipped.shape, theme::TOP_BAR_HEIGHT, board_top, &mut out));
        out
    }

    /// A DOCX whose first section starts with `texts`, open in the editor.
    fn document(host: &mut Host, texts: &[&str]) -> (String, Window) {
        let id = host.create("docx", "Document");
        let section = match &host.artifact(&id).body {
            ArtifactBody::Flow(flow) => flow.sections[0].id.clone(),
            _ => unreachable!("a flowing document"),
        };
        let operations = texts
            .iter()
            .enumerate()
            .map(|(index, text)| Operation::InsertFlowBlock { section_id: section.clone(), index: index as u32, block: paragraph(text) })
            .collect();
        host.apply(&id, operations, [Intent::Content].into_iter().collect()).expect("the paragraphs are inserted");
        let mut window = Window::open(host, &id);
        window.app.screen = Screen::Editor;
        window.settled_draw(host, 1.0);
        (id, window)
    }

    fn flow(host: &mut Host, id: &str) -> FlowDocument {
        match host.artifact(id).body {
            ArtifactBody::Flow(flow) => flow,
            _ => unreachable!("a flowing document"),
        }
    }

    /// The id of the top-level paragraph whose text is `text`.
    fn paragraph_id(host: &mut Host, id: &str, text: &str) -> String {
        paragraphs(&flow(host, id))
            .into_iter()
            .find(|p| crate::app::doc_tree::paragraph_text(p) == text)
            .map(|p| p.id.clone())
            .unwrap_or_else(|| panic!("a paragraph {text:?}"))
    }

    /// Puts the caret (or the range) in a paragraph, as a click in the text does.
    fn select(window: &mut Window, host: &mut Host, paragraph_id: &str, start: u32, end: u32) {
        let range = TextRange { paragraph_id: paragraph_id.to_owned(), start, end };
        window.app.set_selection(Selection { node_ids: Vec::new(), text_range: Some(range) });
        window.settle(host);
        window.settled_draw(host, 1.0);
    }

    /// Runs `id` with `args` as the ribbon sends it: the arguments fit the command's schema, the window runs it, the host
    /// accepts the change (no error notice) and the revision moves.
    fn run(window: &mut Window, host: &mut Host, document: &str, id: &str, args: Value) {
        let spec = crate::commands::find(id).unwrap_or_else(|| panic!("{id} is registered"));
        assert_eq!(crate::commands::validate(spec, &args), Ok(()), "{id} takes {args}");
        assert!(window.app.command_enabled_for_current_kind(id), "{id} is on for a Word document");
        let before = host.artifact(document).revision;
        window.app.notices.clear();
        window.step(host, id, args.clone()).unwrap_or_else(|error| panic!("{id} {args}: {error}"));
        if let Some(notice) = window.app.notices.current(std::time::Instant::now()) {
            assert!(notice.severity != crate::notice::Severity::Error, "{id} {args}: the host refused: {}", notice.text);
        }
        assert!(host.artifact(document).revision > before, "{id} {args} changes the document");
        window.settled_draw(host, 1.0);
    }

    #[test]
    fn a_word_document_has_words_tabs_in_words_order_and_a_workbook_keeps_excels() {
        let mut host = Host::start();
        let (_, mut window) = document(&mut host, &["본문 문단"]);
        let tabs = |controls: Vec<(String, bool)>| -> Vec<String> {
            let mut tabs: Vec<String> = Vec::new();
            for (label, _) in controls {
                if label.starts_with("리본 ") && !label.contains("Ctrl") && !tabs.contains(&label) {
                    tabs.push(label);
                }
            }
            tabs
        };
        assert_eq!(
            tabs(drawn(&mut window, &mut host)),
            ["리본 홈", "리본 삽입", "리본 디자인", "리본 레이아웃", "리본 참조", "리본 검토", "리본 보기"],
        );
        for tab in ["design", "page_layout", "references", "review"] {
            window.step(&mut host, "nav.ribbon_tab", json!({ "tab": tab })).unwrap_or_else(|error| panic!("{tab}: {error}"));
        }
        for tab in ["formulas", "data"] {
            assert!(window.step(&mut host, "nav.ribbon_tab", json!({ "tab": tab })).is_err(), "a Word document has no {tab} tab");
        }
        let workbook = host.create("xlsx", "통합 문서");
        let mut excel = Window::open(&mut host, &workbook);
        excel.app.screen = Screen::Editor;
        assert_eq!(
            tabs(drawn(&mut excel, &mut host)),
            ["리본 홈", "리본 삽입", "리본 페이지 레이아웃", "리본 수식", "리본 데이터", "리본 검토", "리본 보기"],
        );
        for tab in ["design", "references"] {
            assert!(excel.step(&mut host, "nav.ribbon_tab", json!({ "tab": tab })).is_err(), "a workbook has no Word {tab} tab");
        }
    }

    #[test]
    fn every_word_tab_draws_words_groups_and_its_controls_enabled() {
        let mut host = Host::start();
        let (_, mut window) = document(&mut host, &["본문 문단"]);
        let tabs: [(&str, &[&str], &[&str]); 7] = [
            (
                "home",
                &["실행 취소", "클립보드", "글꼴", "단락", "스타일", "편집"],
                &[
                    "붙여넣기", "텍스트 강조 색", "표준", "굵게", "기울임꼴", "밑줄", "취소선", "아래 첨자", "위 첨자", "글꼴 색", "글꼴 크기 크게", "글꼴 크기 작게",
                    "모든 서식 지우기", "글머리 기호", "번호 매기기", "다단계 목록", "내어쓰기", "들여쓰기", "편집 기호 표시", "왼쪽 맞춤", "가운데 맞춤", "오른쪽 맞춤",
                    "양쪽 맞춤", "줄 및 단락 간격", "음영", "테두리", "대/소문자 바꾸기", "스타일 수정", "서식 복사",
                ],
            ),
            (
                "insert",
                &["페이지", "표", "일러스트레이션", "링크", "메모", "머리글/바닥글", "텍스트", "기호"],
                &["빈 페이지", "페이지 나누기", "표", "그림", "도형", "링크", "책갈피", "메모", "머리글", "바닥글", "페이지 번호", "텍스트 상자", "날짜 및 시간", "기호"],
            ),
            ("design", &["문서 서식", "페이지 배경"], &["글꼴", "워터마크", "페이지 색", "페이지 테두리"]),
            (
                "page_layout",
                &["페이지 설정", "단락"],
                &["여백", "용지 방향", "크기", "단", "나누기", "들여쓰기 왼쪽", "들여쓰기 오른쪽", "간격 앞", "간격 뒤"],
            ),
            ("references", &["목차", "각주", "캡션"], &["목차 삽입", "목차 업데이트", "각주 삽입", "미주 삽입", "미주 위치", "캡션 삽입"]),
            ("review", &["언어 교정", "메모", "추적", "변경 내용"], &["단어 개수", "새 메모", "메모 표시", "변경 내용 추적"]),
            ("view", &["표시", "확대/축소"], &["100%"]),
        ];
        let mut problems = Vec::new();
        for (tab, groups, controls) in tabs {
            window.step(&mut host, "nav.ribbon_tab", json!({ "tab": tab })).expect("the tab opens");
            let found = drawn(&mut window, &mut host);
            let texts = painted(&window);
            for label in groups {
                if !texts.iter().any(|text| text == label) {
                    problems.push(format!("{tab}: the group {label} is not drawn"));
                }
            }
            for label in controls {
                // The last frame's record: a grid's first frame is a sizing pass, drawn disabled.
                match found.iter().rev().find(|(name, _)| name == label) {
                    None => problems.push(format!("{tab}: {label} is not drawn")),
                    Some((_, false)) => problems.push(format!("{tab}: {label} is greyed out")),
                    Some(_) => {}
                }
            }
            // 회신, 완료 and 삭제 wait for a comment and the buttons of 변경 내용 for a tracked change; this document has neither.
            if tab == "review" {
                for label in ["회신", "완료", "삭제", "적용", "적용 안 함", "이전", "다음", "모두 적용", "모두 거절"] {
                    match found.iter().rev().find(|(name, _)| name == label) {
                        None => problems.push(format!("{tab}: {label} is not drawn")),
                        Some((_, true)) => problems.push(format!("{tab}: {label} is on with nothing to act on")),
                        Some(_) => {}
                    }
                }
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn the_word_tabs_show_no_korean_in_english() {
        let mut host = Host::start();
        let (_, mut window) = document(&mut host, &["Body text"]);
        window.app.set_language(crate::i18n::Language::English);
        let mut found = Vec::new();
        for tab in ["home", "insert", "design", "page_layout", "references", "review", "view"] {
            window.step(&mut host, "nav.ribbon_tab", json!({ "tab": tab })).expect("the tab opens");
            window.settled_draw(&mut host, 1.0);
            let board_top = window.app.board_rect.map_or(f32::MAX, |rect| rect.top());
            for text in ribbon_texts(&window, board_top) {
                if text.chars().any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c)) {
                    found.push(format!("{tab}: {text}"));
                }
            }
        }
        window.app.set_language(crate::i18n::Language::Korean);
        found.sort();
        found.dedup();
        assert!(found.is_empty(), "Korean on the English Word ribbon:\n{}", found.join("\n"));
    }

    #[test]
    fn each_word_tab_command_is_accepted_by_the_engine_and_changes_the_document() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["첫째 문단", "둘째 문단", "셋째 문단"]);
        let first = paragraph_id(&mut host, &id, "첫째 문단");
        select(&mut window, &mut host, &first, 2, 2);

        // 홈: 위 첨자, then 아래 첨자 off again, and 모든 서식 지우기 on bold text.
        let range = |start: u32, end: u32| json!({ "paragraph_id": first, "start": start, "end": end });
        let with = |mut args: Value, key: &str, value: Value| {
            args[key] = value;
            args
        };
        run(&mut window, &mut host, &id, "text.style_range", with(range(0, 2), "baseline", json!("superscript")));
        let runs = |host: &mut Host| {
            let flow = flow(host, &id);
            paragraphs(&flow).into_iter().find(|p| p.id == first).expect("the first paragraph").runs.clone()
        };
        assert!(runs(&mut host).iter().any(|run| run.text == "첫째" && run.style.baseline == Some(designllm_contracts::TextBaseline::Superscript)));
        run(&mut window, &mut host, &id, "text.style_range", with(range(0, 2), "baseline", json!("none")));
        assert!(runs(&mut host).iter().all(|run| run.style.baseline.is_none()), "none takes the text back to the baseline");
        run(&mut window, &mut host, &id, "text.style_range", with(range(0, 2), "bold", json!(true)));
        run(&mut window, &mut host, &id, "text.style_range", with(range(0, 2), "clear_formatting", json!(true)));
        assert!(runs(&mut host).iter().all(|run| !run.style.bold), "모든 서식 지우기 takes the bold off");
        run(&mut window, &mut host, &id, "text.style_range", with(range(0, 2), "font_size", json!(super::super::docx::step_font_size(11.0, true))));
        assert!(runs(&mut host).iter().any(|run| run.text == "첫째" && run.style.font_size == 12 * EMU_PER_PT), "글꼴 크기 크게 goes 11 → 12");
        run(&mut window, &mut host, &id, "doc.paragraph_format", json!({ "paragraph_id": first, "space_before": 12.0 }));
        run(&mut window, &mut host, &id, "doc.paragraph_format", json!({ "paragraph_id": first, "right_indent": 18.0 }));
        let format = paragraphs(&flow(&mut host, &id)).into_iter().find(|p| p.id == first).expect("first").format.clone();
        assert_eq!((format.space_before, format.right_indent), (12 * EMU_PER_PT, 18 * EMU_PER_PT));
        let normal = DocxDialog::modify_style("Normal", &Style::default());
        let DocxDialog::ModifyStyle { .. } = normal else { unreachable!() };
        let style = DocxDialog::ModifyStyle { name: "Normal".into(), family: "Arial".into(), size: "12".into(), bold: false, italic: true };
        let (command, args) = dialog_command(&style).expect("a command");
        run(&mut window, &mut host, &id, command, args);
        assert_eq!(flow(&mut host, &id).styles.get("Normal").map(|s| (s.font_family.as_str(), s.italic)), Some(("Arial", true)));

        // 삽입: 기호 and 날짜 at the caret, 빈 페이지, 표, 머리글·바닥글, 페이지 번호.
        select(&mut window, &mut host, &first, 2, 2);
        let caret = |text: &str| json!({ "paragraph_id": first, "start": 2, "end": 2, "text": text });
        run(&mut window, &mut host, &id, "text.replace", caret("©"));
        assert_eq!(paragraph_id(&mut host, &id, "첫째© 문단"), first, "the symbol goes in at the caret");
        let blocks = |host: &mut Host| flow(host, &id).sections.iter().map(|s| s.blocks.len()).sum::<usize>();
        let before = blocks(&mut host);
        run(&mut window, &mut host, &id, "add.page_break", json!({ "blank": true }));
        assert_eq!(blocks(&mut host), before + 2, "빈 페이지 is two page breaks");
        let (command, args) = dialog_command(&DocxDialog::Table { rows: 3, columns: 4 }).expect("a command");
        run(&mut window, &mut host, &id, command, args);
        let table = flow(&mut host, &id).sections.iter().flat_map(|s| s.blocks.clone()).find_map(|b| match b {
            FlowBlock::Table(table) => Some(table),
            _ => None,
        });
        assert_eq!(table.map(|t| (t.rows.len(), t.column_widths.len())), Some((3, 4)));
        select(&mut window, &mut host, &first, 2, 2);
        let (command, args) = dialog_command(&DocxDialog::HeaderFooter { footer: false, kind: StoryKind::Default, text: "머리글 글".into() }).expect("a command");
        run(&mut window, &mut host, &id, command, args);
        run(&mut window, &mut host, &id, "doc.header_footer", json!({ "part": "footer", "text": "{PAGE}", "fields": true }));

        // 디자인: the body font on Normal.
        run(&mut window, &mut host, &id, "doc.theme_fonts", json!({ "heading": "Cambria", "body": "Calibri" }));
        assert_eq!(flow(&mut host, &id).styles.get("Normal").map(|s| s.font_family.clone()), Some("Calibri".into()));

        // 레이아웃: 여백, 용지 방향, 크기, 단, then 구역 나누기 (이어서) after the first paragraph.
        let setup = |host: &mut Host| flow(host, &id).sections[0].setup.clone();
        let [top, bottom, left, right] = MARGINS[1].1;
        run(&mut window, &mut host, &id, "doc.page_setup", json!({ "margin_top": top, "margin_bottom": bottom, "margin_left": left, "margin_right": right }));
        assert!(same(mm(setup(&mut host).margin_left), 12.7), "좁게 puts 12.7 mm margins");
        run(&mut window, &mut host, &id, "doc.page_setup", json!({ "orientation": "landscape" }));
        assert!(setup(&mut host).size.width > setup(&mut host).size.height, "가로");
        run(&mut window, &mut host, &id, "doc.page_setup", json!({ "width": 364.0, "height": 257.0 }));
        assert!(same(mm(setup(&mut host).size.width), 364.0), "B4 (JIS) landscape");
        run(&mut window, &mut host, &id, "doc.page_setup", json!({ "columns": 2 }));
        assert_eq!(setup(&mut host).columns.count, 2, "둘");
        let (command, args) = dialog_command(&DocxDialog::Margins { top: 20.0, bottom: 20.0, left: 30.0, right: 30.0 }).expect("a command");
        run(&mut window, &mut host, &id, command, args);
        select(&mut window, &mut host, &first, 0, 0);
        run(&mut window, &mut host, &id, "doc.section_break", json!({ "start": "continuous" }));
        let sections = flow(&mut host, &id).sections;
        assert_eq!(sections.len(), 2, "구역 나누기 makes a second section");
        assert_eq!(sections[0].setup.section_break, SectionBreak::NextPage, "the first section keeps its start");
        assert_eq!(sections[1].setup.section_break, SectionBreak::Continuous, "the new section starts 이어서");
        assert_eq!(sections[1].setup.columns.count, 2, "the new section copies the page setup");

        // 참조: 각주 삽입 at the caret, then 목차 업데이트 (the document's fields).
        select(&mut window, &mut host, &first, 2, 2);
        let (command, args) = dialog_command(&DocxDialog::Footnote { text: "각주 글".into() }).expect("a command");
        run(&mut window, &mut host, &id, command, args);
        assert!(runs(&mut host).iter().any(|run| run.protected), "the footnote mark is in the paragraph");
        window.app.notices.clear();
        window.step(&mut host, "doc.update_fields", json!({})).expect("목차 업데이트 runs");
        assert!(
            window.app.notices.current(std::time::Instant::now()).is_none_or(|n| n.severity != crate::notice::Severity::Error),
            "the engine accepts update_fields"
        );

        // 참조 > 목차 삽입 at the caret; 검토 > 새 메모 on the selection and on the word at a caret, 삭제, and 모두 적용 /
        // 모두 거절 (records 343–346).
        select(&mut window, &mut host, &first, 0, 0);
        let before = blocks(&mut host);
        run(&mut window, &mut host, &id, "doc.toc", json!({}));
        assert!(blocks(&mut host) > before, "목차 삽입 adds the table's paragraphs");
        assert!(paragraphs(&flow(&mut host, &id)).iter().any(|p| crate::app::doc_tree::paragraph_text(p) == "내용"), "the table's heading");
        let comments = |host: &mut Host| comments_of(Some(&host.artifact(&id)));
        select(&mut window, &mut host, &first, 0, 2);
        let (command, args) = dialog_command(&DocxDialog::Comment { text: "메모 글".into() }).expect("a command");
        run(&mut window, &mut host, &id, command, args);
        select(&mut window, &mut host, &first, 1, 1);
        run(&mut window, &mut host, &id, "doc.comment", json!({ "text": "낱말 메모" }));
        let listed = comments(&mut host);
        assert_eq!(listed.len(), 2, "{listed:?}");
        assert_eq!(listed[1]["anchor"], "첫째©", "a caret's comment is on its word");
        let gone = listed[0]["id"].as_str().expect("an id").to_owned();
        let kept = listed[1]["id"].as_str().expect("an id").to_owned();
        let (command, args) =
            dialog_command(&DocxDialog::CommentReply { comment_id: kept.clone(), on: String::new(), text: "회신 글".into() }).expect("a command");
        run(&mut window, &mut host, &id, command, args);
        let listed = comments(&mut host);
        let reply = listed.iter().find(|comment| comment["text"] == "회신 글").expect("the reply is listed");
        assert_eq!(reply["parent"], json!(kept));
        assert!(!starts_thread(reply) && comment_line(reply).starts_with(' '), "a reply is listed under its comment");
        let is_done = |host: &mut Host| comments(host).iter().filter(|comment| comment_done(comment)).map(|c| c["id"].clone()).collect::<Vec<_>>();
        run(&mut window, &mut host, &id, "doc.comment_done", json!({ "comment_id": kept, "done": true }));
        assert_eq!(is_done(&mut host), [json!(kept)], "완료 marks the comment and not its reply");
        run(&mut window, &mut host, &id, "doc.comment_done", json!({ "comment_id": kept, "done": false }));
        assert!(is_done(&mut host).is_empty());
        run(&mut window, &mut host, &id, "doc.comment_delete", json!({ "comment_id": gone }));
        assert_eq!(comments(&mut host).len(), 2, "the other comment and its reply stay");
        let count = |host: &mut Host| host.artifact(&id).native.and_then(|native| native.preserved.get(designllm_contracts::DOCX_REVISION_COUNT_KEY).cloned());
        run(&mut window, &mut host, &id, "doc.track_changes", json!({ "on": true }));
        run(&mut window, &mut host, &id, "text.replace", json!({ "paragraph_id": first, "start": 0, "end": 0, "text": "새 " }));
        assert!(count(&mut host).is_some(), "the tracked insertion is counted");
        run(&mut window, &mut host, &id, "doc.revisions", json!({ "accept": false }));
        assert_eq!(count(&mut host), None, "모두 거절 leaves no change");
        assert!(!crate::app::doc_tree::paragraph_text(paragraphs(&flow(&mut host, &id)).iter().find(|p| p.id == first).expect("first")).starts_with("새 "));
    }

    /// 홈 > 텍스트 강조 색 (and 색 없음), the style gallery, 복사 and 붙여넣기 with the copied formatting (and 텍스트만 유지),
    /// 잘라내기, and 검토 > 변경 내용 추적 on and off, each through its command as the ribbon sends it (records 323–326).
    #[test]
    fn the_home_clipboard_highlight_gallery_and_track_changes_change_the_document() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["첫째 문단", "둘째 문단"]);
        let first = paragraph_id(&mut host, &id, "첫째 문단");
        let second = paragraph_id(&mut host, &id, "둘째 문단");
        let range = |paragraph: &str, start: u32, end: u32| json!({ "paragraph_id": paragraph, "start": start, "end": end });
        let with = |mut args: Value, key: &str, value: Value| {
            args[key] = value;
            args
        };
        let paragraph = |host: &mut Host, wanted: &str| paragraphs(&flow(host, &id)).into_iter().find(|p| p.id == wanted).expect("the paragraph").clone();

        // 텍스트 강조 색: yellow on 첫째, then 색 없음.
        run(&mut window, &mut host, &id, "text.style_range", with(range(&first, 0, 2), "highlight", json!("#FFFF00")));
        assert!(paragraph(&mut host, &first).runs.iter().any(|run| run.text == "첫째" && run.style.fill == "#FFFF00"));
        run(&mut window, &mut host, &id, "text.style_range", with(range(&first, 0, 2), "highlight", json!("none")));
        assert!(paragraph(&mut host, &first).runs.iter().all(|run| run.style.fill == Style::default().fill), "색 없음 removes it");

        // The gallery lists the document's quick styles and applies one to the caret's paragraph.
        let quick = super::super::docx::quick_styles(&flow(&mut host, &id), None);
        let heading = quick.iter().find(|(_, label)| label == "제목 1").expect("제목 1 is in the gallery").0.clone();
        run(&mut window, &mut host, &id, "doc.paragraph_style", json!({ "paragraph_id": second, "style": heading }));
        assert_eq!(paragraph(&mut host, &second).style_ref.as_deref(), Some(heading.as_str()));

        // 복사 the bold 첫째 and 붙여넣기 it at the start of the second paragraph: the text and its bold come along.
        run(&mut window, &mut host, &id, "text.style_range", with(range(&first, 0, 2), "bold", json!(true)));
        select(&mut window, &mut host, &first, 0, 2);
        window.step(&mut host, "doc.copy", json!({})).expect("copy");
        run(&mut window, &mut host, &id, "doc.paste", range(&second, 0, 0));
        let pasted = paragraph(&mut host, &second);
        assert_eq!(crate::app::doc_tree::paragraph_text(&pasted), "첫째둘째 문단");
        assert!(pasted.runs.iter().any(|run| run.text == "첫째" && run.style.bold), "원본 서식 유지 keeps the bold");
        run(&mut window, &mut host, &id, "doc.paste", with(range(&second, 0, 0), "text_only", json!(true)));
        assert_eq!(crate::app::doc_tree::paragraph_text(&paragraph(&mut host, &second)), "첫째첫째둘째 문단");

        // 잘라내기 removes the selected characters.
        run(&mut window, &mut host, &id, "doc.cut", range(&first, 0, 3));
        assert_eq!(crate::app::doc_tree::paragraph_text(&paragraph(&mut host, &first)), "문단");

        // 변경 내용 추적 on: the button shows it and the next edit is tracked; off again.
        run(&mut window, &mut host, &id, "doc.track_changes", json!({ "on": true }));
        let tracking = |host: &mut Host| host.artifact(&id).native.and_then(|native| native.preserved.get("docx.track_revisions").cloned());
        assert_eq!(tracking(&mut host), Some(json!(true)));
        run(&mut window, &mut host, &id, "doc.track_changes", json!({ "on": false }));
        assert_eq!(tracking(&mut host), None);
    }

    /// 홈 > 대/소문자 바꾸기 (on a range and on the word at a caret), 테두리 and 음영 on a paragraph and on characters, and 삽입 >
    /// 링크 from its dialog, each through its command as the ribbon sends it (records 358–361).
    #[test]
    fn the_home_case_borders_shading_and_insert_link_change_the_document() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["alpha BETA gamma. delta", "둘째 문단 글"]);
        let first = paragraph_id(&mut host, &id, "alpha BETA gamma. delta");
        let second = paragraph_id(&mut host, &id, "둘째 문단 글");
        let text = |host: &mut Host, wanted: &str| {
            crate::app::doc_tree::paragraph_text(paragraphs(&flow(host, &id)).iter().find(|p| p.id == wanted).expect("the paragraph"))
        };
        run(&mut window, &mut host, &id, "doc.change_case", json!({ "paragraph_id": first, "start": 0, "end": 23, "case": "sentence" }));
        assert_eq!(text(&mut host, &first), "Alpha BETA gamma. Delta", "Word capitalizes sentence starts and keeps the rest");
        run(&mut window, &mut host, &id, "doc.change_case", json!({ "paragraph_id": first, "start": 0, "end": 23, "case": "toggle" }));
        assert_eq!(text(&mut host, &first), "aLPHA beta GAMMA. dELTA");
        // A caret changes the word it touches.
        run(&mut window, &mut host, &id, "doc.change_case", json!({ "paragraph_id": first, "start": 8, "end": 8, "case": "upper" }));
        assert_eq!(text(&mut host, &first), "aLPHA BETA GAMMA. dELTA");
        run(&mut window, &mut host, &id, "doc.borders", json!({ "paragraph_id": second, "sides": ["bottom"] }));
        run(&mut window, &mut host, &id, "doc.borders", json!({ "paragraph_id": second, "start": 0, "end": 2, "sides": ["top", "left", "bottom", "right"] }));
        run(&mut window, &mut host, &id, "doc.borders", json!({ "paragraph_id": second, "sides": [] }));
        run(&mut window, &mut host, &id, "doc.shading", json!({ "paragraph_id": second, "color": "#FFFF00" }));
        run(&mut window, &mut host, &id, "doc.shading", json!({ "paragraph_id": second, "start": 3, "end": 5, "color": "none" }));
        select(&mut window, &mut host, &second, 3, 5);
        let (command, args) = dialog_command(&DocxDialog::Hyperlink { url: " https://www.example.com/ ".into(), tooltip: String::new() }).expect("a command");
        run(&mut window, &mut host, &id, command, args);
        assert_eq!(text(&mut host, &second), "둘째 문단 글", "the frame and the link leave the text as it was");
    }

    /// 홈 > 다단계 목록 (record 367): a gallery entry makes the caret's paragraph a list item, the next paragraph's entry joins
    /// that list, and 목록 수준 변경 moves an item to another level with the level's pattern.
    #[test]
    fn the_multilevel_gallery_numbers_levels_as_word() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["첫째 항목", "둘째 항목"]);
        let first = paragraph_id(&mut host, &id, "첫째 항목");
        let second = paragraph_id(&mut host, &id, "둘째 항목");
        for paragraph in [&first, &second] {
            run(&mut window, &mut host, &id, "doc.list_template", json!({ "paragraph_id": paragraph, "template": 2, "level": 0 }));
        }
        run(&mut window, &mut host, &id, "doc.list_template", json!({ "paragraph_id": second, "level": 1 }));
        let lists: Vec<_> = paragraphs(&flow(&mut host, &id)).into_iter().filter_map(|p| p.format.list.clone()).collect();
        assert_eq!(lists.len(), 2, "both are list items: {lists:?}");
        assert_eq!((lists[0].level, lists[1].level), (0, 1));
        // Entry 2's level 1 is "%1.%2.", which the model keeps as the parser reads it.
        assert_eq!(lists[1].marker.as_deref(), Some("%1.%1."));
    }

    /// 홈 > 단락 > 편집 기호 표시 (record 382): the toggle draws ¶ over the rendered page where the layout ends each
    /// paragraph, a space and a tab get their marks, and the document does not change; a second press hides them.
    #[test]
    fn show_marks_draws_the_marks_over_the_page_and_changes_nothing() {
        use crate::app::format_marks::{marks_of, Mark, SpaceKind};
        let mut host = Host::start();
        let (id, _) = document(&mut host, &["가 나\t다", "둘째 문단"]);
        // The page previews are rendered, as in the app.
        let mut window = Window::open_with_previews(&mut host, &id);
        window.app.screen = Screen::Editor;
        window.settled_draw(&mut host, 1.0);
        let revision = host.artifact(&id).revision;
        let pilcrows = |window: &Window| painted(window).iter().filter(|text| text.as_str() == "¶").count();
        assert_eq!(pilcrows(&window), 0, "the marks are hidden at first");
        window.step(&mut host, "view.formatting_marks", json!({})).expect("the marks show");
        window.settled_draw(&mut host, 1.0);
        assert!(pilcrows(&window) >= 2, "a ¶ for each paragraph on the page: {:?}", painted(&window));
        let page = window.app.page_textures.get(&0).expect("the first page is drawn").page.clone();
        let marks = marks_of(&page, &flow(&mut host, &id));
        assert!(marks.iter().any(|mark| matches!(mark, Mark::Space { kind: SpaceKind::Space, .. })), "{marks:?}");
        assert!(marks.iter().any(|mark| matches!(mark, Mark::Space { kind: SpaceKind::Tab, .. })), "{marks:?}");
        assert_eq!(host.artifact(&id).revision, revision, "a view setting: the document does not change");
        // A page's marks are worked out once per revision (record 383): a later frame draws the kept ones, an edit drops them.
        let kept = |window: &Window| {
            let cache = window.app.format_marks_cache.as_ref().expect("the marks are kept");
            (cache.revision(), std::sync::Arc::clone(cache.page(0).expect("page 1's marks are kept")))
        };
        let (at, first) = kept(&window);
        assert_eq!(at, revision);
        window.draw(&mut host, 1.0);
        assert!(std::sync::Arc::ptr_eq(&first, &kept(&window).1), "a later frame draws the kept marks");
        let second = paragraph_id(&mut host, &id, "둘째 문단");
        run(&mut window, &mut host, &id, "doc.paragraph_format", json!({ "paragraph_id": second, "align": "center" }));
        let edited = host.artifact(&id).revision;
        let (at, again) = kept(&window);
        assert_eq!(at, edited, "the edit dropped the marks of the old revision");
        assert!(!std::sync::Arc::ptr_eq(&first, &again));
        assert!(pilcrows(&window) >= 2, "the marks of the new revision are drawn");
        window.step(&mut host, "view.formatting_marks", json!({})).expect("the marks hide");
        window.settled_draw(&mut host, 1.0);
        assert_eq!(pilcrows(&window), 0);
    }

    /// 홈 > 편집 > 모두 선택 (record 384): the body's paragraphs are selected and shaded over the page; 굵게, 가운데 맞춤 and a
    /// style then reach every paragraph, each as one change; the controls that act on one paragraph's characters are off; and
    /// 삭제 leaves one paragraph.
    #[test]
    fn select_all_selects_the_body_and_formatting_reaches_every_paragraph() {
        let mut host = Host::start();
        let (id, _) = document(&mut host, &["첫째 문단", "둘째 문단", "", "넷째 문단"]);
        let mut window = Window::open_with_previews(&mut host, &id);
        window.app.screen = Screen::Editor;
        window.settled_draw(&mut host, 1.0);
        let second = paragraph_id(&mut host, &id, "둘째 문단");
        select(&mut window, &mut host, &second, 1, 1);
        window.step(&mut host, "edit.select_all", json!({})).expect("everything is selected");
        window.settle(&mut host);
        window.settled_draw(&mut host, 1.0);
        let ids: Vec<String> = paragraphs(&flow(&mut host, &id)).into_iter().map(|p| p.id.clone()).collect();
        assert_eq!(ids.len(), 5, "the four and the new document's empty paragraph");
        assert_eq!(window.app.context.as_ref().expect("a context").selection.node_ids, ids, "every paragraph, the empty ones too");
        assert_eq!(window.app.selected_paragraphs(), ids);
        let controls = drawn(&mut window, &mut host);
        let enabled = |label: &str| controls.iter().find(|(name, _)| name == label).map(|(_, on)| *on);
        assert_eq!(enabled("굵게"), Some(true));
        assert_eq!(enabled("가운데 맞춤"), Some(true));
        assert_eq!(enabled("복사"), Some(false), "복사 takes one paragraph's characters");
        assert_eq!(enabled("대/소문자 바꾸기"), Some(false));
        run(&mut window, &mut host, &id, "text.style_range", json!({ "bold": true }));
        run(&mut window, &mut host, &id, "doc.paragraph_format", json!({ "align": "center" }));
        let document = flow(&mut host, &id);
        for p in paragraphs(&document) {
            assert!(p.runs.iter().filter(|run| !run.text.is_empty()).all(|run| run.style.bold), "{}: bold", p.id);
            assert_eq!(p.format.align, "center", "{}", p.id);
        }
        // A click in the text (a caret) ends the selection of paragraphs.
        select(&mut window, &mut host, &second, 0, 0);
        assert!(!window.app.story_selected());
        // 삭제 deletes as the Delete key does (record 396): one paragraph, the body's last, is left.
        window.step(&mut host, "edit.select_all", json!({})).expect("everything is selected");
        window.settle(&mut host);
        window.step(&mut host, "edit.delete", json!({})).expect("deleted");
        window.settle(&mut host);
        assert_eq!(paragraphs(&flow(&mut host, &id)).len(), 1);
    }

    /// Ctrl+A in the middle of typing (record 384): the open paragraph edit keeps what was typed and ends, then the body is
    /// selected.
    #[test]
    fn ctrl_a_while_typing_keeps_the_text_and_selects_the_body() {
        let mut host = Host::start();
        let (id, _) = document(&mut host, &["첫째 문단", "둘째 문단"]);
        let mut window = Window::open_with_previews(&mut host, &id);
        window.app.screen = Screen::Editor;
        window.settled_draw(&mut host, 1.0);
        let second = paragraph_id(&mut host, &id, "둘째 문단");
        let at = designllm_contracts::TextPosition { paragraph_id: second.clone(), grapheme_index: 5, trailing: false };
        assert!(window.app.begin_inline_text_edit(&window.ctx, &second, 0, Some(at)));
        window.frame(&mut host, 1.0, vec![egui::Event::Text("!".into())]);
        let ctrl_a = egui::Event::Key { key: egui::Key::A, physical_key: Some(egui::Key::A), pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND };
        // As `App::update` takes a key: the text input hook, then the registry's shortcuts, then the frame.
        let mut input = crate::app::test_support::screen(1.0, 1280.0, 800.0);
        input.events.push(ctrl_a);
        eframe::App::raw_input_hook(&mut window.app, &window.ctx, &mut input);
        let app = &mut window.app;
        let _ = window.ctx.run(input, |ctx| {
            app.handle_shortcuts(ctx);
            app.draw_frame(ctx);
        });
        for _ in 0..6 {
            window.settle(&mut host);
            window.settled_draw(&mut host, 1.0);
        }
        assert!(window.app.inline_text_edit.is_none(), "the edit ended");
        let texts: Vec<String> = paragraphs(&flow(&mut host, &id)).iter().map(|p| crate::app::doc_tree::paragraph_text(p)).collect();
        assert_eq!(&texts[..2], ["첫째 문단", "둘째 문단!"], "the typed text is kept");
        assert!(window.app.story_selected(), "the body is selected");
        assert_eq!(window.app.selected_paragraphs().len(), texts.len());
    }

    /// 들여쓰기 늘림 on a 모두 선택 selection goes as one selection (record 384): from a plain paragraph, every list item moves
    /// a level, the list's first item too, and the plain paragraphs stay, as Word's button does.
    #[test]
    fn indent_on_select_all_moves_every_list_item_a_level() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["머리 문단", "하나", "둘", "꼬리 문단"]);
        let items = [paragraph_id(&mut host, &id, "하나"), paragraph_id(&mut host, &id, "둘")];
        run(&mut window, &mut host, &id, "doc.list_template", json!({ "paragraph_id": items[0], "template": 2, "level": 0 }));
        run(&mut window, &mut host, &id, "doc.list_template", json!({ "paragraph_id": items[1], "template": 2, "level": 0 }));
        window.step(&mut host, "edit.select_all", json!({})).expect("everything is selected");
        window.settle(&mut host);
        window.settled_draw(&mut host, 1.0);
        run(&mut window, &mut host, &id, "doc.list_indent", json!({ "step": 1 }));
        let document = flow(&mut host, &id);
        let levels: Vec<Option<u8>> = paragraphs(&document).iter().map(|p| p.format.list.as_ref().map(|list| list.level)).collect();
        assert_eq!(levels, [None, Some(1), Some(1), None, None]);
        assert!(paragraphs(&document).iter().filter(|p| p.format.list.is_none()).all(|p| p.format.left_indent == 0));
    }

    /// 홈 > 들여쓰기 늘림/줄임 on list items (record 368, as Word): a later item moves a level and stays in its list, nothing
    /// past level 1; the list's first item and a plain paragraph move by one tab stop.
    #[test]
    fn the_indent_buttons_change_the_level_of_later_list_items() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["첫째 항목", "둘째 항목", "보통 문단"]);
        let ids: Vec<String> = ["첫째 항목", "둘째 항목", "보통 문단"].iter().map(|text| paragraph_id(&mut host, &id, text)).collect();
        for paragraph in &ids[..2] {
            run(&mut window, &mut host, &id, "doc.paragraph_format", json!({ "paragraph_id": paragraph, "list": "numbered" }));
        }
        let format = |host: &mut Host, i: usize| {
            paragraphs(&flow(host, &id)).into_iter().find(|p| p.id == ids[i]).expect("the paragraph").format.clone()
        };
        let first_left = format(&mut host, 0).left_indent;
        run(&mut window, &mut host, &id, "doc.list_indent", json!({ "paragraph_id": ids[1], "step": 1 }));
        assert_eq!(format(&mut host, 1).list.map(|l| l.level), Some(1), "the second item goes a level down");
        run(&mut window, &mut host, &id, "doc.list_indent", json!({ "paragraph_id": ids[1], "step": -1 }));
        assert_eq!(format(&mut host, 1).list.map(|l| l.level), Some(0), "and back up");
        run(&mut window, &mut host, &id, "doc.list_indent", json!({ "paragraph_id": ids[1], "step": -1 }));
        assert_eq!(format(&mut host, 1).list.map(|l| l.level), Some(0), "nothing above level 1");
        run(&mut window, &mut host, &id, "doc.list_indent", json!({ "paragraph_id": ids[0], "step": 1 }));
        assert_eq!(format(&mut host, 0).list.map(|l| l.level), Some(0), "the first item keeps its level");
        assert!(format(&mut host, 0).left_indent > first_left, "and moves right");
        run(&mut window, &mut host, &id, "doc.list_indent", json!({ "paragraph_id": ids[2], "step": 1 }));
        assert_eq!(format(&mut host, 2).left_indent, 36 * designllm_contracts::EMU_PER_PT, "a plain paragraph moves one tab stop");
    }

    /// 홈 > 글꼴 as Word's box (record 364): a Latin font is the Latin face only, so Korean text keeps its face; a Korean font
    /// (by its code pages, or its Hangul name where it is not installed) is the East Asian face too.
    #[test]
    fn the_font_box_keeps_the_hangul_face_for_a_latin_font() {
        assert!(super::super::east_asian_font("바탕") && super::super::east_asian_font("Pretendard"), "Korean fonts");
        assert!(!super::super::east_asian_font("Arial") && !super::super::east_asian_font("Times New Roman"), "Latin fonts");
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["가나다 ABC 가나다 ABC"]);
        let first = paragraph_id(&mut host, &id, "가나다 ABC 가나다 ABC");
        let faces = |host: &mut Host| {
            let p = paragraphs(&flow(host, &id)).into_iter().find(|p| p.id == first).expect("the paragraph").clone();
            (p.runs[0].style.font_family.clone(), p.runs[0].style.east_asia_family.clone())
        };
        let (_, hangul) = faces(&mut host);
        run(&mut window, &mut host, &id, "text.style_range", json!({ "paragraph_id": first, "start": 0, "end": 15, "font_family": "Arial" }));
        assert_eq!(faces(&mut host), ("Arial".to_string(), hangul), "a Latin font leaves the Hangul face");
        run(&mut window, &mut host, &id, "text.style_range", json!({ "paragraph_id": first, "start": 0, "end": 15, "font_family": "바탕" }));
        assert_eq!(faces(&mut host), ("바탕".to_string(), Some("바탕".to_string())), "a Korean font is both faces");
    }

    /// 홈 > 서식 복사 carries what Word's carries (record 363): a caret copies its character's formatting and its paragraph's,
    /// which a caret takes on its word and its paragraph; selected characters copy only the character formatting; a double
    /// click keeps the painter for more than one paint until it is pressed again; a plain source clears what the target had.
    #[test]
    fn the_home_format_painter_carries_what_word_carries() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["Head SRC word tail", "Target one two three", "Fourth one two three"]);
        let first = paragraph_id(&mut host, &id, "Head SRC word tail");
        let second = paragraph_id(&mut host, &id, "Target one two three");
        let third = paragraph_id(&mut host, &id, "Fourth one two three");
        let paragraph = |host: &mut Host, wanted: &str| paragraphs(&flow(host, &id)).into_iter().find(|p| p.id == wanted).expect("the paragraph").clone();
        let run_of = |p: &designllm_contracts::Paragraph, text: &str| p.runs.iter().find(|run| run.text == text).unwrap_or_else(|| panic!("{text} in {:?}", p.runs)).clone();
        let quick = super::super::docx::quick_styles(&flow(&mut host, &id), None);
        let heading = quick.iter().find(|(_, label)| label == "제목 1").expect("제목 1 is in the gallery").0.clone();
        run(&mut window, &mut host, &id, "doc.paragraph_style", json!({ "paragraph_id": first, "style": heading }));
        run(&mut window, &mut host, &id, "doc.paragraph_format", json!({ "paragraph_id": first, "align": "center", "space_after": 18 }));
        let src = json!({ "paragraph_id": first, "start": 5, "end": 8, "bold": true, "italic": true, "color": "#FF0000" });
        run(&mut window, &mut host, &id, "text.style_range", src);
        run(&mut window, &mut host, &id, "text.style_range", json!({ "paragraph_id": first, "start": 5, "end": 8, "highlight": "#FFFF00" }));
        let paint = |window: &mut Window, host: &mut Host, paragraph: &str, start: u32, end: u32| {
            let before = host.artifact(&id).revision;
            window.app.doc_paint(&TextRange { paragraph_id: paragraph.to_owned(), start, end }).expect("the paint is sent");
            window.settle(host);
            window.settled_draw(host, 1.0);
            assert!(host.artifact(&id).revision > before, "the paint changes the document");
        };

        // A caret in SRC, one click, a caret in "one": the word and the paragraph take it; the painter is spent.
        select(&mut window, &mut host, &first, 6, 6);
        window.step(&mut host, "doc.format_painter", json!({})).expect("서식 복사 arms");
        assert!(window.app.doc_painter.is_some());
        paint(&mut window, &mut host, &second, 8, 8);
        assert!(window.app.doc_painter.is_none(), "a single click paints once");
        let p = paragraph(&mut host, &second);
        assert_eq!((p.style_ref.as_deref(), p.format.align.as_str(), p.format.space_after), (Some(heading.as_str()), "center", 18 * designllm_contracts::EMU_PER_PT));
        let one = run_of(&p, "one");
        assert!(one.style.bold && one.style.italic && one.style.color == "#FF0000" && one.style.fill == "#FFFF00", "{:?}", one.style);
        let rest = run_of(&p, "Target ");
        assert!(!rest.style.italic && rest.style.color != "#FF0000", "only the caret's word takes the characters' formatting");

        // Selected characters, double click: every later paint takes only the characters' formatting until it is pressed again.
        select(&mut window, &mut host, &first, 5, 8);
        window.step(&mut host, "doc.format_painter", json!({ "sticky": true })).expect("서식 복사 stays");
        paint(&mut window, &mut host, &third, 0, 6);
        paint(&mut window, &mut host, &third, 7, 10);
        assert!(window.app.doc_painter.is_some(), "a double click keeps the painter");
        let p = paragraph(&mut host, &third);
        assert_eq!((p.style_ref.as_deref(), p.format.align.as_str()), (None, "left"), "characters carry no paragraph formatting");
        assert!(run_of(&p, "Fourth").style.bold && run_of(&p, "one").style.bold && !run_of(&p, " two three").style.bold);
        window.step(&mut host, "doc.format_painter", json!({})).expect("pressed again");
        assert!(window.app.doc_painter.is_none(), "pressing it again turns it off");

        // A caret in the plain third paragraph's "two", on the whole second paragraph: its style, alignment and the
        // characters' formatting go back to the plain ones.
        select(&mut window, &mut host, &third, 12, 12);
        window.step(&mut host, "doc.format_painter", json!({})).expect("서식 복사 arms");
        paint(&mut window, &mut host, &second, 0, 20);
        let p = paragraph(&mut host, &second);
        assert!(p.style_ref.as_deref() != Some(heading.as_str()) && p.format.align == "left", "{:?} {:?}", p.style_ref, p.format);
        assert!(p.runs.iter().all(|run| !run.style.bold && !run.style.italic && run.style.fill == Style::default().fill), "{:?}", p.runs);
    }

    #[test]
    fn word_count_counts_words_characters_and_paragraphs() {
        let mut host = Host::start();
        let (id, _) = document(&mut host, &["가나 다라", "one two three"]);
        let counts = word_count(&flow(&mut host, &id));
        assert_eq!(counts, [5, 15, 18, 2]);
    }

    #[test]
    fn the_date_list_writes_todays_date_in_words_korean_formats() {
        // 2026-12-19 is day 20806 since 1970-01-01, a Saturday.
        let formats = date_formats(20_806);
        assert_eq!(formats[0], "2026-12-19");
        assert_eq!(formats[1], "2026년 12월 19일 토요일");
        assert_eq!(formats[3], "26-12-19");
    }

    #[test]
    fn every_word_tab_command_is_registered() {
        for id in DOCX_TAB_COMMANDS {
            assert!(crate::commands::find(id).is_some(), "{id} is registered");
        }
    }

    /// The controls the frame draws, with their rectangles.
    fn controls(window: &mut Window, host: &mut Host) -> Vec<crate::ui_record::Control> {
        crate::ui_record::begin();
        window.settled_draw(host, 1.0);
        crate::ui_record::finish()
    }

    /// The last drawn control named `label` (in the window's language).
    fn control(window: &mut Window, host: &mut Host, label: &str) -> crate::ui_record::Control {
        let label = crate::i18n::tr(label).to_string();
        controls(window, host).into_iter().rev().find(|control| control.label == label).unwrap_or_else(|| panic!("{label} is drawn"))
    }

    /// 참조 > 미주 삽입 clicked at a caret opens its dialog; the text typed there and 확인 insert an endnote whose mark shows i.
    /// The saved file has Word's reference run, endnotes part, relationship and styles, and the file opened again shows the
    /// mark i. While the document tracks changes 각주 삽입 inserts a tracked footnote (records 430, 425).
    #[test]
    fn references_insert_endnote_click_types_saves_and_reopens() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["첫째 문단", "둘째 문단"]);
        let first = paragraph_id(&mut host, &id, "첫째 문단");
        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "references" })).expect("the tab opens");
        select(&mut window, &mut host, &first, 2, 2);
        let button = control(&mut window, &mut host, "미주 삽입");
        assert!(button.enabled, "a caret in the body");
        window.click(&mut host, 1.0, button.rect.center(), false);
        assert_eq!(open_docx_dialog(&window.ctx), Some(DocxDialog::Endnote { text: String::new() }));
        let field = control(&mut window, &mut host, "내용");
        window.click(&mut host, 1.0, field.rect.center(), false);
        window.frame(&mut host, 1.0, vec![egui::Event::Text("미주 글".into())]);
        assert_eq!(open_docx_dialog(&window.ctx), Some(DocxDialog::Endnote { text: "미주 글".into() }));
        let before = host.artifact(&id).revision;
        let ok = control(&mut window, &mut host, "확인");
        assert!(ok.enabled);
        window.click(&mut host, 1.0, ok.rect.center(), false);
        window.settle(&mut host);
        assert!(window.message().is_none_or(|text| !text.contains("미주")), "{:?}", window.message());
        assert!(host.artifact(&id).revision > before, "확인 changes the document");
        assert_eq!(open_docx_dialog(&window.ctx), None, "the dialog closes");
        let marks = |flow: &FlowDocument| -> Vec<(String, String)> {
            paragraphs(flow).iter().flat_map(|p| p.runs.iter().filter(|r| r.protected).map(|r| (p.id.clone(), r.text.clone()))).collect()
        };
        assert_eq!(marks(&flow(&mut host, &id)), [(first.clone(), "i".to_string())], "the mark goes at the caret and shows i");
        let FlowBlock::Paragraph(p) = &flow(&mut host, &id).sections[0].blocks[0] else { panic!("a paragraph") };
        assert_eq!(p.runs.first().map(|r| r.text.as_str()), Some("첫째"), "the mark is after the caret's two characters");

        // Saved: Word's reference run and endnotes part; opened again: the mark i.
        let dir = std::env::temp_dir().join(format!("designllm-endnote-{}", designllm_contracts::new_id()));
        std::fs::create_dir(&dir).expect("a scratch directory");
        let path = dir.join("endnote.docx");
        let revision = host.artifact(&id).revision;
        host.call("artifact.save", json!({
            "request_id": designllm_contracts::new_id(), "artifact_id": id, "expected_revision": revision,
            "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
        }))
        .expect("saved");
        let bytes = std::fs::read(&path).expect("the saved file");
        // For opening in Word (tests/word-oracle/open_saved.py): DLT_SPLIT_DUMP names a folder for the saved files.
        if let Ok(folder) = std::env::var("DLT_SPLIT_DUMP") {
            std::fs::write(std::path::Path::new(&folder).join("ribbon_endnote.docx"), &bytes).expect("a copy for Word");
        }
        let package = designllm_package::Package::open(&bytes).expect("a package");
        let part = |name: &str| String::from_utf8(package.part(name).unwrap_or_else(|_| panic!("{name}")).to_vec()).expect("UTF-8");
        let document_xml = part("word/document.xml");
        assert!(document_xml.contains(r#"<w:rStyle w:val="EndnoteReference"/></w:rPr><w:endnoteReference w:id="1"/></w:r>"#), "{document_xml}");
        let notes = part("word/endnotes.xml");
        assert!(notes.contains(r#"<w:endnote w:id="1">"#) && notes.contains("<w:endnoteRef/>") && notes.contains("미주 글"), "{notes}");
        assert!(part("word/_rels/document.xml.rels").contains("relationships/endnotes"));

        // While the document tracks changes a note is a tracked insertion (record 425): the buttons stay on, and the saved file
        // has the reference run inside a `w:ins` and the note's runs inside one.
        run(&mut window, &mut host, &id, "doc.track_changes", json!({ "on": true }));
        select(&mut window, &mut host, &first, 1, 1);
        assert!(control(&mut window, &mut host, "미주 삽입").enabled, "tracking changes, an endnote");
        let button = control(&mut window, &mut host, "각주 삽입");
        assert!(button.enabled, "tracking changes, a footnote");
        window.click(&mut host, 1.0, button.rect.center(), false);
        let field = control(&mut window, &mut host, "내용");
        window.click(&mut host, 1.0, field.rect.center(), false);
        window.frame(&mut host, 1.0, vec![egui::Event::Text("추적 각주".into())]);
        let before = host.artifact(&id).revision;
        let ok = control(&mut window, &mut host, "확인");
        window.click(&mut host, 1.0, ok.rect.center(), false);
        window.settle(&mut host);
        assert!(host.artifact(&id).revision > before, "확인 inserts the footnote: {:?}", window.message());
        let tracked = dir.join("tracked.docx");
        let revision = host.artifact(&id).revision;
        host.call("artifact.save", json!({
            "request_id": designllm_contracts::new_id(), "artifact_id": id, "expected_revision": revision,
            "target_path": tracked.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
        }))
        .expect("saved");
        let bytes = std::fs::read(&tracked).expect("the saved file");
        if let Ok(folder) = std::env::var("DLT_SPLIT_DUMP") {
            std::fs::write(std::path::Path::new(&folder).join("ribbon_tracked_footnote.docx"), &bytes).expect("a copy for Word");
        }
        let package = designllm_package::Package::open(&bytes).expect("a package");
        let part = |name: &str| String::from_utf8(package.part(name).unwrap_or_else(|_| panic!("{name}")).to_vec()).expect("UTF-8");
        let document_xml = part("word/document.xml");
        assert!(document_xml.contains(r#"<w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="1"/></w:r></w:ins>"#), "{document_xml}");
        let notes = part("word/footnotes.xml");
        assert!(notes.contains("<w:footnoteRef/>") && notes.contains("추적 각주</w:t></w:r></w:ins>"), "{notes}");
        let opened = host.call("artifact.open", json!({
            "request_id": designllm_contracts::new_id(), "actor": "test", "path": path.to_string_lossy(), "kind": "docx"
        }))
        .expect("opened again");
        let reopened = flow(&mut host, opened["id"].as_str().expect("an id"));
        assert_eq!(marks(&reopened).into_iter().map(|(_, text)| text).collect::<Vec<_>>(), ["i"]);
        let _ = std::fs::remove_dir_all(&dir);

    }

    /// 삽입 > 책갈피 on the selected word: the dialog takes the name and 확인 adds the bookmark; 참조 > 상호 참조 (off until the
    /// document has a bookmark) at a caret in the next paragraph: the dialog lists the bookmark, chosen, with 하이퍼링크로 삽입 on,
    /// and 확인 inserts Word's `REF name \h` field showing the bookmark's text. The saved file has the bookmark and the field, and
    /// the file opened again shows the text. With Track Changes on the cross-reference is a tracked insertion (records 431, 425).
    #[test]
    fn insert_bookmark_and_cross_reference_click_save_and_reopen() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["알파 베타 감마", "참조: "]);
        let first = paragraph_id(&mut host, &id, "알파 베타 감마");
        let second = paragraph_id(&mut host, &id, "참조: ");
        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "references" })).expect("the tab opens");
        assert!(!control(&mut window, &mut host, "상호 참조").enabled, "no bookmark, no cross-reference");
        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "insert" })).expect("the tab opens");
        select(&mut window, &mut host, &first, 3, 5);
        let button = control(&mut window, &mut host, "책갈피");
        assert!(button.enabled);
        window.click(&mut host, 1.0, button.rect.center(), false);
        assert_eq!(open_docx_dialog(&window.ctx), Some(DocxDialog::Bookmark { name: String::new() }));
        let field = control(&mut window, &mut host, "책갈피 이름");
        window.click(&mut host, 1.0, field.rect.center(), false);
        window.frame(&mut host, 1.0, vec![egui::Event::Text("베타_1".into())]);
        let ok = control(&mut window, &mut host, "확인");
        assert!(ok.enabled, "베타_1 is a name Word takes");
        window.click(&mut host, 1.0, ok.rect.center(), false);
        window.settle(&mut host);
        assert_eq!(open_docx_dialog(&window.ctx), None);
        let listed = host.artifact(&id).native.and_then(|n| n.preserved.get(designllm_contracts::DOCX_BOOKMARKS_KEY).cloned());
        assert_eq!(listed, Some(json!([{ "name": "베타_1", "text": "베타" }])));

        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "references" })).expect("the tab opens");
        let second = paragraphs(&flow(&mut host, &id)).iter().find(|p| crate::app::doc_tree::paragraph_text(p) == "참조: ").map(|p| p.id.clone()).unwrap_or(second);
        select(&mut window, &mut host, &second, 4, 4);
        let button = control(&mut window, &mut host, "상호 참조");
        assert!(button.enabled, "the document has a bookmark");
        window.click(&mut host, 1.0, button.rect.center(), false);
        assert_eq!(open_docx_dialog(&window.ctx), Some(DocxDialog::CrossReference { bookmark: "베타_1".into(), hyperlink: true }));
        window.settled_draw(&mut host, 1.0);
        let ok = control(&mut window, &mut host, "확인");
        window.click(&mut host, 1.0, ok.rect.center(), false);
        window.settle(&mut host);
        assert_eq!(open_docx_dialog(&window.ctx), None);
        let texts: Vec<String> = paragraphs(&flow(&mut host, &id)).iter().map(|p| crate::app::doc_tree::paragraph_text(p)).collect();
        assert_eq!(texts[1], "참조: 베타", "the field shows the bookmark's text: {texts:?}");

        let dir = std::env::temp_dir().join(format!("designllm-bookmark-{}", designllm_contracts::new_id()));
        std::fs::create_dir(&dir).expect("a scratch directory");
        let path = dir.join("bookmark.docx");
        let revision = host.artifact(&id).revision;
        host.call("artifact.save", json!({
            "request_id": designllm_contracts::new_id(), "artifact_id": id, "expected_revision": revision,
            "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
        }))
        .expect("saved");
        let bytes = std::fs::read(&path).expect("the saved file");
        if let Ok(folder) = std::env::var("DLT_SPLIT_DUMP") {
            std::fs::write(std::path::Path::new(&folder).join("ribbon_bookmark_ref.docx"), &bytes).expect("a copy for Word");
        }
        let package = designllm_package::Package::open(&bytes).expect("a package");
        let document_xml = String::from_utf8(package.part("word/document.xml").expect("the document part").to_vec()).expect("UTF-8");
        assert!(document_xml.contains(r#"w:name="베타_1"/>"#) && document_xml.contains("<w:bookmarkEnd "), "{document_xml}");
        assert!(document_xml.contains(r#"<w:instrText xml:space="preserve"> REF 베타_1 \h </w:instrText>"#), "{document_xml}");

        // While the document tracks changes (record 425) the cross-reference is a tracked insertion: Word's field with its begin
        // and code runs in one `w:ins`, its separator outside, its result and end in the next `w:ins`. A bookmark is no change.
        run(&mut window, &mut host, &id, "doc.track_changes", json!({ "on": true }));
        select(&mut window, &mut host, &second, 1, 1);
        let button = control(&mut window, &mut host, "상호 참조");
        assert!(button.enabled, "tracking changes, a cross-reference");
        window.click(&mut host, 1.0, button.rect.center(), false);
        window.settled_draw(&mut host, 1.0);
        let ok = control(&mut window, &mut host, "확인");
        window.click(&mut host, 1.0, ok.rect.center(), false);
        window.settle(&mut host);
        let texts: Vec<String> = paragraphs(&flow(&mut host, &id)).iter().map(|p| crate::app::doc_tree::paragraph_text(p)).collect();
        assert_eq!(texts[1], "참베타조: 베타", "{texts:?} {:?}", window.message());
        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "insert" })).expect("the tab opens");
        assert!(control(&mut window, &mut host, "책갈피").enabled, "tracking changes, a bookmark");
        let tracked = dir.join("tracked.docx");
        let revision = host.artifact(&id).revision;
        host.call("artifact.save", json!({
            "request_id": designllm_contracts::new_id(), "artifact_id": id, "expected_revision": revision,
            "target_path": tracked.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
        }))
        .expect("saved");
        let bytes = std::fs::read(&tracked).expect("the saved file");
        if let Ok(folder) = std::env::var("DLT_SPLIT_DUMP") {
            std::fs::write(std::path::Path::new(&folder).join("ribbon_tracked_cross_reference.docx"), &bytes).expect("a copy for Word");
        }
        let package = designllm_package::Package::open(&bytes).expect("a package");
        let document_xml = String::from_utf8(package.part("word/document.xml").expect("the document part").to_vec()).expect("UTF-8");
        let split = r#" REF 베타_1 \h </w:instrText></w:r></w:ins><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:ins "#;
        assert!(document_xml.contains(split) && document_xml.contains(r#"<w:fldChar w:fldCharType="end"/></w:r></w:ins>"#), "{document_xml}");

        let opened = host.call("artifact.open", json!({
            "request_id": designllm_contracts::new_id(), "actor": "test", "path": path.to_string_lossy(), "kind": "docx"
        }))
        .expect("opened again");
        let reopened = flow(&mut host, opened["id"].as_str().expect("an id"));
        let texts: Vec<String> = paragraphs(&reopened).iter().map(|p| crate::app::doc_tree::paragraph_text(p)).collect();
        assert_eq!(texts[..2], ["알파 베타 감마".to_string(), "참조: 베타".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 참조 > 캡션 삽입 with the caret in a table: the dialog opens on 표, 선택한 항목 위 and a title put the caption "표 1: 결과"
    /// in a new paragraph of the caption style above the table; with the caret at the start of a paragraph it opens on 그림 and
    /// the caption goes in at the caret ("그림 1끝"), as Word does without an object selected. The saved file has the `SEQ`
    /// fields and opens again with the same text. While the document tracks changes the caption is a tracked insertion (record
    /// 425).
    #[test]
    fn insert_caption_click_save_and_reopen() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["알파", "끝"]);
        let first = paragraph_id(&mut host, &id, "알파");
        select(&mut window, &mut host, &first, 2, 2);
        run(&mut window, &mut host, &id, "add.table", json!({ "rows": 2, "columns": 2 }));
        let blocks = |host: &mut Host| -> Vec<(String, Option<String>)> {
            flow(host, &id).sections[0]
                .blocks
                .iter()
                .map(|block| match block {
                    FlowBlock::Paragraph(p) => (crate::app::doc_tree::paragraph_text(p), p.style_ref.clone()),
                    FlowBlock::Table(_) => ("[table]".into(), None),
                    _ => ("[other]".into(), None),
                })
                .collect()
        };
        let cell = flow(&mut host, &id).sections[0]
            .blocks
            .iter()
            .find_map(|block| match block {
                FlowBlock::Table(table) => table.rows[0][0].blocks.iter().find_map(|b| match b {
                    FlowBlock::Paragraph(p) => Some(p.id.clone()),
                    _ => None,
                }),
                _ => None,
            })
            .expect("a cell paragraph");
        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "references" })).expect("the tab opens");
        select(&mut window, &mut host, &cell, 0, 0);
        let button = control(&mut window, &mut host, "캡션 삽입");
        assert!(button.enabled);
        window.click(&mut host, 1.0, button.rect.center(), false);
        assert_eq!(open_docx_dialog(&window.ctx), Some(DocxDialog::Caption { label: "표".into(), title: String::new(), above: false, exclude_label: false, number_format: "" }));
        window.settled_draw(&mut host, 1.0);
        let above = control(&mut window, &mut host, "선택한 항목 위");
        window.click(&mut host, 1.0, above.rect.center(), false);
        let roman = control(&mut window, &mut host, "I, II, III, …");
        window.click(&mut host, 1.0, roman.rect.center(), false);
        let field = control(&mut window, &mut host, "캡션 뒤에 붙일 글");
        window.click(&mut host, 1.0, field.rect.center(), false);
        window.frame(&mut host, 1.0, vec![egui::Event::Text(": 결과".into())]);
        let ok = control(&mut window, &mut host, "확인");
        window.click(&mut host, 1.0, ok.rect.center(), false);
        window.settle(&mut host);
        assert_eq!(open_docx_dialog(&window.ctx), None);
        let shown = blocks(&mut host);
        let at = shown.iter().position(|(text, _)| text == "[table]").expect("the table");
        assert_eq!(shown[at - 1], ("표 I: 결과".to_string(), Some("Caption".to_string())), "the caption above the table, numbered I, II, III: {shown:?}");

        let last = paragraph_id(&mut host, &id, "끝");
        select(&mut window, &mut host, &last, 0, 0);
        let button = control(&mut window, &mut host, "캡션 삽입");
        window.click(&mut host, 1.0, button.rect.center(), false);
        assert_eq!(open_docx_dialog(&window.ctx), Some(DocxDialog::Caption { label: "그림".into(), title: String::new(), above: false, exclude_label: false, number_format: "" }));
        window.settled_draw(&mut host, 1.0);
        let ok = control(&mut window, &mut host, "확인");
        window.click(&mut host, 1.0, ok.rect.center(), false);
        window.settle(&mut host);
        let shown = blocks(&mut host);
        assert!(shown.contains(&("그림 1끝".to_string(), Some("Caption".to_string()))), "the caption at the caret: {shown:?}");

        let dir = std::env::temp_dir().join(format!("designllm-caption-{}", designllm_contracts::new_id()));
        std::fs::create_dir(&dir).expect("a scratch directory");
        let path = dir.join("caption.docx");
        let revision = host.artifact(&id).revision;
        host.call("artifact.save", json!({
            "request_id": designllm_contracts::new_id(), "artifact_id": id, "expected_revision": revision,
            "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
        }))
        .expect("saved");
        let bytes = std::fs::read(&path).expect("the saved file");
        if let Ok(folder) = std::env::var("DLT_SPLIT_DUMP") {
            std::fs::write(std::path::Path::new(&folder).join("ribbon_caption.docx"), &bytes).expect("a copy for Word");
        }
        let package = designllm_package::Package::open(&bytes).expect("a package");
        let document_xml = String::from_utf8(package.part("word/document.xml").expect("the document part").to_vec()).expect("UTF-8");
        assert!(document_xml.contains(r#"<w:instrText xml:space="preserve"> SEQ 표 \* ROMAN </w:instrText>"#), "{document_xml}");
        assert!(document_xml.contains(r#"<w:instrText xml:space="preserve"> SEQ 그림 \* ARABIC </w:instrText>"#), "{document_xml}");

        // While the document tracks changes (record 425) the caption is Word's tracked insertion: the paragraph takes the caption
        // style with a `w:pPrChange`, the label and the field's code are one `w:ins`, the result the next; the caption after it
        // takes its new number as a tracked change.
        run(&mut window, &mut host, &id, "doc.track_changes", json!({ "on": true }));
        select(&mut window, &mut host, &first, 1, 1);
        let button = control(&mut window, &mut host, "캡션 삽입");
        assert!(button.enabled, "tracking changes, a caption");
        window.click(&mut host, 1.0, button.rect.center(), false);
        window.settled_draw(&mut host, 1.0);
        let ok = control(&mut window, &mut host, "확인");
        window.click(&mut host, 1.0, ok.rect.center(), false);
        window.settle(&mut host);
        let shown = blocks(&mut host);
        assert!(shown.contains(&("알그림 1파".to_string(), Some("Caption".to_string()))) && shown.contains(&("그림 2끝".to_string(), Some("Caption".to_string()))), "{shown:?}");
        let tracked = dir.join("tracked.docx");
        let revision = host.artifact(&id).revision;
        host.call("artifact.save", json!({
            "request_id": designllm_contracts::new_id(), "artifact_id": id, "expected_revision": revision,
            "target_path": tracked.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
        }))
        .expect("saved");
        let bytes = std::fs::read(&tracked).expect("the saved file");
        if let Ok(folder) = std::env::var("DLT_SPLIT_DUMP") {
            std::fs::write(std::path::Path::new(&folder).join("ribbon_tracked_caption.docx"), &bytes).expect("a copy for Word");
        }
        let package = designllm_package::Package::open(&bytes).expect("a package");
        let tracked_xml = String::from_utf8(package.part("word/document.xml").expect("the document part").to_vec()).expect("UTF-8");
        assert!(tracked_xml.contains(r#"<w:pPr><w:pStyle w:val="Caption"/>"#) && tracked_xml.contains(r#"<w:pPrChange w:id=""#), "{tracked_xml}");
        assert!(tracked_xml.contains(r#"<w:t xml:space="preserve">그림 </w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> SEQ 그림 \* ARABIC </w:instrText></w:r></w:ins><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:ins "#), "{tracked_xml}");
        assert!(tracked_xml.contains("<w:delText"), "the later caption's old number is a tracked deletion: {tracked_xml}");

        let opened = host.call("artifact.open", json!({
            "request_id": designllm_contracts::new_id(), "actor": "test", "path": path.to_string_lossy(), "kind": "docx"
        }))
        .expect("opened again");
        let reopened = flow(&mut host, opened["id"].as_str().expect("an id"));
        let texts: Vec<String> = paragraphs(&reopened).iter().map(|p| crate::app::doc_tree::paragraph_text(p)).collect();
        assert!(texts.contains(&"표 I: 결과".to_string()) && texts.contains(&"그림 1끝".to_string()), "{texts:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 삽입 > 도형: every shape of the gallery is inserted by its own entry, and the saved file has its preset geometry.
    #[test]
    fn every_shape_of_the_gallery_is_inserted_and_saved() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["알파 베타"]);
        let first = paragraph_id(&mut host, &id, "알파 베타");
        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "insert" })).expect("the tab opens");
        for (label, _) in SHAPES {
            select(&mut window, &mut host, &first, 1, 1);
            for name in ["도형", label] {
                window.settled_draw(&mut host, 1.0);
                let entry = control(&mut window, &mut host, name);
                assert!(entry.enabled, "{name}");
                window.click(&mut host, 1.0, entry.rect.center(), false);
                window.settle(&mut host);
            }
        }
        let (xml, texts) = crate::app::story_enter_tests::save_and_reopen(&mut window, &mut host, &id);
        for preset in ["line", "rect", "roundRect", "ellipse", "triangle", "diamond", "rightArrow", "leftArrow", "star5", "wedgeRectCallout"] {
            assert!(xml.contains(&format!(r#"prst="{preset}""#)), "{preset}: {xml}");
        }
        assert_eq!(texts, [format!("알{}파 베타", "\u{FFFC}".repeat(SHAPES.len()))], "each stands at the caret");
    }

    /// 레이아웃 > 나누기 > 단: the text after the caret goes on in the next column. Off in a table cell, where the engine takes none.
    #[test]
    fn a_column_break_goes_in_at_the_caret() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["알파 베타"]);
        let first = paragraph_id(&mut host, &id, "알파 베타");
        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "page_layout" })).expect("the tab opens");
        select(&mut window, &mut host, &first, 3, 3);
        for name in ["나누기", "단 나누기"] {
            window.settled_draw(&mut host, 1.0);
            let entry = control(&mut window, &mut host, name);
            assert!(entry.enabled, "{name}");
            window.click(&mut host, 1.0, entry.rect.center(), false);
            window.settle(&mut host);
        }
        let notice = window.app.notices.current(std::time::Instant::now()).map(|notice| notice.text.clone());
        let (xml, _) = crate::app::story_enter_tests::save_and_reopen(&mut window, &mut host, &id);
        let at = xml.find(r#"<w:br w:type="column"/>"#).unwrap_or_else(|| panic!("a column break ({notice:?}): {xml}"));
        assert!(xml.find("알파").expect("알파") < at && at < xml.find("베타").expect("베타"), "{xml}");

        // With a selection over several paragraphs the break goes in at its end, not in the document's first paragraph.
        let (id, mut window, [_, second, third]) = crate::app::story_range_tests::three(&mut host);
        crate::app::story_range_tests::select(&mut window, &mut host, (&second, 1), (&third, 2));
        window.step(&mut host, "doc.column_break", json!({})).expect("a column break");
        let (xml, _) = crate::app::story_enter_tests::save_and_reopen(&mut window, &mut host, &id);
        let places = ["가나다라", "마바사", "아자", r#"<w:br w:type="column"/>"#, "차<"].map(|part| xml.find(part).unwrap_or_else(|| panic!("{part}: {xml}")));
        assert!(places.is_sorted(), "{xml}");
    }

    /// 삽입 > 텍스트 상자 at a caret: the dialog takes the box's text (확인 is off while it is empty) and its 텍스트 줄 바꿈, and
    /// puts Word's text box at the caret, here floating with square wrap (record 438). The saved file has the box with the
    /// typed text and its VML fallback, and opens again with it. While the document tracks changes the box is a tracked
    /// insertion (record 425).
    #[test]
    fn insert_text_box_click_type_save_and_reopen() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["알파 베타"]);
        let first = paragraph_id(&mut host, &id, "알파 베타");
        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "insert" })).expect("the tab opens");
        select(&mut window, &mut host, &first, 3, 3);
        let button = control(&mut window, &mut host, "텍스트 상자");
        assert!(button.enabled);
        window.click(&mut host, 1.0, button.rect.center(), false);
        assert_eq!(open_docx_dialog(&window.ctx), Some(DocxDialog::TextBox { text: String::new(), wrap: "inline" }));
        window.settled_draw(&mut host, 1.0);
        assert!(!control(&mut window, &mut host, "확인").enabled, "no text, no box");
        let field = control(&mut window, &mut host, "상자에 넣을 글");
        window.click(&mut host, 1.0, field.rect.center(), false);
        window.frame(&mut host, 1.0, vec![egui::Event::Text("상자 글".into())]);
        let square = control(&mut window, &mut host, "정사각형");
        window.click(&mut host, 1.0, square.rect.center(), false);
        assert_eq!(open_docx_dialog(&window.ctx), Some(DocxDialog::TextBox { text: "상자 글".into(), wrap: "square" }));
        let ok = control(&mut window, &mut host, "확인");
        assert!(ok.enabled);
        window.click(&mut host, 1.0, ok.rect.center(), false);
        window.settle(&mut host);
        assert_eq!(open_docx_dialog(&window.ctx), None);

        let dir = std::env::temp_dir().join(format!("designllm-text-box-{}", designllm_contracts::new_id()));
        std::fs::create_dir(&dir).expect("a scratch directory");
        let path = dir.join("text_box.docx");
        let revision = host.artifact(&id).revision;
        host.call("artifact.save", json!({
            "request_id": designllm_contracts::new_id(), "artifact_id": id, "expected_revision": revision,
            "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
        }))
        .expect("saved");
        let bytes = std::fs::read(&path).expect("the saved file");
        if let Ok(folder) = std::env::var("DLT_SPLIT_DUMP") {
            std::fs::write(std::path::Path::new(&folder).join("ribbon_text_box.docx"), &bytes).expect("a copy for Word");
        }
        let read = |bytes: &[u8]| {
            let package = designllm_package::Package::open(bytes).expect("a package");
            String::from_utf8(package.part("word/document.xml").expect("the document part").to_vec()).expect("UTF-8")
        };
        let document_xml = read(&bytes);
        assert!(document_xml.contains(r#"<w:t xml:space="preserve">알파 </w:t></w:r><w:r><w:rPr><w:noProof/></w:rPr><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor "#), "the box at the caret: {document_xml}");
        assert!(document_xml.contains(r#"<wp:wrapSquare wrapText="bothSides"/>"#) && document_xml.contains(r#"<w10:wrap type="square"/>"#), "square wrap, in the choice and the fallback: {document_xml}");
        assert!(document_xml.contains(r#"<w:txbxContent><w:p><w:r><w:t xml:space="preserve">상자 글</w:t></w:r></w:p></w:txbxContent>"#), "{document_xml}");

        // While the document tracks changes (record 425) the box is Word's tracked insertion: its run inside a `w:ins`, the run of
        // its text inside a `w:ins` of its own.
        run(&mut window, &mut host, &id, "doc.track_changes", json!({ "on": true }));
        let first = paragraphs(&flow(&mut host, &id))[0].id.clone();
        select(&mut window, &mut host, &first, 1, 1);
        let button = control(&mut window, &mut host, "텍스트 상자");
        assert!(button.enabled, "tracking changes, a text box");
        window.click(&mut host, 1.0, button.rect.center(), false);
        window.settled_draw(&mut host, 1.0);
        let field = control(&mut window, &mut host, "상자에 넣을 글");
        window.click(&mut host, 1.0, field.rect.center(), false);
        window.frame(&mut host, 1.0, vec![egui::Event::Text("추적 상자".into())]);
        let ok = control(&mut window, &mut host, "확인");
        window.click(&mut host, 1.0, ok.rect.center(), false);
        window.settle(&mut host);
        assert_eq!(open_docx_dialog(&window.ctx), None);
        let tracked = dir.join("tracked.docx");
        let revision = host.artifact(&id).revision;
        host.call("artifact.save", json!({
            "request_id": designllm_contracts::new_id(), "artifact_id": id, "expected_revision": revision,
            "target_path": tracked.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
        }))
        .expect("saved");
        let bytes = std::fs::read(&tracked).expect("the saved file");
        if let Ok(folder) = std::env::var("DLT_SPLIT_DUMP") {
            std::fs::write(std::path::Path::new(&folder).join("ribbon_tracked_text_box.docx"), &bytes).expect("a copy for Word");
        }
        let tracked_xml = read(&bytes);
        assert_eq!(tracked_xml.matches("<wps:txbx>").count(), 2, "{tracked_xml}");
        let at = tracked_xml.find("추적 상자").expect("the new box's text");
        let before = &tracked_xml[..at];
        let run_at = before.rfind(r#"<w:r><w:rPr><w:noProof/></w:rPr><mc:AlternateContent>"#).expect("the new box's run");
        assert!(before[before[..run_at].rfind('<').unwrap()..].starts_with("<w:ins "), "the box's run in a w:ins: {tracked_xml}");
        assert!(before[before.rfind("<w:txbxContent>").unwrap()..].contains("<w:p><w:ins "), "the box's text in a w:ins: {tracked_xml}");

        let opened = host.call("artifact.open", json!({
            "request_id": designllm_contracts::new_id(), "actor": "test", "path": path.to_string_lossy(), "kind": "docx"
        }))
        .expect("opened again");
        let opened_id = opened["id"].as_str().expect("an id").to_owned();
        let revision = host.artifact(&opened_id).revision;
        let again = dir.join("again.docx");
        host.call("artifact.save", json!({
            "request_id": designllm_contracts::new_id(), "artifact_id": opened_id, "expected_revision": revision,
            "target_path": again.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
        }))
        .expect("saved again");
        assert!(read(&std::fs::read(&again).expect("the file saved again")).contains("<w:t xml:space=\"preserve\">상자 글</w:t>"), "the box stays");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 디자인 > 워터마크 > 초안 1 puts Word's diagonal 초안 watermark in the header (a new default header here); the saved file
    /// has it and opens again with it; 워터마크 제거 takes it out; the button is off while the document tracks changes (record 435).
    #[test]
    fn design_watermark_click_save_reopen_and_remove() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["알파 베타"]);
        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "design" })).expect("the tab opens");
        let button = control(&mut window, &mut host, "워터마크");
        assert!(button.enabled);
        window.click(&mut host, 1.0, button.rect.center(), false);
        let entry = control(&mut window, &mut host, "초안 1");
        window.click(&mut host, 1.0, entry.rect.center(), false);
        window.settle(&mut host);
        assert_eq!(window.message(), None);

        let dir = std::env::temp_dir().join(format!("designllm-watermark-{}", designllm_contracts::new_id()));
        std::fs::create_dir(&dir).expect("a scratch directory");
        let save = |host: &mut Host, artifact: &str, name: &str| {
            let path = dir.join(name);
            let revision = host.artifact(artifact).revision;
            host.call("artifact.save", json!({
                "request_id": designllm_contracts::new_id(), "artifact_id": artifact, "expected_revision": revision,
                "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
            }))
            .expect("saved");
            let bytes = std::fs::read(&path).expect("the saved file");
            if let Ok(folder) = std::env::var("DLT_SPLIT_DUMP") {
                std::fs::write(std::path::Path::new(&folder).join(format!("ribbon_{name}")), &bytes).expect("a copy for Word");
            }
            let package = designllm_package::Package::open(&bytes).expect("a package");
            let headers: String = package
                .names()
                .iter()
                .filter(|n| n.starts_with("word/header"))
                .map(|n| String::from_utf8(package.part(n).expect("a header").to_vec()).expect("UTF-8"))
                .collect();
            (path, headers)
        };
        let (path, headers) = save(&mut host, &id, "watermark.docx");
        assert!(headers.contains(r#"<w:docPartGallery w:val="Watermarks"/>"#), "{headers}");
        assert!(headers.contains(r#"width:412.4pt;height:247.45pt;rotation:315;"#) && headers.contains(r#"string="초안""#), "{headers}");

        let opened = host.call("artifact.open", json!({
            "request_id": designllm_contracts::new_id(), "actor": "test", "path": path.to_string_lossy(), "kind": "docx"
        }))
        .expect("opened again");
        let opened_id = opened["id"].as_str().expect("an id").to_owned();
        let (_, again) = save(&mut host, &opened_id, "again.docx");
        assert!(again.contains(r#"string="초안""#), "the watermark stays");

        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "design" })).expect("the tab opens");
        let button = control(&mut window, &mut host, "워터마크");
        window.click(&mut host, 1.0, button.rect.center(), false);
        let remove = control(&mut window, &mut host, "워터마크 제거");
        window.click(&mut host, 1.0, remove.rect.center(), false);
        window.settle(&mut host);
        let (_, removed) = save(&mut host, &id, "removed.docx");
        assert!(!removed.contains("PowerPlusWaterMarkObject") && !removed.contains("<w:sdt"), "{removed}");

        run(&mut window, &mut host, &id, "doc.track_changes", json!({ "on": true }));
        assert!(!control(&mut window, &mut host, "워터마크").enabled, "tracking changes, no watermark");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 디자인 > 페이지 색 > 노랑 writes Word's `w:background` first in the document, the page is painted yellow, the saved file
    /// opens again with it; 색 없음 takes it out; the button is off while the document tracks changes (record 436).
    #[test]
    fn design_page_color_click_save_reopen_and_take_away() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["알파 베타"]);
        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "design" })).expect("the tab opens");
        let button = control(&mut window, &mut host, "페이지 색");
        assert!(button.enabled);
        window.click(&mut host, 1.0, button.rect.center(), false);
        let yellow = control(&mut window, &mut host, "노랑");
        window.click(&mut host, 1.0, yellow.rect.center(), false);
        window.settle(&mut host);
        assert_eq!(window.message(), None);

        let dir = std::env::temp_dir().join(format!("designllm-page-color-{}", designllm_contracts::new_id()));
        std::fs::create_dir(&dir).expect("a scratch directory");
        let save = |host: &mut Host, artifact: &str, name: &str| {
            let path = dir.join(name);
            let revision = host.artifact(artifact).revision;
            host.call("artifact.save", json!({
                "request_id": designllm_contracts::new_id(), "artifact_id": artifact, "expected_revision": revision,
                "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
            }))
            .expect("saved");
            let bytes = std::fs::read(&path).expect("the saved file");
            if let Ok(folder) = std::env::var("DLT_SPLIT_DUMP") {
                std::fs::write(std::path::Path::new(&folder).join(format!("ribbon_{name}")), &bytes).expect("a copy for Word");
            }
            let package = designllm_package::Package::open(&bytes).expect("a package");
            (path, String::from_utf8(package.part("word/document.xml").expect("the document").to_vec()).expect("UTF-8"))
        };
        let (path, document) = save(&mut host, &id, "page_color.docx");
        assert!(document.contains(r#"<w:background w:color="FFFF00"/><w:body>"#), "{document}");

        let opened = host.call("artifact.open", json!({
            "request_id": designllm_contracts::new_id(), "actor": "test", "path": path.to_string_lossy(), "kind": "docx"
        }))
        .expect("opened again");
        let opened_id = opened["id"].as_str().expect("an id").to_owned();
        let (_, again) = save(&mut host, &opened_id, "page_color_again.docx");
        assert!(again.contains(r#"<w:background w:color="FFFF00"/>"#), "the colour stays");

        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "design" })).expect("the tab opens");
        let button = control(&mut window, &mut host, "페이지 색");
        window.click(&mut host, 1.0, button.rect.center(), false);
        let none = control(&mut window, &mut host, "색 없음");
        window.click(&mut host, 1.0, none.rect.center(), false);
        window.settle(&mut host);
        let (_, removed) = save(&mut host, &id, "page_color_removed.docx");
        assert!(!removed.contains("w:background"), "{removed}");

        run(&mut window, &mut host, &id, "doc.track_changes", json!({ "on": true }));
        assert!(!control(&mut window, &mut host, "페이지 색").enabled, "tracking changes, no page colour");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 보기 > 표시 > 눈금자 and 탐색 창 (record 472), Word's check boxes. 눈금자 gives the rulers a strip at the board's top and
    /// left (the board moves right and down by the ruler's thickness) and gives it back when cleared; 탐색 창 shows the left
    /// sidebar on its 목차 tab (the headings) and closes it. Neither changes the document.
    #[test]
    fn view_ruler_and_navigation_pane_check_boxes() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["알파 베타"]);
        let revision = host.artifact(&id).revision;
        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "view" })).expect("the tab opens");
        window.settled_draw(&mut host, 1.0);
        let before = window.app.board_rect.expect("the board");
        let click = |window: &mut Window, host: &mut Host, label: &str| {
            let control = control(window, host, label);
            assert!(control.enabled, "{label}");
            window.click(host, 1.0, control.rect.center(), false);
            window.settle(host);
            window.settled_draw(host, 1.0);
        };
        click(&mut window, &mut host, "눈금자");
        assert!(window.app.view_ref().ruler);
        let ruled = window.app.board_rect.expect("the board");
        let thickness = crate::app::ruler::RULER;
        assert_eq!((ruled.left() - before.left(), ruled.top() - before.top(), ruled.right(), ruled.bottom()), (thickness, thickness, before.right(), before.bottom()));
        click(&mut window, &mut host, "눈금자");
        assert!(!window.app.view_ref().ruler);
        assert_eq!(window.app.board_rect, Some(before), "the strips go");

        window.app.pick_left_tab(crate::app::board::LeftTab::Ai);
        window.settled_draw(&mut host, 1.0);
        assert!(!window.app.navigation_pane_shown(), "the AI tab is not the navigation pane");
        click(&mut window, &mut host, "탐색 창");
        assert!(window.app.view_ref().left_open && window.app.view_ref().left_tab == crate::app::board::LeftTab::Layers);
        assert!(window.app.navigation_pane_shown());
        click(&mut window, &mut host, "탐색 창");
        assert!(!window.app.view_ref().left_open, "cleared, the sidebar closes");
        assert_eq!(host.artifact(&id).revision, revision, "view settings only");
    }

    /// 홈 > 균등 분할 at a caret distributes the caret's paragraph: the ribbon shows 균등 분할 on, the saved file has Word's
    /// `<w:jc w:val="distribute"/>`; 양쪽 맞춤 then writes `both` (record 471).
    #[test]
    fn home_distribute_click_shows_saves_and_back_to_justify() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["알파 베타"]);
        let first = paragraph_id(&mut host, &id, "알파 베타");
        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "home" })).expect("the tab opens");
        let jc_after = |window: &mut Window, host: &mut Host, label: &str| -> String {
            select(window, host, &first, 2, 2);
            let button = control(window, host, label);
            assert!(button.enabled, "{label}");
            window.click(host, 1.0, button.rect.center(), false);
            window.settle(host);
            assert_eq!(window.message(), None);
            let revision = host.artifact(&id).revision;
            let dir = std::env::temp_dir().join(format!("designllm-distribute-{}", designllm_contracts::new_id()));
            std::fs::create_dir(&dir).expect("a scratch directory");
            let path = dir.join("distribute.docx");
            host.call("artifact.save", json!({
                "request_id": designllm_contracts::new_id(), "artifact_id": id, "expected_revision": revision,
                "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
            }))
            .expect("saved");
            let bytes = std::fs::read(&path).expect("the saved file");
            if let Ok(folder) = std::env::var("DLT_SPLIT_DUMP") {
                std::fs::write(std::path::Path::new(&folder).join(format!("ribbon_jc_{}.docx", if label == "균등 분할" { "distribute" } else { "justify" })), &bytes).expect("a copy for Word");
            }
            let _ = std::fs::remove_dir_all(&dir);
            let package = designllm_package::Package::open(&bytes).expect("a package");
            let document = String::from_utf8(package.part("word/document.xml").expect("the document part").to_vec()).expect("UTF-8");
            let paragraph = document.split("<w:p>").chain(document.split("<w:p ")).map(|p| p.split("</w:p>").next().unwrap_or("")).find(|p| p.contains("알파 베타")).expect("the paragraph").to_owned();
            paragraph.split("<w:jc w:val=\"").nth(1).and_then(|rest| rest.split('"').next()).unwrap_or("").to_owned()
        };
        assert_eq!(jc_after(&mut window, &mut host, "균등 분할"), "distribute");
        let shown = |host: &mut Host| {
            let range = TextRange { paragraph_id: first.clone(), start: 2, end: 2 };
            super::super::docx::docx_state(&flow(host, &id), Some(&range)).align
        };
        assert_eq!(shown(&mut host), "distribute", "the ribbon shows 균등 분할 on");
        assert_eq!(jc_after(&mut window, &mut host, "양쪽 맞춤"), "both");
        assert_eq!(shown(&mut host), "justify");
    }

    /// 삽입 > 일러스트레이션 > 도형 > 타원 at a caret puts Word's oval in front of the text at the caret's paragraph: the saved
    /// file has the `wps` oval with Word's style and its VML, and the page draws it in the theme's accent 1; the button is off
    /// while the document tracks changes (record 470).
    #[test]
    fn insert_shape_click_save_and_draw() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["알파 베타"]);
        let first = paragraph_id(&mut host, &id, "알파 베타");
        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "insert" })).expect("the tab opens");
        select(&mut window, &mut host, &first, 2, 2);
        let button = control(&mut window, &mut host, "도형");
        assert!(button.enabled);
        window.click(&mut host, 1.0, button.rect.center(), false);
        let oval = control(&mut window, &mut host, "타원");
        window.click(&mut host, 1.0, oval.rect.center(), false);
        window.settle(&mut host);
        assert_eq!(window.message(), None);
        let revision = host.artifact(&id).revision;
        let snapshot = host
            .call("render.get", json!({ "artifact_id": id, "expected_revision": revision, "page_index": 0, "profile": { "dpi": 72, "transparent": false } }))
            .expect("the page renders");
        let primitives = snapshot["scene"]["pages"][0]["primitives"].to_string();
        assert!(primitives.contains(r#""shape":"ellipse""#) && primitives.contains("#4472C4"), "the oval in accent 1: {primitives}");

        let dir = std::env::temp_dir().join(format!("designllm-shape-{}", designllm_contracts::new_id()));
        std::fs::create_dir(&dir).expect("a scratch directory");
        let path = dir.join("shape.docx");
        host.call("artifact.save", json!({
            "request_id": designllm_contracts::new_id(), "artifact_id": id, "expected_revision": revision,
            "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
        }))
        .expect("saved");
        let bytes = std::fs::read(&path).expect("the saved file");
        if let Ok(folder) = std::env::var("DLT_SPLIT_DUMP") {
            std::fs::write(std::path::Path::new(&folder).join("ribbon_shape.docx"), &bytes).expect("a copy for Word");
        }
        let package = designllm_package::Package::open(&bytes).expect("a package");
        let document = String::from_utf8(package.part("word/document.xml").expect("the document part").to_vec()).expect("UTF-8");
        assert!(document.contains(r#"알파</w:t></w:r><w:r><w:rPr><w:noProof/></w:rPr><mc:AlternateContent>"#), "the oval at the caret: {document}");
        assert!(document.contains(r#"<a:prstGeom prst="ellipse">"#) && document.contains("<v:oval "), "{document}");

        run(&mut window, &mut host, &id, "doc.track_changes", json!({ "on": true }));
        assert!(!control(&mut window, &mut host, "도형").enabled, "tracking changes, no shape");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 참조 > 각주 > 미주 위치 > 구역 끝 writes Word's `<w:pos w:val="sectEnd"/>` in the settings' `w:endnotePr` and the menu
    /// shows the choice; the saved file opens again with it; 문서 끝 takes it out; the button is off while the document tracks
    /// changes (record 440).
    #[test]
    fn references_endnote_position_click_save_reopen_and_back() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["알파 베타"]);
        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "references" })).expect("the tab opens");
        let settings = |host: &mut Host, artifact: &str, name: &str| {
            let dir = std::env::temp_dir().join(format!("designllm-endnote-position-{}", designllm_contracts::new_id()));
            std::fs::create_dir(&dir).expect("a scratch directory");
            let path = dir.join(name);
            let revision = host.artifact(artifact).revision;
            host.call("artifact.save", json!({
                "request_id": designllm_contracts::new_id(), "artifact_id": artifact, "expected_revision": revision,
                "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
            }))
            .expect("saved");
            let bytes = std::fs::read(&path).expect("the saved file");
            if let Ok(folder) = std::env::var("DLT_SPLIT_DUMP") {
                std::fs::write(std::path::Path::new(&folder).join(format!("ribbon_{name}")), &bytes).expect("a copy for Word");
            }
            let package = designllm_package::Package::open(&bytes).expect("a package");
            (path, String::from_utf8(package.part("word/settings.xml").expect("the settings").to_vec()).expect("UTF-8"))
        };
        let section_end = |host: &mut Host, artifact: &str| {
            host.artifact(artifact).native.and_then(|native| native.preserved.get(designllm_contracts::DOCX_ENDNOTES_SECTION_END_KEY).cloned())
        };
        let button = control(&mut window, &mut host, "미주 위치");
        assert!(button.enabled);
        window.click(&mut host, 1.0, button.rect.center(), false);
        let pick = control(&mut window, &mut host, "구역 끝");
        window.click(&mut host, 1.0, pick.rect.center(), false);
        window.settle(&mut host);
        assert_eq!(window.message(), None);
        assert_eq!(section_end(&mut host, &id), Some(json!(true)));
        let (path, saved) = settings(&mut host, &id, "endnote_position.docx");
        assert!(saved.contains(r#"<w:endnotePr><w:pos w:val="sectEnd"/>"#), "{saved}");

        let opened = host.call("artifact.open", json!({
            "request_id": designllm_contracts::new_id(), "actor": "test", "path": path.to_string_lossy(), "kind": "docx"
        }))
        .expect("opened again");
        let opened_id = opened["id"].as_str().expect("an id").to_owned();
        assert_eq!(section_end(&mut host, &opened_id), Some(json!(true)), "the reopened file keeps it");

        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "references" })).expect("the tab opens");
        let button = control(&mut window, &mut host, "미주 위치");
        window.click(&mut host, 1.0, button.rect.center(), false);
        let pick = control(&mut window, &mut host, "문서 끝");
        window.click(&mut host, 1.0, pick.rect.center(), false);
        window.settle(&mut host);
        assert_eq!(window.message(), None);
        assert_eq!(section_end(&mut host, &id), None);
        let (_, back) = settings(&mut host, &id, "endnote_position_back.docx");
        assert!(!back.contains("sectEnd"), "{back}");

        run(&mut window, &mut host, &id, "doc.track_changes", json!({ "on": true }));
        assert!(!control(&mut window, &mut host, "미주 위치").enabled, "tracking changes, no endnote position");
    }

    /// 디자인 > 페이지 테두리: 이중선, 1½ pt, 빨강, 상자 writes Word's `w:pgBorders` in the section and the page shows the lines;
    /// the saved file opens again with them; 없음 takes them out; the button is off while the document tracks changes (record
    /// 437).
    #[test]
    fn design_page_border_click_save_reopen_and_take_away() {
        let mut host = Host::start();
        let (id, mut window) = document(&mut host, &["알파 베타"]);
        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "design" })).expect("the tab opens");
        let button = control(&mut window, &mut host, "페이지 테두리");
        assert!(button.enabled);
        window.click(&mut host, 1.0, button.rect.center(), false);
        for pick in ["이중선", "1½ pt", "빨강", "상자"] {
            let control = control(&mut window, &mut host, pick);
            window.click(&mut host, 1.0, control.rect.center(), false);
        }
        window.settle(&mut host);
        assert_eq!(window.message(), None);

        let dir = std::env::temp_dir().join(format!("designllm-page-border-{}", designllm_contracts::new_id()));
        std::fs::create_dir(&dir).expect("a scratch directory");
        let save = |host: &mut Host, artifact: &str, name: &str| {
            let path = dir.join(name);
            let revision = host.artifact(artifact).revision;
            host.call("artifact.save", json!({
                "request_id": designllm_contracts::new_id(), "artifact_id": artifact, "expected_revision": revision,
                "target_path": path.to_string_lossy(), "overwrite": false, "expected_target_hash": null,
            }))
            .expect("saved");
            let bytes = std::fs::read(&path).expect("the saved file");
            if let Ok(folder) = std::env::var("DLT_SPLIT_DUMP") {
                std::fs::write(std::path::Path::new(&folder).join(format!("ribbon_{name}")), &bytes).expect("a copy for Word");
            }
            let package = designllm_package::Package::open(&bytes).expect("a package");
            (path, String::from_utf8(package.part("word/document.xml").expect("the document").to_vec()).expect("UTF-8"))
        };
        let (path, document) = save(&mut host, &id, "page_border.docx");
        let side = r#"<w:top w:val="double" w:sz="12" w:space="24" w:color="FF0000"/>"#;
        assert!(document.contains(&format!(r#"<w:pgBorders w:offsetFrom="page">{side}"#)), "{document}");
        let red_lines = |host: &mut Host, artifact: &str| {
            let revision = host.artifact(artifact).revision;
            let snapshot = host
                .call("render.get", json!({ "artifact_id": artifact, "expected_revision": revision, "page_index": 0, "profile": { "dpi": 72, "transparent": false } }))
                .expect("the page renders");
            snapshot["scene"]["pages"][0]["primitives"].to_string().matches(r##""#FF0000""##).count()
        };
        assert!(red_lines(&mut host, &id) >= 8, "two red rings of four sides");

        let opened = host.call("artifact.open", json!({
            "request_id": designllm_contracts::new_id(), "actor": "test", "path": path.to_string_lossy(), "kind": "docx"
        }))
        .expect("opened again");
        let opened_id = opened["id"].as_str().expect("an id").to_owned();
        let (_, again) = save(&mut host, &opened_id, "page_border_again.docx");
        assert!(again.contains(side), "the border stays");

        window.step(&mut host, "nav.ribbon_tab", json!({ "tab": "design" })).expect("the tab opens");
        let button = control(&mut window, &mut host, "페이지 테두리");
        window.click(&mut host, 1.0, button.rect.center(), false);
        let none = control(&mut window, &mut host, "없음");
        window.click(&mut host, 1.0, none.rect.center(), false);
        window.settle(&mut host);
        let (_, removed) = save(&mut host, &id, "page_border_removed.docx");
        assert!(!removed.contains("pgBorders"), "{removed}");
        assert_eq!(red_lines(&mut host, &id), 0);

        run(&mut window, &mut host, &id, "doc.track_changes", json!({ "on": true }));
        assert!(!control(&mut window, &mut host, "페이지 테두리").enabled, "tracking changes, no page border");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
