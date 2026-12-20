//! Span-accurate view of one WordprocessingML part.
//!
//! The parser reads element structure through roxmltree. Every byte edit uses absolute offsets
//! into the original part, so unknown XML that is not changed is copied verbatim.

use std::ops::Range;

use designllm_contracts::{sha256, DltError, DltResult, ErrorCode};
use designllm_package::xml::{self as bx, Splice};
use roxmltree::{Document, Node};

pub use designllm_package::opc::{NS_A, NS_MC, NS_OFFICE_RELATIONSHIPS as NS_R};

pub const NS_W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
pub const NS_WP: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
pub const NS_PIC: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
pub const NS_W14: &str = "http://schemas.microsoft.com/office/word/2010/wordml";
pub const NS_W15: &str = "http://schemas.microsoft.com/office/word/2012/wordml";
pub const NS_M: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";

/// Canonical prefix used when the engine writes an element of this namespace.
pub fn canonical_prefix(uri: &str) -> Option<&'static str> {
    Some(match uri {
        NS_W => "w",
        NS_R => "r",
        NS_WP => "wp",
        NS_A => "a",
        NS_PIC => "pic",
        NS_MC => "mc",
        NS_W14 => "w14",
        NS_W15 => "w15",
        NS_M => "m",
        _ => return None,
    })
}

/// Stable element key: `w:p` for known namespaces, `{uri}local` otherwise.
pub fn qkey(node: Node<'_, '_>) -> String {
    let name = node.tag_name();
    let ns = name.namespace().unwrap_or("");
    match canonical_prefix(ns) {
        Some(prefix) => format!("{prefix}:{}", name.name()),
        None => format!("{{{ns}}}{}", name.name()),
    }
}

pub fn is_w(node: Node<'_, '_>, local: &str) -> bool {
    node.is_element() && node.tag_name().namespace() == Some(NS_W) && node.tag_name().name() == local
}

pub fn is_ns(node: Node<'_, '_>, ns: &str, local: &str) -> bool {
    node.is_element() && node.tag_name().namespace() == Some(ns) && node.tag_name().name() == local
}

pub fn w_attr<'a>(node: Node<'a, '_>, local: &str) -> Option<&'a str> {
    node.attribute((NS_W, local))
}

/// Element children, in document order.
pub fn elements<'a, 'i>(node: Node<'a, 'i>) -> Vec<Node<'a, 'i>> {
    node.children().filter(|c| c.is_element()).collect()
}

/// Navigates a path of element-child indices from `root`.
pub fn node_at<'a, 'i>(root: Node<'a, 'i>, path: &[usize]) -> Option<Node<'a, 'i>> {
    let mut current = root;
    for &index in path {
        current = *elements(current).get(index)?;
    }
    Some(current)
}

/// Concatenated text of all `w:t` descendants.
pub fn w_text(node: Node<'_, '_>) -> String {
    node.descendants().filter(|n| is_w(*n, "t")).filter_map(|n| n.text()).collect()
}

/// A parsed part: the roxmltree document plus the absolute offset of its text inside `bytes`.
pub struct Tree<'a> {
    pub bytes: &'a [u8],
    pub offset: usize,
    pub doc: Document<'a>,
}

impl<'a> Tree<'a> {
    pub fn parse(bytes: &'a [u8]) -> DltResult<Self> {
        let (text, offset) = bx::text_and_offset(bytes)?;
        let doc = Document::parse(text).map_err(|e| malformed(format!("malformed XML: {e}")))?;
        Ok(Self { bytes, offset, doc })
    }

    pub fn root(&self) -> Node<'_, '_> {
        self.doc.root_element()
    }

    /// Absolute byte range of an element.
    pub fn span(&self, node: Node<'_, '_>) -> Range<usize> {
        let r = node.range();
        (r.start + self.offset)..(r.end + self.offset)
    }

