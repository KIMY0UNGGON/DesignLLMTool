use super::super::automation::open;
use super::{markup, Cases, Document};
use crate::args;
use anyhow::{ensure, Result};

impl Cases<'_> {
    pub(super) fn notes(&self) -> Result<()> {
        for (kind, collection) in [("footnote", "Footnotes"), ("endnote", "Endnotes")] {
            for case in ["sel", "text", "styled", "two", "x"] {
                let doc = Document::new(self.word)?;
                doc.obj("Content")?.set("Text", "AB")?;
                let text = if case == "two" {
                    "note one\rsecond"
                } else {
                    "note one"
                };
                let note = doc
                    .obj(collection)?
                    .call_named(
                        "Add",
                        &[],
                        &[("Range", doc.range(1, 1)?.into()), ("Text", text.into())],
                    )?
                    .object()?;
                // A successful Add alone does not prove that the text reached Word (#525).
                let range = note.obj("Range")?;
                ensure!(
                    range.get("Text")?.string()? == text,
                    "{kind}_{case}: Word did not retain the supplied note text"
                );
                if case == "styled" {
                    range
                        .at("Words", args![1])?
                        .object()?
                        .obj("Font")?
                        .set("Bold", true)?;
                }
                doc.set("TrackRevisions", true)?;
                let sel = self.word.obj("Selection")?;
                sel.call("SetRange", args![i32::from(case != "text"), 2])?;
                if case == "x" {
                    sel.call("TypeText", args!["X"])?;
                } else {
                    self.word.obj("WordBasic")?.command("EditClear")?;
                }
                let name = format!("{kind}_{case}");
                let path = self.report(doc, &name)?;
                markup::notes(&path, kind)?;
                if kind == "footnote" && matches!(case, "sel" | "two") {
                    for resolution in ["RejectAll", "AcceptAll"] {
                        let copy = open(self.word, &path)?;
                        copy.obj("Revisions")?.call(resolution, &[])?;
                        let done = self.write(copy, &format!("{name}_{resolution}"))?;
                        println!("  -- {resolution}");
                        println!("  body {}", markup::body(&done)?);
                        markup::notes(&done, kind)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn report(&self, doc: Document, name: &str) -> Result<std::path::PathBuf> {
        let revisions = doc.obj("Revisions")?.get("Count")?.i32()?;
        println!("== {name} revisions={revisions}");
        let path = self.write(doc, name)?;
        println!("  body {}", markup::body(&path)?);
        Ok(path)
    }

    pub(super) fn replace(&self, extents: &[&str]) -> Result<()> {
        for kind in ["link", "page"] {
            for &extent in extents {
                let doc = Document::new(self.word)?;
                doc.obj("Content")?
                    .set("Text", "one two three  four five six")?;
                if extent != "after" {
                    doc.range(4, 7)?.obj("Font")?.set("Bold", true)?;
                    doc.range(20, 24)?.obj("Font")?.set("Italic", true)?;
                }
                let at = doc.range(14, 14)?;
                if kind == "link" {
                    doc.obj("Hyperlinks")?
                        .call("Add", args![at, "http://example.com/", "", "", "LINK"])?;
                } else {
                    doc.obj("Fields")?.call("Add", args![at, 33, "", false])?;
                }
                if extent != "after" {
                    doc.range(0, 0)?.call("InsertBefore", args!["start "])?;
                }
                doc.at("Fields", args![1])?.object()?.call("Select", &[])?;
                let sel = self.word.obj("Selection")?;
                let start = sel.get("Start")?.i32()? - if extent == "before" { 3 } else { 0 };
                let end = sel.get("End")?.i32()? + if extent == "after" { 3 } else { 0 };
                doc.set("TrackRevisions", true)?;
                sel.call("SetRange", args![start, end])?;
                sel.call("TypeText", args!["X"])?;
                let name = format!("replace_{kind}_{extent}");
                if extent == "after" {
                    let path = self.write(doc, &name)?;
                    println!("== replace {kind} after\n   {}", markup::body(&path)?);
                } else {
                    self.report(doc, &name)?;
                }
            }
        }
        Ok(())
    }
}
