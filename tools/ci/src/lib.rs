//! Shared inputs and checks for the packaging tools.
use anyhow::{ensure, Context, Result};
use regex::Regex;
use serde::{ser::SerializeStruct, Deserialize, Serialize, Serializer};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::Path};

pub const INDEX: &str = "third-party-licenses.json";

#[derive(Debug, Deserialize)]
pub struct Entry {
    pub name: String,
    pub version: String,
    pub source: Option<String>,
    pub license: Option<String>,
    #[serde(default)]
    pub license_files: Vec<LicenseFile>,
}

// Preserve the release index format. A copied record with no source has a
// JSON null, while a missing crate has no source field at all.
impl Serialize for Entry {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let copied = !self.license_files.is_empty();
        let mut entry = serializer.serialize_struct("Entry", if copied { 5 } else { 4 })?;
        entry.serialize_field("name", &self.name)?;
        entry.serialize_field("version", &self.version)?;
        if copied {
            entry.serialize_field("source", &self.source)?;
        }
        entry.serialize_field("license", &self.license)?;
        entry.serialize_field("license_files", &self.license_files)?;
        entry.end()
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct LicenseFile {
    pub path: String,
    pub sha256: Option<String>,
    pub bytes: Option<u64>,
}

pub fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

pub fn read_index(path: &Path) -> Result<Vec<Entry>> {
    let text = fs::read_to_string(path).with_context(|| path.display().to_string())?;
    Ok(serde_json::from_str(text.trim_start_matches('\u{feff}'))?)
}

pub fn write_index(out: &Path, entries: &[Entry]) -> Result<()> {
    fs::write(
        out.join(INDEX),
        serde_json::to_string_pretty(entries)? + "\n",
    )?;
    Ok(())
}

pub type Deps = BTreeMap<(String, String), String>;

pub fn read_deps(path: &Path, mut non_registry: impl FnMut(&str)) -> Result<Deps> {
    let pattern = Regex::new(r"^(\S+) v(\S+)( \([^|]*\))?\|(.*?)(?: \(\*\))?$")?;
    let mut deps = BTreeMap::new();
    for line in fs::read_to_string(path)?
        .lines()
        .filter(|s| !s.trim().is_empty())
    {
        let row = pattern.captures(line).with_context(|| {
            format!("{}: cannot read the dependency line {line:?} (expected cargo tree -f '{{p}}|{{l}}')", path.display())
        })?;
        let (name, version) = (&row[1], &row[2]);
        if name.starts_with("designllm-") {
            continue;
        }
        ensure!(
            !name.contains(['/', '\\', ':']) && !version.contains(['/', '\\', ':']),
            "invalid dependency: {line}"
        );
        if row
            .get(3)
            .is_some_and(|extra| extra.as_str() != " (proc-macro)")
        {
            non_registry(line);
        }
        deps.insert(
            (name.to_owned(), version.to_owned()),
            row[4].trim().to_owned(),
        );
    }
    Ok(deps)
}

pub fn check_relative(relative: &str) -> Result<()> {
    ensure!(
        !relative.contains(['\\', ':'])
            && !relative.split('/').any(|s| matches!(s, "" | "." | "..")),
        "invalid relative file name: {relative:?}"
    );
    Ok(())
}

pub fn write_file(out: &Path, relative: &str, bytes: &[u8]) -> Result<()> {
    check_relative(relative)?;
    let dest = out.join(relative);
    fs::create_dir_all(dest.parent().context("missing parent")?)?;
    fs::write(dest, bytes)?;
    Ok(())
}

/// Walk only regular files, never links to another tree.
pub fn files(dir: &Path) -> Result<Vec<String>> {
    let mut files = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(folder) = dirs.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                dirs.push(entry.path());
            } else if kind.is_file() {
                files.push(
                    entry
                        .path()
                        .strip_prefix(dir)?
                        .to_str()
                        .context("non-UTF-8 file name")?
                        .replace('\\', "/"),
                );
            }
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn license_paths_stay_in_package() {
        for path in [
            "../LICENSE",
            "x/../secret",
            "C:/license",
            "/root",
            r"..\file",
        ] {
            assert!(check_relative(path).is_err());
        }
        assert!(check_relative("third-party-licenses/pkg-1/LICENSE").is_ok());
    }
}
