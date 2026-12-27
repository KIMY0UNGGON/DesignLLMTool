//! Word document ownership. Never close ActiveDocument, which can change on Open.
use crate::{args, com::Com};
use anyhow::{Context, Result};
use std::{ops::Deref, path::Path};

pub struct Document(Com);

impl Document {
    pub fn new(word: &Com) -> Result<Self> {
        Ok(Self(word.obj("Documents")?.call("Add", &[])?.object()?))
    }

    pub fn range(&self, start: i32, end: i32) -> Result<Com> {
        self.call("Range", args![start, end])?.object()
    }
}

impl Deref for Document {
    type Target = Com;
    fn deref(&self) -> &Com {
        &self.0
    }
}

impl Drop for Document {
    fn drop(&mut self) {
        if let Err(err) = self.call("Close", args![0]) {
            eprintln!("Word failed to close document: {err:#}");
        }
    }
}

pub fn open(word: &Com, path: &Path) -> Result<Document> {
    let path = std::path::absolute(path)?;
    let doc = word
        .obj("Documents")?
        .call_named(
            "Open",
            args![path.to_str().context("invalid Word path")?],
            &[
                ("ConfirmConversions", false.into()),
                ("ReadOnly", false.into()),
                ("AddToRecentFiles", false.into()),
                ("OpenAndRepair", false.into()),
                ("NoEncodingDialog", true.into()),
            ],
        )
        .with_context(|| format!("open {}", path.display()))?
        .object()?;
    Ok(Document(doc))
}

pub fn save(doc: &Com, path: &Path) -> Result<()> {
    let path = std::path::absolute(path)?;
    doc.call(
        "SaveAs2",
        args![path.to_str().context("invalid Word path")?, 16],
    )
    .with_context(|| format!("save {}", path.display()))?;
    Ok(())
}

pub fn all_markup(doc: &Com) -> Result<()> {
    let view = doc.obj("ActiveWindow")?.obj("View")?;
    view.set("ShowRevisionsAndComments", true)?;
    let filter = view.obj("RevisionsFilter")?;
    filter.set("Markup", 2)?;
    filter.set("View", 0)
}