    pub fn raw(&self, range: &Range<usize>) -> &'a [u8] {
        &self.bytes[range.clone()]
    }

    /// Absolute range of the start tag (from `<` through `>`).
    pub fn start_tag(&self, element: &Range<usize>) -> DltResult<Range<usize>> {
        let end = bx::start_tag_end(self.bytes, element.start)?;
        Ok(element.start..end)
    }

    pub fn is_self_closing(&self, element: &Range<usize>) -> DltResult<bool> {
        bx::is_self_closing(self.bytes, element)
    }

    /// Element child keys and absolute spans, in document order (text and comments excluded).
    pub fn child_spans(&self, node: Node<'_, '_>) -> Vec<(String, Range<usize>)> {
        elements(node).into_iter().map(|c| (qkey(c), self.span(c))).collect()
    }
}

/// Malformed input is an invalid argument for the caller, not an internal failure.
pub fn malformed(message: impl Into<String>) -> DltError {
    DltError::new(ErrorCode::InvalidArgument, message.into())
}

/// A [`malformed`] XML error of opening, named by its part (record 401): the first part of the package, the main document
/// part first, that [`Tree::parse`] refuses with the same message. Word 16 refuses a package whose main document part is not
/// well-formed, also when asked to repair it, and opens one with another such part (styles, settings, theme) only by repairing
/// it (tests/word-oracle/malformed_part_cases.py). Any other error, or one that no part reproduces, comes back unchanged.
pub(crate) fn name_malformed_part(error: DltError, package_bytes: &[u8]) -> DltError {
    let Some(detail) = error.message.strip_prefix("malformed XML: ") else { return error };
    let Ok(package) = designllm_package::Package::open(package_bytes) else { return error };
    let main = crate::write::main_document_part(&package).ok();
    let mut names = package.names();
    names.sort_by_key(|name| Some(name) != main.as_ref());
    for name in names {
        let Ok(bytes) = package.part(&name) else { continue };
        if !matches!(Tree::parse(bytes), Err(e) if e.message == error.message) {
            continue;
        }
        let word = if Some(&name) == main.as_ref() {
            "Word does not open it either, even when asked to repair it"
        } else {
            "Word opens it only by repairing it"
        };
        let message = format!("the document cannot be opened: its part {name} is not well-formed XML ({detail}); {word}");
        return designllm_package::package::error(ErrorCode::InvalidArgument, designllm_package::package::DIAG_MALFORMED, message);
    }
    error
}

/// A part that is not well-formed XML read as Word 16 repairs it (OpenAndRepair, record 403; malformed_part_cases.py `kept`): an
/// attribute written twice keeps its first value, and at any other error the part ends before the tag in error with its open elements
/// closed, so everything well-formed before it is kept. `None` when nothing is left (an error in the root's start tag) or the part is
/// well-formed already.
pub(crate) fn repaired(bytes: &[u8]) -> Option<Vec<u8>> {
    use std::hash::{Hash, Hasher};
    // Every reader opens the package again; a part found well-formed once is not parsed again (keyed by a hash of its bytes).
    static WELL_FORMED: std::sync::Mutex<Option<std::collections::HashSet<u64>>> = std::sync::Mutex::new(None);
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    let key = hasher.finish();
    if WELL_FORMED.lock().ok().is_some_and(|set| set.as_ref().is_some_and(|set| set.contains(&key))) {
        return None;
    }
    let (text, _) = bx::text_and_offset(bytes).ok()?;
    if Document::parse(text).is_ok() {
        if let Ok(mut set) = WELL_FORMED.lock() {
            let set = set.get_or_insert_with(Default::default);
            if set.len() > 4096 {
                set.clear();
            }
            set.insert(key);
        }
        return None;
    }
    let mut text = text.to_string();
    for _ in 0..64 {
        let error = match Document::parse(&text) {
            Ok(_) => return Some(text.into_bytes()),
            Err(e) => e,
        };
        let at = byte_offset(&text, error.pos());
        let tag_start = text[..(at + 1).min(text.len())].rfind('<')?;
        match error {
            roxmltree::Error::DuplicatedAttribute(..) | roxmltree::Error::DuplicatedNamespace(..) => {
                let end = tag_start + tag_end(&text[tag_start..])?;
                let tag = without_repeated_attributes(&text[tag_start..end]);
                if tag == text[tag_start..end] {
                    return None;
                }
                text.replace_range(tag_start..end, &tag);
            }
            _ => {
                let mut prefix = text[..tag_start].to_string();
                let open = open_elements(&prefix);
                if open.is_empty() {
                    return None;
                }
                for name in open.iter().rev() {
                    prefix.push_str(&format!("</{name}>"));
                }
                if prefix == text {
                    return None;
                }
                text = prefix;
            }
        }
    }
    None
}

