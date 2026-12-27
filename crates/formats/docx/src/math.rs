//! DOCX equations (OMML `m:oMath`, `m:oMathPara`): the box layout Word 16 gives them (docs/office/word-math-model.md).
//!
//! The parser keeps an equation as one protected atom, saved with its own bytes. The layout reserves the equation's box as an inline
//! picture (`engine::inline_pictures`), and [`draw`] replaces that picture with the equation's glyphs and rules. The boxes follow the
//! OpenType MATH rules (learn.microsoft.com/typography/opentype/spec/math) with the font's MATH constants, as Word measured:
//! fractions, scripts, n-ary operators with limits, radicals, delimiters, matrices and equation arrays, accents, bars, lower and
//! upper limits and function applications; any other element is laid out as a row of its arguments. Without a math font (no MATH
//! table) the equation stays a line of its text.

use std::collections::BTreeMap;

use designllm_contracts::{Artifact, DltResult, EngineContext, Id, MathFont, Point, Primitive, Rect, RenderProvider, RenderScene, ShapedText, Style, EMU_PER_PT};
use designllm_flow as flow;
use roxmltree::Node;

use crate::engine;
use crate::guard;
use crate::model::{self, Rec};
use crate::tree::{self, elements, is_ns, NS_M, NS_W};

/// Word's math font when a document names none (`m:mathPr/m:mathFont`).
pub(crate) const MATH_FONT: &str = "Cambria Math";
/// The face of an equation's line in the layout (see [`equations`]).
const LINE_FONT: &str = "Cambria";
/// The text of an equation's run in the layout: the flow's object placeholder.
pub(crate) const PLACEHOLDER: &str = crate::parse::OBJECT_CHAR;
const HALF_POINT: i64 = EMU_PER_PT / 2;

/// One drawn part of an equation, relative to its origin (left end of its baseline; y grows down).
#[derive(Debug, Clone)]
pub(crate) enum Item {
    Text { x: i64, y: i64, text: String, layout: Box<(Style, ShapedText)> },
    Rule { x: i64, y: i64, width: i64, height: i64 },
}

/// A laid-out equation: its width, the line room it takes above and below its baseline (Word's line rule, [`Equation::line`]), and
/// its parts.
#[derive(Debug, Clone)]
pub(crate) struct Equation {
    pub width: i64,
    /// Room above the baseline: the larger of the math font's line above the baseline (ascender + line gap) and the box's ink with
    /// the font's MathLeading over it.
    pub above: i64,
    /// Room below the baseline: the larger of the font's descender and the box's ink.
    pub below: i64,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, Default)]
struct Bx {
    w: i64,
    a: i64,
    d: i64,
    items: Vec<Item>,
}

impl Bx {
    fn empty() -> Bx {
        Bx::default()
    }

    /// Puts `other` at `dx` right of this box's origin, its baseline `up` above this one's.
    fn place(&mut self, other: Bx, dx: i64, up: i64) {
        for item in other.items {
            self.items.push(moved(item, dx, -up));
        }
        self.a = self.a.max(other.a + up);
        self.d = self.d.max(other.d - up);
        self.w = self.w.max(dx + other.w);
    }

    fn append(&mut self, other: Bx) {
        let x = self.w;
        self.place(other, x, 0);
    }
}

fn moved(item: Item, dx: i64, dy: i64) -> Item {
    match item {
        Item::Text { x, y, text, layout } => Item::Text { x: x + dx, y: y + dy, text, layout },
        Item::Rule { x, y, width, height } => Item::Rule { x: x + dx, y: y + dy, width, height },
    }
}

/// Spacing class of an atom of a row (TeX's, as Word spaces operators).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Ord,
    Bin,
    Rel,
    Punct,
}

/// The style of a part: display style (top level of a display equation) and its size level (0 the equation's size, 1 script,
/// 2 script-script).
#[derive(Debug, Clone, Copy)]
struct St {
    display: bool,
    level: u8,
}

struct Ctx<'a> {
    renderer: &'a dyn RenderProvider,
    font: MathFont,
    base: Style,
    /// A display equation: its fractions keep their size at every depth (Word, measured: only an inline equation's fractions shrink).
    display: bool,
    /// The size of an empty argument's placeholder: the atom's own size (not its runs'), scaled as a script (ScriptPercentScaleDown)
    /// and floored to half points (Word, measured: 8.5 pt for a 12 pt document at equation sizes 11, 12 and 20 pt).
    placeholder_size: i64,
}

impl Ctx<'_> {
    /// The font size of a level: Word floors the scaled size to half points (12 pt: 8.5 and 7 pt; 11 pt: 8 and 6.5 pt).
    fn size(&self, level: u8) -> i64 {
        let percent = match level {
            0 => return self.base.font_size,
            1 => self.font.script_percent_scale_down,
            _ => self.font.script_script_percent_scale_down,
        };
        let size = self.base.font_size * percent / 100;
        (size / HALF_POINT).max(1) * HALF_POINT
    }

    /// A MATH value (font units) at the size of `st`.
    fn u(&self, units: i64, st: St) -> i64 {
        units * self.size(st.level) / self.font.units_per_em.max(1)
    }

    fn style(&self, st: St) -> Style {
        Style { font_size: self.size(st.level), ..self.base.clone() }
    }

    fn shaped(&self, text: &str, st: St) -> Option<Bx> {
        let style = self.style(st);
        let shaped = self.renderer.shape_text(text, &style).ok()?;
        let (a, d) = self.renderer.ink_extent(&shaped, &style).unwrap_or((shaped.ascent, shaped.descent));
        Some(Bx { w: shaped.size.width, a, d, items: vec![Item::Text { x: 0, y: 0, text: text.to_string(), layout: Box::new((style, shaped)) }] })
    }

    fn text(&self, text: &str, st: St) -> Bx {
        self.shaped(text, st).unwrap_or_default()
    }

    /// The room Word keeps for an empty argument (an `m:sub` or `m:sup` with nothing in it): the ink of the placeholder square
    /// U+2B1A at [`Ctx::placeholder_size`], not drawn (docs/office/word-math-model.md §2).
    fn placeholder(&self) -> Bx {
        let style = Style { font_size: self.placeholder_size, ..self.base.clone() };
        let Ok(shaped) = self.renderer.shape_text("\u{2B1A}", &style) else { return Bx::empty() };
        let (a, d) = self.renderer.ink_extent(&shaped, &style).unwrap_or((shaped.ascent, shaped.descent));
        Bx { w: shaped.size.width, a, d, items: Vec::new() }
    }

    /// A glyph made at least `min_height` tall from the font's vertical variants; the glyph itself without variants.
    fn variant(&self, text: &str, st: St, min_height: i64) -> Bx {
        let style = self.style(st);
        let Some(shaped) = self.renderer.math_variant(text, &style, min_height) else { return self.text(text, st) };
        let (a, d) = self.renderer.ink_extent(&shaped, &style).unwrap_or((shaped.ascent, shaped.descent));
        Bx { w: shaped.size.width, a, d, items: vec![Item::Text { x: 0, y: 0, text: text.to_string(), layout: Box::new((style, shaped)) }] }
    }
}

