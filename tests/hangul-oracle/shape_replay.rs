//! Replays the cases of `hangul_shape.py` with this program's operations on the same base document, saves, reopens and
//! compares every paragraph with what Hangul saved after its own command (`docs/office/hangul-shape.jsonl`). The HWPX and
//! the HWP engine include this file. `DLT_HANGUL_WORK=<directory>` also writes the saved files there, for
//! `hangul_shape.py read` and `compare`.

use designllm_contracts::*;
use serde_json::Value;

const MEASURED: &str = include_str!("../../docs/office/hangul-shape.jsonl");
/// 1/7200 inch (HWPUNIT) in EMU.
const HU: i64 = 127;

#[derive(Default)]
struct Assets(std::sync::Mutex<std::collections::BTreeMap<String, Vec<u8>>>);

impl AssetStore for Assets {
    fn put(&self, bytes: &[u8], mime: &str) -> DltResult<AssetRef> {
        let hash = sha256(bytes);
        self.0.lock().unwrap().insert(hash.clone(), bytes.to_vec());
        Ok(AssetRef { sha256: hash, mime: mime.to_string(), bytes: bytes.len() as u64 })
    }
    fn read(&self, asset: &AssetRef) -> DltResult<Vec<u8>> {
        self.0.lock().unwrap().get(&asset.sha256).cloned().ok_or_else(|| DltError::new(ErrorCode::NotFound, "asset not stored"))
    }
    fn lookup(&self, _hash: &str) -> DltResult<AssetRef> {
        Err(DltError::new(ErrorCode::NotFound, "asset not stored"))
    }
}

pub struct Replay<'a> {
    pub engine: &'a dyn EngineAdapter,
    pub kind: ArtifactKind,
    pub mime: &'static str,
    pub extension: &'static str,
    pub base: &'static [u8],
    /// Whether the engine sets lists. The cases that do are left out without it.
    pub lists: bool,
}

