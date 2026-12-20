//! Rotation and mirroring of nodes (`RenderPage.node_transforms`), shared by the PNG and PDF encoders.
//!
//! The primitives of a turned node move about the centre of its bounds: the mirror first, then the clockwise rotation.
//! Text is not mirrored. A vertical mirror turns it 180 degrees, as PowerPoint draws a flipped text box, so the glyphs
//! stay readable. Coordinates are page EMU with y pointing down; each encoder converts them to its own units.
use std::collections::HashMap;

use designllm_contracts::{EMU_PER_PT, NodeTransform, Point, Primitive, Rect, RenderPage, SourceRegion};

/// An affine map of page EMU (y down): `x' = m[0] x + m[1] y + t[0]` and `y' = m[2] x + m[3] y + t[1]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Affine {
    m: [f64; 4],
    t: [f64; 2],
}

impl Affine {
    /// The map of `turn` for a primitive. `text` selects the text rule: no mirror, and a vertical mirror turns 180 degrees.
    pub(crate) fn of(turn: &NodeTransform, text: bool) -> Self {
        let degrees = f64::from(turn.rotation_millidegrees) / 1000.0;
        let (sx, sy, degrees) = match (text, turn.flip_h, turn.flip_v) {
            (true, _, flip_v) => (1.0, 1.0, if flip_v { degrees + 180.0 } else { degrees }),
            (false, flip_h, flip_v) => (if flip_h { -1.0 } else { 1.0 }, if flip_v { -1.0 } else { 1.0 }, degrees),
        };
        let (sin, cos) = degrees.to_radians().sin_cos();
        // The rotation applied after the mirror: R · diag(sx, sy), R clockwise on the page (y down).
        let m = [cos * sx, -sin * sy, sin * sx, cos * sy];
        let cx = turn.bounds.x as f64 + turn.bounds.width as f64 / 2.0;
        let cy = turn.bounds.y as f64 + turn.bounds.height as f64 / 2.0;
        let t = [cx - (m[0] * cx + m[1] * cy), cy - (m[2] * cx + m[3] * cy)];
        Self { m, t }
    }

    /// The map as a PDF `cm` operand in points, for a page `height` EMU tall (PDF y up).
    pub(crate) fn pdf(&self, height: i64) -> [f32; 6] {
        let [l11, l12, l21, l22] = self.m;
        let [t1, t2] = self.t;
        let h = height as f64;
        let per_pt = EMU_PER_PT as f64;
        [
            l11 as f32,
            -l21 as f32,
            -l12 as f32,
            l22 as f32,
            ((l12 * h + t1) / per_pt) as f32,
            ((h * (1.0 - l22) - t2) / per_pt) as f32,
        ]
    }

    /// The map in pixels, for `k` pixels per EMU (the PNG encoder draws in pixels).
    pub(crate) fn raster(&self, k: f32) -> tiny_skia::Transform {
        let [m0, m1, m2, m3] = self.m;
        let [t0, t1] = self.t;
        let k = f64::from(k);
        tiny_skia::Transform::from_row(m0 as f32, m2 as f32, m1 as f32, m3 as f32, (t0 * k) as f32, (t1 * k) as f32)
    }

    /// The map of a page point `(x, y)`, in f64 EMU.
    pub(crate) fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        let [m0, m1, m2, m3] = self.m;
        let [t0, t1] = self.t;
        (m0 * x + m1 * y + t0, m2 * x + m3 * y + t1)
    }

    /// The point whose map is the rendered point `p`: the layout position of a point a turned node draws at `p`.
    pub(crate) fn invert_point(&self, p: Point) -> Point {
        let [m0, m1, m2, m3] = self.m;
        let (dx, dy) = (p.x as f64 - self.t[0], p.y as f64 - self.t[1]);
        // The determinant is ±1: a rotation with an optional mirror.
        let det = m0 * m3 - m1 * m2;
        Point { x: ((m3 * dx - m1 * dy) / det).round() as i64, y: ((-m2 * dx + m0 * dy) / det).round() as i64 }
    }

    /// The box of `r` after the map: the box of its four mapped corners, rounded outwards.
    pub(crate) fn bounds(&self, r: Rect) -> Rect {
        let (x0, y0) = (r.x as f64, r.y as f64);
        let (x1, y1) = ((r.x + r.width) as f64, (r.y + r.height) as f64);
        let corners = [self.apply(x0, y0), self.apply(x1, y0), self.apply(x0, y1), self.apply(x1, y1)];
        let min_x = corners.iter().map(|c| c.0).fold(f64::INFINITY, f64::min);
        let min_y = corners.iter().map(|c| c.1).fold(f64::INFINITY, f64::min);
        let max_x = corners.iter().map(|c| c.0).fold(f64::NEG_INFINITY, f64::max);
        let max_y = corners.iter().map(|c| c.1).fold(f64::NEG_INFINITY, f64::max);
        let (x, y) = (min_x.floor() as i64, min_y.floor() as i64);
        Rect { x, y, width: max_x.ceil() as i64 - x, height: max_y.ceil() as i64 - y }
    }

    /// The map as an SVG `matrix(a b c d e f)` operand, in page EMU (the SVG view box unit).
    pub(crate) fn svg_matrix(&self) -> String {
        let [m0, m1, m2, m3] = self.m;
        let [t0, t1] = self.t;
        format!("matrix({m0} {m2} {m1} {m3} {t0} {t1})")
    }
}

