//! Bug 20: the landing template starts from a title, a lead, a body area and a contact footer, with no menu, button or feature
//! cards chosen for the user. The two scenes of the record run through the engine as a change would (create, apply, validate,
//! lay out page 0, export PNG and HTML), and the landing page saved before the change still opens and exports as it was.

use super::super::{layout, templates, CanvasEngine, CANVAS_NATIVE_MIME};
use designllm_contracts::{
    Artifact, ArtifactBody, ArtifactKind, AssetStore, CanvasDocument, CreateRequest, Diagnostic, Editability, EngineAdapter, EngineContext,
    ExportRequest, Interaction, LayoutSpec, Node, NodeExt, NodeKind, OpenInput, Operation, Primitive, Rect, RenderProfile, Style,
    EMU_PER_CSS_PX,
};
use designllm_quality::{severity_of, QualitySeverity, TEMPLATE_FIELDS, TEMPLATE_LABELS};
use std::collections::BTreeMap;

#[path = "../../tests/common/mod.rs"]
mod test_support;

const PX: i64 = EMU_PER_CSS_PX;
/// The padding of a row of cards (`feature_row`), so the hug height is checked with it.
const ROW_PAD: i64 = 16 * PX;
const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/templates-5389522/landing_page.designllm");

fn renderer() -> designllm_render::Renderer {
    let fonts = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
    designllm_render::Renderer::bundled_only(&fonts).expect("the bundled fonts")
}

fn doc(artifact: &Artifact) -> &CanvasDocument {
    let ArtifactBody::Canvas(doc) = &artifact.body else { panic!("a canvas") };
    doc
}

fn flatten(nodes: &[Node]) -> Vec<&Node> {
    let mut out = Vec::new();
    for node in nodes {
        out.push(node);
        out.extend(flatten(&node.children));
    }
    out
}

fn create_landing(context: &EngineContext<'_>) -> Artifact {
    let request = CreateRequest { kind: ArtifactKind::Canvas, title: "신청 기한".into(), size: None, template: Some("landing_page".into()) };
    CanvasEngine.create(&request, context).expect("the landing page is created")
}

fn set_text(id: &str, text: &str) -> Operation {
    Operation::SetText { node_id: id.into(), text: text.into() }
}

fn apply(artifact: &Artifact, operations: &[Operation], context: &EngineContext<'_>) -> Artifact {
    CanvasEngine.prepare_change(artifact, operations, context).expect("the change applies").artifact
}

fn export(artifact: &Artifact, format: &str, pages: Option<Vec<u32>>, context: &EngineContext<'_>) -> Vec<u8> {
    let request = ExportRequest {
        profile: RenderProfile { dpi: 96, transparent: false },
        page_indices: pages,
        ..ExportRequest::new(artifact.id.clone(), artifact.revision, format, Editability::None)
    };
    CanvasEngine.export(artifact, &request, context).unwrap_or_else(|error| panic!("{format} export: {error:?}")).bytes
}

fn html(artifact: &Artifact, context: &EngineContext<'_>) -> String {
    String::from_utf8(export(artifact, "html", None, context)).expect("HTML is UTF-8")
}

fn errors(found: &[Diagnostic]) -> Vec<String> {
    found.iter().filter(|d| severity_of(d) == QualitySeverity::Error || d.blocking).map(|d| format!("{} at {:?}: {}", d.code, d.node_id, d.message)).collect()
}

