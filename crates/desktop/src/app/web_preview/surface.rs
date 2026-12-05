use super::*;
use windows::core::{w, Error, Result};
use windows::Win32::{
    Foundation::HWND,
    Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, SetWindowRgn, NULLREGION, RGN_DIFF, RGN_ERROR},
    UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SetWindowPos, ShowWindow, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE,
        WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    },
};

/// Owned by the UI thread so resizing, clipping and hiding never wait on the renderer.
pub(super) struct Surface {
    hwnd: HWND,
    layout: Option<Layout>,
}

#[derive(PartialEq)]
struct Layout {
    bounds: [i32; 4],
    holes: Vec<[i32; 4]>,
}

impl Layout {
    fn collect(ctx: &Context, board: Rect) -> Option<Self> {
        let p = ctx.pixels_per_point();
        let b = board.intersect(ctx.content_rect());
        let bounds = [
            (b.left() * p).ceil() as i32,
            (b.top() * p).ceil() as i32,
            (b.right() * p).floor() as i32,
            (b.bottom() * p).floor() as i32,
        ];
        if !b.is_positive() || bounds[2] <= bounds[0] || bounds[3] <= bounds[1] {
            return None;
        }
        let mut holes = Vec::new();
        let areas = ctx.memory(|m| {
            m.areas()
                .visible_layer_ids()
                .into_iter()
                .filter(|layer| layer.order > egui::Order::Background)
                .map(|layer| (layer, m.area_rect(layer.id)))
                .collect::<Vec<_>>()
        });
        let areas: Vec<_> = areas
            .into_iter()
            .map(|(layer, area)| (layer, area, ctx.layer_transform_to_global(layer)))
            .collect();
        ctx.graphics(|graphics| {
            for (layer, area, transform) in areas {
                let Some(list) = graphics.get(layer).filter(|list| !list.is_empty()) else {
                    continue;
                };
                let painted = list.all_entries().fold(Rect::NOTHING, |rect, shape| {
                    rect.union(shape.shape.visual_bounding_rect().intersect(shape.clip_rect))
                });
                let mut rect = area.unwrap_or(Rect::NOTHING).union(painted);
                if let Some(t) = transform {
                    rect = t * rect;
                }
                rect = rect.intersect(b);
                if rect.is_positive() {
                    holes.push([
                        (rect.left() * p).floor() as i32 - bounds[0],
                        (rect.top() * p).floor() as i32 - bounds[1],
                        (rect.right() * p).ceil() as i32 - bounds[0],
                        (rect.bottom() * p).ceil() as i32 - bounds[1],
                    ]);
                }
            }
        });
        holes.sort_unstable();
        Some(Self { bounds, holes })
    }
}