/// The byte offset of a roxmltree position (1-based row and column in characters).
fn byte_offset(text: &str, pos: roxmltree::TextPos) -> usize {
    let mut offset = 0;
    for (row, line) in text.split_inclusive('\n').enumerate() {
        if row + 1 == pos.row as usize {
            return offset + line.char_indices().nth((pos.col as usize).saturating_sub(1)).map(|(i, _)| i).unwrap_or(line.len());
        }
        offset += line.len();
    }
    text.len()
}

/// The length of the tag that starts `text` (through its `>`), quotes respected.
fn tag_end(text: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in text.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), _) if c == q => quote = None,
            (None, '>') => return Some(i + 1),
            _ => {}
        }
    }
    None
}

/// A start tag with each attribute name kept at its first occurrence.
fn without_repeated_attributes(tag: &str) -> String {
    let mut out = String::new();
    let mut seen = std::collections::BTreeSet::new();
    let bytes: Vec<char> = tag.chars().collect();
    let mut i = 0;
    // The element name.
    while i < bytes.len() && !bytes[i].is_whitespace() && bytes[i] != '>' && !(bytes[i] == '/' && i > 1) {
        out.push(bytes[i]);
        i += 1;
    }
    while i < bytes.len() {
        let ws_start = i;
        while i < bytes.len() && bytes[i].is_whitespace() {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len() && bytes[i] != '=' && !bytes[i].is_whitespace() && bytes[i] != '>' && bytes[i] != '/' {
            i += 1;
        }
        let name: String = bytes[name_start..i].iter().collect();
        if name.is_empty() {
            out.extend(&bytes[ws_start..]);
            break;
        }
        while i < bytes.len() && (bytes[i].is_whitespace() || bytes[i] == '=') {
            i += 1;
        }
        if i < bytes.len() && (bytes[i] == '"' || bytes[i] == '\'') {
            let q = bytes[i];
            i += 1;
            while i < bytes.len() && bytes[i] != q {
                i += 1;
            }
            i += 1;
        }
        if seen.insert(name) {
            out.extend(&bytes[ws_start..i.min(bytes.len())]);
        }
    }
    out
}

/// The names of the elements open at the end of `prefix` (start tags without their end tag), outermost first.
fn open_elements(prefix: &str) -> Vec<String> {
    let mut open: Vec<String> = Vec::new();
    let mut rest = prefix;
    while let Some(lt) = rest.find('<') {
        rest = &rest[lt..];
        let skip = |end: &str, r: &str| r.find(end).map(|i| i + end.len()).unwrap_or(r.len());
        let n = if rest.starts_with("<?") {
            skip("?>", rest)
        } else if rest.starts_with("<!--") {
            skip("-->", rest)
        } else if rest.starts_with("<![CDATA[") {
            skip("]]>", rest)
        } else if rest.starts_with("<!") {
            skip(">", rest)
        } else {
            let Some(end) = tag_end(rest) else { break };
            let tag = &rest[..end];
            if let Some(name) = tag.strip_prefix("</") {
                let name = name.trim_end_matches('>').trim();
                if let Some(k) = open.iter().rposition(|o| o == name) {
                    open.truncate(k);
                }
            } else if !tag.ends_with("/>") {
                let name: String = tag[1..].chars().take_while(|c| !c.is_whitespace() && *c != '>' && *c != '/').collect();
                open.push(name);
            }
            end
        };
        rest = &rest[n.min(rest.len())..];
    }
    open
}

/// SHA-256 hex of the bytes of an element.
pub fn span_sha(bytes: &[u8], range: &Range<usize>) -> String {
    sha256(&bytes[range.clone()])
}

/// Splices applied to a sub-range; `splices` use absolute offsets inside `range`.
pub fn apply_local(bytes: &[u8], range: &Range<usize>, splices: Vec<Splice>) -> DltResult<Vec<u8>> {
    let relative: Vec<Splice> = splices
        .into_iter()
        .map(|s| Splice { range: (s.range.start - range.start)..(s.range.end - range.start), replacement: s.replacement })
        .collect();
    bx::apply(&bytes[range.clone()], relative)
}

/// One attribute of a start tag, with its raw (still escaped) value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attr {
    pub name: String,
    pub raw_value: String,
    pub quote: char,
}

