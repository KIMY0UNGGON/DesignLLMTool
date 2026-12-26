//! Drawing objects of Hangul documents (HWPX `hp:rect`, `hp:ellipse`, `hp:line`, `hp:polygon`, `hp:container`, `hp:pic`; HWP `gso`):
//! shapes, the text in them and their captions, drawn relative to their top left corner. The rules are those of
//! docs/office/hangul-drawing-objects-model.md §4, measured in Hangul 11; the names in brackets below are that section's.
//!
//! A format reads each object into a [`HangulShape`]; [`HangulShape::lay`] gives what the layout places, a [`HangulDrawing`]
//! (`HangulLayout::drawings`): in a line of text when the object is treated as a character, else where its
//! [`HangulFloat`](crate::HangulFloat) puts it.
use std::collections::BTreeMap;

use designllm_contracts::{
    AssetRef, DltResult, EngineContext, FillRule, Id, LineEnd, NodeClip, PathCommand, PathSpec, Point, Primitive, Rect, StrokeDash, Style, EMU_PER_HWPUNIT, EMU_PER_MM,
};

use crate::page_stories::{lay_story, shift, Story};

/// A line of width 0 is drawn this wide [R1].
const HAIRLINE: i64 = 12 * EMU_PER_HWPUNIT;
/// The most bands of a gradient. Hangul draws up to 255.
const MAX_BANDS: usize = 32;
/// The corners of the polygon that stands for an ellipse or a circle.
const ARC_STEPS: usize = 48;

/// An affine map `x' = a x + b y + c`, `y' = d x + e y + f`, as `hp:renderingInfo` writes it (`e1`..`e6`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine(pub [f64; 6]);

impl Affine {
    pub const IDENTITY: Affine = Affine([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);

    /// `self` after `first`.
    pub fn after(&self, first: &Affine) -> Affine {
        let ([a, b, c, d, e, f], [g, h, i, j, k, l]) = (self.0, first.0);
        Affine([a * g + b * j, a * h + b * k, a * i + b * l + c, d * g + e * j, d * h + e * k, d * i + e * l + f])
    }

    pub fn apply(&self, (x, y): (f64, f64)) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + b * y + c, d * x + e * y + f)
    }

    /// The place of an object in the box that holds it, from its matrices in file order: the translation, then a scaling and a
    /// rotation for each level of its groups. The last pair applies first, and in a pair the scaling before the rotation [S6].
    pub fn rendering(translation: Affine, levels: &[(Affine, Affine)]) -> Affine {
        levels.iter().fold(translation, |whole, (scaling, rotation)| whole.after(rotation).after(scaling))
    }

    /// The box that holds the box `size` where the map puts it (EMU).
    pub fn bounds(&self, (width, height): (f64, f64)) -> Rect {
        let corners = [(0.0, 0.0), (width, 0.0), (width, height), (0.0, height)].map(|p| self.apply(p));
        let fold = |pick: fn(&(f64, f64)) -> f64| corners.iter().map(pick).fold((f64::MAX, f64::MIN), |(low, high), v| (low.min(v), high.max(v)));
        let ((left, right), (top, bottom)) = (fold(|p| p.0), fold(|p| p.1));
        let emu = |v: f64| (v * EMU_PER_HWPUNIT as f64).round() as i64;
        Rect { x: emu(left), y: emu(top), width: emu(right) - emu(left), height: emu(bottom) - emu(top) }
    }

    /// Where the matrices do not make the object as large as its box (`width` by `height`), Hangul stretches what they give from the
    /// origin of the box [T4]. `boxes`: the [`Affine::bounds`] of the object, or of all in the group.
    pub fn fitting(boxes: impl IntoIterator<Item = Rect>, width: i64, height: i64) -> Affine {
        // The matrices and the size of an object are rounded one by one, to whole units.
        let rounding = 3 * EMU_PER_HWPUNIT;
        let union = boxes.into_iter().reduce(|old, new| {
            let (x, y) = (old.x.min(new.x), old.y.min(new.y));
            Rect { x, y, width: (old.x + old.width).max(new.x + new.width) - x, height: (old.y + old.height).max(new.y + new.height) - y }
        });
        let ratio = |frame: i64, size: i64| if size > 0 && (frame - size).abs() > rounding { frame as f64 / size as f64 } else { 1.0 };
        union.map_or(Affine::IDENTITY, |u| Affine([ratio(width, u.width), 0.0, 0.0, 0.0, ratio(height, u.height), 0.0]))
    }

    /// The box `width` by `height` as a box turned about its centre: the box before the turn, the clockwise turn in 1/1000 degree,
    /// whether it is mirrored upside down before it, and whether that is all the map does (it does not slant the box).
    pub fn turned(&self, width: f64, height: f64) -> ((f64, f64, f64, f64), i32, bool, bool) {
        let [a, b, _, d, e, _] = self.0;
        let (wide, high) = (a.hypot(d), b.hypot(e));
        let (x, y) = self.apply((width / 2.0, height / 2.0));
        let turn = (d.atan2(a).to_degrees() * 1000.0).round() as i32;
        let (across, down) = (width * wide, height * high);
        ((x - across / 2.0, y - down / 2.0, across, down), turn, a * e - b * d < 0.0, (a * b + d * e).abs() <= 1e-3 * wide * high)
    }

    /// Whether a box stays a box with its sides along the axes.
    fn upright(&self) -> bool {
        let [a, b, _, d, e, _] = self.0;
        b.abs() < 1e-3 && d.abs() < 1e-3 && a > 0.0 && e > 0.0
    }
}

