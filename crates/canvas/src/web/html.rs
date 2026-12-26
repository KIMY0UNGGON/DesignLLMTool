//! Minimal HTML tag scanner for WebCode. It locates tags, attributes, and element bodies, and nothing more.
//! Comments and declarations are skipped. `script` and `style` bodies are raw text and never scanned for tags.
//! Entity decoding, CDATA, and `<template>` are not supported. Anything the scanner cannot resolve is an error,
//! never a guess.

use super::ops::WEB_ATTR_FORBIDDEN;
use crate::common::{invalid, unsupported};
use designllm_contracts::{DltResult, WebFile};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const MAP_ATTR: &str = "data-dlm-map";
pub(crate) const VOID: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr",
];

#[derive(Debug, Clone)]
pub(crate) struct Attr {
    pub name: String,
    pub value: String,
    /// Byte range of the value (inside the quotes when quoted).
    pub vstart: usize,
    pub vend: usize,
    pub quote: Option<u8>,
    /// Byte offset of the attribute name.
    pub nstart: usize,
    /// Byte offset just after the whole attribute (after the closing quote when quoted).
    pub end: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct Tag {
    pub start: usize,
    pub end: usize,
    pub name: String,
    pub closing: bool,
    pub self_closing: bool,
    pub attrs: Vec<Attr>,
}

impl Tag {
    pub(crate) fn attr(&self, name: &str) -> Option<&Attr> {
        self.attrs.iter().find(|a| a.name == name)
    }
}

fn malformed(message: &str) -> designllm_contracts::DltError {
    unsupported("WEB_HTML_UNSUPPORTED", format!("HTML cannot be scanned: {message}"))
}

/// Scans start and end tags. Quoted attribute values may contain `>`. Raw-text bodies are skipped.
pub(crate) fn tokenize(html: &str) -> DltResult<Vec<Tag>> {
    let b = html.as_bytes();
    let mut tags = Vec::new();
    let mut i = 0usize;
    while let Some(off) = html[i..].find('<') {
        let p = i + off;
        if html[p..].starts_with("<!--") {
            let close = html[p + 4..].find("-->").ok_or_else(|| malformed("unterminated comment"))?;
            i = p + 4 + close + 3;
            continue;
        }
        if html[p..].starts_with("<!") || html[p..].starts_with("<?") {
            let gt = html[p..].find('>').ok_or_else(|| malformed("unterminated declaration"))?;
            i = p + gt + 1;
            continue;
        }
        if html[p..].starts_with("</") {
            let name_start = p + 2;
            let mut q = name_start;
            while q < b.len() && !b[q].is_ascii_whitespace() && b[q] != b'>' {
                q += 1;
            }
            let name = html[name_start..q].to_ascii_lowercase();
            let gt = html[q..].find('>').ok_or_else(|| malformed("unterminated end tag"))?;
            let end = q + gt + 1;
            tags.push(Tag { start: p, end, name, closing: true, self_closing: false, attrs: Vec::new() });
            i = end;
            continue;
        }
        if p + 1 < b.len() && b[p + 1].is_ascii_alphabetic() {
            let mut q = p + 1;
            while q < b.len() && !b[q].is_ascii_whitespace() && b[q] != b'>' && b[q] != b'/' {
                q += 1;
            }
            let name = html[p + 1..q].to_ascii_lowercase();
            let mut attrs = Vec::new();
            let mut self_closing = false;
            loop {
                while q < b.len() && b[q].is_ascii_whitespace() {
                    q += 1;
                }
                if q >= b.len() {
                    return Err(malformed("unterminated start tag"));
                }
                if b[q] == b'/' {
                    if b.get(q + 1) == Some(&b'>') {
                        self_closing = true;
                    }
                    q += 1;
                    continue;
                }
                if b[q] == b'>' {
                    q += 1;
                    break;
                }
                let an_start = q;
                while q < b.len() && !b[q].is_ascii_whitespace() && !matches!(b[q], b'=' | b'>' | b'/') {
                    q += 1;
                }
                let aname = html[an_start..q].to_ascii_lowercase();
                let mut j = q;
                while j < b.len() && b[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < b.len() && b[j] == b'=' {
                    j += 1;
                    while j < b.len() && b[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < b.len() && (b[j] == b'"' || b[j] == b'\'') {
                        let quote = b[j];
                        let vs = j + 1;
                        let rel = b[vs..].iter().position(|c| *c == quote).ok_or_else(|| malformed("unterminated attribute"))?;
                        let ve = vs + rel;
                        attrs.push(Attr {
                            name: aname,
                            value: html[vs..ve].to_string(),
                            vstart: vs,
                            vend: ve,
                            quote: Some(quote),
                            nstart: an_start,
                            end: ve + 1,
                        });
                        q = ve + 1;
                    } else {
                        let vs = j;
                        while j < b.len() && !b[j].is_ascii_whitespace() && b[j] != b'>' {
                            j += 1;
                        }
                        attrs.push(Attr {
                            name: aname,
                            value: html[vs..j].to_string(),
                            vstart: vs,
                            vend: j,
                            quote: None,
                            nstart: an_start,
                            end: j,
                        });
                        q = j;
                    }
                } else {
                    attrs.push(Attr { name: aname, value: String::new(), vstart: q, vend: q, quote: None, nstart: an_start, end: q });
                }
            }
            let end = q;
            let raw = (name == "script" || name == "style") && !self_closing;
            tags.push(Tag { start: p, end, name: name.clone(), closing: false, self_closing, attrs });
            if raw {
                let lower = html[end..].to_ascii_lowercase();
                let rel = lower.find(&format!("</{name}")).ok_or_else(|| malformed("unterminated raw text element"))?;
                i = end + rel;
            } else {
                i = end;
            }
            continue;
        }
        i = p + 1;
    }
    Ok(tags)
}

/// Index of the start tags that carry `data-dlm-map="map_id"`. Exactly one is required by the callers.
pub(crate) fn mapping_hits(tags: &[Tag], map_id: &str) -> Vec<usize> {
    tags.iter()
        .enumerate()
        .filter(|(_, t)| !t.closing && t.attrs.iter().any(|a| a.name == MAP_ATTR && a.value == map_id))
        .map(|(i, _)| i)
        .collect()
}

/// Mapping IDs in document order. Duplicates are reported as they are.
pub(crate) fn mapping_ids(html: &str) -> DltResult<Vec<(String, String)>> {
    let tags = tokenize(html)?;
    Ok(tags
        .iter()
        .filter(|t| !t.closing)
        .filter_map(|t| t.attr(MAP_ATTR).map(|a| (a.value.clone(), t.name.clone())))
        .collect())
}

/// What a mapped edit changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Property {
    /// The whole text content of the element. Only plain-text elements qualify.
    Text,
    /// The whole value of one attribute.
    Attr(String),
}

/// Escapes text for element content: `&`, `<`, `>`.
pub(crate) fn escape_text(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Escapes an attribute value for a value delimited by `quote`.
pub(crate) fn escape_attr(value: &str, quote: u8) -> String {
    let mut out = value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    out = if quote == b'\'' { out.replace('\'', "&#39;") } else { out.replace('"', "&quot;") };
    out
}

/// The attribute names a mapped edit may write. A name is lowercase letters, digits, `-` and `_`, so it cannot end the tag or
/// start another attribute. Event handlers, `srcdoc`, `http-equiv` and `attributeName` are refused by name, present or not:
/// a mapping never needs them. The list is the one the mapping guard in ops.rs refuses.
fn check_attr_name(name: &str) -> DltResult<()> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_') {
        return Err(invalid("WEB_PROPERTY", "attribute name must be lowercase letters, digits, - or _"));
    }
    if name.starts_with("on") || matches!(name, "srcdoc" | "http-equiv" | "attributename") {
        return Err(invalid(WEB_ATTR_FORBIDDEN, format!("attribute {name} cannot be edited through a mapping")));
    }
    Ok(())
}

/// Replaces the whole text or one attribute value of the single element that carries `data-dlm-map="map_id"`. A missing
/// attribute is added. The element must be unique. Text targets must hold text only. The mapping key itself cannot change,
/// and an attribute name must pass `check_attr_name`.
pub(crate) fn mapped_edit(html: &str, map_id: &str, property: &Property, value: &str) -> DltResult<String> {
    let tags = tokenize(html)?;
    let si = resolve_mapping(&tags, map_id)?;
    let start_tag = &tags[si];
    match property {
        Property::Attr(name) => {
            let key = name.to_ascii_lowercase();
            if key == MAP_ATTR {
                return Err(invalid("WEB_MAPPING_KEY", "the mapping attribute cannot be edited"));
            }
            // The name is checked as written, so an upper-case name is refused here as it is in ops.rs.
            check_attr_name(name)?;
            let Some(attr) = start_tag.attr(&key) else {
                // A missing attribute is added after the element name, double-quoted and escaped like any other value.
                return Ok(insert_attr(html, start_tag, &key, value));
            };
            match attr.quote {
                Some(quote) => {
                    let escaped = escape_attr(value, quote);
                    Ok(format!("{}{}{}", &html[..attr.vstart], escaped, &html[attr.vend..]))
                }
                None => {
                    // A boolean attribute has no `=`, so it has no value to replace. Writing after its name would rename it.
                    let had_equals = html[..attr.vstart].trim_end().ends_with('=');
                    if attr.vstart == attr.vend && !had_equals {
                        return Err(invalid("WEB_ATTR_NO_VALUE", "a boolean attribute has no value to replace"));
                    }
                    // An unquoted value (or an empty one after `=`) becomes a double-quoted value. It is escaped as every quoted
                    // value is, so the browser reads the stored text as written, and no character of the new value needs refusing.
                    let escaped = escape_attr(value, b'"');
                    Ok(format!("{}\"{}\"{}", &html[..attr.vstart], escaped, &html[attr.vend..]))
                }
            }
        }
        Property::Text => {
            let name = start_tag.name.as_str();
            if start_tag.self_closing || VOID.contains(&name) {
                return Err(unsupported("WEB_MAP_VOID", "a void or self-closing element has no text"));
            }
            if name == "script" || name == "style" {
                return Err(unsupported("WEB_MAP_RAW_TEXT", "script and style bodies are not edited through mappings"));
            }
            let close = tags
                .get(si + 1)
                .filter(|t| t.closing && t.name == name)
                .ok_or_else(|| unsupported("WEB_MAP_CHILDREN", "the element has child markup, so its text is not a single literal"))?;
            let content = &html[start_tag.end..close.start];
            if content.contains('<') {
                return Err(unsupported("WEB_MAP_CHILDREN", "the element body contains markup"));
            }
            let escaped = escape_text(value);
            Ok(format!("{}{}{}", &html[..start_tag.end], escaped, &html[close.start..]))
        }
    }
}

/// The start tag a mapping id names. `@<offset>` is the element whose start tag begins at that byte offset: the id the served
/// copy carries (source.rs). Any other id is a `data-dlm-map` value, which must occur exactly once.
pub(crate) fn resolve_mapping(tags: &[Tag], map_id: &str) -> DltResult<usize> {
    if let Some(digits) = map_id.strip_prefix('@').filter(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())) {
        return match digits.parse::<usize>() {
            Ok(offset) => tags.iter().position(|t| !t.closing && t.start == offset).ok_or_else(|| {
                crate::common::fail(designllm_contracts::ErrorCode::NotFound, "WEB_MAPPING_NOT_FOUND", format!("no element starts at byte {offset}"))
            }),
            Err(_) => Err(crate::common::fail(designllm_contracts::ErrorCode::NotFound, "WEB_MAPPING_NOT_FOUND", format!("mapping {map_id} does not exist"))),
        };
    }
    let hits = mapping_hits(tags, map_id);
    match hits.len() {
        0 => Err(crate::common::fail(designllm_contracts::ErrorCode::NotFound, "WEB_MAPPING_NOT_FOUND", format!("mapping {map_id} does not exist"))),
        1 => Ok(hits[0]),
        n => Err(crate::common::fail(designllm_contracts::ErrorCode::InvalidArgument, "WEB_MAPPING_AMBIGUOUS", format!("mapping {map_id} occurs {n} times"))),
    }
}

