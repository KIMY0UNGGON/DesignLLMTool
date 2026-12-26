//! Canvas glue of the design-quality warnings. The rules live in `designllm-quality`, shared with the slides engine. Here
//! they run on every laid-out Canvas document as non-blocking warnings (`templates::design_warnings`). A built-in template draft
//! carries only its empty fields (`TEXT_PLACEHOLDER`, bug 10); with the fields filled it passes every rule. The tests below pin both.

use designllm_contracts::{CanvasDocument, Diagnostic, Rect};
use designllm_quality as design_quality;
use std::collections::BTreeMap;

#[cfg(test)]
#[path = "../../tests/common/mod.rs"]
mod test_support;

/// The design-quality warnings of a Canvas document. `frames` are its laid-out frames by node ID.
pub(crate) fn warnings(doc: &CanvasDocument, frames: &BTreeMap<String, Rect>) -> Vec<Diagnostic> {
    design_quality::design_quality_warnings(&doc.pages, frames)
}

#[cfg(test)]
mod tests {
    use super::super::{layout, templates};
    use super::*;
    use designllm_contracts::{Artifact, ArtifactBody, ArtifactKind, EngineAdapter, EngineContext, Gradient, GradientStop, Node, NodeExt, NodeKind, Page, RenderScene, Shadow, Size, Style, EMU_PER_CSS_PX};

    /// One text node with `text` on a page, under the id `a`.
    fn document(text: &str) -> CanvasDocument {
        let node = Node {
            id: "a".into(),
            kind: NodeKind::Text,
            bounds: Rect { x: 0, y: 0, width: 100, height: 40 },
            text: text.into(),
            style: Style::default(),
            asset: None,
            children: Vec::new(),
            layout: None,
            interactions: Vec::new(),
            variants: BTreeMap::new(),
            ext: NodeExt::default(),
        };
        let page = Page { id: "page".into(), size: Size { width: 1_000_000, height: 1_000_000 }, nodes: vec![node], notes: String::new(), name: None, role: None };
        CanvasDocument { pages: vec![page], ..Default::default() }
    }

    #[test]
    fn the_design_quality_rules_join_the_template_rules_as_non_blocking_warnings() {
        let mut frames = BTreeMap::new();
        frames.insert("a".to_string(), Rect { x: 0, y: 0, width: 100, height: 40 });
        let scene = RenderScene { pages: Vec::new(), font_fingerprint: String::new(), diagnostics: Vec::new(), metadata: BTreeMap::new(), links: Vec::new() };
        let found = templates::design_warnings(&document("🚀 Launch"), &scene, &frames);
        let emoji = found.iter().find(|d| d.code == "ICON_EMOJI").expect("the emoji warning");
        assert!(!emoji.blocking);
        assert_eq!(emoji.node_id.as_deref(), Some("a"));
    }