/// Editable view of a start tag. Unknown attributes keep their raw text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartTag {
    pub name: String,
    pub attrs: Vec<Attr>,
    pub self_closing: bool,
}

impl StartTag {
    /// Parses a complete start tag (`<name ...>` or `<name .../>`).
    pub fn parse(raw: &[u8]) -> DltResult<Self> {
        let text = std::str::from_utf8(raw).map_err(|e| malformed(format!("start tag is not UTF-8: {e}")))?;
        if !text.starts_with('<') {
            return Err(malformed("start tag does not begin with '<'"));
        }
        let body = &text[1..];
        let name_end = body.find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>').unwrap_or(body.len());
        let name = body[..name_end].to_string();
        let mut rest = &body[name_end..];
        let mut attrs = Vec::new();
        let mut self_closing = false;
        loop {
            rest = rest.trim_start();
            if rest.starts_with("/>") {
                self_closing = true;
                break;
            }
            if rest.starts_with('>') {
                break;
            }
            let eq = rest.find('=').ok_or_else(|| malformed("attribute without '='"))?;
            let attr_name = rest[..eq].trim().to_string();
            rest = rest[eq + 1..].trim_start();
            let quote = rest.chars().next().ok_or_else(|| malformed("attribute without value"))?;
            if quote != '"' && quote != '\'' {
                return Err(malformed("unquoted attribute value"));
            }
            let close = rest[1..].find(quote).ok_or_else(|| malformed("unterminated attribute value"))?;
            let raw_value = rest[1..1 + close].to_string();
            attrs.push(Attr { name: attr_name, raw_value, quote });
            rest = &rest[1 + close + 1..];
        }
        Ok(Self { name, attrs, self_closing })
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|a| a.name == name).map(|a| a.raw_value.as_str())
    }

    /// Sets an attribute. `value` is unescaped text; it is escaped here.
    pub fn set(&mut self, name: &str, value: &str) -> DltResult<()> {
        let escaped = bx::escape_attr(value)?;
        match self.attrs.iter_mut().find(|a| a.name == name) {
            Some(attr) => attr.raw_value = escaped,
            None => self.attrs.push(Attr { name: name.to_string(), raw_value: escaped, quote: '"' }),
        }
        Ok(())
    }

    pub fn remove(&mut self, name: &str) {
        self.attrs.retain(|a| a.name != name);
    }

    pub fn render(&self) -> String {
        let mut out = String::from("<");
        out.push_str(&self.name);
        for attr in &self.attrs {
            out.push(' ');
            out.push_str(&attr.name);
            out.push('=');
            out.push(attr.quote);
            out.push_str(&attr.raw_value);
            out.push(attr.quote);
        }
        out.push_str(if self.self_closing { "/>" } else { ">" });
        out
    }
}

/// A child element of a rebuilt element.
#[derive(Clone, Debug)]
pub struct Part {
    pub key: String,
    /// Schema rank for known children. Unknown children use `u32::MAX` and keep their position.
    pub rank: u32,
    pub bytes: Vec<u8>,
}