/// `html` with ` name="value"` added to the start tag `tag`, right after the element name. The value is escaped as a quoted value.
fn insert_attr(html: &str, tag: &Tag, name: &str, value: &str) -> String {
    let at = tag.start + 1 + tag.name.len();
    format!("{} {}=\"{}\"{}", &html[..at], name, escape_attr(value, b'"'), &html[at..])
}

/// `html` without the attribute `name` of the element that `map_id` names. Nothing changes when the element has no such attribute.
/// The whitespace before the attribute goes with it, so the tag keeps its spacing.
pub(crate) fn remove_attr(html: &str, map_id: &str, name: &str) -> DltResult<String> {
    let tags = tokenize(html)?;
    let si = resolve_mapping(&tags, map_id)?;
    let tag = &tags[si];
    let Some(attr) = tag.attr(name) else { return Ok(html.to_string()) };
    let floor = tag.start + 1 + tag.name.len();
    let mut start = attr.nstart;
    while start > floor && html.as_bytes()[start - 1].is_ascii_whitespace() {
        start -= 1;
    }
    Ok(format!("{}{}", &html[..start], &html[attr.end..]))
}

/// Resolves an `href` or `src` value to a project path, or None when it is external or outside the project.
pub(crate) fn local_path(entry: &str, reference: &str) -> Option<String> {
    let trimmed = reference.split(['?', '#']).next().unwrap_or("");
    if trimmed.is_empty()
        || trimmed.starts_with("//")
        || trimmed.starts_with('/')
        || trimmed.contains(':')
        || trimmed.contains('\\')
    {
        return None;
    }
    let dir = match entry.rfind('/') {
        Some(pos) => &entry[..pos],
        None => "",
    };
    let mut parts: Vec<&str> = if dir.is_empty() { Vec::new() } else { dir.split('/').collect() };
    for segment in trimmed.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

pub(crate) fn is_external(reference: &str) -> bool {
    let lower = reference.trim_start().to_ascii_lowercase();
    lower.starts_with("http:") || lower.starts_with("https:") || lower.starts_with("//") || lower.starts_with("data:")
        || lower.starts_with("mailto:") || lower.starts_with("blob:")
}

/// Report of local resource references inside an HTML entry.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct ResourceReport {
    pub external: Vec<String>,
    pub missing: Vec<String>,
}