    #[test]
    fn canvas_validate_checks_shape_text_and_conservative_visual_edges() {
        let fonts = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
        let renderer = designllm_render::Renderer::bundled_only(&fonts).expect("bundled fonts");
        let assets = test_support::MemoryAssets::default();
        let context = EngineContext { assets: &assets, renderer: &renderer };
        let px = EMU_PER_CSS_PX;
        let validate = |nodes: Vec<Node>| {
            let doc = CanvasDocument { pages: vec![Page::new("page", Size { width: 1920 * px, height: 1080 * px })], ..Default::default() };
            let mut artifact = Artifact::new(ArtifactKind::Canvas, "test", crate::CANVAS_ENGINE_ID, ArtifactBody::Canvas(doc));
            let ArtifactBody::Canvas(document) = &mut artifact.body else { unreachable!() };
            document.pages[0].nodes = nodes;
            super::super::CanvasEngine.validate(&artifact, &context)
        };
        let make = |id: &str, kind, text: &str, x| {
            let mut node = test_support::node(id, kind, Rect { x: x * px, y: 0, width: 80 * px, height: 80 * px });
            node.text = text.into();
            node.style.opacity_milli = Some(1000);
            node
        };
        for kind in [NodeKind::Rectangle, NodeKind::Ellipse] {
            let diagnostics = validate(vec![make("shape", kind, "홍길동에게는", 0)]);
            assert!(diagnostics.iter().any(|d| d.code == "TEXT_PLACEHOLDER" && d.node_id.as_deref() == Some("shape")), "{diagnostics:?}");
            let diagnostics = validate(vec![make("shape", kind, "홍길동전", 0)]);
            assert!(!diagnostics.iter().any(|d| d.code == "TEXT_PLACEHOLDER"));
        }
        for (text, expected) in [("☀\u{FE0F} 날씨", true), ("∑\u{FE0F} 매출", false)] {
            let diagnostics = validate(vec![make("text", NodeKind::Text, text, 0)]);
            assert_eq!(diagnostics.iter().any(|d| d.code == "ICON_EMOJI"), expected, "{diagnostics:?}");
        }
        let mut background = make("bg", NodeKind::Rectangle, "", 2000);
        background.bounds.width = 1920 * px;
        background.bounds.height = 1080 * px;
        background.style.gradient = Some(Gradient { angle_millideg: 0, stops: vec![GradientStop { pos_milli: 0, color: "#7C3AED".into() }, GradientStop { pos_milli: 1000, color: "#4338CA".into() }] });
        assert!(!validate(vec![background.clone()]).iter().any(|d| d.code == "FILL_STOCK_GRADIENT"));
        background.bounds.x = 0;
        assert!(validate(vec![background]).iter().any(|d| d.code == "FILL_STOCK_GRADIENT"));
        let mut cards: Vec<Node> = (0..3).map(|i| {
            let mut card = make(&format!("card{i}"), NodeKind::Rectangle, "", i * 100);
            card.style.corner_radius = Some(16 * px);
            card.style.shadows = vec![Shadow { x: 0, y: 0, blur: 16 * px, spread: 0, color: "#00000000".into(), direction_60000ths: None, distance_emu: None }];
            card
        }).collect();
        // LAYOUT_REPEATED_CARDS is opt-in (taste advisory) so default CanvasEngine.validate stays quiet,
        // while explicit DesignQualityOptions { include_taste_advisories: true } detects visible card rows.
        assert!(!validate(cards.clone()).iter().any(|d| d.code == "LAYOUT_REPEATED_CARDS"));
        for card in &mut cards { card.style.shadows[0].color = "#00000080".into(); }
        assert!(!validate(cards.clone()).iter().any(|d| d.code == "LAYOUT_REPEATED_CARDS"));
        let page = Page { id: "page".into(), size: Size { width: 1920 * px, height: 1080 * px }, nodes: cards.clone(), notes: String::new(), name: None, role: None };
        let frames: BTreeMap<String, Rect> = cards.iter().map(|c| (c.id.clone(), c.bounds)).collect();
        let taste_opts = design_quality::DesignQualityOptions { include_taste_advisories: true };
        assert!(design_quality::design_quality_warnings_with_options(&[page], &frames, taste_opts).iter().any(|d| d.code == "LAYOUT_REPEATED_CARDS"));
    }

    /// The login input hints: a finished login screen shows them in its empty fields, so they are not fields to fill in.
    const FIELD_HINTS: &[&str] = &["login.email.placeholder", "login.password.placeholder"];

    /// The templates as created before bug 10 was fixed (5389522), saved as native project files. They are the old saved
    /// files of the fix, and the landing page is the original from before bug 20 replaced its nav, button and feature cards.
    const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/templates-5389522");

    /// Templates added after the fixtures were saved: they have no saved file of their own.
    const NEW_SINCE_FIXTURES: &[&str] = &[];

    /// The templates with a saved fixture, by file name.
    fn fixture_names() -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(FIXTURES)
            .expect("the fixture folder")
            .filter_map(|entry| entry.ok()?.file_name().to_str()?.strip_suffix(".designllm").map(str::to_owned))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn every_current_template_has_a_saved_fixture_or_is_marked_new() {
        let saved = fixture_names();
        for name in templates::TEMPLATES {
            assert!(saved.iter().any(|saved| saved == name) || NEW_SINCE_FIXTURES.contains(name), "{name} has no fixture and is not marked new");
        }
        assert!(saved.iter().any(|name| name == "landing_page"), "the landing original of bugs 10 to 13 and 20");
    }

    fn renderer() -> designllm_render::Renderer {
        let fonts = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
        designllm_render::Renderer::bundled_only(&fonts).expect("the bundled fonts")
    }

    fn all_nodes(nodes: &mut [Node], visit: &mut impl FnMut(&mut Node)) {
        for node in nodes {
            visit(node);
            all_nodes(&mut node.children, visit);
        }
    }

    /// Every node's id and text, in tree order.
    fn texts(doc: &CanvasDocument) -> Vec<(String, String)> {
        let mut doc = doc.clone();
        let mut out = Vec::new();
        for page in &mut doc.pages {
            all_nodes(&mut page.nodes, &mut |node| out.push((node.id.clone(), node.text.clone())));
        }
        out
    }

