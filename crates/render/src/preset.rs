//! Preset shape geometry (`a:prstGeom`) from the ECMA-376 preset shape definitions bundled in
//! `assets/presets/presetShapeDefinitions.xml` (the ECMA table as LibreOffice ships it in its OOXML import sources).
//!
//! The guide formulas of a preset are evaluated with its adjust values (`a:avLst`, defaults from the table) and its paths
//! become cubic path commands in the shape's own EMU box. Rectangles, rounded rectangles and ellipses keep their own
//! drawing in every encoder, so they are not converted here.
use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::OnceLock;

use designllm_contracts::{FillRule, LineEnd, PathCommand, PathSpec, Point, Primitive, Rect, Style};
use roxmltree::Node as XNode;

use crate::encode::{arrow_head, ShapeKind};

const DEFINITIONS: &str = include_str!("../../../assets/presets/presetShapeDefinitions.xml");

/// The guide values of one evaluation, by name (EMU for lengths, 60000ths of a degree for angles).
type Env = HashMap<String, f64>;

/// One path of a preset in its shape's EMU box (origin at the top-left corner).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PresetPath {
    pub commands: Vec<PathCommand>,
    /// False for a path marked `fill="none"`: it is stroked only.
    pub filled: bool,
    /// False for a path marked `stroke="false"`: it is filled only.
    pub stroked: bool,
}

/// The table entry of one preset, as read from the XML. Formulas and coordinates stay as text until evaluation.
#[derive(Debug)]
struct Definition {
    av: Vec<(String, String)>,
    gd: Vec<(String, String)>,
    paths: Vec<Path>,
}

#[derive(Debug)]
struct Path {
    w: Option<String>,
    h: Option<String>,
    filled: bool,
    stroked: bool,
    cmds: Vec<Cmd>,
}

#[derive(Debug)]
enum Cmd {
    Move(String, String),
    Line(String, String),
    Cubic([String; 6]),
    Quad([String; 4]),
    /// Arc on the ellipse with radii `wR`, `hR`, from the current point at angle `stAng` through `swAng`.
    Arc(String, String, String, String),
    Close,
}

/// Preset names the renderer has always drawn itself (see `ShapeKind`).
pub(crate) fn is_basic(shape: &str) -> bool {
    ShapeKind::parse(shape) != ShapeKind::Unknown
}

/// The primitives that draw a preset shape with a geometry of its own, one `Primitive::Path` per path of the preset,
/// in `bounds` with the node's style. `adjust` are the adjust values of the shape (`a:avLst`); names it does not give
/// keep the table defaults. `None` for a basic kind, a name outside the table, or a geometry that cannot be evaluated.
pub fn preset_shape(node_id: &str, bounds: Rect, shape: &str, adjust: &[(String, i64)], style: &Style) -> Option<Vec<Primitive>> {
    if is_basic(shape) { return None; }
    let paths = paths(shape, bounds.width, bounds.height, adjust)?;
    let view_box = Rect { x: 0, y: 0, width: bounds.width, height: bounds.height };
    let mut out = Vec::new();
    for p in paths.into_iter().filter(|p| !p.commands.is_empty()) {
        // The line ends are drawn as their own primitives, so the path keeps no end of its own.
        let mut path_style = style.clone();
        path_style.stroke_start = None;
        path_style.stroke_end = None;
        if !p.filled { path_style.fill = "none".into(); }
        if !p.stroked { path_style.stroke_width = 0; }
        let ends = if p.filled { Vec::new() } else { open_path_ends(node_id, bounds, &p.commands, style) };
        out.push(Primitive::Path { node_id: node_id.to_string(), bounds, path: PathSpec { view_box, fill_rule: FillRule::Nonzero, commands: p.commands }, style: path_style });
        out.extend(ends);
    }
    Some(out)
}