impl Surface {
    pub(super) fn new(parent: isize, board: Rect, scale: f32) -> Result<Self> {
        let hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!(""),
                WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                (board.left() * scale).round() as i32,
                (board.top() * scale).round() as i32,
                (board.width() * scale).round() as i32,
                (board.height() * scale).round() as i32,
                Some(HWND(parent as *mut _)),
                None,
                None,
                None,
            )?
        };
        Ok(Self { hwnd, layout: None })
    }

    pub(super) fn handle(&self) -> isize {
        self.hwnd.0 as isize
    }

    fn sync(&mut self, layout: Option<Layout>) -> Result<()> {
        if layout == self.layout {
            return Ok(());
        }
        let Some(layout) = layout else {
            self.hide();
            return Ok(());
        };
        let [x, y, r, b] = layout.bounds;
        unsafe {
            let region = CreateRectRgn(0, 0, r - x, b - y);
            if region.is_invalid() {
                return Err(Error::from_thread());
            }
            let mut visible = true;
            for &[l, t, r, b] in &layout.holes {
                let hole = CreateRectRgn(l, t, r, b);
                let result = if hole.is_invalid() {
                    RGN_ERROR
                } else {
                    let result = CombineRgn(Some(region), Some(region), Some(hole), RGN_DIFF);
                    let _ = DeleteObject(hole.into());
                    result
                };
                if result == RGN_ERROR {
                    let _ = DeleteObject(region.into());
                    return Err(Error::from_thread());
                }
                if result == NULLREGION {
                    visible = false;
                    break;
                }
            }
            if !visible {
                let _ = DeleteObject(region.into());
                self.hide();
            } else {
                // After success Windows owns the region (also when the child is destroyed).
                if SetWindowRgn(self.hwnd, Some(region), true) == 0 {
                    let _ = DeleteObject(region.into());
                    return Err(Error::from_thread());
                }
                SetWindowPos(
                    self.hwnd,
                    None,
                    x,
                    y,
                    r - x,
                    b - y,
                    SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
                )?;
            }
        }
        self.layout = Some(layout);
        Ok(())
    }

    /// Hides the window (SW_HIDE). The WebView2 host inside it keeps running, and its page keeps its scroll.
    pub(super) fn hide(&mut self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.layout = None;
    }

    /// The placed bounds in physical pixels, `None` while the window is hidden (tests).
    #[cfg(test)]
    pub(super) fn bounds(&self) -> Option<[i32; 4]> {
        self.layout.as_ref().map(|layout| layout.bounds)
    }

    #[cfg(test)]
    pub(super) fn is_shown(&self) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongW, GWL_STYLE, WS_VISIBLE};
        unsafe { GetWindowLongW(self.hwnd, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0 }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// `board` without the floating side docks on its edges (D1): a dock at the left edge cuts the board from the left, a
/// dock at the right edge from the right. A dock elsewhere on the board changes nothing here.
pub(super) fn visible_board(board: Rect, docks: &[Rect]) -> Rect {
    docks.iter().fold(board, |b, dock| {
        if !dock.intersect(b).is_positive() {
            b
        } else if dock.left() <= b.left() + 0.5 {
            Rect::from_min_max(Pos2::new(dock.right().min(b.right()), b.top()), b.max)
        } else if dock.right() >= b.right() - 0.5 {
            Rect::from_min_max(b.min, Pos2::new(dock.left().max(b.left()), b.bottom()))
        } else {
            b
        }
    })
}

impl DesktopApp {
    /// The side panels that float over the board instead of docking beside it, from the same geometry `draw_frame`
    /// draws with (`frame::editor_frame` on the open view).
    pub(super) fn floating_docks(&self, ctx: &Context) -> Vec<Rect> {
        let view = self.view_ref();
        let geometry = crate::frame::editor_frame(ctx.content_rect(), view.left_open, view.left_width, view.right_open, view.right_width);
        geometry.left.filter(|_| !geometry.left_docked).into_iter().collect()
    }

    pub(in crate::app) fn sync_web_surface(&mut self, ctx: &Context) {
        if self.web_preview_state.surface.is_none() {
            return;
        }
        // The page never sits under a floating side dock: its window takes the visible part of the board (D1).
        let docks = self.floating_docks(ctx);
        let board = self.web_preview_state.board.take().map(|board| visible_board(board, &docks));
        let hide = self.key_dialog_open()
            || ctx.memory(|m| m.top_modal_layer().is_some())
            || ctx.input(|i| i.viewport().minimized == Some(true))
            || !self.screen_is_editor()
            || self.web_preview_state.failure.is_some()
            || !self.web_preview_state.has_loaded;
        let surface = self.web_preview_state.surface.as_mut().unwrap();
        if let Err(error) = surface.sync(board.filter(|_| !hide).and_then(|b| Layout::collect(ctx, b))) {
            surface.hide();
            self.web_preview_state.failure = Some("웹 화면을 불러오지 못했습니다.");
            self.set_error(error.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::{GetWindowRgn, PtInRegion};
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongW, GWL_STYLE, WS_POPUP, WS_VISIBLE};

    #[test]
    fn overlay_holes_pass_input_through_and_a_fully_covered_board_hides() {
        // The parent stays hidden even when the board's own WS_VISIBLE bit is set.
        let parent = unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                300,
                160,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        let mut surface = Surface::new(parent.0 as isize, Rect::ZERO, 1.0).unwrap();
        let focus = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetFocus() };
        let bounds = [20, 10, 220, 110];
        surface
            .sync(Some(Layout {
                bounds,
                holes: vec![[10, 5, 60, 30]],
            }))
            .unwrap();
        unsafe {
            let region = CreateRectRgn(0, 0, 0, 0);
            assert_ne!(GetWindowRgn(surface.hwnd, region), RGN_ERROR);
            assert!(!PtInRegion(region, 20, 10).as_bool());
            assert!(PtInRegion(region, 80, 50).as_bool());
            let _ = DeleteObject(region.into());
        }
        let visible = |s: &Surface| unsafe { GetWindowLongW(s.hwnd, GWL_STYLE) as u32 & WS_VISIBLE.0 != 0 };
        assert!(visible(&surface));
        surface
            .sync(Some(Layout {
                bounds,
                holes: vec![[0, 0, 100, 100], [100, 0, 200, 100]],
            }))
            .unwrap();
        assert!(!visible(&surface));
        surface.sync(Some(Layout { bounds, holes: vec![] })).unwrap();
        assert!(visible(&surface));
        assert_eq!(unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetFocus() }, focus);
        surface.sync(None).unwrap();
        assert!(!visible(&surface));
        drop(surface);
        unsafe {
            DestroyWindow(parent).unwrap();
        }
    }

    /// Places `board` in one egui frame `width` points wide at `scale`, with `sidebar` drawn over it as a floating overlay
    /// when given (the way `draw_frame` draws a sidebar that does not dock).
    fn place(scale: f32, width: f32, board: Rect, sidebar: Option<Rect>) -> Layout {
        let ctx = Context::default();
        let mut layout = None;
        let _ = ctx.run(crate::app::test_support::screen(scale, width, 800.0), |ctx| {
            if let Some(rect) = sidebar {
                egui::Area::new(egui::Id::new("sidebar-overlay"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(rect.min)
                    .show(ctx, |ui| {
                        ui.set_min_size(rect.size());
                        ui.set_max_size(rect.size());
                        ui.painter().rect_filled(rect, 0.0, egui::Color32::WHITE);
                    });
            }
            layout = Layout::collect(ctx, board);
        });
        layout.expect("a board on the screen is placed")
    }

    fn physical(board: Rect, scale: f32) -> [i32; 4] {
        [
            (board.left() * scale).ceil() as i32,
            (board.top() * scale).ceil() as i32,
            (board.right() * scale).floor() as i32,
            (board.bottom() * scale).floor() as i32,
        ]
    }

    #[test]
    fn the_placement_is_the_board_rect_in_physical_pixels_at_every_scale() {
        let board = Rect::from_min_max(Pos2::new(272.0, 44.0), Pos2::new(814.0, 800.0));
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            let layout = place(scale, 1200.0, board, None);
            assert_eq!(layout.bounds, physical(board, scale), "scale {scale}");
            assert!(layout.holes.is_empty(), "scale {scale}");
        }
    }

    #[test]
    fn a_floating_sidebar_keeps_the_placement_right_of_it() {
        // The board keeps its full width under a floating sidebar, but the web view takes only the part right of it.
        let board = Rect::from_min_max(Pos2::new(0.0, 44.0), Pos2::new(814.0, 800.0));
        let sidebar = Rect::from_min_max(Pos2::new(0.0, 44.0), Pos2::new(272.0, 800.0));
        let visible = visible_board(board, &[sidebar]);
        let layout = place(1.0, 1200.0, visible, Some(sidebar));
        assert_eq!(layout.bounds, [272, 44, 814, 800]);
        assert!(layout.holes.is_empty());
    }

    #[test]
    fn a_floating_dock_cuts_the_board_from_the_edge_it_covers() {
        let board = Rect::from_min_max(Pos2::new(158.0, 44.0), Pos2::new(972.0, 760.0));
        let left = Rect::from_min_max(Pos2::new(158.0, 44.0), Pos2::new(430.0, 760.0));
        let right = Rect::from_min_max(Pos2::new(652.0, 44.0), Pos2::new(972.0, 760.0));
        let away = Rect::from_min_max(Pos2::new(1000.0, 44.0), Pos2::new(1200.0, 760.0));
        let covering = Rect::from_min_max(Pos2::new(100.0, 44.0), Pos2::new(1000.0, 760.0));
        let edges = |r: Rect| (r.left(), r.right());
        assert_eq!(edges(visible_board(board, &[])), (158.0, 972.0));
        assert_eq!(edges(visible_board(board, &[away])), (158.0, 972.0), "a dock off the board changes nothing");
        assert_eq!(edges(visible_board(board, &[left])), (430.0, 972.0));
        assert_eq!(edges(visible_board(board, &[right])), (158.0, 652.0));
        assert_eq!(edges(visible_board(board, &[left, right])), (430.0, 652.0));
        assert!(!visible_board(board, &[covering]).is_positive(), "a dock covering the board leaves nothing to place");
    }

    #[test]
    fn the_placement_follows_the_board_through_resizes_and_sidebar_docking() {
        // frame.rs: at 1456 points the sidebar docks and the board starts after it; at 1150 and 1000 it floats over
        // the board, and the web view starts right of it.
        for (width, scale) in [(1456.0_f32, 1.0_f32), (1150.0, 1.0), (1000.0, 1.0), (1456.0, 1.25), (1150.0, 1.5)] {
            let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 760.0));
            let editor = crate::frame::editor_frame(screen, true, crate::theme::SIDEBAR_WIDTH, true, crate::theme::PANEL_WIDTH);
            let sidebar = editor.left.filter(|_| !editor.left_docked);
            let visible = visible_board(editor.board, &sidebar.into_iter().collect::<Vec<_>>());
            let layout = place(scale, width, visible, sidebar);
            assert_eq!(layout.bounds, physical(visible, scale), "width {width}, scale {scale}");
            assert!(layout.holes.is_empty(), "width {width}, scale {scale}");
            match sidebar {
                Some(sidebar) => assert_eq!(visible.left(), sidebar.right(), "width {width}"),
                None => assert_eq!(visible.left(), editor.board.left(), "width {width}"),
            }
        }
    }
}
