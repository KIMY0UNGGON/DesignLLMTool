//! EQ fields (`{ eq ... }`, ECMA-376 Part 1 §17.16.5.20) as Word 16 lays them out (docs/office/word-layout-model.md §4.32, record 402).
//!
//! Word computes an EQ field's result whenever it lays the field out; the corpus's fields store none (`w:fldChar` begin, `w:instrText`,
//! end). The layout gives each such field a box built from the measured rules (eq_field_cases.py) and holds it as an inline picture in a
//! placeholder run where the field starts, as an equation's box is held (`crate::math`); [`draw`] replaces the picture with the field's
//! glyphs and lines. Lengths are points at the run's size (`f` = size / 12 pt for the constants measured at 12 pt).

use std::collections::BTreeMap;

use designllm_contracts::{Artifact, DltResult, EngineContext, FlowBlock, FlowDocument, Id, Point, Primitive, Rect, RenderProvider, RenderScene, ShapedText, Style, TextRun, EMU_PER_PT};
use designllm_flow as flow;
use roxmltree::Node;

use crate::engine;
use crate::guard;
use crate::model::{self, Rec};
use crate::props::RunProps;
use crate::tree::{self, elements, is_w, w_attr};

const PT: f64 = EMU_PER_PT as f64;
/// The rule width of a fraction bar, a radical and a box (0.72 pt in Word's PDF).
const RULE: f64 = 0.72;

/// One part of a field's box, relative to its origin (left end of its baseline; y grows down), in points.
#[derive(Debug, Clone)]
enum Item {
    Text { x: f64, y: f64, text: String, layout: Box<(Style, ShapedText)> },
    /// A stroked polyline.
    Line { points: Vec<(f64, f64)> },
}

#[derive(Debug, Clone, Default)]
struct Bx {
    /// Advance: where the next part starts (may be less than the drawn extent, `\d\ba`).
    w: f64,
    a: f64,
    d: f64,
    items: Vec<Item>,
}

impl Bx {
    fn place(&mut self, other: Bx, dx: f64, up: f64) {
        for item in other.items {
            self.items.push(match item {
                Item::Text { x, y, text, layout } => Item::Text { x: x + dx, y: y - up, text, layout },
                Item::Line { points } => Item::Line { points: points.into_iter().map(|(x, y)| (x + dx, y - up)).collect() },
            });
        }
        self.a = self.a.max(other.a + up);
        self.d = self.d.max(other.d - up);
    }

    fn line(&mut self, points: &[(f64, f64)]) {
        self.items.push(Item::Line { points: points.to_vec() });
    }
}

/// A parsed EQ instruction.
#[derive(Debug, Clone, PartialEq)]
enum Eq {
    Text(String),
    /// Text in the instruction run style `.1` (an index into `Ctx::styles`) other than the field's first (record 404).
    Run(String, usize),
    /// `\a`: elements in `cols` columns, `hs`/`vs` points between columns/rows, alignment `l`, `c`, `r`.
    Array { cols: usize, hs: f64, vs: f64, align: char, items: Vec<Vec<Eq>> },
    Frac(Vec<Eq>, Vec<Eq>),
    Radical(Option<Vec<Eq>>, Vec<Eq>),
    Bracket(Vec<Eq>),
    /// `\i`: 'i' integral, 's' sum (`\su`), 'p' product (`\pr`).
    Integral { kind: char, lo: Vec<Eq>, hi: Vec<Eq>, body: Vec<Eq> },
    /// `\s`: the arguments raised by `up` points (negative lowers).
    Script { up: f64, args: Vec<Vec<Eq>> },
    /// `\d`: moves the next part by `dx` points.
    Move(f64),
    /// `\x`: a box around the argument.
    Boxed(Vec<Eq>),
}

