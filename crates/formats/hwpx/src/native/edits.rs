//! Byte edits of one XML part, and the shapes an edit adds to the header.
use designllm_contracts::DltResult;
use roxmltree::Node;

use crate::diag;
use crate::header::{child_els, is_el};
use crate::xmlx::{esc_attr, with_document_prefixes, Xml, NS_HH};

/// Replacements of byte ranges of a part. An empty range is an insertion; insertions at one place keep their order.
#[derive(Default)]
pub(super) struct Edits(Vec<(usize, usize, String)>);

impl Edits {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn insert(&mut self, at: usize, text: impl Into<String>) {
        self.0.push((at, at, text.into()));
    }

    pub fn replace(&mut self, (start, end): (usize, usize), text: impl Into<String>) {
        self.0.push((start, end, text.into()));
    }

    pub fn remove(&mut self, span: (usize, usize)) {
        self.replace(span, "");
    }

    pub fn extend(&mut self, other: Edits) {
        self.0.extend(other.0);
    }

    /// Removes a range that no other edit replaces.
    pub fn drop_unless_covered(&mut self, (start, end): (usize, usize)) {
        if !self.0.iter().any(|(s, e, _)| *s <= start && end <= *e) {
            self.remove((start, end));
        }
    }

    /// Sets the attribute `name` of `node`, or adds it.
    pub fn attr(&mut self, xml: &Xml<'_>, node: Node<'_, '_>, name: &str, value: impl ToString) -> DltResult<()> {
        let text = format!("{name}=\"{}\"", esc_attr(&value.to_string()).map_err(diag::unsupported)?);
        match node.attributes().find(|a| a.namespace().is_none() && a.name() == name) {
            Some(old) => self.replace((old.range().start, old.range().end), text),
            None => {
                let start = node.range().start;
                let mut at = start + 1 + crate::xmlx::qname_at(xml.src, start + 1).len();
                at = node.attributes().map(|a| a.range().end).fold(at, usize::max);
                self.insert(at, format!(" {text}"));
            }
        }
        Ok(())
    }

    /// The bytes `span` of the part with the edits inside it.
    pub fn within(mut self, xml: &Xml<'_>, (start, end): (usize, usize)) -> DltResult<String> {
        self.0.sort_by_key(|(s, e, _)| (*s, *e));
        let (mut out, mut at) = (String::new(), start);
        for (s, e, text) in &self.0 {
            if *s < at || *e > end {
                return Err(diag::unsupported("two changes of one edit overlap in the file"));
            }
            out.push_str(&xml.src[at..*s]);
            let text = with_document_prefixes(xml.doc.root_element(), text.clone().into_bytes());
            out.push_str(&String::from_utf8(text).map_err(|e| diag::malformed(e.to_string()))?);
            at = *e;
        }
        out.push_str(&xml.src[at..end]);
        Ok(out)
    }

    pub fn apply(self, xml: &Xml<'_>) -> DltResult<Vec<u8>> {
        self.within(xml, (0, xml.src.len())).map(String::into_bytes)
    }
}

/// Where the content of `node` starts: after its start tag. An element written as `<a/>` is opened by `edits` first, with the content
/// between its tags; the result is the prefix and suffix the content takes.
pub(super) fn open<'a>(xml: &Xml<'a>, node: Node<'_, 'a>) -> ((usize, usize), String, String) {
    let gt = xml.start_tag_end(node);
    if xml.is_self_closing(node) {
        ((gt - 1, gt + 1), ">".into(), format!("</{}>", xml.qname(node)))
    } else {
        ((gt + 1, gt + 1), String::new(), String::new())
    }
}

/// A list of `hh:refList` whose entries an edit can add to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Shape {
    Border,
    Char,
    Para,
}

impl Shape {
    const ALL: [Shape; 3] = [Shape::Border, Shape::Char, Shape::Para];

    fn names(self) -> (&'static str, &'static str) {
        match self {
            Shape::Border => ("borderFills", "borderFill"),
            Shape::Char => ("charProperties", "charPr"),
            Shape::Para => ("paraProperties", "paraPr"),
        }
    }
}

/// The border fills, character shapes and paragraph shapes of the header with those an edit adds. An entry of the file never changes: a
/// changed shape is an entry like it, or a new one.
pub(super) struct HeaderShapes {
    /// Every entry without its id.
    known: Vec<(Shape, String, u32)>,
    added: Vec<(Shape, String)>,
    /// The start and end tag of the header's root, which declare the prefixes of the entries.
    root: (String, String),
}

