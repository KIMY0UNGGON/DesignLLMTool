//! Numbers, bullets and outline levels of paragraphs: the head of a paragraph shape (`hh:heading`), and the
//! definitions it refers to (`hh:numbering`, `hh:bullet`). Hangul's rules are in docs/office/hangul-shape-model.md.
//!
//! A session keeps the head of a paragraph only when it differs from what the file and the paragraph's
//! style give it ([`Lists::heads`]). The model shows a number or a bullet as `ParagraphFormat::list`.

use std::collections::{BTreeMap, HashMap};

use designllm_contracts::{DltError, DltResult, ErrorCode, FlowBlock, FlowDocument, Id, Paragraph, ParagraphFormat, ParagraphList, Style, TextListKind};
use designllm_flow::page_stories::{number_text, NumberKind};
use designllm_flow::{hangul_lists, hangul_lists::{DEFAULT_BULLET, MAX_LEVEL}, ListMarker};
use serde::{Deserialize, Serialize};

use crate::diag;
use crate::doc::Loaded;
use crate::header::{PHeader, PParaPr};
use crate::ops::NativeLines;
use crate::section::PPara;
use crate::xmlx::Overrides;

/// `charPrIDRef` of a number that has the paragraph's own character shape.
const OWN_SHAPE: u32 = u32::MAX;

/// The levels of the numbering that Hangul's 문단 번호 button makes: shape and text of the number.
const DEFAULT_LEVELS: [(&str, &str); 10] = [
    ("DIGIT", "^1."), ("HANGUL_SYLLABLE", "^2."), ("DIGIT", "^3)"), ("HANGUL_SYLLABLE", "^4)"), ("DIGIT", "(^5)"),
    ("HANGUL_SYLLABLE", "(^6)"), ("CIRCLED_DIGIT", "^7"), ("CIRCLED_HANGUL_SYLLABLE", "^8"), ("DIGIT", ""), ("DIGIT", ""),
];

#[derive(Debug, Clone, PartialEq)]
pub struct PLevel {
    pub start: u32,
    /// `numFormat`.
    pub shape: String,
    pub text: String,
    pub char_pr: u32,
}

#[derive(Debug, Clone, Default)]
pub struct PNumbering {
    pub id: u32,
    pub levels: Vec<PLevel>,
}

#[derive(Debug, Clone)]
pub struct PBullet {
    pub id: u32,
    pub ch: Option<char>,
    pub image: bool,
    pub char_pr: u32,
}

/// The head of a paragraph shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Head {
    /// `NONE`, `OUTLINE`, `NUMBER` or `BULLET`.
    pub kind: String,
    /// 0-based. A paragraph without a number keeps the level it had, as in Hangul.
    pub level: u32,
    /// The numbering or bullet.
    pub id: u32,
}

impl Head {
    pub fn of(shape: &PParaPr) -> Self {
        let find = |name: &str| shape.elements.iter().find(|e| e.name == name);
        let heading = |name: &str| find("heading").and_then(|e| e.attrs.get(name));
        let number = |name: &str| heading(name).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        Head {
            kind: heading("type").map_or("NONE", String::as_str).to_string(),
            level: number("level"),
            id: number("idRef"),
        }
    }

    /// The rule of a new style (`header::restyled_attributes`): a value that equals the old style's becomes the new one's.
    fn restyled(&self, from: &Head, to: &Head) -> Head {
        Head {
            kind: if self.kind == from.kind { &to.kind } else { &self.kind }.clone(),
            level: if self.level == from.level { to.level } else { self.level },
            id: if self.id == from.id { to.id } else { self.id },
        }
    }