/// Every node of page 0 is laid out inside the page, and every text node that has text is drawn there.
fn assert_drawn_on_the_page(artifact: &Artifact, renderer: &designllm_render::Renderer, context: &EngineContext<'_>) {
    let document = doc(artifact);
    let page = &document.pages[0];
    let sheet = Rect { x: 0, y: 0, width: page.size.width, height: page.size.height };
    let frames = layout::layout_pages(document, renderer, None).expect("the layout").frames;
    for node in flatten(&page.nodes) {
        let frame = frames.get(&node.id).unwrap_or_else(|| panic!("{} is not laid out", node.id));
        assert!(
            frame.x >= 0 && frame.y >= 0 && frame.x + frame.width <= sheet.width && frame.y + frame.height <= sheet.height && frame.width > 0 && frame.height > 0,
            "{} is not on the page: {frame:?}",
            node.id
        );
    }
    let scene = CanvasEngine.layout(artifact, context).expect("page 0 lays out");
    let drawn: Vec<(&str, &str)> = scene.pages[0]
        .primitives
        .iter()
        .filter_map(|primitive| match primitive {
            Primitive::Text { node_id, text, .. } => Some((node_id.as_str(), text.as_str())),
            _ => None,
        })
        .collect();
    for node in flatten(&page.nodes).into_iter().filter(|node| node.kind == NodeKind::Text && !node.text.is_empty()) {
        let first_line = node.text.lines().next().unwrap_or_default();
        let first_word = first_line.split_whitespace().next().unwrap_or_default();
        assert!(drawn.iter().any(|(id, text)| *id == node.id && text.contains(first_word)), "{} is not drawn: {drawn:?}", node.id);
    }
    let png = export(artifact, "png", Some(vec![0]), context);
    assert!(png.starts_with(b"\x89PNG"), "page 0 renders to PNG");
}

/// The field texts a template writes, as they would remain in an export.
fn field_texts() -> impl Iterator<Item = &'static str> {
    TEMPLATE_FIELDS.iter().chain(TEMPLATE_LABELS).copied()
}

/// The layout rules the HTML gives the node `id` (those with its position), base rule first, then the breakpoint ones.
fn layout_rules(page: &str, id: &str) -> Vec<String> {
    let tag = page.find(&format!("data-dlm-id=\"{id}\"")).unwrap_or_else(|| panic!("{id} is exported"));
    let open = page[..tag].rfind("class=\"").expect("a class") + 7;
    let class = &page[open..open + page[open..].find(['"', ' ']).expect("the class end")];
    let selector = format!(".{class} {{");
    page.match_indices(&selector)
        .map(|(at, _)| page[at + selector.len()..at + selector.len() + page[at + selector.len()..].find('}').expect("the rule end")].trim().to_owned())
        .filter(|rule| rule.contains("position:"))
        .collect()
}

/// The CSS px of `property` in a rule (`padding:24px` gives [24], `padding:0px 24px 0px 24px` gives [0, 24, 0, 24]).
fn px_values(rule: &str, property: &str) -> Vec<f64> {
    let start = rule.find(&format!(";{property}:")).map(|at| at + 1).or_else(|| rule.starts_with(&format!("{property}:")).then_some(0)).unwrap_or_else(|| panic!("{property} in {rule}"));
    let value = &rule[start + property.len() + 1..];
    value[..value.find(';').unwrap_or(value.len())].split_whitespace().map(|v| v.trim_end_matches("px").parse::<f64>().expect("a px value")).collect()
}

