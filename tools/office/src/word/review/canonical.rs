use super::{child, NS};
use anyhow::Result;
use roxmltree::{Document, Node};
use serde_json::{json, Value};

fn attrs(node: Node<'_, '_>) -> Value {
    let mut values = node
        .attributes()
        .filter(|a| {
            !matches!(a.name(), "id" | "date" | "space")
                && !a.name().starts_with("rsid")
                && a.namespace() != Some("http://schemas.microsoft.com/office/word/2010/wordml")
        })
        .map(|a| (a.name(), a.value()))
        .collect::<Vec<_>>();
    values.sort();
    json!(values)
}

fn properties(node: Node<'_, '_>) -> Value {
    Value::Array(
        node.children()
            .filter(Node::is_element)
            .filter(|n| {
                !matches!(
                    n.tag_name().name(),
                    "bookmarkStart" | "bookmarkEnd" | "proofErr"
                )
            })
            .map(|n| json!([n.tag_name().name(), attrs(n), properties(n)]))
            .collect(),
    )
}

// Word splits runs and adds revision metadata, bookmarks and proofing marks on save.
fn flatten(node: Node<'_, '_>, around: &[Value], out: &mut Vec<Value>, separate_grid: bool) {
    let tag = node.tag_name().name();
    match tag {
        "bookmarkStart" | "bookmarkEnd" | "proofErr" | "tblLook" => {}
        "gridCol" | "gridAfter" | "gridSpan" if separate_grid => {}
        "r" => {
            let key = json!([
                around,
                child(node, "rPr").map(properties).unwrap_or(json!([]))
            ]);
            for c in node.children().filter(Node::is_element) {
                let name = c.tag_name().name();
                let text = c.text().unwrap_or("");
                match name {
                    "rPr" => {}
                    "t" | "delText" => {
                        if let Some(last) = out.last_mut().filter(|v| v[0] == "text" && v[1] == key)
                        {
                            last[2] = json!(format!("{}{text}", last[2].as_str().unwrap()));
                        } else {
                            out.push(json!(["text", key, text]));
                        }
                    }
                    _ => out.push(json!([name, key, attrs(c), properties(c), text.trim()])),
                }
            }
        }
        "ins" | "del" | "moveFrom" | "moveTo" if node.children().any(|n| n.is_element()) => {
            let mut nested = around.to_vec();
            nested.push(json!([tag, attrs(node)]));
            for c in node.children().filter(Node::is_element) {
                flatten(c, &nested, out, separate_grid);
            }
        }
        _ => {
            let mut contents = vec![];
            for c in node.children().filter(Node::is_element) {
                flatten(c, &[], &mut contents, separate_grid);
            }
            out.push(json!([
                tag,
                attrs(node),
                contents,
                node.text().unwrap_or("").trim()
            ]));
        }
    }
}
pub(super) fn canon(body: &str) -> Result<Vec<Value>> {
    normalize(body, false)
}

// Used only alongside a full comparison against the measured grid for that stage.
pub(super) fn without_grid(body: &str) -> Result<Vec<Value>> {
    normalize(body, true)
}

fn normalize(body: &str, separate_grid: bool) -> Result<Vec<Value>> {
    let xml = format!(
        "<w:body {NS} xmlns:o='urn:schemas-microsoft-com:office:office' \
         xmlns:mc='http://schemas.openxmlformats.org/markup-compatibility/2006' \
         xmlns:wp='wp' xmlns:wps='wps' xmlns:wp14='wp14' xmlns:w10='w10' \
         xmlns:a='a' xmlns:pic='pic'>{body}</w:body>"
    );
    let doc = Document::parse(&xml)?;
    let mut out = vec![];
    for n in doc.root_element().children().filter(Node::is_element) {
        flatten(n, &[], &mut out, separate_grid);
    }
    Ok(out)
}
#[test]
fn run_boundaries_are_volatile_but_formatting_and_revision_owners_are_not() -> Result<()> {
    let plain = canon("<w:r><w:t>ab</w:t></w:r>")?;
    assert_eq!(
        plain,
        canon("<w:r><w:t>a</w:t></w:r><w:r><w:t>b</w:t></w:r>")?
    );
    assert_ne!(
        plain,
        canon("<w:r><w:rPr><w:b/></w:rPr><w:t>ab</w:t></w:r>")?
    );
    assert_ne!(
        plain,
        canon("<w:del><w:r><w:delText>ab</w:delText></w:r></w:del>")?
    );
    Ok(())
}