struct Parser<'a> {
    s: &'a [char],
    /// The instruction run style of each character (`Ctx::styles`).
    st: &'a [usize],
    i: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    /// A sequence up to an unmatched `)` or an argument separator (`,` `;`) when `in_arg`.
    fn seq(&mut self, in_arg: bool) -> Vec<Eq> {
        let mut out = Vec::new();
        let mut text = String::new();
        let mut style = 0;
        let flush = |out: &mut Vec<Eq>, text: &mut String, style: usize| {
            if !text.is_empty() {
                let t = std::mem::take(text);
                out.push(if style == 0 { Eq::Text(t) } else { Eq::Run(t, style) });
            }
        };
        while let Some(c) = self.peek() {
            if in_arg && (c == ')' || c == ',' || c == ';') {
                break;
            }
            let mut push = |out: &mut Vec<Eq>, text: &mut String, c: char, k: usize| {
                if k != style {
                    flush(out, text, style);
                    style = k;
                }
                text.push(c);
            };
            if c == '\\' {
                let next = self.s.get(self.i + 1).copied();
                if next.is_some_and(|n| n.is_ascii_alphabetic()) {
                    flush(&mut out, &mut text, style);
                    self.i += 1;
                    if let Some(eq) = self.construct() {
                        out.push(eq);
                    }
                    continue;
                }
                // `\,` `\(` `\\`: the character itself.
                self.i += 1;
                if let Some(n) = next {
                    let k = self.st.get(self.i).copied().unwrap_or(0);
                    push(&mut out, &mut text, n, k);
                    self.i += 1;
                }
                continue;
            }
            let k = self.st.get(self.i).copied().unwrap_or(0);
            push(&mut out, &mut text, c, k);
            self.i += 1;
        }
        flush(&mut out, &mut text, style);
        out
    }

    /// A switch name (letters) and its number (`\co3`, `\up9`).
    fn switch(&mut self) -> (String, Option<f64>) {
        let mut name = String::new();
        while let Some(c) = self.peek().filter(|c| c.is_ascii_alphabetic()) {
            name.push(c.to_ascii_lowercase());
            self.i += 1;
        }
        let mut num = String::new();
        while let Some(c) = self.peek().filter(|c| c.is_ascii_digit() || *c == '.') {
            num.push(c);
            self.i += 1;
        }
        (name, num.parse().ok())
    }

    /// The options after a construct switch (`\co3\hs3`), then its parenthesised arguments.
    fn construct(&mut self) -> Option<Eq> {
        let (name, _) = self.switch();
        let mut opts: Vec<(String, Option<f64>)> = Vec::new();
        loop {
            while self.peek() == Some(' ') {
                self.i += 1;
            }
            if self.peek() == Some('\\') && self.s.get(self.i + 1).is_some_and(|c| c.is_ascii_alphabetic()) {
                self.i += 1;
                opts.push(self.switch());
                continue;
            }
            break;
        }
        let mut args: Vec<Vec<Eq>> = Vec::new();
        if self.peek() == Some('(') {
            self.i += 1;
            loop {
                args.push(self.seq(true));
                match self.peek() {
                    Some(',') | Some(';') => self.i += 1,
                    Some(')') => {
                        self.i += 1;
                        break;
                    }
                    _ => break,
                }
            }
        }
        let opt = |n: &str| opts.iter().find(|(k, _)| k == n).map(|(_, v)| v.unwrap_or(0.0));
        let mut args_iter = args.clone().into_iter();
        let mut next = || args_iter.next().unwrap_or_default();
        Some(match name.as_str() {
            "a" => {
                let align = if opt("al").is_some() { 'l' } else if opt("ar").is_some() { 'r' } else { 'c' };
                Eq::Array { cols: opt("co").map(|c| c.max(1.0) as usize).unwrap_or(1), hs: opt("hs").unwrap_or(0.0), vs: opt("vs").unwrap_or(0.0), align, items: args }
            }
            "f" => Eq::Frac(next(), next()),
            "r" => {
                if args.len() >= 2 {
                    Eq::Radical(Some(next()), next())
                } else {
                    Eq::Radical(None, next())
                }
            }
            "b" => Eq::Bracket(joined(args)),
            "i" => {
                let kind = if opt("su").is_some() { 's' } else if opt("pr").is_some() { 'p' } else { 'i' };
                Eq::Integral { kind, lo: next(), hi: next(), body: next() }
            }
            "s" => {
                // `\s(x)` alone raises x 3 pt (s); `\upN` raises, `\doN` lowers N pt.
                let up = opt("up").or(opt("do").map(|v| -v)).unwrap_or(3.0);
                Eq::Script { up, args }
            }
            "d" => Eq::Move(opt("fo").unwrap_or(0.0) - opt("ba").unwrap_or(0.0)),
            "x" => Eq::Boxed(joined(args)),
            _ => Eq::Text(args.into_iter().flatten().filter_map(|e| if let Eq::Text(t) | Eq::Run(t, _) = e { Some(t) } else { None }).collect()),
        })
    }
}

/// The arguments of a construct that takes one (`\b`, `\x`) as one sequence, the separators shown (c11 `\x(p=(x,y,z))`).
fn joined(args: Vec<Vec<Eq>>) -> Vec<Eq> {
    let mut out = Vec::new();
    for (k, arg) in args.into_iter().enumerate() {
        if k > 0 {
            out.push(Eq::Text(",".into()));
        }
        out.extend(arg);
    }
    out
}

/// The parts of an EQ instruction (`eq` and its leading spaces taken off); None for another field.
fn parse(instruction: &str) -> Option<Vec<Eq>> {
    parse_styled(instruction, &[])
}

/// [`parse`] with each character's instruction run style `styles` (`Ctx::styles`; missing ones are 0).
fn parse_styled(instruction: &str, styles: &[usize]) -> Option<Vec<Eq>> {
    let all: Vec<char> = instruction.chars().collect();
    let start = all.iter().position(|c| !c.is_whitespace())?;
    let head: String = all.get(start..start + 2)?.iter().collect();
    if !head.eq_ignore_ascii_case("eq") || all.get(start + 2).is_some_and(|c| c.is_alphanumeric()) {
        return None;
    }
    let from = (start + 2..all.len()).find(|&i| !all[i].is_whitespace()).unwrap_or(all.len());
    let to = (from..all.len()).rev().find(|&i| !all[i].is_whitespace()).map(|i| i + 1).unwrap_or(from);
    let st: Vec<usize> = (from..to).map(|i| styles.get(i).copied().unwrap_or(0)).collect();
    Some(Parser { s: &all[from..to], st: &st, i: 0 }.seq(false))
}

struct Ctx<'a> {
    renderer: &'a dyn RenderProvider,
    style: Style,
    /// The instruction runs' styles; the first is `style`, the field's (record 404).
    styles: Vec<Style>,
    /// The run size over 12 pt.
    f: f64,
    /// The line above (ascent + line gap) and below (descent) of the run's font, and the math axis (half the ascent).
    la: f64,
    ld: f64,
    axis: f64,
}

