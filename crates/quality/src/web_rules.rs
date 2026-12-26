//! Static design-quality checks of WebCode projects (HTML, CSS and the presence of a reduced-motion query in scripts). Nothing is
//! run or laid out, so each rule reads one clear pattern in the source and stays silent when the source does not settle it:
//! a colour behind an unknown variable, a size set by an unknown class. Each rule reports once per file, with a count.
//!
//! The layout and motion rules skip minified files (`*.min.css`), which the author does not edit.

use super::*;
use designllm_contracts::WebDocument;

/// A coloured edge stripe is this wide (CSS px).
const STRIPE_PX: std::ops::RangeInclusive<f64> = 2.0..=8.0;
/// Badges that say "normal" on one page, from this count.
const NORMAL_BADGES: usize = 6;
/// Rows with a bare View link on one page, from this count.
const VIEW_ROWS: usize = 3;
/// A control's transition is slow above this (ms).
const SLOW_UI_MS: f64 = 600.0;
/// Images checked per file, and ancestors read above one element.
const MAX_IMAGES: usize = 500;
const MAX_ANCESTORS: usize = 128;

/// Elements without an end tag.
const VOID_ELEMENTS: &[&str] =
    &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];
/// Class words that name a small status label.
const BADGE_WORDS: &[&str] = &["badge", "pill", "chip", "tag", "status", "lozenge"];
/// States that need no attention: a badge for them tells the reader nothing.
const NORMAL_STATES: &[&str] = &[
    "active", "on time", "delivered", "completed", "complete", "done", "success", "successful", "paid", "live", "online", "healthy", "ok",
    "normal", "enabled", "available", "in stock", "open", "operational", "approved", "verified", "up to date", "synced", "running", "활성",
    "정상", "완료", "배송 완료", "결제 완료", "사용 중", "온라인", "승인", "승인됨", "판매 중",
];
/// Link texts that only repeat what a click on the row would do.
const VIEW_LABELS: &[&str] = &[
    "view", "details", "view details", "see details", "view more", "보기", "상세", "상세보기", "상세 보기", "자세히", "자세히 보기",
];
/// Selector words of elements where a stripe marks a quotation, a place or a state, not a decorated card.
const STRIPE_ALLOWED: &[&str] = &[
    "blockquote", "quote", "nav", "navbar", "tab", "tabs", "menu", "toc", "tree", "timeline", "active", "current", "selected", "checked", "focus",
    "hover", "aria", "code", "pre", "diff", "thread", "spinner", "loader", "input", "textarea",
];
/// Properties whose animation lays the page out again (prefixes cover `margin-left`, `padding-top`, ...).
const LAYOUT_PROPS: &[&str] = &["width", "height", "max-width", "max-height", "min-width", "min-height", "top", "left", "right", "bottom", "margin", "padding"];
const MOVING_PROPS: &[&str] = &["transform", "translate", "scale", "rotate"];
const CONTROL_ELEMENTS: &[&str] = &["button", "a", "input", "select", "textarea", "summary"];
const CONTROL_WORDS: &[&str] = &["btn", "button", "menu", "dropdown", "tooltip"];

fn strip_delimited(input: &str, open: &str, close: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;
    while let Some(rel) = input[pos..].find(open) {
        let start = pos + rel;
        out.push_str(&input[pos..start]);
        let body = start + open.len();
        if let Some(end_rel) = input[body..].find(close) {
            pos = body + end_rel + close.len();
        } else {
            pos = input.len();
            break;
        }
    }
    out.push_str(&input[pos..]);
    out
}

fn strip_html_block(html: &str, tag: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(html.len());
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find(&open) {
        let start = pos + rel;
        out.push_str(&html[pos..start]);
        if let Some(end_rel) = lower[start..].find(&close) {
            pos = start + end_rel + close.len();
        } else {
            pos = html.len();
            break;
        }
    }
    out.push_str(&html[pos..]);
    out
}

