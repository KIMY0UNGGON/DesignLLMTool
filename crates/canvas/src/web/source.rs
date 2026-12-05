//! Source mapping and structural edits of WebCode files (X6).
//!
//! `served_html` is the one transform of a served file: it gives the served copy of an HTML file its element ids and the
//! page runtime. The artifact's saved bytes never get either. An element id is `data-dlt-src="<path>:<offset>"`, where the
//! offset is the byte position of the element's `<` in the artifact's file. A `mapped_web_edit` that names `@<offset>`
//! finds that element again in the same revision.
//!
//! The edits below splice the bytes they change and keep every other byte: formatting, comments, attribute order.

use super::html::{escape_attr, remove_attr, resolve_mapping, tokenize, Property, Tag, VOID};
use super::ops::check_attr_value;
use crate::common::{fail, invalid, unsupported};
use designllm_contracts::{DltResult, ErrorCode};

/// One element of an HTML file as its source has it: the start tag, the end tag that closes it, and its place in the tree.
#[derive(Debug, Clone)]
pub(crate) struct Element {
    pub name: String,
    /// Index of the start tag in the tag list.
    pub tag: usize,
    /// Byte offset of the start tag's `<`.
    pub start: usize,
    /// Index of the end tag that closes the element, when the source has one.
    pub close: Option<usize>,
    /// Byte offset just after the element: after its end tag, after its start tag when it is void, or at the tag that closed it
    /// implicitly when the source has no end tag.
    pub end: usize,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
}

#[derive(Debug)]
pub(crate) struct Tree {
    pub tags: Vec<Tag>,
    pub elements: Vec<Element>,
}

impl Tree {
    /// Whether the element is void or self-closing: it has no end tag and no content.
    fn is_void(&self, e: usize) -> bool {
        let tag = &self.tags[self.elements[e].tag];
        tag.self_closing || VOID.contains(&tag.name.as_str())
    }

    /// Whether the element's extent is known: it has an end tag, or it is void.
    fn closed(&self, e: usize) -> bool {
        self.elements[e].close.is_some() || self.is_void(e)
    }
}

/// The element tree of an HTML file. Elements close at their end tag, and at the end tag of an ancestor (implicitly). An end
/// tag with no open element is ignored. This follows the source's nesting, which is what the write-back needs; it does not
/// model the browser's own repairs.
pub(crate) fn tree(html: &str) -> DltResult<Tree> {
    let tags = tokenize(html)?;
    let mut elements: Vec<Element> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    for (ti, tag) in tags.iter().enumerate() {
        if tag.closing {
            let Some(pos) = open.iter().rposition(|&e| elements[e].name == tag.name) else { continue };
            for &implied in &open[pos + 1..] {
                elements[implied].end = tag.start;
            }
            let e = open[pos];
            elements[e].close = Some(ti);
            elements[e].end = tag.end;
            open.truncate(pos);
            continue;
        }
        let parent = open.last().copied();
        let index = elements.len();
        let void = tag.self_closing || VOID.contains(&tag.name.as_str());
        elements.push(Element {
            name: tag.name.clone(),
            tag: ti,
            start: tag.start,
            close: None,
            end: tag.end,
            parent,
            children: Vec::new(),
        });
        if let Some(p) = parent {
            elements[p].children.push(index);
        }
        if !void {
            open.push(index);
        }
    }
    for &e in &open {
        elements[e].end = html.len();
    }
    Ok(Tree { tags, elements })
}

/// The served copy of an HTML file. Every element's start tag carries `data-dlt-src="<path>:<offset>"`, and no other byte
/// changes. The page runtime is not in the copy: the host adds it to each document it creates, so the page's own content
/// security policy cannot block it.
pub fn served_html(path: &str, html: &str) -> DltResult<String> {
    let tree = tree(html)?;
    let mut inserts: Vec<(usize, String)> = Vec::with_capacity(tree.elements.len());
    for element in &tree.elements {
        let id = escape_attr(&format!("{path}:{}", element.start), b'"');
        inserts.push((element.start + 1 + element.name.len(), format!(" data-dlt-src=\"{id}\"")));
    }
    inserts.sort_by_key(|(at, _)| *at);
    let mut out = String::with_capacity(html.len() + inserts.iter().map(|(_, text)| text.len()).sum::<usize>());
    let mut cursor = 0usize;
    for (at, text) in inserts {
        out.push_str(&html[cursor..at]);
        out.push_str(&text);
        cursor = at;
    }
    out.push_str(&html[cursor..]);
    Ok(out)
}