    /// The nodes whose text holds a bracket, less the login hints: what a draft must flag.
    fn bracketed(doc: &CanvasDocument) -> std::collections::BTreeSet<String> {
        texts(doc).into_iter().filter(|(id, text)| text.contains('[') && !FIELD_HINTS.contains(&id.as_str())).map(|(id, _)| id).collect()
    }

    /// The draft with every field filled: the brackets taken off (`[회사명] · [연락처]` becomes `회사명 · 연락처`).
    fn completed(doc: &CanvasDocument) -> CanvasDocument {
        let mut doc = doc.clone();
        for page in &mut doc.pages {
            all_nodes(&mut page.nodes, &mut |node| {
                if !FIELD_HINTS.contains(&node.id.as_str()) {
                    node.text = node.text.replace(['[', ']'], "");
                }
            });
        }
        doc
    }

    fn set_text(doc: &mut CanvasDocument, id: &str, text: &str) {
        let mut found = false;
        for page in &mut doc.pages {
            all_nodes(&mut page.nodes, &mut |node| {
                if node.id == id {
                    node.text = text.into();
                    found = true;
                }
            });
        }
        assert!(found, "no node {id}");
    }

    fn laid_out_warnings(doc: &CanvasDocument, renderer: &designllm_render::Renderer) -> Vec<Diagnostic> {
        let laid_out = layout::layout_pages(doc, renderer, None).expect("the layout");
        warnings(doc, &laid_out.frames)
    }

    fn placeholder_ids(found: &[Diagnostic]) -> std::collections::BTreeSet<String> {
        found.iter().filter(|d| d.code == "TEXT_PLACEHOLDER").filter_map(|d| d.node_id.clone()).collect()
    }

    /// Bug 10. A draft names every field node it still holds and nothing else; the same document with the fields filled passes
    /// every rule. The draft's fields are expected, so the clean check runs on the completed sample, not on the draft.
    #[test]
    fn the_built_in_template_drafts_flag_their_fields_and_the_completed_samples_pass() {
        let renderer = renderer();
        for name in templates::TEMPLATES {
            let size = templates::default_size(name).expect("a default size");
            let draft = templates::build(name, size).expect("the template document");
            let found = laid_out_warnings(&draft, &renderer);
            let other: Vec<String> = found.iter().filter(|d| d.code != "TEXT_PLACEHOLDER").map(|d| format!("{} at {:?}", d.code, d.node_id)).collect();
            assert!(other.is_empty(), "{name}: the draft carries other warnings: {other:#?}");
            assert_eq!(placeholder_ids(&found), bracketed(&draft), "{name}");
            assert!(!found.is_empty() || bracketed(&draft).is_empty(), "{name}");
            assert!(found.iter().all(|d| designllm_quality::severity_of(d) == designllm_quality::QualitySeverity::Error && !d.blocking));
            let done = laid_out_warnings(&completed(&draft), &renderer);
            let flagged: Vec<String> = done.iter().map(|d| format!("{} at {:?}", d.code, d.node_id)).collect();
            assert!(flagged.is_empty(), "{name}: the completed sample carries design-quality warnings: {flagged:#?}");
        }
    }

    #[test]
    fn both_poster_sizes_leave_room_for_the_hero_placeholder() {
        let renderer = renderer();
        for info in templates::catalog().into_iter().filter(|info| info.id == "poster_a3") {
            let doc = templates::build(&info.id, info.size.unwrap()).unwrap();
            let found = laid_out_warnings(&doc, &renderer);
            assert!(!found.iter().any(|d| d.code == "PADDING_CRAMPED"), "{found:?}");
        }
    }

    /// The review's false positives: a bracketed label before its value is text, not a field. The poster with its facts written
    /// as `[장소] 성수동 새봄홀` passes.
    #[test]
    fn bracketed_labels_before_their_values_are_not_fields() {
        let renderer = renderer();
        let size = templates::default_size("poster_a3").expect("a size");
        let mut doc = completed(&templates::build("poster_a3", size).expect("the poster"));
        set_text(&mut doc, "info.1.label", "[장소] 성수동 새봄홀");
        set_text(&mut doc, "info.2.label", "[주최] 새봄재단");
        set_text(&mut doc, "head.date", "[일시] 12월 20일 오후 2시");
        assert!(placeholder_ids(&laid_out_warnings(&doc, &renderer)).is_empty());
        set_text(&mut doc, "info.3.label", "[문의 번호]");
        assert_eq!(placeholder_ids(&laid_out_warnings(&doc, &renderer)).into_iter().collect::<Vec<_>>(), ["info.3.label"]);
    }