fn decode_entities(text: &str) -> String {
    let mut parts = text.split('&');
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let decoded = part.split_once(';').and_then(|(name, rest)| {
            let ch = match name {
                "nbsp" | "ensp" | "emsp" | "thinsp" | "Tab" | "NewLine" | "NonBreakingSpace" | "ThinSpace"
                | "VeryThinSpace" | "hairsp" | "emsp13" | "emsp14" | "numsp" | "puncsp" | "MediumSpace" | "ThickSpace" => ' ',
                "lbrack" | "lsqb" => '[',
                "rbrack" | "rsqb" => ']',
                "lt" | "LT" => '<',
                "gt" | "GT" => '>',
                "amp" | "AMP" => '&',
                "quot" | "QUOT" => '"',
                "apos" => '\'',
                _ => {
                    let digits = name.strip_prefix('#')?;
                    let code = match digits.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => digits.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((ch, rest))
        });
        if let Some((ch, tail)) = decoded {
            out.push(ch);
            out.push_str(tail);
        } else {
            out.push('&');
            out.push_str(part);
        }
    }
    out
}

// Read text between tags, skipping entire inactive subtrees before decoding markup characters.
fn visible_text(html: &str, nodes: &[Element]) -> String {
    let mut text = String::new();
    let mut cursor = 0;
    let mut append = |chunk: &str| {
        let mut parts = chunk.split("</");
        text.push_str(parts.next().unwrap_or_default());
        for part in parts {
            if let Some((_, tail)) = part.split_once('>') {
                text.push(' ');
                text.push_str(tail);
            }
        }
        text.push(' ');
    };
    for node in nodes {
        if node.start < cursor { continue; }
        append(&html[cursor..node.start]);
        cursor = if node.hidden { node.content.end } else { node.content.start };
    }
    append(&html[cursor..]);
    decode_entities(&text)
}

fn markup(content: &str) -> String {
    strip_html_block(&strip_html_block(&strip_delimited(content, "<!--", "-->"), "script"), "style")
}

fn extract_css_blocks(content: &str, is_html: bool) -> Vec<String> {
    let mut blocks = Vec::new();
    if !is_html {
        blocks.push(strip_delimited(content, "/*", "*/"));
        return blocks;
    }
    let clean_html = strip_html_block(&strip_delimited(content, "<!--", "-->"), "script");
    let lower = clean_html.to_ascii_lowercase();
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("<style") {
        let start = pos + rel;
        let Some(gt) = lower[start..].find('>') else { break };
        let body_start = start + gt + 1;
        if let Some(end_rel) = lower[body_start..].find("</style>") {
            blocks.push(strip_delimited(&clean_html[body_start..body_start + end_rel], "/*", "*/"));
            pos = body_start + end_rel + 8;
        } else {
            break;
        }
    }
    for element in elements(&strip_html_block(&clean_html, "style"), &[]) {
        if let Some(value) = element.attr("style").filter(|_| !element.hidden) {
            let body = strip_delimited(value, "/*", "*/");
            blocks.push(format!("{}[style] {{ {body} }}", element.name));
        }
    }
    blocks
}

/// One CSS rule: its selector (a nested rule's joined to its parent's), its own declarations, and the at-rules around it,
/// outermost first, in lower case.
struct CssRule {
    selector: String,
    decls: String,
    at: Vec<String>,
}

impl CssRule {
    fn in_keyframes(&self) -> bool {
        self.at.iter().any(|at| at.contains("keyframes"))
    }
}

/// Brace-depth-aware lightweight CSS rule splitter, so `@media { ... }` wrappers and nested CSS rules
/// (`.card { .child { ... } }`) do not cross-pollute.
fn parse_css_rules(css: &str) -> Vec<CssRule> {
    let mut rules = Vec::new();
    let mut stack: Vec<(String, String)> = Vec::new();
    let mut buf = String::new();
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    for c in css.chars() {
        if let Some(q) = in_quote {
            buf.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                in_quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => {
                in_quote = Some(c);
                buf.push(c);
            }
            '{' => {
                // Declarations before a nested selector, and statements such as `@import` before a rule, end at the last `;`.
                let head = buf.rfind(';').map_or(0, |semi| semi + 1);
                let own = buf[head..].trim().to_owned();
                let parent = stack.iter().rev().map(|(sel, _)| sel).find(|sel| !sel.starts_with('@'));
                let sel = match parent {
                    Some(parent) if own.contains('&') => own.replace('&', parent),
                    Some(parent) if !own.starts_with('@') => format!("{parent} {own}"),
                    _ => own,
                };
                if let Some((_, parent_decls)) = stack.last_mut() {
                    parent_decls.push_str(&buf[..head]);
                }
                buf.clear();
                // Deeper nesting than any stylesheet has: the text is not CSS, and joined selectors would grow without bound.
                if stack.len() >= 32 {
                    return rules;
                }
                stack.push((sel, String::new()));
            }
            '}' => {
                if let Some((selector, mut decls)) = stack.pop() {
                    decls.push_str(&buf);
                    if !selector.starts_with('@') && !decls.trim().is_empty() {
                        let at = stack.iter().filter(|(sel, _)| sel.starts_with('@')).map(|(sel, _)| sel.to_ascii_lowercase()).collect();
                        rules.push(CssRule { selector, decls, at });
                    }
                }
                buf.clear();
            }
            _ => buf.push(c),
        }
    }
    rules
}

/// `text` split at `separator` outside quotes and parentheses.
fn split_top(text: &str, separator: impl Fn(char) -> bool) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut depth, mut quote) = (0, 0usize, None);
    for (at, c) in text.char_indices() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(' | '[') => depth += 1,
            (None, ')' | ']') => depth = depth.saturating_sub(1),
            _ if depth == 0 && separator(c) => {
                parts.push(&text[start..at]);
                start = at + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

/// The declarations of a rule: property in lower case, value without `!important`.
fn declarations(decls: &str) -> Vec<(String, &str)> {
    let mut seen = BTreeSet::new();
    let mut values: Vec<_> = split_top(decls, |c| c == ';')
        .into_iter().rev()
        .filter_map(|decl| decl.split_once(':'))
        .map(|(prop, val)| (prop.trim().to_ascii_lowercase(), val.split('!').next().unwrap_or("").trim()))
        .filter(|(prop, _)| seen.insert(prop.clone()))
        .collect();
    values.reverse();
    values
}

fn hidden_display(style: &str) -> Option<bool> {
    declarations(style).iter().find(|(key, _)| key == "display").map(|(_, value)| value.eq_ignore_ascii_case("none"))
}

fn css_selector_is_root(selector: &str) -> bool {
    selector.split(',').all(|part| {
        let s = part.trim().to_ascii_lowercase();
        s == "html" || s == ":root"
    })
}

fn css_selector_is_disabled(selector: &str) -> bool {
    let lower = selector.to_ascii_lowercase();
    lower.contains(":disabled") || lower.contains("[disabled")
}

fn css_value_is_dynamic_or_composite(val: &str) -> bool {
    let lower = val.to_ascii_lowercase();
    lower.contains("gradient(") || lower.contains("url(") || lower.contains("var(")
}

fn parse_hex_token(val: &str) -> Option<String> {
    if css_value_is_dynamic_or_composite(val) {
        return None;
    }
    // An opaque colour only (any hex form, white or black): a translucent one has no contrast of its own to judge.
    val.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ')' | '!'))
        .find_map(|tok| {
            let t = tok.trim();
            let colour = if t.starts_with('#') {
                designllm_contracts::color::parse_hex(t)
            } else {
                designllm_contracts::color::named(t).filter(|_| t.eq_ignore_ascii_case("white") || t.eq_ignore_ascii_case("black"))
            };
            colour.filter(|c| c.a == 255).map(designllm_contracts::color::Rgba::to_hex)
        })
}

fn parse_css_font_size_px(val: &str) -> Option<f64> {
    let token = val.split_whitespace().next()?.trim_end_matches(';');
    if let Some(n) = token.strip_suffix("px") {
        return n.parse::<f64>().ok();
    }
    if let Some(n) = token.strip_suffix("pt") {
        return n.parse::<f64>().ok().map(|pt| pt * (96.0 / 72.0));
    }
    if let Some(n) = token.strip_suffix("rem") {
        return n.parse::<f64>().ok().map(|rem| rem * 16.0);
    }
    None
}

/// A start tag, with where its content ends and the element around it.
struct Element {
    start: usize,
    hidden: bool,
    name: String,
    attrs: Vec<(String, String)>,
    /// Byte range of the content in the scanned HTML.
    content: std::ops::Range<usize>,
    parent: Option<usize>,
}

impl Element {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }

    fn classes(&self) -> impl Iterator<Item = &str> {
        self.attr("class").unwrap_or("").split_whitespace()
    }

    fn has_class_word(&self, words: &[&str]) -> bool {
        self.classes().any(|class| class.split(['-', '_']).any(|word| words.contains(&word.to_ascii_lowercase().as_str())))
    }
}

/// The name of a start tag, its attributes, and the offset after its `>`.
type StartTag = (String, Vec<(String, String)>, usize);

/// The start tag at `html[at..]` (`<name ...>`): name, attributes and the offset after `>`. None when it never ends.
fn read_start_tag(html: &str, at: usize) -> Option<StartTag> {
    let bytes = html.as_bytes();
    let until = |mut i: usize, stop: &dyn Fn(u8) -> bool| {
        while i < bytes.len() && !stop(bytes[i]) {
            i += 1;
        }
        i
    };
    let space = |b: u8| b.is_ascii_whitespace() || b == b'/';
    let mut i = until(at + 1, &|b| space(b) || b == b'>');
    let name = html[at + 1..i].to_ascii_lowercase();
    let mut attrs = Vec::new();
    loop {
        i = until(i, &|b| !space(b));
        if *bytes.get(i)? == b'>' {
            return Some((name, attrs, i + 1));
        }
        // A stray `=` starts a name, as the browser reads it, so every turn moves on.
        let end = until(i + 1, &|b| space(b) || b == b'=' || b == b'>');
        let key = html.get(i..end)?.to_ascii_lowercase();
        let after = until(end, &|b| !b.is_ascii_whitespace());
        if bytes.get(after) != Some(&b'=') {
            attrs.push((key, String::new()));
            i = end;
            continue;
        }
        let value = until(after + 1, &|b| !b.is_ascii_whitespace());
        let (from, to, next) = match *bytes.get(value)? {
            quote @ (b'"' | b'\'') => {
                let close = until(value + 1, &|b| b == quote);
                (value + 1, close, close + 1)
            }
            _ => {
                let close = until(value, &|b| b.is_ascii_whitespace() || b == b'>');
                (value, close, close)
            }
        };
        attrs.push((key, decode_entities(html.get(from..to)?)));
        i = next;
    }
}

/// The elements of HTML without comments, scripts and styles, in document order. An end tag without its start is skipped, and
/// an element left open ends where the element around it ends.
fn elements(html: &str, display: &[(Compound, bool)]) -> Vec<Element> {
    let mut out: Vec<Element> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    let mut open_names: BTreeMap<String, usize> = BTreeMap::new();
    let mut i = 0;
    while let Some(rel) = html[i..].find('<') {
        let at = i + rel;
        i = at + 1;
        let rest = &html[at + 1..];
        if let Some(rest) = rest.strip_prefix('/') {
            let name = rest.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or("").to_ascii_lowercase();
            if open_names.get(&name).copied().unwrap_or(0) == 0 {
                continue;
            }
            while let Some(index) = open.pop() {
                out[index].content.end = at;
                if let Some(count) = open_names.get_mut(&out[index].name) {
                    *count -= 1;
                }
                if out[index].name == name {
                    break;
                }
            }
        } else if rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
            let Some((name, attrs, end)) = read_start_tag(html, at) else { break };
            i = end;
            let void = VOID_ELEMENTS.contains(&name.as_str());
            if !void {
                *open_names.entry(name.clone()).or_default() += 1;
            }
            let content = end..if void { end } else { html.len() };
            let parent = open.last().copied();
            let mut element = Element { start: at, name, attrs, content, parent, hidden: false };
            element.hidden = parent.is_some_and(|i| out[i].hidden)
                || matches!(element.name.as_str(), "template" | "title" | "head")
                || element.attr("hidden").is_some()
                || element.attr("aria-hidden").is_some_and(|s| s.trim().eq_ignore_ascii_case("true"))
                || element.attr("style").and_then(|s| hidden_display(&strip_delimited(s, "/*", "*/")))
                    .or_else(|| display.iter().rev().find(|(selector, _)| selector.matches(&element)).map(|(_, hidden)| *hidden))
                    .unwrap_or(false);
            out.push(element);
            if !void {
                open.push(out.len() - 1);
            }
        }
    }
    out
}