/// Bug 20 review: the HTML scales the page to the screen but keeps type sizes, so a wide fixed side padding left a few characters
/// per line on a phone. The sections now have a 24 px inset below 1024 px (wider from there), and the texts are as wide as their
/// text up to a measure (`max-width`), never a fixed width. Checked in the exported CSS (a headless browser at 390 and 768 px
/// showed the same, see the record).
#[test]
fn the_landing_html_keeps_its_texts_readable_on_a_narrow_screen() {
    let renderer = renderer();
    let assets = test_support::MemoryAssets::default();
    let context = EngineContext { assets: &assets, renderer: &renderer };
    let page = html(&create_landing(&context), &context);
    for section in ["hero", "body", "footer"] {
        let rules = layout_rules(&page, section);
        assert_eq!(rules.len(), 2, "{section}: a narrow and a wide rule: {rules:?}");
        assert!(px_values(&rules[0], "padding").iter().all(|v| *v <= 24.0), "{section}: narrow inset {}", rules[0]);
        assert!(page.contains("@container (min-width: 1024px)"), "the wide rules start at 1024 px");
    }
    for (text, measure) in [("hero.title", 960.0), ("hero.sub", 800.0), ("body.text", 720.0), ("footer.text", 720.0)] {
        for rule in layout_rules(&page, text) {
            assert!(rule.contains("width:fit-content"), "{text}: {rule}");
            assert_eq!(px_values(&rule, "max-width"), [measure], "{text}: {rule}");
            assert!(!rule.contains(";width:") || !rule.split(";width:").nth(1).is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit())), "{text} has a fixed width: {rule}");
        }
    }
    assert!(layout_rules(&page, "footer.text").iter().all(|rule| rule.contains("align-self:center")), "the contact line is centred in its band");
}

/// The landing page a new document starts from: its nodes, no interaction, no button or tab, no icon.
#[test]
fn the_landing_template_starts_from_a_title_a_lead_a_body_and_a_contact_footer() {
    let renderer = renderer();
    let assets = test_support::MemoryAssets::default();
    let context = EngineContext { assets: &assets, renderer: &renderer };
    let created = create_landing(&context);
    let document = doc(&created);
    assert_eq!(document.pages.len(), 1);
    assert_eq!(Some(document.pages[0].size), templates::default_size("landing_page"), "the default size stays 1440 x 1600 px");
    let nodes = flatten(&document.pages[0].nodes);
    let ids: Vec<&str> = nodes.iter().map(|node| node.id.as_str()).collect();
    assert_eq!(ids, ["page-bg", "hero", "hero.title", "hero.sub", "body", "body.text", "footer", "footer.text"]);
    for node in &nodes {
        assert!(node.interactions.is_empty(), "{} has an interaction", node.id);
        assert!(node.ext.name.is_none(), "{} is named {:?}", node.id, node.ext.name);
        assert!(node.ext.icon.is_none() && node.kind != NodeKind::Path, "{} is an icon", node.id);
        assert_eq!(node.ext.locked, None, "{} is locked", node.id);
    }
    // The body is a column, so content the user brings stacks in it.
    let body = nodes.iter().find(|node| node.id == "body").expect("the body");
    assert_eq!(body.layout.as_ref().map(|layout| layout.mode.as_str()), Some("column"));
    // The draft itself is laid out on its page and renders.
    assert_drawn_on_the_page(&created, &renderer, &context);
    // The fixed size is still the only one accepted.
    let other = designllm_contracts::Size { width: 1280 * PX, height: 1600 * PX };
    let request = CreateRequest { kind: ArtifactKind::Canvas, title: "x".into(), size: Some(other), template: Some("landing_page".into()) };
    assert!(CanvasEngine.create(&request, &context).is_err());
    assert!(templates::catalog().iter().any(|info| info.id == "landing_page" && info.preset.is_none() && info.size == templates::default_size("landing_page")));
}