fn m_child<'a, 'i>(node: Node<'a, 'i>, local: &str) -> Option<Node<'a, 'i>> {
    elements(node).into_iter().find(|n| is_ns(*n, NS_M, local))
}

/// `m:val` of the property `local` under the element's `xPr`.
fn prop<'a>(node: Node<'a, '_>, pr: &str, local: &str) -> Option<&'a str> {
    let pr = m_child(node, pr)?;
    let p = m_child(pr, local)?;
    Some(p.attribute((NS_M, "val")).unwrap_or(""))
}

fn on(value: Option<&str>) -> bool {
    matches!(value, Some("1" | "on" | "true" | ""))
}

/// Word's math alphabet for a run: Latin and lowercase Greek letters are italic unless the run is plain (`m:sty` p, `m:nor`); a hyphen
/// is a minus sign.
fn math_text(text: &str, plain: bool) -> String {
    text.chars()
        .map(|c| match c {
            '-' => '\u{2212}',
            'h' if !plain => '\u{210E}',
            'a'..='z' if !plain => char::from_u32(0x1D44E + (c as u32 - 'a' as u32)).unwrap_or(c),
            'A'..='Z' if !plain => char::from_u32(0x1D434 + (c as u32 - 'A' as u32)).unwrap_or(c),
            '\u{3B1}'..='\u{3C9}' if !plain => char::from_u32(0x1D6FC + (c as u32 - 0x3B1)).unwrap_or(c),
            _ => c,
        })
        .collect()
}

fn class_of(c: char) -> Class {
    match c {
        '+' | '\u{2212}' | '±' | '∓' | '×' | '÷' | '·' | '∙' | '∘' | '∗' | '∪' | '∩' | '∧' | '∨' | '⊕' | '⊗' => Class::Bin,
        '=' | '<' | '>' | '≤' | '≥' | '≠' | '≈' | '≡' | '∼' | '≃' | '→' | '←' | '↔' | '⇒' | '⇐' | '⇔' | '∈' | '∉' | '⊂' | '⊃' | '⊆'
        | '⊇' | '∝' | '∥' | '⊥' | ':' => Class::Rel,
        ',' | ';' => Class::Punct,
        _ => Class::Ord,
    }
}

/// The atoms of a run: runs of ordinary characters, and each operator alone with its class.
fn run_atoms(ctx: &Ctx<'_>, node: Node<'_, '_>, st: St, out: &mut Vec<(Class, Bx)>) {
    let plain = m_child(node, "rPr").is_some_and(|rpr| {
        m_child(rpr, "nor").is_some() || m_child(rpr, "sty").and_then(|s| s.attribute((NS_M, "val"))) == Some("p")
    });
    let text: String = node.descendants().filter(|n| is_ns(*n, NS_M, "t") || tree::is_w(*n, "t")).filter_map(|n| n.text()).collect();
    let text = math_text(&text, plain);
    let mut ordinary = String::new();
    for c in text.chars() {
        let class = class_of(c);
        if class == Class::Ord {
            ordinary.push(c);
            continue;
        }
        if !ordinary.is_empty() {
            out.push((Class::Ord, ctx.text(&std::mem::take(&mut ordinary), st)));
        }
        out.push((class, ctx.text(&c.to_string(), st)));
    }
    if !ordinary.is_empty() {
        out.push((Class::Ord, ctx.text(&ordinary, st)));
    }
}

/// The space between two atoms of a row (thick around relations, medium around binary operators, thin after punctuation), none in
/// scripts.
fn space(ctx: &Ctx<'_>, before: Option<Class>, after: Class, st: St) -> i64 {
    if st.level > 0 {
        return 0;
    }
    let em = ctx.size(st.level);
    let mu = |n: i64| em * n / 18;
    let Some(before) = before else { return 0 };
    match (before, after) {
        (Class::Rel, Class::Rel) => 0,
        (Class::Rel, _) | (_, Class::Rel) => mu(5),
        (Class::Bin, _) | (_, Class::Bin) => mu(4),
        (Class::Punct, _) => mu(3),
        _ => 0,
    }
}

/// A row: the argument elements of `node` (an `m:e`, `m:num`, … or an `m:oMath`) side by side.
fn row(ctx: &Ctx<'_>, node: Node<'_, '_>, st: St) -> Bx {
    let mut atoms: Vec<(Class, Bx)> = Vec::new();
    collect(ctx, node, st, &mut atoms);
    let mut out = Bx::empty();
    let mut previous: Option<Class> = None;
    for (index, (class, bx)) in atoms.into_iter().enumerate() {
        // A binary operator first in its row is a sign.
        let class = if class == Class::Bin && index == 0 { Class::Ord } else { class };
        out.w += space(ctx, previous, class, st);
        out.append(bx);
        previous = Some(class);
    }
    out
}

fn collect(ctx: &Ctx<'_>, node: Node<'_, '_>, st: St, out: &mut Vec<(Class, Bx)>) {
    for child in elements(node) {
        let name = child.tag_name().name();
        if name.ends_with("Pr") {
            continue;
        }
        if is_ns(child, NS_M, "r") || tree::is_w(child, "r") {
            run_atoms(ctx, child, st, out);
        } else if child.tag_name().namespace() == Some(NS_M) {
            match element(ctx, child, st) {
                Some(bx) => out.push((Class::Ord, bx)),
                None => collect(ctx, child, st, out),
            }
        } else {
            // A hyperlink, a tracked change or a content control inside the equation: its runs.
            collect(ctx, child, st, out);
        }
    }
}

fn arg(ctx: &Ctx<'_>, node: Node<'_, '_>, local: &str, st: St) -> Option<Bx> {
    m_child(node, local).map(|n| row(ctx, n, st)).filter(|b| !b.items.is_empty())
}

