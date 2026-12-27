//! Assemble notices for the target's cargo tree from the checked-in license texts.
use anyhow::{bail, ensure, Context, Result};
use designllm_ci::{
    check_relative, digest, files, read_deps, read_index, write_file, write_index, Deps, Entry,
    LicenseFile, INDEX,
};
use regex::Regex;
use std::{
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

const USAGE: &str = "package_notices --texts DIR [--extra-texts DIR]... --deps FILE --template FILE --platform NAME --out DIR [--strict]";

struct Options {
    texts: PathBuf,
    extra: Vec<PathBuf>,
    deps: PathBuf,
    template: PathBuf,
    platform: String,
    out: PathBuf,
    strict: bool,
}

impl Options {
    fn parse() -> Result<Self> {
        let mut args = env::args().skip(1);
        let mut options = HashMap::new();
        let mut extra = vec![];
        let mut strict = false;
        while let Some(arg) = args.next() {
            if arg == "--strict" {
                strict = true;
                continue;
            }
            let (name, value) = match arg.split_once('=') {
                Some((name, value)) => (name, value.to_owned()),
                None => (arg.as_str(), args.next().context(USAGE)?),
            };
            match name {
                "--extra-texts" => extra.push(value.into()),
                "--texts" | "--deps" | "--template" | "--platform" | "--out" => {
                    options.insert(name.to_owned(), value);
                }
                _ => bail!("unrecognized argument {arg}\n{USAGE}"),
            }
        }
        Ok(Self {
            texts: options.remove("--texts").context(USAGE)?.into(),
            extra,
            deps: options.remove("--deps").context(USAGE)?.into(),
            template: options.remove("--template").context(USAGE)?.into(),
            platform: options.remove("--platform").context(USAGE)?,
            out: options.remove("--out").context(USAGE)?.into(),
            strict,
        })
    }
}

fn copy_license(root: &Path, out: &Path, file: &mut LicenseFile) -> Result<()> {
    file.path = file.path.replace('\\', "/");
    check_relative(&file.path)?;
    let path = root.join(&file.path);
    let bytes = fs::read(&path).with_context(|| path.display().to_string())?;
    if let Some(sha) = &file.sha256 {
        ensure!(
            digest(&bytes).eq_ignore_ascii_case(sha),
            "{} does not match the SHA-256 in {INDEX}",
            path.display()
        );
    }
    if let Some(expected) = file.bytes {
        ensure!(
            bytes.len() as u64 == expected,
            "{} does not have the size in {INDEX}",
            path.display()
        );
    }
    write_file(out, &file.path, &bytes)
}

fn render(
    template: &str,
    deps: &Deps,
    platform: &str,
    metadata: usize,
    missing: usize,
) -> Result<String> {
    let warning = if missing == 0 {
        String::new()
    } else {
        format!("- {missing} crate(s) of this platform have no license text in this package yet; THIRD_PARTY_LICENSES.txt lists them with their license expression.\n")
    };
    let text = template
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace("@PLATFORM@", platform)
        .replace("@METADATA_COUNT@", &metadata.to_string())
        .replace("@MISSING@\n", &warning);
    let conditional = Regex::new(r"^@IF_CRATE (\S+) (\S+)@ ?")?;
    let mut notice = String::new();
    for line in text.split_inclusive('\n') {
        let Some(captures) = conditional.captures(line) else {
            notice.push_str(line);
            continue;
        };
        let (prefix, [name, version]) = captures.extract();
        if deps.contains_key(&(name.into(), version.into())) {
            notice.push_str(&line[prefix.len()..]);
        } else {
            let linked: Vec<_> = deps
                .keys()
                .filter(|(n, _)| n == name)
                .map(|(_, v)| v)
                .collect();
            ensure!(
                linked.is_empty(),
                "notice for {name} {version}, but this graph links {name} {linked:?}"
            );
        }
    }
    Ok(notice)
}

type Index<'a> = HashMap<(String, String), (&'a Path, Entry)>;

fn load_index(opts: &Options) -> Result<Index<'_>> {
    let mut index = HashMap::new();
    for root in std::iter::once(&opts.texts).chain(&opts.extra) {
        for entry in read_index(&root.join(INDEX))? {
            let key = (entry.name.clone(), entry.version.clone());
            if let Some((first, dup)) = index.insert(key, (root.as_path(), entry)) {
                bail!(
                    "{} {} is listed in both {} and {}",
                    dup.name,
                    dup.version,
                    first.display(),
                    root.display()
                );
            }
        }
    }
    Ok(index)
}

