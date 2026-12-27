//! Validate license references and checksums in a finished macOS or Linux package.

use anyhow::{ensure, Context, Result};
use designllm_ci::{digest, Entry, INDEX};
use flate2::read::GzDecoder;
use regex::Regex;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const LISTS: [&str; 2] = ["THIRD_PARTY_NOTICES.txt", "THIRD_PARTY_LICENSES.txt"];

fn unpack(reader: impl Read, destination: &Path) -> Result<PathBuf> {
    let mut tar = tar::Archive::new(reader);
    for member in tar.entries()? {
        let mut member = member?;
        let kind = member.header().entry_type();
        let path = member.path()?;
        let name = path.to_string_lossy();
        ensure!(
            (kind.is_file() || kind.is_dir())
                && !name.starts_with('/')
                && !name.contains(['\\', ':'])
                && !name.split('/').any(|part| part == ".."),
            "refusing member {name:?} (invalid path, link or special file)"
        );
        ensure!(member.unpack_in(destination)?, "member outside package");
    }
    io::copy(&mut tar.into_inner(), &mut io::sink())?;
    let mut tops = fs::read_dir(destination)?;
    let root = tops.next().transpose()?.map(|entry| entry.path());
    root.filter(|path| path.is_dir() && tops.next().is_none())
        .context("expected one package folder at the top")
}

fn opens(root: &Path, reference: &str) -> Result<PathBuf> {
    ensure!(!reference.contains('\\'), "Windows path separator");
    ensure!(
        !reference.starts_with('/') && !reference.contains(':'),
        "outside the package"
    );
    let mut relative = PathBuf::new();
    for part in reference.split('/') {
        match part {
            "" | "." => (),
            ".." => ensure!(relative.pop(), "outside the package"),
            name => relative.push(name),
        }
    }
    let path = root.join(relative);
    if reference.ends_with('/') {
        ensure!(path.is_dir(), "folder missing");
    } else if !path.is_dir() {
        let _ = File::open(&path)?.read(&mut [0])?;
    }
    Ok(path)
}

fn check(root: &Path) -> Result<(Vec<String>, usize)> {
    let mut problems = Vec::new();
    let mut checked = HashSet::new();
    for name in LISTS.into_iter().chain([INDEX]) {
        if !root.join(name).is_file() {
            problems.push(format!("{name}: missing"));
        }
    }
    // Match only local references. A placeholder such as <crate> terminates a path.
    let paths =
        Regex::new(r"(?:^|[^\w./:\\-])((?:third-party-licenses|notices|assets)[/\\][^\s,;()<>]*)")?;
    let files = Regex::new(
        r"(?:^|[^\w./\\-])(THIRD_PARTY_LICENSES\.txt|THIRD_PARTY_NOTICES\.txt|third-party-licenses\.json)\b",
    )?;
    for name in LISTS {
        let path = root.join(name);
        if !path.is_file() {
            continue;
        }
        for (number, line) in fs::read_to_string(path)?.lines().enumerate() {
            let folders = paths
                .captures_iter(line)
                .map(|c| c.extract::<1>().1[0].trim_end_matches(['.', ':']));
            let lists = files
                .captures_iter(line)
                .filter_map(|c| c.get(1))
                .filter(|m| !line[m.end()..].starts_with('-'))
                .map(|m| m.as_str());
            for reference in folders.chain(lists) {
                checked.insert(reference.to_owned());
                if let Err(error) = opens(root, reference) {
                    problems.push(format!("{name}:{}: {reference}: {error}", number + 1));
                }
            }
        }
    }
    let index = root.join(INDEX);
    if index.is_file() {
        let entries: Vec<Entry> = serde_json::from_slice(&fs::read(index)?)?;
        for entry in entries {
            for item in entry.license_files {
                let reference = item.path;
                let result = opens(root, &reference).and_then(|path| {
                    if let Some(sha) = item.sha256.filter(|s| !s.is_empty()) {
                        ensure!(
                            digest(&fs::read(path)?).eq_ignore_ascii_case(&sha),
                            "SHA-256 differs from {INDEX}"
                        );
                    }
                    Ok(())
                });
                if let Err(error) = result {
                    problems.push(format!(
                        "{INDEX}: {} {}: {reference}: {error}",
                        entry.name, entry.version
                    ));
                }
                checked.insert(reference);
            }
        }
    }
    Ok((problems, checked.len()))
}

fn main() -> Result<ExitCode> {
    let mut args = std::env::args_os().skip(1);
    let usage = "usage: check_package_notices <package.tar.gz>";
    let archive = PathBuf::from(args.next().context(usage)?);
    ensure!(args.next().is_none(), "{usage}");
    let name = archive.file_name().context(usage)?.to_string_lossy();
    let temp = tempfile::tempdir()?;
    let root = unpack(GzDecoder::new(File::open(&archive)?), temp.path())
        .with_context(|| archive.display().to_string())?;
    let (problems, count) = check(&root)?;
    if problems.is_empty() {
        println!("{name}: {count} notice reference(s) open");
        Ok(ExitCode::SUCCESS)
    } else {
        for problem in &problems {
            println!("::error::{name}: {problem}");
        }
        println!("{name}: {} broken notice reference(s)", problems.len());
        Ok(ExitCode::FAILURE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_local_references_once_and_reports_each_failure() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::create_dir(root.join("notices"))?;
        fs::write(root.join("notices/MIT"), "abc")?;
        fs::write(root.join(LISTS[0]), "notices/<crate>/ (notices/MIT), notices/MIT.\nhttps://x/assets/nope x-THIRD_PARTY_LICENSES.txt THIRD_PARTY_LICENSES.txt-other")?;
        fs::write(
            root.join(LISTS[1]),
            "third-party-licenses.json: notices/MIT",
        )?;
        fs::write(
            root.join(INDEX),
            r#"[{"name":"x","version":"1","license_files":[{"path":"notices/MIT","sha256":"BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"}]}]"#,
        )?;
        assert_eq!(check(root)?, (vec![], 3));

        fs::write(root.join("notices/MIT"), "changed")?;
        fs::write(
            root.join(LISTS[1]),
            "assets/absent/ notices\\MIT\nnotices/../../outside",
        )?;
        let (problems, _) = check(root)?;
        assert_eq!(problems.len(), 4);
        assert!(problems[0].contains("folder missing"));
        assert!(problems[1].contains("Windows path separator"));
        assert!(problems[2].contains("outside the package"));
        assert!(problems[3].contains("SHA-256 differs"));
        Ok(())
    }

    #[test]
    fn refuses_archive_links_and_ambiguous_roots() -> Result<()> {
        for link in [false, true] {
            let temp = tempfile::tempdir()?;
            let mut builder = tar::Builder::new(Vec::new());
            builder.append_dir("package", temp.path())?;
            if link {
                let mut header = tar::Header::new_gnu();
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_size(0);
                builder.append_link(&mut header, "package/link", "../outside")?;
            } else {
                builder.append_dir("second", temp.path())?;
            }
            let data = builder.into_inner()?;
            let err = unpack(&data[..], temp.path()).expect_err("invalid package was accepted");
            assert!(err.to_string().contains(if link {
                "refusing member"
            } else {
                "one package folder"
            }));
        }
        Ok(())
    }
}