pub(crate) fn resource_report(entry: &str, html: &str, files: &BTreeMap<String, WebFile>) -> DltResult<ResourceReport> {
    let tags = tokenize(html)?;
    let mut report = ResourceReport::default();
    for tag in tags.iter().filter(|t| !t.closing) {
        let reference = match tag.name.as_str() {
            "link" if tag.attr("rel").is_some_and(|a| a.value.eq_ignore_ascii_case("stylesheet")) => tag.attr("href"),
            "script" => tag.attr("src"),
            "img" => tag.attr("src"),
            _ => None,
        };
        let Some(attr) = reference else { continue };
        if is_external(&attr.value) {
            report.external.push(attr.value.clone());
        } else if let Some(path) = local_path(entry, &attr.value) {
            if !files.contains_key(&path) {
                report.missing.push(path);
            }
        } else {
            report.missing.push(attr.value.clone());
        }
    }
    Ok(report)
}

/// Result of inlining local stylesheets and scripts into the entry for a single-file HTML export.
#[derive(Debug, Default)]
pub(crate) struct Inlined {
    pub html: String,
    pub inlined: Vec<String>,
}

/// The attributes of `tag` as written, each after one space, without those named in `dropped`.
fn kept_attrs(html: &str, tag: &Tag, dropped: &[&str]) -> String {
    tag.attrs.iter().filter(|a| !dropped.contains(&a.name.as_str())).map(|a| format!(" {}", &html[a.nstart..a.end])).collect()
}

