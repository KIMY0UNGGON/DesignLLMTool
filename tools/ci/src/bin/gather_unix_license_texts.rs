//! Gather missing crate license texts into a scratch folder for manual review.
//! Rerunning this on the checked-in folder would overwrite manually collected texts.
use anyhow::{ensure, Context, Result};
use designllm_ci::{
    check_relative, digest, files, read_deps, read_index, write_file, write_index, Deps, Entry,
    LicenseFile,
};
use regex::Regex;
use serde::Deserialize;
use std::{
    env, fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

const SOURCE: &str = "registry+https://github.com/rust-lang/crates.io-index";

#[derive(Deserialize)]
struct Manifest {
    package: Package,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "kebab-case")]
struct Package {
    license: String,
    license_file: String,
    authors: Vec<String>,
    repository: String,
}

fn bundled(folder: &str) -> &'static [&'static str] {
    match folder {
        "wayland-protocols-0.32.13" => &["protocols/COPYING"],
        "wayland-protocols-plasma-0.3.12" => &[
            "plasma-wayland-protocols/COPYING.LIB",
            "plasma-wayland-protocols/LICENSES/BSD-3-Clause.txt",
            "plasma-wayland-protocols/LICENSES/CC0-1.0.txt",
            "plasma-wayland-protocols/LICENSES/LGPL-2.1-or-later.txt",
            "plasma-wayland-protocols/LICENSES/MIT-CMU.txt",
            "plasma-wayland-protocols/LICENSES/MIT.txt",
        ],
        _ => &[],
    }
}

impl Package {
    fn licenses(&self, src: &Path, folder: &str) -> Result<Vec<String>> {
        static TOP: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)^(LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|UNLICENSE)").unwrap()
        });
        static NESTED: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)licen[cs]e|copying|notice|copyright").unwrap());
        let mut picked = Vec::new();
        let mut others = Vec::new();
        for rel in files(src)? {
            if let Some((_, file)) = rel.rsplit_once('/') {
                if NESTED.is_match(file) {
                    others.push(rel);
                }
            } else if TOP.is_match(&rel) {
                picked.push(rel);
            }
        }
        if !self.license_file.is_empty() {
            let lf = self
                .license_file
                .replace('\\', "/")
                .trim_start_matches("./")
                .to_owned();
            println!("LICENSE-FILE field {folder} {lf}");
            if !picked.contains(&lf) {
                picked.push(lf);
            }
        }
        picked.extend(bundled(folder).iter().map(|s| s.to_string()));
        if !others.is_empty() {
            println!("NESTED {folder} {others:?}");
        }
        Ok(picked)
    }

    fn copy_licenses(
        &self,
        src: &Path,
        out: &Path,
        name: &str,
        version: &str,
    ) -> Result<Vec<LicenseFile>> {
        let folder = format!("{name}-{version}");
        let mut picked = self.licenses(src, &folder)?;
        let metadata_only = picked.is_empty();
        let lic = &self.license;
        if metadata_only {
            println!("METADATA ONLY {folder} {lic}");
            picked.push("CRATE-METADATA.txt".into());
        }
        let root = src.canonicalize()?;
        let mut license_files = Vec::new();
        for rel in &picked {
            check_relative(rel)?;
            let bytes = if metadata_only {
                format!(
                    "This crate ships no license text file. Cargo metadata:\nname: {name}\nversion: {version}\nlicense: {lic}\nauthors: {}\nrepository: {}\nsource: {SOURCE}\n",
                    self.authors.join("; "), self.repository
                ).into_bytes()
            } else {
                let file = src.join(rel);
                ensure!(
                    file.canonicalize()?.starts_with(&root),
                    "license outside {folder}: {rel}"
                );
                fs::read(&file).with_context(|| file.display().to_string())?
            };
            let path = format!("third-party-licenses/{folder}/{rel}");
            write_file(out, &path, &bytes)?;
            license_files.push(LicenseFile {
                path,
                sha256: Some(digest(&bytes)),
                bytes: Some(bytes.len() as u64),
            });
        }
        println!("OK {folder} {picked:?}");
        Ok(license_files)
    }
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).map(PathBuf::from).collect();
    let [registry, index, out, paths @ ..] = args.as_slice() else {
        anyhow::bail!("usage: gather_unix_license_texts REGISTRY_SRC INDEX_JSON OUT DEPS...");
    };
    ensure!(!paths.is_empty(), "expected at least one cargo tree file");
    let mut deps = Deps::new();
    for path in paths {
        deps.extend(read_deps(path, |line| println!("NON-REGISTRY {line}"))?);
    }
    for entry in read_index(index)? {
        if !entry.license_files.is_empty() {
            deps.remove(&(entry.name, entry.version));
        }
    }
    println!("missing {}", deps.len());
    fs::create_dir_all(out)?;
    let mut records = Vec::new();
    for ((name, version), license) in deps {
        let folder = format!("{name}-{version}");
        let src = registry.join(&folder);
        if !src.is_dir() {
            println!("NO SOURCE {folder}");
            continue;
        }
        let Manifest { package } = toml::from_str(&fs::read_to_string(src.join("Cargo.toml"))?)?;
        let lic = &package.license;
        if lic != &license {
            println!("LICENSE MISMATCH {folder} {lic} {license}");
        }
        let license_files = package.copy_licenses(&src, out, &name, &version)?;
        records.push(Entry {
            name,
            version,
            source: Some(SOURCE.into()),
            license: Some(license),
            license_files,
        });
    }
    write_index(out, &records)?;
    println!("records {}", records.len());
    Ok(())
}