/// Collects the children of `node` as raw parts. `rank_of` maps a key to its schema rank.
pub fn parts_of(tree: &Tree<'_>, node: Node<'_, '_>, rank_of: fn(&str) -> Option<u32>) -> Vec<Part> {
    tree.child_spans(node)
        .into_iter()
        .map(|(key, range)| Part {
            rank: rank_of(&key).unwrap_or(u32::MAX),
            bytes: tree.raw(&range).to_vec(),
            key,
        })
        .collect()
}

/// Sets a known child. The first existing child with this key is replaced in place and any further
/// duplicates are dropped. A missing child is inserted before the first known child whose rank is
/// greater, or else right after the last known child, so it stays ahead of the extension children
/// (`w14:*`, `mc:AlternateContent`) that end the list. Unknown children never move.
pub fn set_part(parts: &mut Vec<Part>, key: &str, rank: u32, bytes: Vec<u8>) {
    let mut pending = Some(bytes);
    let mut out: Vec<Part> = Vec::with_capacity(parts.len() + 1);
    for part in parts.drain(..) {
        if part.key == key {
            if let Some(b) = pending.take() {
                out.push(Part { key: key.to_string(), rank, bytes: b });
            }
        } else {
            out.push(part);
        }
    }
    if let Some(b) = pending {
        let known = |p: &Part| p.rank != u32::MAX;
        let position = out
            .iter()
            .position(|p| known(p) && p.rank > rank)
            .unwrap_or_else(|| out.iter().rposition(known).map_or(0, |last| last + 1));
        out.insert(position, Part { key: key.to_string(), rank, bytes: b });
    }
    *parts = out;
}

pub fn remove_part(parts: &mut Vec<Part>, key: &str) {
    parts.retain(|p| p.key != key);
}

pub fn has_part(parts: &[Part], key: &str) -> bool {
    parts.iter().any(|p| p.key == key)
}

/// Applies attribute edits to a child's start tag, keeping its content verbatim.
/// `None` removes the attribute; `Some(value)` sets it (value is unescaped text).
pub fn patch_part_attrs(part: &mut Part, edits: &[(&str, Option<String>)]) -> DltResult<()> {
    let start_end = start_tag_len(&part.bytes)?;
    let mut tag = StartTag::parse(&part.bytes[..start_end])?;
    for (name, value) in edits {
        match value {
            Some(v) => tag.set(name, v)?,
            None => tag.remove(name),
        }
    }
    let mut out = tag.render().into_bytes();
    out.extend_from_slice(&part.bytes[start_end..]);
    part.bytes = out;
    Ok(())
}

/// Length of the start tag at the beginning of `bytes`.
pub fn start_tag_len(bytes: &[u8]) -> DltResult<usize> {
    let mut quote: Option<u8> = None;
    for (i, &b) in bytes.iter().enumerate() {
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'>' => return Ok(i + 1),
                _ => {}
            },
        }
    }
    Err(malformed("unterminated start tag"))
}

/// Builds an element from its start tag (`<name ...>` or `<name .../>`) and parts. The end tag uses
/// `end_name`. An element with no parts that was self-closing stays self-closing.
pub fn assemble(start_tag: &[u8], parts: &[Part], end_name: &str) -> Vec<u8> {
    let self_closing = start_tag.ends_with(b"/>");
    if parts.is_empty() && self_closing {
        return start_tag.to_vec();
    }
    let mut out = Vec::with_capacity(start_tag.len() + parts.iter().map(|p| p.bytes.len()).sum::<usize>() + 16);
    if self_closing {
        out.extend_from_slice(&start_tag[..start_tag.len() - 2]);
        out.push(b'>');
    } else {
        out.extend_from_slice(start_tag);
    }
    for part in parts {
        out.extend_from_slice(&part.bytes);
    }
    out.extend_from_slice(b"</");
    out.extend_from_slice(end_name.as_bytes());
    out.push(b'>');
    out
}