impl Ctx<'_> {
    fn shaped(&self, text: &str, scale: f64) -> Option<(ShapedText, Style)> {
        let style = Style { font_size: (self.style.font_size as f64 * scale).round() as i64, ..self.style.clone() };
        self.renderer.shape_text(text, &style).ok().map(|s| (s, style))
    }

    /// A text part: its advance and the run's line room.
    fn text(&self, text: &str) -> Bx {
        let Some((shaped, style)) = self.shaped(text, 1.0) else { return Bx::default() };
        let w = shaped.size.width as f64 / PT;
        Bx { w, a: self.la, d: self.ld, items: vec![Item::Text { x: 0.0, y: 0.0, text: text.to_string(), layout: Box::new((style, shaped)) }] }
    }

    /// A text part in instruction run style `k`: Word draws each character of the field in its own instruction run's format (size,
    /// font, superscript), not the field's first run's or the next run's (eq_field_cases.py `own_big`, `part_big`, `own_font`,
    /// `begin_big`, `z_big`). A superscript is drawn at two thirds of the size and raised a third (`sup`: Arial 12 → 8.04 pt raised
    /// 3.96 pt), a subscript two thirds and lowered a sixth (unmeasured), `w:position` raises or lowers.
    fn run(&self, text: &str, k: usize) -> Bx {
        let Some(base) = self.styles.get(k) else { return self.text(text) };
        let size = base.font_size;
        let (style, raise) = match base.baseline {
            Some(designllm_contracts::TextBaseline::Superscript) => (Style { font_size: size * 2 / 3, baseline: None, ..base.clone() }, size / 3),
            Some(designllm_contracts::TextBaseline::Subscript) => (Style { font_size: size * 2 / 3, baseline: None, ..base.clone() }, -(size / 6)),
            None => (base.clone(), 0),
        };
        let raise = (raise + base.position) as f64 / PT;
        let Ok(full) = self.renderer.shape_text("x", &Style { baseline: None, ..base.clone() }) else { return Bx::default() };
        let Ok(shaped) = self.renderer.shape_text(text, &style) else { return Bx::default() };
        let (la, ld) = ((full.ascent + full.line_gap) as f64 / PT, full.descent as f64 / PT);
        // A superscript or subscript keeps the run's room (`sup`, `c03_sup`: the line and the radical as tall as without it); a raised
        // or lowered run (`w:position`) takes its glyphs' room (unmeasured).
        let (a, d) = if base.baseline.is_some() {
            (la, ld)
        } else {
            ((shaped.ascent + shaped.line_gap) as f64 / PT + raise, shaped.descent as f64 / PT - raise)
        };
        let w = shaped.size.width as f64 / PT;
        Bx { w, a: la.max(a), d: ld.max(d), items: vec![Item::Text { x: 0.0, y: -raise, text: text.to_string(), layout: Box::new((style, shaped)) }] }
    }

    /// A glyph at `scale` times the run's size with the glyph's own ascent and descent, its baseline `down` below the origin.
    fn glyph(&self, text: &str, scale: f64, down: f64) -> Bx {
        let Some((shaped, style)) = self.shaped(text, scale) else { return Bx::default() };
        let (w, a, d) = (shaped.size.width as f64 / PT, shaped.ascent as f64 / PT, shaped.descent as f64 / PT);
        Bx { w, a: a - down, d: d + down, items: vec![Item::Text { x: 0.0, y: down, text: text.to_string(), layout: Box::new((style, shaped)) }] }
    }

    fn row(&self, parts: &[Eq]) -> Bx {
        let mut bx = Bx { a: self.la, d: self.ld, ..Bx::default() };
        let mut x = 0.0;
        for part in parts {
            let child = self.part(part);
            let w = child.w;
            bx.place(child, x, 0.0);
            x += w;
        }
        bx.w = x;
        bx
    }

    fn part(&self, eq: &Eq) -> Bx {
        let f = self.f;
        match eq {
            Eq::Text(t) => self.text(t),
            Eq::Run(t, k) => self.run(t, *k),
            Eq::Move(dx) => Bx { w: *dx, ..Bx::default() },
            Eq::Array { cols, hs, vs, align, items } => {
                let boxes: Vec<Bx> = items.iter().map(|i| self.row(i)).collect();
                let cols = (*cols).max(1);
                let rows: Vec<&[Bx]> = boxes.chunks(cols).collect();
                let widths: Vec<f64> = (0..cols).map(|c| rows.iter().filter_map(|r| r.get(c)).map(|b| b.w).fold(0.0, f64::max)).collect();
                // Rows a line apart (each at least the font's line), `\vs` between them, the stack centred on the axis (H2).
                let heights: Vec<(f64, f64)> = rows.iter().map(|r| (r.iter().map(|b| b.a).fold(self.la, f64::max), r.iter().map(|b| b.d).fold(self.ld, f64::max))).collect();
                let total: f64 = heights.iter().map(|(a, d)| a + d).sum::<f64>() + vs * (rows.len().saturating_sub(1)) as f64;
                let top = -self.axis - total / 2.0;
                let mut out = Bx::default();
                let mut y = top;
                for (row, (a, d)) in rows.iter().zip(&heights) {
                    let baseline = y + a;
                    let mut x = 0.0;
                    for (c, cell) in row.iter().enumerate() {
                        let room = widths[c];
                        let dx = match align {
                            'l' => 0.0,
                            'r' => room - cell.w,
                            _ => (room - cell.w) / 2.0,
                        };
                        out.place(cell.clone(), x + hs / 2.0 + dx, -baseline);
                        x += room + hs;
                    }
                    y = baseline + d + vs;
                }
                out.a = out.a.max(-top);
                out.d = out.d.max(top + total);
                out.w = widths.iter().map(|w| w + hs).sum();
                out
            }
            Eq::Frac(num, den) => {
                // Numerator on the axis, denominator hanging from it, a bar as wide as the wider (H3); 0.96 pt more room below at 12 and 24 pt.
                let (n, d) = (self.row(num), self.row(den));
                let w = n.w.max(d.w);
                let mut out = Bx::default();
                let (nw, dw) = (n.w, d.w);
                let (na, nd, da) = (n.a, n.d, d.a);
                out.place(n, (w - nw) / 2.0, self.axis + nd);
                out.place(d, (w - dw) / 2.0, self.axis - da);
                out.line(&[(0.0, -self.axis), (w, -self.axis)]);
                out.a = out.a.max(self.axis + na + nd);
                out.d += 0.96;
                out.w = w;
                out
            }
            Eq::Radical(index, body) => {
                // A 7.68 pt sign, the body 1.08 pt after it under a bar 0.39 pt over its top; 1.78 pt more room above (H4).
                let b = self.row(body);
                let mut out = Bx::default();
                let mut sign_x = 0.0;
                if let Some(index) = index {
                    // Measured once (r_idx, 12 pt): the index at 1.02, 8.16 up; the sign 2.82 right; room 4.33 over the index.
                    let i = self.row(index);
                    let ratio = i.w / (6.67 * f);
                    sign_x = 2.82 * f * if ratio.is_nan() { 0.0 } else { ratio.clamp(0.0, 3.0) };
                    let top = i.a + 8.16 * f;
                    out.place(i, 1.02 * f, 8.16 * f);
                    out.a = out.a.max(top + 4.33 * f);
                }
                let over = -(b.a + 0.39 * f);
                let bottom = b.d - 0.14 * f;
                // 7.68 pt wide for a sign 14.04 pt tall, wider as it grows (r_tall: 15.6 for 28.56).
                let sign = 7.68 * f * ((bottom - over) / (14.04 * f)).max(1.0);
                let (bw, ba, bd) = (b.w, b.a, b.d);
                out.line(&[(sign_x, over + (bottom - over) * 0.62), (sign_x + sign * 0.3, bottom), (sign_x + sign, over), (sign_x + sign + 1.08 * f + bw, over)]);
                out.place(b, sign_x + sign + 1.08 * f, 0.0);
                out.a = out.a.max(ba + 2.17 * f);
                out.d = out.d.max(bd);
                out.w = sign_x + sign + 1.08 * f + bw;
                out
            }
            Eq::Bracket(body) => {
                let b = self.row(body);
                let one_line = b.a <= self.la + 0.5 && b.d <= self.ld + 0.5;
                let mut out = Bx::default();
                if one_line {
                    // 14.04/12 of the size, 0.48 pt under the baseline (H5, b).
                    let (l, r) = (self.glyph("(", 1.17, 0.48 * f), self.glyph(")", 1.17, 0.48 * f));
                    let (lw, rw, bw) = (l.w, r.w, b.w);
                    out.place(l, 0.0, 0.0);
                    out.place(b, lw, 0.0);
                    out.place(r, lw + bw, 0.0);
                    out.w = lw + bw + rw;
                } else {
                    // Symbol pieces in Word (b_tall): here a curve of the body's height, 4.6 pt wide.
                    let side = 4.6 * f;
                    let (top, bottom, bw) = (-b.a, b.d + 0.12 * f, b.w);
                    let mid = (top + bottom) / 2.0;
                    out.line(&[(side * 0.8, top), (side * 0.25, mid), (side * 0.8, bottom)]);
                    let rx = side + bw;
                    out.line(&[(rx + side * 0.2, top), (rx + side * 0.75, mid), (rx + side * 0.2, bottom)]);
                    out.place(b, side, 0.0);
                    out.a = out.a.max(-top);
                    out.d = out.d.max(bottom);
                    out.w = 2.0 * side + bw;
                }
                out
            }
            Eq::Integral { kind, lo, hi, body } => {
                // Limits stacked over and under the sign, centred with it; the body after the sign (H6, measured constants).
                let (lo, hi, b) = (self.row(lo), self.row(hi), self.row(body));
                let height = (b.a + b.d).max(14.04 * f);
                let (sign_w, hi_gap, lo_gap) = match kind {
                    's' => (10.04 * height / 14.04, 0.0, 1.68 * f),
                    'p' => (11.8 * height / 14.04, 0.0, 1.68 * f),
                    _ => (8.46 * f, 0.97 * f, 2.89 * f),
                };
                let centre = lo.w.max(hi.w).max(sign_w) / 2.0;
                let mut out = Bx::default();
                let (ba, bd, bw) = (b.a, b.d, b.w);
                let hi_base = -(ba + hi_gap + hi.d);
                let lo_base = bd + lo_gap + lo.a;
                let (hw, lw) = (hi.w, lo.w);
                out.place(hi, centre - hw / 2.0, -hi_base);
                out.place(lo, centre - lw / 2.0, -lo_base);
                let x0 = centre - sign_w / 2.0;
                match kind {
                    's' | 'p' => {
                        let glyph = self.glyph(if *kind == 's' { "\u{03A3}" } else { "\u{03A0}" }, height / (12.0 * f), 0.96 * f);
                        let gw = glyph.w;
                        out.place(glyph, centre - gw / 2.0, 0.0);
                    }
                    _ => {
                        let (top, bottom) = (-ba - 0.5 * f, bd + 1.5 * f);
                        out.line(&[(x0 + sign_w * 0.75, top), (x0 + sign_w * 0.55, top + 1.0 * f), (x0 + sign_w * 0.4, bottom - 1.0 * f), (x0 + sign_w * 0.2, bottom)]);
                    }
                }
                out.place(b, centre + sign_w / 2.0, 0.0);
                out.w = centre + sign_w / 2.0 + bw;
                out
            }
            Eq::Script { up, args } => {
                let mut out = Bx::default();
                let mut w = 0.0f64;
                for arg in args {
                    let b = self.row(arg);
                    w = w.max(b.w);
                    out.place(b, 0.0, up * f);
                }
                out.w = w;
                out
            }
            Eq::Boxed(body) => {
                // Lines on the body's box, 1.2 pt out at the sides; the line takes 3.97 pt more above and 4.09 pt below (H9, constants).
                let b = self.row(body);
                let (ba, bd, bw) = (b.a, b.d, b.w);
                let (left, right) = (1.2 * f, 4.1 * f + bw + 2.0 * f);
                let (top, bottom) = (-(ba + 0.15 * f), bd + 0.22 * f);
                let mut out = Bx::default();
                out.place(b, 4.1 * f, 0.0);
                out.line(&[(left, top), (right, top), (right, bottom), (left, bottom), (left, top)]);
                out.a = ba + 3.97 * f;
                out.d = bd + 4.09 * f;
                out.w = right + 1.9 * f;
                out
            }
        }
    }
}

