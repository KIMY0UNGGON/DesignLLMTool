use super::super::properties::{unit_for, Unit};
use super::*;
use designllm_contracts::{Point, Rect as Bounds};

#[derive(Clone, Debug, Default)]
pub(super) struct Target {
    pub id: String,
    pub page: Option<u32>,
    pub bounds: Option<Bounds>,
    pub old: Option<(u32, Bounds)>,
    pub range: Option<(u32, u32)>,
    // A later operation on this same object makes the final document frame unsuitable for this step.
    pub intermediate: bool,
    pub first: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Action {
    Select,
    Create,
    /// A position change with the size kept.
    Move,
    /// A size change (the position may change too).
    Resize,
    Delete,
    Text,
    Visit,
}

#[derive(Clone, Debug)]
pub(super) struct Step {
    pub action: Action,
    pub label: String,
    pub targets: Vec<Target>,
}

#[derive(Clone, Debug, Default)]
struct Object {
    target: Target,
    name: String,
    text: String,
    origin: Point,
}

fn node_name(n: &Node) -> &'static str {
    match n.kind {
        NodeKind::Rectangle => "사각형",
        NodeKind::Text => "텍스트",
        NodeKind::Ellipse => "타원",
        NodeKind::Line => "선",
        NodeKind::Image => "이미지",
        NodeKind::Group => "그룹",
        NodeKind::Path => "경로",
        NodeKind::Video => "동영상",
    }
}

type Objects = HashMap<String, Object>;

fn add_nodes(out: &mut Objects, nodes: &[Node], page: u32, origin: Point) {
    for n in nodes {
        let b = Bounds { x: origin.x.saturating_add(n.bounds.x), y: origin.y.saturating_add(n.bounds.y), ..n.bounds };
        let target = Target { id: n.id.clone(), page: Some(page), bounds: Some(b), ..Default::default() };
        out.insert(
            n.id.clone(),
            Object {
                target,
                name: n.ext.name.as_deref().filter(|s| !s.is_empty()).map_or_else(|| node_name(n).into(), brief),
                text: n.text.clone(),
                origin,
            },
        );
        add_nodes(out, &n.children, page, Point { x: b.x, y: b.y });
    }
}

fn objects(doc: Option<&Artifact>) -> Objects {
    let mut out = Objects::new();
    match doc.map(|d| &d.body) {
        Some(ArtifactBody::Canvas(designllm_contracts::CanvasDocument { pages, .. }))
        | Some(ArtifactBody::Slides(designllm_contracts::SlideDocument { pages, .. })) => {
            for (i, p) in pages.iter().enumerate() {
                let target = Target { id: p.id.clone(), page: Some(i as u32), ..Default::default() };
                out.insert(p.id.clone(), Object { target, name: "페이지".into(), ..Default::default() });
                add_nodes(&mut out, &p.nodes, i as u32, Point { x: 0, y: 0 });
            }
        }
        Some(ArtifactBody::Figure(fig)) => {
            for p in &fig.panels {
                let target = Target { id: p.id.clone(), page: Some(0), bounds: Some(p.bounds), ..Default::default() };
                out.insert(
                    p.id.clone(),
                    Object {
                        target,
                        name: if p.label.is_empty() { "패널".into() } else { p.label.clone() },
                        ..Default::default()
                    },
                );
                if let designllm_contracts::PanelBody::Diagram(d) = &p.body {
                    add_nodes(&mut out, &d.nodes, 0, Point { x: p.bounds.x, y: p.bounds.y });
                }
            }
        }
        Some(ArtifactBody::Flow(flow)) => {
            for s in &flow.sections {
                flow_objects(&s.blocks, &mut out);
            }
        }
        _ => {}
    }
    out
}

fn flow_objects(blocks: &[FlowBlock], out: &mut Objects) {
    for block in blocks {
        match block {
            FlowBlock::Paragraph(p) => {
                out.insert(
                    p.id.clone(),
                    Object {
                        target: id_target(&p.id),
                        name: "문단".into(),
                        text: doc_tree::paragraph_text(p),
                        ..Default::default()
                    },
                );
            }
            FlowBlock::Table(table) => {
                for (r, row) in table.rows.iter().enumerate() {
                    for (c, cell) in row.iter().enumerate() {
                        let obj = Object {
                            target: id_target(&cell.id),
                            name: format!("표 {}행 {}열", r + 1, c + 1),
                            ..Default::default()
                        };
                        out.insert(format!("{}!{r},{c}", table.id), obj.clone());
                        out.insert(cell.id.clone(), obj);
                        flow_objects(&cell.blocks, out);
                    }
                }
            }
            _ => {}
        }
    }
}

