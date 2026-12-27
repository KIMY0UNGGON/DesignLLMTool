use super::automation::{action, controls, item, native_session, open, run, save};
use crate::{args, com::Com, opc::part};
use anyhow::{ensure, Context, Result};
use std::{collections::BTreeMap, path::Path};

const SAMPLES: [(&str, &str); 11] = [
    ("columns", ""),
    ("unequal", ""),
    ("borders", "tbl"),
    ("cleared", "tbl"),
    ("stories", "head head foot foot atno atno"),
    ("fields", "bokm %hlk %bmk"),
    ("notes", "fn en atno atno"),
    ("shapes", "gso gso gso gso"),
    ("boxes", "gso gso gso gso gso gso gso gso gso"),
    ("cell", "head atno tbl %hlk bokm fn atno"),
    ("combined", "bokm foot atno atno fn fn atno atno gso %hlk"),
];
fn pages(h: &Com) -> Result<i32> {
    h.get("PageCount")?.i32()
}

pub(super) fn author(work: &Path) -> Result<()> {
    run(90, |h| {
        for (name, spec) in SAMPLES {
            open(h, &work.join(format!("{name}.hwp")))?;
            let mut counts = BTreeMap::new();
            for (key, _) in controls(h)? {
                *counts.entry(key).or_insert(0) += 1;
            }
            let mut expected = BTreeMap::new();
            for key in ["secd", "cold"].into_iter().chain(spec.split_whitespace()) {
                *expected.entry(key.to_owned()).or_insert(0) += 1;
            }
            let count = pages(h)?;
            ensure!(
                counts == expected && count == if name == "notes" { 2 } else { 1 },
                "{name}: {count} pages, controls {counts:?}, expected {expected:?}"
            );
            println!("{name} {count} {counts:?}");
        }
        Ok(())
    })
}

fn pictures(h: &Com) -> Result<Vec<Com>> {
    Ok(controls(h)?
        .into_iter()
        .filter_map(|(id, c)| (id == "gso").then_some(c))
        .collect())
}
fn size(ctrl: &Com) -> Result<(i32, i32)> {
    let properties = ctrl.obj("Properties")?;
    Ok((item(&properties, "Width")?, item(&properties, "Height")?))
}
fn sizes(h: &Com) -> Result<Vec<(i32, i32)>> {
    pictures(h)?.iter().map(size).collect()
}

pub(super) fn measure(work: &Path) -> Result<()> {
    let png = work.join("pic.png");
    image::RgbImage::from_pixel(60, 40, image::Rgb([200, 80, 40])).save(&png)?;
    native_session(|h| {
        ensure!(
            !h.call(
                "InsertPicture",
                args![
                    png.to_string_lossy().as_ref(),
                    true,
                    1,
                    false,
                    false,
                    0,
                    30,
                    20
                ]
            )?
            .is_empty(),
            "failed to insert picture"
        );
        action(h, "Cancel")?;
        for (i, (width, height)) in [(8504, 5669), (12345, 4321), (7401, 9342)]
            .into_iter()
            .enumerate()
        {
            if i > 0 {
                let ctrl = pictures(h)?.into_iter().next().context("no picture")?;
                let props = ctrl.obj("Properties")?;
                props.call("SetItem", args!["Width", width])?;
                props.call("SetItem", args!["Height", height])?;
                ctrl.set("Properties", props)?;
            }
            ensure!(pages(h)? == 1, "unexpected page count");
            let path = work.join(format!("measure{i}.hwp"));
            save(h, &path, "HWP")?;
            open(h, &path)?;
            ensure!(
                sizes(h)? == [(width, height)],
                "reopened size differs in {}",
                path.display()
            );
            // Accessing PageCount makes Hangul settle the rendering matrices.
            ensure!(pages(h)? == 1, "unexpected page count after reopen");
            let saved = work.join(format!("settled{i}.hwp"));
            save(h, &saved, "HWP")?;
            super::records::verify(work, &saved, (width, height))?;
        }
        Ok(())
    })
}

pub(super) fn verify(work: &Path) -> Result<()> {
    let mut resized = vec![(15900, 15180); 5];
    resized[0] = (7401, 9342);
    for (source, target, expected) in [
        ("resized", "resized-again", resized),
        ("resized_new", "inserted-again", vec![(12345, 4321)]),
    ] {
        native_session(|h| {
            let saved = work.join(format!("{target}.hwp"));
            for path in [work.join(format!("{source}.hwp")), saved.clone()] {
                open(h, &path)?;
                let actual = sizes(h)?;
                let count = pages(h)?;
                ensure!(
                    actual == expected && count as usize == expected.len(),
                    "{}: {actual:?}, {count} pages",
                    path.display()
                );
                if path != saved {
                    save(h, &saved, "HWP")?;
                }
            }
            println!("{source} {expected:?}");
            Ok(())
        })?;
    }
    native_session(|h| {
        for name in ["note_source", "note_edit", "note_again"] {
            open(h, &work.join(format!("{name}.hwp")))?;
            ensure!(pages(h)? == 2, "{name} must have two pages");
            if name == "note_edit" {
                save(h, &work.join("note_again.hwp"), "HWP")?;
            }
            let hwpx = work.join(format!("{name}.hwpx"));
            save(h, &hwpx, "HWPX")?;
            let xml = part(&hwpx, "Contents/section0.xml")?;
            let doc = roxmltree::Document::parse(&xml)?;
            let notes = doc
                .descendants()
                .filter(|n| matches!(n.tag_name().name(), "footNote" | "endNote"))
                .collect::<Vec<_>>();
            ensure!(notes.len() == 2, "{name}: missing notes");
            let expected = if name == "note_source" {
                ["FootText", "EndText"]
            } else {
                ["각주Text", "미주Text"]
            };
            for ((note, text), kind) in notes.iter().zip(expected).zip(["FOOTNOTE", "ENDNOTE"]) {
                let actual = note
                    .descendants()
                    .filter(|n| n.has_tag_name("t"))
                    .filter_map(|n| n.text())
                    .collect::<String>();
                let numbers = note
                    .descendants()
                    .filter(|n| n.has_tag_name("autoNum"))
                    .map(|n| (n.attribute("num"), n.attribute("numType")))
                    .collect::<Vec<_>>();
                ensure!(
                    actual.trim() == text && numbers == [(Some("1"), Some(kind))],
                    "{name}: {actual} {numbers:?}"
                );
                println!("{name} {actual} {numbers:?}");
            }
        }
        Ok(())
    })
}
