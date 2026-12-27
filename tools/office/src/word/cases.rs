//! Native Word oracles for table formatting, selection, tracked edits and preset shapes.
mod cells;
mod markup;
mod tracked;

use super::automation::{save, Document};
use crate::{args, com::Com, session::Session};
use anyhow::{bail, Context, Result};
use std::{
    fs,
    path::{absolute, Path, PathBuf},
};

struct Cases<'a> {
    word: &'a Com,
    out: &'a Path,
}

impl Cases<'_> {
    fn write(&self, doc: Document, name: &str) -> Result<PathBuf> {
        let path = self.out.join(format!("{name}.docx"));
        save(&doc, &path)?;
        Ok(path)
    }

    fn shapes(&self) -> Result<()> {
        // MsoAutoShapeType. Keep the order used in the native outline comparison.
        for (name, kind) in [
            ("rect", 1),
            ("ellipse", 9),
            ("roundRect", 5),
            ("triangle", 7),
            ("rtTriangle", 8),
            ("diamond", 4),
            ("parallelogram", 2),
            ("trapezoid", 3),
            ("hexagon", 10),
            ("pentagon", 12),
            ("rightArrow", 33),
            ("leftArrow", 34),
            ("upArrow", 35),
            ("downArrow", 36),
            ("leftRightArrow", 37),
            ("star5", 92),
            ("wedgeRectCallout", 105),
            ("wedgeRoundRectCallout", 106),
            ("wedgeEllipseCallout", 107),
        ] {
            let doc = Document::new(self.word)?;
            doc.obj("Content")?.set("Text", "Alpha beta.\rEnd.")?;
            let anchor = doc.at("Paragraphs", args![1])?.object()?.obj("Range")?;
            doc.obj("Shapes")?
                .call("AddShape", args![kind, 72, 72, 144, 72, anchor])?;
            let path = self.out.join(format!("word_{name}.docx"));
            save(&doc, &path)?;
            doc.call(
                "ExportAsFixedFormat",
                args![
                    path.with_extension("pdf")
                        .to_str()
                        .context("invalid PDF path")?,
                    17
                ],
            )?;
            drop(doc);
            println!("== {name}\n{}", markup::shape(&path)?);
        }
        Ok(())
    }

    fn breaks(&self) -> Result<()> {
        for columns in [1, 2] {
            for (position, at) in [("middle", 5), ("start", 4), ("end", 7)] {
                let doc = Document::new(self.word)?;
                doc.obj("Content")?.set("Text", "one\rtwo\rthree")?;
                doc.obj("PageSetup")?
                    .obj("TextColumns")?
                    .call("SetCount", args![columns])?;
                let selection = self.word.obj("Selection")?;
                selection.call("SetRange", args![at, at])?;
                selection.call("InsertBreak", args![8])?;
                let path = self.write(doc, &format!("column_{columns}_{position}"))?;
                println!(
                    "== column break {columns} {position}\n   {}",
                    markup::body(&path)?
                );
            }
        }
        Ok(())
    }
}

pub fn run(word: &Session, command: &str, args: &[String]) -> Result<()> {
    let [out, names @ ..] = args else {
        bail!("expected an output directory")
    };
    let out = absolute(out)?;
    fs::create_dir_all(&out)?;
    let cases = Cases { word, out: &out };
    match command {
        "cell_format_cases" => cases.cells(names),
        "merged_cell_and_break_cases" => {
            cases.merged()?;
            cases.breaks()?;
            cases.replace(&["after"])
        }
        "preset_shape_cases" => cases.shapes(),
        "tracked_note_and_replace_cases" => {
            cases.notes()?;
            cases.replace(&["alone", "before"])
        }
        _ => bail!("unknown Word measurement {command}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{opc::part, session::App};

    #[test]
    #[ignore = "requires Microsoft Word"]
    fn both_note_kinds_retain_tracked_text_and_formatting() -> Result<()> {
        let out = tempfile::tempdir()?;
        Session::run(App::Word, 90, |word| {
            Cases {
                word,
                out: out.path(),
            }
            .notes()
        })?;
        for kind in ["footnote", "endnote"] {
            for case in ["sel", "text", "styled", "two", "x"] {
                let path = out.path().join(format!("{kind}_{case}.docx"));
                let xml = part(&path, &format!("word/{kind}s.xml"))?;
                let doc = roxmltree::Document::parse(&xml)?;
                let paragraphs: Vec<String> = doc
                    .descendants()
                    .filter(|n| n.has_tag_name("p"))
                    .map(|p| {
                        p.descendants()
                            .filter(|n| n.has_tag_name("delText"))
                            .filter_map(|n| n.text())
                            .collect::<String>()
                    })
                    .filter(|s| !s.is_empty())
                    .collect();
                let expected = if case == "two" {
                    vec![" note one", "second"]
                } else {
                    vec![" note one"]
                };
                assert_eq!(paragraphs, expected, "{kind}_{case}");
                if case == "styled" {
                    assert!(doc.descendants().any(|n| n.has_tag_name("r")
                        && n.descendants().any(|n| n.has_tag_name("b"))
                        && n.descendants()
                            .any(|n| n.has_tag_name("delText") && n.text() == Some("note "))));
                }
            }
        }
        Ok(())
    }

    /// WordBasic can succeed yet only query the state if Invoke requests a result.
    #[test]
    #[ignore = "requires Microsoft Word"]
    fn button_changes_the_document_and_filter_skips_other_cases() -> Result<()> {
        let out = tempfile::tempdir()?;
        Session::run(App::Word, 60, |word| {
            let cases = Cases {
                word,
                out: out.path(),
            };
            cases.cells(&["plain_top".to_owned()])?;
            assert_eq!(fs::read_dir(out.path())?.count(), 1);
            let xml = part(&out.path().join("plain_top.docx"), "word/document.xml")?;
            assert!(xml.contains(r#"<w:top w:val="single""#));
            Ok(())
        })
    }
}