    /// Writes this head on the shape `base`.
    pub fn write(&self, base: &PParaPr, ov: &mut Overrides) -> Result<(), String> {
        let mut set = |key: &str, attrs: &BTreeMap<String, String>, name: &str, value: String| {
            // The style's rule may have set the attribute before.
            if attrs.get(name) != Some(&value) || ov.attrs.contains_key(&(key.to_string(), name.to_string())) {
                ov.set_attr(key, name, value);
            }
        };
        let headings = base.elements.iter().filter(|e| e.name == "heading");
        if headings.clone().next().is_none() && self.kind != "NONE" {
            return Err("the paragraph shape has no hh:heading to hold a number".into());
        }
        for e in headings {
            set(&e.key, &e.attrs, "type", self.kind.clone());
            set(&e.key, &e.attrs, "idRef", self.id.to_string());
            set(&e.key, &e.attrs, "level", self.level.to_string());
        }
        Ok(())
    }
}

/// A margin `value` as the branch `branch` of a compatibility switch holds it: Hangul writes twice the value of the `case` in the
/// `default` (measured).
pub fn branch_value(shape: &PParaPr, branch: &str, value: i64) -> i64 {
    if branch == "default" && shape.elements.iter().any(|e| e.branch == "case" && e.name == "left") { value * 2 } else { value }
}

/// What a session adds to the lists of the file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lists {
    /// Head and left margin of the paragraphs whose own differ from what the file and their style give them.
    pub heads: BTreeMap<String, Head>,
    /// The id of a new numbering ([`DEFAULT_LEVELS`]).
    numbering: Option<u32>,
    /// New bullets and their ids.
    bullets: BTreeMap<char, u32>,
}

impl Lists {
    pub fn is_empty(&self) -> bool {
        self.heads.is_empty()
    }

    /// The elements to add to `hh:numberings` and `hh:bullets`.
    pub fn definitions(&self) -> Result<(Vec<String>, Vec<String>), String> {
        let head = |start: &str, level: usize, width: u8, shape: &str, checkable: bool| {
            format!("<hh:paraHead {start}level=\"{level}\" align=\"LEFT\" useInstWidth=\"{width}\" autoIndent=\"1\" widthAdjust=\"0\" textOffsetType=\"PERCENT\" textOffset=\"50\" numFormat=\"{shape}\" charPrIDRef=\"{OWN_SHAPE}\" checkable=\"{}\"", u8::from(checkable))
        };
        if self.heads.is_empty() {
            return Ok(Default::default());
        }
        let numberings = self.numbering.map(|id| {
            let levels: String = DEFAULT_LEVELS.iter().enumerate().map(|(i, (shape, text))| {
                let open = head("start=\"1\" ", i + 1, 1, shape, i == 6 || i == 7);
                if text.is_empty() { format!("{open}/>") } else { format!("{open}>{text}</hh:paraHead>") }
            }).collect();
            format!("<hh:numbering id=\"{id}\" start=\"0\">{levels}</hh:numbering>")
        });
        let mut bullets: Vec<_> = self.bullets.iter().collect();
        bullets.sort_by_key(|(_, id)| **id);
        let bullets = bullets.into_iter().map(|(ch, id)| {
            Ok(format!("<hh:bullet id=\"{id}\" char=\"{}\" useImage=\"0\">{}/></hh:bullet>", crate::xmlx::esc_attr(&ch.to_string())?, head("", 0, 0, "DIGIT", false)))
        }).collect::<Result<_, String>>()?;
        Ok((numberings.into_iter().collect(), bullets))
    }

    fn bullet_char(&self, header: &PHeader, id: u32) -> Option<char> {
        header.bullets.iter().find(|b| b.id == id).map_or_else(|| self.bullets.iter().find(|(_, i)| **i == id).map(|(ch, _)| *ch), |b| b.ch.filter(|_| !b.image))
    }

    fn levels(&self, header: &PHeader, id: u32) -> Option<Vec<PLevel>> {
        header.numberings.iter().find(|n| n.id == id).map(|n| n.levels.clone()).or_else(|| (self.numbering == Some(id)).then(default_levels))
    }