#[derive(Default)]
struct Catalog {
    records: Vec<Entry>,
    missing: Vec<Entry>,
}

fn copy_texts(opts: &Options, deps: &Deps) -> Result<Catalog> {
    let mut index = load_index(opts)?;
    let mut catalog = Catalog::default();
    let mut keys: Vec<_> = deps.keys().collect();
    keys.sort_by_cached_key(|(name, version)| (name.to_lowercase(), version.as_str()));
    for key in keys {
        let (name, version) = key;
        let Some((root, mut entry)) = index
            .remove(key)
            .filter(|(_, e)| !e.license_files.is_empty())
        else {
            let license = &deps[key];
            catalog.missing.push(Entry {
                name: name.clone(),
                version: version.clone(),
                source: None,
                license: Some(if license.is_empty() {
                    "no license in Cargo metadata".into()
                } else {
                    license.clone()
                }),
                license_files: vec![],
            });
            continue;
        };
        ensure!(
            entry.license.is_some(),
            "{INDEX}: {name} {version} is missing its license field"
        );
        for file in &mut entry.license_files {
            copy_license(root, &opts.out, file)?;
        }
        catalog.records.push(entry);
    }
    for file in files(&opts.texts.join("notices"))? {
        let rel = format!("notices/{file}");
        write_file(&opts.out, &rel, &fs::read(opts.texts.join(&rel))?)?;
    }

    Ok(catalog)
}

fn license_list(platform: &str, records: &[Entry], missing: &[Entry]) -> String {
    let mut lines = vec![];
    for entry in records {
        let paths: Vec<_> = entry
            .license_files
            .iter()
            .map(|f| f.path.as_str())
            .collect();
        lines.push(format!(
            "- {} {}: {} ({})",
            entry.name,
            entry.version,
            entry.license.as_deref().unwrap_or_default(),
            paths.join(", ")
        ));
    }
    let count = missing.len();
    let mut body = format!(
        "Rust dependency licenses ({platform}: the crates `cargo tree -e normal` lists for this build from Cargo.lock: every crate linked into DesignLLMTool, plus the proc-macro crates used to build it)\n\nEach license text is included under third-party-licenses/<crate>-<version>/\n{}\n", lines.join("\n")
    );
    if count > 0 {
        body.push_str(&format!("\nLicense texts not included in this package yet ({count} crate(s)): the repository holds no copy of these texts. The license expression is the one in the crate's Cargo metadata.\n"));
        for entry in missing {
            body.push_str(&format!(
                "- {} {}: {}\n",
                entry.name,
                entry.version,
                entry.license.as_deref().unwrap_or_default()
            ));
        }
    }
    body
}

fn package(opts: Options) -> Result<()> {
    let out = &opts.out;
    ensure!(out.is_dir(), "package folder {} is missing", out.display());
    let deps = read_deps(&opts.deps, |_| {})?;
    ensure!(
        !deps.is_empty(),
        "{} lists no third-party crate",
        opts.deps.display()
    );
    let Catalog {
        mut records,
        missing,
    } = copy_texts(&opts, &deps)?;
    let platform = &opts.platform;
    let count = missing.len();
    let included = records.len();
    let metadata = records
        .iter()
        .filter(|entry| {
            entry
                .license_files
                .iter()
                .any(|file| file.path.ends_with("/CRATE-METADATA.txt"))
        })
        .count();
    let body = license_list(platform, &records, &missing);
    let absent: Vec<_> = missing
        .iter()
        .map(|entry| format!("{} {}", entry.name, entry.version))
        .collect();
    records.extend(missing);
    fs::write(out.join("THIRD_PARTY_LICENSES.txt"), body)?;
    write_index(out, &records)?;
    let notice = render(
        &fs::read_to_string(&opts.template)?,
        &deps,
        platform,
        metadata,
        count,
    )
    .with_context(|| opts.template.display().to_string())?;
    fs::write(out.join("THIRD_PARTY_NOTICES.txt"), notice)?;

    println!("{platform}: {included} crate(s) with license texts, {count} without, {metadata} with Cargo metadata only");
    if count > 0 {
        let message = format!(
            "{count} crate(s) of {platform} have no license text in the repository: {}",
            absent.join(", ")
        );
        ensure!(!opts.strict, "{message}");
        println!("::warning::{message}");
    }
    Ok(())
}

fn main() -> ExitCode {
    if matches!(env::args().nth(1).as_deref(), Some("-h" | "--help")) {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if let Err(error) = Options::parse().and_then(package) {
        println!("::error::{error:#}");
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