impl HeaderShapes {
    pub fn new(header: &Xml<'_>) -> Self {
        let mut known = Vec::new();
        for shape in Shape::ALL {
            for entry in entries(header, shape) {
                if let Some(id) = header.attr_u32(entry, "id") {
                    known.push((shape, with_id(header.raw(entry), "@"), id));
                }
            }
        }
        let root = header.doc.root_element();
        let tag = header.src[header.span(root).0..=header.start_tag_end(root)].to_string();
        HeaderShapes { known, added: Vec::new(), root: (tag, format!("</{}>", header.qname(root))) }
    }

    /// The entry `raw` as `change` edits it.
    pub fn reshape(&self, raw: &str, change: impl for<'n, 'a> FnOnce(&'n Xml<'a>, Node<'n, 'a>, &mut Edits) -> DltResult<()>) -> DltResult<String> {
        let source = format!("{}{raw}{}", self.root.0, self.root.1);
        let xml = Xml::parse(&source).map_err(diag::malformed)?;
        let node = xml.doc.root_element().first_element_child().ok_or_else(|| diag::malformed("empty header entry"))?;
        let mut edits = Edits::default();
        change(&xml, node, &mut edits)?;
        edits.within(&xml, xml.span(node))
    }

    /// The text of the entry `id`, one of the file or a new one.
    pub fn raw(&self, shape: Shape, id: u32) -> Option<&str> {
        self.known.iter().find(|(s, _, i)| (*s, *i) == (shape, id)).map(|(_, raw, _)| raw.as_str())
    }

    /// The id of an entry that reads `raw`, whatever its id.
    pub fn intern(&mut self, shape: Shape, raw: &str) -> u32 {
        let raw = with_id(raw, "@");
        if let Some((_, _, id)) = self.known.iter().find(|(s, text, _)| *s == shape && *text == raw) {
            return *id;
        }
        let id = self.known.iter().filter(|(s, ..)| *s == shape).map(|(_, _, id)| id + 1).max().unwrap_or(1);
        self.added.push((shape, with_id(&raw, &id.to_string())));
        self.known.push((shape, raw, id));
        id
    }

    pub fn changed(&self) -> bool {
        !self.added.is_empty()
    }

    pub fn finish(self, header: &Xml<'_>) -> DltResult<Vec<u8>> {
        let mut edits = Edits::default();
        for shape in Shape::ALL {
            let new: String = self.added.iter().filter(|(s, _)| *s == shape).map(|(_, raw)| raw.as_str()).collect();
            if new.is_empty() {
                continue;
            }
            let (list, _) = shape.names();
            let node = list_of(header, shape).ok_or_else(|| diag::unsupported(format!("the header has no hh:{list}")))?;
            let count = entries(header, shape).len() + self.added.iter().filter(|(s, _)| *s == shape).count();
            edits.attr(header, node, "itemCnt", count)?;
            match header.close_tag_start(node) {
                Some(at) => edits.insert(at, new),
                None => return Err(diag::unsupported(format!("hh:{list} of the header is empty"))),
            }
        }
        edits.apply(header)
    }
}

fn list_of<'n, 'a>(header: &'n Xml<'a>, shape: Shape) -> Option<Node<'n, 'a>> {
    header.doc.descendants().find(|n| is_el(*n, NS_HH, shape.names().0))
}

fn entries<'n, 'a>(header: &'n Xml<'a>, shape: Shape) -> Vec<Node<'n, 'a>> {
    list_of(header, shape).map(|list| child_els(list, NS_HH, shape.names().1)).unwrap_or_default()
}

/// An entry with another `id`: the first attribute of that name in its start tag.
fn with_id(raw: &str, id: &str) -> String {
    let tag = raw.find('>').unwrap_or(raw.len());
    let Some(at) = raw[..tag].find(" id=").map(|at| at + 4) else { return raw.to_string() };
    let Some(quote) = raw[at..].chars().next().filter(|c| matches!(c, '"' | '\'')) else { return raw.to_string() };
    let Some(end) = raw[at + 1..].find(quote) else { return raw.to_string() };
    format!("{}\"{id}\"{}", &raw[..at], &raw[at + 1 + end + 1..])
}