    /// The list of the model that `head` is.
    pub fn model(&self, header: &PHeader, head: &Head) -> Option<ParagraphList> {
        let kind = match head.kind.as_str() {
            "NUMBER" => TextListKind::Numbered,
            "BULLET" => TextListKind::Bullet,
            _ => return None,
        };
        let marker = self.bullet_char(header, head.id).filter(|ch| kind == TextListKind::Bullet && *ch != DEFAULT_BULLET).map(String::from);
        Some(ParagraphList { kind, level: head.level.min(9) as u8, marker })
    }

    fn numbering_for(&mut self, loaded: &Loaded) -> u32 {
        let header = &loaded.header;
        let outline = |id: u32| loaded.sections.iter().any(|s| s.outline == Some(id));
        let default = default_levels();
        let same = |n: &PNumbering| n.levels.iter().zip(&default).all(|(a, b)| a == b) && !n.levels.is_empty() && !outline(n.id);
        if let Some(n) = header.numberings.iter().find(|n| same(n)) {
            return n.id;
        }
        *self.numbering.get_or_insert_with(|| header.numberings.iter().map(|n| n.id).max().unwrap_or(0) + 1)
    }

    fn bullet_for(&mut self, header: &PHeader, ch: char) -> u32 {
        if let Some(b) = header.bullets.iter().find(|b| b.ch == Some(ch) && !b.image) {
            return b.id;
        }
        let next = header.bullets.iter().map(|b| b.id).chain(self.bullets.values().copied()).max().unwrap_or(0) + 1;
        *self.bullets.entry(ch).or_insert(next)
    }
}

fn default_levels() -> Vec<PLevel> {
    DEFAULT_LEVELS.iter().map(|(shape, text)| PLevel { start: 1, shape: shape.to_string(), text: text.to_string(), char_pr: OWN_SHAPE }).collect()
}

/// The paragraphs of the file by id, table cells included.
pub type Sources<'a> = HashMap<&'a str, &'a PPara>;

pub fn sources(loaded: &Loaded) -> Sources<'_> {
    let mut out = HashMap::new();
    for section in &loaded.sections {
        crate::export::walk_blocks(&section.blocks, &mut |block| {
            if let crate::section::PBlock::Para(p) = block {
                out.insert(p.id.as_str(), p);
            }
        });
    }
    out
}

/// The head that the file and the paragraph's style give `p`.
fn plain_head(header: &PHeader, source: Option<&PPara>, p: &Paragraph, lines: &NativeLines) -> Head {
    let shape = |id: u32| header.para_pr(id).map(Head::of);
    let given = source.and_then(|source| {
        let own = shape(source.para_pr)?;
        match header.restyle(source.style_ref.as_deref(), p.style_ref.as_deref(), lines.resets.contains(&p.id)) {
            Some(r) if r.reset => shape(r.to.para_pr),
            Some(r) => Some(own.restyled(&shape(r.from.para_pr)?, &shape(r.to.para_pr)?)),
            None => Some(own),
        }
    });
    given
        .or_else(|| p.style_ref.as_deref().and_then(|name| header.style_by_name(name)).and_then(|style| shape(style.para_pr)))
        .or_else(|| header.default_para().map(Head::of))
        .unwrap_or(Head { kind: "NONE".into(), level: 0, id: 0 })
}

/// The head of `p` now.
pub fn head_of(header: &PHeader, source: Option<&PPara>, p: &Paragraph, lines: &NativeLines) -> Head {
    lines.lists.heads.get(&p.id).cloned().unwrap_or_else(|| plain_head(header, source, p, lines))
}

/// Gives `p` the head `head`.
pub fn set_head(header: &PHeader, source: Option<&PPara>, p: &mut Paragraph, head: Head, lines: &mut NativeLines) {
    p.format.list = lines.lists.model(header, &head);
    if head == plain_head(header, source, p, lines) {
        lines.lists.heads.remove(&p.id);
    } else {
        lines.lists.heads.insert(p.id.clone(), head);
    }
}

/// After a new style: `before` is the head `p` had, with the style `from`, which `to` replaces.
pub fn restyle_head(header: &PHeader, source: Option<&PPara>, p: &mut Paragraph, before: &Head, (from, to, again): (&PParaPr, &PParaPr, bool), lines: &mut NativeLines) {
    let to = Head::of(to);
    let head = if again { to } else { before.restyled(&Head::of(from), &to) };
    set_head(header, source, p, head, lines);
}

