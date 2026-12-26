//! Replies to comments, 완료 and the removal of threads (record 493), as Word 16 keeps them (docs/office/word-review-model.md 2.5,
//! 2.6 and 7). `tests/word-oracle/comment_thread_product.py` lets Word open what `answer_the_word_cases` writes.

use designllm_contracts::{Operation, TextRange, DOCX_COMMENTS_KEY};
use designllm_package::opc::{self, ContentTypes, Relationship, CONTENT_TYPES_PART};
use designllm_package::Package;
use serde_json::{json, Value};

use crate::paragraph_split_tests::Doc;
use crate::write;

const DOCUMENT: &str = "word/document.xml";
const COMMENTS: &str = "word/comments.xml";
const EXTENDED: &str = "word/commentsExtended.xml";

fn comments(doc: &Doc) -> Vec<Value> {
    doc.artifact().native.as_ref().and_then(|n| n.preserved.get(DOCX_COMMENTS_KEY)).and_then(Value::as_array).cloned().unwrap_or_default()
}

/// Text, answered comment and 완료 of each comment.
fn threads(doc: &Doc) -> Vec<(String, Option<String>, bool)> {
    let text = |c: &Value, key: &str| c.get(key).and_then(Value::as_str).map(str::to_string);
    let all = comments(doc);
    let name = |id: String| all.iter().find(|c| text(c, "id").as_deref() == Some(&id)).and_then(|c| text(c, "text")).unwrap_or(id);
    all.iter().map(|c| (text(c, "text").unwrap(), text(c, "parent").map(name), c.get("done").is_some_and(|d| d == &json!(true)))).collect()
}

fn id_of(doc: &Doc, text: &str) -> String {
    comments(doc).iter().find(|c| c["text"] == text).unwrap_or_else(|| panic!("no comment {text}"))["id"].as_str().unwrap().to_string()
}

fn comment(doc: &mut Doc, start: u32, end: u32, text: &str) {
    let paragraph_id = doc.paragraphs()[0].id.clone();
    let range = TextRange { paragraph_id, start, end };
    doc.apply(vec![Operation::InsertComment { range, text: text.into(), author: Some("Reviewer".into()), initials: None }]).unwrap();
}

fn reply(doc: &mut Doc, to: &str, text: &str) {
    let comment_id = id_of(doc, to);
    doc.apply(vec![Operation::ReplyComment { comment_id, text: text.into(), author: Some("Second".into()), initials: None }]).unwrap();
}

fn done(doc: &mut Doc, text: &str, done: bool) {
    let comment_id = id_of(doc, text);
    doc.apply(vec![Operation::SetCommentDone { comment_id, done }]).unwrap();
}

fn remove(doc: &mut Doc, text: &str) {
    let comment_id = id_of(doc, text);
    doc.apply(vec![Operation::RemoveComment { comment_id }]).unwrap();
}

fn part(doc: &Doc, name: &str) -> String {
    String::from_utf8(Package::open(&doc.save_bytes()).unwrap().part(name).unwrap().to_vec()).unwrap()
}

/// A document with the comment `첫 메모` on its second word.
fn commented() -> Doc {
    let mut doc = Doc::open("<w:p><w:r><w:t>하나 둘째 셋</w:t></w:r></w:p>", false);
    comment(&mut doc, 3, 5, "첫 메모");
    doc
}

fn entry(text: &str, parent: Option<&str>, done: bool) -> (String, Option<String>, bool) {
    (text.to_string(), parent.map(str::to_string), done)
}

