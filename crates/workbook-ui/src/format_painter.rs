//! 서식 복사 (홈 > 클립보드). The armed painter copies the formats of its source range to the next range the user
//! clicks. A single click applies once; a double click (sticky) keeps the painter armed until its button is pressed again.
//! The engine's `PaintFormats` edit copies the cell formats and the conditional formats that cover the source's first cell.


pub use designllm_contracts::OfficeEdit;

/// The armed source: the sheet it is on, its one-based range, and whether it stays armed after one use.
#[derive(Clone, Debug, PartialEq)]
pub struct Painter {
    pub sheet: usize,
    pub source: ((u32, u32), (u32, u32)),
    pub sticky: bool,
}

/// The range the painter paints for a click or a drop on `target`. A single cell takes the size of the source from its
/// top-left cell. A larger target is kept as it is: the engine repeats the source pattern over it, as Excel does.
pub fn paint_destination(source: ((u32, u32), (u32, u32)), target: ((u32, u32), (u32, u32))) -> ((u32, u32), (u32, u32)) {
    let ((top, left), (bottom, right)) = target;
    if top != bottom || left != right {
        return target;
    }
    let height = source.1 .0 - source.0 .0;
    let width = source.1 .1 - source.0 .1;
    ((top, left), (top + height, left + width))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x5g_painter_single_cell_takes_the_source_size() {
        // A 2 x 3 source (B2:D3) clicked on F5 covers F5:H6.
        assert_eq!(paint_destination(((2, 2), (3, 4)), ((5, 6), (5, 6))), ((5, 6), (6, 8)));
    }

    #[test]
    fn x5g_painter_larger_target_is_kept_for_the_engine_to_repeat() {
        // A drop on F5:F10 keeps the whole range; the engine repeats the 2 x 3 pattern over it.
        assert_eq!(paint_destination(((2, 2), (3, 4)), ((5, 6), (10, 6))), ((5, 6), (10, 6)));
    }

    #[test]
    fn x5g_painter_single_source_cell_paints_one_cell() {
        assert_eq!(paint_destination(((1, 1), (1, 1)), ((4, 4), (4, 4))), ((4, 4), (4, 4)));
    }
}