/// The elements around `index`, nearest first.
fn ancestors(elements: &[Element], index: usize) -> impl Iterator<Item = usize> + '_ {
    std::iter::successors(elements[index].parent, |&parent| elements[parent].parent).take(MAX_ANCESTORS)
}

/// The text a reader sees in an element, in lower case, without the arrows, dots and spaces around it. None for a long text.
fn short_text(html: &str, element: &Element, display: &[(Compound, bool)]) -> Option<String> {
    let content = html.get(element.content.clone())?;
    if content.len() > 400 {
        return None;
    }
    let text = visible_text(content, &elements(content, display)).to_lowercase();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(text.trim_matches(|c: char| !c.is_alphanumeric()).to_owned())
}

/// The last compound of a selector part (`.card > a.link:hover` gives `a.link`): element name, classes and id, without
/// pseudo-classes and attribute tests.
struct Compound {
    element: String,
    classes: Vec<String>,
    id: Option<String>,
}

impl Compound {
    fn of(part: &str) -> Self {
        let last = split_top(part, |c| c.is_whitespace() || matches!(c, '>' | '+' | '~')).into_iter().rfind(|s| !s.is_empty()).unwrap_or("");
        let plain = &last[..last.find([':', '[']).unwrap_or(last.len())];
        let mut compound = Self { element: String::new(), classes: Vec::new(), id: None };
        let mut start = 0;
        for end in plain.char_indices().skip(1).filter(|(_, c)| matches!(c, '.' | '#')).map(|(at, _)| at).chain([plain.len()]) {
            let piece = &plain[start..end];
            match piece.chars().next() {
                Some('.') => compound.classes.push(piece[1..].to_owned()),
                Some('#') => compound.id = Some(piece[1..].to_owned()),
                _ => compound.element = piece.trim_start_matches('*').to_ascii_lowercase(),
            }
            start = end;
        }
        compound
    }

    fn matches(&self, element: &Element) -> bool {
        let named = !self.element.is_empty() || !self.classes.is_empty() || self.id.is_some();
        named
            && (self.element.is_empty() || self.element == element.name)
            && self.classes.iter().all(|class| element.classes().any(|own| own == class))
            && self.id.as_deref().is_none_or(|id| element.attr("id") == Some(id))
    }
}

/// Whether a selector ends at a control: a button, link, field, or a class word such as `btn` or `menu`.
fn is_control(selector: &str) -> bool {
    split_top(selector, |c| c == ',').into_iter().any(|part| {
        let compound = Compound::of(part);
        CONTROL_ELEMENTS.contains(&compound.element.as_str())
            || compound.classes.iter().any(|class| class.split(['-', '_']).any(|word| CONTROL_WORDS.contains(&word.to_ascii_lowercase().as_str())))
    })
}

/// `value` with each `var(--name)` replaced by the project's root value or the fallback it gives. An unknown one stays.
fn resolve_vars(value: &str, vars: &BTreeMap<String, String>) -> String {
    let mut out = value.to_owned();
    for _ in 0..8 {
        // The innermost `var(` holds no other, so its first `)` outside nested functions closes it.
        let Some(start) = out.rfind("var(") else { break };
        let inner = &out[start + 4..];
        let mut depth = 0usize;
        let Some(end) = inner.char_indices().find_map(|(at, c)| {
            match c {
                '(' => depth += 1,
                ')' if depth == 0 => return Some(at),
                ')' => depth -= 1,
                _ => {}
            }
            None
        }) else { break };
        let (name, fallback) = inner[..end].split_once(',').map_or((&inner[..end], None), |(name, fallback)| (name, Some(fallback)));
        let Some(known) = vars.get(name.trim()).map(String::as_str).or(fallback).filter(|text| text.len() < 512) else { break };
        out = format!("{}{}{}", &out[..start], known.trim(), &inner[end + 1..]);
    }
    out
}

/// How coloured a CSS colour is (0..=1), or None for a word that is not a colour, a transparent one, or a colour function that
/// is not read here.
fn css_chroma(token: &str) -> Option<f64> {
    if let Some((r, g, b, a)) = rgba(token) {
        return (a >= 64).then(|| chroma_and_lightness_rgb((f64::from(r), f64::from(g), f64::from(b))).0);
    }
    let lower = token.to_ascii_lowercase();
    let (function, rest) = lower.split_once('(')?;
    let parts: Vec<f64> = rest
        .trim_end_matches(')')
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '/'))
        .filter(|part| !part.is_empty())
        .map(|part| match part.strip_suffix('%') {
            Some(percent) => percent.parse::<f64>().map(|n| n / 100.0),
            None => part.trim_end_matches("deg").parse::<f64>(),
        })
        .collect::<Result<_, _>>()
        .ok()?;
    if parts.len() < 3 || parts.get(3).is_some_and(|alpha| *alpha < 0.25) {
        return None;
    }
    match function {
        "rgb" | "rgba" if !rest.contains('%') || parts.len() > 3 => Some(chroma_and_lightness_rgb((parts[0], parts[1], parts[2])).0),
        "hsl" | "hsla" => Some((1.0 - (2.0 * parts[2] - 1.0).abs()) * parts[1]),
        // OKLCH chroma 0.05 reads about as coloured as an RGB chroma of 0.15.
        "oklch" => Some(parts[1] * 3.0),
        _ => None,
    }
}

/// A border width in CSS px.
fn border_px(token: &str) -> Option<f64> {
    match token {
        "0" => Some(0.0),
        "thin" => Some(1.0),
        "medium" => Some(3.0),
        "thick" => Some(5.0),
        _ => parse_css_font_size_px(token),
    }
}

/// The left border a rule gives, as far as it states it.
#[derive(Default)]
struct LeftBorder {
    width: Option<f64>,
    drawn: bool,
    chroma: Option<f64>,
    /// The rule sets the left side apart from the others.
    own: bool,
}

impl LeftBorder {
    fn shorthand(&mut self, value: &str) {
        let tokens = split_top(value, char::is_whitespace);
        self.width = Some(tokens.iter().find_map(|t| border_px(t)).unwrap_or(3.0));
        self.drawn = tokens.iter().any(|t| matches!(*t, "solid" | "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset"));
        self.chroma = tokens.iter().find_map(|t| css_chroma(t));
    }

    /// Reads the left value of a `border-width`, `border-style` or `border-color` list. True when it differs from the right one.
    fn side(value: &str) -> (&str, bool) {
        let sides: Vec<&str> = split_top(value, char::is_whitespace).into_iter().filter(|s| !s.is_empty()).collect();
        match sides.as_slice() {
            [_, right, _, left] => (*left, left != right),
            [_, left, ..] => (*left, false),
            [all] => (*all, false),
            [] => ("", false),
        }
    }
}

/// Whether a rule draws a coloured stripe along the left edge of a card, row or callout.
fn left_stripe(rule: &CssRule, vars: &BTreeMap<String, String>) -> bool {
    let allowed = |part: &str| part.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).any(|word| STRIPE_ALLOWED.contains(&word));
    if split_top(&rule.selector, |c| c == ',').into_iter().all(allowed) {
        return false;
    }
    let mut left = LeftBorder::default();
    let mut right_px = None;
    for (prop, value) in declarations(&rule.decls) {
        let value = resolve_vars(value, vars).to_ascii_lowercase();
        let value = value.trim();
        match prop.as_str() {
            "border" => {
                left.shorthand(value);
                left.own = false;
                right_px = left.width;
            }
            "border-left" | "border-inline-start" => {
                left.shorthand(value);
                left.own = true;
            }
            "border-width" | "border-style" | "border-color" => {
                let (side, own) = LeftBorder::side(value);
                left.own |= own;
                match prop.as_str() {
                    "border-width" => left.width = border_px(side),
                    "border-style" => left.drawn = !matches!(side, "none" | "hidden"),
                    _ => left.chroma = css_chroma(side),
                }
                if prop == "border-width" && !own {
                    right_px = left.width;
                }
            }
            "border-left-width" | "border-inline-start-width" => (left.width, left.own) = (border_px(value), true),
            "border-left-style" | "border-inline-start-style" => left.drawn = !matches!(value, "none" | "hidden"),
            "border-left-color" | "border-inline-start-color" => (left.chroma, left.own) = (css_chroma(value), true),
            "border-right" | "border-inline-end" | "border-inline" => {
                let mut right = LeftBorder::default();
                right.shorthand(value);
                right_px = right.width.filter(|_| right.drawn);
            }
            // A ring segment (a spinner) and a CSS triangle are drawings made of borders.
            "border-radius" if value.contains("50%") => return false,
            "width" | "height" if border_px(value) == Some(0.0) => return false,
            _ => {}
        }
    }
    let own_colour_on_a_full_border = right_px.is_some() && right_px == left.width;
    left.own
        && left.drawn
        && !own_colour_on_a_full_border
        && left.width.is_some_and(|px| STRIPE_PX.contains(&px))
        && left.chroma.is_some_and(|chroma| chroma >= ACCENT_CHROMA_MIN)
}