/// The first and the last point of a path, each with the point next to it along the path. For a curve that point is its
/// control point on that side, so the end keeps the tangent it leaves or arrives with. `None` for a path with no segment.
fn path_ends(commands: &[PathCommand]) -> Option<((Point, Point), (Point, Point))> {
    let mut current: Option<Point> = None;
    let mut first: Option<(Point, Point)> = None;
    let mut last: Option<(Point, Point)> = None;
    for command in commands {
        match *command {
            PathCommand::MoveTo { x, y } => current = Some(Point { x, y }),
            PathCommand::LineTo { x, y } => {
                let (from, to) = (current?, Point { x, y });
                first.get_or_insert((from, to));
                last = Some((to, from));
                current = Some(to);
            }
            PathCommand::CubicTo { x1, y1, x2, y2, x, y } => {
                let (from, to) = (current?, Point { x, y });
                let (c1, c2) = (Point { x: x1, y: y1 }, Point { x: x2, y: y2 });
                let next = [c1, c2, to].into_iter().find(|p| *p != from).unwrap_or(to);
                let prev = [c2, c1, from].into_iter().find(|p| *p != to).unwrap_or(from);
                first.get_or_insert((from, next));
                last = Some((to, prev));
                current = Some(to);
            }
            PathCommand::Close => {}
        }
    }
    Some((first?, last?))
}

/// The line ends of an open path (`fill="none"`): the style's start end at the path's first point and its end end at the
/// last point, each pointing along the path. A filled end is a triangle; an open end is two strokes. Their size follows
/// the line width, as the lines do.
fn open_path_ends(node_id: &str, bounds: Rect, commands: &[PathCommand], style: &Style) -> Vec<Primitive> {
    let Some(((start, start_next), (end, end_prev))) = path_ends(commands) else { return Vec::new() };
    let view_box = Rect { x: 0, y: 0, width: bounds.width, height: bounds.height };
    let ends = [
        style.stroke_start.map(|kind| (kind, arrow_head(start_next, start, style.stroke_width))),
        style.stroke_end.map(|kind| (kind, arrow_head(end_prev, end, style.stroke_width))),
    ];
    let mut out = Vec::new();
    for (kind, head) in ends.into_iter().flatten() {
        let Some([tip, rear_a, rear_b]) = head else { continue };
        let mut marker_style = style.clone();
        marker_style.stroke_start = None;
        marker_style.stroke_end = None;
        marker_style.stroke_dash = None;
        let commands = match kind {
            LineEnd::Filled => {
                marker_style.fill = style.stroke.clone();
                marker_style.stroke = "none".into();
                marker_style.stroke_width = 0;
                vec![
                    PathCommand::MoveTo { x: tip.x, y: tip.y },
                    PathCommand::LineTo { x: rear_a.x, y: rear_a.y },
                    PathCommand::LineTo { x: rear_b.x, y: rear_b.y },
                    PathCommand::Close,
                ]
            }
            LineEnd::Open => {
                marker_style.fill = "none".into();
                vec![
                    PathCommand::MoveTo { x: rear_a.x, y: rear_a.y },
                    PathCommand::LineTo { x: tip.x, y: tip.y },
                    PathCommand::LineTo { x: rear_b.x, y: rear_b.y },
                ]
            }
        };
        out.push(Primitive::Path { node_id: node_id.to_string(), bounds, path: PathSpec { view_box, fill_rule: FillRule::Nonzero, commands }, style: marker_style });
    }
    out
}

/// The paths of preset `name` in a `width` x `height` EMU box with the adjust values `adjust`.
pub(crate) fn paths(name: &str, width: i64, height: i64, adjust: &[(String, i64)]) -> Option<Vec<PresetPath>> {
    if width <= 0 || height <= 0 { return None; }
    let def = presets().get(name)?;
    let mut env = builtins(width as f64, height as f64);
    for (guide, fmla) in &def.av {
        let value = match adjust.iter().find(|(n, _)| n == guide) {
            Some((_, v)) => *v as f64,
            None => eval(fmla, &env)?,
        };
        env.insert(guide.clone(), value);
    }
    for (guide, fmla) in &def.gd {
        let value = eval(fmla, &env)?;
        env.insert(guide.clone(), value);
    }
    def.paths.iter().map(|path| build(path, width as f64, height as f64, &env)).collect()
}

/// Every preset name in the table.
#[cfg(test)]
pub(crate) fn names() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = presets().keys().map(String::as_str).collect();
    names.sort_unstable();
    names
}

fn presets() -> &'static HashMap<String, Definition> {
    static PRESETS: OnceLock<HashMap<String, Definition>> = OnceLock::new();
    PRESETS.get_or_init(parse)
}

fn parse() -> HashMap<String, Definition> {
    let doc = roxmltree::Document::parse(DEFINITIONS).expect("the bundled preset definitions are well-formed XML");
    doc.root_element().children().filter(|n| n.is_element())
        .map(|shape| (shape.tag_name().name().to_string(), definition(shape)))
        .collect()
}