fn not_found(id: &str) -> DltError {
    DltError::new(ErrorCode::NotFound, format!("paragraph {id} not found"))
}

/// The change context of the list operations.
pub struct Editor<'a> {
    pub loaded: &'a Loaded,
    pub sources: &'a Sources<'a>,
}

impl Editor<'_> {
    fn head(&self, doc: &FlowDocument, id: &str, lines: &NativeLines) -> DltResult<Head> {
        let p = designllm_flow::find_paragraph(doc, id).ok_or_else(|| not_found(id))?;
        Ok(head_of(&self.loaded.header, self.sources.get(id).copied(), p, lines))
    }

    fn set(&self, doc: &mut FlowDocument, id: &str, head: Head, lines: &mut NativeLines) -> DltResult<()> {
        let source = self.sources.get(id).copied();
        if source.is_some_and(|p| p.page_break_carrier) {
            return Err(diag::unsupported("a paragraph that carries a picture's or table's page break cannot be numbered in HWPX: its shape is shared with that picture or table"));
        }
        let p = designllm_flow::tree::find_paragraph_mut(doc, id).ok_or_else(|| not_found(id))?;
        set_head(&self.loaded.header, source, p, head, lines);
        Ok(())
    }

    /// `head` as an item of the list `wanted`. A number goes on in the numbering of the nearest numbered paragraph before `id`,
    /// else after it, as Hangul does in a document with one numbering; with several this is not measured.
    fn listed(&self, doc: &FlowDocument, id: &str, mut head: Head, wanted: &ParagraphList, lines: &mut NativeLines) -> DltResult<Head> {
        let header = &self.loaded.header;
        let same_kind = lines.lists.model(header, &head).is_some_and(|list| list.kind == wanted.kind);
        let bullet = hangul_lists::checked_bullet("HWPX", wanted, &lines.lists.model(header, &head))?;
        head.level = wanted.level.into();
        match wanted.kind {
            TextListKind::Bullet => {
                if let Some(ch) = bullet { head.id = lines.lists.bullet_for(header, ch); }
                head.kind = "BULLET".into();
            }
            TextListKind::Numbered => {
                if !same_kind {
                    let (mut before, mut after, mut passed) = (None, None, false);
                    designllm_flow::tree::for_each_paragraph(doc, |p| {
                        if p.id == id { passed = true; return; }
                        if passed && after.is_some() { return; }
                        let other = head_of(header, self.sources.get(p.id.as_str()).copied(), p, lines);
                        if other.kind == "NUMBER" { if passed { after = Some(other.id) } else { before = Some(other.id) } }
                    });
                    head.id = match before.or(after) {
                        Some(id) => id,
                        None => lines.lists.numbering_for(self.loaded),
                    };
                }
                head.kind = "NUMBER".into();
            }
        }
        Ok(head)
    }

    /// `SetParagraphFormat` with another list than the paragraph has: Hangul's 문단 번호 and 글머리표 buttons. Returns the
    /// format to set. `plain` gives a paragraph the default style, which an outline paragraph takes first.
    pub fn set_format(&self, doc: &mut FlowDocument, id: &str, format: &ParagraphFormat, lines: &mut NativeLines, plain: impl FnOnce(&mut FlowDocument, &mut NativeLines) -> DltResult<()>) -> DltResult<ParagraphFormat> {
        let current = designllm_flow::find_paragraph(doc, id).ok_or_else(|| not_found(id))?.format.clone();
        let mut format = format.clone();
        if hangul_lists::same_list(&format.list, &current.list) {
            format.list = current.list;
            return Ok(format);
        }
        let mut head = self.head(doc, id, lines)?;
        match &format.list.clone() {
            None => (head.kind, head.id) = ("NONE".into(), 0),
            Some(wanted) => {
                if head.kind == "OUTLINE" {
                    plain(doc, lines)?;
                    head = self.head(doc, id, lines)?;
                    // The values the caller left as they were are the default style's now.
                    let mut now = designllm_flow::find_paragraph(doc, id).ok_or_else(|| not_found(id))?.format.clone();
                    crate::header::inherit_format(&mut now, &format, &current);
                    if !designllm_flow::line_spacing::same_line_spacing(&format, &current) {
                        (now.line_spacing, now.line_spacing_percent) = (format.line_spacing, format.line_spacing_percent);
                    }
                    format = now;
                }
                if current.list.is_none() && format.indent == designllm_flow::find_paragraph(doc, id).map_or(0, |p| p.format.indent) {
                    format.indent = 0;
                }
                head = self.listed(doc, id, head, wanted, lines)?;
            }
        }
        self.set(doc, id, head, lines)?;
        format.list = designllm_flow::find_paragraph(doc, id).and_then(|p| p.format.list.clone());
        Ok(format)
    }

    /// Enter: the new paragraph `new_id` has the head of `id`.
    pub fn copy(&self, doc: &mut FlowDocument, id: &str, new_id: &str, lines: &mut NativeLines) -> DltResult<()> {
        let head = self.head(doc, id, lines)?;
        self.set(doc, new_id, head, lines)
    }

    /// `JoinList`: paragraph `id` becomes an item of the list of `list_of`, at its level.
    pub fn join(&self, doc: &mut FlowDocument, id: &str, list_of: &str, lines: &mut NativeLines) -> DltResult<()> {
        let other = self.head(doc, list_of, lines)?;
        if !matches!(other.kind.as_str(), "NUMBER" | "BULLET") {
            return Err(diag::unsupported(format!("paragraph {list_of} is not a list item")));
        }
        self.set(doc, id, other, lines)
    }

    /// `ListIndent` on one paragraph: Hangul's 한 수준 감소 (`step` 1) and 한 수준 증가 (-1). Returns the style to apply instead
    /// when the paragraph is an outline or has no number.
    pub fn step(&self, doc: &mut FlowDocument, id: &str, step: i8, lines: &mut NativeLines) -> DltResult<Option<String>> {
        let mut head = self.head(doc, id, lines)?;
        match (head.kind.as_str(), step) {
            ("NUMBER", 1) if head.level >= u32::from(MAX_LEVEL) => Err(diag::unsupported(format!("a number below level {} is not supported for HWPX", MAX_LEVEL + 1))),
            ("NUMBER", _) => {
                head.level = if step > 0 { head.level + 1 } else { head.level.saturating_sub(1) };
                self.set(doc, id, head, lines)?;
                Ok(None)
            }
            ("OUTLINE", -1) if head.level == 0 => Ok(self.loaded.header.default_style().map(|s| s.name.clone())),
            ("OUTLINE", _) => self.outline_style(if step > 0 { head.level + 1 } else { head.level - 1 }).map(Some),
            ("NONE", 1) => self.outline_style(0).map(Some),
            _ => Ok(None),
        }
    }

    /// The paragraph style of outline level `level`.
    fn outline_style(&self, level: u32) -> DltResult<String> {
        let header = &self.loaded.header;
        let of = |id: u32| header.para_pr(id).map(Head::of).is_some_and(|head| head.kind == "OUTLINE" && head.level == level);
        header.styles.iter().find(|s| !s.character && of(s.para_pr)).map(|s| s.name.clone())
            .ok_or_else(|| diag::unsupported(format!("the document has no paragraph style for outline level {}", level + 1)))
    }

    /// Heads for the paragraphs that `known` does not hold: a list given with a new paragraph.
    pub fn settle_new(&self, doc: &mut FlowDocument, known: &std::collections::HashSet<String>, lines: &mut NativeLines) -> DltResult<()> {
        let mut new = Vec::new();
        designllm_flow::tree::for_each_paragraph(doc, |p| {
            if !known.contains(&p.id) && !lines.lists.heads.contains_key(&p.id) {
                let head = plain_head(&self.loaded.header, self.sources.get(p.id.as_str()).copied(), p, lines);
                if lines.lists.model(&self.loaded.header, &head) != p.format.list { new.push((p.id.clone(), head, p.format.list.clone())); }
            }
        });
        for (id, head, list) in new {
            let head = match list {
                Some(list) => self.listed(doc, &id, head, &list, lines)?,
                None => Head { kind: "NONE".into(), id: 0, ..head },
            };
            self.set(doc, &id, head, lines)?;
        }
        Ok(())
    }
}

