//! The page-level view state of a workbook: the page-break preview switch, the print preview window and the cached
//! page boundaries. The desktop window draws them (print_preview.rs).

use designllm_contracts::Worksheet;

/// The print preview of one workbook, open until its window is closed.
#[derive(Clone)]
pub struct Preview {
    /// The revision the pages are rendered at; a newer revision is asked for again.
    pub revision: u64,
    /// Zero-based index of the page shown or asked for.
    pub page: u32,
    /// Pages in the engine's layout of the revision, once a page has been rendered.
    pub total: Option<u32>,
    /// The ticket of the request the preview waits for.
    pub latest: Option<u64>,
    pub image: Option<egui::TextureHandle>,
    pub failed: Option<String>,
}

/// The page-level view state of one workbook (the grid's `page` field).
#[derive(Clone, Default)]
pub struct PageState {
    /// Page boundaries drawn over the grid (`workbook.page_break_preview`).
    pub break_preview: bool,
    /// The print preview window, while it is open.
    pub preview: Option<Preview>,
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
    pub fn page_breaks(&mut self, sheet: usize, revision: u64, ws: &Worksheet) -> (Vec<u32>, Vec<u32>) {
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