fn script(st: St) -> St {
    St { display: false, level: 2.max(st.level) }
}

/// The box of one OMML structure; None for an element laid out as a row of its arguments.
fn element(ctx: &Ctx<'_>, node: Node<'_, '_>, st: St) -> Option<Bx> {
    let f = &ctx.font;
    Some(match node.tag_name().name() {
        "f" => fraction(ctx, node, st),
        "sSup" | "sSub" | "sSubSup" | "sPre" => {
            let base = arg(ctx, node, "e", st).unwrap_or_default();
            let sub = arg(ctx, node, "sub", script(st));
            let sup = arg(ctx, node, "sup", script(st));
            scripts(ctx, base, sub, sup, st, None, node.tag_name().name() == "sPre")
        }
        "nary" => nary(ctx, node, st),
        "rad" => radical(ctx, node, st),
        "d" => delimiters(ctx, node, st),
        "m" => {
            let rows: Vec<Vec<Bx>> = elements(node)
                .into_iter()
                .filter(|r| is_ns(*r, NS_M, "mr"))
                .map(|r| elements(r).into_iter().filter(|e| is_ns(*e, NS_M, "e")).map(|e| row(ctx, e, St { display: false, ..st })).collect())
                .collect();
            grid(ctx, rows, st)
        }
        "eqArr" => {
            let rows = elements(node).into_iter().filter(|e| is_ns(*e, NS_M, "e")).map(|e| vec![row(ctx, e, St { display: false, ..st })]).collect();
            grid(ctx, rows, st)
        }
        "acc" => {
            let base = arg(ctx, node, "e", st).unwrap_or_default();
            let accent = prop(node, "accPr", "chr").filter(|c| !c.is_empty()).unwrap_or("\u{302}");
            accent_over(ctx, base, accent, st)
        }
        "bar" => {
            let mut base = arg(ctx, node, "e", st).unwrap_or_default();
            let (gap, t, extra) = (ctx.u(f.overbar_vertical_gap, st), ctx.u(f.overbar_rule_thickness, st), ctx.u(f.overbar_extra_ascender, st));
            if prop(node, "barPr", "pos") == Some("top") {
                let top = base.a + gap + t;
                base.items.push(Item::Rule { x: 0, y: -top, width: base.w, height: t });
                base.a = top + extra;
            } else {
                let bottom = base.d + gap + t;
                base.items.push(Item::Rule { x: 0, y: bottom - t, width: base.w, height: t });
                base.d = bottom + extra;
            }
            base
        }
        "limLow" | "limUpp" => {
            let base = arg(ctx, node, "e", st).unwrap_or_default();
            let lim = arg(ctx, node, "lim", script(st));
            if node.tag_name().name() == "limLow" {
                limits(ctx, base, lim, None, st)
            } else {
                limits(ctx, base, None, lim, st)
            }
        }
        "func" => {
            let mut out = arg(ctx, node, "fName", st).unwrap_or_default();
            out.w += ctx.size(st.level) / 6;
            if let Some(e) = arg(ctx, node, "e", st) {
                out.append(e);
            }
            out
        }
        "groupChr" => {
            let base = arg(ctx, node, "e", st).unwrap_or_default();
            let chr = prop(node, "groupChrPr", "chr").filter(|c| !c.is_empty()).unwrap_or("\u{23DF}");
            let glyph = ctx.text(chr, st);
            if prop(node, "groupChrPr", "pos") == Some("top") {
                limits(ctx, base, None, Some(glyph), st)
            } else {
                limits(ctx, base, Some(glyph), None, st)
            }
        }
        _ => return None,
    })
}

fn fraction(ctx: &Ctx<'_>, node: Node<'_, '_>, st: St) -> Bx {
    let f = &ctx.font;
    let kind = prop(node, "fPr", "type").unwrap_or("bar");
    if kind == "lin" || kind == "skw" {
        let mut out = arg(ctx, node, "num", st).unwrap_or_default();
        out.append(ctx.text("\u{2044}", st));
        if let Some(den) = arg(ctx, node, "den", st) {
            out.append(den);
        }
        return out;
    }
    // A fraction's parts are text style; in an inline equation they are one size smaller, in a display equation they keep the size.
    let inner = if ctx.display { St { display: false, level: st.level } } else { St { display: false, level: (st.level + 1).min(2) } };
    let num = arg(ctx, node, "num", inner).unwrap_or_default();
    let den = arg(ctx, node, "den", inner).unwrap_or_default();
    let (axis, t) = (ctx.u(f.axis_height, st), ctx.u(f.fraction_rule_thickness, st));
    let (up, down, gap_num, gap_den) = if st.display {
        (f.fraction_numerator_display_style_shift_up, f.fraction_denominator_display_style_shift_down, f.fraction_num_display_style_gap_min, f.fraction_denom_display_style_gap_min)
    } else {
        (f.fraction_numerator_shift_up, f.fraction_denominator_shift_down, f.fraction_numerator_gap_min, f.fraction_denominator_gap_min)
    };
    let up = ctx.u(up, st).max(axis + t / 2 + ctx.u(gap_num, st) + num.d);
    let down = ctx.u(down, st).max(den.a + ctx.u(gap_den, st) - (axis - t / 2));
    let width = num.w.max(den.w);
    let mut out = Bx { w: width, ..Bx::default() };
    let (nw, dw) = (num.w, den.w);
    out.place(num, (width - nw) / 2, up);
    out.place(den, (width - dw) / 2, -down);
    if kind != "noBar" {
        out.items.push(Item::Rule { x: 0, y: -(axis + t / 2), width, height: t });
    }
    out
}

