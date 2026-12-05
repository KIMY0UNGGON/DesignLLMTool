//! Icon-set glyphs of conditional formats (X5-E) as vector paths in a 16 x 16 unit box. Excel's own PDF draws each icon as a
//! 24 px bitmap; these shapes follow those bitmaps (the same orientation and colours, sampled from them). The arrow outlines
//! are traced from Excel's arrow bitmaps. Index 0 is the lowest icon of a set, as the conditional rule assigns it. Sets outside
//! this list draw nothing.

use designllm_contracts::{FillRule, PathCommand};

/// One filled shape of a glyph: its colour and outline in glyph units (0 to 16).
pub struct Glyph {
    pub fill: &'static str,
    pub commands: Vec<PathCommand>,
}

/// The view box every glyph path is written in.
pub const VIEW: i64 = 16_000;

const RED: &str = "#D65532";
const RED_LIGHT: &str = "#D86344";
const PINK: &str = "#EDB2A3";
const GOLD: &str = "#EAC282";
const GREEN: &str = "#68A490";
const GREY: &str = "#808080";
const GREY_FLAG: &str = "#727272";
const BLUE: &str = "#4A7DB1";
const BAR_GREY: &str = "#B3B3B3";
const DARK: &str = "#505050";
const LIGHT_GREY: &str = "#B1B1B1";
const WHITE: &str = "#FFFFFF";

type P = (f64, f64);

/// Arrow silhouettes traced from Excel's 24 px arrow bitmaps (display orientation), in glyph units.
const DOWN: &[P] = &[
    (6.00, 1.00), (6.33, 0.67), (9.67, 0.67), (10.00, 1.00), (10.00, 7.00), (10.33, 7.33), (13.67, 4.00), (14.00, 4.33), (14.00, 10.33), (9.00, 15.33), (7.00, 15.33), (2.00, 10.33), (2.00, 4.33), (2.33, 4.00), (5.67, 7.33), (6.00, 7.00),
];
const RIGHT: &[P] = &[
    (4.00, 2.33), (4.33, 2.00), (10.33, 2.00), (15.33, 7.00), (15.33, 9.00), (10.33, 14.00), (4.33, 14.00), (4.00, 13.67), (7.33, 10.33), (7.00, 10.00), (1.00, 10.00), (0.67, 9.67), (0.67, 6.33), (1.00, 6.00), (7.00, 6.00), (7.33, 5.67),
];
const UP: &[P] = &[
    (6.67, 1.00), (7.00, 0.67), (9.00, 0.67), (14.00, 5.67), (14.00, 11.67), (13.67, 12.00), (10.33, 8.67), (10.00, 9.00), (10.00, 15.00), (9.67, 15.33), (6.33, 15.33), (6.00, 15.00), (6.00, 9.00), (5.67, 8.67), (2.33, 12.00), (2.00, 11.67), (2.00, 5.67),
];
const DOWN_RIGHT: &[P] = &[
    (4.00, 1.67), (4.33, 1.33), (5.00, 1.33), (10.33, 6.67), (10.67, 6.33), (10.67, 2.33), (11.00, 2.00), (14.00, 5.00), (14.00, 13.67), (13.67, 14.00), (5.00, 14.00), (2.00, 11.00), (2.33, 10.67), (6.33, 10.67), (6.67, 10.33), (1.33, 5.00), (1.33, 4.33),
];
const UP_RIGHT: &[P] = &[
    (4.67, 2.33), (5.00, 2.00), (13.67, 2.00), (14.00, 2.33), (14.00, 11.00), (11.00, 14.00), (10.67, 13.67), (10.67, 9.67), (10.33, 9.33), (5.00, 14.67), (4.33, 14.67), (1.33, 11.67), (1.33, 11.00), (6.67, 5.67), (6.33, 5.33), (2.33, 5.33), (2.00, 5.00),
];

fn scaled(v: f64) -> i64 {
    (v * 1000.0).round() as i64
}

/// A closed polygon through `points`.
fn polygon(points: &[P]) -> Vec<PathCommand> {
    let mut out = Vec::with_capacity(points.len() + 1);
    for (i, &(x, y)) in points.iter().enumerate() {
        out.push(if i == 0 { PathCommand::MoveTo { x: scaled(x), y: scaled(y) } } else { PathCommand::LineTo { x: scaled(x), y: scaled(y) } });
    }
    out.push(PathCommand::Close);
    out
}