// -------------------------------------------------------------------------------------------------------------------- style

/// `style:<prop>`: the inline declaration `prop` of the element that `map_id` names becomes `value`, or is removed when `value`
/// is empty. Other declarations keep their text, and the style attribute is added when it is missing and removed when it
/// would be empty.
pub(crate) fn inline_style(html: &str, map_id: &str, prop: &str, value: &str) -> DltResult<String> {
    let tags = tokenize(html)?;
    let si = resolve_mapping(&tags, map_id)?;
    let current = tags[si].attr("style").map(|attr| attr.value.clone());
    let next = merge_declaration(current.as_deref().unwrap_or(""), prop, value);
    if next.trim().is_empty() {
        return match current {
            Some(_) => remove_attr(html, map_id, "style"),
            None => Ok(html.to_string()),
        };
    }
    check_attr_value("style", &next, false)?;
    super::html::mapped_edit(html, map_id, &Property::Attr("style".into()), &next)
}

/// The style text with `prop` set to `value` (removed when `value` is empty). Pieces that are not changed keep their bytes.
fn merge_declaration(style: &str, prop: &str, value: &str) -> String {
    let mut pieces: Vec<String> = split_top_level(style, b';');
    let mut found = false;
    let mut kept: Vec<String> = Vec::with_capacity(pieces.len() + 1);
    for piece in pieces.drain(..) {
        let trimmed = piece.trim();
        let name = trimmed.split_once(':').map(|(name, _)| name.trim().to_ascii_lowercase());
        if !trimmed.is_empty() && name.as_deref() == Some(prop) {
            found = true;
            if !value.is_empty() {
                let lead = &piece[..piece.len() - piece.trim_start().len()];
                let trail = &piece[piece.trim_end().len()..];
                kept.push(format!("{lead}{prop}: {value}{trail}"));
            }
        } else {
            kept.push(piece);
        }
    }
    if !found && !value.is_empty() {
        let declaration = format!(" {prop}: {value}");
        match kept.last_mut() {
            Some(last) if last.trim().is_empty() => *last = declaration,
            _ => kept.push(declaration),
        }
    }
    kept.join(";").trim().to_string()
}

/// Splits `text` at `separator` where it is not inside a string or parentheses. The pieces keep their spaces.
fn split_top_level(text: &str, separator: u8) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut start = 0usize;
    for (i, &b) in text.as_bytes().iter().enumerate() {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ if b == separator && depth <= 0 => {
                    pieces.push(text[start..i].to_string());
                    start = i + 1;
                }
                _ => {}
            },
        }
    }
    pieces.push(text[start..].to_string());
    pieces
}

// ------------------------------------------------------------------------------------------------------------------ stylesheet

/// A top-level style rule of a stylesheet. Offsets are into the whole file, after `rules` has shifted them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Rule {
    selector: String,
    open: usize,
    close: usize,
}

/// `css:<prop>` on the one style rule whose selector is `selector` in the stylesheet `path`. The rule is found by its selector
/// text (whitespace ignored) across the stylesheet's regions: a CSS file, or the `<style>` elements of an HTML file. A rule
/// inside an at-rule such as `@media` is not a top-level rule and cannot be named. Two rules with the same selector are refused.
pub(crate) fn css_edit(text: &str, path: &str, selector: &str, prop: &str, value: &str) -> DltResult<String> {
    let wanted = compact(selector);
    let mut found: Vec<Rule> = Vec::new();
    for (lo, hi) in stylesheet_regions(path, text)? {
        for rule in parse_rules(&text[lo..hi])? {
            if compact(&rule.selector) == wanted {
                found.push(Rule { selector: rule.selector, open: rule.open + lo, close: rule.close + lo });
            }
        }
    }
    match found.as_slice() {
        [] => Err(fail(ErrorCode::NotFound, "WEB_RULE_NOT_FOUND", format!("no top-level rule with selector {selector} in {path}"))),
        [rule] => set_declaration(text, rule, prop, value),
        many => Err(fail(ErrorCode::InvalidArgument, "WEB_RULE_AMBIGUOUS", format!("{} rules have selector {selector} in {path}", many.len()))),
    }
}