/// Scene 1 of the record: an event notice with only its name, deadline and contact email. Filled through the change API, it has
/// no pricing menu, feature badge or button without a destination, nothing left off the page, and no quality error.
#[test]
fn an_information_only_event_notice_fills_the_template_without_inventing_structure() {
    let renderer = renderer();
    let assets = test_support::MemoryAssets::default();
    let context = EngineContext { assets: &assets, renderer: &renderer };
    let created = create_landing(&context);
    let filled = apply(
        &created,
        &[
            set_text("hero.title", "새봄 겨울 워크숍"),
            set_text("hero.sub", "신청 마감 12월 18일(목) 오후 6시"),
            set_text("body.text", "신청서를 받은 순서대로 자리를 배정합니다. 마감 뒤에는 대기 명단으로 접수합니다."),
            set_text("footer.text", "문의 hello@saebom.kr"),
        ],
        &context,
    );
    let found = CanvasEngine.validate(&filled, &context);
    assert!(errors(&found).is_empty(), "{:#?}", errors(&found));
    // Not only no error: no warning or advisory either (placeholder, contrast, clipping, layout).
    assert!(found.is_empty(), "{found:#?}");
    assert_drawn_on_the_page(&filled, &renderer, &context);

    let page = html(&filled, &context);
    for text in ["새봄 겨울 워크숍", "신청 마감 12월 18일(목) 오후 6시", "hello@saebom.kr"] {
        assert!(page.contains(text), "{text} is in the HTML");
    }
    for absent in ["요금", "시작하기", "첫 번째 기능", "data-dlm-id=\"nav", "data-dlm-id=\"feature", "badge", "<button"] {
        assert!(!page.contains(absent), "{absent} is in the HTML");
    }
    assert!(!page.contains("<a "), "no link: the user gave no destination");
    for field in field_texts() {
        assert!(!page.contains(field), "{field} is left in the HTML");
    }

    // Short content: the page is shortened (set_page_size) and the sections below the hero moved up (set_geometry), with no
    // content added. The result is as clean, everything stays on the shorter page, and the HTML takes its proportion.
    let page_id = doc(&filled).pages[0].id.clone();
    let px_rect = |x: i64, y: i64, w: i64, h: i64| Rect { x: x * PX, y: y * PX, width: w * PX, height: h * PX };
    let shortened = apply(
        &filled,
        &[
            Operation::SetPageSize { page_id, size: designllm_contracts::Size { width: 1440 * PX, height: 1040 * PX } },
            Operation::SetGeometry { node_id: "page-bg".into(), bounds: px_rect(0, 0, 1440, 1040) },
            Operation::SetGeometry { node_id: "body".into(), bounds: px_rect(0, 560, 1440, 320) },
            Operation::SetGeometry { node_id: "footer".into(), bounds: px_rect(0, 880, 1440, 160) },
        ],
        &context,
    );
    let found = CanvasEngine.validate(&shortened, &context);
    assert!(found.is_empty(), "{found:#?}");
    assert_drawn_on_the_page(&shortened, &renderer, &context);
    let page = html(&shortened, &context);
    assert!(page.contains(&format!("aspect-ratio:{} / {}", 1440 * PX, 1040 * PX)), "the HTML page takes the new height");
}

/// Three plain cards with a title and a sentence each, in a `row` or a 3-column `grid` that hugs its height: what a user adds
/// when the content has three features. `stored` is the width the cards are saved with (a `fill` card is drawn at its share).
fn feature_row(features: &[(&str, &str)], mode: &str, stored: i64) -> Node {
    let text = |id: String, text: &str, size: i64, bold: bool| Node {
        id,
        kind: NodeKind::Text,
        bounds: Rect { x: 0, y: 0, width: 1, height: 1 },
        text: text.into(),
        style: Style { font_size: size * PX, color: "#1C1C1C".into(), bold, line_height_milli: Some(1500), ..Style::default() },
        asset: None,
        children: Vec::new(),
        layout: Some(LayoutSpec { width_mode: "fill".into(), height_mode: "hug".into(), ..Default::default() }),
        interactions: Vec::new(),
        variants: BTreeMap::new(),
        ext: NodeExt::default(),
    };
    let cards = features
        .iter()
        .enumerate()
        .map(|(i, (title, body))| Node {
            id: format!("feature-{}", i + 1),
            kind: NodeKind::Rectangle,
            bounds: Rect { x: 0, y: 0, width: stored, height: 1 },
            text: String::new(),
            style: Style { fill: "#F6F6F5".into(), stroke_width: 0, ..Style::default() },
            asset: None,
            children: vec![text(format!("feature-{}.title", i + 1), title, 20, true), text(format!("feature-{}.body", i + 1), body, 16, false)],
            layout: Some(LayoutSpec { mode: "column".into(), gap: 8 * PX, padding_sides: Some([24 * PX; 4]), align: "start".into(), width_mode: "fill".into(), height_mode: "hug".into(), ..Default::default() }),
            interactions: Vec::new(),
            variants: BTreeMap::new(),
            ext: NodeExt::default(),
        })
        .collect();
    Node {
        id: "features".into(),
        kind: NodeKind::Rectangle,
        bounds: Rect { x: 0, y: 0, width: 1, height: 1 },
        text: String::new(),
        style: Style { fill: "#FFFFFF".into(), stroke_width: 0, ..Style::default() },
        asset: None,
        children: cards,
        layout: Some(LayoutSpec { mode: mode.into(), grid_columns: (mode == "grid").then_some(3), padding_sides: (mode == "row").then_some([ROW_PAD; 4]), gap: 24 * PX, align: "start".into(), width_mode: "fill".into(), height_mode: "hug".into(), ..Default::default() }),
        interactions: Vec::new(),
        variants: BTreeMap::new(),
        ext: NodeExt::default(),
    }
}