fn definition(shape: XNode<'_, '_>) -> Definition {
    let list = |tag: &str| -> Vec<(String, String)> {
        child(shape, tag)
            .map(|l| elements(l).map(|gd| (attr(gd, "name"), attr(gd, "fmla"))).collect())
            .unwrap_or_default()
    };
    let paths = child(shape, "pathLst").map(|l| elements(l).map(path).collect()).unwrap_or_default();
    Definition { av: list("avLst"), gd: list("gdLst"), paths }
}

fn path(node: XNode<'_, '_>) -> Path {
    let cmds = elements(node).filter_map(|c| {
        let p = points(c);
        Some(match c.tag_name().name() {
            "moveTo" => { let [(x, y)] = take::<1>(&p)?; Cmd::Move(x, y) }
            "lnTo" => { let [(x, y)] = take::<1>(&p)?; Cmd::Line(x, y) }
            "cubicBezTo" => { let [a, b, c] = take::<3>(&p)?; Cmd::Cubic([a.0, a.1, b.0, b.1, c.0, c.1]) }
            "quadBezTo" => { let [a, b] = take::<2>(&p)?; Cmd::Quad([a.0, a.1, b.0, b.1]) }
            "arcTo" => Cmd::Arc(attr(c, "wR"), attr(c, "hR"), attr(c, "stAng"), attr(c, "swAng")),
            "close" => Cmd::Close,
            _ => return None,
        })
    }).collect();
    Path { w: node.attribute("w").map(str::to_string), h: node.attribute("h").map(str::to_string), filled: node.attribute("fill") != Some("none"), stroked: node.attribute("stroke") != Some("false"), cmds }
}

fn take<const N: usize>(points: &[(String, String)]) -> Option<[(String, String); N]> {
    points.get(..N)?.to_vec().try_into().ok()
}

fn points(node: XNode<'_, '_>) -> Vec<(String, String)> {
    elements(node).filter(|c| c.tag_name().name() == "pt").map(|p| (attr(p, "x"), attr(p, "y"))).collect()
}

fn child<'a, 'input>(node: XNode<'a, 'input>, tag: &str) -> Option<XNode<'a, 'input>> {
    elements(node).find(|c| c.tag_name().name() == tag)
}

fn elements<'a, 'input>(node: XNode<'a, 'input>) -> impl Iterator<Item = XNode<'a, 'input>> {
    node.children().filter(|c| c.is_element())
}

fn attr(node: XNode<'_, '_>, name: &str) -> String {
    node.attribute(name).unwrap_or("").to_string()
}

/// The guides every preset may use: the shape box and the constants of the table.
fn builtins(w: f64, h: f64) -> Env {
    let mut env = Env::new();
    let fixed = [
        ("w", w), ("h", h), ("l", 0.0), ("t", 0.0), ("r", w), ("b", h), ("hc", w / 2.0), ("vc", h / 2.0), ("ss", w.min(h)), ("ls", w.max(h)),
        ("cd2", 10_800_000.0), ("cd4", 5_400_000.0), ("cd8", 2_700_000.0), ("3cd4", 16_200_000.0), ("3cd8", 8_100_000.0),
        ("5cd4", 27_000_000.0), ("5cd8", 13_500_000.0), ("7cd4", 37_800_000.0), ("7cd8", 18_900_000.0),
    ];
    for (name, value) in fixed { env.insert(name.to_string(), value); }
    for n in [2.0, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0, 12.0, 32.0] {
        env.insert(format!("wd{n}"), w / n);
        env.insert(format!("hd{n}"), h / n);
    }
    for n in [2.0, 4.0, 6.0, 8.0, 16.0, 32.0] { env.insert(format!("ssd{n}"), w.min(h) / n); }
    env
}

/// Angle in radians of an angle value (60000ths of a degree).
fn radians(angle: f64) -> f64 { angle / 60_000.0 * PI / 180.0 }

/// Angle value (60000ths of a degree) of an angle in radians.
fn angle_value(rad: f64) -> f64 { rad * 180.0 / PI * 60_000.0 }

/// A guide operand: a number or the name of a guide.
fn value(token: &str, env: &Env) -> Option<f64> {
    token.parse::<f64>().ok().or_else(|| env.get(token).copied())
}