fn compact(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

/// The byte ranges that hold CSS of the file `path`.
fn stylesheet_regions(path: &str, text: &str) -> DltResult<Vec<(usize, usize)>> {
    if path.to_ascii_lowercase().ends_with(".css") {
        return Ok(vec![(0, text.len())]);
    }
    if !(path.to_ascii_lowercase().ends_with(".html") || path.to_ascii_lowercase().ends_with(".htm")) {
        return Err(unsupported("WEB_NOT_CSS", format!("{path} is neither a stylesheet nor an HTML file")));
    }
    let tags = tokenize(text)?;
    let mut regions = Vec::new();
    for (i, tag) in tags.iter().enumerate() {
        if tag.closing || tag.name != "style" {
            continue;
        }
        let close = tags.get(i + 1).filter(|t| t.closing && t.name == "style");
        let Some(close) = close else {
            return Err(unsupported("WEB_HTML_UNSUPPORTED", "a style element without its end tag cannot be edited"));
        };
        regions.push((tag.end, close.start));
    }
    Ok(regions)
}

/// The top-level style rules of a stylesheet text. Comments and strings are skipped; at-rules are skipped with their blocks.
fn parse_rules(css: &str) -> DltResult<Vec<Rule>> {
    let b = css.as_bytes();
    let mut rules = Vec::new();
    let mut prelude = 0usize;
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'*') => i = comment_end(css, i)?,
            b'"' | b'\'' => i = string_end(css, i)?,
            b';' => {
                i += 1;
                prelude = i;
            }
            b'{' => {
                let close = block_end(css, i)?;
                let selector = strip_comments(&css[prelude..i]);
                let selector = selector.trim();
                if !selector.starts_with('@') {
                    rules.push(Rule { selector: selector.to_string(), open: i, close });
                }
                i = close + 1;
                prelude = i;
            }
            _ => i += 1,
        }
    }
    Ok(rules)
}

/// `text` without its comments.
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        match rest[start + 2..].find("*/") {
            Some(end) => rest = &rest[start + 2 + end + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

fn comment_end(css: &str, at: usize) -> DltResult<usize> {
    css[at + 2..]
        .find("*/")
        .map(|p| at + 2 + p + 2)
        .ok_or_else(|| invalid("WEB_CSS", "a comment is not closed"))
}

fn string_end(css: &str, at: usize) -> DltResult<usize> {
    let b = css.as_bytes();
    let quote = b[at];
    let mut i = at + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'\n' => return Ok(i),
            c if c == quote => return Ok(i + 1),
            _ => i += 1,
        }
    }
    Err(invalid("WEB_CSS", "a string is not closed"))
}