fn id_target(id: &str) -> Target {
    Target { id: id.into(), ..Default::default() }
}
fn brief(text: &str) -> String {
    text.chars().take(32).map(|c| if c.is_control() { ' ' } else { c }).collect()
}
fn changed_range(old: &str, new: &str) -> (u32, u32) {
    let a: Vec<_> = old.graphemes(true).collect();
    let b: Vec<_> = new.graphemes(true).collect();
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suffix = a[start..].iter().rev().zip(b[start..].iter().rev()).take_while(|(x, y)| x == y).count();
    (start as u32, (b.len() - suffix) as u32)
}

/// Whether a change of bounds changes the size (the width or the height), not only the position.
fn resized(was: Option<Bounds>, now: Option<Bounds>) -> bool {
    matches!((was, now), (Some(a), Some(b)) if a.width != b.width || a.height != b.height)
}

/// A step's label. Its numbers are in the unit the inspector shows for the document's kind (`unit_for`), and that unit's name
/// comes after them: `생성 · 사각형 120×40 · (48, 96) px`.
fn step(action: Action, object: &Object, unit: Unit) -> Step {
    let kind = &object.name;
    let text = brief(&object.text);
    let scale = unit.emu();
    let at = |emu: f64| format!("{:.*}", unit.decimals(), emu / scale);
    let name = unit.label();
    let label = match (action, object.target.bounds) {
        (Action::Create, Some(b)) => format!(
            "생성 · {kind} {}×{} · ({}, {}) {name}",
            at(b.width as f64),
            at(b.height as f64),
            at(b.x as f64),
            at(b.y as f64)
        ),
        (Action::Move, Some(b)) => format!("이동 {kind} → ({}, {}) {name}", at(b.x as f64), at(b.y as f64)),
        (Action::Resize, Some(now)) => match object.target.old.map(|(_, was)| was) {
            Some(was) => format!(
                "크기 변경 · {kind} {}×{} → {}×{} {name}",
                at(was.width as f64),
                at(was.height as f64),
                at(now.width as f64),
                at(now.height as f64)
            ),
            None => format!("크기 변경 · {kind} {}×{} {name}", at(now.width as f64), at(now.height as f64)),
        },
        (Action::Create, _) => format!("생성 {kind}"),
        (Action::Delete, _) => format!("삭제 {kind}"),
        (Action::Text, _) => format!("수정 {kind} '{text}'"),
        _ => format!("변경 {kind}"),
    };
    Step { action, label, targets: vec![object.target.clone()] }
}