/// A circle as four cubic curves.
fn circle(cx: f64, cy: f64, r: f64) -> Vec<PathCommand> {
    let k = 0.552_284_75 * r;
    let (l, t, rr, b) = (cx - r, cy - r, cx + r, cy + r);
    vec![
        PathCommand::MoveTo { x: scaled(cx), y: scaled(t) },
        PathCommand::CubicTo { x1: scaled(cx + k), y1: scaled(t), x2: scaled(rr), y2: scaled(cy - k), x: scaled(rr), y: scaled(cy) },
        PathCommand::CubicTo { x1: scaled(rr), y1: scaled(cy + k), x2: scaled(cx + k), y2: scaled(b), x: scaled(cx), y: scaled(b) },
        PathCommand::CubicTo { x1: scaled(cx - k), y1: scaled(b), x2: scaled(l), y2: scaled(cy + k), x: scaled(l), y: scaled(cy) },
        PathCommand::CubicTo { x1: scaled(l), y1: scaled(cy - k), x2: scaled(cx - k), y2: scaled(t), x: scaled(cx), y: scaled(t) },
        PathCommand::Close,
    ]
}

/// Turns `points` clockwise by `deg` about `c` (y grows downwards, so positive angles turn clockwise on screen).
fn turn(points: &[P], c: P, deg: f64) -> Vec<P> {
    let (s, co) = deg.to_radians().sin_cos();
    points.iter().map(|&(x, y)| {
        let (dx, dy) = (x - c.0, y - c.1);
        (c.0 + dx * co - dy * s, c.1 + dx * s + dy * co)
    }).collect()
}

/// A quarter of the disc of radius `r`, from `start` to `end` degrees (y down, so 270 is the top), as a polygon from the centre.
fn quarter(start: f64, end: f64, r: f64) -> Vec<P> {
    let mut pts = vec![(8.0, 8.0)];
    for i in 0..=8 {
        let a = (start + (end - start) * f64::from(i) / 8.0).to_radians();
        pts.push((8.0 + r * a.cos(), 8.0 + r * a.sin()));
    }
    pts
}