/// The `}` that closes the block opened at `open`.
fn block_end(css: &str, open: usize) -> DltResult<usize> {
    let b = css.as_bytes();
    let mut depth = 0i32;
    let mut i = open;
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = comment_end(css, i)?;
                continue;
            }
            b'"' | b'\'' => {
                i = string_end(css, i)?;
                continue;
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Ok(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    Err(invalid("WEB_CSS", "a block is not closed"))
}

/// The declaration `prop` of a rule becomes `value`, or is removed when `value` is empty. A declaration that is not there is
/// added after the last one, on its own line, with that line's indentation. The last declaration of `prop` is the one that wins.
fn set_declaration(text: &str, rule: &Rule, prop: &str, value: &str) -> DltResult<String> {
    let decls = declarations(text, rule.open + 1, rule.close);
    let existing = decls.iter().rev().find(|d| d.name == prop);
    if value.is_empty() {
        let Some(decl) = existing else { return Ok(text.to_string()) };
        // The declaration goes with the whitespace in front of it, so its line goes too; comments in front of it stay.
        let mut from = decl.start;
        while from > rule.open + 1 && text.as_bytes()[from - 1].is_ascii_whitespace() {
            from -= 1;
        }
        let end = decl.semi.map_or(decl.end, |s| s + 1);
        return Ok(format!("{}{}", &text[..from], &text[end..]));
    }
    if let Some(decl) = existing {
        let colon = decl.colon.ok_or_else(|| invalid("WEB_CSS", "a declaration has no colon"))?;
        let value_text = &text[colon + 1..decl.end];
        let lead = value_text.len() - value_text.trim_start().len();
        let trail = value_text.len() - value_text.trim_end().len();
        let from = colon + 1 + lead;
        let to = decl.end - trail;
        return Ok(format!("{}{}{}", &text[..from], value, &text[to..]));
    }
    match decls.last() {
        Some(last) => {
            // The line of the declaration's own text: a comment before it on the same line is not part of that line's indent.
            let first = last.start + (text[last.start..].len() - text[last.start..].trim_start().len());
            let indent: String = line_prefix(text, first).chars().take_while(|c| *c == ' ' || *c == '\t').collect();
            let on_own_line = line_prefix(text, first).chars().all(|c| c == ' ' || c == '\t');
            let at = last.semi.map_or(last.end, |s| s + 1);
            let semi = if last.semi.is_none() { ";" } else { "" };
            let sep = if on_own_line { format!("\n{indent}") } else { " ".to_string() };
            Ok(format!("{}{}{}{}: {};{}", &text[..at], semi, sep, prop, value, &text[at..]))
        }
        None => Ok(format!("{} {}: {}; {}", &text[..rule.open + 1], prop, value, &text[rule.open + 1..])),
    }
}

/// The text of `text` from its line start to `at`.
fn line_prefix(text: &str, at: usize) -> &str {
    let line_start = text[..at].rfind('\n').map_or(0, |p| p + 1);
    &text[line_start..at]
}

/// One declaration of a block. `start` is where its text starts: after the comments that come before it, so a comment in
/// front of a declaration is not part of its name. `end` is where its text ends, before the `;`; `semi` is the `;` when there is one.
#[derive(Debug, Clone)]
struct Declaration {
    start: usize,
    end: usize,
    semi: Option<usize>,
    colon: Option<usize>,
    name: String,
}

fn declarations(text: &str, from: usize, to: usize) -> Vec<Declaration> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut start = from;
    let mut seen_text = false;
    let mut i = from;
    let push = |start: usize, end: usize, semi: Option<usize>, out: &mut Vec<Declaration>| {
        let body = &text[start..end];
        if body.trim().is_empty() {
            return;
        }
        let colon = body.find(':').map(|p| start + p);
        let name = colon.map_or(String::new(), |c| text[start..c].trim().to_ascii_lowercase());
        out.push(Declaration { start, end, semi, colon, name });
    };
    while i < to {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let next = comment_end(text, i).unwrap_or(to);
                if !seen_text {
                    start = next;
                }
                i = next;
                continue;
            }
            b'"' | b'\'' => {
                seen_text = true;
                i = string_end(text, i).unwrap_or(to);
                continue;
            }
            b';' => {
                push(start, i, Some(i), &mut out);
                start = i + 1;
                seen_text = false;
            }
            c if !c.is_ascii_whitespace() => seen_text = true,
            _ => {}
        }
        i += 1;
    }
    push(start, to, None, &mut out);
    out
}

// ------------------------------------------------------------------------------------------------------------- structure