/// The geometry of a shape in its own coordinates (HWPUNIT, `orgSz` wide and high).
#[derive(Debug, Clone, PartialEq)]
pub enum Outline {
    Rect,
    Ellipse,
    /// Corners in order. The line runs from the first to the last; it closes only when they are one point. The fill is always closed.
    Polygon(Vec<(f64, f64)>),
    Line((f64, f64), (f64, f64)),
}

impl Outline {
    /// The quarter of an ellipse from `from` to `to`, with its centre (`hp:arc type="PIE"`).
    pub fn quarter(center: (f64, f64), from: (f64, f64), to: (f64, f64)) -> Outline {
        let quarter = ARC_STEPS / 4;
        let mut corners: Vec<(f64, f64)> = (0..=quarter).map(|i| {
            let (sin, cos) = (i as f64 * std::f64::consts::FRAC_PI_2 / quarter as f64).sin_cos();
            let at = |c: f64, a: f64, b: f64| c + (a - c) * cos + (b - c) * sin;
            (at(center.0, from.0, to.0), at(center.1, from.1, to.1))
        }).collect();
        corners.extend([center, corners[0]]);
        Outline::Polygon(corners)
    }
}

/// How a gradient runs from its centre to the farthest part of the box [R5].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GradientKind {
    Linear,
    Radial,
    Square,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Fill {
    None,
    Color(String),
    Gradient {
        kind: GradientKind,
        /// Degrees: 0 runs along the height of the box, 90 along its width.
        angle: i32,
        /// The centre in percent of the box.
        center: (i32, i32),
        steps: usize,
        /// From the centre outwards.
        colors: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pen {
    pub color: String,
    /// EMU.
    pub width: i64,
    pub dash: Option<StrokeDash>,
    /// Arrowheads at the start and the end of a line.
    pub ends: [Option<LineEnd>; 2],
}

/// The shape `outline` of `size` (`orgSz`, HWPUNIT) at `place` in its box.
pub fn draw_outline(id: &Id, outline: &Outline, size: (f64, f64), place: &Affine, fill: &Fill, pen: Option<&Pen>) -> Vec<Primitive> {
    let stroked = |fill: &str| Style {
        fill: fill.into(),
        stroke: pen.map_or("none".into(), |pen| pen.color.clone()),
        stroke_width: pen.map_or(0, |pen| if pen.width > 0 { pen.width } else { HAIRLINE }),
        stroke_dash: pen.and_then(|pen| pen.dash),
        ..Style::default()
    };
    let (width, height) = size;
    let corners: Vec<(f64, f64)> = match outline {
        Outline::Line(from, to) => {
            let point = |p| {
                let (x, y) = place.apply(p);
                Point { x: emu(x), y: emu(y) }
            };
            let Some(pen) = pen else { return Vec::new() };
            let style = Style { stroke_start: pen.ends[0], stroke_end: pen.ends[1], ..stroked("none") };
            return vec![Primitive::Line { node_id: id.clone(), from: point(*from), to: point(*to), style, arrow: false }];
        }
        Outline::Polygon(points) => points.iter().map(|p| place.apply(*p)).collect(),
        Outline::Rect | Outline::Ellipse => vec![place.apply((0.0, 0.0)), place.apply((width, 0.0)), place.apply((width, height)), place.apply((0.0, height))],
    };
    if corners.len() < 2 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let color = match fill {
        Fill::None => "none",
        Fill::Color(color) => color.as_str(),
        Fill::Gradient { kind, angle, center, steps, colors } => {
            let area: Vec<(f64, f64)> = match outline {
                Outline::Ellipse => circle((width / 2.0, height / 2.0), 1.0).into_iter().map(|(x, y)| place.apply((width / 2.0 + (x - width / 2.0) * width / 2.0, height / 2.0 + (y - height / 2.0) * height / 2.0))).collect(),
                _ => corners.clone(),
            };
            for (points, color) in bands(&area, *kind, *angle, *center, *steps, colors) {
                out.extend(polygon(id, &points, true, Style { fill: color, stroke: "none".into(), stroke_width: 0, ..Style::default() }));
            }
            "none"
        }
    };
    if color == "none" && pen.is_none() {
        return out;
    }
    let style = stroked(color);
    out.extend(match outline {
        Outline::Rect | Outline::Ellipse if place.upright() => {
            let shape = if *outline == Outline::Rect { "rect" } else { "ellipse" };
            Some(Primitive::Shape { node_id: id.clone(), bounds: bounds_of(&corners), shape: shape.into(), style })
        }
        Outline::Ellipse => ellipse(id, size, place, style),
        Outline::Polygon(points) => polygon(id, &corners, points.first() == points.last(), style),
        _ => polygon(id, &corners, true, style),
    });
    out
}

fn emu(hwpunit: f64) -> i64 {
    (hwpunit * EMU_PER_HWPUNIT as f64).round() as i64
}

fn bounds_of(points: &[(f64, f64)]) -> Rect {
    let (mut left, mut top, mut right, mut bottom) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for &(x, y) in points {
        (left, top, right, bottom) = (left.min(x), top.min(y), right.max(x), bottom.max(y));
    }
    Rect { x: emu(left), y: emu(top), width: (emu(right) - emu(left)).max(1), height: (emu(bottom) - emu(top)).max(1) }
}

fn path(id: &Id, bounds: Rect, commands: Vec<PathCommand>, style: Style) -> Primitive {
    let view_box = Rect { x: 0, y: 0, ..bounds };
    Primitive::Path { node_id: id.clone(), bounds, path: PathSpec { view_box, fill_rule: FillRule::Evenodd, commands }, style }
}

fn polygon(id: &Id, points: &[(f64, f64)], closed: bool, style: Style) -> Option<Primitive> {
    if points.len() < 2 {
        return None;
    }
    let bounds = bounds_of(points);
    let mut commands: Vec<PathCommand> = points
        .iter()
        .enumerate()
        .map(|(i, &(x, y))| {
            let (x, y) = (emu(x) - bounds.x, emu(y) - bounds.y);
            if i == 0 { PathCommand::MoveTo { x, y } } else { PathCommand::LineTo { x, y } }
        })
        .collect();
    if closed {
        commands.push(PathCommand::Close);
    }
    Some(path(id, bounds, commands, style))
}

/// A turned ellipse, as four curves.
fn ellipse(id: &Id, (width, height): (f64, f64), place: &Affine, style: Style) -> Option<Primitive> {
    // The length of a quarter circle's handles for a radius of 1.
    const HANDLE: f64 = 0.552_284_75;
    let at = |x: f64, y: f64| place.apply((width / 2.0 * (1.0 + x), height / 2.0 * (1.0 + y)));
    let quarters = [
        [(1.0, HANDLE), (HANDLE, 1.0), (0.0, 1.0)],
        [(-HANDLE, 1.0), (-1.0, HANDLE), (-1.0, 0.0)],
        [(-1.0, -HANDLE), (-HANDLE, -1.0), (0.0, -1.0)],
        [(HANDLE, -1.0), (1.0, -HANDLE), (1.0, 0.0)],
    ];
    let outline: Vec<(f64, f64)> = circle((0.0, 0.0), 1.0).into_iter().map(|(x, y)| at(x, y)).collect();
    let bounds = bounds_of(&outline);
    let local = |(x, y): (f64, f64)| {
        let (x, y) = at(x, y);
        (emu(x) - bounds.x, emu(y) - bounds.y)
    };
    let (x, y) = local((1.0, 0.0));
    let mut commands = vec![PathCommand::MoveTo { x, y }];
    commands.extend(quarters.map(|[first, second, end]| {
        let ((x1, y1), (x2, y2), (x, y)) = (local(first), local(second), local(end));
        PathCommand::CubicTo { x1, y1, x2, y2, x, y }
    }));
    commands.push(PathCommand::Close);
    Some(path(id, bounds, commands, style))
}

fn circle((x, y): (f64, f64), radius: f64) -> Vec<(f64, f64)> {
    (0..ARC_STEPS)
        .map(|i| {
            let angle = i as f64 * std::f64::consts::TAU / ARC_STEPS as f64;
            (x + radius * angle.cos(), y + radius * angle.sin())
        })
        .collect()
}

/// The bands of a gradient from the outermost, each over the one before, cut to `area`: the first colour is at the centre and the last
/// at the part of the area's box farthest from it [R5].
fn bands(area: &[(f64, f64)], kind: GradientKind, angle: i32, center: (i32, i32), steps: usize, colors: &[String]) -> Vec<(Vec<(f64, f64)>, String)> {
    let Some(rgb) = colors.iter().map(|c| rgb(c)).collect::<Option<Vec<_>>>().filter(|rgb| !rgb.is_empty()) else { return Vec::new() };
    let (left, right) = area.iter().fold((f64::MAX, f64::MIN), |(l, r), p| (l.min(p.0), r.max(p.0)));
    let (top, bottom) = area.iter().fold((f64::MAX, f64::MIN), |(t, b), p| (t.min(p.1), b.max(p.1)));
    let middle = (left + (right - left) * f64::from(center.0) / 100.0, top + (bottom - top) * f64::from(center.1) / 100.0);
    let turn = f64::from(angle).to_radians();
    let along = (turn.sin(), turn.cos());
    let distance = |(x, y): (f64, f64)| {
        let (dx, dy) = (x - middle.0, y - middle.1);
        match kind {
            GradientKind::Linear => (dx * along.0 + dy * along.1).abs(),
            GradientKind::Radial => dx.hypot(dy),
            GradientKind::Square => dx.abs().max(dy.abs()),
        }
    };
    let farthest = [(left, top), (right, top), (right, bottom), (left, bottom)].into_iter().map(distance).fold(0.0, f64::max);
    let steps = steps.clamp(2, MAX_BANDS);
    let mut out = Vec::new();
    for step in (0..steps).rev() {
        let reach = farthest * (step + 1) as f64 / steps as f64;
        let window = match kind {
            _ if step + 1 == steps => None,
            GradientKind::Linear => {
                let far = (right - left).hypot(bottom - top) * 2.0;
                let corner = |a: f64, b: f64| (middle.0 + along.0 * a + along.1 * b, middle.1 + along.1 * a - along.0 * b);
                Some(vec![corner(-reach, -far), corner(reach, -far), corner(reach, far), corner(-reach, far)])
            }
            GradientKind::Radial => Some(circle(middle, reach)),
            GradientKind::Square => {
                let (x, y) = middle;
                Some(vec![(x - reach, y - reach), (x + reach, y - reach), (x + reach, y + reach), (x - reach, y + reach)])
            }
        };
        let points = window.map_or_else(|| area.to_vec(), |window| cut(area, &window));
        if points.len() >= 3 {
            out.push((points, blend(&rgb, step as f64 / (steps - 1) as f64)));
        }
    }
    out
}

/// The part of `area` inside the convex polygon `window`.
fn cut(area: &[(f64, f64)], window: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let turn = |a: (f64, f64), b: (f64, f64), p: (f64, f64)| (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0);
    let middle = window.iter().fold((0.0, 0.0), |(x, y), p| (x + p.0 / window.len() as f64, y + p.1 / window.len() as f64));
    let mut out = area.to_vec();
    for (i, &a) in window.iter().enumerate() {
        let b = window[(i + 1) % window.len()];
        let side = turn(a, b, middle).signum();
        let points = std::mem::take(&mut out);
        for (j, &p) in points.iter().enumerate() {
            let q = points[(j + 1) % points.len()];
            let (here, next) = (turn(a, b, p) * side, turn(a, b, q) * side);
            if here >= 0.0 {
                out.push(p);
            }
            if (here >= 0.0) != (next >= 0.0) {
                let t = here / (here - next);
                out.push((p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t));
            }
        }
    }
    out
}

fn rgb(color: &str) -> Option<[f64; 3]> {
    let value = u32::from_str_radix(color.strip_prefix('#').filter(|c| c.len() == 6)?, 16).ok()?;
    Some([16, 8, 0].map(|shift| f64::from(value >> shift & 0xFF)))
}

fn blend(colors: &[[f64; 3]], at: f64) -> String {
    let place = at * (colors.len() - 1) as f64;
    let first = (place as usize).min(colors.len() - 1);
    let (from, to) = (colors[first], colors[(first + 1).min(colors.len() - 1)]);
    let part = place - first as f64;
    let mixed = [0, 1, 2].map(|i| (from[i] + (to[i] - from[i]) * part).round() as u8);
    format!("#{:02X}{:02X}{:02X}", mixed[0], mixed[1], mixed[2])
}

/// Where the text of a shape stands between its upper and lower margins [R7].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextPlace {
    Top,
    Center,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptionSide {
    Left,
    Right,
    Top,
    Bottom,
}

/// EMU, relative to the box of the object.
#[derive(Debug, Clone)]
pub enum ShapePart {
    Drawn(Primitive),
    /// A picture whose box is turned about its centre by `turn` (clockwise, 1/1000 degree) after it is mirrored upside down. Its
    /// node id is its own.
    Turned { picture: Primitive, turn: i32, mirrored: bool },
    /// The text of the shape whose box is `area`: `margin` is left, top, right, bottom.
    Text { area: Rect, margin: [i64; 4], place: TextPlace, story: Box<Story> },
}

impl ShapePart {
    /// The picture that fills the box `size` where `place` puts it, and whether that is all `place` does (it does not slant the box).
    /// `nth` tells the turned pictures of the object `id` apart.
    pub fn picture(id: &Id, nth: usize, asset: AssetRef, place: &Affine, (width, height): (f64, f64)) -> (ShapePart, bool) {
        let ((x, y, across, down), turn, mirrored, square) = place.turned(width, height);
        let emu = |v: f64| (v * EMU_PER_HWPUNIT as f64).round() as i64;
        let bounds = Rect { x: emu(x), y: emu(y), width: emu(across), height: emu(down) };
        let turned = turn != 0 || mirrored;
        let node_id = if turned { format!("{id}/turned/{nth}") } else { id.clone() };
        let picture = Primitive::Image { node_id, bounds, asset, fit: None, image_crop_pixel_rect: None, style: None };
        (if turned { ShapePart::Turned { picture, turn, mirrored } } else { ShapePart::Drawn(picture) }, square)
    }
}

#[derive(Debug, Clone)]
pub struct ShapeCaption {
    pub side: CaptionSide,
    /// Between the box and the caption.
    pub gap: i64,
    /// The width of a caption beside the box; one above or below is as wide as the box [R9, R10].
    pub width: i64,
    pub story: Story,
}

/// A drawing object as a file has it (EMU).
#[derive(Debug, Clone)]
pub struct HangulShape {
    pub width: i64,
    pub height: i64,
    /// The outer margins (left, top, right, bottom) of an object that is treated as a character. Those of a floating one are in its
    /// `HangulFloat`.
    pub margin: [i64; 4],
    /// In drawing order.
    pub parts: Vec<ShapePart>,
    /// A shape grows with a text that is higher than its box [R8]; a group does not (not measured).
    pub grows: bool,
    pub caption: Option<ShapeCaption>,
    /// The parts only stand for an object that is not drawn.
    pub placeholder: bool,
}

/// A drawing object laid out: its size with its caption and margins, and what it draws relative to its top left corner.
#[derive(Debug, Clone, Default)]
pub struct HangulDrawing {
    pub width: i64,
    pub height: i64,
    pub primitives: Vec<Primitive>,
    pub clips: Vec<NodeClip>,
    /// The turned pictures by their node ids, with [`ShapePart::Turned`]'s `turn` and `mirrored`.
    pub turns: BTreeMap<Id, (i32, bool)>,
    /// [`HangulShape::placeholder`].
    pub placeholder: bool,
}

impl HangulShape {
    pub fn lay(&self, context: &EngineContext<'_>) -> DltResult<HangulDrawing> {
        // No text of an object is cut at a page end.
        let room = 10_000 * EMU_PER_MM;
        // Hangul writes the width of a line as a multiple of 4.
        let line = 4 * EMU_PER_HWPUNIT;
        let story = |story: &Story, width: i64| lay_story(story, (width / line * line).max(line), 1, 1, room, context);
        let mut texts = Vec::new();
        let mut height = self.height;
        for part in &self.parts {
            if let ShapePart::Text { area, margin: [left, top, right, bottom], story: text, .. } = part {
                let laid = story(text, area.width - left - right)?;
                if self.grows {
                    height = height.max(laid.height + top + bottom);
                }
                texts.push(laid);
            }
        }
        let caption = match &self.caption {
            Some(caption) => {
                let width = if matches!(caption.side, CaptionSide::Left | CaptionSide::Right) { caption.width } else { self.width };
                let mut laid = story(&caption.story, width)?;
                if matches!(caption.side, CaptionSide::Left | CaptionSide::Right) {
                    laid.cut(height);
                }
                Some((caption, width, laid))
            }
            None => None,
        };
        let [left, top, right, bottom] = self.margin;
        // The box, the caption and the size of both [R9-R12].
        let (mut frame, mut words, mut whole) = ((0, 0), (0, 0), (self.width, height));
        if let Some((caption, width, laid)) = &caption {
            match caption.side {
                CaptionSide::Left => frame.0 = width + caption.gap,
                CaptionSide::Right => words.0 = self.width + caption.gap,
                CaptionSide::Top => frame.1 = laid.height + caption.gap,
                CaptionSide::Bottom => words.1 = height + caption.gap,
            }
            whole = match caption.side {
                CaptionSide::Left | CaptionSide::Right => (self.width + caption.gap + width, height),
                CaptionSide::Top | CaptionSide::Bottom => (self.width, height + caption.gap + laid.height),
            };
        }
        let mut out = HangulDrawing { width: whole.0 + left + right, height: whole.1 + top + bottom, placeholder: self.placeholder, ..Default::default() };
        let (x, y) = (left + frame.0, top + frame.1);
        let mut texts = texts.into_iter();
        for part in &self.parts {
            match part {
                ShapePart::Drawn(primitive) => {
                    let mut primitive = primitive.clone();
                    if height > self.height {
                        stretch(&mut primitive, height, self.height.max(1));
                    }
                    shift(&mut primitive, x, y);
                    out.primitives.push(primitive);
                }
                ShapePart::Turned { picture, turn, mirrored } => {
                    let mut picture = picture.clone();
                    shift(&mut picture, x, y);
                    if let Primitive::Image { node_id, .. } = &picture {
                        out.turns.insert(node_id.clone(), (*turn, *mirrored));
                    }
                    out.primitives.push(picture);
                }
                ShapePart::Text { area, margin, place, .. } => {
                    let Some(laid) = texts.next() else { continue };
                    let inside = if self.grows { height } else { area.height } - margin[1] - margin[3];
                    let above = match place {
                        TextPlace::Top => 0,
                        TextPlace::Center => (inside - laid.height).max(0) / 2,
                        TextPlace::Bottom => (inside - laid.height).max(0),
                    };
                    laid.draw(&mut out.primitives, &mut out.clips, x + area.x + margin[0], y + area.y + margin[1] + above);
                }
            }
        }
        if let Some((_, _, laid)) = &caption {
            laid.draw(&mut out.primitives, &mut out.clips, left + words.0, top + words.1);
        }
        Ok(out)
    }
}

/// Makes a primitive `by`/`of` as high, from the top of its box.
fn stretch(primitive: &mut Primitive, by: i64, of: i64) {
    let scale = |v: i64| (i128::from(v) * i128::from(by) / i128::from(of)) as i64;
    match primitive {
        Primitive::Shape { bounds, .. } | Primitive::Path { bounds, .. } | Primitive::Image { bounds, .. } => (bounds.y, bounds.height) = (scale(bounds.y), scale(bounds.height)),
        Primitive::Line { from, to, .. } => (from.y, to.y) = (scale(from.y), scale(to.y)),
        Primitive::Text { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: &[(f64, f64)], b: &[(f64, f64)]) {
        assert_eq!(a.len(), b.len(), "{a:?}");
        for (p, q) in a.iter().zip(b) {
            assert!((p.0 - q.0).abs() < 0.5 && (p.1 - q.1).abs() < 0.5, "{a:?} {b:?}");
        }
    }

    /// The matrices of a picture (31800 x 45600) in the group on the first page of the 75-page corpus document, whose group stands at
    /// the origin of the page. Hangul's PDF, 0.1 % smaller than the page, shows it at (32623, 33913)-(43836, 47500).
    #[test]
    fn a_turned_child_of_a_group_stands_where_hangul_draws_it() {
        let place = Affine::rendering(Affine([1.0, 0.0, 31678.0, 0.0, 1.0, 2706.0]), &[
            (Affine::IDENTITY, Affine::IDENTITY),
            (Affine([0.265629, 0.0, -2087.0, 0.0, 0.259035, 29538.0]), Affine([0.965926, -0.258819, 13684.335938, 0.258819, 0.965926, 3246.120605])),
        ]);
        let corners = [(0.0, 0.0), (31800.0, 0.0), (31800.0, 45600.0), (0.0, 45600.0)].map(|p| place.apply(p));
        let (left, right) = corners.iter().fold((f64::MAX, f64::MIN), |(l, r), p| (l.min(p.0), r.max(p.0)));
        let (top, bottom) = corners.iter().fold((f64::MAX, f64::MIN), |(l, r), p| (l.min(p.1), r.max(p.1)));
        for (ours, hangul) in [(left, 32623.0), (top, 33913.0), (right, 43836.0), (bottom, 47500.0)] {
            assert!((ours - hangul).abs() < 50.0, "{ours} {hangul}");
        }
        let ((x, y, width, height), turn, mirrored, square) = place.turned(31800.0, 45600.0);
        assert_eq!((turn, mirrored, square), (15000, false, true));
        near(&[(width, height), (x + width / 2.0, y + height / 2.0)], &[(8447.0, 11812.0), ((left + right) / 2.0, (top + bottom) / 2.0)]);
    }

    #[test]
    fn a_gradient_starts_at_its_centre() {
        let area = [(0.0, 0.0), (1000.0, 0.0), (1000.0, 600.0), (0.0, 600.0)];
        let colors = ["#FFFFFF".to_string(), "#000000".to_string()];
        // A centre in the middle: the bands lie on both sides of it (corpus, angle 90, centre 50).
        let linear = bands(&area, GradientKind::Linear, 90, (50, 50), 5, &colors);
        assert_eq!(linear.iter().map(|b| b.1.as_str()).collect::<Vec<_>>(), ["#000000", "#404040", "#808080", "#BFBFBF", "#FFFFFF"]);
        let (left, right) = linear[4].0.iter().fold((f64::MAX, f64::MIN), |(l, r), p| (l.min(p.0), r.max(p.0)));
        near(&[(left, right)], &[(400.0, 600.0)]);
        // A centre at the top left: radius of the farthest corner (D06).
        let radial = bands(&area, GradientKind::Radial, 0, (0, 0), 2, &colors);
        let reach = radial[1].0.iter().map(|p| p.0).fold(f64::MIN, f64::max);
        assert!((reach - 1000f64.hypot(600.0) / 2.0).abs() < 1.0, "{reach}");
    }

    #[test]
    fn a_polygon_is_closed_only_when_it_ends_where_it_starts() {
        let pen = Pen { color: "#000000".into(), width: 1270, dash: None, ends: [None; 2] };
        let closed = |outline: Outline| {
            let drawn = draw_outline(&Id::from("a"), &outline, (100.0, 100.0), &Affine::IDENTITY, &Fill::Color("#ff0000".into()), Some(&pen));
            let [Primitive::Path { path, .. }] = &drawn[..] else { panic!("{drawn:?}") };
            path.commands.contains(&PathCommand::Close)
        };
        let corners = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)];
        assert!(!closed(Outline::Polygon(corners.to_vec())));
        assert!(closed(Outline::Polygon(corners.into_iter().chain([corners[0]]).collect())));
        assert!(closed(Outline::quarter((0.0, 0.0), (100.0, 0.0), (0.0, 100.0))));
    }

    #[test]
    fn a_polygon_is_cut_to_a_band() {
        let triangle = [(0.0, 0.0), (100.0, 0.0), (0.0, 100.0)];
        let window = [(0.0, 0.0), (60.0, 0.0), (60.0, 60.0), (0.0, 60.0)];
        near(&cut(&triangle, &window), &[(0.0, 0.0), (60.0, 0.0), (60.0, 40.0), (40.0, 60.0), (0.0, 60.0)]);
    }
}