/// A button that opens `url`: a named container with a label, as the old template's button was built, but with a destination.
fn signup_button(url: &str) -> Node {
    let label = Node {
        id: "signup.label".into(),
        kind: NodeKind::Text,
        bounds: Rect { x: 0, y: 0, width: 1, height: 1 },
        text: "사전 신청하기".into(),
        style: Style { font_size: 18 * PX, color: "#FFFFFF".into(), bold: true, align: "center".into(), ..Style::default() },
        asset: None,
        children: Vec::new(),
        layout: Some(LayoutSpec { width_mode: "hug".into(), height_mode: "hug".into(), ..Default::default() }),
        interactions: Vec::new(),
        variants: BTreeMap::new(),
        ext: NodeExt::default(),
    };
    Node {
        id: "signup".into(),
        kind: NodeKind::Rectangle,
        bounds: Rect { x: 0, y: 0, width: 240 * PX, height: 56 * PX },
        text: String::new(),
        style: Style { fill: "#1C1C1C".into(), stroke_width: 0, corner_radius: Some(8 * PX), ..Style::default() },
        asset: None,
        children: vec![label],
        layout: Some(LayoutSpec { mode: "row".into(), justify: Some(designllm_contracts::Justify::Center), align: "center".into(), ..Default::default() }),
        interactions: vec![Interaction::OpenUrl { url: url.into() }],
        variants: BTreeMap::new(),
        ext: NodeExt { name: Some("button".into()), ..NodeExt::default() },
    }
}