/// `remove`, `duplicate`, `move-up`, `move-down` for the element that `map_id` names. The element and its siblings must have
/// an end tag (or be void), so that their extent is clear. `html`, `head`, and `body` cannot be changed this way.
pub(crate) fn structural(html: &str, map_id: &str, action: &str) -> DltResult<String> {
    let tree = tree(html)?;
    let si = resolve_mapping(&tree.tags, map_id)?;
    let e = tree
        .elements
        .iter()
        .position(|el| el.tag == si)
        .ok_or_else(|| fail(ErrorCode::NotFound, "WEB_MAPPING_NOT_FOUND", format!("mapping {map_id} does not exist")))?;
    let el = tree.elements[e].clone();
    if matches!(el.name.as_str(), "html" | "head" | "body") {
        return Err(invalid("WEB_STRUCTURE", format!("the <{}> element cannot be {}", el.name, action_label(action))));
    }
    if !tree.closed(e) {
        return Err(invalid("WEB_STRUCTURE", "the element has no end tag, so its extent is not clear"));
    }
    match action {
        "remove" => {
            let (from, to) = if starts_line(html, el.start) && ends_line(html, el.end) {
                let line = line_start(html, el.start);
                (line, html[el.end..].find('\n').map_or(html.len(), |p| el.end + p + 1))
            } else {
                (el.start, el.end)
            };
            Ok(format!("{}{}", &html[..from], &html[to..]))
        }
        "duplicate" => {
            let copy = copy_text(html, &tree, e);
            if starts_line(html, el.start) && ends_line(html, el.end) {
                let indent: String = html[line_start(html, el.start)..el.start].to_string();
                Ok(format!("{}\n{}{}{}", &html[..el.end], indent, copy, &html[el.end..]))
            } else {
                Ok(format!("{}{}{}", &html[..el.end], copy, &html[el.end..]))
            }
        }
        "move-up" | "move-down" => {
            let parent = el.parent.ok_or_else(|| invalid("WEB_STRUCTURE", "the root element has no sibling"))?;
            let siblings = &tree.elements[parent].children;
            let pos = siblings.iter().position(|&c| c == e).unwrap_or(0);
            let other = if action == "move-up" { pos.checked_sub(1).map(|p| siblings[p]) } else { siblings.get(pos + 1).copied() };
            let other = other.ok_or_else(|| invalid("WEB_NO_SIBLING", format!("the element has no sibling to {}", action_label(action))))?;
            if !tree.closed(other) {
                return Err(invalid("WEB_STRUCTURE", "the sibling has no end tag, so its extent is not clear"));
            }
            let (first, second) = if el.start < tree.elements[other].start {
                (el.clone(), tree.elements[other].clone())
            } else {
                (tree.elements[other].clone(), el.clone())
            };
            Ok(format!(
                "{}{}{}{}{}",
                &html[..first.start],
                &html[second.start..second.end],
                &html[first.end..second.start],
                &html[first.start..first.end],
                &html[second.end..]
            ))
        }
        other => Err(invalid("WEB_PROPERTY", format!("{other} is not a structural action"))),
    }
}

/// Element names a `tag:` edit neither gives nor takes: the document skeleton, the raw text and template elements (the browser
/// reads their content differently), and the elements that load or run another resource.
const RENAME_REFUSED: [&str; 16] = [
    "html", "head", "body", "script", "style", "template", "title", "textarea", "iframe", "frame", "frameset", "object", "embed",
    "meta", "link", "base",
];

/// Renames an element (`tag:<name>`): its start tag and its end tag. A void element stays void and a non-void element stays
/// non-void, so the nesting does not change. Only the name bytes change; the mapping (the start tag's offset) stays.
pub(crate) fn rename_tag(html: &str, map_id: &str, name: &str) -> DltResult<String> {
    let plain = name.len() <= 20
        && name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    if !plain {
        return Err(invalid("WEB_PROPERTY", "a tag name is up to 20 lowercase letters and digits, starting with a letter"));
    }
    let tree = tree(html)?;
    let si = resolve_mapping(&tree.tags, map_id)?;
    let e = tree
        .elements
        .iter()
        .position(|el| el.tag == si)
        .ok_or_else(|| fail(ErrorCode::NotFound, "WEB_MAPPING_NOT_FOUND", format!("mapping {map_id} does not exist")))?;
    let el = tree.elements[e].clone();
    if RENAME_REFUSED.contains(&el.name.as_str()) || RENAME_REFUSED.contains(&name) {
        return Err(invalid("WEB_STRUCTURE", format!("a <{}> element cannot become <{name}>", el.name)));
    }
    if !tree.closed(e) {
        return Err(invalid("WEB_STRUCTURE", "the element has no end tag, so its extent is not clear"));
    }
    if tree.is_void(e) != VOID.contains(&name) {
        return Err(invalid("WEB_STRUCTURE", "a void element stays void and a non-void element stays non-void"));
    }
    let mut names = vec![name_range(html, el.start + 1)];
    if let Some(close) = el.close {
        names.push(name_range(html, tree.tags[close].start + 2));
    }
    let mut out = String::with_capacity(html.len() + name.len());
    let mut at = 0;
    for (from, to) in names {
        out.push_str(&html[at..from]);
        out.push_str(name);
        at = to;
    }
    out.push_str(&html[at..]);
    Ok(out)
}