/// Whether the browser runs a script element of this tag as a classic script (no `type`, or a JavaScript type).
fn is_classic_script(tag: &Tag) -> bool {
    tag.attr("type").is_none_or(|a| {
        let kind = a.value.trim().to_ascii_lowercase();
        kind.is_empty() || matches!(kind.as_str(), "text/javascript" | "application/javascript" | "text/ecmascript" | "application/ecmascript")
    })
}

/// Whether JavaScript text imports or re-exports a relative path (`from "./x.js"`, `import "../x.js"`, `import("./x.js")`).
fn imports_relative_path(mut script: &str) -> bool {
    if !script.contains("./") { return false; }
    let mut keyword = "";
    while !script.is_empty() {
        script = script.trim_start();
        if let Some(comment) = script.strip_prefix("//") {
            script = comment.split_once(['\r','\n']).map_or("", |(_, tail)| tail);
        } else if let Some(comment) = script.strip_prefix("/*") {
            script = comment.split_once("*/").map_or("", |(_, tail)| tail);
        } else if script.starts_with(['"', '\'', '\x60']) {
            let quote = script.as_bytes()[0];
            let value = &script[1..];
            if matches!(keyword, "import" | "from" | "import(") && (value.starts_with("./") || value.starts_with("../")) {
                return true;
            }
            let mut end = 1;
            while end < script.len() && script.as_bytes()[end] != quote {
                end += if script.as_bytes()[end] == b'\\' { 2 } else { 1 };
            }
            script = script.get(end+1..).unwrap_or("");
            keyword = "";
        } else if let Some(c) = script.chars().next() {
            let tail = script.trim_start_matches(|c: char| c.is_alphanumeric() || matches!(c, '_' | '$'));
            if tail.len() < script.len() {
                keyword = if keyword == "." { "" } else { &script[..script.len()-tail.len()] };
                script = tail;
            } else {
                keyword = match c {
                    '(' if keyword == "import" => "import(",
                    '.' => ".",
                    _ => "",
                };
                script = &script[c.len_utf8()..];
            }
        }
    }
    false
}

fn inline_error(code: &str, reason: impl std::fmt::Display) -> designllm_contracts::DltError {
    crate::common::fail(designllm_contracts::ErrorCode::UnsafeRoundtrip, code, format!("{reason}. Export ZIP to preserve the project."))
}

fn unbundled(paths: &mut BTreeSet<String>, base: &str, url: &str) {
    let url = url.trim();
    if !url.is_empty() && !url.starts_with('#') && !is_external(url) {
        paths.insert(local_path(base, url).unwrap_or_else(|| url.to_string()));
    }
}

// Resolve before moving a stylesheet to the entry page. Ignore comments and literal text.
fn css_assets(paths: &mut BTreeSet<String>, base: &str, mut css: &str) {
    while !css.is_empty() {
        if let Some(comment) = css.strip_prefix("/*") {
            css = comment.split_once("*/").map_or("", |(_, tail)| tail);
            continue;
        }
        let url = css.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("url("));
        let import = css.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("@import"));
        if url || import {
            css = css[if url {4} else {7}..].trim_start();
        }
        if css.starts_with(['\'','"']) {
            let quote = css.as_bytes()[0];
            let mut end = 1;
            while end < css.len() && css.as_bytes()[end] != quote {
                end += if css.as_bytes()[end] == b'\\' {2} else {1};
            }
            if end >= css.len() { break; }
            if import || url { unbundled(paths, base, &css[1..end]); }
            css = &css[end+1..];
        } else if url {
            let (value, tail) = css.split_once(')').unwrap_or((css, ""));
            unbundled(paths, base, value);
            css = tail;
        } else if !import {
            css = &css[css.chars().next().unwrap().len_utf8()..];
        }
    }
}

fn blocks_inline(policy: &str, kind: &str) -> bool {
    let policy = policy.to_ascii_lowercase();
    for name in [format!("{kind}-src-elem"), format!("{kind}-src"), "default-src".into()] {
        for directive in policy.split(';') {
            let mut tokens = directive.split_ascii_whitespace();
            if tokens.next() == Some(&name) {
                // Nonces and hashes can invalidate unsafe-inline. Never relax the policy.
                return !tokens.clone().any(|s| s == "'unsafe-inline'")
                    || tokens.any(|s| s.starts_with("'nonce-") || s.starts_with("'sha") || s == "'strict-dynamic'");
            }
        }
    }
    false
}