/// Scripts on `base`. `op` gives the base's ink when it is a large operator: scripts then drop from its top and bottom
/// (SuperscriptBaselineDropMax, SubscriptBaselineDropMin at the operator's size, Word measured); a character base does not move them.
fn scripts(ctx: &Ctx<'_>, base: Bx, sub: Option<Bx>, sup: Option<Bx>, st: St, op: Option<(i64, i64)>, pre: bool) -> Bx {
    let f = &ctx.font;
    let mut up = sup.as_ref().map_or(0, |s| ctx.u(f.superscript_shift_up, st).max(s.d + ctx.u(f.superscript_bottom_min, st)));
    let mut down = sub.as_ref().map_or(0, |s| ctx.u(f.subscript_shift_down, st).max(s.a - ctx.u(f.subscript_top_max, st)));
    if let Some((a, d)) = op {
        up = up.max(a - ctx.u(f.superscript_baseline_drop_max, st));
        down = down.max(d + ctx.u(f.subscript_baseline_drop_min, st));
    }
    // Empty placeholders (no items) do not push each other apart (Word, measured: an inline ∑ with empty limits is no deeper than its
    // text).
    if let (Some(s), Some(b)) = (sup.as_ref().filter(|s| !s.items.is_empty()), sub.as_ref().filter(|b| !b.items.is_empty())) {
        let gap = (up - s.d) - (b.a - down);
        let min = ctx.u(f.sub_superscript_gap_min, st);
        if gap < min {
            down += min - gap;
        }
    }
    let script_w = sub.as_ref().map_or(0, |s| s.w).max(sup.as_ref().map_or(0, |s| s.w));
    let mut out = Bx::empty();
    let (base_x, script_x) = if pre { (script_w, 0) } else { (0, base.w) };
    out.place(base, base_x, 0);
    if let Some(s) = sup {
        out.place(s, script_x, up);
    }
    if let Some(s) = sub {
        out.place(s, script_x, -down);
    }
    out.w += ctx.u(f.space_after_script, st);
    out
}

/// Limits centred above and below `base` (UpperLimitGapMin, UpperLimitBaselineRiseMin, LowerLimitGapMin, LowerLimitBaselineDropMin).
fn limits(ctx: &Ctx<'_>, base: Bx, lower: Option<Bx>, upper: Option<Bx>, st: St) -> Bx {
    let f = &ctx.font;
    let width = base.w.max(lower.as_ref().map_or(0, |b| b.w)).max(upper.as_ref().map_or(0, |b| b.w));
    let mut out = Bx { w: width, ..Bx::default() };
    let (ba, bd, bw) = (base.a, base.d, base.w);
    out.place(base, (width - bw) / 2, 0);
    if let Some(u) = upper {
        let rise = ctx.u(f.upper_limit_baseline_rise_min, st).max(ctx.u(f.upper_limit_gap_min, st) + u.d);
        let uw = u.w;
        out.place(u, (width - uw) / 2, ba + rise);
    }
    if let Some(l) = lower {
        let drop = ctx.u(f.lower_limit_baseline_drop_min, st).max(ctx.u(f.lower_limit_gap_min, st) + l.a);
        let lw = l.w;
        out.place(l, (width - lw) / 2, -(bd + drop));
    }
    out
}

fn is_integral(chr: &str) -> bool {
    matches!(chr, "∫" | "∬" | "∭" | "∮" | "∯" | "∰" | "∱" | "∲" | "∳" | "⨌")
}

fn nary(ctx: &Ctx<'_>, node: Node<'_, '_>, st: St) -> Bx {
    let f = &ctx.font;
    let chr = prop(node, "naryPr", "chr").filter(|c| !c.is_empty()).unwrap_or("∫").to_string();
    let lim_loc = prop(node, "naryPr", "limLoc").map(str::to_string).unwrap_or_else(|| if is_integral(&chr) { "subSup".into() } else { "undOvr".into() });
    let ss = script(st);
    // An empty limit that is not hidden keeps a placeholder's room (Word, measured: ∑ with empty limits is 3 pt taller in display
    // and 1.6 pt in inline math than with `i=1` and `n`).
    let limit = |local: &str, hide: &str| {
        if on(prop(node, "naryPr", hide)) {
            return None;
        }
        arg(ctx, node, local, ss).or_else(|| m_child(node, local).map(|_| ctx.placeholder()))
    };
    let (sub, sup) = (limit("sub", "subHide"), limit("sup", "supHide"));
    // The operator centred on the math axis; in display style two variant sizes up from its glyph (Word, measured: ∑ and ∫ of
    // Cambria Math, although the first size up of ∫ already reaches DisplayOperatorMinHeight).
    let mut op = ctx.text(&chr, st);
    if st.display {
        for _ in 0..2 {
            op = ctx.variant(&chr, st, (op.a + op.d) * 105 / 100);
        }
    }
    let shift = ctx.u(f.axis_height, st) - (op.a - op.d) / 2;
    op.items = op.items.into_iter().map(|i| moved(i, 0, -shift)).collect();
    op.a += shift;
    op.d -= shift;
    let ink = (op.a, op.d);
    let mut out = if lim_loc == "undOvr" && st.display {
        limits(ctx, op, sub, sup, st)
    } else if lim_loc == "undOvr" {
        scripts(ctx, op, sub, sup, st, None, false)
    } else {
        scripts(ctx, op, sub, sup, st, Some(ink), false)
    };
    out.w += ctx.size(st.level) / 6;
    if let Some(e) = arg(ctx, node, "e", st) {
        out.append(e);
    }
    out
}

fn radical(ctx: &Ctx<'_>, node: Node<'_, '_>, st: St) -> Bx {
    let f = &ctx.font;
    let body = arg(ctx, node, "e", St { display: false, ..st }).unwrap_or_default();
    let degree = if on(prop(node, "radPr", "degHide")) { None } else { arg(ctx, node, "deg", script(st)) };
    let t = ctx.u(f.radical_rule_thickness, st);
    // Word keeps the display gap in text style too (measured).
    let mut clearance = ctx.u(f.radical_display_style_vertical_gap, st);
    let sign = ctx.variant("√", st, body.a + body.d + clearance + t);
    let total = sign.a + sign.d;
    if total - t > body.a + body.d + clearance {
        clearance += (total - t - (body.a + body.d + clearance)) / 2;
    }
    let bar_top = body.a + clearance + t;
    let lift = bar_top - sign.a;
    let mut out = Bx::empty();
    let mut x = 0;
    if let Some(deg) = degree {
        let raise = lift - sign.d + total * f.radical_degree_bottom_raise_percent / 100;
        x = ctx.u(f.radical_kern_before_degree, st);
        let dw = deg.w;
        out.place(deg, x, raise);
        x = (x + dw + ctx.u(f.radical_kern_after_degree, st)).max(0);
    }
    let sign_w = sign.w;
    out.place(sign, x, lift);
    let body_x = x + sign_w;
    let body_w = body.w;
    out.place(body, body_x, 0);
    out.items.push(Item::Rule { x: body_x, y: -bar_top, width: body_w, height: t });
    out.a = out.a.max(bar_top + ctx.u(f.radical_extra_ascender, st));
    out
}