/// Qualified name of an element, read from the bytes at its start.
pub fn qname_at(bytes: &[u8], start: usize) -> DltResult<String> {
    bx::qname(bytes, start).map_err(|e| malformed(e.message))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The blank package with `part` replaced by `xml`.
    fn package_with_part(part: &str, xml: &str) -> Vec<u8> {
        let mut package = designllm_package::Package::open(&crate::template::blank_package(None, "Test").unwrap()).unwrap();
        package.set_part(part, xml.as_bytes().to_vec()).unwrap();
        package.encode().unwrap()
    }

    /// The error of opening `bytes` as the application does, and its diagnostic codes.
    fn open_error(bytes: &[u8]) -> (String, Vec<String>) {
        use designllm_contracts::{ArtifactKind, AssetStore, EngineAdapter, EngineContext, OpenInput};
        let product = crate::word_axes::Product::new();
        let assets = crate::word_axes::Assets::default();
        let asset = assets.put(bytes, crate::template::DOCX_MIME).unwrap();
        let ctx = EngineContext { assets: &assets, renderer: &product.renderer };
        let input = OpenInput { kind: ArtifactKind::Docx, title: "t".into(), asset };
        let error = crate::engine::DocxEngine.open(&input, &ctx).expect_err("a malformed part refuses the open");
        (error.message, error.diagnostics.into_iter().map(|d| d.code).collect())
    }

    /// The corpus files `lo_core__tdf165348_broken_package` (`w:val` twice) and `lo_import__math-malformed_xml` (`<m:t>` closed
    /// by `</m:sPre>`): Word 16 refuses both, with and without OpenAndRepair. A malformed styles part Word opens only by
    /// repairing it (tests/word-oracle/malformed_part_cases.py `word_styles__end`). Record 401.
    #[test]
    fn a_part_that_is_not_well_formed_refuses_the_open_with_its_name_and_what_word_does() {
        let w = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
        let dup = format!(r#"<w:document {w}><w:body><w:p><w:pPr><w:jc w:val="center" w:val="center"/></w:pPr></w:p></w:body></w:document>"#);
        let (message, codes) = open_error(&package_with_part("word/document.xml", &dup));
        assert_eq!(
            message,
            "the document cannot be opened: its part word/document.xml is not well-formed XML (attribute 'val' at 1:125 is already defined); Word does not open it either, even when asked to repair it"
        );
        assert_eq!(codes, ["PACKAGE_MALFORMED"]);

        let math = format!(
            r#"<w:document {w}><w:body><w:p><m:oMath xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math"><m:r><m:t>a</m:sPre></m:r></m:oMath></w:p></w:body></w:document>"#
        );
        let (message, _) = open_error(&package_with_part("word/document.xml", &math));
        assert!(message.starts_with("the document cannot be opened: its part word/document.xml is not well-formed XML (expected 'm:t' tag, not 'm:sPre'"), "{message}");

        let styles = format!(r#"<w:styles {w}><w:style w:type="paragraph" w:styleId="Normal"/></w:stylesX>"#);
        let (message, codes) = open_error(&package_with_part("word/styles.xml", &styles));
        assert!(message.starts_with("the document cannot be opened: its part word/styles.xml is not well-formed XML ("), "{message}");
        assert!(message.ends_with("; Word opens it only by repairing it"), "{message}");
        assert_eq!(codes, ["PACKAGE_MALFORMED"]);
    }

    #[test]
    fn a_part_that_is_not_well_formed_is_repaired_keeping_what_comes_before_the_error() {
        let end = r#"<?xml version="1.0"?><a:x xmlns:a="u"><a:p n="1"><a:t>one</a:t></a:p><a:p><a:t>two</a:t></a:p></a:xX>"#;
        let fixed = String::from_utf8(repaired(end.as_bytes()).unwrap()).unwrap();
        assert_eq!(fixed, r#"<?xml version="1.0"?><a:x xmlns:a="u"><a:p n="1"><a:t>one</a:t></a:p><a:p><a:t>two</a:t></a:p></a:x>"#);
        let cut = r#"<a:x xmlns:a="u"><a:p><a:t>one</a:t></a:p><a:p><a:t>two</a:q></a:p></a:x>"#;
        let fixed = String::from_utf8(repaired(cut.as_bytes()).unwrap()).unwrap();
        assert_eq!(fixed, r#"<a:x xmlns:a="u"><a:p><a:t>one</a:t></a:p><a:p><a:t>two</a:t></a:p></a:x>"#);
        let dup = r#"<a:x xmlns:a="u" xmlns:a="u"><a:p v="1" v="2"/></a:x>"#;
        let fixed = String::from_utf8(repaired(dup.as_bytes()).unwrap()).unwrap();
        assert_eq!(fixed, r#"<a:x xmlns:a="u"><a:p v="1"/></a:x>"#);
        assert_eq!(repaired(b"<a/>"), None);
    }

    /// malformed_part_cases.py `kept`: Word 16 opens a package whose numbering part's root end tag is misspelt, or whose footnotes part's
    /// end tag is, only by repairing it, and keeps the list ("1.") and the note ("Note text"). The product opened such a package but
    /// its layout failed with `malformed XML` (record 403).
    #[test]
    fn a_numbering_or_footnotes_part_that_is_not_well_formed_is_read_as_word_repairs_it() {
        use crate::composer_clip_tests::{package_with_parts, Part};
        use designllm_contracts::Primitive;
        let w = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main""#;
        let document = format!(
            r#"<w:document {w}><w:body><w:p><w:r><w:t>Body one</w:t></w:r><w:r><w:rPr><w:vertAlign w:val="superscript"/></w:rPr><w:footnoteReference w:id="1"/></w:r></w:p><w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Body three</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#
        );
        let numbering = format!(
            r#"<w:numbering {w}><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numberingX>"#
        );
        let footnotes = format!(
            r#"<w:footnotes {w}><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote><w:footnote w:id="1"><w:p><w:r><w:footnoteRef/></w:r><w:r><w:t xml:space="preserve"> Note text</w:t></w:r></w:p></w:footnote></w:footnotesX>"#
        );
        let ct = |t: &str| format!("application/vnd.openxmlformats-officedocument.wordprocessingml.{t}+xml");
        let parts = [
            Part { name: "word/numbering.xml", content_type: ct("numbering"), rel_type: "numbering", rel_id: "rIdNum", xml: numbering },
            Part { name: "word/footnotes.xml", content_type: ct("footnotes"), rel_type: "footnotes", rel_id: "rIdFn", xml: footnotes },
        ];
        let bytes = package_with_parts(&crate::template::blank_package(None, "Test").unwrap(), &document, &parts, None);
        let product = crate::word_axes::Product::new();
        let assets = crate::word_axes::Assets::default();
        let artifact = product.open(&bytes, &assets).unwrap();
        let repaired: Vec<&str> = artifact.diagnostics.iter().filter(|d| d.code == crate::diag::PART_REPAIRED).map(|d| d.message.as_str()).collect();
        assert_eq!(repaired.len(), 2, "{repaired:?}");
        let scene = product.layout(&artifact, &assets).expect("the repaired parts lay out");
        let texts: Vec<String> = scene.pages[0].primitives.iter().filter_map(|p| if let Primitive::Text { text, .. } = p { Some(text.clone()) } else { None }).collect();
        assert!(texts.iter().any(|t| t == "1."), "{texts:?}");
        assert!(texts.iter().any(|t| t.contains("Note text")), "{texts:?}");
        let saved = product.save(&artifact, &assets).expect("an unchanged save");
        let package = designllm_package::Package::open(&saved).unwrap();
        for part in ["word/numbering.xml", "word/footnotes.xml"] {
            assert!(Tree::parse(package.part(part).unwrap()).is_ok(), "{part} is written repaired");
        }
    }

    #[test]
    fn element_range_starts_at_the_tag_and_includes_the_end_tag() {
        let xml = b"<?xml version=\"1.0\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body><w:p><w:r/></w:p></w:body></w:document>";
        let tree = Tree::parse(xml).unwrap();
        let body = node_at(tree.root(), &[0]).unwrap();
        let span = tree.span(body);
        assert_eq!(&xml[span.clone()][..7], b"<w:body");
        assert!(xml[span].ends_with(b"</w:body>"));
    }

    #[test]
    fn start_tag_round_trips_and_edits_attributes() {
        let raw = b"<w:spacing w:before=\"120\" w:after='240' w:x=\"a&amp;b\"/>";
        let mut tag = StartTag::parse(raw).unwrap();
        assert!(tag.self_closing);
        assert_eq!(tag.get("w:after"), Some("240"));
        tag.set("w:before", "360").unwrap();
        tag.remove("w:after");
        tag.set("w:line", "240").unwrap();
        assert_eq!(tag.render(), "<w:spacing w:before=\"360\" w:x=\"a&amp;b\" w:line=\"240\"/>");
    }

    #[test]
    fn set_part_keeps_unknown_children_and_orders_known_ones() {
        let mut parts = vec![
            Part { key: "w:pStyle".into(), rank: 1, bytes: b"<w:pStyle w:val=\"A\"/>".to_vec() },
            Part { key: "x:ext".into(), rank: u32::MAX, bytes: b"<x:ext/>".to_vec() },
            Part { key: "w:jc".into(), rank: 27, bytes: b"<w:jc w:val=\"left\"/>".to_vec() },
        ];
        // spacing (rank 22) goes before jc (27); the unknown child keeps its place before jc.
        set_part(&mut parts, "w:spacing", 22, b"<w:spacing w:after=\"0\"/>".to_vec());
        let keys: Vec<&str> = parts.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(keys, vec!["w:pStyle", "x:ext", "w:spacing", "w:jc"]);
        set_part(&mut parts, "w:jc", 27, b"<w:jc w:val=\"center\"/>".to_vec());
        assert_eq!(parts.iter().filter(|p| p.key == "w:jc").count(), 1);
        remove_part(&mut parts, "w:pStyle");
        let out = assemble(b"<w:pPr>", &parts, "w:pPr");
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "<w:pPr><x:ext/><w:spacing w:after=\"0\"/><w:jc w:val=\"center\"/></w:pPr>"
        );
    }

    #[test]
    fn a_new_child_goes_before_trailing_extensions_and_revision_records() {
        let rank = |key: &str| crate::props::rpr_rank(key).unwrap();
        let part = |key: &str, rank: u32| Part { key: key.into(), rank, bytes: format!("<{key}/>").into_bytes() };
        let keys = |parts: &[Part]| parts.iter().map(|p| p.key.clone()).collect::<Vec<_>>();

        let mut parts = vec![part("w:b", rank("w:b")), part("w14:ligatures", u32::MAX)];
        set_part(&mut parts, "w:sz", rank("w:sz"), b"<w:sz w:val=\"24\"/>".to_vec());
        assert_eq!(keys(&parts), ["w:b", "w:sz", "w14:ligatures"]);

        let mut parts = vec![part("w14:ligatures", u32::MAX)];
        set_part(&mut parts, "w:i", rank("w:i"), b"<w:i/>".to_vec());
        assert_eq!(keys(&parts), ["w:i", "w14:ligatures"]);

        // CT_RPr ends with the revision record of the old properties.
        let mut parts = vec![part("w:b", rank("w:b")), part("w:rPrChange", rank("w:rPrChange"))];
        set_part(&mut parts, "w:lang", rank("w:lang"), b"<w:lang w:val=\"en-US\"/>".to_vec());
        assert_eq!(keys(&parts), ["w:b", "w:lang", "w:rPrChange"]);
    }

    #[test]
    fn empty_self_closing_element_stays_self_closing() {
        let out = assemble(b"<w:rPr/>", &[], "w:rPr");
        assert_eq!(out, b"<w:rPr/>".to_vec());
        let out = assemble(b"<w:rPr/>", &[Part { key: "w:b".into(), rank: 3, bytes: b"<w:b/>".to_vec() }], "w:rPr");
        assert_eq!(out, b"<w:rPr><w:b/></w:rPr>".to_vec());
    }
}