/// What the transitions of a rule animate, their longest duration (ms), and whether one starts slowly.
#[derive(Default)]
struct Transitions {
    props: Vec<String>,
    longest_ms: f64,
    ease_in: bool,
}

fn css_ms(token: &str) -> Option<f64> {
    match token.strip_suffix("ms") {
        Some(ms) => ms.parse().ok(),
        None => token.strip_suffix('s')?.parse::<f64>().ok().map(|s| s * 1000.0),
    }
}

fn transitions(rule: &CssRule, vars: &BTreeMap<String, String>) -> Transitions {
    let mut out = Transitions::default();
    let ease_in = |token: &str| {
        token == "ease-in" || token.strip_prefix("cubic-bezier(").is_some_and(|args| args.replace(' ', "").trim_end_matches(')') == "0.42,0,1,1")
    };
    let mut names = vec!["all".to_owned()];
    let mut durations = vec![0.0];
    let mut easings = vec![false];
    for (prop, value) in declarations(&rule.decls) {
        if !prop.starts_with("transition") {
            continue;
        }
        let value = resolve_vars(value, vars).to_ascii_lowercase();
        if matches!(prop.as_str(), "transition" | "transition-property") { names.clear(); }
        if matches!(prop.as_str(), "transition" | "transition-duration") { durations.clear(); }
        if matches!(prop.as_str(), "transition" | "transition-timing-function") { easings.clear(); }
        for item in split_top(&value, |c| c == ',') {
            let tokens: Vec<&str> = split_top(item.trim(), char::is_whitespace).into_iter().filter(|t| !t.is_empty()).collect();
            // In the shorthand the first time is the duration and the second the delay.
            if matches!(prop.as_str(), "transition" | "transition-duration") {
                durations.push(tokens.iter().find_map(|t| css_ms(t)).unwrap_or(0.0));
            }
            if matches!(prop.as_str(), "transition" | "transition-timing-function") {
                easings.push(tokens.iter().any(|t| ease_in(t)));
            }
            if matches!(prop.as_str(), "transition" | "transition-property") {
                let name = tokens.iter().find(|t| {
                    css_ms(t).is_none() && !t.contains('(') && !t.starts_with("ease") && !matches!(**t, "linear" | "step-start" | "step-end")
                });
                names.push(name.copied().unwrap_or("all").to_owned());
            }
        }
    }
    for (index, name) in names.into_iter().enumerate() {
        let duration = durations[index % durations.len()];
        if duration > 0.0 && name != "none" {
            out.longest_ms = out.longest_ms.max(duration);
            out.ease_in |= easings[index % easings.len()];
            out.props.push(name);
        }
    }
    out
}

fn is_layout_prop(prop: &str) -> bool {
    LAYOUT_PROPS.contains(&prop) || prop.starts_with("margin-") || prop.starts_with("padding-")
}

/// How often a rule matched in one file, and what it matched first.
#[derive(Default)]
struct Found {
    count: usize,
    first: String,
}

impl Found {
    fn add(&mut self, what: impl FnOnce() -> String) {
        self.count += 1;
        if self.count == 1 {
            self.first = what();
        }
    }

    /// The diagnostic of `path` when the rule matched at least `min` times. `message` gets the count and the first match.
    fn report(&self, code: &str, path: &str, min: usize, message: impl FnOnce(usize, &str) -> String) -> Option<Diagnostic> {
        (self.count >= min).then(|| warning(code, path, message(self.count, &self.first)).with_param("count", self.count))
    }
}

/// A selector as a message shows it: one line, not too long.
fn shown(selector: &str) -> String {
    let line = selector.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= 60 { line } else { line.chars().take(57).chain("...".chars()).collect() }
}

fn reduced_query(query: &str) -> bool {
    query.split('(').skip(1).any(|part| {
        part.split([':', ')']).next().is_some_and(|s| s.trim().eq_ignore_ascii_case("prefers-reduced-motion"))
    })
}

// Only a literal argument to matchMedia counts. Skip quoted examples and commented-out calls.
fn js_reduced(script: &str) -> bool {
    let lower = script.to_ascii_lowercase();
    let mut rest = lower.as_str();
    while !rest.is_empty() {
        if rest.starts_with("//") {
            rest = rest.split_once(['\r','\n']).map_or("", |(_, tail)| tail);
        } else if rest.starts_with("/*") {
            rest = rest.split_once("*/").map_or("", |(_, tail)| tail);
        } else if rest.starts_with(['\'', '"', '\x60']) {
            let quote = rest.as_bytes()[0];
            let mut end = 1;
            while end < rest.len() && rest.as_bytes()[end] != quote {
                end += if rest.as_bytes()[end] == b'\\' {2} else {1};
            }
            rest = rest.get(end+1..).unwrap_or("");
        } else if rest.starts_with(|c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '$')) {
            let tail = rest.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '$'));
            if &rest[..rest.len()-tail.len()] == "matchmedia" {
                if let Some(args) = tail.trim_start().strip_prefix('(').map(str::trim_start) {
                    if args.starts_with(['\'', '"', '\x60']) && args[1..].split_once(args.as_bytes()[0] as char).is_some_and(|(query, after)| {
                        after.trim_start().starts_with(')') && reduced_query(query)
                    }) { return true; }
                }
            }
            rest = tail;
        } else {
            rest = &rest[rest.chars().next().unwrap().len_utf8()..];
        }
    }
    false
}