fn delimiters(ctx: &Ctx<'_>, node: Node<'_, '_>, st: St) -> Bx {
    let open = prop(node, "dPr", "begChr").unwrap_or("(").to_string();
    let close = prop(node, "dPr", "endChr").unwrap_or(")").to_string();
    let separator = prop(node, "dPr", "sepChr").unwrap_or("│").to_string();
    let mut content = Bx::empty();
    for (index, e) in elements(node).into_iter().filter(|e| is_ns(*e, NS_M, "e")).enumerate() {
        if index > 0 && !separator.is_empty() {
            content.append(ctx.text(&separator, st));
        }
        content.append(row(ctx, e, st));
    }
    // Each delimiter is the first size that covers 0.85 of the content's ink, centred on the content (Word, measured: a matrix or a
    // fraction in parentheses does not reach above or below its content).
    let need = (content.a + content.d) * 85 / 100;
    let centre = (content.a - content.d) / 2;
    let fence = |chr: &str| -> Bx {
        let mut b = ctx.variant(chr, st, need);
        let shift = centre - (b.a - b.d) / 2;
        b.items = b.items.into_iter().map(|i| moved(i, 0, -shift)).collect();
        b.a += shift;
        b.d -= shift;
        b
    };
    let mut out = Bx::empty();
    if !open.is_empty() {
        out.append(fence(&open));
    }
    out.append(content);
    if !close.is_empty() {
        out.append(fence(&close));
    }
    out
}

/// Rows of cells (a matrix, an equation array): columns centred, one em apart; rows at least the math font's line apart, each
/// cell centred on its row; the whole centred on the math axis.
fn grid(ctx: &Ctx<'_>, rows: Vec<Vec<Bx>>, st: St) -> Bx {
    let f = &ctx.font;
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut widths = vec![0i64; columns];
    for r in &rows {
        for (c, cell) in r.iter().enumerate() {
            widths[c] = widths[c].max(cell.w);
        }
    }
    let gap = ctx.size(st.level);
    let pitch = ctx.u(f.ascender + f.descender + f.line_gap, st);
    let heights: Vec<i64> = rows.iter().map(|r| r.iter().map(|c| c.a + c.d).max().unwrap_or(0)).collect();
    // Centre of each row below the first's.
    let mut centres = vec![0i64; rows.len()];
    for k in 1..rows.len() {
        centres[k] = centres[k - 1] + pitch.max((heights[k - 1] + heights[k]) / 2 + ctx.u(f.stack_gap_min, st) / 2);
    }
    let middle = centres.last().copied().unwrap_or(0) / 2;
    let axis = ctx.u(f.axis_height, st);
    let mut out = Bx::empty();
    for (k, r) in rows.into_iter().enumerate() {
        let centre_up = axis + middle - centres[k];
        let mut x = 0;
        for (c, cell) in r.into_iter().enumerate() {
            let up = centre_up - (cell.a - cell.d) / 2;
            let cw = cell.w;
            out.place(cell, x + (widths[c] - cw) / 2, up);
            x += widths[c] + gap;
        }
    }
    out.w = widths.iter().sum::<i64>() + gap * (columns.max(1) as i64 - 1);
    out
}

fn accent_over(ctx: &Ctx<'_>, base: Bx, accent: &str, st: St) -> Bx {
    // The spacing form of a combining accent, sitting AccentBaseHeight lower than the base's top.
    let spacing = match accent {
        "\u{302}" => "\u{2C6}",
        "\u{303}" => "\u{2DC}",
        "\u{304}" | "\u{305}" | "\u{33F}" => "\u{AF}",
        "\u{307}" => "\u{2D9}",
        "\u{308}" => "\u{A8}",
        "\u{301}" => "\u{B4}",
        "\u{300}" => "`",
        "\u{306}" => "\u{2D8}",
        "\u{30C}" => "\u{2C7}",
        "\u{20D7}" | "\u{20D1}" => "\u{2192}",
        other => other,
    };
    let mark = ctx.text(spacing, st);
    let raise = base.a - base.a.min(ctx.u(ctx.font.accent_base_height, st));
    let width = base.w.max(mark.w);
    let mut out = Bx { w: width, ..Bx::default() };
    let (bw, mw) = (base.w, mark.w);
    out.place(base, (width - bw) / 2, 0);
    out.place(mark, (width - mw) / 2, raise);
    out
}

/// The size of the equation's runs: the first `w:sz` of its math runs, else the atom's own size.
fn math_size(node: Node<'_, '_>, fallback: i64) -> i64 {
    node.descendants()
        .filter(|n| tree::is_w(*n, "sz"))
        .find_map(|n| n.attribute((NS_W, "val")).and_then(|v| v.parse::<i64>().ok()))
        .map_or(fallback, |half| half * HALF_POINT)
}

/// The math font at the equation's size, with the run's colour.
fn math_style(node: Node<'_, '_>, run_style: &Style) -> Style {
    let size = math_size(node, run_style.font_size);
    Style { font_family: MATH_FONT.to_string(), east_asia_family: None, font_size: size, bold: false, italic: false, font_weight: None, baseline: None, position: 0, letter_spacing: None, underline: None, strikethrough: None, ..run_style.clone() }
}

/// Lays out the equation `node` (an `m:oMath` or `m:oMathPara`), as display math or inline. `run_style` is the atom's style (colour,
/// fallback size). None when the math font has no MATH table.
pub(crate) fn layout(node: Node<'_, '_>, display: bool, run_style: &Style, renderer: &dyn RenderProvider) -> Option<Equation> {
    let base = math_style(node, run_style);
    let font = renderer.math_font(&base)?;
    let placeholder_size = ((run_style.font_size * font.script_percent_scale_down / 100) / HALF_POINT).max(1) * HALF_POINT;
    let ctx = Ctx { renderer, font, base, display, placeholder_size };
    let st = St { display, level: 0 };
    let maths: Vec<Node<'_, '_>> = if is_ns(node, NS_M, "oMathPara") { node.children().filter(|n| is_ns(*n, NS_M, "oMath")).collect() } else { vec![node] };
    let lines: Vec<Bx> = maths.into_iter().map(|m| row(&ctx, m, st)).collect();
    // The lines of a display paragraph one under another, each a math font line apart at least.
    let mut bx = Bx::empty();
    let mut y = 0i64;
    for (k, line) in lines.into_iter().enumerate() {
        if k > 0 {
            y += (bx.d + line.a).max(ctx.u(ctx.font.ascender + ctx.font.descender + ctx.font.line_gap, st));
        }
        bx.place(line, 0, -y);
    }
    let f = &ctx.font;
    let above = ctx.u(f.ascender + f.line_gap, st).max(bx.a + ctx.u(f.math_leading, st));
    let below = ctx.u(f.descender, st).max(bx.d);
    Some(Equation { width: bx.w.max(1), above, below, items: bx.items })
}

