//! Compare baseline drift per page separately from horizontal and font diagnostics.
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(untagged)]
enum Fonts {
    One(String),
    Many(Vec<String>),
}
type Span = (f64, f64, Fonts, String);
#[derive(Default)]
struct Line {
    page: usize,
    x: f64,
    y: f64,
    fonts: BTreeSet<String>,
}
fn lines(pages: Vec<Vec<Span>>) -> Result<BTreeMap<String, Line>> {
    let mut result = BTreeMap::new();
    for (i, mut page) in pages.into_iter().enumerate() {
        page.retain(|s| !s.3.trim().is_empty());
        page.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.total_cmp(&b.0)));
        for row in page.chunk_by(|a, b| a.1 == b.1) {
            let mut line = Line {
                page: i,
                x: row[0].0,
                y: row[0].1,
                ..Default::default()
            };
            let mut label = String::new();
            for (_, _, fonts, text) in row {
                label.extend(text.split_whitespace());
                match fonts {
                    Fonts::One(s) => {
                        line.fonts.insert(s.clone());
                    }
                    Fonts::Many(v) => line.fonts.extend(v.iter().cloned()),
                }
            }
            ensure!(!result.contains_key(&label), "repeated line {label:?}");
            result.insert(label, line);
        }
    }
    Ok(result)
}

fn compare(path: &Path) -> Result<bool> {
    let reference = crate::pdf::word(&path.with_extension("pdf"))?;
    fs::write(
        path.with_extension("word.json"),
        serde_json::to_vec(&reference)?,
    )?;
    let product: Vec<Vec<Span>> =
        serde_json::from_slice(&fs::read(path.with_extension("product.json"))?)?;
    let m = product.len();
    let n = reference.as_array().context("missing pages")?.len();
    let want = lines(serde_json::from_value(reference)?)?;
    let got = lines(product)?;
    ensure!(
        !want.is_empty() && want.keys().eq(got.keys()),
        "missing or unmatched lines in {}",
        path.display()
    );
    let (mut moved, mut fonts, mut dx, mut dy, mut drift) = (0, 0, 0_f64, 0_f64, 0_f64);
    let mut offsets = vec![(f64::INFINITY, f64::NEG_INFINITY); n];
    for (label, r) in &want {
        let p = &got[label];
        dx = dx.max((p.x - r.x).abs());
        if r.fonts != p.fonts {
            fonts += 1;
        }
        if r.page != p.page {
            moved += 1;
            continue;
        }
        let delta = p.y - r.y;
        dy = dy.max(delta.abs());
        let (low, high) = &mut offsets[r.page];
        *low = low.min(delta);
        *high = high.max(delta);
        drift = drift.max(*high - *low);
    }
    println!("{} pages={m}/{n} lines={} moved={moved} max_dx={dx:.3} max_dy={dy:.3} drift={drift:.3} different_font_names={fonts}",path.file_stem().unwrap().to_string_lossy(),want.len());
    Ok(m == n && moved == 0 && dy.max(drift) <= 0.5)
}

#[cfg(windows)]
fn export(files: &[PathBuf]) -> Result<()> {
    use crate::{
        args,
        com::V,
        session::{App, Session},
    };
    use windows::Win32::{Graphics::Gdi::*, UI::HiDpi::GetDpiForSystem};
    Session::run(App::Word, 90, |word| {
        let (dpi, system) = unsafe {
            let dc = GetDC(None);
            let dpi = GetDeviceCaps(Some(dc), LOGPIXELSY);
            ReleaseDC(None, dc);
            (dpi, GetDpiForSystem())
        };
        println!(
            "{} {} {} logpixelsy={dpi} get_dpi_for_system={system} PID {}",
            word.get("Version")?.string()?,
            word.get("Build")?.string()?,
            word.obj("LanguageSettings")?
                .at("LanguageID", args![2])?
                .i32()?,
            word.pid
        );
        let docs = word.obj("Documents")?;
        for path in files {
            let mut args = vec![
                V::from(path.to_str().context("invalid path")?),
                false.into(),
                true.into(),
                false.into(),
            ];
            args.extend([V::Missing; 7]);
            // The application stays hidden. Word needs a document window to resolve fonts.
            args.extend([V::Missing, V::from(false)]);
            let doc = docs.call("Open", &args)?.object()?;
            let result = (|| -> Result<()> {
                ensure!(
                    !word.get("Visible")?.bool()? && doc.obj("Windows")?.get("Count")?.i32()? == 1,
                    "expected one window in hidden Word"
                );
                doc.call("Repaginate", &[])?;
                doc.call(
                    "ExportAsFixedFormat",
                    args![
                        path.with_extension("pdf")
                            .to_str()
                            .context("invalid PDF path")?,
                        17,
                        false
                    ],
                )?;
                println!(
                    "{} {}",
                    path.file_stem().unwrap().to_string_lossy(),
                    doc.get("CompatibilityMode")?.i32()?
                );
                Ok(())
            })();
            doc.call("Close", args![0])?;
            result?;
        }
        Ok(())
    })
}
pub fn run(dir: &Path, compare_only: bool) -> Result<()> {
    let mut files = Vec::<PathBuf>::new();
    for entry in fs::read_dir(std::path::absolute(dir)?)? {
        let path = entry?.path();
        if path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("kr-nts__"))
            && path.extension().is_some_and(|e| e == "docx")
        {
            files.push(path);
        }
    }
    ensure!(!files.is_empty(), "missing NTS composites");
    files.sort();
    if !compare_only {
        #[cfg(windows)]
        export(&files)?;
        #[cfg(not(windows))]
        anyhow::bail!("Word export requires Windows");
    }
    let mut ok = true;
    for path in files {
        ok &= compare(&path)?;
    }
    ensure!(ok, "Word layout mismatch");
    Ok(())
}

#[test]
fn reject_reused_labels_across_pages() {
    let spans = serde_json::from_str(r#"[[[0,1,"A","a b"]],[[2,3,["B"],"ab"]]]"#).unwrap();
    assert!(lines(spans).is_err());
}