/// Evaluates one guide formula (ECMA-376 `a:gd/@fmla`). Operands beyond the arity of the operator are ignored.
fn eval(fmla: &str, env: &Env) -> Option<f64> {
    let mut tokens = fmla.split_whitespace();
    let op = tokens.next()?;
    let args: Vec<&str> = tokens.collect();
    let arg = |i: usize| value(args.get(i)?, env);
    let result = match op {
        "val" => arg(0)?,
        "+-" => arg(0)? + arg(1)? - arg(2)?,
        "+/" => (arg(0)? + arg(1)?) / nonzero(arg(2)?)?,
        "*/" => arg(0)? * arg(1)? / nonzero(arg(2)?)?,
        "?:" => if arg(0)? > 0.0 { arg(1)? } else { arg(2)? },
        "abs" => arg(0)?.abs(),
        "sqrt" => { let x = arg(0)?; if x < 0.0 { return None; } x.sqrt() }
        "min" => arg(0)?.min(arg(1)?),
        "max" => arg(0)?.max(arg(1)?),
        "pin" => arg(1)?.max(arg(0)?).min(arg(2)?),
        "mod" => (arg(0)?.powi(2) + arg(1)?.powi(2) + arg(2)?.powi(2)).sqrt(),
        "sin" => arg(0)? * radians(arg(1)?).sin(),
        "cos" => arg(0)? * radians(arg(1)?).cos(),
        "tan" => arg(0)? * radians(arg(1)?).tan(),
        // at2 x y: the angle of the vector (x, y).
        "at2" => angle_value(arg(1)?.atan2(arg(0)?)),
        // cat2 x y z: x cos(angle of (y, z)); sat2 is the sine.
        "cat2" => arg(0)? * arg(2)?.atan2(arg(1)?).cos(),
        "sat2" => arg(0)? * arg(2)?.atan2(arg(1)?).sin(),
        _ => return None,
    };
    result.is_finite().then_some(result)
}

fn nonzero(x: f64) -> Option<f64> { (x != 0.0).then_some(x) }

/// Evaluates one path of a preset. Its coordinates are in the path's own units (`w` x `h`, default the shape box) and are
/// scaled to the shape box.
fn build(path: &Path, width: f64, height: f64, env: &Env) -> Option<PresetPath> {
    let pw = match &path.w { Some(w) => value(w, env)?, None => width };
    let ph = match &path.h { Some(h) => value(h, env)?, None => height };
    let (sx, sy) = (width / nonzero(pw)?, height / nonzero(ph)?);
    let point = |x: &str, y: &str| -> Option<(f64, f64)> { Some((value(x, env)? * sx, value(y, env)? * sy)) };
    let mut commands = Vec::new();
    let mut cur = (0.0, 0.0);
    for cmd in &path.cmds {
        match cmd {
            Cmd::Move(x, y) => { cur = point(x, y)?; commands.push(PathCommand::MoveTo { x: round(cur.0), y: round(cur.1) }); }
            Cmd::Line(x, y) => { cur = point(x, y)?; commands.push(PathCommand::LineTo { x: round(cur.0), y: round(cur.1) }); }
            Cmd::Cubic(v) => {
                let (c1, c2, end) = (point(&v[0], &v[1])?, point(&v[2], &v[3])?, point(&v[4], &v[5])?);
                commands.push(cubic_to(c1, c2, end));
                cur = end;
            }
            Cmd::Quad(v) => {
                // A quadratic segment as the equal cubic: each control point moves two thirds of the way to the quad point.
                let (q, end) = (point(&v[0], &v[1])?, point(&v[2], &v[3])?);
                let toward = |p: (f64, f64), q: (f64, f64)| (p.0 + 2.0 / 3.0 * (q.0 - p.0), p.1 + 2.0 / 3.0 * (q.1 - p.1));
                commands.push(cubic_to(toward(cur, q), toward(end, q), end));
                cur = end;
            }
            Cmd::Arc(wr, hr, st, sw) => {
                let (rx, ry) = (value(wr, env)? * sx, value(hr, env)? * sy);
                let (start, sweep) = (radians(value(st, env)?), radians(value(sw, env)?));
                cur = arc(&mut commands, cur, rx, ry, start, sweep);
            }
            Cmd::Close => commands.push(PathCommand::Close),
        }
    }
    Some(PresetPath { commands, filled: path.filled, stroked: path.stroked })
}