/// The byte range of the tag name that starts at `from`.
fn name_range(html: &str, from: usize) -> (usize, usize) {
    let len = html[from..].bytes().take_while(|b| b.is_ascii_alphanumeric() || *b == b'-').count();
    (from, from + len)
}

fn action_label(action: &str) -> &'static str {
    match action {
        "remove" => "removed",
        "duplicate" => "duplicated",
        "move-up" => "moved up",
        _ => "moved down",
    }
}

/// The byte offset of the start of the line that holds `at`.
fn line_start(html: &str, at: usize) -> usize {
    html[..at].rfind('\n').map_or(0, |p| p + 1)
}

/// Whether only spaces and tabs come before `at` on its line.
fn starts_line(html: &str, at: usize) -> bool {
    html[line_start(html, at)..at].chars().all(|c| c == ' ' || c == '\t')
}

/// Whether only spaces, tabs, and CR come after `at` on its line.
fn ends_line(html: &str, at: usize) -> bool {
    html[at..].split('\n').next().unwrap_or("").chars().all(|c| c == ' ' || c == '\t' || c == '\r')
}

/// The text of element `e`, with every `id` and `data-dlm-map` value in it changed to a value that no other one of the file has.
/// The copy keeps the element's other bytes, so a duplicate does not make an id or a mapping ambiguous.
fn copy_text(html: &str, tree: &Tree, e: usize) -> String {
    let el = &tree.elements[e];
    let end = el.end;
    let mut replacements: Vec<(usize, usize, String)> = Vec::new();
    for name in ["id", super::html::MAP_ATTR] {
        let mut taken: Vec<String> = tree.tags.iter().filter_map(|t| t.attr(name).map(|a| a.value.clone())).collect();
        for tag in tree.tags.iter().filter(|t| !t.closing && t.start >= el.start && t.start < end) {
            let Some(attr) = tag.attr(name) else { continue };
            let mut n = 1usize;
            let fresh = loop {
                let candidate = if n == 1 { format!("{}-copy", attr.value) } else { format!("{}-copy-{n}", attr.value) };
                if !taken.contains(&candidate) {
                    break candidate;
                }
                n += 1;
            };
            taken.push(fresh.clone());
            replacements.push((attr.vstart, attr.vend, escape_attr(&fresh, attr.quote.unwrap_or(b'"'))));
        }
    }
    replacements.sort_by_key(|(from, _, _)| *from);
    let mut out = String::with_capacity(end - el.start + 16);
    let mut cursor = el.start;
    for (from, to, text) in replacements {
        out.push_str(&html[cursor..from]);
        out.push_str(&text);
        cursor = to;
    }
    out.push_str(&html[cursor..end]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The served copy without what `served_html` adds: the injected ids and the head script.
    fn strip_served(served: &str) -> String {
        let mut out = served.to_string();
        while let Some(start) = out.find(" data-dlt-src=\"") {
            let end = start + out[start + 15..].find('"').unwrap() + 16;
            out.replace_range(start..end, "");
        }
        out
    }

    #[test]
    fn served_copy_carries_an_id_per_element_and_changes_no_other_byte() {
        let html = "<!doctype html>\n<html lang=en>\n<head><meta charset=\"utf-8\"></head>\n<body>\n  <!-- note <p> -->\n  <P class='a'>Hi</P>\n  <img src=\"a.png\" alt=\"\"/>\n</body>\n</html>\n";
        let served = served_html("index.html", html).unwrap();
        assert_eq!(strip_served(&served), html);
        assert!(served.contains("<html data-dlt-src=\"index.html:"), "{served}");
        assert!(served.contains(&format!("<P data-dlt-src=\"index.html:{}\" class='a'>", html.find("<P").unwrap())), "{served}");
        assert!(served.contains(&format!("<head data-dlt-src=\"index.html:{}\"><meta", html.find("<head").unwrap())), "{served}");
        assert!(!served.contains("<script"), "the runtime is not in the file: {served}");
    }

    #[test]
    fn served_copy_of_an_empty_file_is_empty() {
        assert_eq!(served_html("index.html", "").unwrap(), "");
    }

    #[test]
    fn tree_nests_elements_and_closes_implicitly_at_an_ancestors_end_tag() {
        let html = "<div><p>one<span>two</div><b>x</b>";
        let t = tree(html).unwrap();
        let div = t.elements.iter().position(|e| e.name == "div").unwrap();
        let p = t.elements.iter().position(|e| e.name == "p").unwrap();
        assert_eq!(t.elements[div].children, vec![p]);
        assert_eq!(t.elements[p].end, html.find("</div>").unwrap(), "p ends where div's end tag starts");
        assert!(t.elements.iter().any(|e| e.name == "b" && e.close.is_some()));
    }

    #[test]
    fn inline_style_replaces_removes_and_adds_declarations_and_keeps_the_others_bytes() {
        let html = "<p data-dlm-map=\"m\"  style=\"color:red;  margin : 0 ;font-family: 'A;B', serif\" class=\"x\">t</p>";
        let out = inline_style(html, "m", "color", "blue").unwrap();
        assert_eq!(out, "<p data-dlm-map=\"m\"  style=\"color: blue;  margin : 0 ;font-family: 'A;B', serif\" class=\"x\">t</p>");
        let out = inline_style(html, "m", "margin", "").unwrap();
        assert_eq!(out, "<p data-dlm-map=\"m\"  style=\"color:red;font-family: 'A;B', serif\" class=\"x\">t</p>");
        let out = inline_style(html, "m", "font-size", "20px").unwrap();
        assert!(out.contains("style=\"color:red;  margin : 0 ;font-family: 'A;B', serif; font-size: 20px\""), "{out}");
    }

    #[test]
    fn inline_style_adds_a_missing_attribute_and_removes_an_emptied_one() {
        let html = "<p data-dlm-map=\"m\" class=\"x\">t</p>";
        assert_eq!(inline_style(html, "m", "color", "red").unwrap(), "<p style=\"color: red\" data-dlm-map=\"m\" class=\"x\">t</p>");
        let only = "<p data-dlm-map=\"m\" style=\"color:red\">t</p>";
        assert_eq!(inline_style(only, "m", "color", "").unwrap(), "<p data-dlm-map=\"m\">t</p>");
        assert_eq!(inline_style(html, "m", "color", "").unwrap(), html, "clearing an absent declaration changes nothing");
    }

    #[test]
    fn css_rule_declaration_changes_in_place_and_nothing_else() {
        let css = "/* head */\n.hero {\n  color: red;\n  /* keep */\n  margin: 0;\n}\n@media (max-width: 600px) {\n  .hero { color: green; }\n}\n.card{padding:4px}\n";
        let out = css_edit(css, "styles.css", ".hero", "color", "blue").unwrap();
        assert_eq!(out, css.replacen("color: red;", "color: blue;", 1));
        let added = css_edit(css, "styles.css", ".hero", "padding", "8px").unwrap();
        assert_eq!(added, css.replacen("  margin: 0;\n}", "  margin: 0;\n  padding: 8px;\n}", 1));
        let removed = css_edit(css, "styles.css", ".hero", "margin", "").unwrap();
        assert_eq!(removed, css.replacen("  margin: 0;\n", "", 1));
        let single = css_edit(css, "styles.css", ".card", "padding", "9px").unwrap();
        assert_eq!(single, css.replacen("padding:4px", "padding:9px", 1), "the author's spacing is kept");
    }

    #[test]
    fn css_rules_in_at_rules_are_not_named_and_duplicates_are_refused() {
        let css = "@media (x) { .hero { color: green; } }\n.hero{color:red}\n.dup{}\n.dup{}\n";
        assert_eq!(css_edit(css, "a.css", ".dup", "color", "red").unwrap_err().code, ErrorCode::InvalidArgument);
        assert_eq!(css_edit(css, "a.css", ".nothere", "color", "red").unwrap_err().code, ErrorCode::NotFound);
        let inner = css_edit(css, "a.css", ".hero", "color", "blue").unwrap();
        assert!(inner.contains(".hero{color:blue}") && inner.contains("color: green"), "only the top-level rule changes: {inner}");
    }

    #[test]
    fn css_rules_inside_an_html_style_element_are_found() {
        let html = "<html><head><style>\n.hero { color: red; }\n</style></head><body></body></html>";
        let out = css_edit(html, "index.html", ".hero", "color", "navy").unwrap();
        assert_eq!(out, html.replacen("color: red;", "color: navy;", 1));
    }

    #[test]
    fn tag_rename_changes_both_names_and_nothing_else_and_refuses_what_changes_the_reading() {
        let html = "<div>\n  <P class=\"a\">Hi</P>\n  <img src=\"a.png\">\n</div>\n";
        let at = |needle: &str| format!("@{}", html.find(needle).unwrap());
        assert_eq!(
            rename_tag(html, &at("<P"), "section").unwrap(),
            "<div>\n  <section class=\"a\">Hi</section>\n  <img src=\"a.png\">\n</div>\n"
        );
        assert!(rename_tag(html, &at("<P"), "img").is_err(), "a non-void element cannot become void");
        assert!(rename_tag(html, &at("<img"), "span").is_err(), "a void element cannot become non-void");
        assert!(rename_tag(html, &at("<div"), "body").is_err(), "the skeleton names are refused");
        assert!(rename_tag(html, &at("<P"), "Section").is_err(), "upper case is refused");
        assert!(rename_tag(html, &at("<P"), "my-part").is_err(), "custom element names are refused");
        assert!(rename_tag(html, &at("<P"), "").is_err(), "an empty name is refused");
        let script = "<main><script>if (a < b) {}</script></main>";
        let at_script = format!("@{}", script.find("<script").unwrap());
        assert!(rename_tag(script, &at_script, "div").is_err(), "raw text elements are refused");
        assert!(rename_tag("<p>x", "@0", "span").is_err(), "an element with no end tag has no clear extent");
    }

    #[test]
    fn structural_remove_drops_the_whole_line_and_duplicate_renames_ids() {
        let html = "<main>\n  <p data-dlm-map=\"a\" id=\"x\">one</p>\n  <p>two</p>\n</main>\n";
        let removed = structural(html, "a", "remove").unwrap();
        assert_eq!(removed, "<main>\n  <p>two</p>\n</main>\n");
        let copied = structural(html, "a", "duplicate").unwrap();
        assert_eq!(copied, "<main>\n  <p data-dlm-map=\"a\" id=\"x\">one</p>\n  <p data-dlm-map=\"a-copy\" id=\"x-copy\">one</p>\n  <p>two</p>\n</main>\n");
    }

    #[test]
    fn structural_move_swaps_siblings_and_keeps_the_gap_text() {
        let html = "<ul>\n  <li data-dlm-map=\"a\">A</li>\n  <li data-dlm-map=\"b\">B</li>\n</ul>";
        let down = structural(html, "a", "move-down").unwrap();
        assert_eq!(down, "<ul>\n  <li data-dlm-map=\"b\">B</li>\n  <li data-dlm-map=\"a\">A</li>\n</ul>");
        let up = structural(html, "b", "move-up").unwrap();
        assert_eq!(up, down);
        assert_eq!(structural(html, "a", "move-up").unwrap_err().diagnostics[0].code, "WEB_NO_SIBLING");
    }

    #[test]
    fn structural_refuses_the_document_skeleton_and_elements_without_an_end_tag() {
        let html = "<html data-dlm-map=\"h\"><body><p data-dlm-map=\"open\">unclosed<span>x</span>";
        assert_eq!(structural(html, "h", "remove").unwrap_err().diagnostics[0].code, "WEB_STRUCTURE");
        assert_eq!(structural(html, "open", "remove").unwrap_err().diagnostics[0].code, "WEB_STRUCTURE");
    }
}