/// Scene 2 of the record: a product with three real features and a real signup address. The features go into the body as
/// editable nodes, the button carries an OpenUrl, and the exported HTML links to the address.
#[test]
fn a_product_with_three_features_and_a_signup_address_adds_them_to_the_body() {
    let renderer = renderer();
    let assets = test_support::MemoryAssets::default();
    let context = EngineContext { assets: &assets, renderer: &renderer };
    let created = create_landing(&context);
    let page_id = doc(&created).pages[0].id.clone();
    let url = "https://saebom.example/signup?from=landing";
    let features = [("자동 백업", "매일 밤 문서를 암호화해 보관합니다."), ("공동 편집", "같은 문서를 다섯 명까지 함께 고칩니다."), ("오프라인 작업", "연결이 끊겨도 편집을 이어 갑니다.")];
    let filled = apply(
        &created,
        &[
            set_text("hero.title", "새봄 노트"),
            set_text("hero.sub", "팀 문서를 한곳에서 쓰고 고칩니다."),
            set_text("body.text", "베타 기간에는 모든 기능을 무료로 씁니다."),
            set_text("footer.text", "새봄 · hello@saebom.kr"),
            Operation::AddNode { page_id: page_id.clone(), parent_id: Some("body".into()), node: feature_row(&features, "grid", 1) },
            Operation::AddNode { page_id, parent_id: Some("body".into()), node: signup_button(url) },
        ],
        &context,
    );
    let body = flatten(&doc(&filled).pages[0].nodes).into_iter().find(|node| node.id == "body").expect("the body");
    assert_eq!(body.children.iter().map(|node| node.id.as_str()).collect::<Vec<_>>(), ["body.text", "features", "signup"]);
    let found = CanvasEngine.validate(&filled, &context);
    assert!(errors(&found).is_empty(), "{:#?}", errors(&found));
    // No placeholder, touch-target, outside-parent or off-page finding, nor any other.
    assert!(found.is_empty(), "{found:#?}");
    assert_drawn_on_the_page(&filled, &renderer, &context);

    let page = html(&filled, &context);
    for (title, body) in features {
        assert!(page.contains(title) && page.contains(body), "{title} is in the HTML");
    }
    let href = format!("href=\"{}\"", url.replace('&', "&amp;"));
    assert_eq!(page.matches(&href).count(), 1, "the button links to the signup address");
    assert_eq!(page.matches("<a ").count(), page.matches("href=\"https://").count(), "every link has its destination");
    assert!(page.contains("사전 신청하기"));
    // The same change on the next edit: the link stays an ordinary editable interaction.
    let moved = apply(&filled, &[Operation::SetInteraction { node_id: "signup".into(), interaction: Interaction::OpenUrl { url: "https://saebom.example/beta".into() } }], &context);
    let page = html(&moved, &context);
    assert!(page.contains("href=\"https://saebom.example/beta\"") && !page.contains(&href));
}

/// The review of bug 20: three `fill` cards in a `row` that hugs its height. The row is as tall as its tallest card, measured at
/// the width the card is drawn (not the width it is saved with: 1 EMU made the row 1040 px for 182 px cards and pushed the button
/// off the page; 400 px made it shorter than the cards so the button covered them). The button sits below the cards, and
/// nothing is clipped, off the page or outside its parent.
#[test]
fn cards_in_a_hugging_row_are_measured_at_the_width_they_are_drawn() {
    let renderer = renderer();
    let assets = test_support::MemoryAssets::default();
    let context = EngineContext { assets: &assets, renderer: &renderer };
    let features = [("자동 백업", "매일 밤 문서를 암호화해 보관합니다."), ("공동 편집", "같은 문서를 다섯 명까지 함께 고칩니다. 편집 기록은 30일 동안 남습니다."), ("오프라인 작업", "연결이 끊겨도 편집을 이어 갑니다.")];
    for stored in [1, 400 * PX] {
        let created = create_landing(&context);
        let page_id = doc(&created).pages[0].id.clone();
        let filled = apply(
            &created,
            &[
                set_text("hero.title", "새봄 노트"),
                set_text("hero.sub", "팀 문서를 한곳에서 쓰고 고칩니다."),
                set_text("body.text", "베타 기간에는 모든 기능을 무료로 씁니다."),
                set_text("footer.text", "새봄 · hello@saebom.kr"),
                Operation::AddNode { page_id: page_id.clone(), parent_id: Some("body".into()), node: feature_row(&features, "row", stored) },
                Operation::AddNode { page_id, parent_id: Some("body".into()), node: signup_button("https://saebom.example/signup") },
            ],
            &context,
        );
        let frames = layout::layout_pages(doc(&filled), &renderer, None).expect("the layout").frames;
        let frame = |id: &str| *frames.get(id).unwrap_or_else(|| panic!("{id} is laid out"));
        let row = frame("features");
        let cards: Vec<Rect> = (1..=3).map(|n| frame(&format!("feature-{n}"))).collect();
        let tallest = cards.iter().map(|card| card.height).max().expect("three cards");
        assert_eq!(row.height, tallest + 2 * ROW_PAD, "stored {stored}: the row hugs its tallest card and its padding");
        for (n, card) in cards.iter().enumerate() {
            assert!(card.y >= row.y && card.y + card.height <= row.y + row.height, "stored {stored}: card {} is inside the row", n + 1);
            for part in ["title", "body"] {
                let text = frame(&format!("feature-{}.{part}", n + 1));
                assert!(text.y + text.height <= card.y + card.height, "stored {stored}: the {part} of card {} is inside it", n + 1);
            }
        }
        let button = frame("signup");
        assert!(button.y >= row.y + row.height, "stored {stored}: the button is below the cards ({button:?}, row {row:?})");
        let found = CanvasEngine.validate(&filled, &context);
        assert!(found.is_empty(), "stored {stored}: {found:#?}");
        assert_drawn_on_the_page(&filled, &renderer, &context);
    }
}

