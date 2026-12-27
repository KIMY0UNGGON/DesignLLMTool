use anyhow::Result;
use designllm_ci::{read_index, INDEX};
use std::{fs, process::Command};

#[test]
fn gather_then_package_verifies_texts_and_metadata() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    fs::create_dir_all(dir.join("index/notices"))?;
    fs::write(dir.join("index").join(INDEX), "\u{feff}[]")?;
    fs::write(dir.join("index/notices/extra"), "source notice")?;
    fs::create_dir(dir.join("out"))?;
    fs::write(
        dir.join("deps"),
        "designllm-foo v1 (/src)|\ntext v1 (proc-macro)|MIT (*)\nNoText v2|ISC\n",
    )?;
    fs::write(dir.join("template"), "@PLATFORM@ @METADATA_COUNT@\n@MISSING@\n@IF_CRATE text 1@ included\n@IF_CRATE other 0@ omitted\n")?;
    for (name, license) in [("text-1", "MIT"), ("NoText-2", "ISC")] {
        fs::create_dir(dir.join(name))?;
        fs::write(
            dir.join(name).join("Cargo.toml"),
            format!("[package]\nlicense = '{license}'\n"),
        )?;
    }
    let bytes = b"sample\r\n\xff";
    fs::write(dir.join("text-1/LICENCE"), bytes)?;
    let gathered = Command::new(env!("CARGO_BIN_EXE_gather_unix_license_texts"))
        .current_dir(dir)
        .args([".", "index/third-party-licenses.json", "extra", "deps"])
        .output()?;
    assert!(gathered.status.success(), "{gathered:?}");
    let mut package = Command::new(env!("CARGO_BIN_EXE_package_notices"));
    package.current_dir(dir).args([
        "--texts",
        "index",
        "--extra-texts",
        "extra",
        "--template",
        "template",
        "--out",
        "out",
        "--deps",
        "deps",
        "--platform",
        "linux-x64",
        "--strict",
    ]);
    let result = package.output()?;
    assert!(result.status.success(), "{result:?}");
    let index = read_index(&dir.join("out").join(INDEX))?;
    assert_eq!(index.len(), 2);
    assert_eq!(index[0].name, "NoText");
    assert_eq!(index[1].license.as_deref(), Some("MIT"));
    assert_eq!(
        fs::read(dir.join("out/third-party-licenses/text-1/LICENCE"))?,
        bytes
    );
    assert_eq!(
        fs::read_to_string(dir.join("out/THIRD_PARTY_NOTICES.txt"))?,
        "linux-x64 1\nincluded\n"
    );
    assert_eq!(
        fs::read_to_string(dir.join("out/notices/extra"))?,
        "source notice"
    );

    fs::write(dir.join("template"), "@IF_CRATE text 0@ stale version\n")?;
    assert!(!package.output()?.status.success());
    fs::write(dir.join("template"), "@MISSING@\n")?;
    fs::write(
        dir.join("extra/third-party-licenses/text-1/LICENCE"),
        b"sample\r\n!",
    )?;
    assert!(!package.output()?.status.success());
    fs::write(dir.join("deps"), "other v1|MIT\n")?;
    assert!(!package.output()?.status.success());
    assert!(
        fs::read_to_string(dir.join("out/THIRD_PARTY_LICENSES.txt"))?.contains("- other 1: MIT")
    );
    Ok(())
}

#[test]
fn windows_paths_missing_sources_and_strict_failures() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    fs::create_dir_all(root.join("source/notices"))?;
    fs::create_dir_all(root.join("source/third-party-licenses/a-1"))?;
    fs::write(root.join("source/third-party-licenses/a-1/LICENSE"), "abc")?;
    let input = r#"[{"name":"a","version":"1","license":"MIT","license_files":[{"path":"third-party-licenses\\a-1\\LICENSE","bytes":3}]}]"#;
    let path = root.join("source").join(INDEX);
    fs::write(&path, input)?;
    fs::create_dir(root.join("out"))?;
    fs::write(root.join("deps"), "b v1|\na v1|MIT\n")?;
    fs::write(
        root.join("template"),
        "@PLATFORM@\r\n@MISSING@\r\n@IF_CRATE a 1@ OK\r\n",
    )?;
    let mut package = Command::new(env!("CARGO_BIN_EXE_package_notices"));
    package.current_dir(root).args([
        "--texts",
        "source",
        "--template",
        "template",
        "--deps",
        "deps",
        "--platform",
        "macos-arm64",
        "--out",
        "out",
    ]);
    let result = package.output()?;
    assert!(result.status.success());
    assert!(String::from_utf8(result.stdout)?.contains("::warning::1 crate"));
    let json: serde_json::Value = serde_json::from_slice(&fs::read(root.join("out").join(INDEX))?)?;
    assert_eq!(json[0].get("source"), Some(&serde_json::Value::Null));
    assert_eq!(
        json[0]["license_files"][0]["path"],
        "third-party-licenses/a-1/LICENSE"
    );
    assert!(json[1].get("source").is_none());
    assert_eq!(json[1]["license"], "no license in Cargo metadata");
    let text = fs::read_to_string(root.join("out/THIRD_PARTY_NOTICES.txt"))?;
    assert!(text.starts_with("macos-arm64\n- 1 crate(s)") && text.ends_with("\nOK\n"));
    package.arg("--strict");
    assert!(!package.output()?.status.success());
    fs::write(root.join("deps"), "a v1|MIT\n")?;
    assert!(package.output()?.status.success());
    fs::write(&path, input.replace(r#""license":"MIT","#, ""))?;
    assert!(!package.output()?.status.success());
    fs::write(&path, input.replace("3}", "4}"))?;
    assert!(!package.output()?.status.success());
    fs::write(&path, input)?;
    fs::write(root.join("deps"), "designllm-app v1|\n")?;
    assert!(!package.output()?.status.success());
    fs::write(root.join("deps"), "invalid dependency row\n")?;
    assert!(!package.output()?.status.success());
    fs::write(root.join("deps"), "a v1|MIT\n")?;
    let duplicate = package.args(["--extra-texts", "source"]).output()?;
    assert!(!duplicate.status.success());
    assert!(String::from_utf8(duplicate.stdout)?.contains("listed in both"));
    Ok(())
}
