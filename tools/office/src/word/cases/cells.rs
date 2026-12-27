use super::{markup, Cases, Document};
use crate::{args, com::Com};
use anyhow::{ensure, Context, Result};

fn table(doc: &Document, style: &str) -> Result<Com> {
    doc.obj("Tables")?
        .call(
            "Add",
            args![doc.range(0, 0)?, 3, 3, i32::from(style == "grid")],
        )?
        .object()
}

fn cell(table: &Com, row: i32, col: i32) -> Result<Com> {
    table.call("Cell", args![row, col])?.object()
}

#[derive(Clone, Copy)]
enum Action {
    Shade,
    Unshade,
    Border(&'static str),
}

impl Action {
    fn apply(self, word: &Com) -> Result<()> {
        match self {
            Self::Shade | Self::Unshade => {
                let color = if matches!(self, Self::Shade) {
                    0x00C0FF
                } else {
                    -16777216
                };
                word.obj("Selection")?
                    .obj("Shading")?
                    .set("BackgroundPatternColor", color)?;
            }
            Self::Border(button) => {
                word.obj("WordBasic")?.command(button)?;
            }
        }
        Ok(())
    }
}

fn select(word: &Com, doc: &Document, table: &Com, block: bool) -> Result<()> {
    if block {
        let first = cell(table, 1, 1)?;
        let start = first.obj("Range")?.get("Start")?.i32()?;
        let end = cell(table, 2, 2)?.obj("Range")?.get("End")?.i32()?;
        doc.range(start, end)?.call("Select", &[])?;
        first.call("Select", &[])?;
        let selection = word.obj("Selection")?;
        selection.call("MoveRight", args![12, 1, 1])?;
        selection.call("MoveDown", args![5, 1, 1])?;
    } else {
        cell(table, 2, 2)?.call("Select", &[])?;
    }
    Ok(())
}

struct CellCase {
    name: String,
    style: &'static str,
    block: bool,
    actions: Vec<Action>,
    tracked: bool,
}

fn cell_cases(names: &[String]) -> Result<Vec<CellCase>> {
    use Action::*;
    let mut cases = Vec::new();
    let mut add = |name, style, block, actions: &[Action], tracked| {
        cases.push(CellCase {
            name,
            style,
            block,
            actions: actions.to_vec(),
            tracked,
        });
    };
    for style in ["grid", "plain"] {
        for (key, action) in [
            ("shade", Shade),
            ("top", Border("BorderTop")),
            ("left", Border("BorderLeft")),
            ("bottom", Border("BorderBottom")),
            ("right", Border("BorderRight")),
            ("outside", Border("BorderOutside")),
            ("none", Border("BorderNone")),
        ] {
            add(format!("{style}_{key}"), style, false, &[action], false);
            add(
                format!("{style}_{key}_block"),
                style,
                true,
                &[action],
                false,
            );
        }
        add(
            format!("{style}_unshade"),
            style,
            false,
            &[Shade, Unshade],
            false,
        );
        for (key, button) in [
            ("top", "BorderTop"),
            ("right", "BorderRight"),
            ("outside", "BorderOutside"),
        ] {
            add(
                format!("{style}_{key}_twice"),
                style,
                false,
                &[Border(button); 2],
                false,
            );
        }
    }
    add("grid_shade_tracked".into(), "grid", false, &[Shade], true);
    add(
        "plain_bottom_tracked".into(),
        "plain",
        false,
        &[Border("BorderBottom")],
        true,
    );

    for name in names {
        ensure!(
            cases.iter().any(|case| &case.name == name),
            "unknown cell case: {name}"
        );
    }
    if !names.is_empty() {
        cases.retain(|case| names.contains(&case.name));
    }
    Ok(cases)
}

#[test]
fn validate_all_cell_filters_before_writing() -> Result<()> {
    assert_eq!(cell_cases(&[])?.len(), 38);
    assert!(cell_cases(&["plain_top".into(), "typo".into()]).is_err());
    assert_eq!(cell_cases(&["grid_top".into()])?.len(), 1);
    Ok(())
}

impl Cases<'_> {
    pub(super) fn cells(&self, names: &[String]) -> Result<()> {
        for CellCase {
            name,
            style,
            block,
            actions,
            tracked,
        } in cell_cases(names)?
        {
            let doc = Document::new(self.word)?;
            let table = table(&doc, style)?;
            for r in 1..=3 {
                for c in 1..=3 {
                    cell(&table, r, c)?
                        .obj("Range")?
                        .set("Text", format!("{r}{c}"))?;
                }
            }
            doc.set("TrackRevisions", tracked)?;
            for action in actions {
                select(self.word, &doc, &table, block)?;
                action.apply(self.word).with_context(|| name.clone())?;
            }
            let count = self
                .word
                .obj("Selection")?
                .obj("Cells")?
                .get("Count")?
                .i32()?;
            let path = self.write(doc, &name)?;
            println!("== {name} (cells selected {count})");
            markup::table(&path, false)?;
        }
        Ok(())
    }

    pub(super) fn merged(&self) -> Result<()> {
        for (axis, row, col) in [("rows", 2, 1), ("columns", 1, 2)] {
            for button in [
                "shade",
                "BorderBottom",
                "BorderTop",
                "BorderRight",
                "BorderNone",
                "below",
            ] {
                for style in ["plain", "grid"] {
                    let doc = Document::new(self.word)?;
                    let table = table(&doc, style)?;
                    cell(&table, 1, 1)?.call("Merge", args![cell(&table, row, col)?])?;
                    let target = if button == "below" { row + 1 } else { 1 };
                    cell(&table, target, 1)?.call("Select", &[])?;
                    let action = match button {
                        "shade" => Action::Shade,
                        "below" => Action::Border("BorderTop"),
                        _ => Action::Border(button),
                    };
                    action.apply(self.word)?;
                    let path = self.write(doc, &format!("merged_{axis}_{button}_{style}"))?;
                    println!("== {axis} {button} {style}");
                    markup::table(&path, true)?;
                }
            }
        }
        Ok(())
    }
}
