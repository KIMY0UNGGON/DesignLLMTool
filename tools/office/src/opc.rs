//! Read a named package part without extracting the archive to disk.
use anyhow::{Context, Result};
use std::{fs::File, io::Read, path::Path};
pub fn part(path: &Path, name: &str) -> Result<String> {
    let mut archive =
        zip::ZipArchive::new(File::open(path).with_context(|| path.display().to_string())?)?;
    let mut part = archive
        .by_name(name)
        .with_context(|| format!("missing {name} in {}", path.display()))?;
    let mut text = String::new();
    part.read_to_string(&mut text)?;
    Ok(text)
}