#[test]
fn a_reply_stands_in_the_range_of_its_comment() {
    let mut doc = commented();
    assert!(!Package::open(&doc.save_bytes()).unwrap().has_part(EXTENDED));
    reply(&mut doc, "첫 메모", "답글\n둘째 줄");
    assert_eq!(threads(&doc), [entry("첫 메모", None, false), entry("답글\n둘째 줄", Some("첫 메모"), false)]);
    assert_eq!(comments(&doc)[1]["anchor"], "둘째");
    assert_eq!(doc.texts(), ["하나 둘째 셋"]);

    let body = part(&doc, DOCUMENT);
    let at = |needle: &str| body.find(needle).unwrap_or_else(|| panic!("no {needle} in {body}"));
    let (first, second) = (id_of(&doc, "첫 메모"), id_of(&doc, "답글\n둘째 줄"));
    let order = [
        at(&format!(r#"<w:commentRangeStart w:id="{first}"/><w:commentRangeStart w:id="{second}"/>"#)),
        at(&format!(r#"<w:commentRangeEnd w:id="{first}"/>"#)),
        at(&format!(r#"<w:commentReference w:id="{first}"/>"#)),
        at(&format!(r#"<w:commentRangeEnd w:id="{second}"/>"#)),
        at(&format!(r#"<w:commentReference w:id="{second}"/>"#)),
    ];
    assert!(order.is_sorted(), "{order:?} {body}");
    let extended = part(&doc, EXTENDED);
    assert_eq!(extended.matches("<w15:commentEx ").count(), 2, "{extended}");
    assert_eq!(extended.matches("w15:paraIdParent=").count(), 1, "{extended}");

    // The file read back holds the same thread.
    assert_eq!(threads(&Doc::from_bytes(&doc.save_bytes())), threads(&doc));
}

#[test]
fn a_reply_to_a_reply_answers_the_first_comment() {
    let mut doc = commented();
    reply(&mut doc, "첫 메모", "답글 1");
    reply(&mut doc, "답글 1", "답글 2");
    assert_eq!(threads(&doc), [entry("첫 메모", None, false), entry("답글 1", Some("첫 메모"), false), entry("답글 2", Some("첫 메모"), false)]);
}

#[test]
fn done_belongs_to_one_comment() {
    let mut doc = commented();
    reply(&mut doc, "첫 메모", "답글");
    let body = part(&doc, DOCUMENT);
    done(&mut doc, "첫 메모", true);
    assert_eq!(threads(&doc), [entry("첫 메모", None, true), entry("답글", Some("첫 메모"), false)]);
    done(&mut doc, "답글", true);
    done(&mut doc, "첫 메모", false);
    assert_eq!(threads(&doc), [entry("첫 메모", None, false), entry("답글", Some("첫 메모"), true)]);
    assert_eq!(part(&doc, DOCUMENT), body, "the text keeps its bytes");
}

#[test]
fn done_makes_the_part_that_holds_it() {
    let mut doc = commented();
    let before = part(&doc, COMMENTS);
    done(&mut doc, "첫 메모", true);
    assert_eq!(threads(&doc), [entry("첫 메모", None, true)]);
    let after = part(&doc, COMMENTS);
    assert!(after.contains("w14:paraId="), "{after}");
    assert_eq!(after.split_once("<w:comment ").unwrap().1.len() - before.split_once("<w:comment ").unwrap().1.len(), r#" w14:paraId="00000000" w14:textId="77777777""#.len());
    let package = Package::open(&doc.save_bytes()).unwrap();
    let types = String::from_utf8(package.part(CONTENT_TYPES_PART).unwrap().to_vec()).unwrap();
    assert!(types.contains("wordprocessingml.commentsExtended+xml"), "{types}");
}

#[test]
fn deleting_the_first_comment_deletes_its_thread() {
    let mut doc = commented();
    comment(&mut doc, 6, 7, "다른 메모");
    reply(&mut doc, "첫 메모", "답글 1");
    reply(&mut doc, "첫 메모", "답글 2");
    remove(&mut doc, "답글 1");
    assert_eq!(threads(&doc), [entry("첫 메모", None, false), entry("답글 2", Some("첫 메모"), false), entry("다른 메모", None, false)]);
    remove(&mut doc, "첫 메모");
    assert_eq!(threads(&doc), [entry("다른 메모", None, false)]);
    let extended = part(&doc, EXTENDED);
    assert!(!extended.contains("commentEx "), "the thread's entries leave: {extended}");
    assert_eq!(part(&doc, DOCUMENT).matches("commentReference").count(), 1);
}

#[test]
fn a_reply_is_entered_in_the_parts_beside_the_comments() {
    let mut doc = commented();
    done(&mut doc, "첫 메모", false);
    let mut package = Package::open(&doc.save_bytes()).unwrap();
    let mut rels = write::read_rels(&package, DOCUMENT).unwrap();
    let mut types = ContentTypes::parse(package.part(CONTENT_TYPES_PART).unwrap()).unwrap();
    for (name, kind, root, ns) in [
        ("commentsIds", write::REL_COMMENTS_IDS, "w16cid:commentsIds", "http://schemas.microsoft.com/office/word/2016/wordml/cid"),
        ("commentsExtensible", write::REL_COMMENTS_EXTENSIBLE, "w16cex:commentsExtensible", "http://schemas.microsoft.com/office/word/2018/wordml/cex"),
    ] {
        let prefix = root.split_once(':').unwrap().0;
        package.set_part(&format!("word/{name}.xml"), format!(r#"<{root} xmlns:{prefix}="{ns}"/>"#).into_bytes()).unwrap();
        types.set_override(&format!("/word/{name}.xml"), &format!("application/vnd.openxmlformats-officedocument.wordprocessingml.{name}+xml"));
        rels.push(Relationship { id: opc::next_rel_id(&rels), rel_type: kind.to_string(), target: format!("{name}.xml"), external: false });
    }
    package.set_part(CONTENT_TYPES_PART, types.to_xml()).unwrap();
    package.set_part(&opc::rels_part_for(DOCUMENT), opc::rels_to_xml(&rels)).unwrap();

    let mut doc = Doc::from_bytes(&package.encode().unwrap());
    reply(&mut doc, "첫 메모", "답글");
    let attr = |xml: &str, name: &str| xml.split_once(&format!("{name}=\"")).map(|(_, rest)| rest.split('"').next().unwrap().to_string());
    let (ids, extensible) = (part(&doc, "word/commentsIds.xml"), part(&doc, "word/commentsExtensible.xml"));
    let para_id = attr(&ids, "w16cid:paraId").expect("the reply's entry");
    assert!(part(&doc, EXTENDED).contains(&format!(r#"w15:paraId="{para_id}" w15:paraIdParent="#)));
    assert_eq!(attr(&ids, "w16cid:durableId"), attr(&extensible, "w16cex:durableId"));
}

#[test]
fn an_unknown_comment_is_refused() {
    let mut doc = commented();
    for operation in [
        Operation::ReplyComment { comment_id: "77".into(), text: "답글".into(), author: None, initials: None },
        Operation::SetCommentDone { comment_id: "77".into(), done: true },
        Operation::RemoveComment { comment_id: "77".into() },
    ] {
        assert!(doc.apply(vec![operation]).unwrap_err().contains("comment 77 was not found"));
    }
    let empty = Operation::ReplyComment { comment_id: id_of(&doc, "첫 메모"), text: " ".into(), author: None, initials: None };
    assert!(doc.apply(vec![empty]).is_err());
}

/// Edits the comments of each document in the folder as its job says, for `comment_thread_product.py check`.
#[test]
#[ignore = "needs the folder that comment_thread_product.py jobs writes"]
fn answer_the_word_cases() {
    let folder = std::path::PathBuf::from(std::env::var("DESIGNLLM_COMMENT_THREADS").expect("DESIGNLLM_COMMENT_THREADS names the folder"));
    let jobs: Value = serde_json::from_slice(&std::fs::read(folder.join("jobs.json")).unwrap()).unwrap();
    let mut lists = serde_json::Map::new();
    for (name, job) in jobs.as_object().unwrap() {
        let mut doc = match job["input"].as_str() {
            Some(input) => Doc::from_bytes(&std::fs::read(folder.join("in").join(input)).unwrap()),
            None => commented(),
        };
        for step in job["steps"].as_array().unwrap() {
            let text = |k: usize| step[k].as_str().unwrap();
            match text(0) {
                "comment" => comment(&mut doc, 0, 2, text(1)),
                "reply" => reply(&mut doc, text(1), text(2)),
                "done" => done(&mut doc, text(1), true),
                "open" => done(&mut doc, text(1), false),
                "remove" => remove(&mut doc, text(1)),
                other => panic!("{other}"),
            }
        }
        std::fs::write(folder.join("out").join(format!("{name}.docx")), doc.save_bytes()).unwrap();
        lists.insert(name.clone(), json!(threads(&doc)));
    }
    std::fs::write(folder.join("results.json"), Value::Object(lists).to_string()).unwrap();
}