/// A laid-out field: its advance, the line room above and below its baseline, and its parts.
#[derive(Debug, Clone)]
pub(crate) struct Field {
    /// The id of the placeholder run that holds the field's box in the layout copy.
    pub run_id: Id,
    pub paragraph_id: Id,
    /// The model run the field stands before; None at the paragraph's end.
    pub before: Option<Id>,
    pub style: Style,
    pub width: i64,
    pub above: i64,
    pub below: i64,
    items: Vec<Item>,
}

/// Lays out the EQ instruction `instruction`, each character in its instruction run style (`chars`, indices into `styles`; `styles[0]`
/// the field's; H1: the line takes the box's room above and below, at least the font's line).
fn layout_styled(instruction: &str, chars: &[usize], styles: &[Style], renderer: &dyn RenderProvider) -> Option<(i64, i64, i64, Vec<Item>)> {
    let parts = parse_styled(instruction, chars)?;
    let style = styles.first()?;
    let probe = renderer.shape_text("x", style).ok()?;
    let ascent = probe.ascent as f64 / PT;
    let ctx = Ctx {
        renderer,
        style: style.clone(),
        styles: styles.to_vec(),
        f: style.font_size as f64 / (12.0 * PT),
        la: (probe.ascent + probe.line_gap) as f64 / PT,
        ld: probe.descent as f64 / PT,
        axis: ascent / 2.0,
    };
    let bx = ctx.row(&parts);
    let emu = |v: f64| (v * PT).round() as i64;
    Some((emu(bx.w).max(1), emu(bx.a.max(ctx.la)), emu(bx.d.max(ctx.ld)), bx.items))
}