/// What the flow layout needs besides the model: the marker of each paragraph with a number, a bullet or an outline level,
/// and the left indents (`LayoutOptions::left_indents`).
pub fn drawn(body: &FlowDocument, loaded: &Loaded, lines: &NativeLines) -> (BTreeMap<Id, ListMarker>, BTreeMap<Id, i64>) {
    let (header, sources) = (&loaded.header, sources(loaded));
    let (mut markers, mut lefts) = (BTreeMap::new(), BTreeMap::new());
    // How many paragraphs of each level the numbering has counted.
    let mut counters: HashMap<(bool, u32), Vec<u32>> = HashMap::new();
    let char_style = |id: u32| header.char_pr(id).map(|c| c.style.clone());
    for (index, section) in body.sections.iter().enumerate() {
        each_paragraph(&section.blocks, &mut |p| {
            let source = sources.get(p.id.as_str()).copied();
            let head = head_of(header, source, p, lines);
            if p.format.left_indent != 0 {
                // Hangul starts the first line of a hanging paragraph at its left margin and moves the other lines in.
                lefts.insert(p.id.clone(), p.format.left_indent + (-p.format.indent).max(0));
            }
            let own = || p.runs.first().map(|r| r.style.clone()).or_else(|| char_style(source?.base_char_pr)).unwrap_or_default();
            let style = |id: u32| -> Style { char_style(id).unwrap_or_else(own) };
            let (text, style) = match head.kind.as_str() {
                "BULLET" => {
                    let bullet = header.bullets.iter().find(|b| b.id == head.id);
                    if bullet.is_some_and(|b| b.image) { return; }
                    let ch = lines.lists.bullet_char(header, head.id).unwrap_or(DEFAULT_BULLET);
                    (hangul_lists::bullet_text(ch).to_string(), style(bullet.map_or(OWN_SHAPE, |b| b.char_pr)))
                }
                kind @ ("NUMBER" | "OUTLINE") => {
                    let outline = kind == "OUTLINE" && head.id == 0;
                    let id = if outline { loaded.sections.get(index).and_then(|s| s.outline).unwrap_or(0) } else { head.id };
                    let Some(levels) = lines.lists.levels(header, id) else { return };
                    let level = head.level as usize;
                    let Some(own_level) = levels.get(level) else { return };
                    let counts = counters.entry((kind == "OUTLINE", id)).or_insert_with(|| vec![0; levels.len()]);
                    counts[level] += 1;
                    counts[level + 1..].fill(0);
                    let number = |i: usize| number_text(shape_kind(&levels[i].shape), (levels[i].start + counts[i].max(1)).saturating_sub(1));
                    (hangul_lists::expand(&own_level.text, levels.len(), level, number), style(own_level.char_pr))
                }
                _ => return,
            };
            if !text.is_empty() {
                markers.insert(p.id.clone(), ListMarker { text, style, line_font: None });
            }
        });
    }
    (markers, lefts)
}

fn shape_kind(name: &str) -> NumberKind {
    crate::stories::number_kind(name, "")
}

fn each_paragraph<'a>(blocks: &'a [FlowBlock], f: &mut impl FnMut(&'a Paragraph)) {
    for block in blocks {
        match block {
            FlowBlock::Paragraph(p) => f(p),
            FlowBlock::Table(t) => t.rows.iter().flatten().for_each(|cell| each_paragraph(&cell.blocks, f)),
            _ => {}
        }
    }
}