/// One user action. Paragraphs are counted from the document's start, positions in characters.
#[derive(Clone, Copy)]
enum Step {
    /// The toolbar button on a selection: off when all of it has the field, otherwise on for all of it.
    Toggle(usize, usize, usize, StyleField),
    Superscript(usize, usize, usize),
    Subscript(usize, usize, usize),
    /// The style list with the caret in the paragraph.
    Style(usize, &'static str),
    Center(usize),
    /// First-line indent in HWPUNIT.
    Indent(usize, i64),
    /// Find and replace of the characters.
    Replace(usize, usize, usize, &'static str),
    /// Typing over the selected characters: they go, then the text comes at the caret.
    Type(usize, usize, usize, &'static str),
    /// 문단 번호 and 글머리표 on a paragraph without the list or with the other one, at the level Hangul gives it.
    Number(usize, u8),
    Bullet(usize),
    /// The same button on a paragraph that has the list.
    Off(usize),
    /// 한 수준 감소 (1) and 한 수준 증가 (-1).
    Level(usize, i8),
    /// Enter at the end of a paragraph, and text in the new one.
    Enter(usize, &'static str),
    /// A new paragraph with a style and text before paragraph `.0`, and the same one in the only cell of a new table before it.
    New(usize, &'static str, &'static str),
}
use Step::*;

fn steps(case: &str) -> Option<Vec<Step>> {
    if let Some(at) = case.strip_prefix("type/at-") {
        let at = at.parse().unwrap();
        return Some(vec![Step::Type(1, at, at, "새글")]);
    }
    if let Some((a, b)) = case.strip_prefix("type/").and_then(|range| range.split_once('-')) {
        return Some(vec![Step::Type(1, a.parse().unwrap(), b.parse().unwrap(), "새글")]);
    }
    if let Some(word) = case.strip_prefix("find/") {
        let (word, new) = match word { "longer" => ("라마", "새글자임"), "shorter" => ("다라마", "새"), word => (word, "새글") };
        let at = "가나다라마바사아자차카타파하갸냐".split_once(word).unwrap().0.chars().count();
        return Some(vec![Step::Replace(1, at, at + word.chars().count(), new)]);
    }
    let chars = |field| Toggle(2, 1, 4, field);
    let (ul, st, sup, sub) = (chars(StyleField::Underline), chars(StyleField::Strikethrough), Superscript(2, 1, 4), Subscript(2, 1, 4));
    Some(match case {
        "none" => vec![],
        "char/underline" => vec![ul],
        "char/underline-off" => vec![ul, ul],
        "char/strike" => vec![st],
        "char/strike-off" => vec![st, st],
        "char/super" => vec![sup],
        "char/super-off" => vec![sup, sup],
        "char/sub" => vec![sub],
        "char/sub-off" => vec![sub, sub],
        "char/super-sub" => vec![sup, sub],
        "char/sub-super" => vec![sub, sup],
        "char/all" => vec![ul, st, sup, chars(StyleField::Bold)],
        "char/half-on" => vec![Toggle(2, 1, 3, StyleField::Underline), Toggle(2, 1, 5, StyleField::Underline)],
        "style/decorated" => vec![ul, Superscript(2, 5, 7), Style(2, "강조 문단")],
        "style/decorated-back" => vec![Style(2, "강조 문단"), Toggle(2, 1, 3, StyleField::Underline), Style(2, "바탕글")],
        "style/runs" => vec![Style(1, "강조 문단")],
        "style/runs-outline" => vec![Style(1, "개요 1")],
        "style/runs-back" => vec![Style(1, "강조 문단"), Style(1, "바탕글")],
        "style/outline-to-plain" => vec![Style(3, "개요 2"), Style(3, "바탕글")],
        "style/again-outline" => vec![Style(3, "개요 1"), Center(3), Toggle(3, 1, 3, StyleField::Underline), Style(3, "개요 1")],
        "style/again-runs" => vec![Style(1, "바탕글")],
        "style/centred-to-outline" => vec![Center(3), Style(3, "개요 1")],
        "style/numbered-to-user" => vec![Number(3, 0), Style(3, "강조 문단")],
        "style/numbered-to-outline" => vec![Number(3, 0), Style(3, "개요 2")],
        "style/again-numbered" => vec![Number(3, 0), Center(3), Style(3, "바탕글")],
        "style/outline-level-to-user" => vec![Style(3, "개요 1"), Level(3, 1), Style(3, "강조 문단")],
        "list/number" => vec![Number(3, 0)],
        "list/level-up-top" => vec![Number(3, 0), Level(3, -1)],
        "list/number-off" => vec![Number(3, 0), Off(3)],
        "list/number-three" => vec![Number(3, 0), Number(4, 0), Number(5, 0)],
        "list/number-three-off-middle" => vec![Number(3, 0), Number(4, 0), Number(5, 0), Off(4)],
        "list/number-next" => vec![Number(3, 0), Number(4, 0)],
        "list/number-gap" => vec![Number(3, 0), Number(5, 0)],
        "list/number-far" => vec![Number(3, 0), Number(4, 0), Number(6, 0), Number(7, 0)],
        "list/number-above" => vec![Number(5, 0), Number(3, 0)],
        "list/bullet" => vec![Bullet(3)],
        "list/bullet-off" => vec![Bullet(3), Off(3)],
        "list/bullet-three" => vec![Bullet(3), Bullet(4), Bullet(5)],
        "list/number-to-bullet" => vec![Number(3, 0), Number(4, 0), Number(5, 0), Bullet(4)],
        "list/bullet-to-number" => vec![Bullet(3), Bullet(4), Bullet(5), Number(4, 0)],
        "list/outline" => vec![Style(3, "개요 1")],
        "list/outline-off" => vec![Style(3, "개요 1"), Style(3, "바탕글")],
        "list/outline-style-number" => vec![Style(3, "개요 1"), Number(3, 0)],
        "list/edge-outline-bullet" => vec![Style(3, "개요 1"), Bullet(3)],
        "list/level" => vec![Number(3, 0), Number(4, 0), Number(5, 0), Number(6, 0), Number(7, 0), Level(4, 1), Level(5, 1), Level(6, 1), Level(6, 1)],
        "list/level-up" => vec![Number(3, 0), Number(4, 0), Number(5, 0), Level(4, 1), Level(4, -1)],
        "list/level-off" => vec![Number(3, 0), Level(3, 1), Off(3)],
        "list/level-off-on" => vec![Number(3, 0), Level(3, 1), Off(3), Number(3, 1)],
        "list/level-seven" => [vec![Number(3, 0)], vec![Level(3, 1); 6]].concat(),
        "list/bullet-level" => vec![Bullet(3), Bullet(4), Bullet(5), Level(4, 1), Level(5, 1), Level(5, 1)],
        "list/plain-level" => vec![Level(3, 1)],
        "list/edge-plain-up" => vec![Level(3, -1)],
        "list/outline-level" => vec![Style(3, "개요 1"), Level(3, 1)],
        "list/outline-level-up" => vec![Style(3, "개요 2"), Level(3, -1)],
        "list/edge-outline-up" => vec![Style(3, "개요 1"), Level(3, -1)],
        "list/centred" => vec![Center(3), Bullet(3)],
        "list/indent-number" => vec![Indent(3, 1000), Number(3, 0)],
        "list/edge-indent-bullet" => vec![Indent(3, 1000), Bullet(3)],
        "list/enter" => vec![Number(3, 0), Enter(3, "새 항목")],
        "list/edge-enter-bullet" => vec![Bullet(3), Enter(3, "새 항목")],
        "list/edge-enter-outline" => vec![Style(3, "개요 2"), Enter(3, "새 항목")],
        "char/mixed-runs" => vec![Toggle(1, 2, 14, StyleField::Underline)],
        _ => return None,
    })
}

fn flow(artifact: &Artifact) -> &FlowDocument {
    match &artifact.body {
        ArtifactBody::Flow(flow) => flow,
        _ => panic!("not a flow document"),
    }
}

fn paragraphs(artifact: &Artifact) -> Vec<&Paragraph> {
    flow(artifact).sections[0].blocks.iter().filter_map(|b| match b { FlowBlock::Paragraph(p) => Some(p), _ => None }).collect()
}

fn styles_of(p: &Paragraph, start: usize, end: usize) -> Vec<&designllm_contracts::Style> {
    p.runs.iter().flat_map(|r| r.text.chars().map(move |_| &r.style)).skip(start).take(end - start).collect()
}

fn operations(artifact: &Artifact, step: Step) -> Vec<Operation> {
    let all = paragraphs(artifact);
    let range = |p: usize, a: usize, b: usize| TextRange { paragraph_id: all[p].id.clone(), start: a as u32, end: b as u32 };
    let script = |p: usize, a: usize, b: usize, value: TextBaseline| {
        let on = styles_of(all[p], a, b).iter().all(|s| s.baseline == Some(value));
        let patch = if on { StylePatch { clear: [StyleField::Baseline].into(), ..StylePatch::default() } } else { StylePatch { baseline: Some(value), ..StylePatch::default() } };
        vec![Operation::SetTextStyleRange { range: range(p, a, b), patch }]
    };
    let format = |p: usize, change: &dyn Fn(&mut ParagraphFormat)| {
        let mut format = all[p].format.clone();
        change(&mut format);
        vec![Operation::SetParagraphFormat { paragraph_id: all[p].id.clone(), format }]
    };
    let list = |kind: TextListKind, level: u8| Some(ParagraphList { kind, level, marker: None });
    match step {
        Number(p, level) => format(p, &|f| f.list = list(TextListKind::Numbered, level)),
        Bullet(p) => format(p, &|f| f.list = list(TextListKind::Bullet, 0)),
        Off(p) => format(p, &|f| f.list = None),
        Indent(p, value) => format(p, &|f| f.indent = value * HU),
        Level(p, step) => vec![Operation::ListIndent { paragraph_id: all[p].id.clone(), step, selection: Vec::new() }],
        Enter(p, text) => {
            let end = all[p].runs.iter().map(|r| r.text.chars().count()).sum::<usize>() as u32;
            vec![
                Operation::SplitParagraph { paragraph_id: all[p].id.clone(), offset: end, new_paragraph_id: "entered".into() },
                Operation::ReplaceText { range: TextRange { paragraph_id: "entered".into(), start: 0, end: 0 }, text: text.into() },
            ]
        }
        Toggle(p, a, b, field) => {
            let on = !styles_of(all[p], a, b).iter().all(|s| match field {
                StyleField::Underline => s.underline == Some(true),
                StyleField::Strikethrough => s.strikethrough == Some(true),
                _ => s.bold,
            });
            let mut patch = StylePatch::default();
            match field {
                StyleField::Underline => patch.underline = Some(on),
                StyleField::Strikethrough => patch.strikethrough = Some(on),
                _ => patch.bold = Some(on),
            }
            vec![Operation::SetTextStyleRange { range: range(p, a, b), patch }]
        }
        Style(p, name) => vec![Operation::SetParagraphStyle { paragraph_id: all[p].id.clone(), style: name.into() }],
        Replace(p, a, b, text) => vec![Operation::ReplaceText { range: range(p, a, b), text: text.into() }],
        Type(p, a, b, text) => vec![Operation::ReplaceText { range: range(p, a, b), text: String::new() }, Operation::ReplaceText { range: range(p, a, a), text: text.into() }],
        New(p, style, text) => {
            let ArtifactBody::Flow(document) = &artifact.body else { unreachable!() };
            let section = &document.sections[0];
            let index = section.blocks.iter().position(|b| matches!(b, FlowBlock::Paragraph(x) if x.id == all[p].id)).unwrap();
            let paragraph = |id: &str| FlowBlock::Paragraph(Paragraph { id: id.into(), runs: vec![TextRun::new(format!("{id}-r"), text)], style_ref: Some(style.into()), format: ParagraphFormat::default() });
            let cell = TableCell { id: "new-cell".into(), blocks: vec![paragraph("new-inner")], column_span: 1, row_span: 1, fill: None, vertical_align: None, padding: Default::default() };
            let table = FlowBlock::Table(Table { id: "new-table".into(), column_widths: vec![20_000 * HU], rows: vec![vec![cell]], style: Default::default() });
            let insert = |index: usize, block: FlowBlock| Operation::InsertFlowBlock { section_id: section.id.clone(), index: index as u32, block };
            vec![insert(index, paragraph("new-body")), insert(index + 1, table)]
        }
        Center(p) => format(p, &|f| f.align = "center".into()),
        Superscript(p, a, b) => script(p, a, b, TextBaseline::Superscript),
        Subscript(p, a, b) => script(p, a, b, TextBaseline::Subscript),
    }
}

/// `text | length:size flags ... | alignment indent before after | style | list and level`, sizes and lengths in HWPUNIT.
fn line(text: &str, runs: &[(usize, String)], format: (String, i64, i64, i64), style: &str, list: Option<(bool, u8)>) -> String {
    let mut merged: Vec<(usize, String)> = Vec::new();
    for (n, shape) in runs.iter().filter(|r| r.0 > 0) {
        match merged.last_mut() {
            Some(last) if last.1 == *shape => last.0 += n,
            _ => merged.push((*n, shape.clone())),
        }
    }
    let runs: Vec<String> = merged.iter().map(|(n, s)| format!("{n}:{s}")).collect();
    let list = list.map_or("-".to_string(), |(number, level)| format!("{} {level}", if number { "number" } else { "bullet" }));
    format!("{text} | {} | {} {} {} {} | {style} | {list}", runs.join(" "), format.0, format.1, format.2, format.3)
}

fn observed(artifact: &Artifact) -> Vec<String> {
    paragraphs(artifact).iter().map(|p| {
        let text: String = p.runs.iter().map(|r| r.text.replace('\u{FFFC}', "")).collect();
        let runs: Vec<(usize, String)> = p.runs.iter().map(|r| {
            let s = &r.style;
            let flags = [(s.bold, "b"), (s.italic, "i"), (s.underline == Some(true), "u"), (s.strikethrough == Some(true), "s"), (s.baseline == Some(TextBaseline::Superscript), "^"), (s.baseline == Some(TextBaseline::Subscript), "_")];
            (r.text.replace('\u{FFFC}', "").chars().count(), format!("{}{}", s.font_size / HU, flags.iter().filter(|f| f.0).map(|f| f.1).collect::<String>()))
        }).collect();
        let f = &p.format;
        line(&text, &runs, (f.align.to_lowercase(), f.indent / HU, f.space_before / HU, f.space_after / HU), p.style_ref.as_deref().unwrap_or("바탕글"), f.list.as_ref().map(|l| (l.kind == TextListKind::Numbered, l.level)))
    }).collect()
}

fn expected(case: &Value) -> Vec<String> {
    case["paras"].as_array().unwrap().iter().map(|p| {
        let runs: Vec<(usize, String)> = p["runs"].as_array().unwrap().iter().map(|r| {
            let shape = r[1].as_array().unwrap();
            let has = |name: &str| shape.iter().skip(1).any(|v| v.as_str().unwrap().starts_with(name));
            let flags: String = [("bold", "b"), ("italic", "i"), ("ul:", "u"), ("st:", "s"), ("supscript", "^"), ("subscript", "_")].iter().filter(|f| has(f.0)).map(|f| f.1).collect();
            (r[0].as_u64().unwrap() as usize, format!("{}{flags}", shape[0]))
        }).collect();
        let pp = |i: usize| p["pp"][i].as_i64().unwrap();
        line(p["t"].as_str().unwrap(), &runs, (p["pp"][3].as_str().unwrap().to_lowercase(), pp(4), pp(7), pp(8)), p["st"].as_str().unwrap(), match p["pp"][0].as_str().unwrap() { "NUMBER" => Some((true, pp(1) as u8)), "BULLET" => Some((false, pp(1) as u8)), _ => None })
    }).collect()
}

fn labels(case: &Value) -> Vec<String> {
    case["labels"].as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect()
}

fn cases() -> impl Iterator<Item = Value> {
    MEASURED.lines().map(|l| serde_json::from_str(l).unwrap())
}

fn difference(id: &str, want: &[String], got: &[String]) -> Option<String> {
    if want == got { return None; }
    let first = want.iter().zip(got).position(|(a, b)| a != b).unwrap_or(want.len().min(got.len()));
    Some(format!("{id}: paragraph {first}\n  Hangul  {:?}\n  product {:?}", want.get(first), got.get(first)))
}

impl Replay<'_> {
    fn with<T>(&self, work: impl FnOnce(&EngineContext<'_>) -> T) -> T {
        let assets = Assets::default();
        let renderer = designllm_render::Renderer::bundled_only(&designllm_render::bundled_font_directory().unwrap()).unwrap();
        work(&EngineContext { assets: &assets, renderer: &renderer })
    }

    fn open(&self, bytes: &[u8], ctx: &EngineContext<'_>) -> DltResult<Artifact> {
        let asset = ctx.assets.put(bytes, self.mime)?;
        self.engine.open(&OpenInput { kind: self.kind, title: "shape".into(), asset }, ctx)
    }

    fn run(&self, steps: &[Step], ctx: &EngineContext<'_>) -> Result<(Vec<u8>, Artifact), String> {
        let mut artifact = self.open(self.base, ctx).map_err(|e| e.message)?;
        for step in steps {
            let operations = operations(&artifact, *step);
            artifact = self.engine.prepare_change(&artifact, &operations, ctx).map_err(|e| e.message)?.artifact;
        }
        self.save(&artifact, ctx)
    }

    /// The saved file and the document that opens from it, which reads as `artifact` does.
    fn save(&self, artifact: &Artifact, ctx: &EngineContext<'_>) -> Result<(Vec<u8>, Artifact), String> {
        let saved = self.engine.encode_native(artifact, ctx).map_err(|e| e.message)?;
        let report = self.engine.verify_saved(artifact, &saved.bytes, ctx).map_err(|e| e.message)?;
        if let Some(d) = saved.diagnostics.iter().chain(&report.diagnostics).find(|d| d.blocking) {
            return Err(format!("save verification: {}", d.message));
        }
        let reopened = self.open(&saved.bytes, ctx).map_err(|e| e.message)?;
        if let Some(d) = difference("edited and saved document", &observed(artifact), &observed(&reopened)) { return Err(d); }
        Ok((saved.bytes, reopened))
    }

    /// The number or bullet drawn before each paragraph.
    fn labels(&self, artifact: &Artifact, ctx: &EngineContext<'_>) -> Vec<String> {
        let drawn = self.drawn(artifact, ctx);
        paragraphs(artifact).iter().map(|p| drawn.get(&p.id).cloned().unwrap_or_default()).collect()
    }

    fn drawn(&self, artifact: &Artifact, ctx: &EngineContext<'_>) -> std::collections::BTreeMap<String, String> {
        let scene = self.engine.layout(artifact, ctx).unwrap();
        let mut drawn = std::collections::BTreeMap::new();
        for item in scene.pages.iter().flat_map(|page| &page.primitives) {
            if let Primitive::Text { node_id, text, .. } = item {
                if let Some(id) = node_id.strip_suffix("#marker") { drawn.insert(id.to_string(), text.clone()); }
            }
        }
        drawn
    }

    /// Every case whose id starts with `family`: the saved file reads as the file Hangul saved, and the numbers and bullets
    /// drawn are Hangul's.
    pub fn same_as_hangul(&self, family: &str) {
        let out = std::env::var_os("DLT_HANGUL_WORK").map(std::path::PathBuf::from);
        let mut differences = Vec::new();
        let mut ran = 0;
        self.with(|ctx| {
            for case in cases() {
                let id = case["id"].as_str().unwrap();
                let Some(steps) = steps(id).filter(|s| id.starts_with(family) && (self.lists || !s.iter().any(|x| matches!(x, Number(..) | Bullet(_) | Level(..))))) else { continue };
                ran += 1;
                match self.run(&steps, ctx) {
                    Err(e) => differences.push(format!("{id}: {e}")),
                    Ok((bytes, artifact)) => {
                        differences.extend(difference(id, &expected(&case), &observed(&artifact)));
                        differences.extend(difference(&format!("{id} drawn"), &labels(&case), &self.labels(&artifact, ctx)));
                        if let Some(dir) = &out { std::fs::write(dir.join(format!("{}.{}", id.replace('/', "_"), self.extension)), bytes).unwrap(); }
                    }
                }
            }
        });
        assert!(ran > 0, "no case of {family}");
        assert!(differences.is_empty(), "{} of {ran} cases differ:\n{}", differences.len(), differences.join("\n"));
    }

    /// `break_style` makes the paragraph shape of `강조 문단` missing.
    #[allow(dead_code)]
    pub fn a_style_without_a_shape_is_refused(&self, break_style: impl Fn(&[u8]) -> Vec<u8>) {
        self.with(|ctx| {
            let artifact = self.open(&break_style(self.base), ctx).unwrap();
            for step in [Step::Style(1, "강조 문단"), Step::New(1, "강조 문단", "새 문단")] {
                let error = self.engine.prepare_change(&artifact, &operations(&artifact, step), ctx).err().expect("refused");
                assert!(error.message.contains("강조 문단"), "{}", error.message);
            }
        });
    }

    /// A paragraph whose whole text went, saved and opened again, still gives typed text its last shape.
    pub fn an_emptied_paragraph_keeps_its_last_shape(&self) {
        self.with(|ctx| {
            let (_, typed) = self.run(&steps("type/0-16").unwrap(), ctx).unwrap();
            let (_, emptied) = self.run(&[Step::Replace(1, 0, 16, "")], ctx).unwrap();
            let insert = operations(&emptied, Step::Replace(1, 0, 0, "새글"));
            let artifact = self.engine.prepare_change(&emptied, &insert, ctx).unwrap().artifact;
            let (_, again) = self.save(&artifact, ctx).unwrap();
            assert_eq!(observed(&again), observed(&typed));
        });
    }

    /// A new paragraph with a style, in the body and in a cell of a new table, reads as a plain paragraph given that style.
    pub fn new_paragraphs_take_their_style(&self) {
        self.with(|ctx| {
            for style in ["강조 문단", "개요 1", "바탕글"] {
                let (_, styled) = self.run(&[Step::Style(3, style)], ctx).unwrap();
                let want = observed(&styled)[3].clone();
                let (_, artifact) = self.run(&[Step::New(2, style, "항목 하나")], ctx).unwrap();
                assert_eq!(observed(&artifact)[2], want, "body");
                let ArtifactBody::Flow(document) = &artifact.body else { unreachable!() };
                let mut same = 0;
                designllm_flow::tree::for_each_paragraph(document, |p| {
                    let shape = |q: &Paragraph| (q.style_ref.clone(), q.format.align.clone(), q.format.indent, q.format.space_before, q.runs.iter().filter(|r| !r.text.is_empty()).map(|r| (r.text.clone(), r.style.clone())).collect::<Vec<_>>());
                    let body = paragraphs(&artifact)[2];
                    same += usize::from(shape(p) == shape(body));
                });
                // The body one, the one in the cell and, for 바탕글, the plain paragraph with the same text.
                assert_eq!(same, 2 + usize::from(style == "바탕글"), "{style}");
            }
        });
    }

    /// A file Hangul saved for case `id` opens here with the shapes Hangul reports.
    pub fn opens_hangul_file(&self, id: &str, bytes: &[u8]) {
        let case = cases().find(|c| c["id"] == id).unwrap();
        self.with(|ctx| {
            let artifact = self.open(bytes, ctx).unwrap();
            assert_eq!(difference(id, &expected(&case), &observed(&artifact)), None);
            assert_eq!(difference(id, &labels(&case), &self.labels(&artifact, ctx)), None);
        });
    }

    /// What Hangul's buttons do not give: a list in a new paragraph, another bullet, an item of a given list, and refusals.
    #[allow(dead_code)]
    pub fn lists_of_the_contract(&self) {
        self.with(|ctx| {
            let apply = |artifact: &Artifact, operation: Operation| self.engine.prepare_change(artifact, &[operation], ctx).map(|c| c.artifact).map_err(|e| e.message);
            let id = |artifact: &Artifact, p: usize| paragraphs(artifact)[p].id.clone();
            let with_list = |artifact: &Artifact, p: usize, kind: TextListKind, level: u8, marker: Option<&str>| {
                let list = Some(ParagraphList { kind, level, marker: marker.map(String::from) });
                Operation::SetParagraphFormat { paragraph_id: id(artifact, p), format: ParagraphFormat { list, ..paragraphs(artifact)[p].format.clone() } }
            };
            let (_, a) = self.run(&[Step::Number(3, 0), Step::Number(4, 1)], ctx).unwrap();
            let list = Some(ParagraphList { kind: TextListKind::Numbered, level: 1, marker: None });
            let new = Paragraph { id: "new".into(), runs: vec![TextRun::new("new-r".to_string(), "새 항목")], style_ref: None, format: ParagraphFormat { list, ..Default::default() } };
            let a = apply(&a, Operation::InsertFlowBlock { section_id: flow(&a).sections[0].id.clone(), index: 5, block: FlowBlock::Paragraph(new) }).unwrap();
            let a = apply(&a, Operation::JoinList { paragraph_id: id(&a, 6), list_of: id(&a, 3) }).unwrap();
            let a = apply(&a, with_list(&a, 7, TextListKind::Bullet, 0, Some("\u{25A0}"))).unwrap();
            let (_, a) = self.save(&a, ctx).unwrap();
            assert_eq!(self.labels(&a, ctx)[3..8], ["1.", "가.", "나.", "2.", "\u{25A0}"]);
            assert_eq!(paragraphs(&a)[7].format.list.as_ref().unwrap().marker.as_deref(), Some("\u{25A0}"));
            // The same list again changes nothing, and clearing it leaves the others.
            let same = apply(&a, with_list(&a, 7, TextListKind::Bullet, 0, None)).unwrap();
            assert_eq!(observed(&same), observed(&a));
            let (_, cleared) = self.save(&apply(&a, operations(&a, Step::Off(4)).remove(0)).unwrap(), ctx).unwrap();
            assert_eq!(self.labels(&cleared, ctx)[3..8], ["1.", "", "가.", "2.", "\u{25A0}"]);
            // A paragraph in a table cell counts with the body.
            let ArtifactBody::Flow(document) = &a.body else { unreachable!() };
            let index = document.sections[0].blocks.iter().position(|b| matches!(b, FlowBlock::Paragraph(p) if p.id == id(&a, 5))).unwrap() as u32;
            let inner = Paragraph { id: "inner".into(), runs: vec![TextRun::new("inner-r".to_string(), "칸 안")], style_ref: None, format: Default::default() };
            let cell = TableCell { id: "list-cell".into(), blocks: vec![FlowBlock::Paragraph(inner)], column_span: 1, row_span: 1, fill: None, vertical_align: None, padding: Default::default() };
            let table = Table { id: "list-table".into(), column_widths: vec![20_000 * HU], rows: vec![vec![cell]], style: Default::default() };
            let in_cell = apply(&a, Operation::InsertFlowBlock { section_id: document.sections[0].id.clone(), index, block: FlowBlock::Table(table) }).unwrap();
            let list = Some(ParagraphList { kind: TextListKind::Numbered, level: 0, marker: None });
            let in_cell = apply(&in_cell, Operation::SetParagraphFormat { paragraph_id: "inner".into(), format: ParagraphFormat { list, ..designllm_flow::find_paragraph(flow(&in_cell), "inner").unwrap().format.clone() } }).unwrap();
            let (bytes, in_cell) = self.save(&in_cell, ctx).unwrap();
            let mut drawn = Vec::new();
            let all = self.drawn(&in_cell, ctx);
            designllm_flow::tree::for_each_paragraph(flow(&in_cell), |p| drawn.extend(all.get(&p.id).cloned()));
            assert_eq!(drawn, ["1.", "가.", "2.", "가.", "3.", "\u{25A0}"]);
            if let Some(dir) = std::env::var_os("DLT_HANGUL_WORK") { std::fs::write(std::path::Path::new(&dir).join(format!("contract.{}", self.extension)), bytes).unwrap(); }
            for (operation, reason) in [
                (with_list(&a, 1, TextListKind::Numbered, 7, None), "level"),
                (with_list(&a, 1, TextListKind::Bullet, 1, None), "one level"),
                (with_list(&a, 1, TextListKind::Bullet, 0, Some("->")), "one character"),
                (with_list(&a, 1, TextListKind::Numbered, 0, Some("%1.")), "number format"),
                (Operation::JoinList { paragraph_id: id(&a, 1), list_of: id(&a, 2) }, "not a list item"),
            ] {
                let error = apply(&a, operation).err().expect("refused");
                assert!(error.contains(reason), "{error}");
            }
        });
    }

    /// A session from before lists were read has none in its paragraph formats. It still saves, and keeps the lists of the file.
    pub fn a_session_without_lists_saves(&self, numbered: &[u8]) {
        self.with(|ctx| {
            let opened = self.open(numbered, ctx).unwrap();
            let mut old = opened.clone();
            let ArtifactBody::Flow(document) = &mut old.body else { unreachable!() };
            for block in &mut document.sections[0].blocks {
                if let FlowBlock::Paragraph(p) = block { p.format.list = None; }
            }
            assert_ne!(observed(&old), observed(&opened));
            let edited = self.engine.prepare_change(&old, &operations(&old, Step::Replace(1, 0, 2, "새글")), ctx).unwrap().artifact;
            for artifact in [&old, &edited] {
                let bytes = self.engine.encode_native(artifact, ctx).unwrap().bytes;
                assert!(self.engine.verify_saved(artifact, &bytes, ctx).unwrap().diagnostics.iter().all(|d| !d.blocking));
                assert_eq!(self.labels(&self.open(&bytes, ctx).unwrap(), ctx), self.labels(&opened, ctx));
            }
        });
    }
}