/// The EQ fields without a stored result of the document's paragraphs (begin, instruction, end runs, which the parser keeps as markers
/// of the next run or of the paragraph's end), each character laid out in its own instruction run's style (record 404; before, the
/// field took the style of the run after it).
pub(crate) fn fields(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Vec<Field>> {
    let Some(native) = artifact.native.as_ref() else { return Ok(Vec::new()) };
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    if !tree.root().descendants().any(|n| is_w(n, "instrText") && n.text().is_some_and(|t| parse(t).is_some())) {
        return Ok(Vec::new());
    }
    let records = model::records_from_mappings(&native.mappings)?;
    let document = engine::document_of(artifact)?;
    let mut out = Vec::new();
    flow::tree::for_each_paragraph(document, |p| {
        let Some(Rec::Paragraph { path: Some(path), tail, .. }) = records.get(&p.id) else { return };
        let Some(node) = tree::node_at(tree.root(), path) else { return };
        let kids = elements(node);
        let pstyle = elements(node)
            .into_iter()
            .find(|c| is_w(*c, "pPr"))
            .and_then(|ppr| elements(ppr).into_iter().find(|c| is_w(*c, "pStyle")))
            .and_then(|c| w_attr(c, "val"));
        for (k, (begin, segments)) in eq_fields(&kids).into_iter().enumerate() {
            let owner = p.runs.iter().position(|r| matches!(records.get(&r.id), Some(Rec::Run { lead, .. }) if lead.contains(&begin)));
            if owner.is_none() && !tail.contains(&begin) {
                continue;
            }
            // Each instruction run's style over the paragraph style chain (a table style's run properties are not applied).
            let mut styles: Vec<Style> = Vec::new();
            let mut chars: Vec<usize> = Vec::new();
            let mut instruction = String::new();
            for (text, rpr) in &segments {
                let direct = RunProps::parse(*rpr, &original.styles.theme);
                let rstyle = rpr.and_then(|r| elements(r).into_iter().find(|c| is_w(*c, "rStyle"))).and_then(|c| w_attr(c, "val"));
                let style = original.styles.run_style_in(pstyle, rstyle, &direct, None);
                let index = styles.iter().position(|s| *s == style).unwrap_or_else(|| {
                    styles.push(style);
                    styles.len() - 1
                });
                chars.extend(std::iter::repeat_n(index, text.chars().count()));
                instruction.push_str(text);
            }
            let Some((width, above, below, items)) = layout_styled(&instruction, &chars, &styles, context.renderer) else { continue };
            let style = styles[0].clone();
            out.push(Field {
                run_id: format!("{}#eq{k}", p.id),
                paragraph_id: p.id.clone(),
                before: owner.map(|i| p.runs[i].id.clone()),
                style,
                width,
                above,
                below,
                items,
            });
        }
    });
    Ok(out)
}

type InstructionRuns<'a, 'i> = Vec<(String, Option<Node<'a, 'i>>)>;

/// The EQ fields among a paragraph's children that store no result: the index of the begin run and the instruction's pieces, each
/// with its run's `w:rPr`.
fn eq_fields<'a, 'i>(kids: &[Node<'a, 'i>]) -> Vec<(usize, InstructionRuns<'a, 'i>)> {
    let mut out = Vec::new();
    let mut open: Option<(usize, InstructionRuns<'a, 'i>, bool)> = None;
    for (index, kid) in kids.iter().enumerate() {
        if !is_w(*kid, "r") {
            continue;
        }
        for child in elements(*kid) {
            if is_w(child, "fldChar") {
                match w_attr(child, "fldCharType") {
                    Some("begin") => open = Some((index, Vec::new(), false)),
                    Some("separate") => {
                        if let Some(o) = open.as_mut() {
                            o.2 = true;
                        }
                    }
                    Some("end") => {
                        if let Some((begin, pieces, separated)) = open.take() {
                            let instruction: String = pieces.iter().map(|(t, _)| t.as_str()).collect();
                            if !separated && parse(&instruction).is_some() {
                                out.push((begin, pieces));
                            }
                        }
                    }
                    _ => {}
                }
            } else if is_w(child, "instrText") {
                if let Some(o) = open.as_mut() {
                    let rpr = elements(*kid).into_iter().find(|c| is_w(*c, "rPr"));
                    o.1.push((child.text().unwrap_or_default().to_string(), rpr));
                }
            }
        }
    }
    out
}

/// Puts each field's placeholder run into `document` (the layout's copy) before its run or at its paragraph's end.
pub(crate) fn insert_runs(document: &mut FlowDocument, fields: &[Field]) {
    if fields.is_empty() {
        return;
    }
    let by_paragraph: BTreeMap<&str, Vec<&Field>> = fields.iter().fold(BTreeMap::new(), |mut m, f| {
        m.entry(f.paragraph_id.as_str()).or_default().push(f);
        m
    });
    fn visit(blocks: &mut [FlowBlock], by_paragraph: &BTreeMap<&str, Vec<&Field>>) {
        for block in blocks {
            match block {
                FlowBlock::Paragraph(p) => {
                    let Some(fields) = by_paragraph.get(p.id.as_str()) else { continue };
                    for field in fields {
                        let mut run = TextRun::new(field.run_id.clone(), crate::math::PLACEHOLDER);
                        run.style = field.style.clone();
                        run.protected = true;
                        let at = field.before.as_ref().and_then(|id| p.runs.iter().position(|r| &r.id == id)).unwrap_or(p.runs.len());
                        p.runs.insert(at, run);
                    }
                }
                FlowBlock::Table(table) => {
                    for row in &mut table.rows {
                        for cell in row.iter_mut() {
                            visit(&mut cell.blocks, by_paragraph);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    for section in &mut document.sections {
        visit(&mut section.blocks, &by_paragraph);
    }
}

/// The asset standing for a field's box in the flow. It is never stored or read.
pub(crate) fn asset(run_id: &str) -> designllm_contracts::AssetRef {
    designllm_contracts::AssetRef { sha256: designllm_contracts::sha256(run_id.as_bytes()), mime: "application/x-eq-field".to_string(), bytes: 0 }
}

/// Replaces the reserved box of each field with its glyphs and lines.
pub(crate) fn draw(scene: &mut RenderScene, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<()> {
    let fields: BTreeMap<Id, Field> = fields(artifact, context)?.into_iter().map(|f| (f.run_id.clone(), f)).collect();
    if fields.is_empty() {
        return Ok(());
    }
    for page in scene.pages.iter_mut() {
        let mut k = 0;
        while k < page.primitives.len() {
            let Primitive::Image { node_id, bounds, .. } = &page.primitives[k] else {
                k += 1;
                continue;
            };
            let Some(field) = fields.get(node_id) else {
                k += 1;
                continue;
            };
            let origin = Point { x: bounds.x, y: bounds.y + field.above };
            let drawn = primitives(field, &node_id.clone(), origin);
            let count = drawn.len();
            page.primitives.splice(k..k + 1, drawn);
            k += count;
        }
    }
    Ok(())
}

fn primitives(field: &Field, node_id: &str, origin: Point) -> Vec<Primitive> {
    let color = if field.style.color.is_empty() { "#000000".to_string() } else { field.style.color.clone() };
    let at = |x: f64, y: f64| Point { x: origin.x + (x * PT).round() as i64, y: origin.y + (y * PT).round() as i64 };
    let mut out = Vec::new();
    for item in &field.items {
        match item {
            Item::Text { x, y, text, layout } => {
                let (style, shaped) = layout.as_ref();
                let p = at(*x, *y);
                let bounds = Rect { x: p.x, y: p.y - shaped.ascent, width: shaped.size.width.max(1), height: (shaped.ascent + shaped.descent).max(1) };
                out.push(Primitive::Text { node_id: node_id.to_string(), bounds, origin: p, text: text.clone(), style: style.clone(), shaped: shaped.clone() });
            }
            Item::Line { points } => {
                let style = Style { stroke: color.clone(), stroke_width: (RULE * PT) as i64, ..Style::default() };
                for pair in points.windows(2) {
                    out.push(Primitive::Line { node_id: node_id.to_string(), from: at(pair[0].0, pair[0].1), to: at(pair[1].0, pair[1].1), style: style.clone(), arrow: false });
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eq_instructions_parse_into_their_constructs() {
        assert_eq!(parse(r"eq \f(1,2)"), Some(vec![Eq::Frac(vec![Eq::Text("1".into())], vec![Eq::Text("2".into())])]));
        assert_eq!(parse("PAGE"), None);
        assert_eq!(parse("equation"), None);
        let Some(parts) = parse(r"eq V\d\ba8()\s\up9(re)\d\ba1()isionary") else { panic!() };
        assert_eq!(parts[0], Eq::Text("V".into()));
        assert_eq!(parts[1], Eq::Move(-8.0));
        assert_eq!(parts[2], Eq::Script { up: 9.0, args: vec![vec![Eq::Text("re".into())]] });
        let Some(parts) = parse(r"eq \a\co3\hs3(1,2,3,4,5,6)") else { panic!() };
        assert!(matches!(&parts[0], Eq::Array { cols: 3, hs, items, .. } if *hs == 3.0 && items.len() == 6));
    }

    /// The corpus's 11 EQ fields (oxmlsdk__complex0), each between "A" and "Z" in Arial 12 with "Before" and "After" paragraphs around
    /// it (eq_field_cases.py `c01`–`c11`). Word 16: Z's x, and the distances from Before's baseline to Z's and from Z's to After's.
    #[test]
    fn word_16_lays_out_the_corpus_eq_fields_as_tall_and_wide_as_word() {
        const FONTS: &[&str] = &["Arial"];
        if !crate::word_axes::Product::new().has_fonts("word_16_lays_out_the_corpus_eq_fields_as_tall_and_wide_as_word", FONTS) {
            return;
        }
        use designllm_contracts::{Primitive, EMU_PER_PT};
        const WORD: [(&str, f64, f64, f64); 11] = [
            (r"eq \a\co3(1,2,3,2,3,1,3,1,2)", 100.10, 28.68, 26.52),
            (r"eq x = \f(1,2)", 106.46, 21.72, 20.64),
            (r"eq x = -b + \f(\r(b2 - 4ac),2a)", 176.21, 24.00, 20.64),
            (r"eq V\d\ba8()\s\up9(re)\d\ba1()isionary Manuals", 179.81, 22.80, 13.80),
            (r"eq \b(\a\co3\hs3(1,2,3,4,5,6))\b(\a(5,4,3))", 134.18, 28.68, 26.64),
            (r"eq \f(a,b)", 86.78, 21.72, 20.64),
            (r"eq Average = \f(Sum,Count)", 170.45, 21.72, 20.64),
            (r"eq \i(\r(-3,a),\f(1,\r(b)),e\s(n))", 108.62, 47.64, 41.88),
            (r"eq \i\su(i=0,n\s(2),\r(i))", 105.26, 32.76, 29.40),
            (r"eq \i\pr(i=0,n\s(2),\r(i))", 106.22, 32.76, 29.40),
            (r"eq \x(p=(x,y,z))", 134.42, 17.76, 17.88),
        ];
        let w = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
        let rpr = r#"<w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/><w:sz w:val="24"/></w:rPr>"#;
        let ppr = r#"<w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>"#;
        let product = crate::word_axes::Product::new();
        let mut misses = Vec::new();
        for (k, (instr, zx, up, dn)) in WORD.iter().enumerate() {
            let run = |t: &str| format!(r#"<w:r>{rpr}<w:t xml:space="preserve">{t}</w:t></w:r>"#);
            let field = format!(
                r#"<w:r>{rpr}<w:fldChar w:fldCharType="begin"/></w:r><w:r>{rpr}<w:instrText xml:space="preserve">{instr}</w:instrText></w:r><w:r>{rpr}<w:fldChar w:fldCharType="end"/></w:r>"#
            );
            let body = format!(
                r#"<w:p>{ppr}{}</w:p><w:p>{ppr}{}{field}{}</w:p><w:p>{ppr}{}</w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>"#,
                run("Before"), run("A"), run("Z"), run("After")
            );
            let mut package = designllm_package::Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
            package.set_part("word/document.xml", format!(r#"<w:document {w}><w:body>{body}</w:body></w:document>"#).into_bytes()).unwrap();
            let assets = crate::word_axes::Assets::default();
            let artifact = product.open(&package.encode().unwrap(), &assets).unwrap();
            let scene = product.layout(&artifact, &assets).unwrap();
            let texts: Vec<(String, f64, f64)> = scene.pages[0]
                .primitives
                .iter()
                .filter_map(|p| match p {
                    Primitive::Text { text, origin, .. } => Some((text.clone(), origin.x as f64 / EMU_PER_PT as f64, origin.y as f64 / EMU_PER_PT as f64)),
                    _ => None,
                })
                .collect();
            let at = |t: &str| texts.iter().find(|(s, ..)| s.trim_end() == t).map(|(_, x, y)| (*x, *y)).unwrap_or_else(|| panic!("{t} in {texts:?}"));
            let ((_, before), (x, z), (_, after)) = (at("Before"), at("Z"), at("After"));
            // c08 (an integral whose limits are a radical with an index and a fraction) is within 1.2 pt (§4.32, measured constants).
            let tolerance = if k == 7 { 1.2 } else { 0.5 };
            for (name, got, want) in [("Z x", x, *zx), ("up", z - before, *up), ("down", after - z, *dn)] {
                if (got - want).abs() >= tolerance {
                    misses.push(format!("c{:02} {name}: product {got:.2}, Word {want:.2}", k + 1));
                }
            }
        }
        assert!(misses.is_empty(), "{misses:#?}");
    }

    /// eq_field_cases.py (record 404), Arial 12: each character of a field takes its own instruction run's format. Word puts "Z" at
    /// (x, line up, line down): c03 with the corpus's superscript "2" (b²) 172.85 (24.00, 20.64), the "2" at 8.04 pt raised 3.96 pt
    /// above "b" (case `sup`, Z 91.22); a field whose instruction run is 20 pt 90.02 (21.36, 15.48); a 20 pt "y" in a 12 pt field
    /// 102.02; a field before a 20 pt "Z" keeps 12 pt, 86.06 (21.36, 15.48: the "Z" line). Before, the field took the next run's
    /// style and ignored the superscript (c03 Z 176.21).
    #[test]
    fn word_16_draws_each_eq_field_character_in_its_own_instruction_runs_format() {
        const FONTS: &[&str] = &["Arial"];
        if !crate::word_axes::Product::new().has_fonts("word_16_draws_each_eq_field_character_in_its_own_instruction_runs_format", FONTS) {
            return;
        }
        use designllm_contracts::{Primitive, EMU_PER_PT};
        const SUP: &str = r#"<w:vertAlign w:val="superscript"/>"#;
        const BIG: &str = r#"<w:sz w:val="40"/>"#;
        type InstructionCase<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a str, f64, f64, f64);
        let cases: [InstructionCase<'_>; 5] = [
            ("c03_sup", &[("", r"eq x = -b + \f(\r(b"), (SUP, "2 "), ("", r"- 4ac),2a)")], "", 172.85, 24.00, 20.64),
            ("sup", &[("", "eq b"), (SUP, "2")], "", 91.22, 13.80, 13.80),
            ("own_big", &[(BIG, "eq x")], "", 90.02, 21.36, 15.48),
            ("part_big", &[("", "eq x"), (BIG, "y"), ("", "z")], "", 102.02, 21.36, 15.48),
            ("z_big", &[("", "eq x")], BIG, 86.06, 21.36, 15.48),
        ];
        let w = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
        let base = r#"<w:rFonts w:ascii="Arial" w:hAnsi="Arial" w:cs="Arial"/><w:sz w:val="24"/>"#;
        let ppr = r#"<w:pPr><w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>"#;
        let product = crate::word_axes::Product::new();
        let mut misses = Vec::new();
        for (name, runs, z_rpr, zx, up, dn) in cases {
            let run = |rpr: &str, t: &str| format!(r#"<w:r><w:rPr>{base}{rpr}</w:rPr><w:t xml:space="preserve">{t}</w:t></w:r>"#);
            let instr: String = runs
                .iter()
                .map(|(rpr, t)| format!(r#"<w:r><w:rPr>{base}{rpr}</w:rPr><w:instrText xml:space="preserve">{t}</w:instrText></w:r>"#))
                .collect();
            let field = format!(
                r#"<w:r><w:rPr>{base}</w:rPr><w:fldChar w:fldCharType="begin"/></w:r>{instr}<w:r><w:rPr>{base}</w:rPr><w:fldChar w:fldCharType="end"/></w:r>"#
            );
            let body = format!(
                r#"<w:p>{ppr}{}</w:p><w:p>{ppr}{}{field}{}</w:p><w:p>{ppr}{}</w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr>"#,
                run("", "Before"),
                run("", "A"),
                run(z_rpr, "Z"),
                run("", "After")
            );
            let mut package = designllm_package::Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
            package.set_part("word/document.xml", format!(r#"<w:document {w}><w:body>{body}</w:body></w:document>"#).into_bytes()).unwrap();
            let assets = crate::word_axes::Assets::default();
            let artifact = product.open(&package.encode().unwrap(), &assets).unwrap();
            let scene = product.layout(&artifact, &assets).unwrap();
            let texts: Vec<(String, f64, f64, f64)> = scene.pages[0]
                .primitives
                .iter()
                .filter_map(|p| match p {
                    Primitive::Text { text, origin, style, .. } => Some((
                        text.clone(),
                        origin.x as f64 / EMU_PER_PT as f64,
                        origin.y as f64 / EMU_PER_PT as f64,
                        style.font_size as f64 / EMU_PER_PT as f64,
                    )),
                    _ => None,
                })
                .collect();
            let at = |t: &str| texts.iter().find(|(s, ..)| s.trim_end() == t).cloned().unwrap_or_else(|| panic!("{t} in {texts:?}"));
            let ((_, _, before, _), (_, x, z, _), (_, _, after, _)) = (at("Before"), at("Z"), at("After"));
            for (what, got, want) in [("Z x", x, zx), ("up", z - before, up), ("down", after - z, dn)] {
                if (got - want).abs() >= 0.5 {
                    misses.push(format!("{name} {what}: product {got:.2}, Word {want:.2}"));
                }
            }
            if name == "sup" {
                // The superscript "2": 8.04 pt, its baseline 3.96 pt above the line's.
                let (_, _, y, size) = at("2");
                if (size - 8.04).abs() >= 0.5 || (z - y - 3.96).abs() >= 0.5 {
                    misses.push(format!("sup 2: product {size:.2} pt raised {:.2}, Word 8.04 raised 3.96", z - y));
                }
            }
        }
        assert!(misses.is_empty(), "{misses:#?}");
    }
}