/// Appends an elliptical arc from `cur` as cubic segments of at most a quarter turn. `start` and `sweep` are radians,
/// measured clockwise from +x on the page (y down). Returns the end point.
fn arc(commands: &mut Vec<PathCommand>, cur: (f64, f64), rx: f64, ry: f64, start: f64, sweep: f64) -> (f64, f64) {
    // The centre is where the current point sits on the ellipse at `start`.
    let (cx, cy) = (cur.0 - rx * start.cos(), cur.1 - ry * start.sin());
    let segments = (sweep.abs() / (PI / 2.0)).ceil().max(1.0);
    let step = sweep / segments;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let at = |t: f64| (cx + rx * t.cos(), cy + ry * t.sin());
    // The derivative of the ellipse point with respect to the angle, scaled by the control length `k`.
    let tangent = |t: f64| (-rx * t.sin(), ry * t.cos());
    let mut t = start;
    for _ in 0..segments as usize {
        let next = t + step;
        let (p0, p3) = (at(t), at(next));
        let (d0, d3) = (tangent(t), tangent(next));
        let c1 = (p0.0 + k * d0.0, p0.1 + k * d0.1);
        let c2 = (p3.0 - k * d3.0, p3.1 - k * d3.1);
        commands.push(cubic_to(c1, c2, p3));
        t = next;
    }
    at(start + sweep)
}

fn cubic_to(c1: (f64, f64), c2: (f64, f64), p: (f64, f64)) -> PathCommand {
    PathCommand::CubicTo { x1: round(c1.0), y1: round(c1.1), x2: round(c2.0), y2: round(c2.1), x: round(p.0), y: round(p.1) }
}

fn round(v: f64) -> i64 { v.round() as i64 }

#[cfg(test)]
mod tests {
    use super::*;

    fn end_of(command: &PathCommand) -> (i64, i64) {
        match *command {
            PathCommand::MoveTo { x, y } | PathCommand::LineTo { x, y } | PathCommand::CubicTo { x, y, .. } => (x, y),
            PathCommand::Close => panic!("a close has no end point"),
        }
    }

    #[test]
    fn every_preset_evaluates_with_its_default_adjust_values() {
        let names = names();
        assert!(names.len() >= 180, "the table holds {} presets", names.len());
        for name in names {
            let evaluated = paths(name, 1_000_000, 500_000, &[]);
            assert!(evaluated.is_some_and(|p| !p.is_empty()), "{name} does not evaluate");
        }
    }

    #[test]
    fn a_star_has_its_points_and_stays_in_its_box() {
        let star = paths("star5", 2_000_000, 1_000_000, &[]).expect("star5");
        assert_eq!(star.len(), 1);
        let commands = &star[0].commands;
        // One move, nine line segments to the other points, and a close.
        assert_eq!(commands.len(), 11, "{commands:?}");
        assert!(matches!(commands[0], PathCommand::MoveTo { .. }));
        assert!(matches!(commands[10], PathCommand::Close));
        for command in commands.iter().take(10) {
            let (x, y) = end_of(command);
            assert!((0..=2_000_000).contains(&x) && (0..=1_000_000).contains(&y), "({x}, {y}) is outside the box");
        }
    }

    #[test]
    fn an_arc_ends_on_its_ellipse_and_its_midpoint_is_on_the_ellipse() {
        // From (1000, 0) on a circle of radius 1000 about the origin, a quarter turn clockwise on the page ends at (0, 1000).
        let mut commands = Vec::new();
        let end = arc(&mut commands, (1000.0, 0.0), 1000.0, 1000.0, 0.0, PI / 2.0);
        assert!((end.0 - 0.0).abs() < 1e-6 && (end.1 - 1000.0).abs() < 1e-6, "{end:?}");
        // The single cubic of a quarter turn: its curve at t = 0.5 is on the circle to a fraction of an EMU.
        let PathCommand::CubicTo { x1, y1, x2, y2, x, y } = commands[0] else { panic!("{commands:?}") };
        let mid = |a: f64, b: f64, c: f64, d: f64| (a + 3.0 * b + 3.0 * c + d) / 8.0;
        let (mx, my) = (mid(1000.0, x1 as f64, x2 as f64, x as f64), mid(0.0, y1 as f64, y2 as f64, y as f64));
        assert!(((mx * mx + my * my).sqrt() - 1000.0).abs() < 1.0, "midpoint ({mx}, {my})");
    }