pub(super) fn derive(event: &Activity, before: Option<&Artifact>, after: Option<&Artifact>) -> Vec<Step> {
    let mut current = objects(before);
    let final_objects = objects(after);
    let kind = after.or(before).map(|a| a.kind);
    let workbook = kind.is_some_and(ArtifactKind::is_workbook);
    let unit = kind.map_or(Unit::Px, unit_for);
    let lookup = |id: &str, current: &Objects| {
        current.get(id).or_else(|| final_objects.get(id)).cloned().unwrap_or_else(|| Object {
            target: id_target(id),
            name: if workbook { format!("셀 {id}") } else { brief(id) },
            ..Default::default()
        })
    };
    let mut steps = Vec::new();
    for op in &event.operations {
        let code = op["op"].as_str().unwrap_or("");
        if code == "arrange_panels" {
            for (id, value) in op["bounds"].as_object().into_iter().flatten() {
                let Ok(bounds) = Bounds::deserialize(value) else { continue };
                let mut obj = lookup(id, &current);
                obj.target.old = obj.target.page.zip(obj.target.bounds);
                obj.target.bounds = Some(bounds);
                steps.push(step(Action::Move, &obj, unit));
                obj.target.old = None;
                current.insert(id.clone(), obj);
            }
            continue;
        }
        if code == "insert_page" {
            let page = &op["page"];
            if let Some(nodes) = page["nodes"].as_array() {
                let index = op["index"].as_u64().unwrap_or(0) as u32;
                for n in nodes {
                    if let Ok(node) = Node::deserialize(n) {
                        add_nodes(&mut current, std::slice::from_ref(&node), index, Point { x: 0, y: 0 });
                        created_steps(&node, &current, unit, &mut steps);
                    }
                }
                if !nodes.is_empty() {
                    continue;
                }
            }
        }
        let edit = &op["edit"];
        let mut ids: Vec<String> =
            op["node_ids"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
        if let Some(id) = [
            "/node_id",
            "/node/id",
            "/panel/id",
            "/panel_id",
            "/range/paragraph_id",
            "/paragraph_id",
            "/block/value/id",
            "/table_id",
            "/object_id",
            "/page/id",
            "/page_id",
        ]
        .iter()
        .find_map(|p| op.pointer(p)?.as_str())
        {
            ids.push(id.into());
        }
        for mut id in ids {
            let mut action = match code {
                "add_node" | "add_diagram_node" | "add_panel" | "insert_page" | "insert_flow_block" => Action::Create,
                "remove_node" | "remove_page" | "remove_panel" => Action::Delete,
                "set_geometry" | "move_node" => Action::Move,
                "set_text" | "replace_text" | "set_text_style_range" => Action::Text,
                _ => Action::Visit,
            };
            if code == "edit_office_object" && workbook {
                if let Some(r) = edit["to"].as_str().or(edit["range"].as_str()) {
                    if edit["action"] == "move_range" {
                        if let Some(source) = edit["from"].as_str() {
                            let dest = format!("{id}!{}", paste_area(source, r));
                            steps.push(Step {
                                action: Action::Move,
                                label: format!("이동 셀 {source} → {r}"),
                                targets: vec![id_target(&dest), id_target(&format!("{id}!{source}"))],
                            });
                            continue;
                        }
                    }
                    let dest = edit["from"].as_str().map_or_else(|| r.to_owned(), |from| paste_area(from, r));
                    id = format!("{id}!{dest}");
                    action = match edit["action"].as_str() {
                        Some("clear_cells") if edit["what"] != "formats" => Action::Delete,
                        Some("copy_range") => Action::Create,
                        _ => Action::Visit,
                    };
                } else if edit.get("row").is_some() || edit.get("column").is_some() {
                    let row = edit["row"].as_u64().unwrap_or(0) as u32 + 1;
                    let col = edit["column"].as_u64().unwrap_or(0) as u32 + 1;
                    let start = format!("{}{row}", workbook::column_name(col));
                    let addr = match edit["action"].as_str() {
                        Some("merge") => format!(
                            "{start}:{}{}",
                            workbook::column_name(col + edit["column_span"].as_u64().unwrap_or(1) as u32 - 1),
                            row + edit["row_span"].as_u64().unwrap_or(1) as u32 - 1
                        ),
                        Some("insert_rows" | "delete_rows" | "row_height") => {
                            format!("A{row}:XFD{}", row + edit["count"].as_u64().unwrap_or(1) as u32 - 1)
                        }
                        Some("insert_columns" | "delete_columns" | "column_width") => format!(
                            "{}1:{}1048576",
                            workbook::column_name(col),
                            workbook::column_name(col + edit["count"].as_u64().unwrap_or(1) as u32 - 1)
                        ),
                        _ => start,
                    };
                    id = format!("{id}!{addr}");
                }
            } else if edit["action"] == "table_text" {
                id = format!("{id}!{},{}", edit["row"], edit["column"]);
                action = Action::Text;
            }
            let mut obj = lookup(&id, &current);
            let previous = obj.target.page.zip(obj.target.bounds);
            if action == Action::Create {
                if let Ok(panel) = designllm_contracts::FigurePanel::deserialize(&op["panel"]) {
                    obj.target.page = Some(0);
                    obj.target.bounds = Some(panel.bounds);
                    obj.name = if panel.label.is_empty() { "패널".into() } else { brief(&panel.label) };
                }
                if let Ok(n) = Node::deserialize(&op["node"]) {
                    let origin = op["parent_id"]
                        .as_str()
                        .or(op["panel_id"].as_str())
                        .and_then(|p| lookup(p, &current).target.bounds)
                        .map(|b| Point { x: b.x, y: b.y })
                        .unwrap_or_default();
                    let page = op["page_id"]
                        .as_str()
                        .and_then(|p| lookup(p, &current).target.page)
                        .or(obj.target.page)
                        .unwrap_or(0);
                    add_nodes(&mut current, std::slice::from_ref(&n), page, origin);
                    created_steps(&n, &current, unit, &mut steps);
                    continue;
                }
            }
            if action == Action::Move {
                if let Ok(b) = Bounds::deserialize(&op["bounds"]) {
                    obj.target.bounds =
                        Some(Bounds { x: b.x.saturating_add(obj.origin.x), y: b.y.saturating_add(obj.origin.y), ..b });
                } else if let Some(end) = final_objects.get(&id) {
                    obj.target = end.target.clone();
                }
                obj.target.old = previous;
            }
            if action == Action::Text {
                let text = op["text"].as_str().or(edit["text"].as_str()).unwrap_or(&obj.text);
                if workbook && code == "set_text" {
                    let old = current.get(&id).map(|o| o.text.as_str()).unwrap_or_else(|| workbook_input(before, &id));
                    action = if text.is_empty() {
                        Action::Delete
                    } else if old.is_empty() {
                        Action::Create
                    } else {
                        Action::Text
                    };
                }
                obj.target.range = Some(if let Some(start) = op["range"]["start"].as_u64() {
                    let end = if code == "replace_text" {
                        start.saturating_add(text.graphemes(true).count() as u64)
                    } else {
                        op["range"]["end"].as_u64().unwrap_or(start)
                    };
                    (start as u32, end as u32)
                } else {
                    changed_range(&obj.text, text)
                });
                if edit["action"] == "table_text" {
                    obj.target.range = None;
                }
                if code == "replace_text" {
                    let source: Vec<_> = obj.text.graphemes(true).collect();
                    let a = (op["range"]["start"].as_u64().unwrap_or(0) as usize).min(source.len());
                    let b = (op["range"]["end"].as_u64().unwrap_or(0) as usize).clamp(a, source.len());
                    obj.text = format!("{}{}{}", source[..a].concat(), text, source[b..].concat());
                } else {
                    obj.text = text.to_owned();
                }
            }
            if action == Action::Move && resized(previous.map(|(_, was)| was), obj.target.bounds) {
                action = Action::Resize;
            }
            steps.push(step(action, &obj, unit));
            obj.target.old = None;
            obj.target.range = None;
            if action == Action::Delete {
                current.remove(&id);
            } else {
                current.insert(id, obj);
            }
        }
    }
    if (event.operations.is_empty() || steps.is_empty()) && !event.failed && event.request_id.is_some() {
        for id in &event.ids {
            let was = current.get(id);
            let now = final_objects.get(id);
            if let Some(mut obj) = now.or(was).cloned() {
                let action = match (was, now) {
                    (None, Some(_)) if before.is_some() => Action::Create,
                    (Some(_), None) if after.is_some() => Action::Delete,
                    (Some(a), Some(b)) if a.target.bounds != b.target.bounds => {
                        obj.target.old = a.target.page.zip(a.target.bounds);
                        if resized(a.target.bounds, b.target.bounds) { Action::Resize } else { Action::Move }
                    }
                    (Some(a), Some(b)) if a.text != b.text => {
                        obj.target.range = Some(changed_range(&a.text, &b.text));
                        Action::Text
                    }
                    _ => Action::Visit,
                };
                steps.push(step(action, &obj, unit));
            }
        }
    }
    if steps.is_empty() {
        let mut targets: Vec<_> = event.ids.iter().map(|id| lookup(id, &current).target).collect();
        if let Some(r) = &event.range {
            let mut t = lookup(&r.paragraph_id, &current).target;
            t.range = Some((r.start, r.end));
            if let Some(existing) = targets.iter_mut().find(|item| item.id == t.id) {
                *existing = t;
            } else {
                targets.push(t);
            }
        }
        let title =
            if event.title.is_empty() { after.map_or(event.artifact.as_str(), |d| d.title.as_str()) } else { &event.title };
        let verb = call_label(&event.method);
        let selection = matches!(
            event.method.as_str(),
            "artifact.inspect"
                | "selection.set"
                | "context.read"
                | "render.hit_test"
                | "render.selection_rects"
                | "render.caret_rect"
        );
        let mut label = if selection && !targets.is_empty() {
            format!("선택 {}개", targets.len())
        } else if event.method == "render.get" {
            format!("렌더링 {}쪽", event.page.unwrap_or(0) + 1)
        } else if title.is_empty() {
            verb.to_owned()
        } else {
            format!("{verb} {}", brief(title))
        };
        if event.failed {
            label.push_str(" · 실패");
        }
        if targets.is_empty() && event.page.is_some() {
            targets.push(Target { page: event.page, ..Default::default() });
        }
        steps.push(Step { action: if selection { Action::Select } else { Action::Visit }, label, targets });
    }
    let mut seen = BTreeSet::new();
    for s in &mut steps {
        for t in &mut s.targets {
            t.first = seen.insert(t.id.clone());
        }
    }
    let mut later = BTreeSet::new();
    for s in steps.iter_mut().rev() {
        for t in &mut s.targets {
            t.intermediate = !later.insert(t.id.clone());
        }
    }
    steps
}

fn created_steps(node: &Node, objects: &Objects, unit: Unit, steps: &mut Vec<Step>) {
    steps.push(step(Action::Create, &objects[&node.id], unit));
    for child in &node.children {
        created_steps(child, objects, unit, steps);
    }
}

fn paste_area(from: &str, to: &str) -> String {
    if !to.contains(':') {
        if let (Some((a, b)), Some((d, _))) = (workbook::merge_range(from), workbook::merge_range(to)) {
            if a != b {
                return format!("{to}:{}{}", workbook::column_name(d.1 + b.1 - a.1), d.0 + b.0 - a.0);
            }
        }
    }
    to.into()
}

fn workbook_input<'a>(doc: Option<&'a Artifact>, id: &str) -> &'a str {
    let Some(ArtifactBody::Workbook(sheets)) = doc.map(|d| &d.body) else { return "" };
    id.split_once('!')
        .and_then(|(s, a)| sheets.get(s.parse::<usize>().ok()?.checked_sub(1)?)?.cells.get(a))
        .map_or("", |c| &c.input)
}