    /// The landing page of the record: the first check names every field node of the draft (derived from its brackets), a
    /// partial edit keeps the field it left, filling one node clears only that node, and filling or deleting every field clears
    /// them all.
    #[test]
    fn landing_page_fields_clear_one_node_at_a_time() {
        let renderer = renderer();
        let size = templates::default_size("landing_page").expect("a default size");
        let mut doc = templates::build("landing_page", size).expect("the landing page");
        let ids = |doc: &CanvasDocument| placeholder_ids(&laid_out_warnings(doc, &renderer));
        let expected = bracketed(&doc);
        assert!(["hero.title", "footer.text"].iter().all(|id| expected.contains(*id)), "{expected:?}");
        assert_eq!(ids(&doc), expected);
        let original_title = texts(&doc).into_iter().find(|(id, _)| id == "hero.title").expect("the title").1;
        set_text(&mut doc, "footer.text", "새봄 · [연락처]");
        let found = laid_out_warnings(&doc, &renderer);
        let footer = found.iter().find(|d| d.node_id.as_deref() == Some("footer.text")).expect("the footer still holds a field");
        assert_eq!(footer.params.get("fields"), Some(&serde_json::json!(["[연락처]"])));
        assert_eq!(placeholder_ids(&found), expected);
        set_text(&mut doc, "hero.title", "12월 18일까지 신청하세요");
        let after = ids(&doc);
        assert_eq!(after, expected.iter().filter(|id| *id != "hero.title").cloned().collect(), "only hero.title cleared");
        for id in &after {
            if id != "footer.text" {
                set_text(&mut doc, id, "무료 행사, 선착순 마감");
            }
        }
        assert_eq!(ids(&doc).into_iter().collect::<Vec<_>>(), ["footer.text"]);
        // The footer is optional: delete it instead of filling it.
        doc.pages[0].nodes.retain(|node| node.id != "footer");
        assert!(ids(&doc).is_empty(), "{:?}", laid_out_warnings(&doc, &renderer));
        // Undo of the title edit brings back its field.
        set_text(&mut doc, "hero.title", &original_title);
        assert_eq!(ids(&doc).into_iter().collect::<Vec<_>>(), ["hero.title"]);
    }

    /// Every bracket a template writes is a known field (or, as a whole text, a known button label), except the login hints,
    /// and every known field is written by a current template or by a saved one (the fixtures).
    #[test]
    fn the_known_template_fields_match_the_templates_and_the_saved_fixtures() {
        let mut documents: Vec<CanvasDocument> = templates::TEMPLATES
            .iter()
            .map(|name| templates::build(name, templates::default_size(name).expect("a size")).expect("a document"))
            .collect();
        for name in fixture_names() {
            documents.push(fixture(&name).1);
        }
        let mut written = std::collections::BTreeSet::new();
        for doc in &documents {
            for (id, text) in texts(doc) {
                if FIELD_HINTS.contains(&id.as_str()) {
                    assert!(design_quality::template_fields(&text).is_empty(), "{id} is a hint: {text}");
                    continue;
                }
                let mut rest = text.as_str();
                while let Some(start) = rest.find('[') {
                    let end = start + rest[start..].find(']').expect("a closed bracket");
                    let field = &rest[start..=end];
                    assert_eq!(design_quality::template_fields(field), [field], "{id}: {field} is not a known field");
                    written.insert(field.to_owned());
                    rest = &rest[end + 1..];
                }
            }
        }
        for entry in design_quality::TEMPLATE_FIELDS.iter().chain(design_quality::TEMPLATE_LABELS) {
            assert!(written.contains(*entry), "{entry} is written by no template and no saved fixture");
        }
    }

    /// A fixture opened as a saved project, and its document.
    fn fixture(name: &str) -> (Artifact, CanvasDocument) {
        let renderer = renderer();
        let assets = test_support::MemoryAssets::default();
        let context = EngineContext { assets: &assets, renderer: &renderer };
        let bytes = std::fs::read(format!("{FIXTURES}/{name}.designllm")).expect("the fixture");
        let asset = designllm_contracts::AssetStore::put(&assets, &bytes, super::super::CANVAS_NATIVE_MIME).expect("the asset");
        let input = designllm_contracts::OpenInput { kind: ArtifactKind::Canvas, title: name.into(), asset };
        let artifact = super::super::CanvasEngine.open(&input, &context).expect("the saved template opens");
        let ArtifactBody::Canvas(doc) = &artifact.body else { panic!("a canvas") };
        let doc = doc.clone();
        (artifact, doc)
    }