fn has_reduced_motion(doc: &WebDocument, sheets: &[Sheet<'_>]) -> bool {
    sheets.iter().flat_map(|s| &s.rules).any(|rule| rule.at.iter().any(|at| at.starts_with("@media") && reduced_query(at)))
        || doc.files.iter().any(|(path, file)| {
            let path = path.to_ascii_lowercase();
            match path.rsplit('.').next().unwrap_or("") {
                "html" | "htm" => {
                    let clean = strip_delimited(&file.content, "<!--", "-->").to_ascii_lowercase();
                    clean.split("<script").skip(1).any(|tag| {
                        tag.split_once('>').and_then(|(_, body)| body.split_once("</script>")).is_some_and(|(js, _)| js_reduced(js))
                    }) || elements(&markup(&clean), &[]).iter().any(|e| !e.hidden && e.classes().any(|c| c.starts_with("motion-reduce:") || c.starts_with("motion-safe:")))
                }
                "js" | "mjs" | "ts" | "jsx" | "tsx" if !path.ends_with(".min.js") => js_reduced(&file.content),
                _ => false,
            }
        })
}

/// The selectors whose rules give an element a box size before its content loads.
fn sizing_compounds(sheets: &[Sheet<'_>]) -> Vec<Compound> {
    let sizes = |rule: &CssRule| {
        declarations(&rule.decls).iter().any(|(prop, value)| match prop.as_str() {
            "aspect-ratio" | "height" | "block-size" => !matches!(*value, "" | "auto" | "initial" | "unset" | "fit-content" | "max-content"),
            "position" => matches!(*value, "absolute" | "fixed"),
            _ => false,
        })
    };
    sheets
        .iter()
        .flat_map(|sheet| &sheet.rules)
        .filter(|rule| !rule.in_keyframes() && !rule.selector.ends_with("[style]") && sizes(rule))
        .flat_map(|rule| split_top(&rule.selector, |c| c == ',').into_iter().map(Compound::of).collect::<Vec<_>>())
        .collect()
}

/// Whether the source gives an element its box size: attributes, inline style, a utility class or a rule of the project.
fn is_sized(element: &Element, sizing: &[Compound]) -> bool {
    let style = element.attr("style").unwrap_or("");
    let inline = declarations(style).iter().any(|(prop, value)| matches!(prop.as_str(), "aspect-ratio" | "height") && *value != "auto");
    let utility = element
        .classes()
        .any(|class| class != "h-auto" && class != "aspect-auto" && ["aspect-", "h-", "size-"].iter().any(|prefix| class.starts_with(prefix)));
    let positive = |key| element.attr(key).is_some_and(|s| s.trim().parse::<u32>().is_ok_and(|n| n > 0));
    (positive("width") && positive("height")) || inline || utility || sizing.iter().any(|compound| compound.matches(element))
}

/// The markup rules of one HTML file.
fn markup_warnings(path: &str, content: &str, sizing: &[Compound], sheets: &[Sheet<'_>]) -> Vec<Diagnostic> {
    let html = markup(content);
    // Only unconditional, simple selectors can hide a whole subtree with certainty.
    let mut display = Vec::new();
    for sheet in sheets {
        if sheet.path != path && (sheet.is_html || !content.contains(sheet.path)) { continue; }
        for rule in &sheet.rules {
            if !rule.at.is_empty() { continue; }
            let Some(hidden) = hidden_display(&rule.decls) else { continue };
            for part in split_top(&rule.selector, |c| c == ',') {
                let selector = part.trim();
                if selector.chars().all(|c| c.is_alphanumeric() || ".#-_".contains(c)) {
                    display.push((Compound::of(selector), hidden));
                }
            }
        }
    }
    display.sort_by_key(|(c, _)| (c.id.is_some(), c.classes.len(), !c.element.is_empty()));
    let elements = elements(&html, &display);
    let mut out: Vec<_> = placeholder_warning(path, &visible_text(&html, &elements)).into_iter().collect();
    let is_dialog = |e: &Element| e.name == "dialog" || e.attr("role").is_some_and(|role| {
        role.split_ascii_whitespace().any(|word| word.eq_ignore_ascii_case("dialog") || word.eq_ignore_ascii_case("alertdialog"))
    });
    let is_modal_box = |e: &Element| e.classes().any(|class| class == "modal");
    let (mut nested, mut unsized_images, mut images) = (Found::default(), Found::default(), 0);
    let mut badges: BTreeSet<usize> = BTreeSet::new();
    let mut view_rows: BTreeSet<usize> = BTreeSet::new();
    for (index, element) in elements.iter().enumerate() {
        if element.hidden { continue; }
        // Two marks of the same kind: a `.modal` wrapper around its own `role="dialog"` box is one dialog.
        if (is_dialog(element) && ancestors(&elements, index).any(|up| is_dialog(&elements[up])))
            || (is_modal_box(element) && ancestors(&elements, index).any(|up| is_modal_box(&elements[up])))
        {
            nested.add(|| element.attr("id").map_or_else(|| format!("<{}>", element.name), |id| format!("<{} id=\"{id}\">", element.name)));
        }
        if element.name == "img" && images < MAX_IMAGES {
            images += 1;
            let inline_data = element.attr("src").is_some_and(|src| src.trim_start().starts_with("data:"));
            if !inline_data && !is_sized(element, sizing) && !ancestors(&elements, index)
                .map(|up| &elements[up]).find(|e| e.name != "picture")
                .is_some_and(|e| matches!(e.name.as_str(), "div" | "span" | "li" | "figure" | "a") && is_sized(e, sizing)) {
                unsized_images.add(|| element.attr("src").unwrap_or("img").chars().take(80).collect());
            }
        }
        if element.has_class_word(BADGE_WORDS) && short_text(&html, element, &display).is_some_and(|text| NORMAL_STATES.contains(&text.as_str())) {
            // A cell and the badge in it are one badge.
            for up in ancestors(&elements, index) {
                badges.remove(&up);
            }
            badges.insert(index);
        }
        if matches!(element.name.as_str(), "a" | "button" | "input" | "select") {
            let Some(row) = ancestors(&elements, index).find(|&up| matches!(elements[up].name.as_str(), "tr" | "li")) else { continue };
            if short_text(&html, element, &display).is_some_and(|text| VIEW_LABELS.contains(&text.as_str())) {
                view_rows.insert(row);
            } else {
                view_rows.remove(&row);
            }
        }
    }
    let count = |set: BTreeSet<usize>| Found { count: set.len(), first: String::new() };
    out.extend([
        nested.report(WEB_NESTED_MODAL, path, 1, |_, first| {
            format!("{path} puts the dialog {first} inside another dialog; show the second step in the same dialog, or close the first one before the next opens")
        }),
        unsized_images.report(WEB_IMG_NO_DIMENSIONS, path, 1, |count, first| {
            format!("{path} has {count} <img> without width and height attributes or a CSS aspect-ratio (first: {first}), so the page shifts when it loads; give each image its size")
        }),
        count(badges).report(WEB_BADGE_SPAM, path, NORMAL_BADGES, |count, _| {
            format!("{path} shows {count} badges for a normal state (Active, On time, Delivered); mark only the exceptions and write the normal state as plain text or leave it out")
        }),
        count(view_rows).report(WEB_ROW_VIEW_LINK, path, VIEW_ROWS, |count, _| {
            format!("{path} ends {count} rows in a bare View or Details link; make the row title the link and stretch it over the whole row")
        }),
    ]
    .into_iter()
    .flatten());
    out
}

/// The parsed CSS of one file: its style blocks and inline styles, or the whole stylesheet.
struct Sheet<'a> {
    path: &'a str,
    is_html: bool,
    rules: Vec<CssRule>,
}

/// The stripe and motion rules of one file.
fn style_warnings(sheet: &Sheet<'_>, vars: &BTreeMap<String, String>, reduced_motion: bool) -> Vec<Diagnostic> {
    let path = sheet.path;
    let (mut stripes, mut moving, mut layout, mut slow) = (Found::default(), Found::default(), Found::default(), Found::default());
    for rule in &sheet.rules {
        let keyframes = rule.at.iter().find(|at| at.contains("keyframes"));
        if let Some(name) = keyframes {
            let props = declarations(&rule.decls);
            if let Some((prop, _)) = props.iter().find(|(prop, _)| is_layout_prop(prop)) {
                layout.add(|| format!("{prop} in {}", shown(name)));
            }
            if props.iter().any(|(prop, _)| is_layout_prop(prop) || MOVING_PROPS.contains(&prop.as_str()) || prop.starts_with("offset") || prop == "background-position") {
                moving.add(|| shown(name));
            }
            continue;
        }
        if hidden_display(&rule.decls) == Some(true) { continue; }
        if left_stripe(rule, vars) {
            stripes.add(|| shown(&rule.selector));
        }
        let transitions = transitions(rule, vars);
        if let Some(prop) = transitions.props.iter().find(|prop| is_layout_prop(prop) || *prop == "all") {
            layout.add(|| format!("{prop} on {}", shown(&rule.selector)));
        }
        if transitions.props.iter().any(|prop| MOVING_PROPS.contains(&prop.as_str())) {
            moving.add(|| shown(&rule.selector));
        }
        if (transitions.longest_ms > SLOW_UI_MS || transitions.ease_in) && is_control(&rule.selector) {
            slow.add(|| {
                let why = if transitions.longest_ms > SLOW_UI_MS { format!("{} ms", transitions.longest_ms.round()) } else { "ease-in".to_owned() };
                format!("{}, {why}", shown(&rule.selector))
            });
        }
    }
    let no_reduced = if reduced_motion { None } else {
        moving.report(MOTION_NO_REDUCED, path, 1, |_, first| {
            format!("{path} moves elements ({first}) and the project has no prefers-reduced-motion query; add @media (prefers-reduced-motion: reduce) that removes the movement and keeps the content")
        })
    };
    [
        stripes.report(WEB_COLORED_LEFT_BORDER, path, 1, |count, first| {
            format!("{path} draws a coloured left border on {count} card, row or callout rule(s) (first: {first}); show emphasis with type size, weight, position or a full tint instead")
        }),
        no_reduced,
        layout.report(MOTION_LAYOUT_PROP, path, 1, |_, first| {
            format!("{path} may animate layout ({first}), causing layout on every frame. Animate transform or opacity instead")
        }),
        slow.report(MOTION_SLOW_UI, path, 1, |_, first| {
            format!("{path} makes a control respond slowly ({first}); keep control transitions between 100 and 250 ms with ease-out")
        }),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Explicit colour values in editable CSS declarations, for matching a design history entry.
/// Body copy, script strings and CSS content strings never establish a palette.
pub fn web_style_colors(path: &str, source: &str) -> BTreeSet<String> {
    let mut colors = BTreeSet::new();
    let path = path.to_ascii_lowercase();
    let html = path.ends_with(".html") || path.ends_with(".htm");
    if html || path.ends_with(".css") {
        for block in extract_css_blocks(source, html) {
            for rule in parse_css_rules(&block) {
                for (key, value) in declarations(&rule.decls) {
                    if key.starts_with("--") || key.ends_with("color") || matches!(key.as_str(), "background" | "fill" | "stroke") {
                        if let Some(color) = parse_hex_token(value) {
                            colors.insert(color);
                        }
                    }
                }
            }
        }
    }
    colors
}

/// Static design-quality diagnostics for a `WebDocument`, each on the file it names:
/// - `TEXT_PLACEHOLDER` (error, as on Canvas and slides): placeholder copy in visible HTML text (comments and scripts left out).
/// - `TEXT_TINY`: CSS `font-size` below 11 px (excludes `html`/`:root` rem-reset rules).
/// - `CONTRAST_LOW`: CSS rule or inline style declaring solid foreground and background colours below WCAG minimums
///   (excludes `gradient()`/`url()`/`var()` and `:disabled` selectors). A warning at any ratio: the cascade is not computed.
/// - markup: `WEB_NESTED_MODAL`, `WEB_IMG_NO_DIMENSIONS`, `WEB_BADGE_SPAM`, `WEB_ROW_VIEW_LINK`.
/// - style and motion: `WEB_COLORED_LEFT_BORDER`, `MOTION_NO_REDUCED`, `MOTION_LAYOUT_PROP`, `MOTION_SLOW_UI`.
pub fn web_quality_warnings(doc: &WebDocument) -> Vec<Diagnostic> {
    let mut sheets: Vec<Sheet<'_>> = Vec::new();
    for (path, file) in &doc.files {
        let lower_path = path.to_ascii_lowercase();
        let is_html = lower_path.ends_with(".html") || lower_path.ends_with(".htm");
        if is_html || lower_path.ends_with(".css") {
            let rules = extract_css_blocks(&file.content, is_html).iter().flat_map(|css| parse_css_rules(css)).collect();
            sheets.push(Sheet { path, is_html, rules });
        }
    }
    let mut vars: BTreeMap<String, String> = BTreeMap::new();
    for rule in sheets.iter().flat_map(|sheet| &sheet.rules).filter(|rule| rule.at.is_empty() && css_selector_is_root(&rule.selector)) {
        // Custom property names keep their case.
        for decl in split_top(&rule.decls, |c| c == ';') {
            if let Some((name, value)) = decl.split_once(':').filter(|(name, _)| name.trim().starts_with("--")) {
                vars.entry(name.trim().to_owned()).or_insert_with(|| value.trim().to_owned());
            }
        }
    }
    let sizing = sizing_compounds(&sheets);
    let reduced_motion = has_reduced_motion(doc, &sheets);

    let mut out = Vec::new();
    for sheet in &sheets {
        let path = sheet.path;
        let content = doc.files.get(path).map_or("", |file| file.content.as_str());
        out.extend(legibility_warnings(sheet));
        if sheet.is_html {
            out.extend(markup_warnings(path, content, &sizing, &sheets));
        }
        if !path.to_ascii_lowercase().ends_with(".min.css") {
            out.extend(style_warnings(sheet, &vars, reduced_motion));
        }
    }
    out
}

/// `TEXT_TINY` and `CONTRAST_LOW` of one file, each at most once.
fn legibility_warnings(sheet: &Sheet<'_>) -> Vec<Diagnostic> {
    let path = sheet.path;
    let mut out = Vec::new();
    let mut reported_tiny = false;
    let mut reported_contrast = false;
    for rule in &sheet.rules {
        let is_root = css_selector_is_root(&rule.selector);
        let is_disabled = css_selector_is_disabled(&rule.selector);
        let mut fg: Option<String> = None;
        let mut bg: Option<String> = None;
        let mut bg_dynamic = false;
        let mut font_px: Option<f64> = None;
        for (prop, val) in declarations(&rule.decls) {
            match prop.as_str() {
                "color" => fg = parse_hex_token(val),
                "background" | "background-color" => {
                    if css_value_is_dynamic_or_composite(val) {
                        bg_dynamic = true;
                        bg = None;
                    } else if let Some(hex) = parse_hex_token(val) {
                        bg_dynamic = false;
                        bg = Some(hex);
                    }
                }
                "font-size" => {
                    if let Some(px) = parse_css_font_size_px(val) {
                        font_px = Some(px);
                        if !is_root && px > 0.0 && px < 11.0 && !reported_tiny {
                            reported_tiny = true;
                            out.push(
                                warning(TEXT_TINY, path, format!("{path} sets font-size to {px:.1} px, below the 11 px readability minimum"))
                                    .with_param("size_px", (px * 10.0).round() / 10.0)
                                    .with_param("min_px", 11),
                            );
                        }
                    }
                }
                _ => {}
            }
        }
        if !reported_contrast && !is_disabled && !bg_dynamic {
            if let (Some(fg_hex), Some(bg_hex)) = (fg, bg) {
                let min_req = if font_px.is_some_and(|px| px >= 24.0) { CONTRAST_LARGE_MIN } else { CONTRAST_BODY_MIN };
                if let Some(ratio) = contrast_ratio(&fg_hex, &bg_hex).filter(|&r| r < min_req) {
                    reported_contrast = true;
                    out.push(
                        warning_with_severity(
                            CONTRAST_LOW,
                            path,
                            format!("{path} pairs {fg_hex} on {bg_hex} ({ratio:.2}:1), below {min_req:.1}:1"),
                            QualitySeverity::Warning,
                        )
                        .with_param("ratio", (ratio * 10.0).round() / 10.0)
                        .with_param("min", min_req),
                    );
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use designllm_contracts::WebFile;

    fn project(files: &[(&str, &str)]) -> WebDocument {
        let files = files.iter().map(|(path, content)| (path.to_string(), WebFile { content: (*content).into(), sha256: "a".repeat(64) })).collect();
        WebDocument { entry: "index.html".into(), files }
    }

    fn codes(files: &[(&str, &str)]) -> Vec<String> {
        web_quality_warnings(&project(files)).into_iter().map(|d| d.code).collect()
    }

    fn css(text: &str) -> Vec<String> {
        codes(&[("styles.css", text)])
    }

    fn html(body: &str) -> Vec<String> {
        codes(&[("index.html", body)])
    }

    const NONE: [&str; 0] = [];

    #[test]
    fn clean_modern_sources_have_no_findings_and_defects_have_their_severity() {
        // Comments, a rem root reset, gradients, CSS variables, :disabled, @import and @media nesting must produce no warnings.
        let clean = r#"<!doctype html><html><head><style>
            @import url("base.css");
            /* color: #eee; background: #fff; font-size: 6px; */
            html { font-size: 10px; }
            :root { font-size: 0.625rem; }
            .hero { color: #ffffff; background: linear-gradient(180deg, #111111, #333333); }
            .btn:disabled { color: #cccccc; background-color: #ffffff; }
            .themed { color: var(--fg); background: var(--bg); }
            @media (min-width: 768px) {
                .card { background-color: #ffffff; .badge { color: #ffffff; background-color: #111111; } }
            }
        </style></head><body><!-- Lorem ipsum > John Doe --><script>const s = "Lorem ipsum style=\"color:#eee;background:#fff\"";</script><p>Real content</p></body></html>"#;
        assert_eq!(html(clean), NONE);

        let bad = "<!doctype html><html><head><style>.muted { color: #ccc; background-color: #ffffff; font-size: 9px; }</style></head><body><p>Lorem ipsum dolor sit amet</p></body></html>";
        let found = web_quality_warnings(&project(&[("index.html", bad)]));
        let severity = |code: &str| found.iter().find(|d| d.code == code).map(severity_of);
        assert_eq!(severity(TEXT_PLACEHOLDER), Some(QualitySeverity::Error), "placeholder copy blocks a strict export, as on Canvas and slides");
        assert_eq!(severity(TEXT_TINY), Some(QualitySeverity::Warning));
        assert_eq!(severity(CONTRAST_LOW), Some(QualitySeverity::Warning), "the cascade is not computed, so a pair is never an error");
        assert!(found.iter().all(|d| !d.blocking && d.node_id.as_deref() == Some("index.html")));
    }

    #[test]
    fn visible_decoded_text_drives_placeholders_badges_rows_and_dialogs() {
        for body in ["<template><dialog><dialog></dialog></dialog><img>Lorem ipsum</template>",
            "<div hidden><img>Lorem ipsum</div>", "<p style='display: none!important'>Lorem ipsum</p>",
            "<div aria-hidden='true'>Lorem ipsum</div>", "<svg><title>Lorem ipsum</title></svg>"] {
            assert_eq!(html(body), NONE, "{body}");
        }
        assert_eq!(html("<style>.gone{display:none}</style><p class=gone>Lorem ipsum<img></p>"), NONE);
        assert_eq!(html("<style>.gone{display:none;display:block}</style><p class=gone>Lorem ipsum</p>"), [TEXT_PLACEHOLDER]);
        for body in ["Lorem ipsum > 0", "Lorem&#32;ipsum", "Lorem&nbsp;ipsum", "Lorem&#x20;ipsum", "&lt;team&gt;"] {
            assert_eq!(html(body), [TEXT_PLACEHOLDER]);
        }
        for (text, expected) in [("ACME protocol", QualitySeverity::Advisory), ("[ACME]", QualitySeverity::Error), ("ACME Lorem ipsum", QualitySeverity::Error)] {
            assert_eq!(severity_of(&web_quality_warnings(&project(&[("index.html", text)]))[0]), expected);
        }
        assert_eq!(html("<dialog><div role='dialog '></div></dialog>"), [WEB_NESTED_MODAL]);
        let badges = "<span class=badge><svg><title>dot</title></svg>Act&#105;ve</span>".repeat(6);
        assert_eq!(html(&badges), [WEB_BADGE_SPAM]);
        assert_eq!(html(&format!("<template>{badges}</template>")), NONE);
        assert_eq!(html(&"<li><a>Vi&#101;w</a></li>".repeat(3)), [WEB_ROW_VIEW_LINK]);
        assert_eq!(html(&"<li><a>View</a><button>Pay</button></li>".repeat(3)), NONE);
        for img in ["<img width='' height=''>", "<img width=0 height=10>", "<img width=foo height=1>", "<main style='height:100vh'><img></main>"] {
            assert_eq!(html(img), [WEB_IMG_NO_DIMENSIONS]);
        }
    }

    #[test]
    fn inline_styles_cascade_and_real_motion_queries() {
        assert_eq!(html("<div style='border-left:4px solid red'></div>"), [WEB_COLORED_LEFT_BORDER]);
        assert_eq!(css(".card, nav{border-left:4px solid red}"), [WEB_COLORED_LEFT_BORDER]);
        assert_eq!(css(".card{border-left:4px solid red;display:none}"), NONE);
        assert_eq!(html("<button style='transition:color 1s'>Go</button>"), [MOTION_SLOW_UI]);
        for style in ["transition:color 1s;transition:none", "transition:width 0s", "transition:transform 0s 1s",
            "transition:width 0s,color 0.2s", "transition-property:width", "transition:width 1s;transition-duration:0s"] {
            assert_eq!(css(&format!("button{{{style}}}")), NONE, "{style}");
        }
        let moving = ".card{transition:transform 200ms}";
        assert_eq!(css(&format!("{moving}@MEDIA (PREFERS-REDUCED-MOTION: reduce){{*{{transition:none}}}}")), NONE);
        assert_eq!(css(&format!("{moving}.a{{content:'prefers-reduced-motion'}}")), [MOTION_NO_REDUCED]);
        for js in ["// matchMedia('(prefers-reduced-motion)')", "/*matchMedia('(prefers-reduced-motion)')*/",
            r#"const help = "matchMedia('(prefers-reduced-motion)')";"#] {
            assert_eq!(codes(&[("a.css",moving),("a.js",js)]), [MOTION_NO_REDUCED]);
        }
        assert_eq!(codes(&[("a.css",moving),("a.js","window.matchMedia('(PREFERS-REDUCED-MOTION: reduce)')")]), NONE);
    }

    #[test]
    fn a_rule_after_an_import_statement_is_still_read() {
        assert_eq!(css("@charset \"utf-8\"; @import url(\"a.css\"); .x { font-size: 8px }"), [TEXT_TINY]);
    }

    #[test]
    fn a_coloured_left_stripe_is_reported_in_each_way_css_writes_it() {
        for rule in [
            ".card { border-left: 4px solid #2F7D5B }",
            ".card { border-inline-start: 0.25rem solid rgb(47 125 91) }",
            ".card { border: 1px solid #ddd; border-left: 4px solid green }",
            ".row { border-style: solid; border-width: 0 0 0 3px; border-color: #B4532A }",
            ".row { border: 0 solid hsl(152deg 45% 34%); border-left-width: 6px }",
            ".note { border-left-width: 4px; border-left-style: solid; border-left-color: #B4532A }",
            ":root { --accent: #B4532A } .note { border-left: 4px solid var(--accent) }",
            ".note { border-left: 4px solid var(--unset, #B4532A) }",
            "@media (min-width: 40em) { .panel { &.wide { border-left: 5px solid oklch(0.6 0.15 40) !important } } }",
        ] {
            assert_eq!(css(rule), [WEB_COLORED_LEFT_BORDER], "{rule}");
        }
        assert_eq!(html("<div style=\"border-left: 4px solid #B4532A\">x</div>"), [WEB_COLORED_LEFT_BORDER]);
        let found = &web_quality_warnings(&project(&[("styles.css", ".a{border-left:4px solid #B4532A} .b{border-left:4px solid #B4532A}")]))[0];
        assert_eq!((severity_of(found), &found.params["count"]), (QualitySeverity::Advisory, &serde_json::json!(2)));
        assert!(found.message.contains("first: .a"), "{}", found.message);
    }

    #[test]
    fn other_left_borders_are_not_stripes() {
        for rule in [
            ".card { border-left: 1px solid #B4532A }",
            ".card { border-left: 12px solid #B4532A }",
            ".card { border-left: 4px solid #BDBDBD }",
            ".card { border-left: 4px solid transparent }",
            ".card { border-left: 4px none #B4532A }",
            ".card { border-left: 4px solid var(--unknown) }",
            ".card { border: 4px solid #B4532A }",
            ".card { border-left: 4px solid #B4532A; border-right: 4px solid #B4532A }",
            "blockquote { border-left: 4px solid #B4532A }",
            ".nav a.active { border-left: 3px solid #B4532A }",
            "tr[aria-selected=true] { border-left: 3px solid #B4532A }",
            ".ring { border: 4px solid #eee; border-left-color: #B4532A; border-radius: 50% }",
            ".arrow { width: 0; height: 0; border-left: 8px solid #B4532A }",
        ] {
            assert_eq!(css(rule), NONE, "{rule}");
        }
        assert_eq!(codes(&[("vendor.min.css", ".card{border-left:4px solid #B4532A}")]), NONE, "a minified file is not the author's");
        assert_eq!(css(".table .row { border-left: 4px solid #B4532A }"), [WEB_COLORED_LEFT_BORDER], "table is not tab");
    }

    #[test]
    fn a_dialog_inside_a_dialog_is_reported_and_one_dialog_in_its_wrapper_is_not() {
        for body in [
            "<dialog id=a><p>One</p><dialog id=b>Two</dialog></dialog>",
            "<div role=\"dialog\"><section><div role=\"alertdialog\">Sure?</div></section></div>",
            "<div class=\"modal\"><div class=\"modal-dialog\"><div class=\"modal fade\">x</div></div></div>",
        ] {
            assert_eq!(html(body), [WEB_NESTED_MODAL], "{body}");
        }
        for body in [
            "<dialog>One</dialog><dialog>Two</dialog>",
            "<div class=\"modal\" aria-modal=\"true\"><div class=\"modal-dialog\" role=\"dialog\"><div class=\"modal-body\">x</div></div></div>",
            "<!-- <dialog> --><dialog><p>Unclosed<p>paragraphs</dialog><dialog>x</dialog>",
        ] {
            assert_eq!(html(body), NONE, "{body}");
        }
        assert_eq!(severity_of(&web_quality_warnings(&project(&[("index.html", "<dialog><dialog></dialog></dialog>")]))[0]), QualitySeverity::Warning);
    }

    #[test]
    fn six_badges_for_the_normal_state_are_too_many() {
        let page = |state: &str, count: usize| format!("<table>{}</table>", format!("<tr><td class=\"status\"><span class=\"badge badge-ok\"><i class=\"dot\"></i> {state}</span></td></tr>").repeat(count));
        for state in ["Active", "On time", "DELIVERED", "정상"] {
            assert_eq!(html(&page(state, 6)), [WEB_BADGE_SPAM], "{state}");
            assert_eq!(html(&page(state, 5)), NONE, "{state}: a cell and its badge are one badge");
        }
        assert_eq!(html(&page("Overdue", 9)), NONE, "an exception is worth a badge");
        assert_eq!(html(&"<span class=\"name\">Active</span>".repeat(9)), NONE, "plain text is no badge");
    }

    #[test]
    fn an_image_needs_a_size_from_its_attributes_or_the_css() {
        for body in ["<img src=a.png>", "<img src=\"a.png\" width=\"100\" alt=\"\">", "<img src=a.png class=\"photo h-auto\" style=\"height:auto\">"] {
            assert_eq!(html(body), [WEB_IMG_NO_DIMENSIONS], "{body}");
        }
        for body in [
            "<img src=a.png width=640 height=480>",
            "<img src=a.png style=\"aspect-ratio: 4 / 3\">",
            "<img src=a.png class=\"w-full aspect-video\">",
            "<div style=\"aspect-ratio:1\"><picture><img src=a.png></picture></div>",
            "<img src=\"data:image/png;base64,AAAA\">",
            "<script>const t = '<img src=a.png>';</script><!-- <img src=a.png> -->",
        ] {
            assert_eq!(html(body), NONE, "{body}");
        }
        let gallery = "<ul class=\"gallery\"><li class=\"cell\"><img class=\"shot\" src=a.png></li></ul>";
        for rule in ["img { aspect-ratio: 3 / 2 }", ".gallery > img.shot { height: 240px }", ".a, .cell { aspect-ratio: 1 }", "@media print { .shot:hover { height: 9rem } }"] {
            assert_eq!(codes(&[("index.html", gallery), ("styles.css", rule)]), NONE, "{rule}");
        }
        for rule in ["img { max-width: 100%; height: auto }", ".other { aspect-ratio: 1 }", "video, .gallery .shots { height: 10px }"] {
            assert_eq!(codes(&[("index.html", gallery), ("styles.css", rule)]), [WEB_IMG_NO_DIMENSIONS], "{rule}");
        }
    }

    #[test]
    fn rows_that_end_in_a_bare_view_link_are_reported() {
        let table = |label: &str, rows: usize| format!("<table>{}</table>", format!("<tr><td>Kim</td><td><a href=\"/1\">{label}</a></td></tr>").repeat(rows));
        for label in ["View", "Details →", "<b>View</b> details", "자세히 보기"] {
            assert_eq!(html(&table(label, 3)), [WEB_ROW_VIEW_LINK], "{label}");
        }
        assert_eq!(html(&"<li>Kim <button>View</button>".repeat(3)), [WEB_ROW_VIEW_LINK], "list items without end tags");
        assert_eq!(html(&table("View", 2)), NONE);
        assert_eq!(html(&table("View invoice 12", 5)), NONE);
        assert_eq!(html(&"<a href=x>View</a>".repeat(5)), NONE, "links outside rows");
        assert_eq!(html(&format!("<table><tr><td>{}</td></tr></table>", "<a>View</a>".repeat(5))), NONE, "one row");
    }

    #[test]
    fn movement_without_a_reduced_motion_query_is_reported_once_per_file() {
        let moves = [
            "@keyframes rise { from { transform: translateY(8px) } to { transform: none } }",
            "@-webkit-keyframes slide { 50% { translate: 4px } }",
            ".card { transition: opacity 200ms, transform 200ms ease-out }",
            ".card { transition-property: scale; transition-duration: 200ms }",
        ];
        for rule in moves {
            assert_eq!(css(rule), [MOTION_NO_REDUCED], "{rule}");
            assert_eq!(css(&format!("{rule} @media (prefers-reduced-motion: reduce) {{ * {{ animation: none }} }}")), NONE, "{rule}");
            assert_eq!(css(&format!("{rule} /* prefers-reduced-motion */")), [MOTION_NO_REDUCED], "a comment is no query: {rule}");
            assert_eq!(codes(&[("a.css", rule), ("motion.js", "matchMedia('(prefers-reduced-motion: reduce)')")]), NONE, "{rule}");
            assert_eq!(codes(&[("a.css", rule), ("lib.min.js", "prefers-reduced-motion")]), [MOTION_NO_REDUCED], "a library is not the page: {rule}");
        }
        for rule in ["@keyframes fade { from { opacity: 0 } }", ".card { transition: color 150ms, box-shadow .2s }", ".card { transform: rotate(2deg) }"] {
            assert_eq!(css(rule), NONE, "{rule}");
        }
    }

    #[test]
    fn animated_layout_properties_are_reported() {
        let calm = "@media (prefers-reduced-motion: reduce) { * { transition: none } }";
        for rule in [
            ".drawer { transition: width 200ms ease-out }",
            ".drawer { transition: opacity .2s, margin-left .2s }",
            ".drawer { transition-property: opacity, top; transition-duration: 0.2s }",
            ".drawer { transition: max-height 400ms }",
            ".drawer { transition: all 300ms } .drawer:hover { width: 200px }",
            "@keyframes grow { to { height: 200px } }",
            ":root { --open: height 200ms } .drawer { transition: var(--open) }",
        ] {
            assert_eq!(css(&format!("{rule} {calm}")), [MOTION_LAYOUT_PROP], "{rule}");
        }
        for rule in [".drawer { width: 200px; transition: transform 200ms }", ".drawer { transition: border-width 1ms, max-height 0ms }", "@keyframes a { to { opacity: 1 } }"] {
            assert_eq!(css(&format!("{rule} {calm}")), NONE, "{rule}");
        }
    }

    #[test]
    fn slow_and_ease_in_transitions_count_on_controls_only() {
        for rule in [
            "button { transition: background-color 800ms }",
            ".toolbar .btn-primary:hover { transition: color .7s ease-out }",
            "nav > a { transition: color 150ms ease-in }",
            ".dropdown-menu { transition-property: color; transition-duration: 100ms; transition-timing-function: cubic-bezier(.42, 0, 1, 1) }".replace(".42", "0.42").as_str(),
            ":root { --slow: 900ms } .tooltip { transition: opacity var(--slow) }",
        ] {
            assert_eq!(css(rule), [MOTION_SLOW_UI], "{rule}");
        }
        for rule in [
            "button { transition: color 600ms }",
            "button { transition: color 150ms ease-in-out 700ms }",
            ".hero { transition: opacity 1200ms ease-in }",
            "button .icon { transition: opacity 900ms }",
            ".btn { animation: pulse 2s }",
        ] {
            assert_eq!(css(rule), NONE, "{rule}");
        }
    }

    /// Text that is not the HTML or CSS it claims to be ends without a panic, and in time that grows with its size.
    #[test]
    fn broken_and_hostile_sources_are_read_without_a_panic() {
        for text in [
            "<", "<a", "<a b", "<a b=", "<a b='", "</", "</>", "<a =x>", "<img src=\"é", "<dialog", "<é>", "<a href=é>é</a>", "}{}{", "a{b:c", "@media{", "a{color:var(--x}",
            "a{border-left:var(var(--a))}", ":root{--a:var(--a)} b{border-left:4px solid var(--a)}", "a{transition:}", "a{border-width:}", "&{&{x:y}}", "*.é#x{height:1px}", ".a..b#{height:1px}",
        ] {
            let _ = codes(&[("index.html", text), ("a.css", text), ("b.html", &format!("<style>{text}</style><p style=\"{text}\">"))]);
        }
        let started = std::time::Instant::now();
        let deep = format!("{}{}", "<div class=\"badge\">".repeat(20_000), "</p></span>".repeat(20_000));
        let _ = codes(&[("index.html", &deep), ("a.css", &"a{".repeat(20_000)), ("b.css", &"{&&".repeat(20_000))]);
        assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
    }
}
