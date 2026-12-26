// shortcut: scalar element and attribute paths with positions, extend for XPath functions and CSE node sets.
pub(crate) fn select(xml: &str, path: &str) -> Option<String> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let mut nodes = vec![doc.root()];
    let mut rest = path;
    let mut remaining = 1_000_000usize;
    while !rest.is_empty() {
        rest = rest.strip_prefix('/')?;
        let deep = rest.starts_with('/');
        if deep {
            rest = &rest[1..];
        }
        let end = rest.find('/').unwrap_or(rest.len());
        let step = &rest[..end];
        rest = &rest[end..];
        if let Some(attr) = step.strip_prefix('@') {
            return rest.is_empty().then(|| {
                nodes
                    .iter()
                    .find_map(|n| n.attribute(attr))
                    .map(str::to_owned)
            })?;
        }
        if step == "text()" && rest.is_empty() {
            return nodes.iter().find_map(|n| n.text()).map(str::to_owned);
        }
        let (name, position) = if let Some((name, index)) = step.split_once('[') {
            (
                name,
                Some(
                    index
                        .strip_suffix(']')?
                        .parse::<usize>()
                        .ok()?
                        .checked_sub(1)?,
                ),
            )
        } else {
            (step, None)
        };
        let mut next = Vec::new();
        let mut covered = 0;
        for node in nodes {
            // Descendant paths can select both an ancestor and its children.
            if deep && node.range().start < covered {
                continue;
            }
            covered = node.range().end;
            for parent in node.descendants().take(if deep { usize::MAX } else { 1 }) {
                remaining = remaining.checked_sub(1)?;
                let mut children = parent
                    .children()
                    .filter(|c| c.is_element() && (name == "*" || c.has_tag_name(name)));
                if let Some(index) = position {
                    next.extend(children.nth(index));
                } else {
                    next.extend(children);
                }
            }
        }
        if deep {
            next.sort_unstable_by_key(|node| node.range().start);
        }
        nodes = next;
    }
    let node = nodes.first()?;
    if node.children().any(|c| c.is_element()) {
        return None;
    }
    node.text().map(str::to_owned)
}
