//! The print preview of a workbook (`workbook.page_preview`): one page at a time of the engine's own layout. A page is asked for
//! with `render.get` (the scene's `total_pages` is the page count), its PNG is read with `asset.read`, and the window shows the
//! picture with previous and next buttons. The page-break preview switch (`workbook.page_break_preview`) lives here too, because
//! the grid reads it to draw the page boundaries.

use super::*;
use crate::rpc::RpcPayload;
use designllm_contracts::{RenderProfile, RenderRequest, RenderSnapshot, Worksheet};
use eframe::egui::{self, Color32, Context, Id, Rect, Sense};
use serde_json::Value;

/// Dots per inch of the preview's page images.
const PREVIEW_DPI: u32 = 144;

/// What a preview request is for, so that its reply is read as a page or as its picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrintTicket {
    /// The engine's layout of one page (`render.get`).
    Render { page_index: u32 },
    /// The PNG of that page (`asset.read`).
    Asset { page_index: u32 },
}

/// The print preview of one workbook, open until its window is closed.
#[derive(Clone)]
pub(super) struct Preview {
    /// The revision the pages are rendered at; a newer revision is asked for again.
    pub(super) revision: u64,
    /// Zero-based index of the page shown or asked for.
    pub(super) page: u32,
    /// Pages in the engine's layout of the revision, once a page has been rendered.
    pub(super) total: Option<u32>,
    /// The ticket of the request the preview waits for.
    pub(super) latest: Option<u64>,
    pub(super) image: Option<egui::TextureHandle>,
    pub(super) failed: Option<String>,
}

/// The page-level view state of one workbook (the grid's `page` field).
#[derive(Clone, Default)]
pub(super) struct PageState {
    /// Page boundaries drawn over the grid (`workbook.page_break_preview`).
    pub(super) break_preview: bool,
    /// The print preview window, while it is open.
    pub(super) preview: Option<Preview>,
    /// The page boundaries of the last sheet asked for, kept until the sheet or its revision changes.
    breaks: Option<BreakCache>,
}

/// The page boundaries of one sheet at one revision: the first rows and first columns of the pages after the first.
#[derive(Clone)]
struct BreakCache {
    sheet: usize,
    revision: u64,
    rows: Vec<u32>,
    cols: Vec<u32>,
}

/// The renderer that measures the text for the page-break preview: the bundled fonts with the installed fallbacks, as the print
/// path has them. Loaded once; `None` when the bundled fonts cannot be found, and the preview then shows no breaks.
fn measuring_renderer() -> Option<&'static designllm_render::Renderer> {
    static RENDERER: std::sync::OnceLock<Option<designllm_render::Renderer>> = std::sync::OnceLock::new();
    RENDERER
        .get_or_init(|| designllm_render::bundled_font_directory().and_then(|dir| designllm_render::Renderer::new(&dir)).ok())
        .as_ref()
}

impl PageState {
    /// The page boundaries of sheet `sheet` at `revision`, computed again only when the sheet or its revision changed.
    pub(super) fn page_breaks(&mut self, sheet: usize, revision: u64, ws: &Worksheet) -> (Vec<u32>, Vec<u32>) {
        let fresh = self.breaks.as_ref().is_some_and(|cache| cache.sheet == sheet && cache.revision == revision);
        if !fresh {
            let setup = ws.page_setup.clone().unwrap_or_default();
            let (rows, cols) = match measuring_renderer() {
                Some(renderer) => designllm_workbook_render::page_breaks(ws, &setup, renderer),
                None => (Vec::new(), Vec::new()),
            };
            self.breaks = Some(BreakCache { sheet, revision, rows, cols });
        }
        self.breaks.as_ref().map(|cache| (cache.rows.clone(), cache.cols.clone())).unwrap_or_default()
    }
}

impl DesktopApp {
    /// `workbook.page_preview`: opens the print preview of the active workbook at its first page.
    pub(super) fn open_print_preview(&mut self) -> Result<(), String> {
        let (id, revision) = self.active.as_ref().filter(|a| a.kind.is_workbook()).map(|a| (a.id.clone(), a.revision)).ok_or("통합 문서가 아닙니다")?;
        let grid = self.workbook_grids.entry(id.clone()).or_default();
        grid.page.preview = Some(Preview { revision, page: 0, total: None, latest: None, image: None, failed: None });
        self.print_preview_page(&id, 0);
        Ok(())
    }

    /// `workbook.page_break_preview`: switches the page boundaries over the grid on or off.
    pub(super) fn set_page_break_preview(&mut self, args: &Value) -> Result<(), String> {
        let on = args.get("on").and_then(Value::as_bool).ok_or("켜기 또는 끄기를 지정하세요")?;
        let id = self.active.as_ref().filter(|a| a.kind.is_workbook()).map(|a| a.id.clone()).ok_or("통합 문서가 아닙니다")?;
        self.workbook_grids.entry(id).or_default().page.break_preview = on;
        Ok(())
    }

    /// Whether the active workbook shows its page boundaries.
    pub(super) fn page_break_preview_on(&self) -> bool {
        self.active.as_ref().and_then(|a| self.workbook_grids.get(&a.id)).is_some_and(|grid| grid.page.break_preview)
    }

    /// Asks the engine for page `page` of the preview's revision. The reply comes to `print_preview_reply`.
    fn print_preview_page(&mut self, id: &str, page: u32) {
        let Some(revision) = self.workbook_grids.get(id).and_then(|grid| grid.page.preview.as_ref()).map(|preview| preview.revision) else { return };
        let request = RenderRequest {
            artifact_id: id.to_owned(),
            expected_revision: revision,
            page_index: page,
            profile: RenderProfile { dpi: PREVIEW_DPI, transparent: false },
            region: None,
            include_node_frames: false,
        };
        let Ok(params) = serde_json::to_value(request) else { return };
        let ticket = self.call("render.get", params, PendingAction::PrintPreview(PrintTicket::Render { page_index: page }));
        match ticket {
            Some(ticket) => {
                self.with_print_preview(id, |preview| {
                    preview.page = page;
                    preview.failed = None;
                    preview.latest = Some(ticket);
                });
            }
            None => self.print_preview_failed(id, "페이지를 요청하지 못했습니다"),
        }
    }