/// A landing page saved before the change (the bug 10 fixture, 5389522) opens with every node it had, exports them to HTML
/// unchanged, and takes a title edit and a link on its old button.
#[test]
fn a_landing_page_saved_before_the_change_keeps_its_nodes_links_and_edits() {
    let renderer = renderer();
    let assets = test_support::MemoryAssets::default();
    let context = EngineContext { assets: &assets, renderer: &renderer };
    let bytes = std::fs::read(FIXTURE).expect("the saved landing page");
    let asset = assets.put(&bytes, CANVAS_NATIVE_MIME).expect("the asset");
    let saved = CanvasEngine.open(&OpenInput { kind: ArtifactKind::Canvas, title: "신청 기한".into(), asset }, &context).expect("the saved landing page opens");
    let nodes: Vec<(String, String)> = flatten(&doc(&saved).pages[0].nodes).into_iter().map(|node| (node.id.clone(), node.text.clone())).collect();
    assert_eq!(nodes.len(), 30, "the 30 nodes of the record");
    for (id, text) in [("nav.link-2", "요금"), ("hero.title", "[핵심 가치 제안]"), ("hero.cta.label", "[시작하기]"), ("feature-1.title", "첫 번째 기능"), ("footer.text", "[회사명] · [연락처]")] {
        assert!(nodes.iter().any(|(i, t)| i == id && t == text), "{id} keeps {text}");
    }
    assert!(flatten(&doc(&saved).pages[0].nodes).iter().any(|node| node.id == "feature-3.icon" && node.ext.icon.as_ref().is_some_and(|icon| icon.name == "lock")));
    // Opening changes nothing: saving it again gives the same document.
    let encoded = CanvasEngine.encode_native(&saved, &context).expect("it saves");
    let again = CanvasEngine
        .open(&OpenInput { kind: ArtifactKind::Canvas, title: "신청 기한".into(), asset: assets.put(&encoded.bytes, CANVAS_NATIVE_MIME).expect("the asset") }, &context)
        .expect("the saved copy opens");
    assert_eq!(serde_json::to_value(doc(&again)).expect("json"), serde_json::to_value(doc(&saved)).expect("json"));

    let page = html(&saved, &context);
    for (id, text) in &nodes {
        assert!(page.contains(&format!("data-dlm-id=\"{id}\"")), "{id} is exported");
        if !text.is_empty() {
            assert!(page.contains(&text.replace('&', "&amp;")), "{id} keeps its text {text}");
        }
    }
    // An edit and a link on the old button, as a user of the older template makes them.
    let url = "https://saebom.example/apply";
    let edited = apply(
        &saved,
        &[
            set_text("hero.title", "12월 18일까지 신청하세요"),
            Operation::SetInteraction { node_id: "hero.cta".into(), interaction: Interaction::OpenUrl { url: url.into() } },
        ],
        &context,
    );
    let page = html(&edited, &context);
    assert!(page.contains("12월 18일까지 신청하세요") && page.contains(&format!("href=\"{url}\"")) && page.contains("data-dlm-id=\"feature-2\""));
}