/// Replaces `<link rel=stylesheet href=local>` with `<style>` and `<script src=local></script>` with an inline script.
/// Content containing a closing tag of the same kind is refused, because it would end the element early.
///
/// A script keeps its attributes (`type="module"`, `defer`, `nomodule`, `id`, ...) except those that only describe the fetched
/// file, and a stylesheet keeps its `media`. The browser ignores `defer` on an inline classic script and would run it before the
/// page below it exists, so a deferred classic script moves to the end of the body; deferred scripts keep their order. An inline
/// module is deferred by the browser itself and stays in place, so it runs after every deferred classic script.
pub(crate) fn inline_local(entry: &str, html: &str, files: &BTreeMap<String, WebFile>) -> DltResult<Inlined> {
    let tags = tokenize(html)?;
    let end_of = |name: &str| tags.iter().rev().find(|t| t.closing && t.name == name).map(|t| t.start);
    let body_end = end_of("body").or_else(|| end_of("html")).unwrap_or(html.len());
    let mut deferred = String::new();
    let mut paths = BTreeSet::new();
    let mut module_seen = false;
    let mut licensed = false;
    let mut has_script = false;
    let mut has_style = false;
    let mut replacements: Vec<(usize, usize, String, String)> = Vec::new();
    for (i, tag) in tags.iter().enumerate() {
        if tag.closing {
            continue;
        }
        if let Some(style) = tag.attr("style") {
            css_assets(&mut paths, entry, &style.value);
        }
        let body = || tags.get(i + 1).map_or("", |close| &html[tag.end..close.start]);
        if tag.name == "style" {
            css_assets(&mut paths, entry, body());
        }
        if tag.name != "script" {
            for attr in &tag.attrs {
                if matches!(attr.name.as_str(), "src" | "poster")
                    || (matches!(tag.name.as_str(), "image" | "use") && matches!(attr.name.as_str(), "href" | "xlink:href"))
                    || (tag.name == "object" && attr.name == "data")
                    || (tag.name == "link" && attr.name == "href" && tag.attr("rel").is_some_and(|r| r.value.eq_ignore_ascii_case("icon")))
                {
                    unbundled(&mut paths, entry, &attr.value);
                } else if attr.name == "srcset" {
                    // A data URL can contain commas. Only commas after the URL end a candidate.
                    let mut candidates = attr.value.as_str();
                    while !candidates.is_empty() {
                        let value = candidates.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
                        let end = value.find(|c: char| c.is_ascii_whitespace()).unwrap_or(value.len());
                        let url = &value[..end];
                        unbundled(&mut paths, entry, url.trim_end_matches(','));
                        candidates = if url.ends_with(',') { &value[end..] } else { value[end..].split_once(',').map_or("", |(_, rest)| rest) };
                    }
                }
            }
        }
        if tag.name == "link" && tag.attr("rel").is_some_and(|a| a.value.eq_ignore_ascii_case("stylesheet")) {
            let Some(href) = tag.attr("href") else { continue };
            if is_external(&href.value) {
                continue;
            }
            let Some(path) = local_path(entry, href.value.trim()) else {
                unbundled(&mut paths, entry, &href.value);
                continue;
            };
            let Some(file) = files.get(&path) else {
                paths.insert(path);
                continue;
            };
            if file.content.to_ascii_lowercase().contains("</style") {
                return Err(crate::common::fail(
                    designllm_contracts::ErrorCode::UnsafeRoundtrip,
                    "WEB_INLINE_UNSAFE",
                    format!("{path} contains a closing style tag and cannot be inlined"),
                ));
            }
            has_style = true;
            css_assets(&mut paths, &path, &file.content);
            let media = tag.attr("media").map(|a| format!(" {}", &html[a.nstart..a.end])).unwrap_or_default();
            replacements.push((tag.start, tag.end, format!("<style{media}>\n{}</style>", file.content), path));
        } else if tag.name == "script" {
            let module = tag.attr("type").is_some_and(|a| a.value.trim().eq_ignore_ascii_case("module"));
            module_seen |= module && tag.attr("async").is_none();
            let Some(src) = tag.attr("src") else {
                if (module || is_classic_script(tag)) && imports_relative_path(body()) {
                    return Err(inline_error("WEB_INLINE_IMPORT", format!("Inline script in {entry} imports a relative path")));
                }
                continue;
            };
            if is_external(&src.value) {
                continue;
            }
            let Some(path) = local_path(entry, src.value.trim()) else {
                unbundled(&mut paths, entry, &src.value);
                continue;
            };
            let Some(file) = files.get(&path) else {
                paths.insert(path);
                continue;
            };
            let close = tags
                .get(i + 1)
                .filter(|t| t.closing && t.name == "script")
                .ok_or_else(|| unsupported("WEB_HTML_UNSUPPORTED", "script element without a closing tag"))?;
            if file.content.to_ascii_lowercase().contains("</script") {
                return Err(crate::common::fail(
                    designllm_contracts::ErrorCode::UnsafeRoundtrip,
                    "WEB_INLINE_UNSAFE",
                    format!("{path} contains a closing script tag and cannot be inlined"),
                ));
            }
            has_script = true;
            if (module || is_classic_script(tag)) && imports_relative_path(&file.content) {
                return Err(inline_error("WEB_INLINE_IMPORT", format!("Script {path} imports a relative path")));
            }
            let attrs = kept_attrs(html, tag, &["src", "integrity", "crossorigin", "charset", "fetchpriority"]);
            let notice = if !licensed && (file.content == super::ANIME_BUNDLE || path.rsplit('/').next() == Some("anime.umd.min.js")) {
                licensed = true;
                format!("/*\n{}\n*/\n", super::ANIME_LICENSE)
            } else {
                String::new()
            };
            let script = format!("<script{attrs}>\n{notice}{}</script>", file.content);
            // `async` wins over `defer`: such a script never waited for the page.
            let waits = tag.attr("defer").is_some() && tag.attr("async").is_none() && is_classic_script(tag);
            if waits && module_seen && tag.attr("nomodule").is_none() {
                return Err(inline_error("WEB_INLINE_ORDER", format!("Inlining deferred script {path} would run it before an earlier module")));
            }
            if waits && close.end <= body_end {
                deferred.push_str(&script);
                deferred.push('\n');
                replacements.push((tag.start, close.end, String::new(), path));
            } else {
                replacements.push((tag.start, close.end, script, path));
            }
        }
    }
    if !paths.is_empty() {
        return Err(inline_error("WEB_INLINE_ASSET", format!("Unbundled local files: {}", paths.into_iter().collect::<Vec<_>>().join(", "))));
    }
    for meta in tags.iter().filter(|t| t.name == "meta" && t.attr("http-equiv").is_some_and(|a| a.value.trim().eq_ignore_ascii_case("content-security-policy"))) {
        let Some(content) = meta.attr("content") else { continue };
        for (kind, changed) in [("script", has_script), ("style", has_style)] {
            if changed && blocks_inline(&content.value, kind) {
                return Err(inline_error("WEB_INLINE_CSP", format!("Page Content-Security-Policy may block inline {kind}")));
            }
        }
    }
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0usize;
    let mut inlined = Vec::new();
    for (start, end, text, path) in replacements {
        if !deferred.is_empty() && start >= body_end {
            out.push_str(&html[cursor..body_end]);
            out.push_str(&std::mem::take(&mut deferred));
            cursor = body_end;
        }
        out.push_str(&html[cursor..start]);
        out.push_str(&text);
        cursor = end;
        inlined.push(path);
    }
    if !deferred.is_empty() {
        out.push_str(&html[cursor..body_end]);
        out.push_str(&deferred);
        cursor = body_end;
    }
    out.push_str(&html[cursor..]);
    Ok(Inlined { html: out, inlined })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapped_text_replaces_the_whole_plain_text_and_escapes_markup() {
        let html = "<html><h1 data-dlm-map=\"title\">Old</h1></html>";
        let out = mapped_edit(html, "title", &Property::Text, "A < B & C").unwrap();
        assert_eq!(out, "<html><h1 data-dlm-map=\"title\">A &lt; B &amp; C</h1></html>");
    }

    #[test]
    fn mapped_attribute_replaces_the_value_with_escaping() {
        let html = "<a data-dlm-map=\"link\" href=\"old.html\">go</a>";
        let out = mapped_edit(html, "link", &Property::Attr("href".into()), "new\"x.html").unwrap();
        assert_eq!(out, "<a data-dlm-map=\"link\" href=\"new&quot;x.html\">go</a>");
    }

    #[test]
    fn duplicate_and_nested_mappings_are_refused() {
        let dup = "<p data-dlm-map=\"x\">a</p><p data-dlm-map=\"x\">b</p>";
        assert_eq!(mapped_edit(dup, "x", &Property::Text, "c").unwrap_err().code, designllm_contracts::ErrorCode::InvalidArgument);
        let nested = "<div data-dlm-map=\"x\"><b>bold</b></div>";
        assert_eq!(mapped_edit(nested, "x", &Property::Text, "c").unwrap_err().diagnostics[0].code, "WEB_MAP_CHILDREN");
    }

    #[test]
    fn mapping_inside_comment_or_script_is_ignored() {
        let html = "<!-- <p data-dlm-map=\"z\">a</p> --><script>var s = '<p data-dlm-map=\"z\">';</script>";
        assert_eq!(
            mapped_edit(html, "z", &Property::Text, "b").unwrap_err().code,
            designllm_contracts::ErrorCode::NotFound
        );
    }

    #[test]
    fn quoted_greater_than_in_attribute_does_not_end_the_tag() {
        let html = "<p title=\"a > b\" data-dlm-map=\"q\">x</p>";
        assert_eq!(mapped_edit(html, "q", &Property::Text, "y").unwrap(), "<p title=\"a > b\" data-dlm-map=\"q\">y</p>");
    }

    #[test]
    fn local_paths_resolve_relative_to_the_entry_and_stay_inside_the_project() {
        assert_eq!(local_path("index.html", "styles.css").as_deref(), Some("styles.css"));
        assert_eq!(local_path("site/index.html", "../shared/a.css").as_deref(), Some("shared/a.css"));
        assert_eq!(local_path("index.html", "../escape.css"), None);
        assert_eq!(local_path("index.html", "https://cdn.example/x.css"), None);
    }

    #[test]
    fn stylesheet_and_script_are_inlined_only_when_local_and_safe() {
        let mut files = BTreeMap::new();
        files.insert("app.js".to_string(), WebFile { content: "console.log(1);".into(), sha256: String::new() });
        files.insert("style.css".to_string(), WebFile { content: "p{color:red}".into(), sha256: String::new() });
        let html = "<head><link rel=\"stylesheet\" href=\"style.css\"></head><body><script src=\"app.js\"></script></body>";
        let out = inline_local("index.html", html, &files).unwrap();
        assert!(out.html.contains("<style>\np{color:red}</style>"));
        assert!(out.html.contains("<script>\nconsole.log(1);</script>"));
        assert_eq!(out.inlined, vec!["style.css".to_string(), "app.js".to_string()]);
    }

    fn project(files: &[(&str, &str)]) -> BTreeMap<String, WebFile> {
        files.iter().map(|(path, content)| (path.to_string(), WebFile { content: (*content).into(), sha256: String::new() })).collect()
    }

    #[test]
    fn inlined_scripts_keep_module_defer_and_other_attributes_but_not_those_of_the_file() {
        let files = project(&[("app.js", "export {};"), ("lib.js", "let a;"), ("print.css", "p{}")]);
        let html = "<head><link rel=\"stylesheet\" media=\"print\" href=\"print.css\"></head><body>\
            <script defer id='lib' data-x=\"a > b\" integrity=\"sha256-x\" src=lib.js></script>\
            <script type=\"module\" src=\"./app.js\" crossorigin></script>\
            <script nomodule src=\"lib.js\"></script></body>";
        let out = inline_local("index.html", html, &files).unwrap();
        assert!(out.html.contains("<script type=\"module\">\nexport {};</script>"), "{}", out.html);
        assert!(out.html.contains("<script defer id='lib' data-x=\"a > b\">\nlet a;</script>"), "{}", out.html);
        assert!(out.html.contains("<script nomodule>\nlet a;</script>"), "{}", out.html);
        assert!(out.html.contains("<style media=\"print\">\np{}</style>"), "{}", out.html);
        assert!(!out.html.contains("src=") && !out.html.contains("integrity") && !out.html.contains("crossorigin"), "{}", out.html);
        assert_eq!(out.inlined, ["print.css", "lib.js", "app.js", "lib.js"]);
    }

    #[test]
    fn deferred_classic_scripts_run_after_the_page_and_in_their_order() {
        let files = project(&[("a.js", "a()"), ("b.js", "b()"), ("m.js", "m()"), ("now.js", "now()"), ("any.js", "any()")]);
        let html = "<html><head><script defer src=\"a.js\"></script><script src=\"now.js\"></script><script defer type=\"text/javascript\" src=\"b.js\"></script>\
            <script type=\"module\" defer src=\"m.js\"></script><script async defer src=\"any.js\"></script></head>\
            <body><main id=\"m\"></main><script>inline()</script></body></html>";
        let out = inline_local("index.html", html, &files).unwrap().html;
        let at = |text: &str| out.find(text).unwrap_or_else(|| panic!("{text}: {out}"));
        assert!(at("now()") < at("m()") && at("m()") < at("any()") && at("any()") < at("<main"), "the others stay in place: {out}");
        assert!(at("inline()") < at("a()\n".trim_end()) && at("<main") < at("\na()") && at("\na()") < at("\nb()") && at("\nb()") < at("</body>"), "{out}");
        assert_eq!(out.matches("<script").count(), 6, "{out}");

        // Without a body end tag the script goes to the end; one that already stands after the body stays where it is.
        let open = inline_local("index.html", "<script defer src=\"a.js\"></script><p>x</p>", &files).unwrap().html;
        assert_eq!(open, "<p>x</p><script defer>\na()</script>\n");
        let after = inline_local("index.html", "<script defer src=\"a.js\"></script><body><p>x</p></body><script defer src=\"b.js\"></script>", &files).unwrap().html;
        assert_eq!(after, "<body><p>x</p><script defer>\na()</script>\n</body><script defer>\nb()</script>");
    }

    #[test]
    fn an_inlined_module_with_a_relative_import_is_named() {
        for (script, broken) in [
            ("import { a } from './a.js';", true), ("import \"../a.js\"", true), ("export * from\"./a.js\"", true), ("await import( './a.js' )", true),
            ("// import './absent.js'", false), ("/* import './absent.js' */", false),
            (r#"const sample = "import './absent.js'";"#, false),
            ("import /* chunk */ ('./real.js')", true),
            ("const from = './a.js'; load(\"./a.js\");", false), ("reimport('./a.js')", false), ("import x from 'https://example.com/x.js'", false),
        ] {
            let files = project(&[("m.js", script)]);
            let out = inline_local("index.html", "<body><script type=module src=m.js></script></body>", &files);
            assert_eq!(out.is_err(), broken, "{script}");
            if broken { assert_eq!(out.unwrap_err().diagnostics[0].code, "WEB_INLINE_IMPORT"); }
        }
    }

    #[test]
    fn standalone_refuses_unbundled_assets_mixed_order_and_incompatible_policies() {
        let files = project(&[("css/main.css", "body{background:URL('../art/icon.svg')}"),
            ("a.js", "a()"), ("m.js", "m()"), ("style.css", "/*url(ignore)*/p{background:url(data:image/svg+xml,foo)}")]);
        let bad = |html: &str| {
            let err = inline_local("index.html", html, &files).unwrap_err();
            assert!(err.message.contains("ZIP") && err.diagnostics[0].blocking);
            err
        };
        let err = bad("<img src='photo.svg?v=1'><link rel=stylesheet href=css/main.css><style>b{background:url(x.png)}</style>");
        for path in ["art/icon.svg", "photo.svg", "x.png"] { assert!(err.message.contains(path), "{err:?}"); }
        assert_eq!(bad("<script type=module src=m.js></script><script defer src=a.js></script>").diagnostics[0].code, "WEB_INLINE_ORDER");
        let images = bad("<picture><source srcset='icons/1.svg 1x, icons/2.svg 2x'></picture>");
        assert!(images.message.contains("icons/1.svg") && images.message.contains("icons/2.svg"));
        assert_eq!(bad("<script>import('./b.js')</script>").diagnostics[0].code, "WEB_INLINE_IMPORT");
        assert_eq!(bad("<script type=module>import './m.js'</script>").diagnostics[0].code, "WEB_INLINE_IMPORT");
        for (policy, tag) in [("script-src 'self'", "<script defer src=a.js></script>"),
            ("default-src 'self'", "<link rel=stylesheet href=style.css>")] {
            assert_eq!(bad(&format!(r#"<meta http-equiv="Content-Security-Policy" content="{policy}">{tag}"#)).diagnostics[0].code, "WEB_INLINE_CSP");
        }
        let policy = r#"<meta http-equiv="Content-Security-Policy" content="script-src 'self'">"#;
        let out = inline_local("index.html", &format!("{policy}<link rel=stylesheet href=style.css>"), &files).unwrap();
        assert!(out.html.starts_with(policy));
    }

    #[test]
    fn a_missing_attribute_is_inserted_after_the_name_quoted_and_escaped() {
        let html = "<p data-dlm-map=\"m\">x</p>";
        let out = mapped_edit(html, "m", &Property::Attr("alt".into()), "a \"b\" <c>").unwrap();
        assert_eq!(out, "<p alt=\"a &quot;b&quot; &lt;c&gt;\" data-dlm-map=\"m\">x</p>");
    }

    #[test]
    fn a_value_written_into_a_new_attribute_cannot_add_another_one() {
        let html = "<p data-dlm-map=\"m\">x</p>";
        let out = mapped_edit(html, "m", &Property::Attr("title".into()), "a\" onclick=\"alert(1)").unwrap();
        let tags = tokenize(&out).unwrap();
        assert!(tags[0].attr("onclick").is_none(), "no handler: {out}");
        assert_eq!(tags[0].attr("title").unwrap().value, "a&quot; onclick=&quot;alert(1)");
    }

    #[test]
    fn event_handlers_and_the_other_refused_names_are_refused_whether_or_not_the_element_has_them() {
        let with = "<p data-dlm-map=\"m\" onclick=\"a()\" srcdoc=\"x\" http-equiv=\"refresh\">x</p>";
        let without = "<p data-dlm-map=\"m\">x</p>";
        for html in [with, without] {
            for name in ["onclick", "onload", "on", "srcdoc", "http-equiv", "attributename"] {
                let refused = mapped_edit(html, "m", &Property::Attr(name.into()), "x").unwrap_err();
                assert_eq!(refused.diagnostics[0].code, WEB_ATTR_FORBIDDEN, "{name} in {html}");
            }
        }
    }

    #[test]
    fn a_name_that_could_break_the_tag_or_is_not_lowercase_is_refused() {
        let html = "<p data-dlm-map=\"m\">x</p>";
        for name in ["", "a b", "a\tb", "a\"b", "a'b", "a=b", "a>b", "a<b", "a/b", "xlink:href", "ALT", "a\u{0}b"] {
            let refused = mapped_edit(html, "m", &Property::Attr(name.into()), "x").unwrap_err();
            assert_eq!(refused.diagnostics[0].code, "WEB_PROPERTY", "{name:?}");
        }
        assert_eq!(mapped_edit(html, "m", &Property::Attr("data-x_1".into()), "y").unwrap(), "<p data-x_1=\"y\" data-dlm-map=\"m\">x</p>");
    }
}