    fn with_print_preview<R>(&mut self, id: &str, edit: impl FnOnce(&mut Preview) -> R) -> Option<R> {
        self.workbook_grids.get_mut(id).and_then(|grid| grid.page.preview.as_mut()).map(edit)
    }

    fn print_preview_failed(&mut self, id: &str, message: &str) {
        self.with_print_preview(id, |preview| {
            preview.latest = None;
            preview.failed = Some(message.to_owned());
        });
    }

    /// The reply to a preview request: the page's engine layout (its picture is read next), or the picture.
    pub(super) fn print_preview_reply(&mut self, ctx: &Context, ticket: u64, action: PrintTicket, result: Result<RpcPayload, DltError>) {
        let Some(id) = self
            .workbook_grids
            .iter()
            .find(|(_, grid)| grid.page.preview.as_ref().is_some_and(|preview| preview.latest == Some(ticket)))
            .map(|(id, _)| id.clone())
        else {
            return;
        };
        match (action, result) {
            (PrintTicket::Render { page_index }, Ok(RpcPayload::Json(value))) => {
                let Ok(snapshot) = serde_json::from_value::<RenderSnapshot>(value) else {
                    return self.print_preview_failed(&id, "페이지를 읽지 못했습니다");
                };
                let shown = self.with_print_preview(&id, |preview| preview.revision);
                if snapshot.artifact_id != id || shown != Some(snapshot.revision) {
                    return;
                }
                let total = snapshot.scene.metadata.get("total_pages").and_then(Value::as_u64).and_then(|total| u32::try_from(total).ok());
                self.with_print_preview(&id, |preview| preview.total = total);
                let Some(asset) = snapshot.preview else {
                    return self.print_preview_failed(&id, "페이지 그림이 없습니다");
                };
                let asked = self.next_ticket;
                let sent = self.send_asset_read(asset, id.clone(), PendingAction::PrintPreview(PrintTicket::Asset { page_index }));
                if sent.is_ok() && self.pending.contains_key(&asked) {
                    self.with_print_preview(&id, |preview| preview.latest = Some(asked));
                } else {
                    self.print_preview_failed(&id, "페이지 그림을 요청하지 못했습니다");
                }
            }
            (PrintTicket::Asset { page_index }, Ok(payload @ RpcPayload::Image { .. })) => match payload.png_image() {
                Some(image) => {
                    let texture = ctx.load_texture("workbook-print-preview", image, egui::TextureOptions::LINEAR);
                    self.with_print_preview(&id, |preview| {
                        preview.image = Some(texture);
                        preview.page = page_index;
                        preview.latest = None;
                        preview.failed = None;
                    });
                    ctx.request_repaint();
                }
                None => self.print_preview_failed(&id, "페이지 그림을 읽지 못했습니다"),
            },
            (_, Err(error)) => self.print_preview_failed(&id, &error.message),
            _ => self.print_preview_failed(&id, "페이지를 그리지 못했습니다"),
        }
    }

    /// Draws the print preview window while the active workbook has one open. Its buttons ask for another page, and a newer
    /// revision of the workbook is asked for again.
    pub(super) fn draw_print_preview(&mut self, ui: &mut Ui) {
        let Some((id, revision)) = self.active.as_ref().filter(|a| a.kind.is_workbook()).map(|a| (a.id.clone(), a.revision)) else { return };
        let Some(mut preview) = self.workbook_grids.get_mut(&id).and_then(|grid| grid.page.preview.take()) else { return };
        let (page, total) = (preview.page, preview.total);
        let mut open = true;
        let mut go_to: Option<u32> = None;
        egui::Window::new(crate::i18n::tr("인쇄 미리 보기"))
            .id(Id::new(("workbook-print-preview", id.as_str())))
            .open(&mut open)
            .default_size([640.0, 760.0])
            .resizable(true)
            .collapsible(false)
            .show(ui.ctx(), |ui| {
                ui.horizontal(|ui| {
                    if ui.add_enabled(page > 0, egui::Button::new(crate::i18n::tr("이전 쪽"))).clicked() {
                        go_to = Some(page - 1);
                    }
                    ui.label(format!("{} / {}", page + 1, total.unwrap_or(0).max(1)));
                    if ui.add_enabled(total.is_some_and(|total| page + 1 < total), egui::Button::new(crate::i18n::tr("다음 쪽"))).clicked() {
                        go_to = Some(page + 1);
                    }
                });
                ui.separator();
                let area = ui.available_size();
                match (&preview.image, &preview.failed) {
                    (Some(texture), _) => {
                        let size = texture.size_vec2();
                        let scale = (area.x / size.x).min(area.y / size.y).max(0.01);
                        let (rect, _) = ui.allocate_exact_size(size * scale, Sense::hover());
                        ui.painter().image(texture.id(), rect, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                    }
                    (None, Some(message)) => {
                        ui.label(crate::i18n::tr(message));
                    }
                    (None, None) => {
                        ui.spinner();
                    }
                }
            });
        if !open {
            return;
        }
        if preview.revision != revision {
            preview.revision = revision;
            go_to.get_or_insert(preview.page);
        }
        self.workbook_grids.entry(id.clone()).or_default().page.preview = Some(preview);
        if let Some(page) = go_to {
            self.print_preview_page(&id, page);
        }
    }
}