/// An equation atom of a paragraph.
pub(crate) struct Atom {
    pub run_id: Id,
    pub paragraph_id: Id,
    /// Display math: an `m:oMathPara`, or an `m:oMath` that is all its paragraph shows (Word lays both out alike, measured).
    pub display: bool,
    /// The style of the run's line in the layout: the math font at the equation's size (Word's line of an equation is the math
    /// font's, not the paragraph's).
    pub line_style: Style,
    pub equation: Equation,
}

/// The equations of the document's paragraphs.
pub(crate) fn equations(artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<Vec<Atom>> {
    let Some(native) = artifact.native.as_ref() else { return Ok(Vec::new()) };
    let document = engine::document_of(artifact)?;
    let records = model::records_from_mappings(&native.mappings)?;
    let original = engine::load_original(context.assets, &native.asset)?;
    let package = guard::open_input_package(&original.bytes)?;
    let tree = tree::Tree::parse(package.part(&original.doc_part)?)?;
    let mut out = Vec::new();
    flow::tree::for_each_paragraph(document, |p| {
        let kids = crate::model::element_path(records.get(&p.id)).and_then(|path| tree::node_at(tree.root(), path)).map(elements).unwrap_or_default();
        let shown = p.runs.iter().filter(|r| !r.text.trim().is_empty()).count();
        for run in p.runs.iter().filter(|r| r.protected) {
            let Some(Rec::Run { atom: true, .. }) = records.get(&run.id) else { continue };
            let Some(child) = crate::model::run_child(tree.root(), &kids, &records, &run.id) else { continue };
            if !(is_ns(child, NS_M, "oMath") || is_ns(child, NS_M, "oMathPara")) {
                continue;
            }
            let display = is_ns(child, NS_M, "oMathPara") || shown == 1;
            let Some(equation) = layout(child, display, &run.style, context.renderer) else { continue };
            // A display equation's line is the math font's (hhea, measured): Cambria's Windows line is the same 2401 units of 2048
            // (1946 above, 455 below), and the layout's Word line rule reads Windows metrics, which Cambria Math has far larger. An
            // inline equation keeps its run's line, which its paragraph's text shares.
            let line_style = if display { Style { font_family: LINE_FONT.to_string(), ..math_style(child, &run.style) } } else { run.style.clone() };
            out.push(Atom { run_id: run.id.clone(), paragraph_id: p.id.clone(), display, line_style, equation });
        }
    });
    Ok(out)
}

/// The asset standing for an equation's box in the flow. It is never stored or read.
pub(crate) fn asset(run_id: &str) -> designllm_contracts::AssetRef {
    designllm_contracts::AssetRef { sha256: designllm_contracts::sha256(run_id.as_bytes()), mime: "application/mathml+xml".to_string(), bytes: 0 }
}

/// Replaces the reserved box of each equation with its glyphs and rules.
pub(crate) fn draw(scene: &mut RenderScene, artifact: &Artifact, context: &EngineContext<'_>) -> DltResult<()> {
    let equations: BTreeMap<Id, Equation> = equations(artifact, context)?.into_iter().map(|atom| (atom.run_id, atom.equation)).collect();
    if equations.is_empty() {
        return Ok(());
    }
    for page in scene.pages.iter_mut() {
        let mut k = 0;
        while k < page.primitives.len() {
            let Primitive::Image { node_id, bounds, .. } = &page.primitives[k] else {
                k += 1;
                continue;
            };
            let Some(equation) = equations.get(node_id) else {
                k += 1;
                continue;
            };
            let (node_id, origin) = (node_id.clone(), Point { x: bounds.x, y: bounds.y + equation.above });
            let drawn = primitives(equation, &node_id, origin);
            let count = drawn.len();
            page.primitives.splice(k..k + 1, drawn);
            k += count;
        }
    }
    Ok(())
}

fn primitives(equation: &Equation, node_id: &str, origin: Point) -> Vec<Primitive> {
    equation
        .items
        .iter()
        .map(|item| match item {
            Item::Text { x, y, text, layout } => {
                let (style, shaped) = layout.as_ref();
                let at = Point { x: origin.x + x, y: origin.y + y };
                let bounds = Rect { x: at.x, y: at.y - shaped.ascent, width: shaped.size.width.max(1), height: (shaped.ascent + shaped.descent).max(1) };
                Primitive::Text { node_id: node_id.to_string(), bounds, origin: at, text: text.clone(), style: style.clone(), shaped: shaped.clone() }
            }
            Item::Rule { x, y, width, height } => {
                let color = equation_color(equation);
                let style = Style { fill: color, stroke: "none".into(), stroke_width: 0, ..Default::default() };
                Primitive::Shape { node_id: node_id.to_string(), bounds: Rect { x: origin.x + x, y: origin.y + y, width: (*width).max(1), height: (*height).max(1) }, shape: "rect".into(), style }
            }
        })
        .collect()
}

fn equation_color(equation: &Equation) -> String {
    equation
        .items
        .iter()
        .find_map(|i| match i {
            Item::Text { layout, .. } => Some(layout.0.color.clone()),
            Item::Rule { .. } => None,
        })
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| "#000000".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::word_axes::{Assets, Product};

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math""#;

    fn r(t: &str) -> String {
        format!(r#"<m:r><w:rPr><w:rFonts w:ascii="Cambria Math" w:hAnsi="Cambria Math"/><w:sz w:val="24"/></w:rPr><m:t>{t}</m:t></m:r>"#)
    }

    fn frac(n: &str, d: &str) -> String {
        format!("<m:f><m:num>{n}</m:num><m:den>{d}</m:den></m:f>")
    }

    /// The cases of tests/word-oracle/omml_cases.py (`x=` and the structure) with Word 16's measured line (pt; disp12 / inl12). The
    /// display integral (+0.56 pt), the radical without a degree (-0.8 pt) and parentheses around one letter (-0.7 pt) are the known
    /// gaps of docs/office/word-math-model.md and are not here.
    fn cases() -> Vec<(&'static str, bool, String, f64)> {
        let mat = format!(
            "<m:d><m:e><m:m><m:mr><m:e>{}</m:e><m:e>{}</m:e></m:mr><m:mr><m:e>{}</m:e><m:e>{}</m:e></m:mr></m:m></m:e></m:d>",
            r("a"), r("b"), r("c"), r("d")
        );
        vec![
            ("plain", true, r("y+1"), 14.06),
            ("frac", true, frac(&r("a+b"), &r("2")), 27.27),
            ("frac_xy", true, frac(&r("y"), &r("x")), 24.60),
            ("frac2", true, frac(&frac(&r("a"), &r("b")), &r("c")), 34.20),
            ("sum", true, format!(r#"<m:nary><m:naryPr><m:chr m:val="∑"/></m:naryPr><m:sub>{}</m:sub><m:sup>{}</m:sup><m:e>{}</m:e></m:nary>"#, r("i=1"), r("n"), r("a")), 38.64),
            ("mat2", true, mat.clone(), 24.24),
            ("paren_frac", true, format!("<m:d><m:e>{}</m:e></m:d>", frac(&r("a"), &r("b"))), 24.60),
            ("rad_deg", true, format!("<m:rad><m:deg>{}</m:deg><m:e>{}</m:e></m:rad>", r("3"), r("v")), 15.36),
            ("lim", true, format!(r#"<m:func><m:fName><m:limLow><m:e>{}</m:e><m:lim>{}</m:lim></m:limLow></m:fName><m:e>{}</m:e></m:func>"#, r("lim"), r("n→∞"), r("a")), 18.84),
            ("sup", true, format!("<m:sSup><m:e>{}</m:e><m:sup>{}</m:sup></m:sSup>", r("y"), r("2")), 14.04),
            ("inline_frac", false, frac(&r("a+b"), &r("2")), 20.55),
            ("inline_mat2", false, mat, 24.24),
            ("inline_sum", false, format!(r#"<m:nary><m:naryPr><m:chr m:val="∑"/></m:naryPr><m:sub>{}</m:sub><m:sup>{}</m:sup><m:e>{}</m:e></m:nary>"#, r("i=1"), r("n"), r("a")), 14.04),
            ("sum_nolim", true, sum_empty(), 41.55),
            ("inline_sum_nolim", false, sum_empty(), 15.60),
        ]
    }

    /// ∑ with empty (not hidden) limits.
    fn sum_empty() -> String {
        format!(r#"<m:nary><m:naryPr><m:chr m:val="∑"/></m:naryPr><m:sub></m:sub><m:sup></m:sup><m:e>{}</m:e></m:nary>"#, r("a"))
    }

    fn matrix(rows: &[&[&str]]) -> String {
        let rows: String = rows.iter().map(|row| format!("<m:mr>{}</m:mr>", row.iter().map(|c| format!("<m:e>{}</m:e>", r(c))).collect::<String>())).collect();
        format!("<m:m>{rows}</m:m>")
    }

    /// Inline cases of tests/word-oracle/omml_cases.py (inl12) with Word 16's measured line and the distance from the `MM` baseline
    /// down to the baseline of the paragraph's text `aa` (pt). Parentheses around an inline fraction (line +2.5 pt, the fences one
    /// size too large) are a known gap of docs/office/word-math-model.md §6 and are not here.
    fn inline_cases() -> Vec<(&'static str, bool, String, f64, f64)> {
        let paren = |x: String| format!("<m:d><m:e>{x}</m:e></m:d>");
        vec![
            ("plain", false, r("y+1"), 14.06, 14.06),
            ("sub", false, format!("<m:sSub><m:e>{}</m:e><m:sub>{}</m:sub></m:sSub>", r("y"), r("0")), 14.16, 14.04),
            ("frac", false, frac(&r("a+b"), &r("2")), 20.55, 17.16),
            ("frac_xy", false, frac(&r("y"), &r("x")), 19.08, 15.60),
            ("frac2", false, frac(&frac(&r("a"), &r("b")), &r("c")), 25.44, 21.96),
            ("int", false, format!("<m:nary><m:naryPr></m:naryPr><m:sub>{}</m:sub><m:sup>{}</m:sup><m:e>{}</m:e></m:nary>", r("0"), r("1"), r("t")), 18.27, 15.87),
            ("rad_frac", false, format!("<m:rad><m:radPr><m:degHide m:val=\"1\"/></m:radPr><m:deg></m:deg><m:e>{}</m:e></m:rad>", frac(&r("a"), &r("b"))), 29.30, 21.98),
            ("mat2", false, paren(matrix(&[&["a", "b"], &["c", "d"]])), 24.24, 19.08),
            ("mat3", false, matrix(&[&["a", "b", "c"], &["d", "e", "f"], &["g", "h", "i"]]), 38.40, 26.16),
            ("lim", false, format!(r#"<m:func><m:fName><m:limLow><m:e>{}</m:e><m:lim>{}</m:lim></m:limLow></m:fName><m:e>{}</m:e></m:func>"#, r("lim"), r("n→∞"), r("a")), 18.84, 14.04),
            ("sum_nolim", false, sum_empty(), 15.60, 15.60),
        ]
    }

    const STYLES: &str = r#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="Times New Roman" w:cs="Times New Roman"/><w:sz w:val="24"/><w:szCs w:val="24"/><w:lang w:val="en-US"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#;

    fn package(body: &str) -> Vec<u8> {
        let mut package = designllm_package::Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
        let sect = r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="708" w:footer="708" w:gutter="0"/></w:sectPr>"#;
        package.set_part("word/document.xml", format!("<w:document {NS}><w:body>{body}{sect}</w:body></w:document>").into_bytes()).unwrap();
        package.set_part("word/styles.xml", STYLES.as_bytes().to_vec()).unwrap();
        package.encode().unwrap()
    }

    fn equation_paragraph(omml: &str, display: bool) -> String {
        let math = format!("<m:oMath>{}{omml}</m:oMath>", r("x="));
        if display {
            format!("<w:p><m:oMathPara>{math}</m:oMathPara></w:p>")
        } else {
            format!(r#"<w:p><w:r><w:t xml:space="preserve">aa </w:t></w:r>{math}<w:r><w:t xml:space="preserve"> bb</w:t></w:r></w:p>"#)
        }
    }

    fn math_available(product: &Product) -> bool {
        let style = Style { font_family: MATH_FONT.into(), font_size: 12 * EMU_PER_PT, ..Default::default() };
        designllm_contracts::RenderProvider::math_font(&product.renderer, &style).is_some()
    }

    /// The baselines of the text lines `MM` and `NN` around each equation paragraph: the equation's line is their distance less the
    /// two Times New Roman 12 pt halves (13.8 pt), as tests/word-oracle/omml_cases.py measures Word.
    fn lines(product: &Product, cases: &[(&'static str, bool, String, f64)]) -> Vec<f64> {
        measure(product, cases.iter().map(|(_, display, omml, _)| (*display, omml.as_str()))).into_iter().map(|(line, _)| line).collect()
    }

    /// Each case's line (as [`lines`]) and, for an inline case, the distance from the `MM` baseline down to the baseline of its text
    /// `aa` (pt).
    fn measure<'a>(product: &Product, cases: impl Iterator<Item = (bool, &'a str)>) -> Vec<(f64, Option<f64>)> {
        let body: String = cases.map(|(display, omml)| format!("<w:p><w:r><w:t>MM</w:t></w:r></w:p>{}<w:p><w:r><w:t>NN</w:t></w:r></w:p>", equation_paragraph(omml, display))).collect();
        let assets = Assets::default();
        let artifact = product.open(&package(&body), &assets).unwrap();
        let scene = product.layout(&artifact, &assets).unwrap();
        let pt = |emu: i64| emu as f64 / EMU_PER_PT as f64;
        let mut out = Vec::new();
        let mut mm: Option<(usize, i64)> = None;
        let mut text: Option<i64> = None;
        for (index, page) in scene.pages.iter().enumerate() {
            for p in &page.primitives {
                let Primitive::Text { text: t, origin, .. } = p else { continue };
                match t.trim() {
                    "MM" => mm = Some((index, origin.y)),
                    "aa" => text = Some(origin.y),
                    "NN" => {
                        let (page_of, top) = mm.take().expect("MM before NN");
                        assert_eq!(page_of, index, "a case is on one page");
                        out.push((pt(origin.y - top) - 13.8, text.take().map(|y| pt(y - top))));
                    }
                    _ => {}
                }
            }
        }
        out
    }

    #[test]
    fn equation_lines_take_words_box_heights() {
        // docs/office/word-math-model.md: Word 16's equation lines (Cambria Math 12 pt, measured by tests/word-oracle/omml_cases.py),
        // 0.5 pt tolerance.
        let product = Product::new();
        if !math_available(&product) {
            eprintln!("Cambria Math is not installed: skipped");
            return;
        }
        let cases = cases();
        let mut misses = Vec::new();
        for (case, line) in cases.chunks(8).flat_map(|chunk| chunk.iter().zip(lines(&product, chunk))) {
            eprintln!("{:12} product {line:6.2} Word {:6.2}", case.0, case.3);
            if (line - case.3).abs() > 0.5 {
                misses.push(format!("{} {line:.2} (Word {:.2})", case.0, case.3));
            }
        }
        assert!(misses.is_empty(), "equation lines off Word's by more than 0.5 pt: {misses:?}");
    }

    #[test]
    fn inline_equations_keep_words_text_baseline() {
        // docs/office/word-math-model.md §6: an inline equation deeper than the text's descent lowers its line's bottom, not the
        // text's baseline. Word 16's line and text baseline (tests/word-oracle/omml_cases.py inl12), 0.5 pt tolerance.
        let product = Product::new();
        if !math_available(&product) {
            eprintln!("Cambria Math is not installed: skipped");
            return;
        }
        let cases = inline_cases();
        let mut misses = Vec::new();
        for chunk in cases.chunks(8) {
            let measured = measure(&product, chunk.iter().map(|(_, display, omml, _, _)| (*display, omml.as_str())));
            for ((case, _, _, word_line, word_text), (line, text)) in chunk.iter().zip(measured) {
                let text = text.expect("the text of an inline case");
                eprintln!("{case:12} line {line:6.2} (Word {word_line:6.2})  text {text:6.2} (Word {word_text:6.2})");
                if (line - word_line).abs() > 0.5 || (text - word_text).abs() > 0.5 {
                    misses.push(format!("{case} line {line:.2} text {text:.2} (Word {word_line:.2}, {word_text:.2})"));
                }
            }
        }
        assert!(misses.is_empty(), "inline equation lines off Word's by more than 0.5 pt: {misses:?}");
    }

    #[test]
    fn an_equation_is_drawn_in_glyphs_and_rules_and_saved_unchanged() {
        let product = Product::new();
        if !math_available(&product) {
            eprintln!("Cambria Math is not installed: skipped");
            return;
        }
        let omml = frac(&r("a+b"), &r("2"));
        let body = equation_paragraph(&omml, true);
        let assets = Assets::default();
        let artifact = product.open(&package(&body), &assets).unwrap();
        let scene = product.layout(&artifact, &assets).unwrap();
        let page = &scene.pages[0];
        assert!(!page.primitives.iter().any(|p| matches!(p, Primitive::Image { .. })), "no reserved box is left");
        let texts: Vec<&str> = page.primitives.iter().filter_map(|p| if let Primitive::Text { text, .. } = p { Some(text.as_str()) } else { None }).collect();
        assert!(texts.contains(&"\u{1D44E}") && texts.contains(&"2"), "the numerator and denominator are drawn: {texts:?}");
        let rule = page.primitives.iter().find_map(|p| if let Primitive::Shape { bounds, .. } = p { Some(*bounds) } else { None }).expect("the fraction bar");
        // A display equation is centred: the bar's centre is the text area's (72 pt margins of A4).
        let centre = (rule.x + rule.width / 2) as f64 / EMU_PER_PT as f64;
        assert!(centre > 280.0, "the equation is centred, not at the left margin: {centre}");
        let saved = product.save(&artifact, &assets).unwrap();
        let package = designllm_package::Package::open(&saved).unwrap();
        let xml = String::from_utf8(package.part("word/document.xml").unwrap().to_vec()).unwrap();
        assert!(xml.contains(&format!("<m:oMathPara><m:oMath>{}{omml}</m:oMath></m:oMathPara>", r("x="))), "the equation is saved with its own bytes");
    }
}