/// A five-point star centred at (`cx`, `cy`), first point up.
fn star(cx: f64, cy: f64, outer: f64, inner: f64) -> Vec<P> {
    (0..10)
        .map(|i| {
            let r = if i % 2 == 0 { outer } else { inner };
            let a = (-90.0 + 36.0 * f64::from(i)).to_radians();
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}

/// The part of a polygon left of the vertical line `x = limit` (Sutherland-Hodgman against one half-plane).
fn clip_left(subject: &[P], limit: f64) -> Vec<P> {
    let n = subject.len();
    let mut out = Vec::with_capacity(n + 2);
    for i in 0..n {
        let cur = subject[i];
        let prev = subject[(i + n - 1) % n];
        let (cur_in, prev_in) = (cur.0 <= limit, prev.0 <= limit);
        if cur_in != prev_in {
            let t = (limit - prev.0) / (cur.0 - prev.0);
            out.push((limit, prev.1 + t * (cur.1 - prev.1)));
        }
        if cur_in {
            out.push(cur);
        }
    }
    out
}

fn rect(l: f64, t: f64, r: f64, b: f64) -> Vec<P> {
    vec![(l, t), (r, t), (r, b), (l, b)]
}

fn shape(points: &[P], fill: &'static str) -> Glyph {
    Glyph { fill, commands: polygon(points) }
}

fn disc(fill: &'static str) -> Glyph {
    Glyph { fill, commands: circle(8.0, 8.0, 7.5) }
}

/// The rating bars: `filled` of `total` bars in blue, the rest grey, each bar taller than the one before.
fn rating(filled: u32, total: u32) -> Vec<Glyph> {
    let width = if total == 4 { 2.75 } else { 2.2 };
    let step = if total == 4 { 3.75 } else { 2.9 };
    (0..total)
        .map(|i| {
            let x = 1.0 + f64::from(i) * step;
            let h = 4.0 + f64::from(i) * (11.0 / f64::from(total - 1));
            let fill = if i < filled { BLUE } else { BAR_GREY };
            shape(&[(x, 15.0 - h), (x + width, 15.0 - h), (x + width, 15.0), (x, 15.0)], fill)
        })
        .collect()
}

/// Glyphs of icon `index` (0 = lowest) of a set of `count` icons in an icon set named as in the file (`3TrafficLights1`).
/// Empty when the set is not drawn.
pub fn glyphs(set: &str, index: u32, count: u32) -> Vec<Glyph> {
    let i = index.min(count.saturating_sub(1));
    match (set, count) {
        ("3Arrows", 3) => vec![match i { 0 => shape(DOWN, RED), 1 => shape(RIGHT, GOLD), _ => shape(UP, GREEN) }],
        ("3ArrowsGray", 3) => vec![match i { 0 => shape(DOWN, GREY), 1 => shape(RIGHT, GREY), _ => shape(UP, GREY) }],
        ("4Arrows", 4) => vec![match i { 0 => shape(DOWN, RED), 1 => shape(DOWN_RIGHT, GOLD), 2 => shape(UP_RIGHT, GOLD), _ => shape(UP, GREEN) }],
        ("4ArrowsGray", 4) => vec![match i { 0 => shape(DOWN, GREY), 1 => shape(DOWN_RIGHT, GREY), 2 => shape(UP_RIGHT, GREY), _ => shape(UP, GREY) }],
        ("5Arrows", 5) => vec![match i {
            0 => shape(DOWN, RED),
            1 => shape(DOWN_RIGHT, GOLD),
            2 => shape(RIGHT, GOLD),
            3 => shape(UP_RIGHT, GOLD),
            _ => shape(UP, GREEN),
        }],
        ("5ArrowsGray", 5) => vec![match i {
            0 => shape(DOWN, GREY),
            1 => shape(DOWN_RIGHT, GREY),
            2 => shape(RIGHT, GREY),
            3 => shape(UP_RIGHT, GREY),
            _ => shape(UP, GREY),
        }],
        ("3TrafficLights1", 3) => vec![Glyph { fill: [RED, GOLD, GREEN][i as usize], commands: circle(8.0, 8.0, 7.5) }],
        ("3TrafficLights2", 3) => vec![
            shape(&rect(0.5, 0.5, 15.5, 15.5), DARK),
            Glyph { fill: [RED, GOLD, GREEN][i as usize], commands: circle(8.0, 8.0, 4.0) },
        ],
        ("4TrafficLights", 4) => vec![Glyph { fill: [DARK, RED, GOLD, GREEN][i as usize], commands: circle(8.0, 8.0, 7.5) }],
        ("4RedToBlack", 4) => vec![Glyph { fill: [DARK, LIGHT_GREY, PINK, RED_LIGHT][i as usize], commands: circle(8.0, 8.0, 7.5) }],
        ("3Flags", 3) => {
            let fill = [RED, GOLD, GREEN][i as usize];
            vec![
                shape(&rect(2.0, 1.0, 3.6, 15.0), GREY_FLAG),
                shape(&[(3.6, 2.0), (14.0, 5.5), (3.6, 9.0)], fill),
            ]
        }
        ("3Signs", 3) => match i {
            0 => vec![shape(&[(8.0, 1.0), (15.0, 8.0), (8.0, 15.0), (1.0, 8.0)], RED)],
            1 => vec![shape(&[(8.0, 1.5), (15.0, 14.5), (1.0, 14.5)], GOLD)],
            _ => vec![disc(GREEN)],
        },
        ("3Symbols", 3) | ("3Symbols2", 3) => {
            let fill = [RED, GOLD, GREEN][i as usize];
            let mut out = Vec::new();
            if set == "3Symbols" {
                out.push(disc(fill));
            }
            let mark = if set == "3Symbols" { WHITE } else { fill };
            match i {
                0 => {
                    out.push(shape(&turn(&[(3.0, 7.0), (13.0, 7.0), (13.0, 9.0), (3.0, 9.0)], (8.0, 8.0), 45.0), mark));
                    out.push(shape(&turn(&[(3.0, 7.0), (13.0, 7.0), (13.0, 9.0), (3.0, 9.0)], (8.0, 8.0), -45.0), mark));
                }
                1 => {
                    out.push(shape(&[(7.0, 3.5), (9.0, 3.5), (8.7, 10.0), (7.3, 10.0)], mark));
                    out.push(Glyph { fill: mark, commands: circle(8.0, 12.5, 1.2) });
                }
                _ => out.push(shape(&[(3.0, 8.5), (4.6, 7.0), (6.8, 9.2), (11.4, 4.6), (13.0, 6.2), (6.8, 12.4)], mark)),
            }
            out
        }
        ("3Stars", 3) => {
            // Empty and half stars are a grey outline (a grey star with a white star inside); the half star is gold on the left.
            let (outer, inner) = (star(8.0, 8.6, 7.4, 3.1), star(8.0, 8.6, 6.0, 2.5));
            let mut out = vec![shape(&outer, GREY), shape(&inner, WHITE)];
            match i {
                0 => {}
                1 => out.push(shape(&clip_left(&outer, 8.0), GOLD)),
                _ => out.push(shape(&outer, GOLD)),
            }
            out
        }
        ("3Triangles", 3) => match i {
            0 => vec![shape(&[(1.0, 4.0), (15.0, 4.0), (8.0, 12.5)], RED)],
            1 => vec![shape(&rect(1.0, 5.5, 15.0, 10.5), GOLD)],
            _ => vec![shape(&[(8.0, 3.5), (15.0, 12.0), (1.0, 12.0)], GREEN)],
        },
        ("4Rating", 4) => rating((i + 1).min(4), 4),
        ("5Rating", 5) => rating([0, 1, 2, 3, 5][i as usize], 5),
        ("5Boxes", 5) => {
            // Four squares, filled blue from the bottom left: bottom left, bottom right, top left, top right.
            let squares = [
                rect(1.0, 8.4, 7.6, 15.0),
                rect(8.4, 8.4, 15.0, 15.0),
                rect(1.0, 1.0, 7.6, 7.6),
                rect(8.4, 1.0, 15.0, 7.6),
            ];
            squares
                .iter()
                .enumerate()
                .map(|(k, sq)| shape(sq, if (k as u32) < i { BLUE } else { BAR_GREY }))
                .collect()
        }
        ("5Quarters", 5) => {
            // Lowest is empty; each step darkens one more quarter, from the top right, then bottom right, bottom left, top left.
            let mut out = vec![Glyph { fill: WHITE, commands: circle(8.0, 8.0, 7.5) }];
            if i == 4 {
                out = vec![disc(DARK)];
            } else {
                let order = [(270.0, 360.0), (0.0, 90.0), (90.0, 180.0), (180.0, 270.0)];
                for &(a, b) in order.iter().take(i as usize) {
                    out.push(shape(&quarter(a, b, 7.5), DARK));
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

/// The path of a glyph: `view_box` is the glyph box, `fill_rule` non-zero.
pub fn path_of(glyph: &Glyph) -> (Vec<PathCommand>, FillRule) {
    (glyph.commands.clone(), FillRule::Nonzero)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every icon set the engine draws, with its number of icons.
    const SETS: &[(&str, u32)] = &[
        ("3Arrows", 3), ("3ArrowsGray", 3), ("4Arrows", 4), ("4ArrowsGray", 4), ("5Arrows", 5), ("5ArrowsGray", 5),
        ("3TrafficLights1", 3), ("3TrafficLights2", 3), ("4TrafficLights", 4), ("4RedToBlack", 4), ("3Flags", 3),
        ("3Signs", 3), ("3Symbols", 3), ("3Symbols2", 3), ("3Stars", 3), ("3Triangles", 3), ("4Rating", 4), ("5Rating", 5),
        ("5Boxes", 5), ("5Quarters", 5),
    ];

    #[test]
    fn every_icon_of_every_set_has_a_glyph() {
        for &(set, count) in SETS {
            for index in 0..count {
                assert!(!glyphs(set, index, count).is_empty(), "{set} icon {index} of {count} has no glyph");
            }
        }
    }

    #[test]
    fn an_unknown_set_or_a_wrong_count_draws_nothing() {
        assert!(glyphs("9Nothing", 0, 3).is_empty());
        assert!(glyphs("3Arrows", 0, 4).is_empty(), "3Arrows has three icons, not four");
    }

    #[test]
    fn the_three_arrows_are_red_gold_and_green() {
        let fills: Vec<&str> = (0..3).map(|i| glyphs("3Arrows", i, 3)[0].fill).collect();
        assert_eq!(fills, [RED, GOLD, GREEN]);
    }

    #[test]
    fn five_boxes_fill_one_more_of_four_squares_per_step() {
        let fills: Vec<&str> = glyphs("5Boxes", 2, 5).iter().map(|g| g.fill).collect();
        assert_eq!(fills, [BLUE, BLUE, BAR_GREY, BAR_GREY]);
        assert_eq!(glyphs("5Boxes", 4, 5).iter().filter(|g| g.fill == BLUE).count(), 4, "the top icon is all four");
    }

    #[test]
    fn five_quarters_darken_one_quarter_per_step_and_the_top_is_full() {
        assert_eq!(glyphs("5Quarters", 0, 5)[0].fill, WHITE, "the lowest icon is an empty circle");
        assert_eq!(glyphs("5Quarters", 3, 5).len(), 4, "the circle and three darkened quarters");
        assert_eq!(glyphs("5Quarters", 4, 5)[0].fill, DARK, "the top icon is a full disc");
    }
}