    /// Files saved from the templates before the fix carry no new metadata. Opened and checked by the engine, they name the
    /// same field nodes as a new draft; creating each template still succeeds (fields are normal in a draft).
    #[test]
    fn templates_saved_before_the_fix_name_their_field_nodes_and_creation_still_succeeds() {
        let renderer = renderer();
        let assets = test_support::MemoryAssets::default();
        let context = EngineContext { assets: &assets, renderer: &renderer };
        for name in fixture_names() {
            let (artifact, doc) = fixture(&name);
            let found = super::super::CanvasEngine.validate(&artifact, &context);
            assert!(found.iter().all(|d| !d.blocking), "{name}: {found:?}");
            assert!(!bracketed(&doc).is_empty(), "{name}");
            assert_eq!(placeholder_ids(&found), bracketed(&doc), "{name}");
        }
        for name in templates::TEMPLATES {
            let request = designllm_contracts::CreateRequest { kind: ArtifactKind::Canvas, title: (*name).into(), size: None, template: Some((*name).into()) };
            let created = super::super::CanvasEngine.create(&request, &context).expect("a template is created with its fields");
            assert_eq!(placeholder_ids(&super::super::CanvasEngine.validate(&created, &context)), bracketed(&templates::build(name, templates::default_size(name).expect("a size")).expect("a document")), "{name}");
        }
        let (_, landing) = fixture("landing_page");
        let fields: Vec<(String, String)> = texts(&landing).into_iter().filter(|(_, text)| text.contains('[')).collect();
        assert_eq!(fields.len(), 8, "the original landing page of bugs 10 to 13 and 20");
        assert!(texts(&landing).iter().any(|(id, text)| id == "hero.title" && text == "[핵심 가치 제안]"));
    }

    /// A plain Canvas document with zero v1.2 fields still receives design-quality diagnostics.
    #[test]
    fn canvas_without_v12_fields_still_reports_design_quality_warnings() {
        let fonts = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
        let renderer = designllm_render::Renderer::bundled_only(&fonts).expect("bundled fonts");
        let assets = test_support::MemoryAssets::default();
        let context = EngineContext { assets: &assets, renderer: &renderer };
        let px = EMU_PER_CSS_PX;

        let mut placeholder_text = test_support::node("placeholder", NodeKind::Text, Rect { x: 40 * px, y: 40 * px, width: 320 * px, height: 40 * px });
        placeholder_text.text = "Lorem ipsum".into();
        let mut stock_card = test_support::node("stock", NodeKind::Rectangle, Rect { x: 40 * px, y: 100 * px, width: 320 * px, height: 80 * px });
        stock_card.style.fill = "#3B82F6".into(); // Tailwind blue-500 (opt-in taste advisory)
        let mut emoji_text = test_support::node("emoji", NodeKind::Text, Rect { x: 40 * px, y: 200 * px, width: 320 * px, height: 40 * px });
        emoji_text.text = "🚀 Launch".into();
        let mut faint_text = test_support::node("faint", NodeKind::Text, Rect { x: 40 * px, y: 280 * px, width: 320 * px, height: 40 * px });
        faint_text.text = "Low contrast".into();
        faint_text.style.color = "#D0D0D0".into();

        let mut doc = CanvasDocument { pages: vec![Page::new("page", Size { width: 800 * px, height: 600 * px })], ..Default::default() };
        doc.pages[0].nodes = vec![placeholder_text, stock_card, emoji_text, faint_text];
        assert!(!crate::native::uses_v12(&doc), "fixture intentionally uses zero v1.2 fields");

        let artifact = Artifact::new(ArtifactKind::Canvas, "v11-only", crate::CANVAS_ENGINE_ID, ArtifactBody::Canvas(doc));
        let diagnostics = super::super::CanvasEngine.validate(&artifact, &context);
        assert!(diagnostics.iter().any(|d| d.code == "TEXT_PLACEHOLDER" && d.node_id.as_deref() == Some("placeholder")), "{diagnostics:?}");
        assert!(diagnostics.iter().any(|d| d.code == "ICON_EMOJI" && d.node_id.as_deref() == Some("emoji")), "{diagnostics:?}");
        assert!(diagnostics.iter().any(|d| d.code == "CONTRAST_LOW" && d.node_id.as_deref() == Some("faint")), "{diagnostics:?}");
        assert!(!diagnostics.iter().any(|d| d.code == "COLOR_STOCK_DEFAULT"), "taste-only stock colour rule is opt-in by default");
    }
}