/// The turned nodes of one page, by node id, and the node of each paragraph (its text lines).
pub(crate) struct Turns<'a> {
    by_node: HashMap<&'a str, &'a NodeTransform>,
    paragraph_node: HashMap<&'a str, &'a str>,
}

impl<'a> Turns<'a> {
    pub(crate) fn new(page: &'a RenderPage) -> Self {
        Self {
            by_node: page.node_transforms.iter().map(|turn| (turn.node_id.as_str(), turn)).collect(),
            paragraph_node: page.source_map.iter()
                .filter_map(|r| Some((r.logical_range.as_ref()?.paragraph_id.as_str(), r.node_id.as_str())))
                .collect(),
        }
    }

    /// The map that turns `primitive`, or `None` when its node is not turned.
    pub(crate) fn of(&self, primitive: &Primitive) -> Option<Affine> {
        self.of_node(node_id(primitive), matches!(primitive, Primitive::Text { .. }))
    }

    /// The map of a node (the text rule when `text`), or `None` when the node is not turned.
    pub(crate) fn of_node(&self, node_id: &str, text: bool) -> Option<Affine> {
        self.by_node.get(node_id).map(|turn| Affine::of(turn, text))
    }

    /// The map that draws a source region. A text line is drawn as text; a paragraph block (a region with no logical
    /// range, named by its paragraph) takes the node of its lines and is drawn as their text; any other region is drawn
    /// as its node's shape.
    pub(crate) fn of_source(&self, region: &SourceRegion) -> Option<Affine> {
        if region.logical_range.is_none() {
            if let Some(node) = self.paragraph_node.get(region.node_id.as_str()) {
                return self.of_node(node, true);
            }
        }
        self.of_node(&region.node_id, region.logical_range.is_some())
    }
}

pub(crate) fn node_id(primitive: &Primitive) -> &str {
    match primitive {
        Primitive::Text { node_id, .. }
        | Primitive::Shape { node_id, .. }
        | Primitive::Line { node_id, .. }
        | Primitive::Image { node_id, .. }
        | Primitive::Path { node_id, .. } => node_id.as_str(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(rotation_millidegrees: i32, flip_h: bool, flip_v: bool) -> NodeTransform {
        NodeTransform { node_id: "n".into(), bounds: Rect { x: 0, y: 0, width: 100, height: 50 }, rotation_millidegrees, flip_h, flip_v }
    }

    fn close(a: (f64, f64), b: (f64, f64)) -> bool { (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6 }

    #[test]
    fn a_quarter_turn_moves_the_corners_and_the_box_clockwise() {
        // 100 x 50 about the centre (50, 25), clockwise on the page: the top-left corner goes to the top-right of the box.
        let map = Affine::of(&turn(90_000, false, false), false);
        assert!(close(map.apply(0.0, 0.0), (75.0, -25.0)), "{:?}", map.apply(0.0, 0.0));
        // Rounded outwards, so a float error of the sine may add one EMU on a side.
        let b = map.bounds(Rect { x: 0, y: 0, width: 100, height: 50 });
        let want = Rect { x: 25, y: -25, width: 50, height: 100 };
        assert!((b.x - want.x).abs() <= 1 && (b.y - want.y).abs() <= 1 && (b.width - want.width).abs() <= 2 && (b.height - want.height).abs() <= 2, "{b:?}");
    }

    #[test]
    fn invert_point_takes_a_drawn_point_back_to_its_layout_point() {
        for t in [turn(30_000, false, false), turn(200_500, true, false), turn(90_000, false, true), turn(0, true, true)] {
            for text in [false, true] {
                let map = Affine::of(&t, text);
                for p in [Point { x: 10, y: 3 }, Point { x: 120, y: -40 }, Point { x: 55, y: 25 }] {
                    let (x, y) = map.apply(p.x as f64, p.y as f64);
                    let back = map.invert_point(Point { x: x.round() as i64, y: y.round() as i64 });
                    assert!((back.x - p.x).abs() <= 1 && (back.y - p.y).abs() <= 1, "{p:?} came back as {back:?}");
                }
            }
        }
    }

    #[test]
    fn a_vertical_flip_mirrors_a_shape_and_turns_text_180_degrees() {
        let flipped = turn(0, false, true);
        // A shape is mirrored: the top-left corner goes to the bottom-left.
        assert!(close(Affine::of(&flipped, false).apply(0.0, 0.0), (0.0, 50.0)));
        // Text is not mirrored: a 180 degree turn sends the top-left corner to the bottom-right.
        assert!(close(Affine::of(&flipped, true).apply(0.0, 0.0), (100.0, 50.0)));
    }
}