    #[test]
    fn an_adjust_value_changes_the_geometry() {
        let default = paths("roundRect", 1_000_000, 1_000_000, &[]).expect("roundRect");
        let square = paths("roundRect", 1_000_000, 1_000_000, &[("adj".to_string(), 0)]).expect("roundRect");
        assert_ne!(default, square);
        // With no rounding the outline starts at the top-left corner.
        assert_eq!(end_of(&square[0].commands[0]), (0, 0));
        // Every end point is a corner of the box: the rounded corners have collapsed onto them.
        for command in square[0].commands.iter().filter(|c| !matches!(c, PathCommand::Close)) {
            let (x, y) = end_of(command);
            assert!([0, 1_000_000].contains(&x) && [0, 1_000_000].contains(&y), "({x}, {y}) is not a corner");
        }
    }

    #[test]
    fn a_path_marked_without_fill_or_stroke_keeps_its_flags() {
        let arc = preset_shape("n", Rect { x: 0, y: 0, width: 100, height: 100 }, "arc", &[], &Style::default()).expect("arc is a preset");
        assert_eq!(arc.len(), 2);
        // The table marks the first path stroke="false" (filled only) and the second fill="none" (stroked only).
        let Primitive::Path { style: fill_only, .. } = &arc[0] else { panic!("{arc:?}") };
        let Primitive::Path { style: stroke_only, .. } = &arc[1] else { panic!("{arc:?}") };
        assert_eq!(fill_only.stroke_width, 0);
        assert_eq!(stroke_only.fill, "none");
    }

    #[test]
    fn basic_and_unknown_names_are_left_to_the_shape_drawing() {
        let bounds = Rect { x: 0, y: 0, width: 100, height: 100 };
        for name in ["rect", "roundRect", "ellipse"] {
            assert!(preset_shape("n", bounds, name, &[], &Style::default()).is_none(), "{name}");
        }
        assert!(preset_shape("n", bounds, "notAPreset", &[], &Style::default()).is_none());
        assert!(paths("notAPreset", 100, 100, &[]).is_none());
    }
}

#[cfg(test)]
mod connector_tests {
    use super::*;

    #[test]
    fn a_filled_end_of_an_elbow_connector_is_a_triangle_at_the_last_point_along_its_last_segment() {
        let style = Style { fill: "none".into(), stroke: "#101010".into(), stroke_width: 12_700, stroke_end: Some(LineEnd::Filled), ..Style::default() };
        let bounds = Rect { x: 0, y: 0, width: 1_000_000, height: 1_000_000 };
        let shapes = preset_shape("c1", bounds, "bentConnector2", &[], &style).expect("bentConnector2 is a preset");
        // bentConnector2 runs right and then down, so its end points down: the triangle's tip is the end point.
        assert_eq!(shapes.len(), 2, "the stroke, then one triangle");
        let Primitive::Path { path: stroke, style: stroke_style, .. } = &shapes[0] else { panic!("the stroke is a path") };
        assert_eq!(stroke.commands.len(), 3);
        assert_eq!(stroke_style.fill, "none");
        assert!(stroke_style.stroke_end.is_none(), "the path keeps no end of its own");
        let Primitive::Path { path: marker, style: marker_style, .. } = &shapes[1] else { panic!("the end is a path") };
        assert_eq!(marker.commands[0], PathCommand::MoveTo { x: 1_000_000, y: 1_000_000 });
        assert_eq!(marker_style.fill, "#101010");
        assert_eq!(marker_style.stroke, "none");
    }

    #[test]
    fn a_closed_preset_has_no_line_ends() {
        let style = Style { fill: "#FFFFFF".into(), stroke: "#101010".into(), stroke_width: 12_700, stroke_end: Some(LineEnd::Filled), ..Style::default() };
        let bounds = Rect { x: 0, y: 0, width: 1_000_000, height: 1_000_000 };
        let shapes = preset_shape("s1", bounds, "star5", &[], &style).expect("star5 is a preset");
        assert!(shapes.iter().all(|s| matches!(s, Primitive::Path { style, .. } if style.stroke_end.is_none())));
        assert_eq!(shapes.len(), 1, "a closed path draws no line end");
    }
}