fn call_label(method: &str) -> &'static str {
    match method {
        "artifact.open" => "열기",
        "artifact.create" => "생성",
        "artifact.inspect" => "살펴보기",
        "artifact.save" => "저장",
        "render.get" => "렌더링",
        "context.read" => "문맥 확인",
        "selection.set" => "선택",
        "changes.apply" => "변경",
        "workspace.list" => "작업물 목록 확인",
        "artifact.export" => "내보내기",
        "changes.validate" | "artifact.validate" => "검사",
        "history.undo" | "history.undo_change" => "실행 취소",
        "history.redo" => "다시 실행",
        "proposal.apply" => "제안 적용",
        "proposal.create" => "제안 작성",
        "ui.command.run" => "화면 명령",
        "events.poll" => "변경 확인",
        "manual.guide" => "디자인 안내 확인",
        "proposal.get" => "제안 확인",
        "proposal.preview" => "제안 미리보기",
        "design_system.list" => "디자인 시스템 목록 확인",
        "design_system.set" => "디자인 시스템 연결",
        "design_system.publish" => "디자인 시스템 공개 설정",
        "design_themes.apply" => "테마 적용",
        "design_themes.search" => "테마 검색",
        "design_themes.record" => "테마 저장",
        "asset.import" => "자산 가져오기",
        "asset.read" | "asset.lookup" => "자산 확인",
        "source.import_csv" => "데이터 가져오기",
        "source.extract_pdf" => "PDF 자료 읽기",
        "figure.dataset.edit" => "데이터 편집",
        "figure.render_link" => "그림 렌더링",
        "artifact.save_state" => "저장 상태 확인",
        "ui.state.read" => "화면 상태 확인",
        "ui.command.get" => "화면 명령 결과 확인",
        "ui.command.list" => "화면 명령 목록 확인",
        "ui.screenshot" => "화면 캡처",
        "render.hit_test" => "개체 확인",
        "render.caret_rect" | "render.selection_rects" => "텍스트 위치 확인",
        "view.transform.set" => "화면 위치 지정",
        "flow.styles" => "문서 스타일 확인",
        "web.materialize" => "웹 소스 저장",
        "clients.list" => "연결 확인",
        "targets.list" => "편집 대상 확인",
        "targets.reserve" => "편집 대상 예약",
        "targets.release" => "편집 대상 해제",
        "templates.list" => "서식 목록 확인",
        "templates.preview" => "서식 미리보기",
        "job.start" => "작업 시작",
        "job.get" => "진행 상황 확인",
        "job.cancel" => "작업 취소",
        "job.resume" => "작업 재개",
        _ => "작업 확인",
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use designllm_contracts::EMU_PER_MM;

    #[test]
    fn a_document_label_gives_millimetres_with_one_decimal() {
        let object = Object {
            target: Target {
                id: "p".into(),
                bounds: Some(Bounds { x: 10 * EMU_PER_MM, y: 20 * EMU_PER_MM, width: 30 * EMU_PER_MM, height: 5 * EMU_PER_MM }),
                ..Default::default()
            },
            name: "매출".into(),
            text: String::new(),
            origin: Point { x: 0, y: 0 },
        };
        assert_eq!(step(Action::Move, &object, Unit::Mm).label, "이동 매출 → (10.0, 20.0) mm");
        assert_eq!(step(Action::Create, &object, Unit::Mm).label, "생성 · 매출 30.0×5.0 · (10.0, 20.0) mm");
    }
}
