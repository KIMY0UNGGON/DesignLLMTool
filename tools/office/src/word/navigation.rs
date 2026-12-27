use super::{
    automation::{all_markup, open},
    input::inputs,
};
use crate::{args, com::Com};
use anyhow::{ensure, Context, Result};
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
struct Stop(i32, i32, i32, String);

fn walk(word: &Com, path: &Path, command: &str) -> Result<Vec<Stop>> {
    let doc = open(word, path)?;
    all_markup(&doc)?;
    let sel = doc.obj("ActiveWindow")?.obj("Selection")?;
    let start = if command.contains("Previous") {
        doc.obj("Content")?.get("End")?.i32()? - 1
    } else {
        0
    };
    sel.call("SetRange", args![start, start])?;
    let mut stops = vec![];
    for _ in 0..18 {
        match command {
            "NextRevision" | "PreviousRevision" => {
                sel.call(command, args![false])?;
            }
            "NextChangeOrComment" => word.obj("WordBasic")?.command(command)?,
            _ => {
                word.obj("CommandBars")?
                    .call("ExecuteMso", args![command])?;
            }
        }
        let text = sel.get("Text")?;
        let stop = Stop(
            sel.get("StoryType")?.i32()?,
            sel.get("Start")?.i32()?,
            sel.get("End")?.i32()?,
            if text.is_empty() {
                "None".into()
            } else {
                text.string()?
            },
        );
        let repeated = stops.contains(&stop);
        stops.push(stop);
        if repeated {
            break;
        }
    }
    println!("{command} {stops:?}");
    Ok(stops)
}
pub fn check(word: &Com) -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let path = scratch.path().join("stories.docx");
    inputs()?
        .get("nav")
        .context("missing navigation fixture")?
        .write(&path, false)?;
    println!(
        "{} {}",
        word.get("Version")?.string()?,
        word.get("Build")?.string()?
    );
    let next = walk(word, &path, "NextRevision")?;
    let prev = walk(word, &path, "PreviousRevision")?;
    let forward = walk(word, &path, "ReviewNextChange")?;
    let back = walk(word, &path, "ReviewPreviousChange")?;
    let basic = walk(word, &path, "NextChangeOrComment")?;
    ensure!(forward == basic, "ribbon and WordBasic disagree");
    ensure!(
        forward.iter().map(|s| s.0).eq([1, 1, 7, 7, 9, 5, 2, 3, 1])
            && forward.last() == forward.first(),
        "unexpected navigation across stories"
    );
    let (first, last) = (&forward[0], &forward[1]);
    let reverse = [last, first]
        .into_iter()
        .chain(forward[2..8].iter().rev())
        .chain([last]);
    ensure!(back.iter().eq(reverse), "incorrect reverse story order");
    ensure!(
        next.iter().eq([first, last, last]) && prev.iter().eq([last, first, first]),
        "unexpected body navigation"
    );
    Ok(())
}
